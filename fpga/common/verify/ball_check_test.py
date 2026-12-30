#!/usr/bin/env python3
"""Host test of fpga/common/ball_check.py on the board hds2102_ls (standard library, any cwd).
Fault it catches: an image that drives a ball which the converter, the oscillator or the processor
of the board drives as well, which can damage the instrument. The board as it is has none; the lane
on ball B3 turned into an output or a bidirectional pin is named.
Last line BALL_CHECK_TEST PASS|FAIL, exit code 0|1."""
import os
import sys
from types import SimpleNamespace

os.environ["HDS_BOARD"] = "hds2102_ls"
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
from boards import BOARD  # noqa: E402
from common.ball_check import driven_inputs  # noqa: E402

NET = "lane_a0"


def with_direction(net, direction):
    """the board with one pin turned to `direction`"""
    pins = tuple((n, direction if n == net else d) for n, d in BOARD.pins.PINS)
    return SimpleNamespace(pins_csv=BOARD.pins_csv,
                           pins=SimpleNamespace(PINS=pins, INPUT_BALLS=BOARD.pins.INPUT_BALLS))


bad = []
if len(BOARD.pins.INPUT_BALLS) != 52:
    bad.append("%d balls instead of 52" % len(BOARD.pins.INPUT_BALLS))
for name, board, want in (("board", BOARD, []),
                          ("B3 output", with_direction(NET, "o"), [NET + " (B3)"]),
                          ("B3 bidirectional", with_direction(NET, "io"), [NET + " (B3)"])):
    got = driven_inputs(board)
    if got != want:
        bad.append("%s: %s instead of %s" % (name, got, want))
print("\n".join(bad + ["BALL_CHECK_TEST " + ("FAIL" if bad else "PASS")]))
sys.exit(1 if bad else 0)
