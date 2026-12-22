# 39 - Compositor

Specifies the compositor: the MCU overlay (4 bit per pixel) through the palette, and where the overlay pixel is the
colour key, the FPGA layers below it (XY dots, live trace spans, REF traces, graticule); the progress bar on top; the LCD
scan and timing; the screenshot read port.

- **Code:** `fpga/hds307s/compose.py`.
- **Verification:** `fpga/verify/compose/verify.sh`.
- **Stock behaviour it is modelled on:** the stock display path (overlay upload, palette, REF, screenshot writers of
  the stock firmware), the stock simulation of the LCD and the screenshot, and the stock palette codes; RTL-IF only for pin-visible values
  the others leave open: the recovered RTL of the pixel block (graticule, progress bar, layer order), the REF draw block
  (REF layer) and the LCD timing glue (vertical timing).
- MCU registers: docs/46 §1 (0x01, 0x03 overlay, 0xC0-0xCD palette) and §4 (0x68-0x7D span / REF / grid / progress,
  0x60-0x64 screenshot). Register numbers in the table are stock word addresses (docs/31) unless marked v3.

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| overlay | v3 0x03 sets the word address (0..19199) of the next overlay word; each 0x01 word = 4 pixels, pixel 4w + k = nibble k (row-major 320 x 240), then the address + 1 | v3 0x01, 0x03 | OWN (stock: 0x02 restart + nibble k ^ 1 packing) |
| palette | code 0 = colour key (FPGA layers show), 1 = white, 2 = black, 3..15 = 0xC0..0xCC; 0xCD = the graticule dots. A palette write changes the colour at once, also inside a frame and in a captured screenshot that is not read yet | 0xC0-0xCD | stock simulation (palette codes) |
| layers under the key | XY dot (0xA3DF; while the xy block shows its plane: box cols 61..260 x rows 19..218, plane bit (row - 19) x 100 + (col - 61) / 2) > CH1 span (colour 0xC2) > CH2 span (0xC3) > span lane 2 (palette_10 0xCA, OWN, map_rev 11) > REF (0xB9F7) > graticule > black | 0xC2, 0xC3 | stock simulation (REF colour), RTL-IF `disp_pixel.v` (order), RTL-IF (XY colour, 2 px bit column; XY first = OWN); key by code (stock: palette value 0xAAAA) OWN |
| graticule | frame cols 10/311 x rows 19/220 (0x4A69) with 2-pixel ticks inside at 5-pixel pitch (cols 15..305, rows 24..214, 0x4A69); grid lines x 35..285 / y 44..194 every 25, drawn as dots on the ticks in 0xCD; centre axes 3 px (cols 159..161 / rows 118..120) dots on the ticks in 0xCD; frame + ticks above axes and dots | 0xCD | stock simulation (colours, geometry, dots mode) |
| live spans | plot column c = screen col 11 + c (c < 300; stock trace cols 11..310 inside the frame), trace y = 119 - row; span (top, bottom) per lane (channel) and column. span_ptr = {lane [11:9], column [8:0]} (lanes 0..2 = live traces, 3..6 = REF, column 0..299; lane 7, column > 299 or a bit in [15:12] = stream overrun; map_rev 11); each span_data word goes to the back buffer of that lane at the column, then column + 1, 299 -> column 0 of the next lane (0 -> 1 -> 2 -> 0; lane 2 empty at power-up; one swap flips all lanes at one frame start). cmd_span_swap requests a swap (status [6] span_pending until a frame start takes it, event [2] span_swap then; a strobe while pending is ignored); the back buffer holds the frame before last. A pointer row beyond its stream (span column > 299, REF lane column > 299, overlay_ptr > 19199) pulses stream_overrun (event [4]); `frame` (to xy.py and the settings hand-over, §2) toggles one lcd clock after each frame start | v3 0x68-0x6A, 0x03 | OWN; geometry HYPOTHESIS |
| REF | slot n = lane 3 + n of the same span_ptr / span_data port; one buffer, a word shows at once (no swap), column 299 -> column 0 of the next REF lane (3 -> 4 -> 5 -> 6 -> 3); word {top, bottom} = signed bytes, the format of the live lanes (the saved reference file keeps its words biased by 128, the MCU converts at the upload); REF n is shown where ref_show bit n is set and bottom <= y <= top. A column without a trace holds the empty word (top -128, bottom 127), which never shows: the MCU always writes all 300 columns | 0x68, 0x69, 0x73 | stock firmware (upload), stock simulation (words 0..300); byte meaning RTL-IF HYPOTHESIS; port and empty words OWN |
| progress bar | bit 0 = show, bits 7:1 = percent: bar cols 106..210 x rows 111..127, fill rows 114..124 to col 108 + percent; on top of everything on the LCD, not in the screenshot | v3 0x7D | stock firmware (bits); geometry RTL-IF; colours OWN |
| screenshot | 0xA0 captures the 1920 composed pixels from pixel index 0xA2:0xA1 (17 bits: low word, high word bit 0; the higher bits are not kept) as the scan passes them; 0xA4 = 1 when complete (0 from the 0xA0 write on); 0xA3 reads them in order (RGB565, FifoRead, pop per read). A 0xA0 strobe while a capture is open (0xA4 = 0) is ignored and changes nothing: start address and pixels stay those of the open one. A strobe with a start above 76799 is ignored: 0xA4 stays 1 and the strobe clears the read pointer, so 0xA3 holds no element (a read there is an underrun, event [3], its word is no pixel) until the next accepted capture; the words of the previous capture are not readable again | 0xA0-0xA4 | stock firmware (40 x 1920, poll 0xA4); stock simulation (= LCD frame); RGB565 HYPOTHESIS |
| settings | the graticule mode, the shown REF slots and the progress bar are taken over once per frame, in the vertical blank: a change shows from the next frame on and never inside a frame (of several rows written during the ~5 us hand-over some may follow one frame later) | 0x73-0x7D | OWN |
| LCD pins | 375 clocks per line: hsync hpos 1..4, picture hpos 52..371; 264 lines (stock vsync period 99000 clocks): vsync lines 1..4, picture lines 17..256; sync active low, de high | (pads) | stock simulation (LCD: 375, 4-clock pulse); vertical RTL-IF; polarity + frame length HYPOTHESIS |
| unused | 0xF8 strobe (pixel counter of unknown purpose), 0x03 layer bits (stock background / trace enables), stock zoom square + zoom trace, 0xCF | | OWN |

