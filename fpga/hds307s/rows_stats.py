# Register rows: statistics window 0xF0-0xFB.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, status, command

ROWS = [
    Row(0xF0, "cmd_stats_snap", "S",
        sinks=(command("stats"),),
        doc=("latches all stats rows of both channels at once (one counter window for both); the "
             "reads "
             "themselves have no side effect")),
    Row(0xF2, "events_lo_ch1", "R",
        sinks=(status("stats", "events_ch1"),),
        doc=("stats rows (docs/37); ticks_hi [10:0] = ticks, [14:11] = latches, the count of latched "
             "pairs modulo 16; rows read the last snapshot, 0 before the first strobe")),
    Row(0xF3, "events_hi_ch1", "R",
        sinks=(status("stats", "events_ch1"),),
        doc=Follows(0xF2)),
    Row(0xF4, "ticks_lo_ch1", "R",
        sinks=(status("stats", "ticks_ch1"), status("stats", "latches_ch1", lsb=27)),
        doc=Follows(0xF2)),
    Row(0xF5, "ticks_hi_ch1", "R",
        sinks=(status("stats", "ticks_ch1"), status("stats", "latches_ch1", lsb=27)),
        doc=Follows(0xF2)),
    Row(0xF6, "events_lo_ch2", "R",
        sinks=(status("stats", "events_ch2"),),
        doc=("as the rows of CH1; rows read the last snapshot, 0 before the first strobe")),
    Row(0xF7, "events_hi_ch2", "R",
        sinks=(status("stats", "events_ch2"),),
        doc=Follows(0xF6)),
    Row(0xF8, "ticks_lo_ch2", "R",
        sinks=(status("stats", "ticks_ch2"), status("stats", "latches_ch2", lsb=27)),
        doc=Follows(0xF6)),
    Row(0xF9, "ticks_hi_ch2", "R",
        sinks=(status("stats", "ticks_ch2"), status("stats", "latches_ch2", lsb=27)),
        doc=Follows(0xF6)),
    Row(0xFA, "extremes_ch1", "R",
        sinks=(status("stats", "extremes_ch1"),),
        doc=("signal extremes of the last finished level block of 268 ms (docs/37): [15:8] "
             "maximum, [7:0] minimum, signed codes; a block without a sample reads 0. Rows read "
             "the last snapshot, 0 before the first strobe")),
    Row(0xFB, "extremes_ch2", "R",
        sinks=(status("stats", "extremes_ch2"),),
        doc=Follows(0xFA)),
]
