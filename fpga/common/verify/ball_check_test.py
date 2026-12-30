#!/usr/bin/env python3
"""Host test of the pins of the boards hds2102_ls and hds2202_ls and of fpga/common/ball_check.py
(standard library, any cwd). Fault it catches: an image that drives a ball which the converter, the
oscillator or the processor of the board drives as well, which can damage the instrument, or that
drives a ball with another output class than the board needs. The balls of each board are held
against its column of docs/reverse-engineering/devices/board-pins.md; the lane on ball B3 turned into
an output or a bidirectional pin is named. Last line BALL_CHECK_TEST PASS|FAIL, exit code 0|1."""
import csv
import os
import re
import sys
from types import SimpleNamespace

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from boards.hds2102_ls import BOARD as HDS2102  # noqa: E402
from boards.hds2202_ls import BOARD as HDS2202  # noqa: E402
from common.ball_check import driven_inputs  # noqa: E402

PAGE = os.path.join(ROOT, "docs/reverse-engineering/devices/board-pins.md")
NET = "lane_a0"
MODE_OF = {"IN": "I", "OUT": "O", "BI": "B"}               # mode in pins.csv -> first letter on the page
CLASS_OF = {("LVCMOS18", "4"): "a", ("LVCMOS33", "4"): "w", ("LVCMOS33", "8"): "f"}


def page_balls(image):
    """ball -> cell of the column of one image, without the balls it does not use"""
    with open(PAGE, encoding="utf-8") as page:
        rows = [[cell.strip() for cell in line.strip().strip("|").split("|")]
                for line in page.read().split("\n| Balls |", 1)[1].split("\n\n", 1)[0].splitlines()]
    column = rows[0].index(image) + 1        # the split took the cell "Balls" of the head
    return {ball: row[column] for row in rows[2:] for ball in row[0].split() if row[column] != "-"}


def differences(board, page):
    """one line per ball of the board whose direction or output class is not that of the page"""
    with open(board.pins_csv) as f:
        pins = list(csv.DictReader(f))
    out = []
    for pin in pins:
        want, mode = page.get(pin["ball"], "not used"), MODE_OF[pin["mode"]]
        kind = CLASS_OF.get((pin["iotype"], pin["drive"]), "") if mode == "O" else ""
        if not re.match(mode + kind, want):
            out.append("%s (%s) is %s%s, the page has %s" % (pin["net"], pin["ball"], mode, kind, want))
    return out


def with_direction(board, net, direction):
    """the board with one pin turned to `direction`"""
    pins = tuple((n, direction if n == net else d) for n, d in board.pins.PINS)
    return SimpleNamespace(pins_csv=board.pins_csv,
                           pins=SimpleNamespace(PINS=pins, INPUT_BALLS=board.pins.INPUT_BALLS))


def faults(board, image):
    page = page_balls(image)
    bad = differences(board, page)
    inputs = {ball for ball, cell in page.items() if cell.startswith("I")}
    if inputs != board.pins.INPUT_BALLS:
        bad.append("INPUT_BALLS and the page differ in %s" % " ".join(sorted(inputs ^ board.pins.INPUT_BALLS)))
    for name, tried, want in (("board", board, []),
                              ("B3 output", with_direction(board, NET, "o"), [NET + " (B3)"]),
                              ("B3 bidirectional", with_direction(board, NET, "io"), [NET + " (B3)"])):
        got = driven_inputs(tried)
        if got != want:
            bad.append("%s: %s instead of %s" % (name, got, want))
    return ["%s: %s" % (board.top, line) for line in bad]


lines = faults(HDS2102, "6B9C037A") + faults(HDS2202, "1A8279E0")
print("\n".join(lines + ["BALL_CHECK_TEST " + ("FAIL" if lines else "PASS")]))
sys.exit(1 if lines else 0)
