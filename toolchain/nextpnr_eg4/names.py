#!/usr/bin/env python3
"""The clock names of the decoded image, for prjeagle.verilog --names: {output of a PLL or clock gate: net name}.
A clock gate (EG_PHY_CSB) between the PLL and the capture loads takes the name clk_cap125_ps that the benches and the timing
analysis use; the PLL output that feeds it is then clk_cap125_ps_pll. A decode without the gate keeps the name on the PLL.
  names.py OUT NLDIR      writes OUT and prints its path; NLDIR = the decode (its cells.json tells whether csb0 is there)"""
import json
import sys

CLOCKS = {"pll0.clkc_0": "pll0_fb", "pll0.clkc_1": "clk_cap125_ps", "pll0.clkc_3": "pll0_c3", "pll3.clkc_0": "clk_10m",
          "pll3.clkc_2": "clk_lcd_out", "pll3.clkc_3": "clk_125_pll0ref", "pll3.clkc_4": "clk_lcd_pix"}
GATED = {"pll0.clkc_1": "clk_cap125_ps_pll", "csb0.clko": "clk_cap125_ps"}

out, nl = sys.argv[1:]
with open(nl + "/cells.json") as f:
    gate = json.load(f).get("csb0", {}).get("type") == "CSB"
with open(out, "w") as f:
    json.dump({**CLOCKS, **(GATED if gate else {})}, f, indent=0, sort_keys=True)
print(out)
