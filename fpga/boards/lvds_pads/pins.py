# Ports of lvds_pads.v and their pad settings, from the classes of pad_classes.py. The balls are in pins.csv.
from ..hds307s import pins as base
from ..pad_classes import LVDS_IN, LVDS_OUT, OUT33_SLOW, PAD_KEYS, PAD_MODE, PIN_FILE_KEYS, UNSET  # noqa: F401 (BOARD.pins)

# net, direction, class, SRMODE: ASYNC where the pad has an IO register
PINS = (
    ("clk_in", "i", base.pad_table()["clk_in"], UNSET),
    ("link_clk", "i", LVDS_IN, UNSET),
    *(("lvds_lane%d" % n, "i", LVDS_IN, "ASYNC") for n in range(16)),
    ("lvds_clk_out0", "o", LVDS_OUT, "ASYNC"),
    ("lvds_clk_out1", "o", LVDS_OUT, "ASYNC"),
    ("parity", "o", OUT33_SLOW, UNSET),
    ("clock_toggles", "o", OUT33_SLOW, UNSET),
)


def pad_table():
    """net -> {MODE, key: value} of every port; an absent or UNSET key = no term"""
    return {net: dict(keys, MODE=PAD_MODE[d], SRMODE=srmode) for net, d, keys, srmode in PINS}
