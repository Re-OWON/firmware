# Register rows: trigger window 0x30-0x3F: force, source, slope, sweep, levels, time and holdoff, running means,
# trigger type.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, command
TRIG_TYPE_FIELDS = (("type", 0, 3), ("cond", 3, 1))   # trig_type write slices

ROWS = [
    Row(0x30, "cmd_force", "S", 16,
        sinks=(command("trigger"),),
        doc=("force a trigger")),
    Row(0x31, "trig_source", "W", 1,
        sinks=(setting("trigger", "trig_source", pos=0),),
        doc=("trigger settings (docs/33)")),
    Row(0x32, "trig_slope", "W", 1,
        sinks=(setting("trigger", "trig_slope", pos=1),),
        doc=Follows(0x31)),
    Row(0x33, "trig_sweep", "W", 2,
        sinks=(setting("recorder", "trig_sweep", pos=9), setting("trigger", "trig_sweep", pos=2)),
        doc=Follows(0x31)),
    Row(0x34, "trig_level_mode", "W", 2,
        sinks=(setting("trigger", "trig_level_mode", pos=3),),
        doc=Follows(0x31)),
    Row(0x35, "trig_hi_ch1", "W", 8,
        signed=True, sinks=(setting("trigger", "trig_hi_ch1", pos=4),),
        doc=Follows(0x31)),
    Row(0x36, "trig_lo_ch1", "W", 8,
        signed=True, sinks=(setting("trigger", "trig_lo_ch1", pos=5),),
        doc=Follows(0x31)),
    Row(0x37, "trig_hi_ch2", "W", 8,
        signed=True, sinks=(setting("trigger", "trig_hi_ch2", pos=6),),
        doc=Follows(0x31)),
    Row(0x38, "trig_lo_ch2", "W", 8,
        signed=True, sinks=(setting("trigger", "trig_lo_ch2", pos=7),),
        doc=Follows(0x31)),
    Row(0x39, "trig_time_lo", "W", 16,
        group="trig_time", sinks=(setting("trigger", "trig_time", pos=10),),
        doc=("32-bit time of types 1 / 2 / 4 (row 0x3F) in clocks of 8 ns (COMMIT group, commits on 0x3A); type 6: "
             "the bit period (async) / idle unit (SPI) in clocks, 2 .. 2^20 - 1 (CHANGE S4-8 D2)")),
    Row(0x3A, "trig_time_hi", "W", 16,
        group="trig_time", sinks=(setting("trigger", "trig_time", pos=10, word=1),),
        doc=Follows(0x39)),
    Row(0x3B, "trig_holdoff_lo", "W", 16,
        group="trig_holdoff", sinks=(setting("trigger", "trig_holdoff", pos=11),),
        doc=("32-bit holdoff in clocks of 8 ns (COMMIT group, commits on 0x3C): a real (not forced) event fires "
             "only more than this many clocks after the last real event; 0 = off")),
    Row(0x3C, "trig_holdoff_hi", "W", 16,
        group="trig_holdoff", sinks=(setting("trigger", "trig_holdoff", pos=11, word=1),),
        doc=Follows(0x3B)),
    Row(0x3D, "trig_mean_ch1", "R", 16,
        signed=True, sinks=(status("trigger", "trig_mean_ch1", pos=3, width=16),),
        doc=("running mean per channel over 2^22 clocks, signed 16 bit = ADC codes * 256 (8 integer + 8 fractional bits; "
             "the high byte = the floor of the mean in codes, the former 8-bit read)")),
    Row(0x3E, "trig_mean_ch2", "R", 16,
        signed=True, sinks=(status("trigger", "trig_mean_ch2", pos=4, width=16),),
        doc=Follows(0x3D)),
    Row(0x3F, "trig_type", "W", 4,
        fields=TRIG_TYPE_FIELDS, sinks=(setting("trigger", "trig_type", pos=9),),
        doc=("[2:0] trigger type: 0 edge, 1 pulse width (ends at the edge back to idle), 2 timeout (idle longer "
             "than the time), 3 runt (mid zone entered from idle returns to idle, depth >= 4 codes past the idle-side threshold, mid >= 2 clocks; shallower runts do not fire), 4 slope (idle -> "
             "active through mid), 5 window (rising: enters high or low; falling: enters mid), 6 serial pattern (rows "
             "0xAE / 0xAF / 0xCE, caps trig_serial; CHANGE S4-8 D2, was edge), 7 = edge; [3] "
             "condition of types 1 / 4: 0 = longer than the time, 1 = shorter (docs/33); levels hi / lo of the "
             "source; CHANGE S4-4 D4: relative levels saturate to -128..127 for types 1-5 (type 0 wraps, stock); "
             "CHANGE S4-4 runt-neg D2: runt requires depth >= 4 codes past idle-side threshold (thr_lo+4 / thr_hi-4); "
             "the qualified event restarts the auto timeout (status [3:2]); caps bit trig_types. Write time / "
             "holdoff first, type last")),
]
