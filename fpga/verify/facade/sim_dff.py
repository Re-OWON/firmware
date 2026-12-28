# Simulation model of the FPGA flip-flop cell for benches that run a block under amaranth.sim, which
# cannot simulate a vendor cell (an Instance). install() replaces the cell only: eg4.keep_reg
# itself, the function the design uses, runs unchanged. Behaviour as in toolchain/sim/eg4_prims.v,
# module DFF: loads D at every rising clock edge, power-up 0.
from amaranth.hdl import ClockSignal, Module, Signal


def dff_cell(kind, **ports):
    """an amaranth module that behaves like Instance("DFF", ...) with the connections eg4.keep_reg
    makes"""
    clock = ports.pop("i_CLK")
    d, q = ports.pop("i_D"), ports.pop("o_Q")
    assert kind == "DFF" and isinstance(clock, ClockSignal), kind
    assert ports == {"a_keep": 1, "p_CLKMUX": "CLK", "p_REGSET": "RESET"}, "no model for these cell settings: %s" % ports
    m = Module()
    state = Signal(reset_less=True)
    m.d[clock.domain] += state.eq(d)
    m.d.comb += q.eq(state)
    return m


def install(eg4):
    """let the design module hds307s.eg4 build dff_cell where it would instantiate the vendor
    cell"""
    eg4.Instance = dff_cell
