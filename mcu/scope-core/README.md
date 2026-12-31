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
- `chan_math`: Math channel and low-pass; `channel`: the name of an input channel
- `decode`: the serial decoders ([src/decode/README.md](src/decode/README.md))
- `display_id`: which LCD the identity area names, and its lamp curve
- `model`: which model the tag of the identity area names, and the table of the models on this board
- `fe`: front end (range, coupling, offset, calibration); `half_gain`: gain ratio of the two ADC
  halves
- `fft`, `fft_mcu`, `fft_peaks`, `fft_view`: FFT view setting and full-scale level in dBV
  (`fft/level.rs`), MCU run FFT, peak table and THD, the drawn trace and the common dBV axis of two
  spectra (`lanes_lower`)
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
- `num`, `numfmt`, `text`, `words`: integer helpers, the SI number digits, the text buffer and digit
  writer, the packed option words of a menu item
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
noise (-2 to 1). argv[1] = sine period in pops (decimal, default 100 = 10 kHz at 1 us per pop),
argv[2] = pairs per lane (default 8192). Prints per lane: zone changes of the (m, m) stream,
rising edges, period (1/256 steps), a result checksum (equal for two builds that compute
bit-exactly the same).

### bode

Frequency response ("Bode"): the generator steps over log-spaced frequencies; at each the
measure read 0 of CH1 and CH2 bins the tone (tone.rs) and the gain CH2 / CH1 goes into the Trend
lane at a fixed range (no autoscale). Ratio only: the plot is CH2 against CH1, whatever the
generator's own level; a point above the generator shape's limit (`gen::Shape::max_uhz`) ends
the sweep. Menu: Measure > Bode (Start, Stop, Points, Go); the app runs it (app::bode), this
module is the plan.

The sweep runs its own acquisition (`setup`): the user's Setup with both channels on, 4K, Sample,
trigger Auto, no segments, no XY, Low-pass off, horizontal position 0 and a time base that fits the
tone (`time_base`). A time base stays while the record holds 8 to 80 whole periods; else the
shortest one with at least 8 is taken, never a roll (at the lowest frequencies the record then has
fewer periods) and none past the first with the highest sample rate. The acquisition starts again
only for another time base (`Sweep::restart_at`). The user's Setup and the stored settings do not
change; at every end of the sweep the app starts the user's Setup again. A change the user makes to
the acquisition during the sweep ends it and takes effect.

Hold = Mask is paused on the sweep's records (`Sweep::own_record`, also one that a STOP holds;
hold::Hold::set_mask_paused): nothing is tested, counted or stopped, and the band is not drawn. The
band and the counts stay, and the first record of the user's Setup after the sweep is tested again.
With channel 2 on, Go ends Mask: the plot takes the Trend lane, and Trend and Mask exclude each other
then (`UserSettings::normalize`).

A point counts after SETTLE fresh measure updates whose two bins are at the point's tone
(`tone::Bin::step` = the point's phase step at the record's rate: a record of the previous tone,
or one binned with the previous tone, does not count); after GIVE_UP fresh updates without that
it is a gap (CH1 shows no signal, or too little to count as a tone). With a tone on CH1 and too
little on CH2 the point counts after SETTLE updates too, as the largest gain it can have
(`tone::Gain::AtMost`). The ring holds the gains as measured, each with the mark "at most" in one
word (`ring_word`, `ring_gain`). The plot (hold::Hold::draw_trend) shows those outside PLOT_MDB at
its edge; the columns of a point "at most" are filled from its gain down to the bottom row, those
of a gap are empty, and the line is joined to neither. It starts at the left edge and a point keeps
its columns, so the edges are Start and Stop during the sweep and after an early stop. BODE.CSV (files::bode_csv) writes every
gain, with a mark for "at most" and an empty field for a gap.

The label beside the plot (`Sweep::label`): the points done while the sweep runs; after its end or a
Stop the Start and Stop of the sweep, as long as the plot owns the Trend lane.

### interp

Read-out interpolation on the MCU (interface v3 has no FPGA read-out interpolation; the MCU does
it). `ratio` outputs per input,
8-tap Lanczos-4 polyphase, 16 phases, coefficients normalised to 2^14 per phase.
- Window w[0] oldest .. w[7] newest; the outputs of a window lie between w[3] and w[4]: output k
  at w[3] + phase/16. A run over inputs x[0..n] gives (n - 7) * ratio outputs; output k of input
  m (m >= 7) lies at x[m - 4] + k / ratio, so the source take starts 3 samples early, plus
  `trig_align::SPARE` for the shift of the trigger alignment (`Window::interp_source`).
