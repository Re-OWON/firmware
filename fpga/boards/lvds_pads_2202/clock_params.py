# PLL0 of the board of the HDS2202 models (docs/developer/51-lvds-board-2202.md, "Clocks") for the pad test
# design. Its reference on K3 has twice the rate of the board hds2102_ls; the loop settings are the same.
from ..lvds_pads import clock_params as pads

# HYPOTHESIS: 500 MHz; the lock of PLL0 on the board with a good lane check would prove it
LINK_CLK_MHZ = 500.0

# C0 500 MHz = feedback and bit clock of the lane pads, C1 250 MHz = clock of their 4-bit words, C2 125 MHz.
# The oscillator runs at 500 / 2 * 2 * 2 = 1000 MHz, so fine phase 4 moves the edge of C1 by 0.5 ns.
# HYPOTHESIS: the value 2 of both input dividers works on the chip; the lock on a board would prove it.
# Every value: the table in fpga/common/flow/link_pll_test.py
PLL0_PARAMS = dict(
    pads.PLL0_PARAMS, FIN="500.000", REFCLK_DIV=2, FBCLK_DIV=2,
    CLKC0_CPHASE=1, CLKC0_DIV=2,
    CLKC1_CPHASE=3, CLKC1_DIV=4, CLKC1_FPHASE=4, CLKC1_ENABLE="ENABLE",
    CLKC2_CPHASE=7, CLKC2_DIV=8, CLKC2_ENABLE="ENABLE",
    CLKC3_CPHASE=1, CLKC3_DIV=1, CLKC3_ENABLE="DISABLE")

CLK_IN_MHZ, PLL3_PARAMS = pads.CLK_IN_MHZ, pads.PLL3_PARAMS
PLL_REFERENCE, PHASE_STEP_PLL, CORE_PERIODS_NS = pads.PLL_REFERENCE, pads.PHASE_STEP_PLL, pads.CORE_PERIODS_NS
BUS_CLOCKS = ((PLL_REFERENCE["pll0"], 1000 / LINK_CLK_MHZ),)
PLL_NETS = dict(pads.PLL_NETS, pll0=("clk_lane_fast_pre", "clk_lane_pad_pre", "clk_lane_word_pre", None, None))
# the buffer of the bit clock is the feedback path too, so the one of the feedback alone gives way to `lane_pad`
_LANE_PAD = ("gclk_clk_lane_pad", "clk_lane_pad_pre", "clk_lane_pad")
GCLKS = tuple(_LANE_PAD if row[0] == "gclk_pll0_fb" else row for row in pads.GCLKS)
DOMAIN_CLOCK, LANE_SEARCH = pads.DOMAIN_CLOCK, pads.LANE_SEARCH
LINK_CLOCK = dict(pads.LINK_CLOCK, lane_pad="clk_lane_pad")
