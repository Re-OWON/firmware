# scope-core

Model and pure analysis of the app. No bus access and no row address: it reads register values and
the generated field packers (`regs::gen_mode` / `fe_ch` / `ser_cfg`) only, and has no path to
`fpgamap`, so `Bus` is not in reach (held by the architecture checks).
Tests: per module, `cargo test -p scope-core`; test data: `mcu/README.md`.

## Modules

Every `pub mod` of `src/lib.rs`; `decode` and `acq` have their own page. Private: `listed_enum`
(the macro behind enums with a label list) and `slow_str`.

- `acq`: acquisition setting, trigger, record layout and read-out
  ([src/acq/README.md](src/acq/README.md))
- `autoset`: the Autoset search; `bode`: the frequency-response sweep plan; `tone`: the single-bin
  DFT the sweep reads
- `chan_math`: Math channel and low-pass; `channel`: the name of an input channel; `crc`: the one
  `crc32`
- `decode`: the ten serial decoders ([src/decode/README.md](src/decode/README.md))
- `fe`: front end (range, coupling, offset, calibration); `half_gain`: gain ratio of the two ADC
  halves
- `fft`, `fft_mcu`, `fft_peaks`, `fft_view`: FFT view setting, MCU run FFT, peak table and THD,
  the drawn trace
- `file_result`: how a file action ended; `record_view`: the acquisition state the readers of a
  record need; `ref_shown`: REF slot state with the Mask band; `refwave`: REF layer word and slot
  record
- `focus`, `key`: the key focus model and the key codes
- `gen`, `gen_field`, `gen_mod`, `gen_settings`, `wave_math`: the generator model (shapes,
  calibration record, register values, modulation steps, settings, file preview)
- `hold`, `trig_align`: display hold modes (with equivalent-time sampling, `hold_ets`), sub-sample
  trigger alignment
- `instrument`: instrument-level state types; `user`: the user's saved choices; `setup`: the
  instrument setup and what follows from it
- `interp`: read-out interpolation; `readout`: the read-out arbiter; `phase`: the capture phase
  and its verdict
- `meas_stream`, `measure`: measurements over the record stream
- `num`, `numfmt`, `text`: integer helpers, the SI number digits, the text buffer and digit writer
- `selfcal`: self-calibration; `serial_rows`: serial-trigger row values
- `spans`, `window`, `take`, `take_loop_args`, `timebase`: trace spans, read-out window,
  held-record take plan and the console arguments of the take loop, time base

## Rules behind the module headers

The long explanations of modules whose header is cut to 8 lines.

### timing_cycles (example)

Cycle proxy of the PEAK Timing measure (meas_stream::Timing, the fw's call order: a Levels pass
over the lane's pops, then `Timing::of(.., true)` fed 64 u8 codes at a time like fpgamap
take-run `feed_timing`, then `finish`), as a thumbv7em-none-eabihf program for qemu-arm user
mode (fft_cycles.rs is the FFT twin). Build it for thumbv7em with `--features cycle-proxy`, run
it under qemu-arm one instruction per translation block, and count the executed instructions
between the marker syscalls (getpid), weighted with the Cortex-M4 cycle table. Workload: a PEAK
record of a sine, 2 lanes (lane 0: 100 codes peak; lane 1: 60 codes peak, +10 offset, a quarter
period late), each pair = (min, max) of 8 sub-samples of its two nominal steps + 2 codes of LCG
noise. argv[1] = sine period in pops (decimal, default 100 = 10 kHz at 1 us per pop), argv[2] =
pairs per lane (default 8192). Prints per lane: zone changes of the (m, m) stream, rising edges,
period (1/256 steps), a result checksum (equal for two builds that compute bit-exactly the same).

### bode

Frequency response ("Bode"): the generator steps over log-spaced frequencies; at each the
measure read 0 of CH1 and CH2 bins the tone (tone.rs) and the gain CH2 / CH1 goes into the Trend
lane at a fixed range (no autoscale). Ratio only: the plot is CH2 against CH1, whatever the
generator's own level; a point above the generator shape's limit (`gen::Shape::max_uhz`) ends
the sweep. Menu: Measure > Bode (Start, Stop, Points, Go); the app runs it (app::bode), this
module is the plan.

