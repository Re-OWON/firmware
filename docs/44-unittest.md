# 44 - Unit test bank and test image (OWN)

Specifies the on-device test registers: a read-only bank that tells which clocks run, whether the PLLs lock and whether
block RAM behaves, readable even with a dead core clock; and, in the unit image only, a page of silicon
measurements (pull probe of unused balls, a time-to-digital converter for path delays). Purpose: measure silicon facts
the simulation cannot show, with as few flashes as possible. No product firmware function reads or writes these
registers (OWN).

- **Code:** `fpga/hds307s/testbank.py` (`UnitTestBank`; its header lists every entry), `fpga/hds307s/probe.py` (pull
  probe balls and pulls), instantiated in `fpga/hds307s/chip.py`.
- **Verification:** `fpga/verify/chip/verify.sh` (chip testbench reads, incl. `tb_probe.vh`), cell checks
  `fpga/verify/chip/tdc_cells.py`; the results themselves are unit measurements.
- MCU access: the firmware console command `REG? <addr>` reads any FPGA register (`mcu/console`); the bank is in the
  debug window of docs/46 §2, caps bit [12] (page 1) marks the test-flag and unit images, [8] (unit test bank) and [9]
  (pull probe) the unit image. A row whose caps bit is clear is absent (reads 0, docs/46 §1).

## 1. Images and how to identify them

| image | built with | test registers |
|---|---|---|
| product image | default (caps 0x68FF) | none: no bank row answers (0x91-0x9F read 0); 0x49 and 0xBE still answer on the strobe path; only the core / dac / fe timebase counters stay (top.py `timebase`) |
| test-flag image | `HDS_TEST_FLAG=1` (caps 0xF8FF) | page 1 bank 0x91-0x9F (caps bit 12 `page1`; + 0x49 and 0xBE on the same strobe path) |
| unit image | `HDS_REDUCED=1` (caps 0x7BFF; place and route: `toolchain/README.md`, needs the matching vendor-tool oracle) | page 1 + TDC rows 0x90 and 0xD8-0xDF (caps bit 8 `unit_bank`) + pull probe rows 0xE0-0xE9 (caps bit 9 `pull_probe`); the oscilloscope blocks are those of the product image |
The layout is `fpga/hds307s/regmap_v3.py` TEST_ROWS (names, addresses, caps) in the interface-v3 windows `unit_tdc` /
`unit_probe` (docs/46 §2); 0x90 = `UNIT_REV` (the layout revision, now 11); a host decoder refuses another revision.

## 2. Page 1 bank 0x91-0x9F (test-flag and unit images, caps [12]; read-only, strobe path, no clock needed)

A read of 0x90 + k drives entry k through a mux without a register on the read path, so a unit with a dead PLL still
reads which clocks run. 0x49 (fpga_ready = 1) and 0xBE (image ID) are answered the same way.
| addr | entry |
|---|---|
| 0x91..0x98 | Gray-coded bits 27..12 of a free-running 28-bit counter in clk_10m, clk_125_pll0ref, clk_adc125, clk_lcd_out, clk_lcd_pix, pll0_fb, clk_cap125_ps, clk_dac125_ps |
| 0x99 | bit 0 PLL3 extlock, bit 1 PLL0 extlock (raw PLL outputs; secondary evidence, the counters decide) |
| 0x9A / 0x9B | PLL0 psdone / psstep pulse counts since power-up (Gray; one psdone per psstep is a HYPOTHESIS the count checks) |
| 0x9C | BRAM probe: bit 0 done, bit 1 INIT mismatch seen |
| 0x9D | INIT mismatch count (512 words, pattern `init_word`) |
| 0x9E | read-during-write word at address 5 (old 0xF405 or new 0xA5C3) |
| 0x9F | read after the write (0xA5C3) |
How to read: counters twice ~1 s apart with host time: f = delta x 4096 / dt (16 bits wrap after 2.1 s at 125 MHz).
There is no in-FPGA reference clock (clk_10m is PLL3 C0; tapping clk_in would add a load to the clock pad net). Lock
bits and counts: read twice, equal. The psstep count proves the phase stepper only; the phase move itself shows in an
ADC phase sweep with a signal on the inputs.

## 3. TDC and pull probe rows (unit image, `UNIT_REV` 11)

