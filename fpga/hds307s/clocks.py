# Clocks of the chip (docs/43): the two PLLs, the global clock buffers, the reset generator and the PLL0 phase stepper
# (cap_phase / cmd_cap_phase: moves the capture clock). Parameters, output nets and buffers: clock_table.py. The core
# gets its clocks core / dac / lcd and their release from reset from here (chip.py). PLL and buffer instance names are the stock design's.
#
# The chip reads an open primitive input as 1, so every used primitive input is driven. PLL di / daddr stay 0;
# pll0 psclksel = 1: a phase step moves output C1 = clk_cap125_ps.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, Instance, Module, Mux, ResetSignal, Signal
from amaranth.hdl import signed
from amaranth.lib import data
from amaranth.lib.cdc import FFSynchronizer, PulseSynchronizer

from .clock_table import GCLKS, PLL0_PARAMS, PLL3_PARAMS, PLL_NETS
from .iface import DOMAINS

PS_TIMEOUT = 64                         # `ps` clocks after which the stepper stops waiting for psdone = 512 ns. The PLL answers a
                                        # step after some 4 clocks (simulation model); the time limit only keeps a
                                        # missing answer from stopping the stepper for good

# Reset generator, on the 10 MHz reference clock (domain `ref`), which runs whether or not a PLL does. Two steps, each
# after LOCK_STABLE clocks in a row with lock:
#   1. PLL3 locked: PLL0 leaves its reset (its reference is an output of PLL3)
#   2. both locked: `running` rises and every domain on a PLL output leaves its reset
# 2048 clocks are 0.2 ms, so 0.4 ms for both steps: a lock output can toggle while its loop still settles, which
# takes some hundred periods of the comparison frequency (10 MHz at PLL3, 125 MHz at PLL0). HYPOTHESIS: the settling time
# is an estimate, no figure for this chip is at hand. Both steps happen once. A later loss of lock resets nothing, because
# a reset would drop the settings of the firmware without its knowledge: it sets lock_lost, and the firmware reloads.
LOCK_STABLE = 2048


# settings record of the top (clocks and pad layer) block (what the facade hands it; table rows docs/46): one field per quantity,
# its width = the sum of the rows that carry it (low word first), signed where its row is. regrecords.check_records fails
# the emit when a name, width, sign or the order differs from the register table
class TopSettings(data.Struct):
    cap_phase: 9
    sleep: 2


