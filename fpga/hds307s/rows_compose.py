# Register rows: compose window: trace span layers, REF layers, grid, progress (0x68-0x7F), the
# palettes 0xC0-0xCD and the screenshot read-back rows 0x60-0x64. Assembled with the other row files
# by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, stream, command

LAYERS = [
    Row(0x68, "span_ptr", "P", 12,
        sinks=(stream("compose"),),
        doc=("{lane [11:9], column [8:0]}, columns 0..299: lanes 0..2 = live traces (back buffer), "
             "lanes 3..6 = REF "
             "slots 0..3 (one buffer, no swap); each data word then column + 1, column 299 -> "
             "column 0 of the next lane "
             "(0 -> 1 -> 2 -> 0, 3 -> 4 -> 5 -> 6 -> 3); a column > 299, lane 7 or any of the bits "
             "[15:12] sets the event stream_overrun. "
             "Lane 2 is empty at power-up and drawn under CH2 and over REF in the colour of "
             "palette_10")),
    Row(0x69, "span_data", "T",
        sinks=(stream("compose"),),
        doc=("{top, bottom} signed bytes, y = +up from the centre row, all lanes alike; empty = "
             "(top -128, bottom 127) "
             "(`mcu/fpgamap/src/span_port.rs`), the power-up content of every lane. Lanes 0..2: "
             "the "
             "back buffer holds the frame before last: write all 300 columns of all three lanes "
             "per frame; words "
             "written while span_pending = 1 land in the buffer waiting to be shown. Lanes 3..6: a "
             "word shows at once, "
             "clear the slot's ref_show bit first")),
    Row(0x6A, "cmd_span_swap", "S",
        sinks=(command("compose"),),
        doc=("back buffer of the live lanes 0..2 shown from the next frame start, one swap for "
             "all three (status span_pending until then); sets the event span_swap; ignored while "
             "span_pending = 1")),
    Row(0x73, "ref_show", "W",
        sinks=(setting("compose", "ref_show"),),
        doc=("REF slots shown (bit n = slot n), progress bar")),
    Row(0x7D, "progress", "W",
        sinks=(setting("compose", "progress"),),
        doc=Follows(0x73)),
    Row(0xC0, "palette_0", "W",
        base=True, sinks=(stream("compose"),),
        doc=("overlay palette")),
    Row(0xC1, "palette_1", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC2, "palette_2", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC3, "palette_3", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC4, "palette_4", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC5, "palette_5", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC6, "palette_6", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC7, "palette_7", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC8, "palette_8", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC9, "palette_9", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCA, "palette_10", "W",
        base=True, sinks=(stream("compose"),),
        doc=("overlay palette (frame code 13); the same register is the colour of trace span lane "
             "2")),
    Row(0xCB, "palette_11", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCC, "palette_12", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCD, "palette_13", "W",
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
]

SCREENSHOT = [
    Row(0x60, "shot_strobe", "S",
        sinks=(command("compose"),),
        doc=("screenshot read-back (a product function): strobe, pixel address lo/hi (17 bits: lo "
             "word, hi bit 0), FIFO, ready")),
    Row(0x61, "shot_addr_lo", "W",
        sinks=(setting("compose", "shot_start"),),
        doc=Follows(0x60)),
    Row(0x62, "shot_addr_hi", "W",
        sinks=(setting("compose", "shot_start"),),
        doc=Follows(0x60)),
    Row(0x63, "shot_fifo", "Q",
        doc=Follows(0x60)),
    Row(0x64, "shot_ready", "R",
        sinks=(status("compose", "shot_ready"),),
        doc=Follows(0x60)),
]

ROWS = LAYERS + SCREENSHOT