## 2. New inside
One 5-bit colour index per pixel; the colour table turns it into RGB565 at the pins and at the screenshot read-back.

| Memory | Size | Write | Read | BRAM9K (by size) |
|---|---|---|---|---|
| overlay | 76800 x 4 | core | lcd | 38 |
| live spans, one per lane | 3 x 1024 x 16, address {buffer, column}, word {top, bottom} | core | lcd | 6 |
| REF, one per slot | 4 x 512 x 16, address column, word {top, bottom} | core | lcd | 4 |
| XY plane | 20000 x 1 | core | lcd | 3 |
| screenshot | 2 x 1024 x 5, colour indexes (1920 used) | lcd | core | 2 |
| colour table | 32 x 16, LUT RAM | core | lcd (pins), core (screenshot) | 0 |

- Colour index: 0..15 = the overlay code (0 = key, black where no layer shows), so 0xC0..0xCD are the indexes 3..16;
  the fixed colours (XY dot, REF, frame, grid line, progress bar) have the indexes above 16.
- Writes: overlay words, REF words, spans, their pointers and the palette rows arrive on the write stream (facade,
  regmap_v3.WSTREAM), at least `iface.WRITE_GAP_MIN` core clocks apart; whatever a word starts is finished before the next word.
- Overlay writer: one 0x01 word -> 4 nibble writes on 4 core clocks.
- lcd clock, no pipeline of the pixel: the counters (hpos, line, pixel, grid phases, XY address) hold the present
  position. Each block RAM is read at the address of the next position, so its output belongs to the present one, like
  everything computed from the counters. Layer compares, priority, progress bar and colour table are one combinational
  path to the pin registers; rgb, de, hsync and vsync leave together, one clock after the counters.
- Settings (shown REF slots, progress): one 12-bit word, hand-over to the lcd clock, one pass per frame. The frame
  toggle at line 0 starts it; a pass takes about 2 us, the blank lines before the picture last about 900 us.
