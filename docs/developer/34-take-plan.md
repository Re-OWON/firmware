# 34 - MCU take plan (display, measure and FFT reads of a record)

How the MCU reads a held record through the host read-out (docs/47 section 7) for its own display spans, measurements and FFT
view, one step per main-loop pass, inside the loop's time limits. This is the MCU-side design for the functions that
interface v3 moved from the FPGA to the MCU (docs/46 §3). (Until 12-26 this page carried the number 30, with the FPGA overview.)

Code: `mcu/scope-core/src/take.rs` (`Plan`: one shadow run = a step sequence, one step per main-loop pass; `mcu/fpgamap/src/take.rs`
re-exports it and holds the bus sequences) and `mcu/scope-core/src/fft_mcu.rs` (`Run`: the FFT compute steps; `fold2_add` and `dif4_add` = the windowed
first stages of the 16K FFT). Host tests (cwd `mcu`):
`cargo test -p scope-core --target x86_64-unknown-linux-gnu take::`.

## 1. Facts the plan rests on
| Fact | Source |
|---|---|
| One host take at a time: CMD_TAKE (0x58) -> READY (0x5C) -> pops FIFO_A/B (0x5E/0x5F) -> CMD_RELEASE (0x59); a take streams any count (WIN_LEN up to the depth; READY = min(`win_words`, 1000) words in the FIFO) | docs/47 section 7 |
| CSV whole-record export (`mcu/files/src/csv.rs` `CsvIo` + `files::csv_text::RecordExport`): a host-take user, the whole record in ONE read: one CMD_TAKE with `record_window(depth)`, `part_window` + one CMD_REWINDOW only when the written part starts after the first sample (lo > 0), pops per cluster (<= `PASS_POPS`), one CMD_RELEASE on every exit, no window written back | `files/src/csv.rs` module comment |
| A run-mode take marks the newest DONE record as read and answers only a later one; CMD_REWINDOW (0x5B) re-reads the claimed record through the window rows as now written (no take, no mark) | docs/47 section 7, `slot_manager.py` |
| In hold a plain take = DONE_ELSE_FILLING = the held record; a 2nd take of a held deep record keeps the same window | docs/47 section 7 |
| No FPGA trace render or measure block shares the window registers (interface v3); every read writes its own window | `take.rs` module comment |
| Lanes are independent: per-lane store pointer, zip stage and FIFO space (one lane may be drained while the other waits full) | `readout.py` |
| Pop cadence ~125 ns + BUSLAT ~17 ns (DMA from the fixed FIFO address): 8000 pops ~1.1 ms, 16384 ~2.3 ms | EXMC mode A (cadence), DMA rate JUDGEMENT |
| Loop limits: pass p99 <= 10 ms, max <= 30 ms (listed exceptions); FFT resumable, no pass > 30 ms | main-loop budget (`mcu/fw/src/main.rs`) |
| Arena room 32,732 B -> 16 KB arena (owners: FFT / measure) | |
| App record depth 4000 / 8000 per channel; DEPTH plain 16 bit, deep >= 16384 (DUAL 16K ring) | `mcu/fpgamap/src/acq.rs`, docs/46 §4 (0x1A), docs/45 §1 |

## 2. One shadow run
One record per run, in run and hold alike (re-window rule of docs/47 section 7): the first read
(the display take) writes CMD_TAKE, every later FIFO read writes its window and CMD_REWINDOW, the run's one CMD_RELEASE
follows the last FIFO read. Reason: the release and the mark of a run-mode take set host_rel of
the record, and NEWER_THAN answers only a DONE record without it, so a second CMD_TAKE per run waited for a second
record (NORMAL + one Force: the measure take ran into the READY deadline on the unit; every run mode read display and
measure from two records). Host test `one_record_feeds_the_whole_run` (`mcu/fpgamap/src/tests.rs`).
The steps are `take::Step` (Take, WaitReady, Pop, Replay, Compute, Release, Done); the module comment of
`mcu/scope-core/src/take.rs` lists the reads:
1. **Display take**: the display window is written, then CMD_TAKE; shown lanes, `win_len` pops each (<= 1000, one chunk)
   -> spans (ymin, ymax) per column, compared with the composite read-back.
