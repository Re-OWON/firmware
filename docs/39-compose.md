# 39 - Compositor

Specifies the compositor: the MCU overlay (4 bit per pixel) through the palette, and where the overlay pixel is the
colour key, the FPGA layers below it (XY dots, live trace spans, REF traces, graticule); the progress bar on top; the LCD
scan and timing; the screenshot read port.

- **Code:** `fpga/hds307s/compose.py`.
- **Verification:** `fpga/verify/compose/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/10 "Display path" (overlay upload, palette, REF, screenshot writers of
  the stock firmware), ../docs/14 "LCD", "Screenshot", ../docs/22 (palette codes); RTL-IF only for pin-visible values
  the others leave open: `../fpga/rtl/human/disp_pixel.v` (graticule, progress bar, layer order), `disp_ref_draw.v`
  (REF windows), `disp_glue_lcd_timing_h.v` (vertical timing).
- MCU registers: docs/46 §1 (0x01, 0x03 overlay, 0xC0-0xCD palette) and §4 (0x68-0x7D span / REF / grid / progress,
  0xA0-0xA5 screenshot). Register numbers in the table are stock word addresses (docs/31) unless marked v3.

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| overlay | v3 0x03 sets the word address (0..19199) of the next overlay word; each 0x01 word = 4 pixels, pixel 4w + k = nibble k (row-major 320 x 240), then the address + 1 | v3 0x01, 0x03 | OWN (stock: 0x02 restart + nibble k ^ 1 packing) |
| palette | code 0 = colour key (FPGA layers show), 1 = white, 2 = black, 3..15 = 0xC0..0xCC | 0xC0-0xCC | stock simulation (../docs/22) |
| layers under the key | XY dot (0xA3DF; while the xy block shows its plane: box cols 61..260 x rows 19..218, plane bit (row - 19) x 100 + (col - 61) / 2) > CH1 span (colour 0xC2) > CH2 span (0xC3) > span lane 2 (palette_10 0xCA, caps span3, OWN, map_rev 11) > REF (0xB9F7) > graticule > black | 0xC2, 0xC3 | stock simulation (REF colour), RTL-IF `disp_pixel.v` (order), RTL-IF (XY colour, 2 px bit column; XY first = OWN); key by code (stock: palette value 0xAAAA) OWN |
| graticule | frame cols 10/311 x rows 19/220 (0x4A69) with 2-pixel ticks inside at 5-pixel pitch (cols 15..305, rows 24..214, 0x4A69); grid lines x 35..285 / y 44..194 every 25: grid_solid = 1 solid lines 0x2124 (extent HYPOTHESIS), 0 dots on the ticks in 0xCD; centre axes 3 px (cols 159..161 / rows 118..120) dots on the ticks in 0xCD; frame + ticks above axes and dots | 0xCD, grid_solid | stock simulation (colours, geometry, dots mode) |
| live spans | plot column c = screen col 11 + c (c < 300; stock trace cols 11..310 inside the frame), trace y = 119 - row; span (top, bottom) per lane (channel) and column. span_ptr = {lane [10:9], column [8:0]} (lane 0..2, column 0..299; lane 3 or column > 299 = stream overrun; map_rev 11); each span_data word goes to the back buffer of that lane at the column, then column + 1, 299 -> column 0 of the next lane (0 -> 1 -> 2 -> 0; lane 2 empty at power-up; one swap flips all lanes at one frame start). cmd_span_swap requests a swap (status [6] span_pending until a frame start takes it, event [2] span_swap then; a strobe while pending is ignored); the back buffer holds the frame before last. A pointer row beyond its stream (span column > 299, overlay_ptr > 19199, ref_ptr > 1199) pulses stream_overrun (event [4]); `frame` (to xy.py) toggles one lcd clock after each frame start | v3 0x68-0x6A, 0x03, 0x70 | OWN; geometry HYPOTHESIS |
| REF | v3 ref_ptr (0x70) = slot x 300 + column; each ref_data word (v3 0x72) = {top, bottom} of that column (bytes, y = b - 128), then the pointer + 1; REF n is shown where ref_show bit n and ref_first_n <= c <= ref_last_n | v3 0x70, 0x72-0x7B | stock firmware (upload), stock simulation (words 0..300); window + byte meaning RTL-IF HYPOTHESIS |
| progress bar | bit 0 = show, bits 7:1 = percent: bar cols 106..210 x rows 111..127, fill rows 114..124 to col 108 + percent; on top of everything on the LCD, not in the screenshot | v3 0x7D | stock firmware (bits, ../docs/10); geometry RTL-IF; colours OWN |
| screenshot | 0xA0 (with 0xA5 bit 0 = 1) captures the 1920 composed pixels from pixel index 0xA1 as the scan passes them; 0xA4 = 1 when complete (0 from the 0xA0 write on); 0xA3 reads them in order (RGB565, FifoRead, pop per read) | 0xA0, 0xA1, 0xA3-0xA5 | stock firmware (40 x 1920, poll 0xA4); stock simulation (= LCD frame); RGB565 HYPOTHESIS; 0xA5 gate HYPOTHESIS |
| LCD pins | 375 clocks per line: hsync hpos 1..4, picture hpos 52..371; 264 lines (stock vsync period 99000 clocks): vsync lines 1..4, picture lines 17..256; sync active low, de high | (pads) | stock simulation (../docs/14 LCD: 375, 4-clock pulse); vertical RTL-IF; polarity + frame length HYPOTHESIS |
| unused | 0xF8 strobe (pixel counter of unknown purpose), 0x03 layer bits (stock background / trace enables), stock zoom square + zoom trace, 0xCF | | OWN |

## 2. New inside
- Memories: overlay 76800 x 4 (38 BRAM9K), live spans 2 x 1024 x 16 ({buffer, column}, 4), REF 4 x 512 x 16 (4),
  screenshot 2048 x 16 (4) = 50 BRAM9K (the screenshot buffer holds the stock 1920-pixel requests).
- Overlay writer: one 0x01 word -> 4 nibble writes on 4 core clocks (writes come >= 16 clocks apart).
- lcd domain: hpos/line counters, pixel index, phase counters of the grid; pipeline s0 addresses + attributes, s1 RAM,
  s2 RAM outputs registered, s3 palette + span/REF compares, s4 composition -> pin registers + screenshot write.
- Settings to the lcd domain: one toggle hand-over of palette, REF windows, grid, progress (docs/31 §6), applied on
  arrival.
- Span writer (core): span_ptr / span_data arrive on the write stream (facade, regmap_v3.WSTREAM), cmd_span_swap as the
  command `span_swap` (regmap_v3.COMMANDS); lane / column
  registers, the "column == 299" flag a register derived after each pointer change, the BRAM write registered.
- Buffer swap: 0x6A toggles `filled` while not pending (pending = filled != front, registered); lcd `front` flips at a
  frame start while filled != front; the core writes spans to ~front. span_swap = one core clock per `front` change.
- Stream overrun: each pointer range compare registered one clock after the pointer word, the OR one clock later.

## 3. Not kept
Run-length frame-buffer layer readers (two layers a/b), trace line buffers, the colour compare 0xAAAA, the per-bit
layer OR, the 4 x FIFO8K screenshot in netlist bit order, 0xF8 pixel counter, display blanking after a settings change.

## 4. Verification: `fpga/verify/compose/verify.sh`
Testbench on the emitted compose: palette + overlay upload (all 16 codes, key areas), REF 0..1 with windows, progress
bar, one screenshot at a pixel address, XY plane; spans only through the write stream (0x68 / 0x69 / 0x6A as the MCU
writes them); model in the testbench from §1 at every DE pixel of a whole frame and the 1920 shot words. Span rows: (a)
one pointer write + 900 data words fill the three lanes (lane 0 -> 1 -> 2 at column 299), shown from the next frame start; (b)
span_pending = 1 from the strobe until the swap, span_swap one clock per swap at a frame start; (c) a second 0x6A while
pending changes nothing (one swap, the same picture); (d) the following pass lands in the other buffer (the shown
picture stays until its swap); (e) a pointer write in the middle (lane 1 column 150) places the next word there (and
lane 1 column 299 -> lane 2 column 0, lane 2 column 299 -> lane 0 column 0); (f) stream_overrun pulses one clock for overlay_ptr 19200, ref_ptr 1200,
span_ptr column 300 (lane 0 and 1) and lane 3, not for 19199 / 1199 / 299 and lane 2 column 299 nor for a full 19200-word overlay upload or the REF
wraps. Damages that must FAIL: REF / XY colour, screenshot start, 0xA0 strobe dead, 0xA4 ready stuck, overlay nibble
pairs, overlay_ptr ignored, overlay wrap, ref_ptr slot 3 base, REF column 299, span column 299 does not advance the lane, lane 1 wraps to lane 0 (lane 2 skipped), lane 2 not drawn in
the palette_10 colour (`verify.sh` pydmg rows), span swap strobe ignored, span swap strobe while pending not ignored. Quick synthesis
estimate LUT ~900 FF ~1100 BRAM9K 50 (before span3; lane 2 adds a third `block_ram(16, 2 * 512)` span buffer next to span1 / span2: HYPOTHESIS
+2 BRAM9K by size, the chip gate of NEXT-IMAGE D6 measures it, budget <= 59/64). An overlay upload during the scan tears (stock the same, single buffer).
