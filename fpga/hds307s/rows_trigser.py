# Register rows: serial pattern trigger (trigger type 6): pattern 0x40-0x43, mask 0x44-0x47 (low word
# first), config 0x48 and 0x4B (0x49 / 0x4A are base rows); the block is trigser.py.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting
SER_CFG_FIELDS = (("n_minus_1", 0, 4), ("mode", 4, 2), ("spi_falling", 6, 1), ("idle", 7, 4))   # ser_cfg
SER_CFG2_FIELDS = (("n_minus_1_hi", 0, 2), ("framing", 2, 2))                                  # ser_cfg2

ROWS = [
    Row(0x40, "ser_pattern", "W", 16,
        sinks=(setting("trigger", "ser_pattern", pos=12),),
        doc=("serial trigger (type 6) pattern: sample i of a frame of N lands at bit N - 1 - i (docs/33 §2.2)")),
    Row(0x41, "ser_pattern_1", "W", 16,
        sinks=(setting("trigger", "ser_pattern_1", pos=15),),
        doc="serial trigger pattern bits [31:16] / [47:32] / [63:48] (rows 0x41 / 0x42 / 0x43; row 0x40 = bits [15:0])"),
    Row(0x42, "ser_pattern_2", "W", 16,
        sinks=(setting("trigger", "ser_pattern_2", pos=16),),
        doc=Follows(0x41)),
    Row(0x43, "ser_pattern_3", "W", 16,
        sinks=(setting("trigger", "ser_pattern_3", pos=17),),
        doc=Follows(0x41)),
    Row(0x44, "ser_mask", "W", 16,
        sinks=(setting("trigger", "ser_mask", pos=13),),
        doc=("serial trigger compare mask: a frame hits iff (samples ^ ser_pattern) & ser_mask == 0")),
    Row(0x45, "ser_mask_1", "W", 16,
        sinks=(setting("trigger", "ser_mask_1", pos=18),),
        doc="serial trigger mask bits [31:16] / [47:32] / [63:48] (rows 0x45 / 0x46 / 0x47; row 0x44 = bits [15:0])"),
    Row(0x46, "ser_mask_2", "W", 16,
        sinks=(setting("trigger", "ser_mask_2", pos=19),),
        doc=Follows(0x45)),
    Row(0x47, "ser_mask_3", "W", 16,
        sinks=(setting("trigger", "ser_mask_3", pos=20),),
        doc=Follows(0x45)),
    Row(0x48, "ser_cfg", "W", 11,
        fields=SER_CFG_FIELDS, sinks=(setting("trigger", "ser_cfg", pos=14),),
        doc=("serial trigger config: [3:0] N - 1 samples, [5:4] mode 0 async / 1 I2C / 2 SPI (modes 1 / 2: the other "
             "channel is the clock, DUAL only), [6] SPI clock edge (1 = falling), [10:7] idle count K (bit cells "
             "unchanged before a start, modes 0 / 2; not used with CAN framing); a write drops a running frame (docs/33 §2.2)")),
    Row(0x4B, "ser_cfg2", "W", 4,
        fields=SER_CFG2_FIELDS, sinks=(setting("trigger", "ser_cfg2", pos=21),),
        doc=("serial trigger frame: [1:0] N - 1 bits [5:4] (N = 2 .. 64 with ser_cfg [3:0]), [3:2] framing (async only): "
             "0 plain, 1 CAN (stuff bits skipped, a stuff error drops the frame, every start edge restarts the bit grid, "
             "idle count K = 6 instead of the ser_cfg field), 2 UART byte pair (N = 2 F: waits for a start edge after each "
             "byte of F bits, compares the latest two bytes at each byte end); trig_time >= 16 for CAN and UART, >= 4 for SPI; "
             "a write drops a running frame (docs/33 §2.2)")),
]
