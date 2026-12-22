# Register rows: statistics window 0xEF-0xFF.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, status, command

ROWS = [
    Row(0xEF, "cmd_stats_snap", "S", 16,
        sinks=(command("stats"),),
        doc=("latches all stats rows of both channels at once (one counter window for both); the reads "
             "themselves have no side effect")),
    Row(0xF4, "events_hi_ch1", "R", 16,
        sinks=(status("stats", "events_ch1", pos=7, word=1, width=26),),
        doc=("stats rows (docs/37); rows read the last snapshot, 0 before the first strobe")),
    Row(0xF5, "events_lo_ch1", "R", 16,
        sinks=(status("stats", "events_ch1", pos=7, width=26),),
        doc=Follows(0xF4)),
    Row(0xF6, "ticks_hi_ch1", "R", 16,
        sinks=(status("stats", "ticks_ch1", pos=8, word=1, width=27),),
        doc=Follows(0xF4)),
    Row(0xF7, "ticks_lo_ch1", "R", 16,
        sinks=(status("stats", "ticks_ch1", pos=8, width=27),),
        doc=Follows(0xF4)),
    Row(0xFC, "events_hi_ch2", "R", 16,
        sinks=(status("stats", "events_ch2", pos=9, word=1, width=26),),
        doc=("rows read the last snapshot, 0 before the first strobe")),
    Row(0xFD, "events_lo_ch2", "R", 16,
        sinks=(status("stats", "events_ch2", pos=9, width=26),),
        doc=Follows(0xFC)),
    Row(0xFE, "ticks_hi_ch2", "R", 16,
        sinks=(status("stats", "ticks_ch2", pos=10, word=1, width=27),),
        doc=Follows(0xFC)),
    Row(0xFF, "ticks_lo_ch2", "R", 16,
        sinks=(status("stats", "ticks_ch2", pos=10, width=27),),
        doc=Follows(0xFC)),
]