- Screenshot: request and acknowledge toggles between core and lcd clock; a request is open while they differ. The lcd
  side writes the index without the progress bar from the start pixel on, over picture pixels only.
- Span writer (core): cmd_span_swap arrives as the command `span_swap` (regmap_v3.COMMANDS); lane / column registers, the
  "column == 299" flag a register derived after each pointer change, the BRAM write registered.
- Buffer swap: 0x6A toggles `filled` while not pending (pending = filled != front, registered); lcd `front` flips at a
  frame start while filled != front; the core writes spans to ~front. span_swap = one core clock per `front` change.
- Stream overrun: each pointer range compare looks at the whole 16-bit pointer word and is registered at it, the OR one clock later.

## 3. Not kept
Run-length frame-buffer layer readers (two layers a/b), trace line buffers, the colour compare 0xAAAA, the per-bit
layer OR, the 4 x FIFO8K screenshot in netlist bit order, 0xF8 pixel counter, display blanking after a settings change.

## 4. Verification: `fpga/verify/compose/verify.sh`
Testbench on the emitted compose: palette + overlay upload (all 16 codes, key areas), REF 0..1 with empty words at their edges, progress
bar, one screenshot at a pixel address, XY plane; spans only through the write stream (0x68 / 0x69 / 0x6A as the MCU
writes them); model in the testbench from §1 at every DE pixel of a whole frame and the 1920 shot words. Span rows: (a)
one pointer write + 900 data words fill the three lanes (lane 0 -> 1 -> 2 at column 299), shown from the next frame start; (b)
span_pending = 1 from the strobe until the swap, span_swap one clock per swap at a frame start; (c) a second 0x6A while
pending changes nothing (one swap, the same picture); (d) the following pass lands in the other buffer (the shown
picture stays until its swap); (e) a pointer write in the middle (lane 1 column 150) places the next word there (and
lane 1 column 299 -> lane 2 column 0, lane 2 column 299 -> lane 0 column 0); (f) stream_overrun pulses one clock for overlay_ptr 19200 (and any value with bit 15), span_ptr bits [15:12], REF lane column 300,
span_ptr column 300 (lane 0 and 1) and lane 7, not for 19199 / 299 and lane 2 column 299 nor for a full 19200-word overlay upload or the REF
wraps. Position and settings rows: hsync edge to picture column 0 = 51 clocks, vsync edge to pixel 0 = 16 lines + 52 clocks; a
progress bar switched off in the middle of a frame stays in that frame (setting change inside the frame); a second 0xA0
with another start address while the first capture is open changes nothing (ready stays 0, the 1920 words are those of
the first start); a 0xA0 with start 76800 (before a screenshot) and 131072 + a valid start (in the middle of a read-back)
changes nothing: ready stays 1, the next strobe works, the remaining words stay. Damages that must FAIL (`damages.tsv`): REF / XY colour, screenshot start, 0xA0 strobe dead, 0xA4 ready stuck, overlay nibble
pairs, overlay_ptr ignored, overlay wrap, REF lane 6 does not wrap to lane 3, REF lane 3 does not advance, live lane 2 runs on into the REF lanes, lane 7 not reported, a REF top compared unsigned, REF column above 299 not reported, span column 299 does not advance the lane, lane 1 wraps to lane 0 (lane 2 skipped), lane 2 not drawn in
the palette_10 colour, span swap strobe ignored, span swap strobe while pending not ignored, 0xCD not stored, progress
bar in the screenshot, second 0xA0 while busy accepted, start 76800 accepted, settings sent all the time, hsync one clock late, vsync one line
late. The quick synthesis at the end prints the LUT, FF and BRAM9K counts. An overlay upload during the scan tears (stock the same, single buffer).

Old against new, run by hand (not in `all.sh`): `fpga/verify/compose/old_new/verify.sh` asks for the same
picture, bus writes 10 clocks apart, from the compositor with its own reference pointer and column windows (commit
0f38ffe1a, references driven through those) and from the present one. Four whole frames must be
equal in rgb, de, hsync and vsync at every lcd clock counted from the vsync edge: nothing written; dots graticule, four
REF and three live lanes; overlay, all 14 palette rows changed, progress bar; XY plane and the other span
buffer. Then the 1920 words of one screenshot. Only settled frames are compared.