- Phase of output k = floor(16 k / ratio).
- Value = clamp(round_half_up(sum c * w / 2^14), -128, 127) (half up: half of 2^14 is added
  before the shift).

### gen_settings

The generator settings model: shape, frequency / period, levels at the load, symmetry,
duty, edges, built-in waveform, load and the open-circuit amplitude limit, with the limits that
tie them together. The screen (`ui::gen_screen::GenUi`: row selection, alternate-field bits,
digit cursors, the key notes), the SCPI tree and the console read / write this one struct
(`App::gen`); none of them owns a copy. Saved form (`GenSettings::saved_bytes` / `restore`, the
settings record's optional generator block `settings::Saved::gen`): shape, Type, frequency /
period, levels, symmetry, duty, edges and load; never the output state (power-up = off), the
modulation (power-up = Off) or the amplitude held while the shape is DC. The saved Type may be a
file or a serial test frame; `restore` does not take such a Type, and an Arb with one comes back
as the power-up shape. The generator zero trim is `settings::Saved::gen_zero`.

Levels are AT THE LOAD (gen.rs): amplitude >= 10 mVpp, every level within +-peak, peak = half
the largest open-circuit amplitude (`max_oc_mv`) seen at the load. That amplitude is the
calibration record's, lowered at the frequencies the mode reaches (the carrier, the sweep, the FM
deviation) where the flatness correction needs the gain; without a record 5 Vpp (spec: amplitude
2.5 Vpp at 50 ohm, offset (High Z) +-(2.5 V - A/2)).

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

Below 1/4 code amplitude (MIN_MAG2) a bin is no tone: Phase, Delay and the Gain readout have no
value then. `gain` gives a bound when only CH2 is below: the gain that a CH2 of 1/4 code would have.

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
the records enters k only times 1 - k (with k = 1.02, 0.2 % of level is 0.004 % of k). K / S
alone would give k too, but more than 0.08 % off at some amplitudes: the FPGA rounds pad x 922 /
1024 to a whole code, an error that repeats every 10 codes and changes the fundamental of the
sine (test `skew_words_alone_are_biased`). The words +-1.0 round nothing.

The same rounding acts on every trace shown: a gain word other than +-1.0 changes the
fundamental of its half by an amount that depends on level and offset. The shown codes of a
perfectly matched pair therefore still differ in fitted amplitude, and a ratio read from them is
not the ratio at the pads.
The ratio at the pads depends on the frequency, so one gain word matches one frequency only;
the ratio is measured at TONE_UHZ (1.003 MHz).

### readout

The read-out arbiter: who may read the FPGA's record FIFOs (CMD_TAKE .. CMD_RELEASE) or the
screenshot read-back (`regs::SHOT_STROBE` to `regs::SHOT_READY`), and the one window-code buffer
those readers share. A reader `claim`s a `Holder` and the take sequences (`window::take`,
`fpgamap::window::take_record`, `fpgamap::start::take_record`, `csv::RecordExport::take`,
`take::write_step`, `phase::measure`) require `&mut Claim`, so a reader that forgot to claim
does not compile. A claim is released when it is dropped.

The table (`ROWS`, one row per requester, the sites named in its comments; "refuses" = the claim
fails while that holder holds; "preempts" = the caller aborts that holder first, then claims, as
`TakeRunner::abort` on the key and SCPI paths; a claim made while a preempted holder still holds
fails like a refusal). Host test `table_rows` writes every row out.

A holder never claims twice at once (its own bit set: refused). `Scan` claims around the phase
choice of a start (`mcu/fw/src/acquire.rs`, `Acquire::start`: the takes of `phase::measure`); its entries
also query the gate (`refusing`) first and preempt the take-run before the restart. The window
buffer (`Claim::codes`) belongs to Screen and Csv only; the table makes the two refuse each
other (host test `window_users_exclude_each_other`). What each holder uses is in `uses`; the
build fails when two that share something may hold at once. Console and Scan are the exceptions
(`HELD_WITHIN_ONE_CALL`): their claim ends in the call that took it.

