# Register rows: front-end control window 0xA0-0xAF (channel enables, relays, offsets, DMM aux,
# buzzer). The backlight row 0xAD is a base row (rows_base.py). Assembled with the other row files
# by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting

ROWS = [
    Row(0xA0, "ch_enable", "W",
        sinks=(setting("fectl", "ch_enable"), setting("trigger", "ch_enable"), setting("xy", "ch_enable")),
        doc=("[0] CH1, [1] CH2")),
    Row(0xA1, "fe_ch1", "W",
        packed="FeRow", sinks=(setting("frontend", "fe_ch1"), setting("fectl", "fe_ch1")),
        doc=("[1:0] coupling (2 = GND, 1 = DC, 0 = AC: the stock firmware maps channel setting "
             "0/1/2 to code "
             "1/0/2; setting names DC/AC/Ground by menu order, docs/28; "
             "DC and AC confirmed on the unit by the read-back of `:CH1:COUPling?` and the "
             "measured offset), "
             "[2] attenuator relay, [3] bandwidth limit, [6:4] gain code (which relay belongs to "
             "which channel: HYPOTHESIS, docs/09); packed because the firmware "
             "always writes a channel's front end at once and all fields apply immediately "
             "(docs/40)")),
    Row(0xA2, "fe_ch2", "W",
        packed="FeRow", sinks=(setting("frontend", "fe_ch2"), setting("fectl", "fe_ch2")),
        doc=Follows(0xA1)),
    Row(0xA3, "offset_ch1", "W",
        sinks=(setting("fectl", "offset_ch1"),),
        doc=("offset DAC PWM high count")),
    Row(0xA4, "offset_ch2", "W",
        sinks=(setting("fectl", "offset_ch2"),),
        doc=Follows(0xA3)),
    Row(0xA5, "dmm_aux", "W",
        packed="DmmAuxRow", sinks=(setting("fectl", "dmm_aux"),),
        doc=("[0] DMM power, [1] DMM pattern line (the stock DMM reference)")),
    Row(0xA6, "buzzer", "W",
        sinks=(setting("fectl", "buzzer"),),
        doc=("[0] 2 kHz tone")),
]
