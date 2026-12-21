# 28 - Screen layout (stock reference and own menu bar)

The screen geometry of the stock app (bands, bars, markers, text, menu tree) as the reference for this firmware's main
screen (`mcu/ui/src/main_screen.rs`) and soft-key menu (`mcu/ui/src/menu.rs`), plus the own menu-bar design where the
stock reference is silent. The look may differ from stock; the information shown is kept.

Measured from the stock app on the stock slot-A FPGA, LCD read-back of a stock screenshot (not in this tree)
(320 x 240, RGB565; Auto, M:1.0ms, CH1 + CH2 1.00 V DC, 250 kSa/s, CH1 DC rising edge). Coordinates are
inclusive pixel columns (x) / rows (y). Colours are RGB565; the names are the stock palette registers of
`ui::STOCK_PALETTE` (0xC0..0xCC) where they match. Second reference: a stock screenshot with the generator at 4 kHz (Trig, M:2.0us,
125 MSa/s, CH2 off = grey box). Menus (bottom soft-key bar over F1..F4) are not in any saved stock shot (105 shots
scanned): the HDS300 user manual is the reference for the menu tree and the bar look.

## Who draws what

- FPGA (under the colour key, docs/39-compose.md): graticule frame cols 10/311 x rows 19/220 (0x4A69),
  ticks and grid dots (0x9CD3), traces, XY, REF.
- MCU overlay (4 bpp frame, `mcu/ui`): everything else below.

## Bands

| Band | Rows | Content |
|---|---|---|
| top bar | 0..18 | background 0x3A0C; boxes rows 2..17 = 1-pixel black (0x0000) border, fill 0x10A3 rows 3..16 |
| trace area | 19..220 | FPGA graticule (frame cols 10..311); left markers cols 0..9, right markers cols 312..319 on 0x3A0C |
| bottom bar | 221..239 | background 0x3A0C; boxes rows 223..238 = black border, fill 0x10A3 rows 224..237 |

## Top bar (left to right)

| Item | Box cols | Content (colour, ink bbox) |
|---|---|---|
| mode | 3..36 | "Auto" / "Trig" green 0x07E0, x 8..30, y 5..12 |
| run marker | 37..51 (no box) | green triangle 0x07E0, x 40..45, y 4..14 |
| timebase | 52..102 | "M:1.0ms" white, x 57..94, y 5..12 |
| trigger position bar | 105..215, square corners (all other boxes: corner pixels = background) | 0xCE9B memory line row 10 x 109..211; window brackets x 122..124 / 196..198 (vertical x 122 / 198, y 3..16, ticks rows 3 + 16); trigger marker triangle centre x 160, rows 6..9 (widths 7/5/3/1) |
| trigger delay | 219..283 | "T:0.000ps" orange 0xFBE4, x 222..269, y 5..14 |
| status icons | 284..319 (no box) | USB + battery white, x 287..315, y 4..15; battery charge green 0x07E0 x 301..307 |

## Bottom bar (left to right)

| Item | Box cols | Content |
|---|---|---|
| CH1 | 3..68 | box fill 0xCE9B, text "1.00 V" + coupling icon black; tag "1" = yellow 0xFF20 square x 5..14, y 225..236. HYPOTHESIS: light fill = the selected channel |
| CH2 | 72..137 | box fill 0x10A3, tag "2" + "1.00 V" + coupling icon in 0x6E3E (ink x 74..134, y 225..236); CH2 off = grey box (shot_F4_gen4k) |
| sample rate | 141..216 | "250KSa/s" white, x 154..200, y 226..233 |
| trigger | 219..315 | "CH1:DC" + edge icon + level, colour of the trigger source (CH1 yellow 0xFF20), x 222..307, y 226..235 |

## Markers in the trace area

| Item | Where | Colour |
|---|---|---|
| CH1 / CH2 zero level | cols 2..9, 7 rows high (y 66..72 / 166..172 at offset +2 div / -2 div) | channel colour |
| trigger level | cols 312..316, 9 rows high | trigger source colour |
| trigger time | rows 20..30, cols 156..164 (centre col 160 = T:0) | orange 0xFBE4 |

## Text

Cap height 8 px (rows 5..12 in a 14-row box fill), advance ~5.5 px ("M:1.0ms" = 7 glyphs in 38 columns):
a proportional ~6 x 10 face. The new app uses its own fonts (no stock glyph data); width budgets above
are the constraint. Main screen: embedded-graphics ASCII FONT_6X12.
Measured stock text (FONT-MODERN D1, uirender --face-sheet STOCK-REF from work/unit/shot_slotA_exmcfix.png, 6 strings; the
--face-sheet tool is retired since CAS-FRESH-RETIRE, last in commit ab6b6b861; the numbers stand as recorded):
stem 1, cap 8, x-height 6, descender 2, digit ink 5 / advance 6 (tabular), round ink 5 / counter 3, min gap 1,
one weight, box 14 rows, air 2 px above/below text (run work/main/font_modern_sheet/d9/run.txt).

