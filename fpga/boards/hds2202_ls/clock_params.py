# Clocks of the HDS2202 board (docs/developer/51-lvds-board-2202.md, "Clocks"): PLL3 and the core as on
# ../hds2102_ls; PLL0 has its reference at twice the rate and a clock of its own for the 4-bit words of
# the lane pads. The numbers of PLL0 are in ../lvds_pads_2202, whose test design proves them.
from ..hds2102_ls import clock_params as base
from ..lvds_pads_2202 import clock_params as link

CLK_IN_MHZ, LINK_CLK_MHZ = base.CLK_IN_MHZ, link.LINK_CLK_MHZ

# C1 has no load on this board: it runs at 125 MHz, phase 4, as in the reference image of the board
# (pll_reference.py), so that no setting of PLL3 is without an example on it
PLL3_PARAMS = dict(base.PLL3_PARAMS, CLKC1_CPHASE=4, CLKC1_DIV=4)
PLL0_PARAMS = link.PLL0_PARAMS

PLL_REFERENCE, PHASE_STEP_PLL, CORE_PERIODS_NS = base.PLL_REFERENCE, base.PHASE_STEP_PLL, base.CORE_PERIODS_NS
# clocks that come from a pin besides clk_in: (pin, shortest period in ns)
BUS_CLOCKS = tuple(row for row in base.BUS_CLOCKS if row[0] != PLL_REFERENCE["pll0"]) + link.BUS_CLOCKS

# net of each used PLL output clkc[0..4] (None = no load), before its global buffer
PLL_NETS = {"pll3": tuple(None if net == "clk_adc_out_pre" else net for net in base.PLL_NETS["pll3"]),
            "pll0": link.PLL_NETS["pll0"]}
# global clock buffers: instance -> (input net, output net): of every PLL output with a load, and of clk_in
_LOADED = {net for nets in PLL_NETS.values() for net in nets if net}
GCLKS = tuple(row for row in base.GCLKS if row[1] in _LOADED | {"clk_in_pad"}) \
    + tuple(row for row in link.GCLKS if row[1] in _LOADED and row not in base.GCLKS)

DOMAIN_CLOCK = base.DOMAIN_CLOCK
# clock domains of the converter link, none with a reset
LINK_CLOCK = {domain: net for domain, net in link.LINK_CLOCK.items() if domain != "adc_out"}
LANE_PAD_DOMAIN = "lane_pad"             # word clock of the 1:4 registers in the lane pads
LANE_SEARCH = base.LANE_SEARCH