class Clocks(Elaboratable):
    def __init__(self, clk_in):
        self.clk_in = clk_in                             # pin: 10 MHz oscillator
        self.clk = {net: Signal(name=net) for _, _, net in GCLKS}   # out: the global clocks by net name
        self.cap_phase = Signal(9)                       # in (core): absolute capture phase, bit 8 = direction
        self.cmd_cap_phase = Signal()                    # in (core): one-clock pulse, apply cap_phase
        self.lock = Signal(2)                            # out: bit 0 PLL3, bit 1 PLL0 (asynchronous)
        self.lock_lost = Signal(name="pll_lock_lost")    # out (`ref`): a lock was lost since the release, sticky
        # out, by domain and in its clock: 0 = held in reset, 1 from the release on
        self.released = {domain: Signal(name=domain + "_released") for domain in (*DOMAINS, "ps")}
        self.psdone = Signal(name="pll0_psdone")         # out: PLL0 step done (clk_125_pll0ref)
        self.psstep = Signal(name="pll0_psstep")         # out: PLL0 step request (clk_125_pll0ref)

    def elaborate(self, platform):
        m = Module()
        pll0_reset = Signal(init=1, name="pll0_reset")
        net = dict(self.clk, pll0_psdone=self.psdone, pll0_psstep=self.psstep, pll0_reset=pll0_reset)

        def n(name, width=1):
            if name not in net:
                net[name] = Signal(width, name=name)
            return net[name]

        # PLL3 reference = the 10 MHz pad itself, pad-direct (y71 PIO2PLL route class; locks on the device). The stock
        # pll3 takes REFCLK_11 from GCLK1; the pad-direct REFCLK_10 route is silicon-validated only for pad T7 into
        # X40Y71. The same pad drives the global buffer gclk_clk_in for the reset generator, so the routed reference must be
        # the REFCLK_10 one at that site; pll_post.py refuses every other combination.
        # every unused PLL control input (DRP daddr/di/dclk/dcs/dwe, stdby, ps*) const 0, as in the stock pll3/pll0;
        # left open, the PLL never locked on the device (an open primitive input reads 1);
        # fpga/verify/chip/pll_post.py fails an open control pin
        ctl0 = lambda **used: {**dict(i_daddr=Const(0, 6), i_dclk=0, i_dcs=0, i_di=Const(0, 8), i_dwe=0, i_stdby=0,
                                      i_psclk=0, i_psclksel=Const(0, 3), i_psdown=0, i_psstep=0), **used}
        m.d.comb += n("clk_in_pad").eq(self.clk_in)
        m.submodules.pll3 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in PLL3_PARAMS.items()},
            o_clkc=Cat(n(net) for net in PLL_NETS["pll3"]),
            o_extlock=n("pll3_lock"),
            **ctl0(i_fbclk=n("clk_10m"), i_refclk=n("clk_in_pad"), i_reset=0))
        m.submodules.pll0 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in PLL0_PARAMS.items()},
            o_clkc=Cat(n(net or "pll0_c%d_unused" % k) for k, net in enumerate(PLL_NETS["pll0"])),
            o_extlock=n("pll0_lock"), o_psdone=n("pll0_psdone"),
            **ctl0(i_fbclk=n("pll0_fb"), i_psclk=n("clk_125_pll0ref"), i_psclksel=n("pll0_psclksel", 3),
                   i_psdown=n("pll0_psdown"), i_psstep=n("pll0_psstep"), i_refclk=n("clk_125_pll0ref"),
                   i_reset=n("pll0_reset")))                 # a flip-flop, 1 from configuration until PLL3 is stable
        for inst, clki, clko in GCLKS:
            m.submodules[inst] = Instance("EG_PHY_GCLK", i_clki=n(clki), o_clko=n(clko))
        m.d.comb += self.lock.eq(Cat(n("pll3_lock"), n("pll0_lock")))

        # ---- reset generator
        m.domains += ClockDomain("ref", reset_less=True)
        m.d.comb += ClockSignal("ref").eq(n("clk_in_ref"))
        pll3_locked, pll0_locked = Signal(name="pll3_locked"), Signal(name="pll0_locked")   # the locks in `ref`
        m.submodules.pll3_lock_sync = FFSynchronizer(n("pll3_lock"), pll3_locked, o_domain="ref")
        m.submodules.pll0_lock_sync = FFSynchronizer(n("pll0_lock"), pll0_locked, o_domain="ref")
        lock_count = Signal(range(LOCK_STABLE), name="lock_count")      # clocks in a row with the locks of this step
        running = Signal(name="running")                                # rises once
        locked = pll3_locked & (pll0_locked | pll0_reset)               # PLL0 cannot lock before its reset falls
        with m.If(~running):
            m.d.ref += lock_count.eq(Mux(locked, lock_count + 1, 0))    # wraps to 0 for the second step
            with m.If(locked & (lock_count == LOCK_STABLE - 1)):
                m.d.ref += [pll0_reset.eq(0), running.eq(~pll0_reset)]
        # register 0x4A, set only. The locks are sampled every 100 ns: a shorter low pulse can be missed
        with m.Elif(~locked):
            m.d.ref += self.lock_lost.eq(1)
        # The release reaches each domain through two flip-flops on its own clock, so all its registers leave the reset
        # with the same edge. They power up 0 = reset, also while the clock stands still
        for domain, released in self.released.items():
            m.submodules["release_" + domain] = FFSynchronizer(running, released, o_domain=domain)

        m.domains += ClockDomain("ps")                      # the PLL phase-shift clock
        m.d.comb += [ClockSignal("ps").eq(n("clk_125_pll0ref")), ResetSignal("ps").eq(~self.released["ps"])]

        # ---- PLL0 phase stepper (cap_phase absolute phase value, cmd_cap_phase apply; H-s7-top-ps).
        # The firmware writes an ABSOLUTE value (cap_phase[8] = direction, [7:0] = count) and re-applies
        # it with bare cmd_cap_phase writes; stock resets PLL0 on its apply write and steps from the power-up phase. OWN: no PLL0
        # reset (it would stop the core clock that takes the write), the stepper walks from its position to the target, one step
        # at a time: the next one waits until the PLL has answered with psdone, or for PS_TIMEOUT clocks
        ps_target = Signal(signed(9), name="ps_target")  # absolute target, steps from the power-up phase (-255..+255)
        ps_pos = Signal(signed(9), name="ps_pos")        # net steps issued since configuration (power-up phase = 0)
        ps_away = Signal(name="ps_away")                 # registered ps_pos != ps_target (9-bit compares)
        ps_up = Signal(name="ps_up")                     # registered ps_pos < ps_target
        ps_wait = Signal(range(PS_TIMEOUT), name="ps_wait")     # clocks left to wait for the answer to the last step
        # psdone is high at rest and low for a moment per step, so its rising edge is the answer. The PLL gives no timing
        # against psclk, hence the synchronizer
        ps_done, ps_done_before = Signal(name="ps_done"), Signal(init=1, name="ps_done_before")
        m.submodules.ps_done_sync = FFSynchronizer(self.psdone, ps_done, o_domain="ps", init=1)
        ps_answered = Signal(name="ps_answered")
        m.d.comb += [n("pll0_psclksel", 3).eq(1), ps_answered.eq(ps_done & ~ps_done_before)]
        m.d.ps += [n("pll0_psstep").eq(0), ps_done_before.eq(ps_done),
                   ps_away.eq(ps_pos != ps_target), ps_up.eq(ps_pos < ps_target)]
        sv = self.cap_phase                 # 9 bit, static since its write (v3 register 0xB0)
        m.submodules.ps_load = load = PulseSynchronizer(i_domain="core", o_domain="ps")
        m.d.comb += load.i.eq(self.cmd_cap_phase)
        ps_flags_old = Signal(name="ps_flags_old")       # the target is new, ps_away and ps_up still belong to the old one
        m.d.ps += ps_flags_old.eq(load.o)
        with m.If(load.o):                               # replaces the target, also during a move
            m.d.ps += ps_target.eq(Mux(sv[8], -sv[0:8], sv[0:8]))
        with m.If(ps_wait != 0):
            m.d.ps += ps_wait.eq(Mux(ps_answered, 0, ps_wait - 1))
        with m.Elif(ps_away & ~ps_flags_old):
            m.d.ps += [n("pll0_psstep").eq(1), n("pll0_psdown").eq(~ps_up), ps_wait.eq(PS_TIMEOUT - 1),
                       ps_pos.eq(Mux(ps_up, ps_pos + 1, ps_pos - 1))]
        return m
