# Chip pins of the HDS2202 board: those of ../hds2102_ls without the two clock outputs to the ADC;
# the balls are in pins.csv (docs/reverse-engineering/devices/board-pins.md, column 1A8279E0).
from ..hds2102_ls import pins as base
from ..hds2102_ls.pins import (INPUT_BALLS, LANE_NETS, LVDS_INPUTS, OUT33_SLOW, PAD_CLK, PAD_KEYS,  # noqa: F401 (part of BOARD.pins)
                               PAD_MODE, PIN_FILE_KEYS, UNSET, pad_clk_text)

LVDS_OUTPUTS = ()                        # the ADC has its sample clock from a clock chip of the board
PINS = tuple((net, d) for net, d in base.PINS if net not in base.LVDS_OUTPUTS)
NET_COUNT = 120   # entries of PINS

# pads with an IO register
SRMODE_ASYNC = base.SRMODE_ASYNC - set(base.LVDS_OUTPUTS)


def pad_table():
    """net -> {MODE, key: value} of every net of PINS; an absent or UNSET key = no term"""
    rows = base.pad_table()
    # ball R5 is a slow 3.3 V output on this board
    rows["line_r5"] = dict(OUT33_SLOW, MODE=PAD_MODE["o"], SRMODE=UNSET)
    out = {net: rows[net] for net, _ in PINS}
    assert SRMODE_ASYNC <= set(out) and len(out) == NET_COUNT
    return out