A point counts after SETTLE fresh measure updates whose two bins are at the point's tone
(`tone::Bin::step` = the point's phase step at the record's rate: a record of the previous tone,
or one bined with the previous tone, does not count); after GIVE_UP fresh updates without that
it is a gap (too few periods in the record, above 0.4 x the sample rate, a channel off or flat),
drawn at the bottom edge of the plot. The ring holds the gains as measured; the plot
(hold::Hold::draw_trend) shows those outside PLOT_MDB at its edge, BODE.CSV (files::bode_csv)
writes them all.

### interp

Read-out interpolation on the MCU (interface v3 has no FPGA read-out interpolation; the MCU does
it). Bit-exact model of the FPGA resampler's interpolation mode: `ratio` outputs per input,
8-tap Lanczos-4 polyphase, 16 phases, coefficients normalised to 2^14 per phase.
- Window w[0] oldest .. w[7] newest; the outputs of a window lie between w[3] and w[4]: output k
  at w[3] + phase/16. A run over inputs x[0..n] gives (n - 7) * ratio outputs; output j of input
  m (m >= 7) = x[m - 4] + k / ratio (the MCU starts the source take 3 samples early:
  `Window::interp_source`).
- Phase of output k = floor(16 k / ratio): the RTL's Bresenham step (q, rem) = divmod(16, ratio)
  (ratio > 31: 0, 16) gives exactly this sequence (err = 16 k mod ratio).
- Value = clamp(round_half_up(sum c * w / 2^14), -128, 127) (RTL stage 5: floor + bit 13, clamp
  on the 30-bit acc).

### gen_settings

The generator settings model: shape, frequency / period, levels at the load, symmetry,
duty, edges, built-in waveform, load and the open-circuit amplitude limit, with the limits that
tie them together. The screen (`ui::gen_screen::GenUi`: row selection, alternate-field bits,
digit cursors, the key notes), the SCPI tree and the console read / write this one struct
(`App::gen`); none of them owns a copy. Saved form (`GenSettings::saved_bytes` / `restore`, the
settings record's optional generator block `settings::Saved::gen`): shape, Type, frequency /
period, levels, symmetry, duty, edges and load; never the output state (power-up = off), the
modulation (power-up = Off) or a file / serial test frame Type (power-up shape). The generator
zero trim is `settings::Saved::gen_zero`.

Levels are AT THE LOAD (gen.rs): amplitude >= 10 mVpp, every level within +-peak, peak = half
the record's largest open-circuit amplitude seen at the load (spec: amplitude 2.5 Vpp at 50 ohm,
offset (High Z) +-(2.5 V - A/2), i.e. 5 Vpp open circuit).

### tone

Tone bin (frequency response, phase / delay): one single-bin DFT (Goertzel bin, computed as a
direct correlation) of a record lane at a known frequency, the generator's. It runs inside the
measure take's read 0 (meas_stream::LevelHistogram::with_tone: the same pops, no sample copy, no
new buffer), so CH1 and CH2 of one shown record each give one complex bin; gain, phase and delay
are ratios of the two bins.

Correlation: X = sum x[n] (cos - j sin)(2 pi r n), r = f / rate cycles per sample as a Q32 phase
step; the sine comes from the FFT's Q15 table (fft_mcu::sin_q, period 16384: phase >> 18,
rounded), so host and target give bit-identical sums (integer only). Integer cycles: only the
first `len` samples count, `len` = the longest prefix holding a whole number of periods (floor(N
r) / r): the negative-frequency image cancels to within one sample's share, no window is needed;
`Acc::finish` removes the DC share. A sine of amplitude A on the bin gives |X| = A len 32768
/ 2.

Limits (`Cfg::of`): >= MIN_CYCLES periods in the record and r <= MAX_STEP (0.4 cycles / sample:
well below Nyquist, no alias of the tone itself); else no bin ('-'). A peak-detect record (min /
max pairs) has no sample rate in the DFT sense: the caller passes no tone.

### half_gain

Gain ratio of the two ADC halves from a signal: the unit's own generator, sine TONE_UHZ, on one
channel alone (which both halves sample, `selfcal`). Console `SCAL GAIN`; the result is stored
once and kept across Self-cal runs.

