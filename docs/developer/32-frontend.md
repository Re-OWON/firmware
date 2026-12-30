# 32 - Sample front end

Specifies the sample front end: per ADC pad group offset, clamp, gain, saturation and GND select, then the element
former that produces the `rec` and `raw` sample streams (docs/31 §1).

- **Code:** `fpga/scope/frontend.py`; acquisition low-pass `fpga/scope/lowpass.py`; clock domain `core`.
- **Verification:** `fpga/scope/verify/frontend/verify.sh`.
- **Behaviour it is modelled on:** the ADC input stage of the original device, found by black-box simulation of the
  original bitstream; the arithmetic of §1 gives the same samples as the original for the same settings.
- **Rows** (docs/46 §4, names there, addresses there; all write-only, the block has no read row and no status or event
  bit): `sample_reload_lo` / `sample_reload_hi`, `interleave`, `peak` (packed: `peak`, `hires_log2`, `acq_lp`),
  `adc_ofs_a` / `adc_ofs_b`, `over_thr_a` / `over_thr_b`, `under_thr_a` / `under_thr_b`, `clamp_vals_a` /
  `clamp_vals_b`, `gain_a` / `gain_b`, `gnd_pos_a` / `gnd_pos_b`. The coupling field of `fe_ch1` / `fe_ch2` (the
  rows belong to the front-end control block, which reads the other fields) selects GND. The settings of the block are
  the struct `FrontendSettings`.

## 1. Contract (bit-exact at the sample FIFOs and at the trigger compare)
Per pad group g, every 125 MHz clock. Group a is the pin group `adc.a` = `adc_d8` .. `adc_d15` for bits 0..7; group b is
`adc.b` = `adc_d7`, `adc_d6`, `adc_d5`, `adc_d4`, `adc_d3`, `adc_d2`, `adc_d0`, `adc_d1` for bits 0..7 (`pads.py`). In DUAL,
lane 0 = group a, lane 1 = group b.

| Step | Function | Rows |
|---|---|---|
| offset | `s = pad_g + offset_g` (both 8 bit signed, 9 bit sum) | `adc_ofs_a`, `adc_ofs_b` |
| clamp | `c = s > hi ? hi : s < lo ? lo : s`, then clamped to -128..127; the over test has priority. The block takes the limits in the pad domain (§2) | `over_thr_*`, `under_thr_*`, `clamp_vals_*` |
| gain | `p = c * gain_g` (gain 12 bit signed, 1024 = 1.0); sample = `(p + 512) >> 10`: the nearest code, a half rounds up | `gain_a`, `gain_b` |
| saturate | 10 -> 8 bit signed: values outside -128..127 become -128 or 127 (-128 x a gain near -2.0 gives +256) | |
| GND select | coupling code 2 in `fe_ch1` (group a) / `fe_ch2` (group b): the sample is `gnd_pos_g` (signed 8 bit), else the saturated sample | `fe_ch1`, `fe_ch2`, `gnd_pos_a`, `gnd_pos_b` |
| rate | one element every `reload + 1` clocks, `reload` = the 30-bit value of the row pair; a rate of 125 MSa/s / div is `reload = max(div, 1) - 1` | `sample_reload_lo`, `sample_reload_hi` |
| interleave | `interleave` = 1: one active channel, the two groups carry it at alternating instants (group a first); at `reload` = 0 (250 MSa/s) an element = (group a, group b) of one clock, lanes = the samples n and n + 1 | `interleave` |
| packed SINGLE | `interleave` = 1 with `reload` != 0: an element = two consecutive interval samples of group a (lane 0 = interval n, lane 1 = n + 1), one element per 2 intervals. The two groups sit 4 ns apart at a divider, not half an interval, so group b is not used: not in the record and not by the trigger (docs/33 §1) | `interleave`, `sample_reload_*` |
| PEAK | `peak` field = 1: one element = (min, max) per group over one interval, lanes (a min, a max, b min, b max); the interval is `reload + 1` clocks as written, so for a PEAK acquisition without interleave the MCU writes `2 x div - 1` (the block does not double) | `peak`, `sample_reload_*` |

Power-up: every setting 0; the interval former starts with `elem_end` high and the zero flags of the reload at 1, so a
first element never takes 2^30 clocks. PEAK ignores `interleave` (the MCU never sets both).

## 2. Inside
- **Clamp in the pad domain.** The MCU precomputes `over_thr = min(hi, 127) - ofs` and `under_thr = max(lo, -128) - ofs` (signed
  10 bit) and `clamp_vals = {clip8(hi), clip8(lo)}` (docs/46 §4). The block outputs the high value of `clamp_vals` when
  pad > `over_thr`, the low value when pad < `under_thr`, else pad + offset (the low 8 bits of the sum, which then lies in
  -128..127). Two compares instead of four, the same result as the §1 clamp for every pad / offset / hi / lo (the
  comparison of the two forms is part of the testbench).
