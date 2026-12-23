# 44 - Unit test bank and test image (OWN)

Specifies the on-device test registers: a read-only bank that tells which clocks run, whether the PLLs lock and whether
block RAM behaves, readable even with a dead core clock; and, in the unit image only, a page of silicon
measurements (a time-to-digital converter for path delays). Purpose: measure silicon facts
the simulation cannot show, with as few flashes as possible. No product firmware function reads or writes these
registers (OWN).

- **Code:** `fpga/hds307s/testbank.py` (`UnitTestBank`; its header lists every entry), instantiated in `fpga/hds307s/chip.py`.
- **Verification:** `fpga/verify/chip/verify.sh` (chip testbench reads), cell checks
  `fpga/verify/chip/tdc_cells.py`; the results themselves are unit measurements.
- MCU access: the firmware console command `REG? <addr>` reads any FPGA register (`mcu/console`); the bank is in the
  debug window of docs/46 §2; register 0x05 `image_kind` tells the image (§1). Page 1 is in the debug and unit images, the
  unit test bank (TDC rows) in the unit image only. A row the image does not have reads 0 (docs/46 §1).

## 1. Images and how to identify them

| image | built with | test registers |
|---|---|---|
| product image (kind 1) | default | none: no bank row answers (0x91-0x9F read 0); 0x49 and 0xBE still answer on the strobe path; only the core timebase counter stays (top.py `timebase`) |
| debug image (kind 2) | `HDS_IMAGE=debug` | page 1 bank 0x91-0x9F (+ 0x49 and 0xBE on the same strobe path) |
| unit image (kind 3) | `HDS_IMAGE=unit` (needs the matching vendor-tool oracle) | page 1 + TDC rows 0x90 and 0xD8-0xDF; the oscilloscope blocks are those of the product image |
The layout is `fpga/hds307s/regmap_v3.py` TEST_ROWS (names, addresses, images) in the interface-v3 window `unit_tdc` (docs/46 §2); 0x90 = `UNIT_REV` (the layout revision, now 14); a host decoder refuses another revision.

## 2. Page 1 bank 0x91-0x9F (debug and unit images; read-only, strobe path, no clock needed)

A read of 0x90 + k drives entry k through a mux without a register on the read path, so a unit with a dead PLL still
reads which clocks run. 0x49 (fpga_ready = 1) and 0xBE (image ID) are answered the same way.
| addr | entry |
|---|---|
| 0x91, 0x92, 0x94..0x97 | Gray-coded bits 27..12 of a 28-bit counter in clk_10m, clk_125_pll0ref, clk_lcd_out, clk_lcd_pix, pll0_fb, and (0x97) the core timebase of clk_cap125_ps, counted from the release of the core from reset (0 while it is held). 0x93 and 0x98 are no rows (read 0) |
| 0x99 | bit 0 PLL3 extlock, bit 1 PLL0 extlock (raw PLL outputs; secondary evidence, the counters decide) |
| 0x9A / 0x9B | PLL0 psdone / psstep pulse counts since power-up (Gray; one psdone per psstep is a HYPOTHESIS the count checks) |
| 0x9C | BRAM probe: bit 0 done, bit 1 INIT mismatch seen |
| 0x9D | INIT mismatch count (512 words, pattern `init_word`) |
| 0x9F | word at address 5, written after the INIT check with 0xA5C3 and read back in the next clock (0xA5C3). 0x9E is no row (reads 0) |
How to read: counters twice ~1 s apart with host time: f = delta x 4096 / dt (16 bits wrap after 2.1 s at 125 MHz).
There is no in-FPGA reference clock (clk_10m is PLL3 C0; tapping clk_in would add a load to the clock pad net). Lock
bits and counts: read twice, equal. The psstep count proves the phase stepper only; the phase move itself shows in an
ADC phase sweep with a signal on the inputs.

## 3. TDC rows (unit image, `UNIT_REV` 15)

| addr | entry |
|---|---|
| 0x90 ut_rev | `UNIT_REV` (a full image reads 0) |
| 0xD8 ut_tdc_status | bits 3..0 TDC window sequence (+1 per window), bit 4 armed (2^24 `ps` clocks after power-up), bits 10..5 index of the A6 capture pair shown at 0xDF |
| 0xD9..0xDD ut_tdc_hold_half / lut / carry / fan / bram | TDC holds A0 half-period / A1 LUT / A2 carry / A3 fan-out / A4 BRAM: ones of diff_k in the last 2^15 captures |
| 0xDE ut_tdc_hold_dsp | A5 DSP hold (4 LUT4 + MULT18 input-register setup on the capture clock), as 0xD9..0xDD |
| 0xDF ut_tdc_hold_ocv | A6 hold of the capture pair selected by 0xD8[10:5] (64 capture pairs on the launch net: on-chip variation) |

