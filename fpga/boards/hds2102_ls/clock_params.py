# Clocks of the board: oscillator, PLL parameters, PLL outputs, global clock buffers and the clocks
# that come from pins (docs/developer/50-lvds-board.md, "Clock plan"). PLL3 makes every clock of the
# core from the 10 MHz input; PLL0 belongs to the converter link alone, and its reference may stop at
# any time.
from types import SimpleNamespace

from ..hds307s import clock_params as base
from . import converter_pads

CLK_IN_MHZ = base.CLK_IN_MHZ
# capture clock from the ADC side on the pin link_clk, reference of PLL0.
# HYPOTHESIS: 250 MHz; the lock of PLL0 on the board with a good lane check would prove it
LINK_CLK_MHZ = 250.0

# the display clocks and C3 as on the board HDS307S; C1 = the 500 MHz clock for the ADC, written out
# here so that a change of the base cannot move it. Fine phase 0 and the pixel clock shift of the base
# are decisions 5 and 6 of the page (the original image of this board has 2, and 37 / 4 on C2)
PLL3_PARAMS = dict(base.PLL3_PARAMS, CLKC1_CPHASE=1, CLKC1_DIV=1, CLKC1_FPHASE=0, CLKC1_ENABLE="ENABLE")

# C0 250 MHz feedback, C2 250 MHz = bit clock of the lane pads (both edges), C3 125 MHz = word clock
# C1 and C4 have no load. The oscillator runs at 250 MHz x 4 = 1000 MHz as on the board HDS307S, and
# the loop settings (ICP_CURRENT to LPF_RESISTOR) are the ones of that board. Every value: the table
# of PLL0 in docs/developer/50-lvds-board.md, held by fpga/common/flow/link_pll_test.py
PLL0_PARAMS = dict(
    base.PLL0_PARAMS, FIN="250.000",
    CLKC0_CPHASE=3, CLKC0_DIV=4,
    CLKC1_CPHASE=1, CLKC1_DIV=1, CLKC1_ENABLE="DISABLE",
    CLKC2_CPHASE=3, CLKC2_DIV=4, CLKC2_ENABLE="ENABLE",
    CLKC3_CPHASE=7, CLKC3_DIV=8, CLKC3_ENABLE="ENABLE")

# net that each PLL takes its reference from; the pad of link_clk feeds PLL0 without a global buffer
PLL_REFERENCE = {"pll3": "clk_in_pad", "pll0": "link_clk"}
# the capture phase is searched in the ADC alone; the phases of C2 and C3 above are constants, and a
# window that the search does not find is moved with their fine phase, both by the same count
# (decision 4 of the page)
PHASE_STEP_PLL = None
CORE_PERIODS_NS = (8.0, 7.875)           # sign-off, place and route (clock_table.py)

# clocks that come from a pin besides clk_in: (pin, shortest period in ns)
BUS_CLOCKS = base.BUS_CLOCKS + (("link_clk", 1000 / LINK_CLK_MHZ),)

# net of each used PLL output clkc[0..4] (None = no load), before its global buffer
PLL_NETS = {
    "pll3": ("clk_10m_pre", "clk_adc_out_pre", "clk_lcd_out_pre", "clk_125_pre", "clk_lcd_pix_pre"),
    "pll0": ("pll0_fb_pre", None, "clk_lane_fast_pre", "clk_lane_word_pre", None),
}

# global clock buffers: instance -> (input net, output net)
GCLKS = (
    ("gclk_clk_in", "clk_in_pad", "clk_in_ref"),                      # `ref`: runs without a PLL
    ("gclk_clk_10m", "clk_10m_pre", "clk_10m"),                       # PLL3 feedback
    ("gclk_clk_125", "clk_125_pre", "clk_125"),                       # `core`
    ("gclk_clk_lcd_out", "clk_lcd_out_pre", "clk_lcd_out"),           # lcd_pclk pad
    ("gclk_clk_lcd_pix", "clk_lcd_pix_pre", "clk_lcd_pix"),           # `lcd`
    ("gclk_clk_adc_out", "clk_adc_out_pre", "clk_adc_out"),           # `adc_out`
    ("gclk_pll0_fb", "pll0_fb_pre", "pll0_fb"),                       # PLL0 feedback
    ("gclk_clk_lane_fast", "clk_lane_fast_pre", "clk_lane_fast"),     # `lane_fast`
    ("gclk_clk_lane_word", "clk_lane_word_pre", "clk_lane_word"),     # `lane_word`
)
# the clock domains that several parts of the chip share, all defined in chip.py
DOMAIN_CLOCK = {"core": "clk_125", "lcd": "clk_lcd_pix"}
# clock domains of the converter link, none with a reset: the clocks of PLL0 come and go with the
# ADC side
LINK_CLOCK = {"adc_out": "clk_adc_out", "lane_fast": "clk_lane_fast", "lane_word": "clk_lane_word"}
LANE_PAD_DOMAIN = "lane_word"            # word clock of the 1:4 registers in the lane pads

# What the routed lanes must leave of a lane bit (common/flow/lane_windows.py). The firmware searches
# the capture delay in the ADC, 8 values, and takes the middle of the good ones; `good` neighbouring
# values must fit on all lanes: 2, the least that the page accepts (decision 4), because with one
# value a drift of the delay by half a step or less is an error on a lane.
# HYPOTHESIS: the 8 values are one lane bit, so a value is 0.25 ns and the limit 0.5 ns; a sweep of the
# delay on an instrument would show it
LANE_SEARCH = SimpleNamespace(clock="lane_fast", lanes=converter_pads.LANES, steps=8, good=2)