- **Arithmetic pipeline per group** (registers in order): pad register -> offset sum and the two compares -> clamp output
  (`clamped`) -> MULT18 (input and output registers inside the DSP block, `eg4.mult18`, signed 18 x 18) -> rounded product
  (`scaled`, 10 bit) -> saturation register (`sample_d`, the GND select is in it) -> sample register (`sample`, after the
  low-pass). That is 7 clocks from the pad register to the sample register. `gnd_sel` and `gnd_value` are frontend-local
  copies of the coupling field and of `gnd_pos_g`, so a coupling or position write applies 2 clocks later (copy, then
  saturation register). The pipeline depth is not a contract; readers use element indices (§3).
- **Element former.** A down-counter of the interval (30 bit, `INTERVAL_BITS`; the longest `reload` the MCU writes is
  999,999,999, so a 30-bit counter suffices and bits 31:30 of the row pair are ignored). The register `elem_end` is high on
  the last beat of an interval; the next beat reloads the counter. `idx` increments by one per element.
  DUAL: lanes (a, b). SINGLE: lanes (a, b) = the samples n, n + 1 at `reload` = 0; packed SINGLE (a divider): lanes
  (group a of interval n, group a of interval n + 1), `idx` +1 once per 2 intervals. PEAK: running min and max per group
  over the interval including its last beat. Lanes 2 and 3 are 0 in DUAL and SINGLE.
- **Rec element timing.** The element and its `valid` appear together two clocks after the last raw beat of the element
  (`REC_D` = 1 behind the clock after that beat); the min / max and mean accumulators then include the last beat.
