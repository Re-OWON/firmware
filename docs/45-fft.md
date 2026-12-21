# 45 - FFT (FPGA block, not in interface-v3 images)

**Status:** the FPGA FFT (`fft.py` core + `fftview.py` reader / display) is in no interface-v3 image: the MCU computes
the FFT view from the records it reads (docs/30-take-plan §6, caps bit [2] in docs/46 §3). The modules and their
frozen testbenches stay until they are retired (TODO(ADAPTER-RETIRE)); the store coupling of §9 goes with
TODO(S3-IMPL-c). The numerics of §8 and §10-§13 (block floating point, pseudo-log code, columns, zoom, peak search,
averaging, windows, linear scale) are also the reference the MCU FFT reproduces (`mcu/scope-core/src/fft_mcu.rs`,
`fft.rs`).

- **Code:** `fpga/hds307s/fft.py` (FFT core), `fpga/hds307s/fftview.py` (store reader, span mux, marker, readback).
- **Verification:** `fpga/verify/fft/verify.sh` (core vs the float reference `ref_fft.py`), `fpga/verify/fftview/verify.sh`
  (frozen testbench on the older register layout).
- **On the scope:** switch FFT on with Measure > F3 (FFT): page 1 FFT Off/On, Source CH1/CH2/Math/CH1+CH2, Window Hann/Rect/Flat top; page 2 Mode
  Normal/Average/Max hold, Zoom x1/x2/x4/x8, Unit dB/Linear (no size item). With Source CH1+CH2 (S4-9) both spectra are drawn, CH1 on lane 0 and CH2 on lane 1 in the channel colours; the runs alternate between the channels, so each spectrum updates at half the rate; each keeps its own trace state (12.4 bits per column) and Average uses k = 3; the one marker is on the first shown spectrum; the label and `FFT?` give one peak (frequency, level) per shown spectrum, CH1 first (`peak2_hz` / `peak2_db`); Hold is refused while both are shown. Each item writes the `Fft` field the console `FFT` command writes
  (`mcu/scope-core/src/fft.rs` `MenuItem`; V2359); no take command is needed. Unit judgement of this menu is open: b6 fftmenu FAIL V2507 (TODO B6-FFTMENU).
- Register numbers are stock word addresses (docs/31); the FFT rows 0xA7-0xA9, 0xAC, 0xD2, 0xD3 are OWN (addresses the
  stock firmware never writes or reads).

## 1. (removed)

## 2. Data path
1. **Input:** one more store reader (`READERS` in iface.py: `("measure", "xy", "host", "fft")`). At the frame
   toggle the block takes the newest DONE record (same rule as render, docs/38) and reads N consecutive samples of the
   selected channel from the record start (§10). Sample rate = the record's rate
   (64K single: 250 MSa/s -> bin 244 kHz, span 0..125 MHz; slower timebases give finer bins).
2. **Window:** Hann, w[n] = 0.5 - 0.5 cos(2 pi n / 1024), taken from the twiddle cosine table (no own ROM); one MULT18
   at load. Window off = rectangular (register bit).
3. **FFT:** N real points (2048..8192, §10) as a 1024-point complex FFT (even samples -> re, odd -> im) + one split
   stage -> bins 0..1023 (written below for N = 1024; times and bins double).
   In place, radix-2, one pipelined butterfly (complex multiply = 4 MULT18, output registered before the adders),
   2 clocks per butterfly on one dual-port RAM (figures below for N = 1024): 9 stages x 256 + split 512 ~ 5.1k clocks; load ~4k clocks (store turn
   1 of 4) -> about 80 us per spectrum at 125 MHz, far below one LCD frame. Scaling: block floating point, 18-bit data (§8); error bound vs a float reference in the testbench.
4. **Magnitude:** |X|^2 = re^2 + im^2, pseudo-log code (leading one + mantissa table, §8); y row = ((code - ref) x gain)
   >> 16, clamped to -100..+99 (docs/38 y range); ref and gain from registers (§10).