2. **Decode read** (decode on, see section 2b): after the display take, a re-window of the claimed record to the shown
   window's samples (<= `LIVE_DECODE_MAX` = 8192 in RUN), `TIMING_CHUNK_POPS` (512) pops per step into the decode job;
   dropped in a run that carries the FFT take.
3. **Measure take**: window = whole record in PASS (`take::record_window(depth)`: start 0, length = depth; deep records
   too), lane A then lane B of the channels on, steps of `CHUNK_POPS` (2048) into streaming accumulators (no sample
   copy); two reads of the held record (`meas_stream.rs`): read 0 = histogram/min/max/sums -> top, base, 10/50/90 %
   levels; read 1 = crossings (period, widths, duty, rise/fall), in steps of `TIMING_CHUNK_POPS`. A record of
   less than 16 codes whose samples are noise alone has no crossings (`meas_stream/white.rs`; not asked of PEAK pairs). Thresholds need the
   whole record first. A record of at most `MEASURE_MAX_POPS` (8192) samples keeps its read-0 codes in the arena when
   no FFT is configured (`Step::Replay` instead of read 1, `Plan::ram_lanes`); an 8K FFT run replays the FFT input
   codes (`Plan::fft_codes_lane`). A run with an FFT take measures at most one lane (`Config::meas_age`).
4. **FFT take(s)** (FFT view on): the record has depth N (8192 / 16384); N consecutive samples of the source lane from the
   record start, source lane only. A held record of 4000 / 8000 samples goes whole into the 8K take, less its mean and
   with zeros after it (`fft_mcu::Run`); a 16K view of a record below 16384 samples gets the 8K take. Each read has `FFT_COMPUTE_STEPS` (8) compute steps.
    - 8K: one read; DMA straight into the 16 KB arena (x[2k], x[2k+1] = re, im of point k), then compute (window x
      code >> 8, 12 radix-2 DIF stages with block exponent, bit-reversed read + real split + column fold).
    - 16K: two reads of the held record (re-windows of the claimed record). Read 0 folds the windowed halves into the
      arena (`fft_mcu::fold2_add`) and runs the 8K real path: the even bins 2k. Read 1 streams the 16384 samples through
      `fft_mcu::dif4_add` (y[m] = sum_q (-j)^q (w x >> 10)[m + 4096 q]), then twiddle W^m + 4096-point FFT -> bins 4k + 1;
      bins 4k + 3 follow by conjugate symmetry of a real record (|X[N - f]| = |X[f]|). The bins fold into the view columns
      / peak. Host-proved vs the DFT (`dif4_matches_dft`, `post_equals_per_bin_post` in `fft_mcu_tests.rs`).
5. **Release** (once, after the last FIFO read), then Done. Every read writes its own window; nothing is written back.

Preemption (`Plan::abort`; CSV/SCPI readout user, setting change, run restart, READY deadline): Release if claimed,
Done; the run restarts from step 1 later (host test `abort_at_every_step_releases_a_claimed_record` in
`take.rs`).

### 2.1 Paired-lane read (Math)
Math reads lane A then the same indices of lane B of one record, in chunks of <= 64 pops (`chan_math::PairStream`, pure
scope-core; the paired order is the window's: PEAK pairs come as (max, min) of A, then of B, docs/47 section 7.3,
`fpgamap/src/window.rs` `pop_points`, pair order confirmed on the unit). Each pair becomes one ground-referenced i16 math code
for Op {Add, Sub, Mul} in the unit of the coarser V/div (Mul: vdivA x vdivB); PEAK pairs give outer bounds. Math on forces both
channels on. Two consumers use the same stream and do not add a take: the display (`spans::display_math` writes lane 1) and
the FFT load (`Lane::Math` as FFT source: the paired codes replace the pops of lane B of the staged chunk,
`chan_math::PairStream::lane_b_pops`; arena use unchanged; codes clipped to +-128, 1 div = `fe::PX_PER_DIV` = 25 codes). The measure Source = Math is a take of its own (`take.rs` list item 3): the Math stream is measured first (two reads of the held record, levels then timing), then the channels whose published result is `MEAS_RENEW_MS` old are read the same way; a run that measures Math and the channels has no FFT take. The record is read once more for Math than without it; the
measured step is the t4 Math step 2539 us (against a 2000 us budget per step).

