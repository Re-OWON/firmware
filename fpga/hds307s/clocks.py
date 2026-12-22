# Clocks of the chip (docs/43): the two PLLs, the global clock buffers, the PLL0 start and the PLL0 phase stepper (the domains have no reset)
# (cap_phase / cmd_cap_phase: moves the capture clock). Parameters, output nets and buffers: clock_table.py. The core
# gets its clocks core / dac / lcd from here (chip.py). PLL and buffer instance names are the stock design's.
#
# The chip reads an open primitive input as 1, so every used primitive input is driven. PLL di / daddr stay 0;
# pll0 psclksel = 1: a phase step moves output C1 = clk_cap125_ps.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, Instance, Module, Mux, ResetSignal, Signal
from amaranth.hdl import signed
from amaranth.lib import data
from amaranth.lib.cdc import FFSynchronizer, PulseSynchronizer

from .clock_table import GCLKS, PLL0_PARAMS, PLL3_PARAMS, PLL_NETS
from .iface import DOMAINS

PS_GAP = 64                             # psclk clocks per phase step = 512 ns. The shortest distance the PLL takes is not
                                        # known (psdone answers after 4 in the simulation model); a move of a whole
                                        # capture clock period (64 steps) takes 33 us

# Start of PLL0 (`ps` clocks, 8 ns each): its reference is an output of PLL3, so it stays in reset until PLL3 has
# reported lock for PLL0_LOCKED clocks in a row (0.52 ms), or for PLL0_START_MAX clocks (8.4 ms) since configuration
# whatever the lock output does. The start happens once: a later change of the lock output never resets PLL0, because
# that would cut the core clock while the registers of the core keep their state.
PLL0_LOCKED = 1 << 16
PLL0_START_MAX = 1 << 20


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
        self.lock_lost = Signal(name="pll_lock_lost")    # out (`ps`): a lock was lost since the start of PLL0, sticky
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
        # X40Y71 (an earlier test image, docs/44 rev 6, added gclk_clk_in on the same pad with fabric loads = TD's
        # REFCLK_10 class).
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
                   i_reset=n("pll0_reset")))                 # a flip-flop, 1 from configuration until the start below
        for inst, clki, clko in GCLKS:
            m.submodules[inst] = Instance("EG_PHY_GCLK", i_clki=n(clki), o_clko=n(clko))
        m.d.comb += self.lock.eq(Cat(n("pll3_lock"), n("pll0_lock")))
        # No domain has a reset: every register starts from its configuration value, and the firmware writes the settings
        # after 0x49 reads 1. PLL0 is reset only before its start, so the position of the phase stepper stays valid.
        for d in DOMAINS:
            m.d.comb += ResetSignal(d).eq(0)
        m.domains += ClockDomain("ps", local=True, reset_less=True)     # the PLL phase-shift clock
        m.d.comb += ClockSignal("ps").eq(n("clk_125_pll0ref"))

        # ---- PLL0 start (`ps` is a PLL3 output and runs without PLL0): pll0_reset only ever falls
        pll3_locked = Signal(name="pll3_locked")         # pll3_lock in `ps`
        m.submodules.pll3_lock_sync = FFSynchronizer(n("pll3_lock"), pll3_locked, o_domain="ps")
        lock_count = Signal(range(PLL0_LOCKED), name="pll3_lock_count")        # clocks in a row with lock
        start_count = Signal(range(PLL0_START_MAX), name="pll0_start_count")   # clocks since configuration
        with m.If(pll0_reset):
            m.d.ps += [start_count.eq(start_count + 1), lock_count.eq(Mux(pll3_locked, lock_count + 1, 0))]
            with m.If((pll3_locked & (lock_count == PLL0_LOCKED - 1)) | (start_count == PLL0_START_MAX - 1)):
                m.d.ps += pll0_reset.eq(0)
        # Lock lost since the start (register 0x4A), set only. PLL3 low after the start counts, so a start by
        # PLL0_START_MAX without a lock sets it as well; PLL0 counts from its first lock on. The locks are sampled every
        # 8 ns: a shorter low pulse can be missed. If the loss stops this clock, the bit follows when the clock is back
        pll0_locked = Signal(name="pll0_locked")         # pll0_lock in `ps`
        pll0_was_locked = Signal(name="pll0_was_locked")
        m.submodules.pll0_lock_sync = FFSynchronizer(n("pll0_lock"), pll0_locked, o_domain="ps")
        with m.If(~pll0_reset):
            with m.If(pll0_locked):
                m.d.ps += pll0_was_locked.eq(1)
            with m.If(~pll3_locked | (pll0_was_locked & ~pll0_locked)):
                m.d.ps += self.lock_lost.eq(1)

        # ---- PLL0 phase stepper (cap_phase absolute phase value, cmd_cap_phase apply; H-s7-top-ps).
        # The firmware writes an ABSOLUTE value (cap_phase[8] = direction, [7:0] = count) and re-applies
        # it with bare cmd_cap_phase writes; stock resets PLL0 on its apply write and steps from the power-up phase. OWN: no PLL0
        # reset (it would stop the core clock that takes the write), the stepper walks from its position to the target
        ps_target = Signal(signed(9), name="ps_target")  # absolute target, steps from the power-up phase (-255..+255)
        ps_pos = Signal(signed(9), name="ps_pos")        # net steps issued since configuration (power-up phase = 0)
        ps_away = Signal(name="ps_away")                 # registered ps_pos != ps_target (9-bit compares)
        ps_up = Signal(name="ps_up")                     # registered ps_pos < ps_target
        ps_gap = Signal(range(PS_GAP), name="ps_gap")
        m.d.comb += n("pll0_psclksel", 3).eq(1)
        m.d.ps += [n("pll0_psstep").eq(0), ps_away.eq(ps_pos != ps_target), ps_up.eq(ps_pos < ps_target)]
        sv = self.cap_phase                 # 9 bit, static since its write (v3 register 0xE0)
        m.submodules.ps_load = load = PulseSynchronizer(i_domain="core", o_domain="ps")
        m.d.comb += load.i.eq(self.cmd_cap_phase)
        cap_load = load.o                                # a new cmd_cap_phase replaces the target, also mid-run
        with m.If(cap_load):
            m.d.ps += ps_target.eq(Mux(sv[8], -sv[0:8], sv[0:8]))
        with m.If(cap_load):
            # load point: the away / up flags follow 2 clocks later; ps_gap 1 -> first step >= PS_GAP - 1 clocks later
            m.d.ps += ps_gap.eq(1)
        with m.Elif(ps_away | (ps_gap != 0)):
            m.d.ps += ps_gap.eq(Mux(ps_gap == PS_GAP - 1, 0, ps_gap + 1))
            with m.If((ps_gap == 0) & ps_away):     # >= PS_GAP clocks after the last step
                m.d.ps += [n("pll0_psstep").eq(1), n("pll0_psdown").eq(~ps_up),
                           ps_pos.eq(Mux(ps_up, ps_pos + 1, ps_pos - 1))]
        return m