| revision | adds |
|---|---|
| 7 | a pin experiment (0x04-0x08, row 5; removed in 12) + TDC A0-A4 (0x0A-0x0F) |
| 8 | A5 DSP hold (0x5D) |
| 9 | A6 on-chip-variation capture pairs (0x5E, 0x0F[10:5]) |
| 10 | same entries at 0xB0-0xB8 / 0xD0-0xD9 (interface v3 windows; earlier map) |
| 11 | the rows moved to the window of their owner: ut_rev 0x90, TDC rows 0xD8-0xDF, pin experiment rows 0xE0-0xE9 (docs/46 §2) |
| 12 | rows 0xE0-0xE9 (pin experiment) removed |
| 13 | row 0x98 (counter of the DAC clock) removed: the DAC clock is the capture clock, row 0x97 |
Addresses of revisions 7-9 are the rev-9 layout (page 2 0x04-0x0F, row 5). Revisions 1-6 (test PLLs, DRP self-test, reference-clock tests) are no longer built; their layouts and measured results
are history and not part of this tree.

### 3.1 Time-to-digital converter (TDC)
Launch = toggle FF in `ps` (clk_125_pll0ref, never stepped); captures in `ut_core` = clk_cap125_ps (PLL0 C1, stepped by
the host over the capture-phase registers). diff_k = cap_k ^ cap_ref after a second FF = 1 while the capture phase is in
[t_ref, t_k) mod 8 ns; Delta_k = 125 ps x sum over the 64 phases of hold_k / 32768. Every device under test keeps the
launch polarity (even inversions, BRAM INIT inverted), else the hold reads 1 - delay / 8 ns. A1 = 8 LUT4 instances
(INIT 0x5555, black box so the inverters are not folded), A2 = 48-bit carry chain (ones = `armed`), A3 = 4 LUT4 stages x
16 kept load FFs, A4 = block RAM clk -> do[0], A5 = 4 LUT4 + MULT18 a[0] input register, A6 = capture pairs on the launch
net.
Host procedure: refuse 0x90 != 13 (a full image reads 0); require 0xD8 bit 4 (armed) before reading A2 (unarmed A2 reads ~16384); for k =
0..63 set the capture phase to k and check the 0x9A/0x9B delta equals the commanded move (else the firmware interfered:
VOID), wait until the 0xD8 sequence advanced >= 2; per hold the median of 3 reads; sweep up and down; count psdone /
psstep from a checked start at phase 0 as one running total and return to phase 0. Run at warm steady state.
Prediction (static timing of the routed image, per device, max and min corner): Delta_pred_k = [arr(cap_k.D) -
clkarr(cap_k)] - [arr(cap_ref.D) - clkarr(cap_ref)]; A4 adds BRAM clk->do minus FF clk->q. A0 (half period): with
S = (half - ref) / 125 ps at the max corner, A0 is valid iff min(32-S, 32-0.5S) - 2 <= A0 <= max(32-S, 32-0.5S) + 2
(HYPOTHESIS k 0.77 / c +1.08 step).
Verdicts: instrument valid = A0 within that band and up / down sweeps within 1 step. PASS = each class A1..A5
r = meas / pred(max) <= 1.00 and within +- 10 % of the fabric median; an outlier class is a finding for that class, not
an image fail; r < 0.90 (route) / 0.96 (cell) = 'the vendor minimum corner does not bound bench silicon'. Both edges sit
on the 125 ps grid -> per class band max(10 %, 125 ps / pred); Delta > 7 ns = wrap, VOID for that class; A0 proves scale +
polarity only (~ +- 6 %). One image proves 'the max-corner timing bounds this placement on this unit at bench
temperature'; a claim about the design's timing closure needs a second placement (another seed), r consistent within
the band.

### 3.2 Flow gates of the unit image
- Before place and route (synthesized netlist): 12 LUT4 `ut_tdc_(lut|fan)N`, 64 `*_load*` DFF, distinct `ut_tdc_cap_*`
  DFF, the `ut_tdc_carry` chain, 1 BRAM `ut_tdc_mem`, the MULT18 `ut_tdc_dsp` (`fpga/verify/chip/tdc_cells.py`); a
  missing or merged cell = no place and route.
- After routing: every device's predicted max < 7 ns (else fewer stages, re-run); the timing gate excludes the
  intentional ps -> ut_core TDC paths (only those nets).
- Package checks as for every image.

## 4. Not in this tree yet
The host-side helpers that ran these measurements (phase sweep, TDC decode) and the procedure to
load a test image onto the unit are not part of this tree yet.
