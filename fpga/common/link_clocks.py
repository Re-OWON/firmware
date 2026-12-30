# Clocks of a chip with an LVDS converter link (docs/developer/50-lvds-board.md, "Clock plan"): PLL3
# makes the core and display clocks and the clock for the ADC from the 10 MHz input; PLL0 makes the
# two clocks of the lane pads from the pin link_clk and belongs to the link alone. The core leaves
# its reset on the lock of PLL3; the lock of PLL0 comes and goes with the ADC side and only the link
# rows judge it. Parameters, output nets and buffers: clock_table.py; what is shared with the clock
# part of the other boards: clocks.py.
from amaranth.hdl import Cat, Instance, Module, Signal
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from boards import BOARD
from .clocks import add_gclks, add_pll3, add_release, pll_controls, pll_outputs

clock_params = BOARD.clock_params


class LinkClocks(wiring.Component):
    def __init__(self):
        super().__init__({
            "clk_in": In(1),                             # pin: 10 MHz oscillator
            "link_clk": In(1),                           # pin: capture clock from the ADC side
            "link_reset": In(1),                         # core: 1 holds PLL0 in reset
            **{net: Out(1) for _, _, net in clock_params.GCLKS},      # the global clocks
            # one per domain, in its clock: 0 = held in reset, 1 from the release on
            **{domain + "_released": Out(1) for domain in clock_params.DOMAIN_CLOCK},
            "lock": Out(2),                              # bit 0 PLL3, bit 1 PLL0 (asynchronous)
            # `ref`: the lock of PLL3 has been lost since the release, sticky
            "pll_lock_lost": Out(1),
            # `ref`: 1 from its first clock edge after the FPGA load on
            "ref_ran": Out(1),
        })
        # the same ports by the names of the clock table
        self.clk = {net: getattr(self, net) for _, _, net in clock_params.GCLKS}
        self.released = {domain: getattr(self, domain + "_released") for domain in clock_params.DOMAIN_CLOCK}

    def elaborate(self, platform):
        m = Module()
        net = {**self.clk, **{pre: Signal(name=pre) for _, pre, _ in clock_params.GCLKS}}
        pll3_lock, pll0_lock = Signal(name="pll3_lock"), Signal(name="pll0_lock")
        m.d.comb += net["clk_in_pad"].eq(self.clk_in)
        add_pll3(m, net, pll3_lock)
        # the feedback is output 0 behind its global buffer, a clock of its own or the bit clock of the
        # lanes; the reference comes straight from the pad, no global buffer
        feedback = {pre: out for _, pre, out in clock_params.GCLKS}[clock_params.PLL_NETS["pll0"][0]]
        m.submodules.pll0 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in clock_params.PLL0_PARAMS.items()},
            o_clkc=pll_outputs("pll0", net), o_extlock=pll0_lock,
            **pll_controls(i_fbclk=net[feedback], i_refclk=self.link_clk, i_reset=self.link_reset))
        add_gclks(m, net, clock_params.GCLKS)
        m.d.comb += self.lock.eq(Cat(pll3_lock, pll0_lock))
        add_release(m, self, net["clk_in_ref"], {"pll3": pll3_lock})
        return m
