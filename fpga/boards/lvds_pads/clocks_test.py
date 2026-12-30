#!/usr/bin/env python3
"""The PLL settings and buffers written in lvds_pads.v equal those of clock_params.py; else the test design would
prove another PLL than the one of the chip. Reads both files, writes nothing (any cwd, no argument).
Exit code 0 = equal, 1 = a difference."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
os.environ["HDS_BOARD"] = "lvds_pads"
sys.path.insert(0, os.path.join(HERE, "../.."))
from boards import BOARD  # noqa: E402

text = open(os.path.join(HERE, "lvds_pads.v")).read()
found = {name: {k: v.strip('"') for k, v in re.findall(r"\.(\w+)\(([^()]*)\)", params)}
         for params, name in re.findall(r"EG_PHY_PLL #\((.*?)\n  \) (\w+) \(", text, re.S)}
want = {pll: {k: str(v) for k, v in params.items()} for pll, params in (("pll3", BOARD.clock_params.PLL3_PARAMS), ("pll0", BOARD.clock_params.PLL0_PARAMS))}
buffers = tuple(re.findall(r"EG_PHY_GCLK (\w+) \(\.clki\((\w+)\), \.clko\((\w+)\)\);", text))
faults = [pll for pll in sorted(set(found) | set(want)) if found.get(pll) != want.get(pll)]
faults += ["global clock buffers"] * (buffers != BOARD.clock_params.GCLKS)
print("lvds_pads clocks: %s" % ("DIFFERENT from clock_params.py: " + ", ".join(faults) if faults else "equal to clock_params.py"))
sys.exit(1 if faults else 0)