The take loop (on from boot) ends a run and starts the next one in the same pass, also on a held
record, so a TakeLoop claim is held at every console dispatch, in RUN and STOP. A Console claim
therefore preempts the loop run as the SCPI screen read-out does (`claim_preempting`); a console
SHADOW single run (`TakeRun`) ends by itself and refuses.

### setup: display_window

A stopped record can be looked at with a faster time base than it was taken with
(`RecordView::view`, limits in `view_allowed`) and moved by the horizontal position. Only
`display_window` follows; the record keeps its rate, depth and trigger sample (`Setup::record_acq`).

| Reader of a held record | Data | Time per sample or division |
|---|---|---|
| Trace, H box, cursors | the window | time base of the picture (`RecordView::picture_tb`) |
| Saved reference (`files::refs`) | the drawn trace | time base of the picture (`TakeRunner::shown_tb`) |
| CSV of a K32 or K64 record (`RecordExport`) | the whole record | one sample |
| CSV of any other record (`window_rows`) | the window | the samples of one row |
| `:DATa:WAVe:SCReen` HEAD and CHn | the window | HEAD: time base and offset of the picture |
| Decode row, list and DECODE.CSV | the window | rate of the record, times from its trigger |
| Measurements, `:MEASure`, HEAD frequency | the whole record | rate of the record |
| FFT | the record, from its take plan | rate of the record |
| `:HORizontal:OFFSet` | position of the picture | divisions of the picture |
| `:HORizontal:SCALe?` | the user's setting | that of the picture inside the limits |

Outside the limits the picture stays and the note says that the setting applies at Run:
`:HORizontal:SCALe?` then gives the time base Run starts with, HEAD and `:HORizontal:OFFSet` stay
with the picture. A new view is a new record generation, so every reader takes its data again.
The measurements are of the record: they stay on the screen through a new view or a pan, and the
statistics and the Trend count the record once (`RecordView::record_gen`, `LatestMeas::seq`).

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
  time/div index (`timebase::Tb`), 9 probe index (menu option: 0 = 1X, 1 = 10X, 2..5 = 1 / 10 /
  100 / 1000 mV/A), 10..610 the 300 column words, 610..614 CRC32 (IEEE, = crc32::crc32) of
  bytes 0..610; the rest of the cluster 0xFF. A spectrum has its
  view behind that: 614..634 `SpectrumView`, 634..638 CRC32 of bytes 0..634. A record without
  it (0xFF at 614) reads as a time trace; so does one with it in a firmware that does not know it.

Anything else is a `Stale` slot: no magic (erased, zeroed) = Empty, another version =
OtherFormat, a wrong CRC or a field or word out of range = Lost.

### chan_math

LPF: Op::Lpf1 / Op::Lpf2 low-pass one channel of the shown record instead of combining two: a
single-pole IIR y += (x - y) / 2^k on the ground-referenced lane value (10 fraction bits in an
i32, primed with the first sample it sees), k = `CUTOFF_SHIFTS[cutoff]`; the cutoff -3 dB point
is `CUTOFF_OPTIONS` of the sample rate (exact for alpha = 2^-k: cos w = 1 - alpha^2 / (2 (1 -
alpha))). State = one `Option<i32>` per PEAK bound in `Lpf` (`LpfState`, 16 B; a Sample record
uses the lower one; no buffer); the unit is the filtered channel's V/div. The stream must run in
record order: a `PairStream` lives over a whole record pass, or continues one
(`PairStream::resume` with the `filter_state` of the stream before it, for a read that
goes over several plan steps). A new stream restarts the filter.
Start transient (`display_read`, pre-roll): the filter starts from its priming, so the display
take reads min(4 << k, samples before the window) samples early; they are filtered, not drawn,
and the transient has decayed to e^-4 by the first drawn sample. Only a window at the very start
of the record (fewer samples before it) keeps a shorter pre-roll, and the ZIP window of a
Peak-detect record has none. The FFT read of the Math stream
starts early by the same rule (`Plan::fft_lead`); an FFT as long as its record has no samples before
it, so its first 4 << k points hold the transient. The measure always starts at the first written
sample: its levels and timing leave out the first 4 << k points (`Math::settle_points`; pairs of a
Peak-detect record), and a
record with no more written samples than that has no Math values. A Sample record is filtered
per sample (a ZIP window is read as a PASS window of its span, an INTERP window filters per
source sample before the interpolation); a Peak-detect record holds min / max pairs only, so
each bound is filtered per pair and its cutoff is relative to the pair rate, not the sample
rate.

