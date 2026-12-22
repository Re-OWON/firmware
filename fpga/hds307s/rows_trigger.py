# Register rows: trigger window 0x30-0x3F: force, source, slope, sweep, levels, time and holdoff, running means,
# trigger type.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, command

ROWS = [
    Row(0x30, "cmd_force", "S",
        sinks=(command("trigger"),),
        doc=("force a trigger")),
    Row(0x31, "trig_source", "W",
        sinks=(setting("trigger", "trig_source"),),
        doc=("trigger settings (docs/33)")),
    Row(0x32, "trig_slope", "W",
        sinks=(setting("trigger", "trig_slope"),),
        doc=Follows(0x31)),
    Row(0x33, "trig_sweep", "W",
        sinks=(setting("recorder", "trig_sweep"), setting("trigger", "trig_sweep")),
        doc=Follows(0x31)),
    Row(0x34, "trig_level_mode", "W",
        sinks=(setting("trigger", "trig_level_mode"),),
        doc=Follows(0x31)),
    Row(0x35, "trig_hi_ch1", "W",
        sinks=(setting("trigger", "trig_hi_ch1"),),
        doc=Follows(0x31)),
    Row(0x36, "trig_lo_ch1", "W",
        sinks=(setting("trigger", "trig_lo_ch1"),),
        doc=Follows(0x31)),
    Row(0x37, "trig_hi_ch2", "W",
        sinks=(setting("trigger", "trig_hi_ch2"),),
        doc=Follows(0x31)),
    Row(0x38, "trig_lo_ch2", "W",
        sinks=(setting("trigger", "trig_lo_ch2"),),
        doc=Follows(0x31)),
    Row(0x39, "trig_time_lo", "W",
        apply="high", sinks=(setting("trigger", "trig_time"),),
        doc=("32-bit time of types 1 / 2 / 4 (row 0x3F) in clocks of 8 ns (COMMIT: the write of 0x3A changes both words); type 6: "
             "the bit period (async, 16 .. 2^20 - 1) / idle unit (SPI, 4 .. 2^20 - 1) in clocks; I2C does not use it")),
    Row(0x3A, "trig_time_hi", "W",
        apply="high", sinks=(setting("trigger", "trig_time"),),
        doc=Follows(0x39)),
    Row(0x3B, "trig_holdoff_lo", "W",
        apply="high", sinks=(setting("trigger", "trig_holdoff"),),
        doc=("32-bit holdoff in clocks of 8 ns (COMMIT: the write of 0x3C changes both words): a real (not forced) event fires "
             "H + 2 clocks after the last real event or later (H = this value); 0 = off (2 clocks are the shortest re-arm)")),
    Row(0x3C, "trig_holdoff_hi", "W",
        apply="high", sinks=(setting("trigger", "trig_holdoff"),),
        doc=Follows(0x3B)),
    Row(0x3D, "trig_mean_ch1", "R",
        sinks=(status("trigger", "trig_mean_ch1"),),
        doc=("running mean per channel over 2^22 clocks, signed 16 bit = ADC codes * 256 (8 integer + 8 fractional bits; "
             "the high byte = the floor of the mean in codes, the former 8-bit read)")),
    Row(0x3E, "trig_mean_ch2", "R",
        sinks=(status("trigger", "trig_mean_ch2"),),
        doc=Follows(0x3D)),
    Row(0x3F, "trig_type", "W",
        packed="TrigTypeRow", sinks=(setting("trigger", "trig_type"),),
        doc=("[2:0] trigger type: 0 edge, 1 pulse width (ends at the edge back to idle), 2 timeout (idle longer "
             "than the time), 3 runt (mid zone entered from idle returns to idle, depth >= 4 codes past the idle-side threshold, mid >= 2 clocks; shallower runts do not fire), 4 slope (idle -> "
             "active through mid), 5 window (rising: enters high or low; falling: enters mid), 6 serial pattern (rows "
             "0x40 / 0x44 / 0x48), 7 = edge; [3] "
             "condition of types 1 / 4: 0 = longer than the time, 1 = shorter (docs/33); levels hi / lo of the "
             "source; relative levels saturate to -128..127 for types 1-5 (type 0 wraps, stock); "
             "runt depth limits: thr_lo + 4 / thr_hi - 4; "
             "the qualified event restarts the auto timeout (status bit 2, trig_wait). Write time / "
             "holdoff first, type last")),
]