Three kinds of record, each read as the magnitude of its tone bin (`tone`), RECORDS of each,
summed. The pads carry own = p and other = k p:
  S: gain words +1, +1       (`HalfMatch::Sum`)   |X| ~ 1 + k
  P: gain words +1, -1       (`HalfMatch::Probe`) |X| ~ |1 - k|
  K: gain words +1, -922/1024 (`HalfMatch::Skew`) |X| ~ 1 - 0.9 k
P / S gives k or 1 / k; K / S tells which of the two. A change of the generator level between
the records enters k only times 1 - k (0.2 % of level = 0.004 % of k). K / S alone would give k
too, but up to 0.14 % off: the FPGA rounds pad x 922 / 1024 to a whole code, a sawtooth of 10
codes period that changes the fundamental of a 66-code sine by about 0.1 % (test
`skew_words_alone_are_biased`). The words +-1.0 round nothing.

The same rounding acts on every trace shown: the gain words near 0.94 change the fundamental of
each half by up to about 0.2 %, by an amount that depends on level and offset. The shown codes
of a perfectly matched pair therefore differ by up to 0.4 % in fitted amplitude (calculated),
and a ratio read from them is not the ratio at the pads.
The ratio at the pads depends on the frequency, so one gain word matches one frequency only;
the ratio is measured at TONE_UHZ (1.003 MHz).

### readout

The read-out arbiter: who may read the FPGA's record FIFOs (CMD_TAKE .. CMD_RELEASE) or the
0x60-0x64 read-back, and the one window-code buffer those readers share. A reader `claim`s a
`Holder` and the take sequences (`window::take`, `fpgamap::window::take_record`,
`fpgamap::start::take_record`,
`csv::RecordExport::take`, `take::write_step`, `phase::measure`) require `&mut Claim`, so a
reader that forgot to claim does not compile. A claim is released when it is dropped.

The table (`ROWS`, one row per requester, the sites named in its comments; "refuses" = the claim
fails while that holder holds; "preempts" = the caller aborts that holder first, then claims, as
`TakeRunner::abort` on the key and SCPI paths; a claim made while a preempted holder still holds
fails like a refusal). Host test `table_rows` writes every row out.

A holder never claims twice at once (its own bit set: refused). `Scan` claims around the phase
choice of a start (`mcu/fw/src/acquire.rs`, `Acquire::start`: the takes of `phase::measure`); its entries
also query the gate (`refusing`) first and preempt the take-run before the restart. The window
buffer (`Claim::codes`) belongs to Screen and Csv only; the table makes the two refuse each
other (host test `window_users_exclude_each_other`). What each holder uses is in `uses`; the
build fails when two that share something may hold at once.

The take loop (on from boot) ends a run and starts the next one in the same pass, also on a held
record, so a TakeLoop claim is held at every console dispatch, in RUN and STOP. A Console claim
therefore preempts the loop run as the SCPI screen read-out does (`claim_preempting`); a console
SHADOW single run (`TakeRun`) ends by itself and refuses.

### refwave

Reference waveforms (slots 1 to 4): the FPGA REF layer word of a trace span, the saved slot
record (one 4096 B cluster of SYSTEM/NREF.BIN, crate settings::nref) and the upload into the
FPGA REF RAM.

FPGA REF layer: 4 slots (span_ptr lanes 3..6) x 300 columns of one
16-bit word each; the layer holds the signed span words of the live lanes
(`spans::Span::port_word`). A pixel of plot column c, trace row y (+y up, -100..=99) shows the
REF colour when the slot's ref_show bit is set and the column's bottom <= y <= top. A column
without a trace holds the empty span, which never hits; the upload always writes all 300
columns. Below the CH spans, above the graticule; one colour for all slots. Write-only: the MCU
keeps no copy (the file is the copy).

The saved record keeps its own word, the span biased by 128 (`word`: `top + 128`, `bottom + 128`
as unsigned bytes), so the file stays valid whatever sign convention the layer takes; `port_word`
converts at the upload (`fpgamap::refwave::upload`).

Slot record (one cluster, `CLUSTER` bytes; all multi-byte fields LE):
- 0..4 magic "NREF", 4..6 version, 6 source channel (0 = CH1), 7 V/div index (fe range), 8
  time/div index (acq timebase), 9 probe index (menu option: 0 = 1X, 1 = 10X, 2..5 = 1 / 10 /
  100 / 1000 mV/A), 10..610 the 300 column words, 610..614 CRC-32 (IEEE, = crc::crc32) of
  bytes 0..610; the rest of the cluster 0xFF.