## 2a. Span upload: the ping-pong pair
The own spans of a run are not a single buffer plus a copy: `fpgamap::spans::FrameUpload` holds two frames of 1200 B (2 lanes
x 300 columns x 2 B; the one `SPANS_FRAME` static, main loop only) that swap roles, no copy and no
third frame. `cur` = the frame the running run fills and `Shadow::spans` reads (the finished frame until the next start);
`shown` = the frame last written to the compositor's span port (what `FRAME?` S lines return, `Shadow::shown_spans`);
`owed` = a finished frame not uploaded yet. The run's end marks its frame finished (`finished`: after the FFT view replaced
lane 1; XY = both lanes EMPTY); `Shadow::upload_spans` (fw `pass_usb_service` -> `FrameUpload::pass`, once per main-loop pass,
after the run steps and before the next start) writes the owed frame to the span port and requests the swap. While a swap is
pending the frame stays owed and is retried each pass (no wait, no delayed start), so the last frame also reaches the glass
when no run follows; the next run fills the other buffer, so an owed frame is dropped (counted) only by a newer finished
frame. Without an acquisition setup an owed frame is dropped and one clear upload (both lanes EMPTY) follows. Every finished
frame ends as exactly one of uploaded / dropped / still owed (host tests in `spans.rs`; the old SPANS / SHOWN statics and the
mirror copy are gone).

## 2b. Decode read (built state)
Decode is one read of the run's record (`take::Purpose::Decode`, `Config::decode: Option<DecodeTake>`), placed directly after
the display read (step 2 of §2): ONE `Step::Take{rewindow:true}` of `part_window(first, len)` (the shown window's samples of the
decode lane(s), clipped to the valid part of a roll / cut record), then Pop steps of `TIMING_CHUNK_POPS` (512) samples; `takes()` counts it like
the other reads. The record is claimed by the run's one CMD_TAKE; the decode read
adds only a CMD_REWINDOW (docs/47 section 7), so the one-take rule of §2 holds. With `decode: None` the step list is the same as
before. Lanes: UART, CAN (CAN_H) and LIN pop one lane (the `Input` channel); I2C and SPI pop two (`DECODE_PAIRS`: each step pops
its samples of FIFO A, then the same of FIFO B, `fpgamap::shadow` `word_pairs`, pair k = (A[k], B[k])) and need both channels on.
The Pop steps carry step tag `StepTag::Decode` (20) (`STEP_TAGS` 21 entries, LOOP STEPS?).

- **Feeder**: `fpgamap::shadow::Shadow::poll` hands the pops to a `DecodeSink` (the `decode_job::DecodeJob`: `run_begin` at the
  read's first Pop, `feed_*` per chunk, `run_end` after the last); the decoders (`decode_uart/can/lin/i2c/spi`, `.text.slow`,
  chunk-independent) are fed in one pass over the samples. There is no separate decode take any more: `pass_decode`,
  `decode_take.rs`, `Holder::Decode`, the `dec` events and the DECODE_READY_US counters are gone.
- **Thresholds = the last read's with a swing**: one read decodes with the thresholds of the Range (`Range` of the lane(s):
  min / max of all its samples) of a read before it and collects its own Range in the same feed. The thresholds are those of
  the last whole read that was not flat: a flat record (Auto sweep, no frame) lists nothing and leaves them, so the next burst
  is decoded, and an aborted read changes nothing. A key change clears them: the first read after it is Range only (no list
  yet). Live, a new record generation is no key change (`Key::same_but_gen`). They are ADC codes, so another V/div, position
  or other setting of a channel than in the newest finished run clears them too (`loop_reads`, `mcu/fw/src/pass/take_run/hot.rs`);
  the list shown stays. Held: read 1 = Range only, read 2 = decode; then
  no read until the key changes (the two-phase decode of the record; the job is Done and the run carries no decode read).
- **Key** (`decode_job::want`): decode on, the input channel(s) recorded, loop not held, a setup. The job restarts on a key
  change (record generation unless live, decode setting except Format, shown window, sample rate, RUN / held). Reasons without
  a key (DECODE? `why`): off, hold (DMM / GEN screen shown), nosetup, **peak** (PEAK = min / max pairs: no decode, the row
  says `Sample mode only`), inputoff. RUN has a key (`live`), hold has a key; "-" = a key.