5. **Display:** the bins of the displayed span over the 300 plot columns (docs/39 live spans: c < 300; column rule
   §8 / §10); per column the max code. When the FFT is on it replaces the CH2 spans at compose's span port - no new
   span buffer (§10).

## 3. (removed)

## 4. (removed)

## 5. (removed)

## 6. (removed)

## 7. (removed)

## 8. FFT core design
- Work RAM behind ports (wr_en/wr_addr/wr_data, rd_addr/rd_data, RD_LAT parameter): testbench = local RAM, chip = store
  rows 2-3 (§9).
  N (2048..8192) and data width (18 tb default / 16 store) are parameters.
- Radix-2 DIF in place, natural in, bit-reversed out; one read + one write per clock = 2 clocks per butterfly; drain the
  pipeline between stages (no RAW hazard inside a stage). Split stage = the same datapath: Z_k, Z_m(=M-k) -> E, O; t = W^k O;
  X_k = (E + t)/2, X_m = conj(E - t)/2; k = 0..M/2, the 2nd write at k = 0 suppressed (Nyquist would overwrite DC).
- Twiddle/window: one quarter-wave cosine ROM (period N); W = c - j s, s = cos(i - N/4). Window = (1 - c)/2 at load.
- Output: per bin |X|^2 -> pseudo-log code (leading one + 6-bit mantissa table, 1/64 octave of power), column max on the
  code (max of dB = dB of max), column of bin k = (k x 300) >> log2(bins);
  y = ((code - ref_code) x gain) >> 16 clamped -100..+99.
- Fixed point: measured: fixed 1/2 per stage = 0.8-1.3 LSB rms arithmetic error vs a 1.0-2.0 LSB ADC floor (R2 fails);
  rounding cannot fix it (a 1-bit drop has the same mean-square error truncated or rounded; jamming only removed the
  -0.6 LSB real-part bias), so the core uses BLOCK FLOATING POINT: a stage halves only when the pass before it wrote a component
  >= 2^(W-3) (|z| < 2^(W-1.5) after every pass, no overflow); the split always halves; `bin_exp` = stages without the
  1/2, bin = X/N x 2^bin_exp; the column y uses ref_code + 128 x bin_exp (power x 4 per stage = 2 x 64 codes).
- A DSP output goes into a register before any add; wide adds via carry_split (2 clocks).

