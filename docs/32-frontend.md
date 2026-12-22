# 32 - Sample front end

Specifies the sample front end: per ADC pad group offset, clamp, gain, saturation and GND select, then the element
former that produces the `rec` and `raw` sample streams (docs/31 §1).

- **Code:** `fpga/hds307s/frontend.py`; low-pass `fpga/hds307s/lowpass.py`.
- **Verification:** `fpga/verify/frontend/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/14 "ADC input stage", ../docs/10 Acquisition / Channels; recovered
  stock headers `../fpga/rtl/human/adc_*_h.v` only for the RTL-IF rows.
- MCU registers: docs/46 §4 window 0x20-0x2F (rate, interleave, peak, per-lane arithmetic); register numbers below are
  stock word addresses (docs/31).

## 1. Contract (bit-exact at the sample FIFOs and at the trigger compare)
Per pad group g (a = ADC data pins of FIFO 0x4B, b = 0x4C; pin order ../docs/14), every 125 MHz clock:
| Step | Function | Registers | Src |
|---|---|---|---|
| offset | `s = adc_g + offset_g` (8 bit signed each, 9 bit sum) | 0xB2 (a), 0xB3 (b) | stock simulation |
| clamp | `c = s > hi ? hi : s < lo ? lo : s` (9 bit signed), then clamped to -128..127 (plain clamp; lo > hi has no firmware value) | hi 0xB4/0xB5, lo 0xB6/0xB7 | stock simulation; range OWN |
| gain | `p = c * gain_g`, sample = `(p + 512) >> 10`, rounded to the nearest code (stock cuts: `p[18:10]`) (gain 12 bit signed, 1024 = 1.0) | 0x59 (a), 0x5A (b) | stock simulation; rounding OWN |
| saturate | 10 -> 8 bit signed (-256..256 -> -128..127) | | stock simulation |
| GND select | coupling code 2: `pos_g[7:0]` (plain position), else the saturated sample | 0x29 bits 1:0 / 3:2, 0x37 / 0x38 | OWN |
| rate | element every `max(1, div)` clocks (`rate = 125 MSa/s / div`, ../docs/14) | 0x12/0x13 (32 bit) | stock simulation |
| interleave | 0x14 bit 1 (= 2, 250 MSa/s): both groups carry the one active channel at alternating instants; group a = first | 0x14 | stock firmware (../docs/10) + stock simulation (../docs/14 250 MSa/s) |
| packed SINGLE | interleave with a divider (v3 0x22 = 1, 0x20/0x21 != 0): an element = two consecutive interval samples of group a (lane 0 = interval n, lane 1 = n + 1), one element per 2 intervals; divider 0 (250 MSa/s) keeps (a, b) per clock | 0x22, 0x20/0x21 | OWN (deep-depth review D19: the groups sit 4 ns apart at a divider, not half an interval) |
| PEAK | 0x2B = 1: one element = (min, max) per channel over `2 * max(1, div)` clocks (stock: one pair per 2 x divider) | 0x2B | stock simulation (../docs/14 0x2B row) |
Power-up: every register 0; the `adc_trim_*` shadows power up 0.
HYPOTHESIS: 0x14 = 4/8 (500 MSa/s, 1 GSa/s) = no interleave (stock tests bit 1 only; the read-out interpolates).

## 2. New inside
- Clamp in the pad domain: the MCU precomputes over_thr = min(hi, 127) - ofs, under_thr = max(lo, -128) - ofs (signed
  10) and clamp_vals = {clip8(hi), clip8(lo)} (docs/46 §4 rows 0x26-0x2B); the FPGA outputs over_val when pad >
  over_thr, under_val when pad < under_thr, else pad + ofs. Two compares instead of four, same result as the §1 clamp
  for every pad / offset / hi / lo.
- Arithmetic pipeline per group: in reg -> offset + clamp -> MULT18 (in + out regs, `eg4.mult18`, signed) -> product
  reg -> saturate (the GND select sits in the saturation register: `gnd_sel` / `gnd_value` are frontend-local copies of the
  record, a coupling / position write applies 2 clocks later) = 7 clocks pad register to sample (stock 7, not a contract).
- Element former: down-counter of the interval (30 bit: the longest interval the MCU writes is 999,999,999 + 1 clocks; bits 31:30 of the register pair are ignored), `valid` at its end; `idx` +1 per valid element.
  DUAL: lanes (a, b). SINGLE: lanes (a, b) = CH1 n, n+1 at 250 MSa/s; packed SINGLE (a divider): lanes (a of interval
  n, a of interval n + 1), `valid` and `idx` +1 once per 2 intervals (`packed`, `pair_second`). PEAK: running min/max per group over the interval, lanes
  (a min, a max, b min, b max). PEAK ignores interleave (the MCU
  never sets both: `Acq::peak_active` needs a two-channel record).
- Hi-res (S4-7 D2-D4, row 0x23 [4:1] hires_log2 = k, map_rev 9, caps [13] hires): outside PEAK each stored lane =
  (sum of the last min(2^k, interval) corrected samples of its group in the element's interval + 2^(k-1)) >> k. The
  window = the 2^k consecutive corrected samples of the group that end at the element's sample instant: offset 0 clocks
  (its last sample = the elem_end beat = the k = 0 sample; `frontend.py`), so it lies inside the element's interval for
  interval >= 2^k (the MCU writes k = min(floor(log2(interval clocks)), 15) in HiRes, 0 otherwise; 2^k > interval is
  never written). Rounding: (sum + 2^(k-1)) >> k. Per group a 23-bit accumulator of
  sample << (15 - k), restarted at 2^14 (the rounding half) on the beat whose count has the low k bits all ones (or
  the element's first beat): the mean = accumulator bits [22:15], no output shift. k = 0 = the last sample
  (bit-identical to before). k is applied with the other acquisition fields at an element end; the pre-scale of the
  beat registered at elem_end uses the next k. PEAK ignores k; packed SINGLE: lanes 0 / 1 = group-a means of intervals n,
  n + 1; `valid` / `idx` / `fmt` and the raw stream are unchanged for every k hires k (with acq_lp != 0 both see the low-passed samples).
- Acquisition low-pass (NI10 D5, row 0x23 [7:5] acq_lp = k 0..4, 5..7 = 4, caps [2] acq_lp): k != 0 passes the
  corrected samples through two cascaded 2^k-sample boxcars, rounded (u = (4 S1 + 2L) >>> k, out = (sum of the last L u)
  >>> (k + 2)), before the trigger tap (raw), stats and the element former (rec, PEAK, hi-res; `lowpass.py`; the delay lines of 4 and 8 clocks are LUT RAM).
  SINGLE: over the 250 MSa/s sequence a0 b0 a1 b1 .. (no fs/2 image); DUAL: per channel. Latency 8 clocks + group delay
  2^k - 1 samples, the same for trigger and record (k 1..4 DUAL 72/88/120/184 ns, SINGLE 68/76/92/124 ns); -3 dB at
  45.5/20.5/10.0/5.0 MHz SINGLE (half in DUAL) for k 1..4. k = 0 = off, the ni9 path clock for clock.
  MCU (F6-MCU): HOR page 3/3 F3 Low-pass (Setting AcqLowPass, options Off + the corners by channel count) and
  `:ACQuire:LPASs OFF|1..4` write k; Setup keeps it in the seg_lp byte; on an image without caps [2] the value is stored
  0 (refused) and the field stays 0. The HOR cell shows it as the raised mode tag over a roll-off icon.
- `raw` beat every clock: lanes (a, b), `single`, `idx` = index of the element being formed (rounding rule docs/31 §1).
- Settings: arithmetic fields immediate (slow controls, docs/31 §6). Acquisition fields (rate, interleave, PEAK) are
  applied when an element ends (also when the interval register says 0, so it never sticks): no element mixes two
  settings; the element's `fmt` tells the recorder, which starts a record at its own boundary (docs/31 §6).
- Ownership: 0x59/0x5A (gain) belong to the front end (the gain is digital, ../docs/14). Shared reads (not owned):
  0x29 (fectl), 0x37/0x38 via `iface.READS`. 0x27 is carried but unused for data (the analog mux is outside). The read
  of 0xB2/0xB3 is the trigger's running mean (docs/33).

## 3. Not kept
- Stock lane swap in two-channel mode (lane 0 = group b) and the 8-sample BRAM word staging: internal to the stock
  capture word; the recorder packs elements itself, the read-out reproduces the 0x4B/0x4C mapping.
- Stock delay copies (delay chains, display min/max taps): readers take the stream at any stage (docs/31 §1).
- Pad-to-sample latency: invisible; the firmware constants (window = trigger + 0x17 + 7 - 0x1A + 0x1C in elements) are
  reproduced by the recorder from element indices, not from pipeline depth (the rec element leaves one clock after the
  element's last beat; the PEAK min/max then come from the accumulator registers).

## 4. Verification: `fpga/verify/frontend/verify.sh`
`tb_lowpass.v`: the low-pass alone against an integer model, every k, two channels and one. `tb_frontend.v`: directed +
random testbench on the emitted Verilog against a behavioural model of §1 (row `clamp`: all 256 codes at gains -2048,
-2047, 1, 1024, 2047 x offsets -128, 0, 127 x three limit pairs; all 256 codes x settings, rates
1/4/7, DUAL/SINGLE/PEAK, packed SINGLE at div 5 (lanes = consecutive group-a samples, one element per 2 intervals),
settings change mid-stream); damages: the saturation removed, the packed lanes swapped, ... -> must FAIL. Quick synthesis:
2 MULT18, 0 BRAM, LUT ~460, FF ~500 (the 33-bit interval path ~200 LUT; clamp 2 groups x compares ~120; PEAK 2 groups
x 2 nine-bit carry compares + muxes ~70; timing splits add FFs). The gain sign / width (12 bit signed, from a stock
port read; the regmap bits are HYPOTHESIS) shows a wrong scale only on the unit.
