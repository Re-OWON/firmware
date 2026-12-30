# Row type of the clock crossings that a board asks of its routed design (crossings.py of the board
# package). common/flow/cross_specs.py turns the rows into arguments of the timing analysis and of
# common/flow/cross_bound.py, which judges them; ram_ns is for common/flow/ram_paths.py. Standard library only.
from typing import NamedTuple

TWO_PERIODS = "two_periods"              # every path arrives within 2 periods of the capture clock
FIRST_STAGE = "first_stage"              # every path ends in the first stage of a synchronizer
FIRST_STAGE_REQUIRED = "first_stage_required"            # the same, and there is a path
RESET_ONLY = "reset_only"                # no path but those to the reset pins named in `resets`
# Both clocks are outputs of one PLL, the capture period a whole number of launch periods, no
# synchronizer: a value is taken at the capture edge after its launch edge. Setup against that edge
# and hold against the edge of the launch, both with the distance of the two edges that the phase
# numbers of the PLL give (common/clock_table.py, edge_window) taken in either direction.
EDGE_OF_ONE_PLL = "edge_of_one_pll"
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