Anything else is a `Stale` slot: no magic (erased, zeroed) = Empty, another version =
OtherFormat, a torn or damaged record = Lost.

### chan_math

LPF: Op::Lpf1 / Op::Lpf2 low-pass one channel of the shown record instead of combining two: a
single-pole IIR y += (x - y) / 2^k on the ground-referenced lane value (10 fraction bits in an
i32, primed with the first sample it sees), k = `CUTOFF_SHIFTS[cutoff]`; the cutoff -3 dB point
is `CUTOFF_OPTIONS` of the sample rate (exact for alpha = 2^-k: cos w = 1 - alpha^2 / (2 (1 -
alpha))). State = one `Option<i32>` per PEAK bound in `Lpf` (`LpfState`, 16 B; a Sample record
uses the lower one; no buffer); the unit is the filtered channel's V/div. The stream must run in
record order (it does: `PairStream` lives over a whole record pass); a restart of the stream
restarts the filter.
Start transient (`display_read`, pre-roll): the filter starts from its priming, so the display
take reads min(4 << k, samples before the window) samples early; they are filtered, not drawn,
and the transient has decayed to e^-4 by the first drawn sample. Only a window at the very start
of the record (fewer samples before it) keeps a shorter pre-roll. A Sample record is filtered
per sample (a ZIP window is read as a PASS window of its span, an INTERP window filters per
source sample before the interpolation); a Peak-detect record holds min / max pairs only, so
each bound is filtered per pair and its cutoff is relative to the pair rate, not the sample
rate.

Channel math (MATH): the paired-lane stream. Pure, no sample buffer: the caller pops up to
`STAGE_POPS` pops of lane A (`PairStream::lane_a`, staged here), then the same record indices of
lane B (`PairStream::lane_b`), which emits one ground-referenced i16 math code per index into
the caller's buffer. The caller feeds those codes to the existing consumers (spans, measure, FFT
load).

Codes: a sample code is the low byte of a pop (i8; 1 code = 1 screen px, `fe::PX_PER_DIV` codes
per division, see the header of measure.rs); its ground is the channel position `pos` (the GND
marker code, `mean_gnd_milli_code` in measure.rs). Lane value a = code_A - pos_A, b = code_B -
pos_B (codes of the own V/div).
Math code m (0 = 0 V / 0 V^2, `fe::PX_PER_DIV` codes per division of `Math::unit`):
- Add / Sub: the unit is the coarser V/div vC = max(vA, vB): m = round((a vA +- b vB) / vC);
  equal V/div: a +- b;
- Mul: the unit is vA x vB per division: the product a vA/25 x b vB/25 = m (vA
  vB)/25, so m = round(a b / 25), independent of the V/div ratio.

Rounding: half away from zero (`div_round`), exact integer arithmetic (i32 only: no i64 division
in the flash).
i16 range: |pos| <= fe::POS_SPAN = 75 (clamped in `Math::new`), so |a|, |b| <= 128 + 75 = 203;
Add/Sub scale each lane by <= 1: |m| <= 406; Mul: |m| <= round(203^2 / 25) = 1648. Both fit i16
with margin (clips to the screen span).
PEAK: each lane's pops come as (min, max) pairs; a pair of A and the same pair of B combine as
outer bounds: Add lo = minA+minB, hi = maxA+maxB; Sub lo = minA-maxB, hi = maxA-minB; Mul lo/hi
= min/max of the four corner products. The scaling + rounding is monotone in a and b, so the
bounds are the codes of the corners.
A PEAK lane = consecutive pop pairs (2i, 2i+1) of one interval, (max, min) as the ZIP window
holds them (window.rs); each pair is sorted before combining (so a swinging envelope with the
pair in the other order gives the same result) and emitted as (lo, hi).
Channel rule: Math on forces both channels on (`ch_on_with_math`), also for LPF1 / LPF2.

### fft_peaks

FFT peak table + THD: the top five peaks of the shown spectrum (frequency, dBFS) and the total
harmonic distortion of the strongest one, from the trace the view draws (`fft_view::Trace`: what
is on the screen, so Average / Max hold show their own table).

