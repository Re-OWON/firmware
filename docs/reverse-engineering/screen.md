# Screen and menus of the original firmware

What the original firmware shows, for the one version we know. Our screen: [Screen layout](../developer/28-stock-screen-layout.md).

How it was found: the main screen by reading back the picture of an HDS307S with the original firmware and FPGA image (Auto,
M:1.0ms, both channels 1.00 V DC, 250 kSa/s, trigger on channel 1, DC, rising edge), and a second picture with the generator at 4 kHz
(Trig, M:2.0us, 125 MSa/s, channel 2 off). The menus are on none of the recorded pictures: they come from OWON's user manual of the
HDS300 series, not from the device. Sure: yes for the main screen; likely for the menus.

The screen has 320 x 240 pixels. Coordinates are columns (x) and rows (y) from the top left, first and last included; colours are
RGB565. The FPGA holds them in its colour registers 0xC0 to 0xCD; the values are `DEFAULT_PALETTE` in
`mcu/fpgamap/src/glass/mod.rs`.

## Who draws what

- The FPGA: the frame of the graticule (columns 10 and 311, rows 19 and 220, 0x4A69), ticks and grid dots (0x9CD3), traces, XY and
  reference waveforms.
- The MCU: everything else, as an overlay of 4 bits per pixel. One of its colours is the key through which the FPGA picture shows.

## Bands

| band | rows | content |
|---|---|---|
| top bar | 0 to 18 | background 0x3A0C; boxes in rows 2 to 17: 1 pixel black border, fill 0x10A3 in rows 3 to 16 |
| trace area | 19 to 220 | graticule in columns 10 to 311; left markers in columns 0 to 9, right markers in columns 312 to 319 on 0x3A0C |
| bottom bar | 221 to 239 | background 0x3A0C; boxes in rows 223 to 238: black border, fill 0x10A3 in rows 224 to 237 |

## Top bar, left to right

| item | box columns | content (colour, place of the drawn pixels) |
|---|---|---|
| mode | 3 to 36 | "Auto" or "Trig", green 0x07E0, x 8 to 30, y 5 to 12 |
| run marker | 37 to 51, no box | green triangle 0x07E0, x 40 to 45, y 4 to 14 |
| time base | 52 to 102 | "M:1.0ms", white, x 57 to 94, y 5 to 12 |
| trigger position | 105 to 215, square corners; in all other boxes the corner pixels have the background colour | 0xCE9B. Memory line in row 10, x 109 to 211; window brackets at x 122 to 124 and 196 to 198 (upright at x 122 and 198, y 3 to 16, ticks in rows 3 and 16); trigger marker: triangle around x 160, rows 6 to 9, 7, 5, 3 and 1 pixels wide |
| trigger delay | 219 to 283 | "T:0.000ps", orange 0xFBE4, x 222 to 269, y 5 to 14 |
| status icons | 284 to 319, no box | USB and battery, white, x 287 to 315, y 4 to 15; battery charge green 0x07E0, x 301 to 307 |

## Bottom bar, left to right

| item | box columns | content |
|---|---|---|
| CH1 | 3 to 68 | fill 0xCE9B, "1.00 V" and coupling icon in black; tag "1": yellow square 0xFF20, x 5 to 14, y 225 to 236. HYPOTHESIS: the light fill marks the selected channel; a picture with channel 2 selected would prove it |
| CH2 | 72 to 137 | fill 0x10A3; tag "2", "1.00 V" and coupling icon in 0x6E3E, x 74 to 134, y 225 to 236; channel off: grey box |
| sample rate | 141 to 216 | "250KSa/s", white, x 154 to 200, y 226 to 233 |
| trigger | 219 to 315 | "CH1:DC", edge icon and level in the colour of the trigger source (CH1 yellow 0xFF20), x 222 to 307, y 226 to 235 |

## Markers in the trace area

| item | place | colour |
|---|---|---|
| zero level of CH1 and CH2 | columns 2 to 9, 7 rows high (y 66 to 72 at +2 div, 166 to 172 at -2 div) | colour of the channel |
| trigger level | columns 312 to 316, 9 rows high | colour of the trigger source |
| trigger time | rows 20 to 30, columns 156 to 164; the middle, column 160, is T = 0 | orange 0xFBE4 |

## Text

Measured from six texts of the main screen: one weight, proportional letters, digits all equally wide.

| measure | pixels |
|---|---|
| height of capitals / of small letters / below the line | 8 / 6 / 2 |
| stem | 1 |
| digit: drawn width / advance | 5 / 6 |
| round letters: drawn width / inner space | 5 / 3 |
| smallest gap between letters | 1 |
| box | 14 rows, 2 free above and below the text |

"M:1.0ms" takes 38 columns for 7 characters, about 5.5 each.

## Menus

From the user manual. F1 to F4 lie in one row under the display and choose the box above them. Return goes one level up and closes the
menu on the first level. "1/2" and "2/2" on F4 change the page. The bar closes by itself after the menu time.

| key | page 1, F1 to F4 | page 2 |
|---|---|---|
| CH1, CH2 | Switch On/Off; Coupling DC/AC/Ground; Probe 1X/10X/100X/1000X/10000X; Bandwidth 20MHz/Full | - |
| HOR | Acquisition Sampling/Peak Detect; Record length 4K/8K; XY mode On/Off; 1/2 | Refresh High/Low; Hor center; Counter On/Off; 2/2 |
| Measure | Measure On/Off; Source CH1/CH2; Add/Del: Freq, Period, Amp, Min, Max, PK-PK, Mean, RMS, Rise, Fall, +PW, -PW (up to 9, shown at the lower left) | - |
| Cursor | Type CH1 Voltage/CH2 Voltage/Time/None; A; B; AB (the arrow keys move them) | - |
| Trigger | Source CH1/CH2; Coupling AC/DC; Type Auto/Normal/Single; 1/2 | Slope rising/falling; Trigger center; Force; 2/2 |
| Save | Setting (Target S1 to S8, Save, Call); Reference (Source CH1/CH2, Target R1 to R4, Display On/Off, Save); File (Wave: name weve1 to weve8, Source, Save as CSV; Image: image1 to image8, Save as BMP) | - |
| System | Display (Brightness 10 to 100 %; Backlight time 30/60/120 s/Unlimited; Menu time 5/10/20/30/60 s; Turned on hh:mm); System (page 1: Language, Shutdown time 10/30/60 min/Unlimited; page 2: About, Upgrade); Default setting (F3 twice); 1/2 | USB MSC/HID; Factory (F2 twice); Self-cal (F3); 2/2 |

The Mode key changes between oscilloscope, generator (F1 waveform, F2 to F4 its values) and multimeter; each has a screen of its own.

## Menu bar

Measured from the multimeter picture on page 27 of the manual, scaled to 320 x 240; places are good to 1 pixel. The picture shows the
background of the bars as 0x3ACF where the device has 0x3A0C, and the box fill as 0x10A3, as the device has it. So its colours stand
for those of the device.

| element | place and colour |
|---|---|
| bar | rows 209 to 239, ground black |
| boxes | four, one every 80 columns: 1 to 78, 81 to 158, 161 to 238, 241 to 318; rows 210 to 238; upper corners rounded; fill 0x3A0C |
| title | white, centred, rows 213 to 221 |
| value | centred below the title; the chosen one 0x3A0C on light grey 0xCE9B, rows 223 to 236 |
