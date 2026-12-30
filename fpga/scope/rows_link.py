# Register rows: window 0xE0-0xEF of a board with a serial link to the ADC (BOARD.has_link). An image
# for another board has none of them. Meaning of every row: docs/developer/50-lvds-board.md, "Rows
# added to interface v3". The write rows and strobes go over the write stream: their registers are in
# link.py, the facade keeps none. Assembled with the other row files by regmap_v3.py (the one
# table; Row notes: regtypes.py).
from boards import BOARD
from common.clock_table import DOMAIN_MHZ
from common.regtypes import Row, See, status, stream

_WHERE = See("docs/developer/50-lvds-board.md")

# pad words in one word of `lane_word`: 1, or 2 on a board whose lane pads have a clock of twice the rate
PAD_WORDS = round(DOMAIN_MHZ[BOARD.clock_params.LANE_PAD_DOMAIN] / DOMAIN_MHZ["lane_word"]) if BOARD.has_link else 1


def _written(addr, name, width=16, packed=""):
    return Row(addr, name, "W", width, packed=packed, sinks=(stream("link"),), doc=_WHERE)


def _read(addr, name, *fields):
    """fields: a field of LinkStatus, or (field, lsb)"""
    sinks = tuple(status("link", f) if isinstance(f, str) else status("link", f[0], lsb=f[1]) for f in fields)
    return Row(addr, name, "R", sinks=sinks, doc=_WHERE)


ROWS = [
    _written(0xE0, "link_ctl", 4, packed="LinkCtlRow"),
    _read(0xE1, "link_status", "pll0_locked", ("lock_lost", 1), ("slip", 2), ("s24_busy", 3), ("s32_busy", 4)),
    _written(0xE2, "lane_pick", 7, packed="LanePickPairedRow" if PAD_WORDS == 2 else "LanePickRow"),
    _written(0xE3, "cmd_lane_clear"),          # any word
    _written(0xE4, "setup24_lo"),
    _written(0xE5, "setup24_hi", 10, packed="Setup24HiRow"),
    _written(0xE6, "setup32_lo"),
    _written(0xE7, "setup32_hi"),
    _written(0xE8, "cmd_lane_snap"),           # any word
    _read(0xE9, "lane_snap_0", "lane_snap"),
    _read(0xEA, "lane_snap_1", "lane_snap"),
    _read(0xEB, "lane_snap_2", "lane_snap"),
    _read(0xEC, "lane_snap_3", "lane_snap"),
    _read(0xED, "lane_align_a", "lane_align_a"),
    _read(0xEE, "lane_align_b", "lane_align_b"),
    _read(0xEF, "link_rate", "link_rate"),
]
