# Row type of the clock crossings that a board asks of its routed design (crossings.py of the board
# package). common/flow/cross_specs.py turns the rows into arguments of the timing analysis and of
# common/flow/cross_bound.py, which judges them; ram_ns is for common/flow/ram_paths.py. Standard library only.
from typing import NamedTuple

TWO_PERIODS = "two_periods"              # every path arrives within 2 periods of the capture clock
FIRST_STAGE = "first_stage"              # every path ends in the first stage of a synchronizer
FIRST_STAGE_REQUIRED = "first_stage_required"            # the same, and there is a path
RESET_ONLY = "reset_only"                # no path but those to the reset pins named in `resets`
# Two clocks of one PLL, the slow period a whole number of fast periods T, no synchronizer. The edges
# that belong together are D apart by the phase numbers of the PLL (common/clock_table.py,
# edge_window), in a direction that is not known. Both rules ask setup and hold at every end point.
# EDGE_BETWEEN: fast to slow, launched at a fast edge that is no slow one, by registers with a clock
# enable: T - D before and after the capture edge.
# FALLING_EDGE: slow to fast, taken at the falling edge of the fast clock: T / 2 - D on each side.
EDGE_BETWEEN = "edge_between"
FALLING_EDGE = "falling_edge"
CAPTURE_PLL = "pll"                      # in `resets`: the PLL that makes the capture clock
# The DAC takes its data at an edge of dac_clk: all 15 pads run from the clock of the generator. A pad
# on another clock can pass every Crossing row (core to lcd allows 2 pixel clocks).
DAC_PADS = ("dac_clk",) + tuple("dac_d%d" % bit for bit in range(14))

# Colour table: written in `core`, read into the pin registers in `lcd` without a synchronizer
# (fpga/scope/compose.py, colours). With at most one pixel clock from the write to the register only
# one pixel can mix the bits of the old and the new colour, and the design accepts one.
COLOUR_TABLE_NS = 154.0


class Crossing(NamedTuple):
    launch: str                          # clock domain (clock_table.DOMAIN_MHZ) or "ref" (clk_in)
    capture: str
    rule: object                         # one of the rules above, or the longest delay in ns
    paths: int | None = None             # how many end points the analysis lists, resets not counted
    resets: tuple = ()                   # ports whose pad register `launch` resets, or CAPTURE_PLL
    ram_ns: float | None = None          # longest delay in ns from the write clock of a LUT RAM to
    #                                      the register behind its read output; None = no such RAM
