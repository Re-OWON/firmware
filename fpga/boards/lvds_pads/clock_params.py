# Clocks of the test design: the PLLs, outputs and global clock buffers of the board with the LVDS
# converter link, without what the design has no pin for: the output for the display clock pad and
# the write strobe of the bus. lvds_pads.v holds the same PLL settings; clocks_test.py compares them.
from ..hds2102_ls import clock_params as board

CLK_IN_MHZ = board.CLK_IN_MHZ
PLL3_PARAMS, PLL0_PARAMS = board.PLL3_PARAMS, board.PLL0_PARAMS
PLL_REFERENCE, PHASE_STEP_PLL, CORE_PERIODS_NS = board.PLL_REFERENCE, board.PHASE_STEP_PLL, board.CORE_PERIODS_NS
BUS_CLOCKS = tuple(row for row in board.BUS_CLOCKS if row[0] == board.PLL_REFERENCE["pll0"])
_NO_PIN = "clk_lcd_out_pre"
PLL_NETS = {pll: tuple(None if net == _NO_PIN else net for net in nets) for pll, nets in board.PLL_NETS.items()}
GCLKS = tuple(row for row in board.GCLKS if row[1] != _NO_PIN)
DOMAIN_CLOCK, LINK_CLOCK, LANE_SEARCH = board.DOMAIN_CLOCK, board.LINK_CLOCK, board.LANE_SEARCH
