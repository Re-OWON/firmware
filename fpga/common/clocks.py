# Clocks of the chip (docs/43): the two PLLs, the global clock buffers, the reset generator and the
# PLL0 phase stepper (cap_phase / cmd_cap_phase: moves the capture clock). Parameters, output nets
# and buffers: clock_table.py. The core gets its clocks core / lcd / ps and their release from reset
# from here (chip.py).
#
# The chip reads an unconnected primitive input as 1 (docs/GLOSSARY.md, open input), so every used
# primitive input is driven. PLL di / daddr stay 0; pll0 psclksel = 1: a phase step moves output C1
# = clk_cap125_ps.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Instance, Module, Mux, Signal
from amaranth.hdl import signed
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .cdc import cross_flag, pulse_to
from boards import BOARD

clock_params = BOARD.clock_params

# `ps` clocks after which the stepper stops waiting for psdone = 512 ns. The PLL answers a step
# after some 4 clocks (simulation model); the time limit only keeps a missing answer from stopping
# the stepper for good
PS_TIMEOUT = 64

# Reset generator, on the 10 MHz reference clock (domain `ref`), which runs whether or not a PLL
# does. Two steps, each after LOCK_STABLE clocks in a row with lock:
#   1. PLL3 locked: PLL0 leaves its reset (its reference is an output of PLL3)
#   2. both locked: `running` rises and every domain on a PLL output leaves its reset
# 2048 clocks are 0.2 ms, so 0.4 ms for both steps. HYPOTHESIS: a lock output can toggle for some
# hundred periods of the comparison frequency (10 MHz at PLL3, 125 MHz at PLL0) while its loop
# settles, and 0.2 ms covers that; the settling time of the lock output measured on the unit would
# prove it. Both steps happen once. A later loss of lock resets nothing, because a reset would
# drop the settings of the firmware without its knowledge: it sets lock_lost, and the firmware
# reloads.
LOCK_STABLE = 2048
# the count of step 1 wraps to 0 for step 2 by overflowing its register
assert LOCK_STABLE & (LOCK_STABLE - 1) == 0


def pll_controls(**used):
    """The inputs of a PLL: `used`, and const 0 at every control input that is not in it (DRP
    daddr/di/dclk/dcs/dwe, stdby, ps*). With such an input left open the PLL does not lock on this
    chip (an open primitive input reads 1). fpga/common/flow/pll_post.py fails an open control pin"""
    return {**dict(i_daddr=Const(0, 6), i_dclk=0, i_dcs=0, i_di=Const(0, 8), i_dwe=0, i_stdby=0,
                   i_psclk=0, i_psclksel=Const(0, 3), i_psdown=0, i_psstep=0), **used}


def pll_outputs(pll, net):
    """clkc[4:0] of a PLL: the nets of the clock table that `net` (name -> Signal) has, an own net
    for an output without a load"""
    return Cat(net[name] if name in net else Signal(name="%s_c%d_unused" % (pll, k)) for k, name in enumerate(clock_params.PLL_NETS[pll]))


def add_pll3(m, net, lock):
    """PLL3 of the clock table on the nets `net`. Its reference is the 10 MHz pad T7. The same pad
    drives the global buffer gclk_clk_in for the reset generator, so the reference is routed over
    that buffer: T7 -> gclk_clk_in -> REFCLK_10 of the PLL at X40Y71. The PLL locks over this route
    for this pad and site only; pll_post.py refuses every other REFCLK_10 combination"""
    m.submodules.pll3 = Instance(
        "EG_PHY_PLL", **{"p_" + k: v for k, v in clock_params.PLL3_PARAMS.items()},
        o_clkc=pll_outputs("pll3", net), o_extlock=lock,
        **pll_controls(i_fbclk=net["clk_10m"], i_refclk=net["clk_in_pad"], i_reset=0))


def add_gclks(m, net, rows):
    """the global clock buffers `rows` of the clock table on the nets `net`"""
    for inst, clki, clko in rows:
        m.submodules[inst] = Instance("EG_PHY_GCLK", i_clki=net[clki], o_clko=net[clko])


