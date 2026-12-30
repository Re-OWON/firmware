#!/usr/bin/env python3
"""Host test of the lane rule lane_windows.py on the lane lines of lane_report_fakes.py. A wrong PASS is
an image that loses lane bits of the converter: wrong samples on the screen. Reads and writes no file.
Last line LANE_WINDOWS_TEST PASS|FAIL, exit code 0 = PASS."""
import os
import sys
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "../..")]
from boards.hds2102_ls.clock_params import LANE_SEARCH  # noqa: E402
from lane_report_fakes import lane_rows  # noqa: E402
import lane_windows  # noqa: E402

NET = "clk_lcd_out"
SEARCH = SimpleNamespace(lanes=LANE_SEARCH.lanes, steps=8, good=2)
bad = []


def case(name, mhz, passes, *want, rows=None):
    """the verdict on the rows at this rate of the bit clock, and the texts that have to be in it"""
    lines, faults = lane_windows.judge(SEARCH, (NET,), mhz, "".join(rows or lane_rows(SEARCH.lanes, NET)))
    text = "\n".join(lines + faults)
    good = (bool(lines), bool(faults)) == (passes, not passes) and all(w in text for w in want)
    print("%s %s" % ("ok  " if good else "FAIL", name) + ("" if good else "\n     | " + text))
    if not good:
        bad.append(name)


def void(row):
    port, pad = row.split()[2:4]
    return "IOREG EDGES VOID %s %s clk %s: the SDF has no clock route of every register on this net\n" % (port, pad, NET)


used = "setup -0.445 (lane_a1) + hold 1.227 (lane_a0) - shared clock band 0.091 = 0.691"
report = lane_rows(SEARCH.lanes, NET)
case("routed lanes at 500 Mbit/s", 250, True, used, "leave 1.309 ns", "limit 0.500 ns")
case("routed lanes at 1 Gbit/s", 500, True, used, "leave 0.309 ns", "limit 0.250 ns")
case("one lane 0.100 ns late at 1 Gbit/s", 500, False, "setup -0.345 (lane_b2)", "leave 0.209 ns",
     rows=lane_rows(SEARCH.lanes, NET, late={"lane_b2": 0.1}))
case("a report without the line of one lane", 250, False, "lane lane_a3 (pad_iol4_r_x40y14_2) has no line IOREG EDGES",
     rows=[row for row in report if not row.startswith("IOREG EDGES lane_a3 ")])
case("a report of a tool without these lines", 250, False, "lane lane_a0 (pad_iol4_r_x40y2_0) has no line IOREG EDGES",
     rows=[row for row in report if row.startswith("IOREG IN")])
case("a report without the clock route", 250, False, "lane lane_a0: IOREG EDGES VOID: the SDF has no clock route",
     rows=[void(row) if row.startswith("IOREG EDGES") else row for row in report])
print("LANE_WINDOWS_TEST " + ("FAIL" if bad else "PASS"))
sys.exit(bool(bad))
