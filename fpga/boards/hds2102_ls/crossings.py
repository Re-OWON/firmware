# Clock crossings of the board and what the routed design has to show for each
# (fpga/boards/crossing.py). The logic of the converter link is in fpga/scope/lvds_capture.py.
from ..crossing import (CAPTURE_PLL, COLOUR_TABLE_NS, DAC_PADS, FIRST_STAGE, FIRST_STAGE_REQUIRED, RESET_ONLY, TWO_PERIODS,
                        Crossing)

LANE_PORTS = tuple("lane_%s%d" % (group, k) for group in "ab" for k in range(8))

# End points in `core` of the paths from `lane_word` that the analysis lists. It lists no path from
# the write clock of a LUT RAM: the 64 bits from the word store to `word_core` are missing in it.
# common/flow/ram_paths.py judges those, against STORE_NS.
GRAY_BITS, FOUND_BITS, ANSWER_BITS = 4, 16, 1
# Two core clocks: a word is read two core clocks after it was written, or later, because the write
# count needs that long to reach the read side (LEAD_START in fpga/scope/lvds_capture.py)
STORE_NS = 16.0

CROSSINGS = (
    # the LUT RAM is the colour table: one pixel clock, so that a write can mix one pixel only
    Crossing("core", "lcd", TWO_PERIODS, ram_ns=COLOUR_TABLE_NS),
    Crossing("lcd", "core", FIRST_STAGE_REQUIRED),
    # 8 ns = one word: the bits of one Gray step arrive less than a word apart, and the found bits
    # less than one core clock after the answer to the clear
    Crossing("lane_word", "core", 8.0, paths=GRAY_BITS + FOUND_BITS + ANSWER_BITS, ram_ns=STORE_NS),
    # the one path is clear_request; link_reset holds the lane registers and PLL0
    Crossing("core", "lane_word", FIRST_STAGE_REQUIRED, paths=1, resets=LANE_PORTS + (CAPTURE_PLL,)),
    # the sleep bit stops the two clock outputs by the reset of their pad registers
    # (fpga/scope/link_pads.py). Their data is constant and no flip-flop here samples the two clocks: a
    # release near an edge of `adc_out` costs a short or missing first pulse and nothing after it. The
    # bit is 0 from power-up, and our firmware never writes it
    Crossing("core", "adc_out", RESET_ONLY, resets=("adc_clk0", "adc_clk1")),
    Crossing("ref", "core", FIRST_STAGE),
    Crossing("ref", "lane_word", FIRST_STAGE),
    Crossing("ref", "lcd", FIRST_STAGE),
)

# clock domain -> ports whose pad registers run from it
PAD_CLOCKS = {"core": DAC_PADS}