## 9. Store mode (FFT work RAM in store rows 2-3)
- Recorder input `fft_req` (register bit, static) joins the deep-mode machinery: the mode = (deep_req, fft_req); mode_switch_q / all_unclaimed_q gate the start exactly as for deep (every slot unclaimed,
  the start frees all others, `recorder.py`); slot_ok[1] and deep_next take the ~fft_req term at the same load
  point; `rows23_fft` (registered, the store's static mux select) loads at the record start together with mode_q. So
  FFT mode never coexists with a deep record or a DONE slot 1. In hold (no new start) FFT comes on with the next start.
  OFF: the recorder drops rows23_fft only at a start with ~fft_req AND ~fft_busy (fft_busy = reader take request ..
  fft.done, covering the reader, not only the core).
- Store: `rows23_fft` = 1 -> rows 2-3 = the 4096-point FFT work RAM, re in row 2 and im in row 3 (W = 18 in columns 0-2
  of each row, same 12-bit address in both rows; column 3 of rows 2-3 = 16 bits per bin spare: averaging / max-hold buffer
  of §12). Write port from the FFT port (registered once like the recorder path), read address from the FFT port
  (registered = T1), data = the T3 q registers of rows 2-3 (no row mux): FFT RD_LAT = 3. Recorder writes and turn reads
  of rows 2-3 are ignored in that mode (none happen: slot 1 unused). 125 MHz: the rows 2-3 write select sits before the
  stage-2 registers (`store.py`); the rows 2-3 read address has its own register with the mux at its input.
- Firmware-visible impact (HYPOTHESIS; low risk, = the deep one-slot path; unit row in §10): FFT on = one slot (no ping-pong): acquisition waits while a reader
  holds slot 0 (update rate lower); depth > 16K DUAL reads the 16K ring. The app sets the depth with the FFT on.
- Data width 18 at the store (re/im split over rows 2/3 instead of 16 + 16 in one word: the arithmetic noise at W=16
  would sit above the ADC quantization floor); the chip build has RD_LAT=3, the testbench runs RD_LAT=1 and 3.

## 10. Chip integration: reader, span mux, zoom, registers
- **Reader 'fft'** (store turn 1 of 4: measure/render/host drop from 1/3 to 1/4 of the clocks; host
  FIFO_READ_BUDGET 15 still holds (pop -> turn <= 4 + STORE_READ_LAT); render/measure per-record read time x 4/3). At the compose frame toggle (spans.frame, the same edge render uses) and FFT IDLE and rows23_fft:
  TAKE_NEWEST_DONE; none / PEAK record / too short -> no run this frame (skip). Every skip after a take releases at once
  (a lost claim stops acquisition: startable needs claims == 0). Input = the record's first N samples of the source channel from
  start_elem (ring over slot 0, wrap at the slot end), not the trace window (deterministic, whole record when length = N;
  HYPOTHESIS). DUAL word = 2 elements (bytes CH1, CH2, CH1, CH2): source byte
  src, src + 2; SINGLE word = 4 CH1 samples (source bit ignored: the record's one channel); odd start element = skip lane
  0 of the first word. N = 8192 >> size_shift, reduced at start to the largest N' >= 2048 with N' <= samples in the record
  (DUAL length, SINGLE 2 x length); fewer than 2048 samples -> no run. Serializer: one word held, 2 or 4 samples into
  in_valid over 2 or 4 clocks, next read requested when the word is consumed. Claim released when fft.loading falls
  (slot 0 back to the recorder after ~16k clocks at N = 8192 DUAL; the compute does not hold the record).
- **Mode handshake** (§9): the reader starts only on fft_req & rows23_fft (registered, from the recorder); fft_busy =
  take request .. fft.done goes to the recorder, which drops the mode only at a start with ~fft_req & ~fft_busy.
- **Span mux** (at compose's span2 write port, not on the shared render span port - render CH1
  writes and FFT columns may land in the same clock): static select rows23_fft; selected = FFT column writes (addr = col,
  data = {top, bottom} of the line y(c-1) -> y(c), column 0: top = bottom = y), registered before the BRAM like the
  render path, render's CH2 writes dropped. New compose input port (fft col write + fft pending). filled: a render
  toggle is forwarded to the swap only when no FFT run of this frame is pending; pending = run started at this frame ..
  fft.done (never 'col 299 written': columns are emitted only on a change / the last bin); columns not
  emitted are written EMPTY_SPAN (e.g. zoom tail); last write <= 1 clock after filled holds. Skip
  (PEAK, short record, no DONE record e.g. roll where render uses TAKE_FILLING): the 300 CH2 columns are written
  EMPTY_SPAN (else two stale spectra alternate beside a live CH1). Run time N = 8192 DUAL ~ 75k clocks = 0.6 ms << one
  frame. FFT shown independent of the CH2 on/off state (it replaces the CH2 trace); XY + FFT = HYPOTHESIS
  'XY wins', the app avoids it.
- **Zoom:** start bin s (12 bit) + zoom z (span = M >> z bins, z <= log2(M / 512) so a column always covers >= 1 bin;
  N = 8192: spans 4096 / 2048 / 1024 / 512 bins; start clamped s <= M - span at the run start): column = ((bin - s) x 300) >> (log2 M - z), bins with bin < s or
  column >= 300 ignored (fft.py: col_inc path + a start subtract; registered compare). Column max = peak per
  column (as §8).
- **Register** (historical: OWN rows at addresses the stock firmware never wrote, chosen against the stock map, and not the unit-test page 2
  / bank / row 0x5 (0x04-0x0F = page 2 reads in unit-test images); 0xBA-0xBD = stock advanced trigger, kept free): 0xA7 fft_ctl = bit 0 enable, 1 hann, 2 source (0 CH1 / 1 CH2), 4:3 size_shift, 6:5 zoom z, 7 gain
  bit 16; 0xA8 start bin; 0xA9 ref_code (12 bit at W = 18); 0xAC gain[15:0]. Readback: 0xA7 returns fft_ctl as written, 0xA8 the clamped start bin of
  the run (`start_eff`), peak words §11.
- **Verify:** fft verify.sh tb RD_LAT = 3 + zoom rows; new tb for the reader + span mux (synthetic DUAL/SINGLE records
  incl. odd start, wrap, short record, PEAK skip + release + EMPTY clear, filled gating with a slow and a fast render,
  zoom clamp); recorder/store verify rows of §9 (deep record / DONE slot 1 at fft_req rise, OFF with busy); one store/readout
  testbench row at N_READERS = 4 incl. a ZIP read-out (FIFO_READ_BUDGET); chip pnr/STA; unit rows = PC reference (FFT of the deep read) vs screen columns of a generator sine; stock app, FFT on, slow NORMAL, no 0x3B timeout;
  clear 0xA7 after tests (sticky). Unit settings: 0xAC gain = 3853 (= 20 dB/div at 25 rows/div: 1 code = 1/64
  octave of power = 0.047 dB, ref_fft y_rows default); 0xA9 ref_code calibrated on the unit from one full-scale sine (peak
  column y vs its ref_fft dBFS), then fixed for the rows. The FFT shows the record start (pre-trigger part), not the screen window.
## 11. Peak marker + search
- **Search:** = the FPGA searches every run for the largest bin of the
  displayed span (start bin s .. the last bin in a column < 300), the DC main lobe excluded (rect bin 0, Hann
  bins 0-1, flat-top bins 0-4; excluding bin 0 only put the peak at bin 1 on the unit whenever the DC offset beat the
  signal, Hann bin 1 = DC - 6 dB); the marker = a tick on that bin's
  column; the app shows bin -> frequency and code -> dB from the readback. Next-peak / threshold search = later option.
- **fft.py (take stage, the col max path):** bin counter (reset at start, +1 per out_v), is_dc = a 3-bit main-lobe
  down-counter != 0 (loaded at start with 1 / 2 / 5, -1 per out_v: no 12-bit equality into a clock enable); new peak = take & ~is_dc & (first peak | code >
  pk_code: subtract borrow as col_max_diff); first wins on ties. Latched at the run end into outputs pk_valid, pk_bin
  (AW), pk_code (CODE); held until the next run's end (a skip keeps them; pk_valid = 0 when no bin qualified).
- **fftview.py marker:** best column = the column with the largest col_y (borrow of col_y - best_y; first wins), its
  {top, bottom} kept, mark_top = min(top + MARK_ROWS, 99) registered at the capture (MARK_ROWS = 8, 1/3 div). On
  core.done with fft_ctl bit 8 (marker) and a captured column: one extra write {mark_top, bottom} at the best column in
  the done clock; run_pend falls the clock after (the write stays inside pending, as the last column). Column of the
  largest y = column of pk_bin except clamped ties at y = 99 (both first-wins; the tick then marks the first clamped
  column, HYPOTHESIS harmless: a clamped trace is off scale anyway).
- **Readback (OWN rows, free addresses: not the unit-test bank 0x91-0x9F / page 2 / row 5, not 0xBA-0xBD):** 0xD2
  fft_peak_bin = {15 pk_valid, 13:12 ss_eff, 11:0 pk_bin}; 0xD3 fft_peak_code = {15:12 bin_exp, 11:0 pk_code}, latched
  in fftview at fft.done (the core's bin_exp changes during the next run). FftView joins STATUS_BLOCKS; own read rows in the register table.
  The two words may straddle a run end (one frame apart): the app reads 0xD2, 0xD3, 0xD2 and retries on a change.
  App: f = pk_bin x fs / N' (N' = 8192 >> ss_eff, fs = the record's sample rate), dBFS from pk_code + bin_exp vs the
  §10 ref_code calibration.
- **Verify:** fft tb rows: peak bin/code vs numpy argmax of the span (sine on a bin, between bins, zoom with s > 0,
  a DC offset larger than the sine (rect) -> not bin 0; damage: DC not excluded must FAIL); fftview tb: marker write at
  the best column (tick clamp at 99), none with bit 8 off, pending covers it; readback 0xD2/0xD3 via the facade.
## 12. Averaging + max hold
- **Mode** (fft_ctl 10:9, latched at load): 0 normal, 1 average, 2 max hold (3 = normal). Average weight k = fft_ctl
  13:11 (alpha = 2^-k, k 1..6 = ~2..64 runs; 0 = 1). One per-column state RAM for both: block_ram 512 x 18 (1 BRAM9K, 300
  used): s = column code x 2^6 (12 + 6 fraction bits).
- **Update per emitted column** (fft.py, between emit and the y pipeline; +3 clocks, DRAIN_CLOCKS grows to match, the
  'done 1 clock after the last column' relation kept): read s[col] at emit, then c6 = code x 2^6;
  normal or first: s' = c6; average: s' = s + ((c6 - s) >>> k) (arithmetic shift, carry chain into a register);
  max hold: s' = c6 if c6 > s (borrow) else s. Write s' back; the y path uses s'[17:6] (integer code; fraction only in
  the state). Average in the log (code) domain = 'video' averaging: a noise floor reads ~2.5 dB below a power average;
  steady sines unaffected (taken as fine for a scope display; power averaging = later option).
- **first** (core input, fftview): set when the latched fft_ctl (bits 0-7, 9-13; not the marker bit 8) or start bin
  differ from the previous run's (16-bit compares in fftview's load stage, registered), on the first run after
  rows23_fft rises, and after a skip (PEAK record / too short / enable 0: no stale columns averaged into a new record
  set). NOT after a 'none' take (FFT on = one slot, refilling at most frames -> average / max hold restarted on
  almost every AUTO frame on the unit; the column state is untouched by a none). A record rate change restarts: 0x12 divider,
  0x14 samples per clock or 0x2B acq mode differ from the last run's (iface READS 'fft'; 16-bit chunks, registered). The app restarts max hold /
  averaging by writing mode 0 for one frame or any setting change.
- **Marker / peak with a mode:** the peak search (§11) stays on the raw bins of this run (frequency of the present peak);
  the marker tick follows the displayed columns (fftview captures col_y, which is the averaged / held y).
- **Verify:** fft tb multi-run cases (one tb case = R runs of the same settings with different noise seeds / amplitudes):
  average vs a Python model of the same integer recursion (exact), max hold = per-column max of the runs' column codes
  (exact), first-run rule after a settings change; fftview tb: first on a change / after a skip / not on a marker-only
  change. BRAM9K 60 -> 61 of 64 (chip pnr check).

## 13. Window choice + linear scale
- **Registers:** fft_ctl bit 14 = flat-top (over bit 1; window = bit 14 ? flat-top : bit 1 ? Hann : rect, Hann default
  = app), bit 15 = linear magnitude. Latched at load. §12 acc_first compares bits 0-7, 9-14 (bit 15 acts after the state:
  no restart on a linear toggle).
- **Flat-top** (Matlab flattopwin a0..a4 = 0.21557895, 0.41663158, 0.277263158, 0.083578947, 0.006947368) as a degree-4
  polynomial in c = cos(2 pi n / N) (Chebyshev: cos kx = T_k(c)), taken from the existing cosine (cosv, + 4; no new ROM):
  w = p0 + c(p1 + c(p2 + c(p3 + c p4))), P_i = round(p_i x 2^16) = -3587, -10872, 32699, -21910, 3642 (peak 1 at
  n = N/2: integer model 65536 at c = -65536 -> saturated at 65535; edges -31 = -0.0005, as flattopwin). Horner: 4 x (mult18 c x h -> product register ->
  [16:34] + P_i carry_split) = 20 clocks, |h| < 2^17 at every step (18-bit signed). Window word = 2 x w (the
  Hann scale 2 x Hann x 2^16, peak 2 = window peak 1 at the RAM): same input bound, so the pass-overflow argument of §8
  holds. All windows take the same path latency (rect/Hann delayed to the flat-top stage): load write + 19 clocks (+ 30),
  own DRAIN_LOAD = R + 45 after LOAD (drain counter 6 bits). MULT18 +4.
- **Level:** flat-top coherent gain a0 = 0.2156 vs Hann 0.5 (ratio 0.431) -> ref_eff - 155 codes (64 log2(1 / 0.431^2)
  = 155.36; 0.02 dB residue) = a sine reads as under Hann (rect: +6 dB as before, the app's ref). Peak readback code (0xD3) is the raw bin code (the app adds 155 for
  flat-top).
- **Linear** (y path, after the §12 state): e = ref_eff - code (carry, registered, parallel to dcode); amplitude ratio
  r = 2^(-e/128) (code = 1/64 octave of power): lin = T[e mod 128] >> (e div 128), T[f] = round(4096 x 2^(-f/128))
  (128 x 13 LUT ROM, registered), shift >= 13 -> 0, e <= 0 -> 4096 (clamp at ref); lin (0..4096 = r x 2^12) replaces dq
  at the mult input (mux on the latched bit, registered); y = ((lin x gain) >> 16) - 100 (offset = its own register stage
  parallel to the clamp compares; clamp y_full > 199 -> 99). Full screen: gain = 199 x 16 = 3184 (app). Both paths take the
  same latency (+2 clocks: the dq delay matches T + shift), DRAIN_CLOCKS +2 (R + 27). Averaging stays in the code domain (§12).
- **Linear reference (MCU app, review 2026-12-13-b6-fftmenu D4/D5):** the linear default ref = the window's 0 dBFS code in
  FPGA units (`fft::zero_dbfs_code` = round(1920 + 128 log2 cg) = the offset `fft_mcu::Run::peak_dbfs` removes: rect 1920,
  Hann 1792, flat-top 1637) + 155 for flat-top (ref_eff subtracts it) = rect 1920, Hann 1792, flat-top 1792
  (`Fft::default_ref`). One rule for the Unit change (`Fft::with_unit`) and the Up+Down chord (`controls::fft_ref_to_default`;
  dB keeps ref 0). A tone the FFT label reads as X dBFS draws its top at 199 x 10^(X / 20) rows (within 2 rows, test
  `fft_mcu::tests::linear_row_is_the_dbfs_amplitude`, every window and size, zoom x1 / x2 Average). A Window change in
  the linear unit moves ref by the two windows' defaults (an Up / Down offset stays; `Fft::with_window`); dB keeps ref.
- **Verify:** fft tb cases: flat-top bins vs the TRUE spectrum (R1/R2 with the float flattopwin; IMPACT, NOT EQUALITY),
  columns exact with ref - 155 (R4), linear columns vs the integer model
  (exact) incl. e <= 0 clamp and the >= 13 shift; fftview tb: bit 14 change restarts, bit 15 change does not.

## 14. (removed)

## 15. (removed)