- **RUN limits**: at most `LIVE_DECODE_MAX` = 8192 samples per read (from up to `LIVE_PREROLL` = 1024 samples before the
  window: a read then starting inside the record lists no UART byte before an idle frame, decode_uart
  `ByteSampler::wait_idle`; of a longer window the read lists the part from 2048 samples (serial trigger on UART, Modbus or DMX512: 4096) before the trigger sample on, kept inside the window, or from the window's start when the trigger is outside it: `Key::around`; the held record decodes the whole window and does not wait for an idle line: a stream without a pause would list nothing, so its first frames can be wrong when the record starts inside a UART frame); a live read is granted at the start of a run, at
  least `LIVE_PERIOD_MS` = 100 ms after the start of the run that was granted the last one (<= 10 decodes/s: a decode costs like Timing per sample, 8192 x 1-2.4 us; live only, a held read runs every run until the job
  is Done); a run that carries the FFT take drops the decode read (`Shadow::start_decoding`: the pass budget of that run is the
  FFT's); with an FFT take wanted the run after one that was granted the read yields it (`LoopRunner::decode_granted`), so the
  two take turns at slow triggers; while a screenshot holds the recorder no live read is granted: every take answers the held
  record, and the decode log would list it again; the Measure take is unchanged. Pacing state lives in the job (`live_granted_ms`: the start of the run that was granted the read, not of the read, which comes a whole trigger period later at slow triggers), not in a main-held struct.
- **List**: live, the job fills one half of its entry list (2 x 32 entries, `EntryList::begin_half`) and shows the last
  finished half, so the bus row is never blank between two decodes; held, one list of 64.
- **DECODE?** (console): the existing fields, then `takes <n> live <n> age <ms|->` (`takes` = decode reads ended (`DecodeJob::takes`), `live` = finished
  live decodes, wrapping, `age` = ms since the record of the last one was found finished).
- Gates: `size_of::<DecodeJob>() <= 900`, feed functions in `.text.slow`, host test of the step list (with `Some`
  decode: + 1 Take + 1 WaitReady + ceil(len/512) Pops, still ends Release, Done), held lists = the two-phase lists, 16 ms
  runs -> 1 decode per 6-7 runs, 60 ms runs -> every second run, runs of 100 ms or longer -> every run, FFT-carrying runs -> 0; unit rows of the decode check script (not published).
  History: the first plan (a decode fed from the Measure take's pops) was not built; the
  decode read above replaced it.

## 3. Pass budget (JUDGEMENT, measured on the unit via LOOP?)
| Step | Cost estimate | Per pass |
|---|---|---|
| Pop chunk 2048 | 0.3 ms DMA + consumer ~25 cycles/sample = 0.4 ms at 120 MHz | <= 1 ms |
| FFT radix-2 stage (2048 butterflies, i16 + block exponent) | ~30 cycles each = 0.5 ms | <= 1 ms |
| Decode read (8192 samples, RUN) | DMA 0.14 us/pop + feed 1-2.4 us/sample (Timing-like) = 8-20 ms per read, 512-pop steps ~1.2 ms | <= 1 ms; one read per 100 ms, from start to start of the runs granted it; not yet measured on the unit |
| 16K run total | 2 reads x (2.3 ms pops + 8 compute steps) | spread over the passes of both reads |

All steps stay far below p99 10 ms; a run spreads over passes (refresh unaffected: the band renderer runs between).
Multi-step passes: `main.rs` runs further plan steps in one pass while the shadow time of the pass is < SHADOW_PASS_BUDGET_US (2 ms); a Compute step only first in a pass (before: one step per pass = ~18 Pop passes per run).

## 4. Window registers
The FPGA has no trace render or measure block that reads the window registers (interface v3). Each read writes its own
window, so nothing is restored after a run.

## 4a. Held deep record cut by a stop request
A deep record (`AcqDerived::deep`) stopped before it was full holds only part of the window: `window::cut_samples` = the written
record samples [lo, hi) (TAKE_LEN / TAKE_SHORT), `Window::cut_mask` = the window points (head, tail) that read outside them.
Display, SCPI screen (`screen_cut`, HEAD DATALEN) and CSV all take this one rule. **ZIP: whole pairs.** The two points of a
(max, min) pair read the same bin of `zip` samples, so one unwritten sample in the bin makes both points stale: head and tail
count whole pairs (even), the SCPI screen block of a cut ZIP record has an even length and never ends on a lone max whose
min was never written. PASS and INTERP windows count single points. Host tests: `window::cut_mask_zip_masks_whole_pairs`,
`spans::cut_zip_lane_draws_no_stale_pair`, `csv::cut_zip_record_exports_whole_bins_only` (each bin tested against
`cut_samples`, not against `cut_mask`).

## 5. Unit checks
- **T1** record window: a plain take of `record_window(depth)` in hold reads exactly the held record, depth 4000/8000/8192/16384 (gen ramp:
  continuity + count vs DEPMem/CSV of the same record). HYPOTHESIS until then.
- **T2** re-take identity (measure read 1, 16K FFT reads 1-3): four re-takes of a held 16K record CRC-identical over all 16384 samples + each read/FFT step inside
  the budget (16K is used only if re-takes are bit-identical and each stage < 30 ms; else 8K stays).
- **T3** lane independence: lane A drained fully (8000) while lane B waits, then lane B: both = the record.
- **T4** LOOP? with shadows on: the loop limits of §1 held (p99 <= 10 ms, max <= 30 ms non-exempt).

## 6. FFT view on the MCU
Functions: zoom, peak marker + search, averaging, max hold, Hann / flat-top / rect window, linear scale, MHz/div +
dB/div readouts. The FPGA FFT is in no interface-v3 image, so the MCU view is the product path. Spec = the FPGA view
(docs/45 §5, rows R4/R5 of the removed FFT checker), compared on the unit against the composite read-back of
the FFT trace.
- **Settings** = fpgamap::fft::Fft (0xA7 bits, 0xA8 start bin, 0xA9 ref_code, 0xAC gain): the shadow reads the FPGA's
  readback 0xA7/0xA8 (clamped start) and uses the same ref/gain the console wrote (console `FFT` grows the view args).
- **Fold** (zoom): span = M >> z bins (M = N/2), start s clamped to M - span; column c = ((k - s) x 300) >> log2(span),
  bins k < s or c >= 300 ignored (FPGA formula; the present fold = the ref_fft partition floor((300(k+1)-1)/B) differs by
  <= 1 bin at column edges -> replaced; same as the FPGA). Column value = max bin power code.
- **Level map:** FPGA code with the exponent removed = 64 log2 |rfft(512 w x)/N|^2 = MCU dBFS code + 1920 + 128 log2(cg)
  (cg = window coherent gain: rect 0, Hann -128, flat-top -283.5 codes; the FPGA's flat-top ref - 155 leaves -128.5).
  y = clamp(((c - ref_eff) x gain) >> 16, -100, 99) with c in FPGA units = c_mcu + K(window) (K rect 1920, Hann 1792,
  flat-top 1636 + 155 = 1791 at the ref; Q6 exact from sum_w, not rounded constants).
- **Trace mode** per column state s (Q6 fraction, 12 + 6 bits as the FPGA): first/normal s = c x 64; average s += (c x 64 -
  s) >> k; max hold s = max. first = settings (bits 0-7, 9-14, start) changed, first run, after a skip; not on a
  marker / linear toggle. y from s >> 6.
- **Linear:** e = ref_eff - c; lin = LIN_T[e mod 128] >> (e div 128) (e <= 0 -> 4096, shift >= 13 -> 0);
  y = clamp(((lin x gain) >> 16) - 100).
- **Peak search** (§11): strongest tone of the displayed span, DC main lobe excluded (rect 0, Hann 0-1, flat-top 0-4),
  the lowest of equal ones; marker = its column, tick {min(top + 8, 99), bottom}.
- **Columns -> spans:** line y(c-1) -> y(c) per column (column 0: top = bottom = y) = the composite CH2 spans.
- **Judge**: peak bin = 0xD2 (8K, same samples), power within 10 codes of 0xD3 (+ exponent), columns
  equal within 1 row where above the floor (y > -100 + 1), f/level vs gen truth; host f64 reference per function
  (host tests); MCU-only 16K: vs host f64 only.
