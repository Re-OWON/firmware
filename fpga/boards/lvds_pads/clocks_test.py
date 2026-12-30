#!/usr/bin/env python3
"""The PLL settings and buffers written in lvds_pads.v equal those of clock_params.py, for each board whose
clocks it can have; else the test design would prove another PLL than the one of the chip. Reads the files,
writes nothing (any cwd, no argument). Exit code 0 = equal, 1 = a difference."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "../.."))
from boards.lvds_pads import clock_params as params_2102  # noqa: E402
from boards.lvds_pads_2202 import clock_params as params_2202  # noqa: E402

text = open(os.path.join(HERE, "lvds_pads.v")).read()
rc = 0
# the board and which part of an `ifdef HDS2202 its build takes
for board, clock_params, part in (("lvds_pads", params_2102, r"\2"), ("lvds_pads_2202", params_2202, r"\1")):
    source = re.sub(r"`ifdef HDS2202\n(.*?)`else\n(.*?)`endif\n", part, text, flags=re.S)
    found = {name: {k: v.strip('"') for k, v in re.findall(r"\.(\w+)\(([^()]*)\)", params)}
             for params, name in re.findall(r"EG_PHY_PLL #\((.*?)\n  \) (\w+) \(", source, re.S)}
    want = {pll: {k: str(v) for k, v in params.items()}
            for pll, params in (("pll3", clock_params.PLL3_PARAMS), ("pll0", clock_params.PLL0_PARAMS))}
    buffers = tuple(re.findall(r"EG_PHY_GCLK (\w+) \(\.clki\((\w+)\), \.clko\((\w+)\)\);", source))
    faults = [pll for pll in sorted(set(found) | set(want)) if found.get(pll) != want.get(pll)]
    faults += ["global clock buffers"] * (buffers != clock_params.GCLKS)
    print("%s clocks: %s" % (board, "DIFFERENT from clock_params.py: " + ", ".join(faults)
                             if faults else "equal to clock_params.py"))
    rc |= bool(faults)
sys.exit(rc)
