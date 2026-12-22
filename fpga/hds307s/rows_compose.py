# Register rows: compose window: trace span layers, REF layers, grid, progress (0x68-0x7F), the palettes 0xC0-0xCD and
# the screenshot read-back rows 0x60-0x65.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, stream, command

LAYERS = [
    Row(0x68, "span_ptr", "P", 12,
        sinks=(stream("compose"),),
        doc=("{lane [11:9], column [8:0]}, columns 0..299: lanes 0..2 = live traces (back buffer), lanes 4..7 = REF "
             "slots 0..3 (one buffer, no swap); each data word then column + 1, column 299 -> column 0 of the next lane "
             "(0 -> 1 -> 2 -> 0, 4 -> 5 -> 6 -> 7 -> 4); a column > 299 or lane 3 sets event [4]. Lane 2 is empty at "
             "power-up and drawn under CH2 and over REF in the colour of palette_10 (0xCA)")),
    Row(0x69, "span_data", "T", 16,
        sinks=(stream("compose"),),
        doc=("{top, bottom} bytes. Lanes 0..2: signed, empty = (top -128, bottom 127) (`mcu/fpgamap/src/spans.rs`); the "
             "back buffer holds the frame before last: write all 300 columns of all three lanes per frame; words "
             "written while status [6] = 1 land in the buffer waiting to be shown. Lanes 4..7: y + 128, empty = (top 0, "
             "bottom 255) (`mcu/fpgamap/src/refwave.rs`); a word shows at once, clear the slot's ref_show bit first")),
    Row(0x6A, "cmd_span_swap", "S", 16,
        sinks=(command("compose"),),
        doc=("back buffer of the live lanes 0..2 shown from the next frame start, one swap for "
             "all three (status [6] until then); event [2]; ignored while status [6] = 1")),
    Row(0x73, "ref_show", "W", 4,
        sinks=(setting("compose", "ref_show", pos=0),),
        doc=("REF slots shown (bit n = slot n), grid style, progress bar")),
    Row(0x7C, "grid_solid", "W", 1,
        sinks=(setting("compose", "grid_solid", pos=1),),
        doc=Follows(0x73)),
    Row(0x7D, "progress", "W", 8,
        sinks=(setting("compose", "progress", pos=2),),
        doc=Follows(0x73)),
    Row(0xC0, "palette_0", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=("overlay palette")),
    Row(0xC1, "palette_1", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC2, "palette_2", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC3, "palette_3", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC4, "palette_4", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC5, "palette_5", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC6, "palette_6", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC7, "palette_7", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC8, "palette_8", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xC9, "palette_9", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCA, "palette_10", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=("overlay palette (frame code 13); the same register is the colour of trace span lane 2")),
    Row(0xCB, "palette_11", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCC, "palette_12", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
    Row(0xCD, "palette_13", "W", 16,
        base=True, sinks=(stream("compose"),),
        doc=Follows(0xC0)),
]

SCREENSHOT = [
    Row(0x60, "shot_strobe", "S", 16,
        sinks=(command("compose"),),
        doc=("screenshot read-back, debug only: strobe, pixel address lo/hi, FIFO, ready, enable")),
    Row(0x61, "shot_addr_lo", "W", 16,
        sinks=(setting("compose", "shot_start", pos=3),),
        doc=Follows(0x60)),
    Row(0x62, "shot_addr_hi", "W", 16,
        sinks=(setting("compose", "shot_start", pos=3, word=1),),
        doc=Follows(0x60)),
    Row(0x63, "shot_fifo", "Q", 16,
        doc=Follows(0x60)),
    Row(0x64, "shot_ready", "R", 16,
        sinks=(status("compose", "shot_ready", pos=6, width=1),),
        doc=Follows(0x60)),
    Row(0x65, "shot_enable", "W", 16,
        sinks=(setting("compose", "shot_enable", pos=4),),
        doc=Follows(0x60)),
]

ROWS = LAYERS + SCREENSHOT