Channel math (MATH): the paired-lane stream. Pure, no sample buffer: the caller pops up to
`STAGE_POPS` pops of lane A (`PairStream::lane_a`, staged here), then the same record indices of
lane B (`PairStream::lane_b`), which emits one ground-referenced i16 math code per index into
the caller's buffer, for the spans. `PairStream::lane_b_pops` writes them over the pops of lane B
instead, clipped to 8 bits, for the measure and FFT takes; of a PEAK record the same bounds.

Codes: a sample code is the low byte of a pop (i8; 1 code = 1 screen px, `fe::PX_PER_DIV` codes
per division, see the header of measure.rs); its ground is the channel position `pos` (the GND
marker code, `mean_gnd_milli_code` in measure.rs). Lane value a = code_A - pos_A, b = code_B -
pos_B (codes of the own V/div).
Math code m (0 = 0 V / 0 V^2, `fe::PX_PER_DIV` codes per division of `Math::unit`):
- Add / Sub: the unit is the coarser V/div vC = max(vA, vB): m = round((a vA +- b vB) / vC);
  equal V/div: a +- b. A ratio of the V/div above 2^14 in lowest terms is rounded, which moves m
  by less than 0.025 code before the rounding (`Math::new`);
- Mul: the unit is vA x vB per division: the product a vA/25 x b vB/25 = m (vA
  vB)/25, so m = round(a b / 25), independent of the V/div ratio.

Rounding: half away from zero (`div_round`), in i32 for every sample; only `Math::new` divides in
64 bits.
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
`ShownPeaks::of` makes the table and the plot row of each peak's tip once per drawn spectrum; the
screen, the cursor lines and the keys read that one copy.

Resolution: a peak is the strongest bin of one of the 300 view columns, its frequency, its level and
its place in the table are those of the tone beside that bin (`fft_mcu::fine`). A run gives the
strongest bin of each column outside the DC lobe and the tone of every second one (`fft_mcu::Lines`),
the trace those of the table's rows (`Trace::keep_lines`), with Average and Max hold of the last run.
"Pk", the marker and row 0 are one peak, the strongest tone of the run. A tone half way between two
bins has two columns of about one level: within TWIN_CODES (0.5 dB) that of the run's peak is the
peak. A peak is a local maximum
outside the DC lobe (`Trace::dc_bins`), however near to a stronger one (two peaks have a lower
column between them: tones in one column or in touching ones may have one row). Flat top fills two
columns with a tone at their edge, and beside a stronger tone two columns away none between them is
lower: the lower one of two columns within BESIDE_CODES (0.3 dB) is a peak too if the levels fall by
STEP_CODES (4 dB) or more on both sides of the two. All peaks are within
WINDOW_CODES (60 dB) of the strongest shown one and at least NOISE_CODES (18.3 dB) above the noise
of the record. That noise (`fft_mcu::noise_power`) is the level a quarter of the lines of the
whole spectrum are below, 5.4 dB below the mean power of white noise: the same at every zoom. The
lowest shown column is no such measure: it is the strongest of about 27 lines at x1, of about 3 at
x10, and lies some 11 dB lower there. With Max hold the threshold is also at least HELD_CODES (10
dB) above the lowest shown column, since the held noise rises with the number of runs.
A record of 4000 or 8000 samples has zeros after it (`Trace::padded`): its lines are not those of the
record, and the skirt of a tone has bumps with dips between them, in Rect at every zoom from x2 on,
with 4000 samples at x10 in Hann too. A maximum counts there only above the skirt each stronger row
may have at its distance d (in lines of the record): 1 / (pi d) of that row in Rect, 1 / (pi d^3)
else, and 6.6 dB, 10.3 dB for one more than 30 dB under the strongest (`PADDED_BELOW`,
`PADDED_NOISE`, `Peaks::list`).
With the rectangular window the skirt of a tone carries the noise over that threshold: 50 dB below
the tone at 100 lines, 60 dB at 318. A maximum more than SKIRT_BELOW (30 dB) under the strongest
shown one is a peak there only if it stands SKIRT_CODES (9 dB) above the lower one of the columns
two to its left and two to its right.
THD = sqrt(sum of the harmonic powers 2..=HARMONICS / fundamental power) (the amplitude ratio)
of the harmonics that lie inside the shown span and clear the same threshold. The harmonic's level
is the strongest of its column and the two next to it.