def add_release(m, clocks, ref, locks, pll0_reset=None):
    """The reset generator of the clock part `clocks` (outputs ref_ran, pll_lock_lost, released) on
    the reference clock net `ref`. locks: PLL -> its lock output, the PLLs that the release and
    pll_lock_lost wait for. pll0_reset: a register that is 1 at power-up; it falls after step 1.
    Without it there is the one step for pll3"""
    m.domains += ClockDomain("ref", reset_less=True)
    m.d.comb += ClockSignal("ref").eq(ref)
    # the locks in `ref`
    in_ref = {pll: Signal(name=pll + "_locked") for pll in locks}
    for pll, lock in locks.items():
        cross_flag(m, lock, in_ref[pll], "ref", name=pll + "_lock_sync")
    # powers up 0: stays 0 only without a reference clock
    m.d.ref += clocks.ref_ran.eq(1)
    # clocks in a row with the locks of this step
    lock_count = Signal(range(LOCK_STABLE), name="lock_count")
    running = Signal(name="running")                                # rises once
    locked, step_done = in_ref["pll3"], [running.eq(1)]
    if pll0_reset is not None:
        # PLL0 cannot lock before its reset falls
        locked = locked & (in_ref["pll0"] | pll0_reset)
        step_done = [pll0_reset.eq(0), running.eq(~pll0_reset)]
    with m.If(~running):
        # wraps to 0 for the second step
        m.d.ref += lock_count.eq(Mux(locked, lock_count + 1, 0))
        with m.If(locked & (lock_count == LOCK_STABLE - 1)):
            m.d.ref += step_done
    # register 0x4A, set only. The locks are sampled every 100 ns: a shorter low pulse can be
    # missed
    with m.Elif(~locked):
        m.d.ref += clocks.pll_lock_lost.eq(1)
    # The release reaches each domain through two flip-flops on its own clock, so all its
    # registers leave the reset with the same edge. They power up 0 = reset, also while the
    # clock stands still
    for domain, released in clocks.released.items():
        cross_flag(m, running, released, domain, name="release_" + domain)


