# Register rows: pad layer rows (pads.py, clocks.py): sleep 0xB9 and the capture phase rows 0xE0 / 0xE1.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, command

SLEEP = [
    Row(0xB9, "sleep", "W", 2,
        caps="sleep", sinks=(setting("top", "sleep", pos=1),),
        fields=(("sleep_adc", 0, 1), ("sleep_dac", 1, 1)),
        doc=("sleep: bit 0 holds the ADC clock pads (adc_clk0 / adc_clk1) low, bit 1 the DAC clock pad low; a write of "
             "0 restores both. A settings register like the others (taken by the pad layer pads.py): the core clock never "
             "stops, so the write that wakes is taken like any other write (none is while a PLL is unlocked); bit 2 (core clock stop) is not built (no global-buffer CE "
             "timing / sim model in the toolchain); write-only, reads 0")),
]

CAPTURE = [
    Row(0xE0, "cap_phase", "W", 9,
        sinks=(setting("top", "cap_phase", pos=0),),
        doc=("absolute PLL capture phase and the strobe that moves it there (docs/43); the fw stores the "
             "settled phase keyed on image id 0xBE + build 0x06 + caps 0x05, a key mismatch or an old record "
             "scans (mcu/settings/src/lib.rs:57, V2231)")),
    Row(0xE1, "cmd_cap_phase", "S", 16,
        sinks=(command("top"),),
        doc=Follows(0xE0)),
]

ROWS = SLEEP + CAPTURE