- **Hi-res** (`peak` row field `hires_log2` = k): outside PEAK each stored lane = (sum of the last min(2^k, interval)
  corrected samples of its group in the element's interval + 2^(k-1)) >> k. The window = the 2^k consecutive corrected
  samples of the group that end at the element's last beat (its last sample = the k = 0 sample); the MCU writes k =
  min(floor(log2(interval clocks)), 15) in HiRes and 0 otherwise, so 2^k > interval is never written. Per group a 23-bit
  accumulator of sample << (15 - k), restarted at 2^14 (the rounding half) on the beat whose count has the low k bits all ones
  (or the element's first beat): the mean = accumulator bits [22:15], no output shift. k = 0 = the last sample. k is applied
  with the other acquisition fields at an element end; the pre-scale of the beat at `elem_end` already uses the next k. PEAK
  ignores k. Packed SINGLE: lanes 0 / 1 = group-a means of intervals n, n + 1. `valid`, `idx`, `fmt` and the `raw` stream do
  not depend on k (with `acq_lp` != 0 both the trigger tap and the stored samples see the low-passed samples).
- **Acquisition low-pass** (`peak` row field `acq_lp` = k, 0..4; 5..7 act as 4): k != 0 passes the corrected samples
  through two cascaded 2^k-sample boxcars, rounded (L = 2^k, S1 = the sum of the last L samples x; u = (4 S1 + 2 L) >> k, out
  = (the sum of the last L u) >> (k + 2)), in front of the `raw` tap, the stored samples (rec, PEAK, hi-res) and so stats
  (`lowpass.py`; the delay lines of 4 and 8 clocks are LUT RAM). SINGLE (`interleave` = 1): over the 250 MSa/s sequence a0 b0 a1 b1 ..
  (no fs/2 image); DUAL: per channel. Latency 8 clocks + the group delay of 2^k - 1 samples against k = 0, the same for trigger and record
  (k 1..4: DUAL 72 / 88 / 120 / 184 ns, SINGLE 68 / 76 / 92 / 124 ns); -3 dB at 45.5 / 20.5 / 10.0 / 5.0 MHz SINGLE
  (half in DUAL) for k 1..4. k = 0 = off: the unfiltered path, clock for clock. The MCU writes k from its Low-pass setting.
- **`raw` stream:** a beat every clock: lanes (a, b), `single` = the applied interleave setting, `idx` = the index of the
  element being formed (rounding rule docs/31 §1). `packed` = packed SINGLE is applied: the lanes are still (a, b), but only
  group a is recorded. `second` = packed and the beat lies in the second interval of its element (n + 1), else 0.
- **Settings.** The arithmetic fields (offset, clamp, gain, GND) apply immediately (slow controls, docs/31 §6). The acquisition
  fields (interval, `interleave`, `peak`, `hires_log2`) pass two register stages and are applied when an element ends,
  also when the interval is 0 (so the former never sticks); no element mixes two settings, and the element's `fmt` tells the
  recorder, which starts a record at its own boundary (docs/31 §6). The record start (`restart`, one clock) ends the element
  being formed `RESTART_LOAD_CLOCKS` = 3 clocks later, so a new interval never waits for the end of an old one; the
  element index goes on and a pair of packed SINGLE starts anew. The acquisition low-pass setting is not delayed to an element end:
  it takes `SETTLE_CLOCKS` = 44 clocks (low-pass 42 + sample register + `REC_D`) until no element holds an older setting.
- **Ownership.** `gain_a` / `gain_b` and the other rows above belong to the front end (the gain is digital). The coupling
  field of `fe_ch1` / `fe_ch2` is shared with the front-end control block. The trigger's running mean is read from the
  trigger block, not from here (docs/33).

## 3. Not part of the contract
- Sample-word staging and which lane carries which channel on the way to the FIFO read-out: internal; the recorder packs
  elements itself and the read-out reproduces the FIFO mapping.
- Delay copies of the stream: readers take the `raw` or `rec` stream at the one point given here (docs/31 §1).
- Pad-to-sample latency: invisible; the recorder derives window positions from element indices, not from pipeline depth
  (the rec element leaves after the element's last beat; the PEAK min / max then come from the accumulator registers).

## 4. Verification: `fpga/scope/verify/frontend/verify.sh`
`tb_lowpass.v`: the low-pass alone against an integer model, every k, two channels and one. `tb_frontend.v`: directed +
random testbench on the emitted Verilog against a behavioural model of §1 (row `clamp`: all 256 codes at gains -2048,
-2047, 1, 1024, 2047 x offsets -128, 0, 127 x three limit pairs; all 256 codes x settings, intervals
1 / 4 / 7, DUAL / SINGLE / PEAK, packed SINGLE at an interval of 5 (lanes = consecutive group-a samples, one element per 2
intervals), settings change mid-stream, hi-res, the low-pass); damages (`damages.tsv`): the saturation removed, the packed
lanes swapped, an off-by-one compare, ... -> must FAIL. A quick synthesis runs with the verification (the resource figures of the block are in the resource table of the whole core, docs/31 §8).

## 5. Firmware use
The firmware (`mcu/scope-core/src/fe.rs` `front_end`, written by `mcu/fpgamap/src/fe.rs`) writes all three clamp rows
(`over_thr_*`, `under_thr_*`, `clamp_vals_*`) and `gain_*` of both groups with every front-end write, from the
calibration record. The clamp is a symmetric pair (hi = -lo = a magnitude of at most 127; with one channel on see below; with
two channels on, 127). The gain is the calibrated word of the channel and range
(calibrated |gain| < 2048; 1024 = 1.0), at one channel on the other group gets a matched word (below); a GND-coupled
channel with two channels on gets 1024; an inverted channel gets the negated gain. The firmware masks `gain` to
12 bits and applies no other limit.

**One channel on: the match of the two groups.** Both ADC halves then sample the same input behind the same offset DAC,
but differ slightly in gain and offset (one unit, CH1 alone: gain +1.83 %, offset -0.69 code, group b against group a). The channel's own
group (CH1: a, CH2: b) keeps its calibrated words; the other group is matched to it:
- **Measured** (Self-cal, `mcu/scope-core/src/selfcal.rs`; stored per channel in the settings file with the self-calibration): `gain` =
  own word x ratio / 16384, `adc_ofs` = the stored trim (whole codes before the gain, so up to half a code x gain stays).
  The clamps are 127 less the magnitude of the trim at the group with the smaller gain, and that times small / large gain at the other, so a
  clipped signal ends at the same code in both groups.
- **Not measured** (never run, or a settings file of an older firmware): the words of the calibration record: `gain` plus (CH1) or minus (CH2) its
  skew word, `adc_ofs` from its two trims, both clamps 127 less the magnitude of the trim.

The match comes from two measurements, each with one channel alone at 250 MSa/s:
- **Trim** (Self-cal, no signal): positions of 5 px from -60 to +60 px, with the gains +1.0 (own
  group) and -1.0 (other group), so the mean of a record is half the difference of the two groups. The difference is a
  staircase, no line: the positions are weighted by the time a sine of 62 codes spends at them. The weighted slope is
  the fallback for the gain.
- **Gain** (console `SCAL GAIN`): the ratio of the two groups on a full-height sine of 1.003 MHz from the scope's own
  generator. Once stored it stays through later Self-cal runs.

Console: `SCAL? <1|2> AD` (stored ratio and trim), `FE?` (the words in force).
HYPOTHESIS: one match serves every range (it is measured on one). The time difference of the halves is not corrected.
