# Register rows: pad layer rows (pads.py, clocks.py): sleep 0xB9 and the capture phase rows 0xB0 /
# 0xB1, which only a board with a phase stepper has. Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from common.regtypes import Row, Follows, setting, command

SLEEP = [
    Row(0xB9, "sleep", "W",
        sinks=(setting("top", "sleep"),),
        packed="SleepRow",
        doc=("sleep: bit 0 holds the ADC clock pads (adc_clk0 / adc_clk1) low, bit 1 the DAC clock "
             "pad low; a write of "
             "0 restores both. A settings register like the others (taken by the pad layer "
             "pads.py): the core clock never "
             "stops, so the write that wakes is taken like any other write (none is while a PLL is "
             "unlocked); bit 2 (core clock stop) is not built (no global-buffer CE "
             "timing / sim model in the toolchain); write-only, reads 0")),
]

CAPTURE = [
    Row(0xB0, "cap_phase", "W",
        sinks=(setting("top", "cap_phase"),),
        doc=("absolute PLL capture phase and the strobe that moves it there (docs/43); the fw "
             "stores the "
             "settled phase keyed on image_id + build + image_kind, a key mismatch or an old "
             "record "
             "scans (mcu/settings)")),
    Row(0xB1, "cmd_cap_phase", "S",
        sinks=(command("top"),),
        doc=Follows(0xB0)),
]
