# Register rows: serial pattern trigger (trigger type 6): ser_pattern, ser_mask (low word first)
# and ser_cfg; the block is trigser.py. Assembled with the other row files by regmap_v3.py (the
# one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting

ROWS = [
    Row(0x40, "ser_pattern_0", "W",
        sinks=(setting("trigger", "ser_pattern"),),
        doc=("serial trigger (type 6) pattern, 64 bits, low word first: sample i of a frame of N "
             "lands at bit N - 1 - i "
             "(docs/developer/33-trigger.md, section Serial pattern trigger). Live, not staged: each word "
             "reaches the trigger with its own write, "
             "so a frame that ends between two "
             "words compares with a mix; write all four words before trig_type selects type 6")),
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
        doc=("serial trigger compare mask, 64 bits, low word first: a frame hits iff (samples ^ "
             "ser_pattern) & ser_mask == 0. Live like ser_pattern. The mask must be 0 above bit N "
             "- 1 (the firmware keeps this): "
             "else samples of older frames take part in the compare")),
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
        doc=("serial trigger config: [5:0] N - 1 samples (N = 2 .. 64), [7:6] mode 0 async / 1 I2C "
             "/ 2 SPI (modes 1 / 2: the "
             "other channel is the clock, DUAL only), [8] SPI clock edge (1 = falling), [12:9] "
             "idle count K (bit cells "
             "unchanged before a start, mode 0; SPI starts after a pause of the clock: more than 4 "
             "measured clock periods, or 8.4 ms since its last edge or the write), [14:13] framing "
             "(async only): 0 plain, 1 CAN (stuff bits skipped, a "
             "stuff error drops the frame, every start edge restarts the bit grid, idle count K = "
             "6 instead of [12:9]), 2 UART "
             "byte pair (N = 2 F: waits for a start edge after each byte of F bits, compares the "
             "latest two bytes at each byte "
             "end); trig_time >= 16 for every async frame (plain, CAN, UART pair), not used by I2C "
             "and SPI; a write drops a running frame (docs/developer/33-trigger.md, section Serial pattern "
             "trigger)")),
]
