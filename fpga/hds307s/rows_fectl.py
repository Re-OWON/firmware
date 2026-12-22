# Register rows: front-end control window 0x40-0x4F (channel enables, relays, offsets, DMM aux, buzzer).
# The backlight row 0xAD is a base row (rows_base.py).
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting
DMM_AUX_FIELDS = (("power", 0, 1), ("pattern", 1, 1))   # dmm_aux (docs/29-dmm)
FE_FIELDS = (("coupling", 0, 2), ("atten", 2, 1), ("bw_limit", 3, 1), ("gain", 4, 3))   # fe_ch1 / fe_ch2 write slices

ROWS = [
    Row(0x40, "ch_enable", "W", 2,
        sinks=(setting("fectl", "ch_enable", pos=0), setting("trigger", "ch_enable", pos=8), setting("xy", "ch_enable", pos=8)),
        doc=("[0] CH1, [1] CH2")),
    Row(0x41, "fe_ch1", "W", 7,
        fields=FE_FIELDS, sinks=(setting("frontend", "fe_ch1", pos=3), setting("fectl", "fe_ch1", pos=1)),
        doc=("[1:0] coupling (2 = GND, 1 = DC, 0 = AC: the stock firmware maps channel setting 0/1/2 to code "
             "1/0/2, ../docs/10 0x29 row, FW 0x08012A54; setting names DC/AC/Ground by menu order, docs/28: "
             "HYPOTHESIS until TODO COUPLING-AC-UNIT), [2] attenuator relay, [3] bandwidth limit, [6:4] gain "
             "code (which relay belongs to which channel: HYPOTHESIS, docs/09); packed because the firmware "
             "always writes a channel's front end at once and all fields apply immediately (docs/40)")),
    Row(0x42, "fe_ch2", "W", 7,
        fields=FE_FIELDS, sinks=(setting("frontend", "fe_ch2", pos=4), setting("fectl", "fe_ch2", pos=2)),
        doc=Follows(0x41)),
    Row(0x43, "offset_ch1", "W", 16,
        sinks=(setting("fectl", "offset_ch1", pos=3),),
        doc=("offset DAC PWM high count")),
    Row(0x44, "offset_ch2", "W", 16,
        sinks=(setting("fectl", "offset_ch2", pos=4),),
        doc=Follows(0x43)),
    Row(0x45, "dmm_aux", "W", 2,
        fields=DMM_AUX_FIELDS, sinks=(setting("fectl", "dmm_aux", pos=5),),
        doc=("[0] DMM power, [1] DMM pattern line (docs/29-dmm)")),
    Row(0x46, "buzzer", "W", 1,
        sinks=(setting("fectl", "buzzer", pos=6),),
        doc=("[0] 2 kHz tone")),
]
