# Register rows: front-end control window 0xA0-0xAF (channel enables, relays, offsets, DMM aux,
# buzzer), and the display word 0xFC. The backlight row 0xAD is a base row (rows_base.py). Assembled
# with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, stream

ROWS = [
    Row(0xA0, "ch_enable", "W",
        sinks=(setting("fectl", "ch_enable"), setting("trigger", "ch_enable"), setting("xy", "ch_enable")),
        doc=("[0] CH1, [1] CH2")),
    Row(0xA1, "fe_ch1", "W",
        packed="FeRow", sinks=(setting("frontend", "fe_ch1"), setting("fectl", "fe_ch1")),
        doc=("[1:0] coupling (2 = GND, 1 = DC, 0 = AC: the firmware maps the channel setting 0/1/2 "
             "= DC/AC/Ground to code 1/0/2; "
             "DC and AC confirmed on the unit by the read-back of `:CH1:COUPling?` and the "
             "measured offset), "
             "[2] attenuator relay, [3] bandwidth limit, [6:4] gain code; packed because the "
             "firmware always writes a channel's front end at once and all fields apply "
             "immediately (docs/40). HYPOTHESIS: each row reaches the relays of its own channel "
             "(docs/reverse-engineering/09-fpga-pinout.md, section Control outputs); a change of one row that moves "
             "the signal of that channel alone would prove it")),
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
        doc=("[0] DMM power, [1] DMM pattern line (docs/developer/40-fectl.md, section Contract)")),
    Row(0xA6, "buzzer", "W",
        sinks=(setting("fectl", "buzzer"),),
        doc=("[0] 2 kHz tone")),
    Row(0xFC, "display_word", "W",
        sinks=(stream("fectl"),),
        doc=("one frame on the serial bus of the display controller: [14:8] address, [7:0] value; "
             "55 us per frame. Nothing is sent for a word with [15] = 1 or an address 0x60 to "
             "0x7F, or while a frame runs (docs/developer/40-fectl.md)")),
]
