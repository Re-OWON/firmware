# 38 - Display renderer and XY plot

**Status:** the FPGA trace renderer (`render.py`, §1-§4) is in no interface-v3 image: the MCU computes the trace spans
and writes them into compose's span buffer (docs/46 §4 rows 0x68-0x6A, caps bit [0]). The module and its frozen
testbench stay until they are retired (TODO(ADAPTER-RETIRE)). The y model (§1 row 'y') and the XY plot (§5, `xy.py`)
are live: the XY block is the part of the renderer that interface v3 keeps on the FPGA.

- **Code:** `fpga/hds307s/render.py` (renderer; also holds the y / XY constants `xy.py` imports),
  `fpga/hds307s/xy.py` (XY plot).
- **Verification:** `fpga/verify/render/verify.sh` (frozen testbench on the older register layout),
  `fpga/verify/xy/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/10 "Display path" + rows 0x6C-0x71, ../docs/14 (the FPGA draws each
  record itself, no read-out request; trace colours 0xC2/0xC3; colour key: compose). Register numbers below are stock
  word addresses (docs/31). Cursors and trigger marker are MCU overlay pixels (docs/39).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| when | one picture per LCD frame: at the frame toggle take NEWEST_DONE; none -> keep the shown picture | (frame from compose) | stock simulation (per record); per frame OWN |
| apply | all display settings are taken at the frame toggle (docs/31 §6 "display at frame start") | all below | OWN |
| window | the read-out window moved 27 elements earlier: first element = last - 27 - 0x1A + 0x1C (mod slot; stock simulation: LCD lead 27.0 elements at 0x12 = 1, 2.0-2.8 columns at zip 10 / 0x12 = 5, 10), 0x20 points, zip 0x1E / interp 0x25 as the read-out | reads 0x1A, 0x1C, 0x1E, 0x20, 0x25 | lead in PASS/ZIP = stock simulation; INTERP lead HYPOTHESIS |
| SINGLE window | FMT_SINGLE in samples: ZIP first = 2 x end + 0x1C - 0x1A + s(0x22 bits 12:0) + 6 x 0x1E - 9 (stock window start = 0x1C + fine offset, from the recovered `cap_ctl_glue_h.v`; 6 x 0x1E - 9 = fit to stock simulation at ZIP 5/10/20, HYPOTHESIS elsewhere); PASS lead 42, INTERP 45 (HYPOTHESIS) | | |
| y | y = clamp(((s + 0x70) x 0x6C >> 10) + 0x6E, -100..+99) per channel (top +99: stock top clip row 20) (0x6D/0x6F/0x71 for CH2), +y = up from the screen centre | 0x6C-0x71 | stock firmware (meaning); RTL-IF (order + clamp, 200-row trace area) |
| x | the 0x20 points spread evenly over columns 0x60..0x61 (default 0..299); needs 0x20 >= columns | 0x60, 0x61 | stock firmware (0/299); spreading OWN |
| channels | DUAL: each channel with its 0x27 bit; SINGLE: the active channel only, both lanes in time order; PEAK: (min, max) per element; 0x27 bit 2 (64K single-channel mode writes 7) = CH1 only (CH2 bit masked, as fectl) | reads 0x27 | stock firmware (../docs/10); fmt OWN |
| roll | 0x26 = 1: take the FILLING record; window points before its first written element are not record data: the MCU masks them by take_len (v3 0x5A) and leaves their columns empty, so the written part sits right-aligned and grows (stock: 58/62/66 trace columns in 3 frames) | 0x26 | stock simulation; INTERP mark = centre tap HYPOTHESIS |
| style | 0x76 = 0: a column span includes the next column's first point (the last column alone); 1: vectors (includes the previous point) | 0x76 | 0 = stock simulation (one point per column; the firmware writes 0 in every recorded run); 1 = HYPOTHESIS; ZIP (0x1E > 1): neither join nor previous point, min..max only (stock simulation) |
| spans | per channel and column one (top, bottom) pair to compose (the retired render span port: addr = ch << 9 + column, data = top << 8 + bottom, signed y); columns without a point and channels off = empty (top -128 < bottom 127); `filled` toggles when the back buffer is complete | | OWN |
| xy | see §5 | | |
| unused | 0x37/0x38 (front end, docs/32) | | |

## 2. New inside
- One pass per frame: take -> clear (2 x 320 empty spans) -> CH1 -> CH2 -> release + `filled` toggle; the channels
  run one after the other through ONE resampler and ONE MULT18.
- Word fetch from the render store port as the read-out (one fetch in flight, up to 4 samples per word).
- y pipeline: s + off (carry) -> MULT18 (2 register stages inside) -> register p >> 10 -> + pos (carry) -> clamp ->
  column stage; the product only feeds a register.
- Columns: Bresenham over points (acc += columns; acc + columns >= points -> the column ends with this point), so the
  last point closes the last column; span = min / max of the column's points (+ previous point in vector mode).
- Time per frame: 640 clear + ~0x20 x (1 .. 14 interp) clocks per channel << one LCD frame (~12 ms).

## 3. Not kept
921-word 4-bit trace buffer, column step / decimation timer, peak pair staging, param_load timing,
two-samples-per-clock multiplier pairing, line-buffer copies.

## 4. Verification: `fpga/verify/render/verify.sh`
Testbench on the emitted render with the store (preloaded ramp per channel, the testbench answers takes): DUAL 600
points on 0..299 with scale 0x400 / 0x200, pos +-, off, clamp at -100..+99, dots vs vectors, CH2 off -> empty, window
10..109 -> columns outside empty, none -> no `filled`; model in the testbench from the formula. Damage: top clamp +100
-> must FAIL. Quick synthesis estimate LUT ~400 FF ~350, BRAM9K 1, MULT 3. Vector mode joins across a column boundary
only, not across frames.

## 5. XY plot (`xy.py`, live)
- MCU registers: docs/46 §4 rows 0x60-0x66 (xy_on, xy_off / xy_scale / xy_pos per channel; caps bit [4]).
- At each compose frame toggle with xy_on: take a record on the own recorder reader `xy` (scan ? FILLING :
  NEWEST_DONE), clear the 200 x 100 bit XY plane (20000 clocks), then one dot per element of the whole record (DUAL
  only; no window registers, no coupling to the read-out): y = (s + off) x scale >> 10 + pos per channel (the §1 y
  model), dot at column `XY_COL0` + y1, row `XY_ROW0` - y2 (X = CH1 right, Y = CH2 up, 1 px per code, box columns
  61-260, rows 19-218), none when either channel is outside -100..+99 (stock on the unit: no dot, not clamped to the
  edge); release the slot. A SINGLE / PEAK record or a channel off gives an empty plane.
- The plane is 200 rows x 100 bit (a bit column = 2 screen columns, as stock: column = x[7:1]; addr = row x 100 +
  column / 2; single buffer, cleared at the take; core write, lcd read); the plane BRAM and the XY layer are compose's
  (docs/39), shown in dot colour 0xA3DF instead of the live spans while xy_on.
- Box, axes and 1 dot per element are stock-observed (unit axis test, stock simulation with raw code terms); the point
  set, plane / colour ownership and the SINGLE / channel-off behaviour are HYPOTHESIS.
- Verification: `fpga/verify/xy/verify.sh`.
