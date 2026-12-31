# 38 - XY plot and the y model

Specifies the XY plot: one dot per element of a DUAL record in a 200 x 100 bit plane that the compositor shows (docs/39),
and the y model (sample -> screen row) that it uses. The FPGA trace renderer is removed: the MCU computes the trace spans
and writes them into the compositor's span buffer (docs/39, docs/46). Cursors and the trigger marker are MCU overlay
pixels (docs/39).

- **Code:** `fpga/scope/xy.py`, clock domain `core`.
- **Verification:** `fpga/scope/verify/xy/verify.sh`.
- **Rows** (docs/46 names, addresses there): `xy_on`, `xy_off_ch1`, `xy_scale_ch1`, `xy_pos_ch1`, `xy_off_ch2`,
  `xy_scale_ch2`, `xy_pos_ch2`. The block also reads `roll` and `ch_enable` (rows of the recorder and front-end windows).
- **Behaviour it is modelled on:** the original display path: dots in a bit plane, one per element, no dot where a channel
  is outside the trace area.

## 1. Contract
| Item | Behaviour | Rows |
|---|---|---|
| when | at each frame toggle of the compositor (`plane.frame`) with `xy_on` set the block takes a record, clears the hidden plane and draws it there; the next frame toggle shows it; with `xy_on` clear it takes nothing and the compositor shows the live spans | `xy_on` |
| settings | all XY settings (the `XySettings` struct, also `roll` and `ch_enable`) are copied together at a frame toggle in the idle or waiting state; a change shows with the next picture, one frame later | all |
| record | own reader `xy` of the record contract (docs/47 section 11): `roll` = 1 takes the filling record, else the newest finished one; the whole record, no window rows, no coupling to the host read-out | `roll` |
| y | y = clamp(((s + off) x scale >> 10) + pos, -100 .. +99) per channel, s = the 8-bit sample, off and pos 16-bit signed, scale 16-bit unsigned; the product of the 18-bit sum and the scale is kept whole (34 bit), so a large offset and scale clip and never wrap; +y = up from the screen centre; y outside -100 .. +99 is no dot, it is not clamped to the edge | `xy_off_ch*`, `xy_scale_ch*`, `xy_pos_ch*` |
| dot | per element (CH1, CH2): column = 100 + y1, row = 99 - y2 of the plane (X = CH1 to the right, Y = CH2 up, 1 pixel per code); no dot when either channel is outside; the plane address = row x 100 + column / 2 (a bit column = 2 screen columns) | - |
| channels | only a DUAL record with both channels enabled (`ch_enable` = 3) is drawn; a SINGLE / PEAK record or a channel off gives an empty plane | `ch_enable` |
| plane | 200 rows x 100 bits (`XY_PLANE` = 20000 bits), two of them in the compositor: this block writes the hidden one (core clock), the compositor reads the shown one (lcd clock) | - |

The compositor places the plane in the box at screen columns 61 .. 260, rows 19 .. 218 and draws it in the dot colour instead
of the live spans while the block's `xy` flag is set (docs/39). The flag rises at the first frame after `xy_on` = 1 that has a
complete new picture (until then the live spans stay) and falls at the first frame after `xy_on` = 0.

The overlay of the MCU follows the figure (`mcu/ui/src/fresh_look/main_chrome.rs` `xy_markers`, `mcu/ui/src/cursor.rs` `Kind::on_picture`):
the markers of CH1 = 0 and of the trigger level of source CH1 stand at the top edge at column 161 + y1, the cursor lines CH1 V are
columns, and nothing of the time axis is marked. CH2 = 0 is screen row 118 in the figure and row 119 in the time view, where the
marker and the cursor lines of CH2 count from: the figure stands one row higher than they say.

## 2. New inside
- State machine REST -> ASK -> WAIT -> CLEAR -> DRAW -> REST. ASK drops the request for one clock between two requests;
  while WAIT is open each new frame toggle withdraws the request and asks again with the new settings (a grant in the
  same clock wins). With `xy_on` clear ASK returns to REST at once.
- CLEAR writes one plane bit per clock (20000 clocks). DRAW starts only when the record is DUAL and both channels are
  enabled; otherwise the record is released after CLEAR and the plane stays empty.
- Word fetch: a store word = 2 elements = 4 samples (CH1, CH2, CH1, CH2); an odd start skips the element before the record.
  The element count runs as one 16-bit down counter (elements left - 1) with a registered zero flag; `fin` rises with the CH2 sample that takes it past zero.
- y pipeline, `Y_LAT` = 7 clocks: sample + offset (18 bit) -> multiplier (2 register stages) -> shift by 10 -> + pos -> clip.
  The same multiplier serves both channels in turn. Dot address: 3 stages, then the write; `DRAIN` = 15 clocks after the
  last sample let the pipeline run empty before the slot is given back.
- The CH1 dot position waits for its CH2 partner; a dot is written only when both are inside.

## 3. Not implemented
The renderer of the original design (trace buffer, column step and decimation timer, peak pair staging, line-buffer copies)
has no counterpart: the trace is the MCU's.

## 4. Verification: `fpga/scope/verify/xy/verify.sh`
Testbench on the emitted `xy` with a store model: the take port and the settings copy against the XY reader of the record model
(`fpga/scope/verify/model/readers.py`), each plane against the dot formula, with the clip limits, far dots (no wrap), odd start,
record lengths around 512 elements (511 to 1025), a wrapped ring record, SINGLE / PEAK / channel-off records (empty plane). Damaged copies of the source
(`damages.tsv`) must fail the plane rows; quick synthesis.