Resolution: a peak is one of the 300 view columns (a column folds the strongest of its bins), so
its frequency is the column centre, span / 300 wide; the strongest peak takes the exact bin of
the last run (`Trace::peak`) when that bin lies in its column. A peak is a local maximum outside
the DC lobe columns (`Trace::dc_bins`), at least MIN_SEP columns from a stronger one, within
WINDOW_CODES (60 dB) of the strongest and at least NOISE_CODES (10 dB) above the trace minimum.
THD = sqrt(sum of the harmonic powers 2..=HARMONICS / fundamental power) (the amplitude ratio)
of the harmonics that lie inside the shown span and clear the same threshold (a harmonic in a
neighbouring column of the fundamental cannot be resolved: no THD). The harmonic's level is the
strongest of its column and the two next to it; without the exact bin the fundamental lies
anywhere in its column, so harmonic h is searched h / 2 columns to each side, and harmonics too
close for that give no THD.

The DC lobe columns take no part in the comparison of a column with its left neighbour, so
the first column after them may be a peak and row 0 is the marker's peak (`Trace::peak`: the
strongest bin outside the lobe). A column that can hold a bin of the main lobe of the
fundamental is never read as a harmonic: the lobe reaches `dc_bins` bins to each side of the
peak bin, a column holds at least span / COLUMNS bins, so that many columns (rounded up) to
each side; a harmonic whose search range reaches them gives no THD.

### serial_rows