Implementation: `mcu/ui/src/main_screen.rs` (`SCREEN 3` = this reference state); host check
`cd mcu/host && cargo run --release -- --compare ../../../work/unit/shot_slotA_exmcfix.png main` = every
pixel outside the text/icon slots and the key area equals the stock shot. The stock screenshot is stock data and
stays outside this tree (`../work/unit/`, not in git; MAP.md: reference material outside): a checkout without it
cannot run this check.

## Menu tree (scope mode, from the HDS300 user manual)

F1..F4 (one row under the LCD, manual Figure 1) select the box above them; Return = one level up (closes at level 1);
"1/2" / "2/2" = page switch on F4. Stock menu time 5/10/20/30/60 s closes the bar. Line numbers = m.txt.

| Key | Page 1 (F1..F4) | Page 2 | m.txt |
|---|---|---|---|
| CH1 / CH2 | Switch On/Off; Coupling DC/AC/Ground; Probe 1X/10X/100X/1000X/10000X; Bandwidth 20MHz/Full | - | 520 |
| HOR | Acquisition Sampling/Peak Detect; Record length 4K/8K; XY mode On/Off; 1/2 | Refresh High/Low; Hor center; Counter On/Off; 2/2 | 559 |
| Measure | Measure On/Off; Source CH1/CH2; Add/Del: Freq, Period, Amp, Min, Max, PK-PK, Mean, RMS, Rise, Fall, +PW, -PW (up to 9, shown lower left) | - | 596 |
| Cursor | Type CH1 Voltage/CH2 Voltage/Time/None; A; B; AB (arrow keys move) | - | 664 |
| Trigger | Source CH1/CH2; Coupling AC/DC; Type Auto/Normal/Single; 1/2 | Slope rising/falling; Trigger center; Force; 2/2 | 732 |
| Save | Setting (Target S1..S8, Save, Call); Reference (Source CH1/CH2, Target R1..R4, Display On/Off, Save); File (Wave: name weve1..8, Source, Save csv; Image: image1..8, Save bmp) | - | 776 |
| System | Display > (Brightness 10..100 %, Backlight time 30/60/120 s/Unlimited, Menu time 5..60 s, Turned on hh:mm); System > (p1: Language, Shutdown time 10/30/60 min/Unlimited; p2: About, **Upgrade** = the new app's FW-upgrade entry, ARM 8.2); Default setting (F3 twice); 1/2 | USB MSC/HID; Factory (F2 twice); Self-cal (F3); 2/2 | 865-944 |

Mode key: scope / AWG (F1 waveform, F2..F4 parameters, m.txt 1013) / multimeter (m.txt 975) = their own screens (`mcu/ui`).
Feature decisions: 10X probe only, FFT of one or both channels, no CJK -> Language and the probe list shrink
in the new app.

## Menu bar

Source: manual p27 multimeter figure (`pdfimages -f 27 -l 27`, image 0, screen x 213..1835 / y 242..1410 of 2048 px,
scaled to 320 x 240). The figure renders the band background as RGB 56,89,120 (0x3ACF) where the unit shows 0x3A0C, and
the box fill 16,19,26 (= 0x10A3): the figure's colours map 1:1 onto the stock palette, so menu box fill = band background
0x3A0C, value highlight 209,217,228 = 0xCE9B (LIGHT_GREY), titles white.

| Element | Geometry (320 x 240) |
|---|---|
| bar | rows 209..239, ground black (gap colour 11,12,14 in the figure) |
| boxes | 4, pitch 80: cols 1..78 / 81..158 / 161..238 / 241..318 (figure 2..79 / 82..159 / 162..238 / 241..317, +-1 scale); rows 210..238; top corners rounded (corner pixel = ground) |
| title | white, centred, FONT_6X12 baseline 220 (figure ink rows ~213..221) |
| value | centred, baseline 233; current option on a LIGHT_GREY highlight (text + 2 px each side, rows 223..236), text in 0x3A0C |

Own design where the manual is silent (impact, not equality): Measure F3 = type (cycles the 12), F4 = Add/Del of that
type; Cursor A / B / AB = radio boxes (selected = whole box highlighted); confirm actions show "Again?"; Save > File:
Type Wave csv / Image bmp, File no. 1..8, Source, Save. Implementation `mcu/ui/src/menu.rs` (`SCREEN 4` = CH1 menu
over the main reference), console `KEY <name>` drives it on the unit.
Console key commands: `KEY <name>` = one press of the named key (as a physical key); `KEY <name> HOLD <ms>` = the key held for
<ms> (1..10000, else an error line) through the same key-repeat path as a physically held key (repeat every 100 ms after 500 ms,
step x1 / x5 from 1.0 s / x25 from 2.0 s on the cursor lines, CH position and trigger level), released after <ms>; V2272
(mcu/console/src/lib.rs `KEY <name> HOLD <ms>`), unit check V2287.

