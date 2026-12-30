# The test design of ../lvds_pads with the clocks of the HDS2202 board: its reference on link_clk has twice
# the rate, PLL0 feeds back its bit clock and has a clock of its own for the 4-bit words of the lanes.
# Top module, pads and balls are those of lvds_pads; HDS_BOARD=lvds_pads_2202 for its build.sh.
from types import SimpleNamespace

from ..lvds_pads import BOARD as PADS
from . import clock_params, pll_reference

BOARD = SimpleNamespace(**{**vars(PADS), "clock_params": clock_params, "pll_reference": pll_reference})