The serial-trigger row values of a decode setup: from the decode options
(`decode::menu::DecodeOptions`) and the value to trigger on (`SerialValue`), the numbers the
FPGA's serial trigger (type 6) is programmed with: pattern, mask, cfg, bit period and slope.
Pure table work on `decode::menu` + the `decode::patterns` const fns; no bus access (the writes
are the trigger setup's).

Row layout (the rows are declared in `fpga/hds307s` module `rows_trigser`, row `ser_cfg` and its
neighbours, and generated into `regs`): 0x40-0x43 `ser_pattern` and
0x44-0x47 `ser_mask` (64 bits each, low word first), 0x48 `ser_cfg` ([5:0] N - 1, [7:6] mode 0
async / 1 I2C / 2 SPI, [8] SPI clock edge (1 = falling), [12:9] idle count K, [14:13] framing 0
plain / 1 CAN / 2 UART byte pair), `trig_time` (0x39 / 0x3A) = the bit period in 8 ns clocks,
0x3F [2:0] = 6 = serial; N = 2 .. 64. The combinations written here are the ones listed below.

Bit order: the samples are taken in time order after the start edge; the first sample lands at
pattern bit N - 1, the last at bit 0 (so an MSB-first byte compares as the byte itself). Unused
high bits and masked bits: pattern 0, mask 0.

What is compared, per protocol (the samples start AT the start edge, so sample 0 is the start
bit / SOF / the first address bit):
- UART: start bit, 7 or 8 data bits LSB first, the parity bit when set, one stop bit (frame F =
  9 .. 11), slope falling; `id` = the data byte (7-bit: the low 7 bits). K = 1 (the stop bit).
  With `data` (byte 2): byte 1 frame + byte 2 frame (N = 2 F), framing UART pair: the engine
  waits after each byte for the next start edge (any gap) and compares the latest two bytes at
  each byte end, so a pair matches anywhere in the data, also inside a back-to-back burst (bytes
  are framed from the first idle gap). Without byte 2 the rows stay the one-frame ones, not a
  pair with byte 2 masked: that would hit one frame late and hold a lone byte until the next
  one.
- LIN: the protected-ID byte (start, 8 bits LSB first, stop; N = 10), `id` = the 6-bit ID,
  parity bits added. The break / sync are not compared (the engine frames single bytes): any
  byte equal to the PID after an idle bit also matches. Always 8 bits no parity (the LIN frame),
  whatever the UART Bits / Parity items say.
- CAN: CAN_H levels (dominant = high), slope rising, framing CAN (the engine starts a frame
  after 6 idle bits, more than the 5 recessive bits stuffing allows inside a frame); `id` = the
  standard or extended ID. The engine removes the stuff bits, the samples are the logical bits:
  standard SOF, ID 11, RTR, IDE = 0, r0, DLC 4 (N = 19), + data byte 1 (N = 27); extended SOF,
  ID 11 (`id` [28:18]), SRR = 1, IDE = 1, ID 18 ([17:0]), RTR (N = 33), + r1, r0, DLC 4, data
  byte 1 (N = 47). r0 / r1 / DLC are masked; RTR is masked without a data byte and compared as 0
  (data frame) with one. Each recessive-to-dominant edge of the frame restarts the bit grid, so
  the clock error is checked at +-3 % (about 5 % ideal).
- I2C: the 7-bit address MSB first, the R/W bit (compared only when `rw` is set) at the clock
  rising edges (N = 8); with `data`: + ACK (masked) + data byte MSB first (N = 17). Start = SDA
  falls while SCL high (slope falling); mode 1, no period, no K. The ACK of the address alone is
  never compared.
- SPI: one 8 bit word on the data lane at the clock edge of the SPI Edge item, in the SPI Order
  item's order. Mode 2, no period, no K. Start = the first such edge after a pause, also inside
  a word. The engine measures the clock itself: a pause is longer than 4 clock periods, the
  decoder's rule (`decode::spi`), or longer than 8.4 ms. After a settings write the 8.4 ms count
  from the write, and alone until two edges have shown the period. Words with shorter pauses
  between them are one burst: only its first word can trigger. A clock below about 120 Hz never
  triggers.
- DMX, Modbus, 1-Wire, NEC: the UART byte rows; `data` / `ext` / `rw` are ignored there and for
  LIN / SPI.

`source_ch2` is the channel the trigger source is set to: the decode input for the one-lane
protocols, the DATA lane for I2C / SPI (CH2 unless the lanes are swapped; the other channel is
the clock).

### fft_mcu

MCU run FFT: the spectrum of a held record computed on the MCU in the 16 KB arena (take.rs
ARENA_POINTS = 4096 complex points of i16), one compute step per main-loop pass
(`take::Step::Compute`, `take::ComputeStep`s per read).

Core: 4096-point complex radix-2 DIF FFT, natural order in, bit-reversed out, twiddles from one
Q15 quarter-wave sine table (period 16384, serves 8K, 16K and the 4096-point core by stride),
used as Q31 (q31) in the products. The 12 stages run as two fused passes of six (radix-4 pairs;
64 = 2^FUSED points each, i32 scratch with FRAC = 8 fraction bits, each twiddle product within 1
scratch LSB = 2^-FRAC of an arena step of exact, Twiddle::mul): pass 1 = stages 0-5 on each
column j + 64 m (the DIF sub-FFTs of the first six stages), stored rounded ONCE to that column's
full i16 range (per-column shift k_j; the read's exponent = max k_j); pass 2 = stages 6-11 on
each row of 64 (each element aligned to the read's exponent at load) and, still in i32, the bin
powers (8K: the real split pairs row b with the row of the conjugate bins), written back into
the bins' own arena slots as monotone u32 pseudo-floats (`pf_enc`, 2^-25 relative). Post folds
them in bin order.
Why i32: an i16 path (block-shifted i16 stages 0-5 + one full-scale i16 store of the output)
loses the 8K FFT's ~90 dB tone-to-floor range: floor bins at -82..-90 dBFS under a -6.6 dBFS
tone read 0.08 dB high on average, valley columns up to 0.56 dB (12 codes) above an f64
reference. With i32 throughout and no output store the error is at most 2.8 codes (tests
small_tone_floor, ramp_floor_exact).
- 8K (one read): the DMA puts sample 2k / 2k+1 into re / im of point k; pre = window x code >> 8
  (arena = 128 w code); 12 stages; post = bit-reversed read + real split X[k] = E[k] + W_8192^k
  O[k] (bins 0..4095, Nyquist dropped). Each conjugate pair (k, M - k) shares one twiddle
  product T = W_8192^k O in the i32 scratch (`pair_pf`): X[k] = E + T, X[M - k] = conj(E - T),
  within ~2.5 scratch LSB of exact (the FFT need not be bit-exact to a 64-bit pair power).
- 16K (reads 0, 1): read 0 folds z[m] = (w code >> 8)[m] + (w code >> 8)[m + 8192] into the 8K
  layout (`fold2_add`, arena = 128 w code) and runs the 8K real path without its window step:
  X[2k] = Z_8192[k], the even bins. Read 1: the pops accumulate y[m] = sum_q (-j)^q (w code >>
  10)[m + 4096 q] (`dif4_add`, arena = 32 w code); pre = twiddle W_16384^m; 12 stages; post =
  bins 4k + 1 for k < 2048 and the bins 4k + 3 (real record: X[N - n] = conj X[n]), so two reads
  cover the bins.

Post converts the bins to power codes (1/64 octave of power, 0 = full-scale sine on a bin centre
= 0 dBFS as the float reference model, FLOOR_CODE = its -200 dB floor) and folds them into the
300 view columns (column c = max of bins ceil(c B / 300) .. ceil((c + 1) B / 300) - 1, as the
reference model) and the peak (bins >= 1). Only the column / peak maxima take a logarithm
(monotone), so post costs one log2 per column per read.
The compute functions carry `#[optimize(speed)]` on the target build (`target_os = "none"`; the
crate builds with opt-level "s", and the attribute is only stable from rustc 1.101, the host
tests also build on older stable).

## Module notes

Longer rules moved out of the module headers (draft: still to clean of unit readings and numbers
without a code owner).

### hold

 The display hold of the span frame, HOR menu page 2 F3 "Hold": Normal / Average /
Envelope / Persist; Mask (a pass/fail test of the running frames against a band). Pure (no bus):
the take run's finished frame (fpgamap::take_run, before `FrameUpload::finished`) goes through
`Hold::apply`, which updates the per-column state from it and writes the held view back into the
same frame (edited in place: no frame copy on the stack). Measurements keep reading the raw
record; only the displayed column spans are held (lane 1 = CH2, the Math or the FFT trace, as
drawn).

Storage: ONE buffer of 2 lanes x 300 words (2400 B) whose words are per-mode views of the same
bytes:
- Average: {top, bottom} as i16 in 1/64 row (`avg_word`), recursion weight 1/16;
- Envelope / Persist: two `Span` generations {newer, older} (`gens_word`; Envelope uses the
  newer only = the union since the last reset);
- Mask: the band per column in the newer `Span` half (`gens_word`, older half EMPTY); taken on
  entry from the Envelope union (Envelope fed) or else from the first frame after entry,
  widened by MASK_COLS columns and MASK_ROWS rows each way (`widen`). The frame is shown
  unchanged; every later running frame is tested;
- lane 1 only, while Trend is on: the same 300 words are the raw i32 trend values
  (`trend_push`), a ring; the trace is drawn from them with the statistics range (`draw_trend`).

A mode change refills the words (`reset`; Envelope -> Mask re-views the union in place, same
`Span` half), so a word is only ever read in the view it was written in; switching the lane-1
owner to or from Trend refills lane 1's half in place (`set_trend_owner`: no 1200 B temporary).

Reset rules: a mode change, a Setup change (`Hold::adopt`) and the first running record after a
RUN/STOP stop (RUN after STOP). Trend leaving lane 1 is no reset: lane 0's state, the Mask band
and the counts stay, lane 1 starts empty (no band: Mask takes it from the next running frame
that feeds lane 1 and tests it from the frame after; a held record shows its own lane 1);
another trace on lane 1 (CH2 <-> FFT, an FFT config that draws it another way, or an FFT of
another Math choice) restarts lane 1 alone (empty, `own_lane1`) in Average / Envelope / Persist;
Mask keeps lane 1's band: a band taken while the FFT view drew lane 1 is replaced the way
Trend's is (the first running Ch2 / Math frame gives it, the next is tested), a Ch2 / Math band
stays, lane 1 untested while another owner draws it; with Acquisition ETS on, a Trend switch in
either direction restarts the bins. Mask: a Setup change leaves Mask (mode Normal,
`take_mask_off` = the menu's "Mask off"); a RUN after STOP keeps the band and the counts. Frozen
on a held record: a STOP-held record (and a Single record already fed, a stepped segment) only
shows the state, it never updates it (Mask: never counted, never asks for a stop).

### hold_ets

Equivalent-time sampling (ETS): HOR page 1 Acquisition "ETS". The FPGA
has no trigger-fraction register; the phase of a record against the sample clock is the
trig_align skip (`trig_align::phase_of`): the trace is drawn `skip` interpolated outputs late,
so source sample s of the take lands on output (= column) c = (s - 3) x ratio - skip (its
phase-0 output, `interp::point` phase 0 = the sample itself). Over records of an asynchronous
signal the residue skip mod ratio takes every value, so the columns between the samples of one
record are filled by the samples of other records.

Storage: the Hold buffer's words (hold.rs, Hold mode Normal while ETS is chosen: the words are
unused then), one bin per column (2 columns when ratio > ETS_WIDE_RATIO), word = {mean i16 in
1/64 code, fed-record stamp u16}. First hit = the sample, later hits mean += (v - mean) / 4; a
bin unhit for ETS_AGE fed records is empty. Lock = coverage (no run of more than ETS_MAX_GAP
adjacent trigger-lane bins is empty) and the residue histogram without excess (no entry above 4x
its share + 2 records; a lock is taken with no entry above half of the records + 2 and kept up
to 5/8 of them + 6 (`ets_locked`): an edge faster than one sample gives one residue for most
records and the rest scattered, so its bins can fill without a phase, and a wrong trace must
never be drawn; a starved entry is coverage's case); it is halved every ETS_AGE fed records.
Locked = both channel lanes drawn from the bin means, an empty bin linearly between its nearest
filled neighbours (through the caller's ColumnSpans); else the real-time trace (pixel-identical
to Sample). Clears: a setup change, the bin ratio changing, RUN after STOP, a running frame ETS
did not read (Math, XY, Single), ETS_AGE records without lock (= timeout, "ETS?"). STOP freezes
the bins and keeps the shown state.

### trig_align

Sub-sample trigger alignment: at the fastest timebases (INTERP windows, >= MIN_RATIO columns per
sample) the trigger fires on a whole sample (the trigger compares per 8 ns clock, two slot
samples), so the edge's true crossing lies up to a sample or two before the trigger sample and
the drawn trace jitters by up to `ratio` columns from record to record. The record already holds
the samples around the crossing (the display's INTERP source take reads them:
`Window::interp_source`, SPARE samples beyond the window on each side), so the MCU finds where
the drawn edge crosses the trigger level (`crossing_out`: a line fit through the drawn columns
around the bracket of samples at the level, the edge as the eye sees it, not one step of the
16-phase staircase) and starts the interpolated trace that many outputs later
(`interp::Shift::with_skip`): the drawn edge lands on the trigger column (column 150) within
half a column (the skip is whole outputs).
Host tests (fpgamap spans.rs, the drawn edge measured with a line fit; mean within 1.0 column of
150, spread <= 1.1 over 24 sub-sample phases, 77 INTERP settings):
`drawn_ramp_sits_at_the_trigger_column_for_every_interp_setting` (a 2.5-sample ramp; mean
149.96-150.04, spread <= 1.08) and
`recorded_edge_sits_at_the_trigger_column_for_every_interp_setting` (a recorded 5 ns/div
edge; mean 150.02-150.19, spread <= 0.96).
On the unit the bound is tighter than those host tolerances on the mean: spread <= 1.25 and mean
within 0.5 column of 150 (whole-output skip = 1.0 column uniform + 0.25 fit and noise allowance;
1 column = 0.2 ns at 5 ns/div). A sub-output shift is not done: the 16-phase staircase is 2.5
columns at ratio 40, a residual of +-100 ps.
ETS consumes this alignment: `ets_place` places each eligible record's crossing by a 16-tap
windowed sinc on the raw samples (within 0.6 column; the drawn skip moves up to +-2.6 columns
with the phase at 0.4 cycle per sample) and the ETS bins take that placement mod the ratio; the
drawn skip above stays the Sample / unlocked path.
- Search: the crossing of the trigger slope nearest the trigger sample, positions within +-SPARE
  samples (the shift the spare samples allow). None (no edge there: AUTO free run, the trigger
  panned outside the window, a non-edge trigger type) = the nominal start, the window exactly as
  without alignment.
- Every lane is drawn with the trigger lane's skip (CH1 / CH2 keep their relative timing): the
  take plan pops every lane in one pass, with the trigger lane's skip.
- The FPGA needs no trigger-fraction register for the centred trigger; a trigger panned more
  than SPARE samples outside the window is not aligned (its samples are not read): a
  trigger-fraction register or an extra take would cover that case.