| addr | entry |
|---|---|
| 0x90 ut_rev | `UNIT_REV` (a full image reads 0) |
| 0xD8 ut_tdc_status | bits 3..0 TDC window sequence (+1 per window), bit 4 probe armed, bits 10..5 index of the A6 capture pair shown at 0xDF |
| 0xD9..0xDD ut_tdc_hold_half / lut / carry / fan / bram | TDC holds A0 half-period / A1 LUT / A2 carry / A3 fan-out / A4 BRAM: ones of diff_k in the last 2^15 captures |
| 0xDE ut_tdc_hold_dsp | A5 DSP hold (4 LUT4 + MULT18 input-register setup on the capture clock), as 0xD9..0xDD |
| 0xDF ut_tdc_hold_ocv | A6 hold of the capture pair selected by 0xD8[10:5] (64 capture pairs on the launch net: on-chip variation) |
| 0xE0..0xE4 ut_probe_level_0..4 | pull probe levels: bit i of word w = ball `PROBE_BALLS[16 w + i]` (`probe.py`), 2-FF synchronised |
| 0xE5..0xE9 ut_probe_changed_0..4 | pull probe sticky 'changed' bits (word layout as 0xE0..0xE4) |

| revision | adds |
|---|---|
| 7 | pull probe (0x04-0x08, row 5) + TDC A0-A4 (0x0A-0x0F) |
| 8 | A5 DSP hold (0x5D) |
| 9 | A6 on-chip-variation capture pairs (0x5E, 0x0F[10:5]) |
| 10 | same entries at 0xB0-0xB8 / 0xD0-0xD9 (interface v3 windows; earlier map) |
| 11 | the rows moved to the window of their owner: ut_rev 0x90, TDC rows 0xD8-0xDF, pull probe rows 0xE0-0xE9 (docs/46 §2) |
Addresses of revisions 7-9 are the rev-9 layout (page 2 0x04-0x0F, row 5). Revisions 1-6 (test PLLs, DRP self-test, reference-clock tests) are no longer built; their layouts and measured results
are in [history/44-unittest-revisions.md](history/44-unittest-revisions.md).

### 3.1 Pull probe
The probe balls are stock-unconfigured user-IO balls (`probe.py`), inputs only, never driven. Pull per ball: `PULL_SET`
0 = even index PULLUP / odd PULLDOWN, `PULL_SET` 1 swaps them (the current build) - a ball that follows both pulls
floats, the same level in both = tied or driven. Ball P14 stays PULLDOWN in both sets (`PULL_FIXED`: a pull-up could
suspend the FPGA, and the firmware waits on 0x49 forever). Reading: per ball >= 8 reads per pull setting; any read change
or 'changed' bit = ACTIVE (logged); else the level is recorded, floating / tied only from the two pull sets. Classes:
tied / active / follows-pull. 'Follows-pull' = no source stronger than the weak pull while observed (a tri-stated MCU
GPIO reads the same), never 'safe to drive'. Dual-purpose balls (P14 suspend, T12, T11, N11, configuration data pins,
vref, ch0..7) expect 'tied' on straps; two shorted balls with opposite pulls read noise. The 'changed' bits are not
re-armed and pulses < 8 ns can be missed; the host reads 0xE5-0xE9 before each phase step and ORs. Weak pulls on T12 / vref /
ch0..7 touch analog nodes: no analog result is judged on this image.

### 3.2 Time-to-digital converter (TDC)
Launch = toggle FF in `ps` (clk_125_pll0ref, never stepped); captures in `ut_core` = clk_cap125_ps (PLL0 C1, stepped by
the host over the capture-phase registers). diff_k = cap_k ^ cap_ref after a second FF = 1 while the capture phase is in
[t_ref, t_k) mod 8 ns; Delta_k = 125 ps x sum over the 64 phases of hold_k / 32768. Every device under test keeps the
launch polarity (even inversions, BRAM INIT inverted), else the hold reads 1 - delay / 8 ns. A1 = 8 LUT4 instances
(INIT 0x5555, black box so the inverters are not folded), A2 = 48-bit carry chain (ones = `armed`), A3 = 4 LUT4 stages x
16 kept load FFs, A4 = block RAM clk -> do[0], A5 = 4 LUT4 + MULT18 a[0] input register, A6 = capture pairs on the launch
net.
Host procedure: refuse 0x90 != 11 (a full image reads 0); require 0xD8 bit 4 (armed) before reading A2 (unarmed A2 reads ~16384); for k =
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

### 3.3 Flow gates of the reduced image
- Before place and route (synthesized netlist): 12 LUT4 `ut_tdc_(lut|fan)N`, 64 `*_load*` DFF, distinct `ut_tdc_cap_*`
  DFF, the `ut_tdc_carry` chain, 1 BRAM `ut_tdc_mem`, the MULT18 `ut_tdc_dsp` (`fpga/verify/chip/tdc_cells.py`); a
  missing or merged cell = no place and route.
- After routing: every device's predicted max < 7 ns (else fewer stages, re-run); the timing gate excludes the
  intentional ps -> ut_core TDC paths (only those nets).
- Package checks as for every image; `drive_check.py` (probe balls inputs only, drive <= stock).

## 4. Not in this tree yet
The host-side helpers that ran these measurements (phase sweep, TDC decode, probe classification) and the procedure to
load a test image onto the unit are not part of `hds307s/` yet (`toolchain/README.md` "Not in this tree yet").