class Clocks(wiring.Component):
    def __init__(self):
        super().__init__({
            "clk_in": In(1),                             # pin: 10 MHz oscillator
            **{net: Out(1) for _, _, net in clock_params.GCLKS},      # the global clocks
            # one per domain, in its clock: 0 = held in reset, 1 from the release on
            **{domain + "_released": Out(1) for domain in clock_params.DOMAIN_CLOCK},
            # core: absolute capture phase, bit 8 = direction
            "cap_phase": In(9),
            "cmd_cap_phase": In(1),                      # core: one-clock pulse, apply cap_phase
            "lock": Out(2),                              # bit 0 PLL3, bit 1 PLL0 (asynchronous)
            # `ref`: a lock has been lost since the release, sticky
            "pll_lock_lost": Out(1),
            # `ref`: 1 from its first clock edge after the FPGA load on
            "ref_ran": Out(1),
            # PLL0 step done, straight from the PLL (asynchronous)
            "pll0_psdone": Out(1),
            "pll0_psstep": Out(1),                       # `ps`: PLL0 step request
        })
        # the same ports by the names of the clock table
        self.clk = {net: getattr(self, net) for _, _, net in clock_params.GCLKS}
        self.released = {domain: getattr(self, domain + "_released") for domain in clock_params.DOMAIN_CLOCK}

    def elaborate(self, platform):
        m = Module()
        # clock nets: exactly the names of the buffer table, so a misspelt one is a KeyError and not
        # a new net without driver
        net = {**self.clk, **{pre: Signal(name=pre) for _, pre, _ in clock_params.GCLKS}}
        pll3_lock, pll0_lock = Signal(name="pll3_lock"), Signal(name="pll0_lock")
        pll0_reset = Signal(init=1, name="pll0_reset")   # 1 from configuration until PLL3 is stable
        pll0_psclksel = Signal(3, name="pll0_psclksel")
        pll0_psdown = Signal(name="pll0_psdown")

        m.d.comb += net["clk_in_pad"].eq(self.clk_in)
        add_pll3(m, net, pll3_lock)
        m.submodules.pll0 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in clock_params.PLL0_PARAMS.items()},
            o_clkc=pll_outputs("pll0", net), o_extlock=pll0_lock, o_psdone=self.pll0_psdone,
            **pll_controls(i_fbclk=net["pll0_fb"], i_psclk=net["clk_125_pll0ref"], i_psclksel=pll0_psclksel,
                           i_psdown=pll0_psdown, i_psstep=self.pll0_psstep, i_refclk=net["clk_125_pll0ref"],
                           i_reset=pll0_reset))
        add_gclks(m, net, clock_params.GCLKS)
        m.d.comb += self.lock.eq(Cat(pll3_lock, pll0_lock))

        add_release(m, self, net["clk_in_ref"], {"pll3": pll3_lock, "pll0": pll0_lock}, pll0_reset)

        # ---- PLL0 phase stepper (cap_phase absolute phase value, cmd_cap_phase apply).
        # The firmware writes an ABSOLUTE value (cap_phase[8] = direction, [7:0] = count) and
        # re-applies it with bare cmd_cap_phase writes, so the stepper walks from its position to
        # the target, one step at a time: the next one waits until the PLL has answered with psdone,
        # or for PS_TIMEOUT clocks. PLL0 is not reset on an apply write: that would stop the core
        # clock that takes the write.
        #
        # Absolute target, steps from the power-up phase (-255..+255)
        ps_target = Signal(signed(9), name="ps_target")
        # net steps issued since configuration (power-up phase = 0)
        ps_pos = Signal(signed(9), name="ps_pos")
        # registered ps_pos != ps_target (9-bit compares)
        ps_away = Signal(name="ps_away")
        ps_up = Signal(name="ps_up")                     # registered ps_pos < ps_target
        # clocks left to wait for the answer to the last step
        ps_wait = Signal(range(PS_TIMEOUT), name="ps_wait")
        # psdone is high at rest and low for a moment per step, so its rising edge is the answer.
        # The PLL gives no timing against psclk, hence the synchronizer
        ps_done, ps_done_before = Signal(name="ps_done"), Signal(init=1, name="ps_done_before")
        cross_flag(m, self.pll0_psdone, ps_done, "ps", name="ps_done_sync", init=1)
        ps_answered = Signal(name="ps_answered")
        m.d.comb += [pll0_psclksel.eq(1), ps_answered.eq(ps_done & ~ps_done_before)]
        m.d.ps += [self.pll0_psstep.eq(0), ps_done_before.eq(ps_done),
                   ps_away.eq(ps_pos != ps_target), ps_up.eq(ps_pos < ps_target)]
        # 9 bit, static since its write (v3 register 0xB0): cdc.pulse_to
        sv = self.cap_phase
        load = pulse_to(m, "ps_load", self.cmd_cap_phase, "ps", i_domain="core")
        # the target has just changed, ps_away and ps_up still describe the previous target
        ps_flags_old = Signal(name="ps_flags_old")
        m.d.ps += ps_flags_old.eq(load)
        with m.If(load):                                 # replaces the target, also during a move
            m.d.ps += ps_target.eq(Mux(sv[8], -sv[0:8], sv[0:8]))
        with m.If(ps_wait != 0):
            m.d.ps += ps_wait.eq(Mux(ps_answered, 0, ps_wait - 1))
        with m.Elif(ps_away & ~ps_flags_old):
            m.d.ps += [self.pll0_psstep.eq(1), pll0_psdown.eq(~ps_up), ps_wait.eq(PS_TIMEOUT - 1),
                       ps_pos.eq(Mux(ps_up, ps_pos + 1, ps_pos - 1))]
        return m
