# Register rows: serial pattern trigger (trigger type 6): pattern, mask and config rows, in the windows 0x90 /
# 0xAE-0xAF / 0xCE / 0xDA-0xDF; the block is trigser.py.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting
SER_CFG_FIELDS = (("n_minus_1", 0, 4), ("mode", 4, 2), ("spi_falling", 6, 1), ("idle", 7, 4))   # ser_cfg
SER_CFG2_FIELDS = (("n_minus_1_hi", 0, 2), ("destuff", 2, 1), ("seg", 3, 6), ("resync", 9, 1), ("slide", 10, 1))   # ser_cfg2 (engine v2)

ROWS = [
    Row(0xAE, "ser_pattern", "W", 16,
        caps="trig_serial", sinks=(setting("trigger", "ser_pattern", pos=12),),
        doc=("serial trigger (type 6) pattern: sample i of a frame of N lands at bit N - 1 - i (docs/33 §2.2); "
             "CHANGE S4-8 D2 (new row)")),
    Row(0xAF, "ser_mask", "W", 16,
        caps="trig_serial", sinks=(setting("trigger", "ser_mask", pos=13),),
        doc=("serial trigger compare mask: a frame hits iff (samples ^ ser_pattern) & ser_mask == 0; CHANGE S4-8 D2 "
             "(new row)")),
    Row(0xCE, "ser_cfg", "W", 11,
        caps="trig_serial", fields=SER_CFG_FIELDS, sinks=(setting("trigger", "ser_cfg", pos=14),),
        doc=("serial trigger config: [3:0] N - 1 samples, [5:4] mode 0 async / 1 I2C / 2 SPI (modes 1 / 2: the other "
             "channel is the clock, DUAL only), [6] SPI clock edge (1 = falling), [10:7] idle count K (bit cells "
             "unchanged before a start, modes 0 / 2); a write drops a running frame (docs/33 §2.2); CHANGE S4-8 D2 "
             "(new row)")),
    Row(0x90, "ser_cfg2", "W", 11,
        caps="trig_serial2", fields=SER_CFG2_FIELDS, sinks=(setting("trigger", "ser_cfg2", pos=21),),
        doc=("serial trigger v2 config: [1:0] N - 1 bits [5:4] (N = 1 .. 64 logical bits with ser_cfg [3:0]), [2] "
             "destuff (the sample after 5 equal samples is skipped; equal to them = stuff error, the frame is dropped), "
             "[8:3] seg (async only, 0 = off: after seg logical bits the frame pauses until the next start edge, then "
             "samples on from (T >> 1)), [9] resync (async: a start edge in a running unpaused frame restarts the bit grid, "
             "T >= 4; map_rev 12), [10] slide (async, seg != 0, destuff 0: no end at a compare, every further seg bits "
             "compares the latest N; map_rev 12); 0 = the v1 engine; a write drops a running frame (docs/33 §2.2); CHANGE NI10-F4 "
             "(new row)")),
    Row(0xDA, "ser_pattern_1", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_pattern_1", pos=15),),
        doc="serial trigger v2 pattern bits [31:16] / [47:32] / [63:48] (rows 0xDA / 0xDB / 0xDC; row 0xAE = bits [15:0]); CHANGE NI10-F4 (new rows)"),
    Row(0xDB, "ser_pattern_2", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_pattern_2", pos=16),),
        doc=Follows(0xDA)),
    Row(0xDC, "ser_pattern_3", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_pattern_3", pos=17),),
        doc=Follows(0xDA)),
    Row(0xDD, "ser_mask_1", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_mask_1", pos=18),),
        doc="serial trigger v2 mask bits [31:16] / [47:32] / [63:48] (rows 0xDD / 0xDE / 0xDF; row 0xAF = bits [15:0]); CHANGE NI10-F4 (new rows)"),
    Row(0xDE, "ser_mask_2", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_mask_2", pos=19),),
        doc=Follows(0xDD)),
    Row(0xDF, "ser_mask_3", "W", 16,
        caps="trig_serial2", sinks=(setting("trigger", "ser_mask_3", pos=20),),
        doc=Follows(0xDD)),
]