The bins of the DC lobe take no part in the search. The last column with one of them may hold
other bins too, at x1 with 16K points and Hann 31 of its 33: a run and its trace keep the level of
these beside the 300 of the columns (`fft_mcu::BESIDE_DC`), averaged and held like them, and the
search reads it for that column (`Peaks::code`). So a tone there has its row whatever the DC
level, the column after it is no peak by the skirt of that tone, and row 0 is the marker's peak
(`Trace::peak`). The trace on the screen shows the column with DC. A column that can hold a bin of the main lobe of the fundamental is never read as a harmonic:
the lobe reaches `dc_bins` bins to each side of the peak bin, a column holds at least span /
COLUMNS bins, so that many columns (rounded up) to each side; a harmonic whose search range
reaches them gives no THD.

### serial_rows

The serial-trigger row values of a decode setup: from the decode options
(`decode::menu::DecodeOptions`) and the value to trigger on (`SerialValue`), the numbers the
FPGA's serial trigger (type 6) is programmed with: pattern, mask, cfg, bit period and slope.
Pure table work on `decode::menu` + the `decode::patterns` const fns; no bus access (the writes
are the trigger setup's).

Row layout (the rows are declared in `fpga/scope/rows_trigser.py`, row `ser_cfg` and its
neighbours, and generated into `regs`): `ser_pattern` and
`ser_mask` (64 bits each, low word first), `ser_cfg` ([5:0] N - 1, [7:6] mode 0
async / 1 I2C / 2 SPI, [8] SPI clock edge (1 = falling), [12:9] idle count K, [14:13] framing 0
plain / 1 CAN / 2 UART byte pair), `trig_time` = the bit period in 8 ns clocks,
`trig_type` = 6 = serial; N = 2 .. 64. The combinations written here are the ones listed below.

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
- LIN: the sync byte 0x55 and the protected-ID byte (start, 8 bits LSB first, stop each; N = 20,
  framing UART pair), `id` = the 6-bit ID, parity bits added. The hit is at the stop bit of the
  ID byte. The break is not compared: the engine takes it as a byte of zeros and waits for the
  start edge of the sync byte. So a data byte 0x55 followed by a byte equal to the PID also
  matches. Always 8 bits no parity (the LIN frame), whatever the UART Bits / Parity items say.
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
- Modbus: the UART rows, with byte 2 too. DMX: the one-byte rows at 250 kbit/s, 8 bits, no
  parity. The other protocols have no serial trigger (`Protocol::has_trigger_byte`); the builder
  gives them the UART rows.

`ext` is read for CAN only, `rw` for I2C only; `data` is ignored for LIN, DMX and SPI.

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
Why i32: a large tone sets the scale of the whole read, so stages in i16 with a full-scale i16
store of the output round the noise floor far below it upwards. The tests hold the columns
against an f64 reference: a recorded ramp within 0.2 dB (Rect), 0.25 dB (Hann) or 0.45 dB
(FlatTop) in every column and 0.03 dB on average (`ramp_floor_exact`); the noise beside a -7 dBFS
tone within 0.3 dB on average and no column more than 2 dB high (`small_tone_floor`).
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

The mean of the record comes off the lines 0 to 4 in post, before the bins become power codes
(`fft_mcu/mean.rs`, `less_mean`): a constant under the window has no other lines, and line 0 is its
size. A record of at most half the 8K take has its mean off the codes before the window (`pad_short`).

Post converts the bins to power codes (1/64 octave of power; `fft::ZERO_DBFS_CODE` = 0 dBFS = a
full-scale sine on a bin centre; a column without power holds FLOOR_CODE) and folds them into
the 300 view columns (column c = the maximum of the bins ceil(c S / 300) .. ceil((c + 1) S /
300) (the last one excluded) of the shown span of S bins, `Fold`) and the strongest bin of the
span outside the DC main lobe (`dc_bins`); the peak is the strongest tone (`Run::find_tones`). Only the column and peak maxima take a
logarithm (it is monotone), so post costs one log2 per column and fold; read 1 of a 16K FFT has
two folds (4k + 1, 4k + 3). The compute functions carry `#[optimize(speed)]` on the target build
(`target_os = "none"`; the crate builds with opt-level "s", and the attribute is only stable
from rustc 1.101, the host tests also build on older stable).
