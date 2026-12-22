# Register rows: serial pattern trigger (trigger type 6): pattern 0x40-0x43, mask 0x44-0x47 (low word
# first), config 0x48 (0x49 / 0x4A are base rows); the block is trigser.py.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting

ROWS = [
    Row(0x40, "ser_pattern_0", "W",
        sinks=(setting("trigger", "ser_pattern"),),
        doc=("serial trigger (type 6) pattern, 64 bits, low word first: sample i of a frame of N lands at bit N - 1 - i "
             "(docs/33 §2.2)")),
    Row(0x41, "ser_pattern_1", "W",
        sinks=(setting("trigger", "ser_pattern"),),
        doc=Follows(0x40)),
    Row(0x42, "ser_pattern_2", "W",
        sinks=(setting("trigger", "ser_pattern"),),
        doc=Follows(0x40)),
    Row(0x43, "ser_pattern_3", "W",
        sinks=(setting("trigger", "ser_pattern"),),
        doc=Follows(0x40)),
    Row(0x44, "ser_mask_0", "W",
        sinks=(setting("trigger", "ser_mask"),),
        doc=("serial trigger compare mask, 64 bits, low word first: a frame hits iff (samples ^ ser_pattern) & ser_mask == 0")),
    Row(0x45, "ser_mask_1", "W",
        sinks=(setting("trigger", "ser_mask"),),
        doc=Follows(0x44)),
    Row(0x46, "ser_mask_2", "W",
        sinks=(setting("trigger", "ser_mask"),),
        doc=Follows(0x44)),
    Row(0x47, "ser_mask_3", "W",
        sinks=(setting("trigger", "ser_mask"),),
        doc=Follows(0x44)),
    Row(0x48, "ser_cfg", "W",
        packed="SerCfgRow", sinks=(setting("trigger", "ser_cfg"),),
        doc=("serial trigger config: [5:0] N - 1 samples (N = 2 .. 64), [7:6] mode 0 async / 1 I2C / 2 SPI (modes 1 / 2: the "
             "other channel is the clock, DUAL only), [8] SPI clock edge (1 = falling), [12:9] idle count K (bit cells "
             "unchanged before a start, modes 0 / 2), [14:13] framing (async only): 0 plain, 1 CAN (stuff bits skipped, a "
             "stuff error drops the frame, every start edge restarts the bit grid, idle count K = 6 instead of [12:9]), 2 UART "
             "byte pair (N = 2 F: waits for a start edge after each byte of F bits, compares the latest two bytes at each byte "
             "end); trig_time (0x39) >= 16 for every async frame (plain, CAN, UART pair), >= 4 for SPI, not used by I2C; a write drops a running frame (docs/33 §2.2)")),
]
