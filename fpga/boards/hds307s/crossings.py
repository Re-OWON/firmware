# Clock crossings of the board HDS307S and what the routed design has to show for each
# (fpga/boards/crossing.py). The held words with their pulses go from `core` to `lcd` and `ps`.
from ..crossing import COLOUR_TABLE_NS, DAC_PADS, FIRST_STAGE, FIRST_STAGE_REQUIRED, TWO_PERIODS, Crossing

CROSSINGS = (
    # the LUT RAM is the colour table: one pixel clock, so that a write can mix one pixel only
    Crossing("core", "lcd", TWO_PERIODS, ram_ns=COLOUR_TABLE_NS),
    Crossing("core", "ps", TWO_PERIODS),
    Crossing("lcd", "core", FIRST_STAGE_REQUIRED),
    Crossing("ref", "core", FIRST_STAGE),
    Crossing("ref", "ps", FIRST_STAGE),
    Crossing("ref", "lcd", FIRST_STAGE),
)

# clock domain -> ports whose pad registers run from it
PAD_CLOCKS = {"core": DAC_PADS}
