# Register rows: XY window 0xD0-0xD7.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting

ROWS = [
    Row(0xD0, "xy_on", "W", 1,
        sinks=(setting("xy", "xy_on", pos=0),),
        doc=("[0] XY display; xy has its own reader on the record (both channels, whole record), no window "
             "registers")),
    Row(0xD1, "xy_off_ch1", "W", 16,
        sinks=(setting("xy", "xy_off_ch1", pos=1),),
        doc=("XY mapping, same y model as the trace render (docs/38)")),
    Row(0xD2, "xy_scale_ch1", "W", 16,
        sinks=(setting("xy", "xy_scale_ch1", pos=2),),
        doc=Follows(0xD1)),
    Row(0xD3, "xy_pos_ch1", "W", 16,
        sinks=(setting("xy", "xy_pos_ch1", pos=3),),
        doc=Follows(0xD1)),
    Row(0xD4, "xy_off_ch2", "W", 16,
        sinks=(setting("xy", "xy_off_ch2", pos=4),),
        doc=Follows(0xD1)),
    Row(0xD5, "xy_scale_ch2", "W", 16,
        sinks=(setting("xy", "xy_scale_ch2", pos=5),),
        doc=Follows(0xD1)),
    Row(0xD6, "xy_pos_ch2", "W", 16,
        sinks=(setting("xy", "xy_pos_ch2", pos=6),),
        doc=Follows(0xD1)),
]
