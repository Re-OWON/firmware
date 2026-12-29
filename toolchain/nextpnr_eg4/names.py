#!/usr/bin/env python3
"""Decoder net names for images with the sleep_ctl clock gates (reference RTL ../fpga/rtl/sleep_ctl.v): toolchain/data/net_names.json
plus the overlay below, written to OUT (printed, for `--names $(names.py OUT)`). The two EG_PHY_CSB outputs (decoded
cells csb0 / csb1, pinned by BEL attributes in sleep_ctl.v) drive every capture load, so csb0 carries the name
the testbenches, cosims and STA expect (clk_cap125_ps); the PLL output feeding it gets *_pll. There is no DAC clock output
any more (PLL0 clkc_2 has no load; the generator and the DAC pads run on the capture clock).
With NLDIR the overlay is applied for the CSB cell the decode (NLDIR/cells.json) has (csb0 = capture clock); a decode
without one keeps the shared name (pll0.clkc_1 = clk_cap125_ps).
  names.py OUT [NLDIR]"""
import json
import sys
OVERLAY = {"pll0.clkc_1": "clk_cap125_ps_pll", "csb0.clko": "clk_cap125_ps"}
n = json.load(open("toolchain/data/net_names.json"))
if len(sys.argv) < 3:
    n.update(OVERLAY)     # (no NLDIR: the caller's decode always has both CSB cells)
else:                     # per decoded CSB site: an image without the capture-clock gate keeps the shared name
    cells = json.load(open(sys.argv[2] + "/cells.json"))
    if cells.get("csb0", {}).get("type") == "CSB":
        n.update(OVERLAY)
json.dump(n, open(sys.argv[1], "w"), indent=0, sort_keys=True)
print(sys.argv[1])
