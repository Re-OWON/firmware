# 45 - FFT (computed on the MCU)

The FFT view is computed by the MCU firmware from the held acquisition record; the interface-v3 FPGA images contain no FFT
block and no FFT register. The view draws into the CH2 span lanes of the compose block (docs/39), like a trace.

- **Code:** `mcu/scope-core/src/fft_mcu.rs` (transform, windows, levels, columns, peak), `mcu/scope-core/src/fft_view.rs` (trace state, plot
  rows, spans, marker), `mcu/scope-core/src/fft.rs` (settings `Fft`, menu items), `mcu/scope-core/src/fft_peaks.rs` (peak table, THD), `mcu/scope-core/src/take.rs` (which samples
  are read, `FftTake`, `FftSize`), `mcu/scope-core/src/fft/level.rs` (dBV of full scale per V/div and probe); labels and `FFT?` text in `mcu/ui/src/fft_label.rs`.
- **Verification:** host tests of `mcu/scope-core` (`mcu/scope-core/src/fft_mcu_tests.rs`, `mcu/scope-core/src/fft_peaks_tests.rs`, tests inside
  `mcu/scope-core/src/fft_view.rs` and `mcu/scope-core/src/fft.rs`), against an f64 reference (`mcu/scope-core/examples/fft_ref/reference.rs`).
  The unit vectors (`mcu/fpgamap/tests/unit_vectors.rs`) hold records of the scope, but their expected spans come from the f64 reference with the same columns: they are no longer a record of what the scope draws, until new ones are recorded.
- **Registers:** none. The view settings live in the firmware (`Fft`); nothing of the FFT is written to the FPGA.

## 1. Input
- **Record:** the record of the acquisition held by the take planner (`mcu/scope-core/src/take.rs`), real 8-bit signed sample codes of one
  stream: CH1, CH2, or the Math stream (both channels combined, only while both are on). The sample rate is the record's
  rate, so bin width = sample rate / N and the span is 0 .. rate / 2; slower timebases give finer bins.
- **Length N:** the menu always uses N = 16384 (`Size::K16`, two reads of the record). The console can select 8192, 4096,
  2048 or 1024 (`Size`, code 0..=3 = 8192 >> code; N = 8192 is one read, the smaller views merge adjacent 8192-point
  bins by their strongest, `Run::with_size_shift`).
- **Samples used:** the first N samples of a complete record (of a longer stopped record the middle of the screen); for a partly written record (roll mode, a cut deep record)
  the newest N valid samples (`Acq` take: `fft_start`). A record of 4000 or 8000 samples is padded (section 6); any other
  with fewer valid samples than N is skipped (no result that run; one that is only the last sample short is still used). The source channel must be on.
- **Pacing:** every acquisition run carries the FFT take while the view is on; a result older than 500 ms
  (`FftPacer::MAX_AGE_MS`) makes the deferred compute run back to back.
- **CH1+CH2:** the runs alternate between the channels (one take each); each channel keeps its own trace state, so each
  spectrum updates at half the rate.

## 2. Window
Applied to the codes before the transform, weight in Q15 (32768 = 1); for N = 8192 `x' = (w x) >> 8` (the 16384-point reads
shift by 8 in read 0 and by 10 in read 1 while folding):

| Window | w[n], periodic over N | DC main lobe left out of the peak search |
|---|---|---|
| Rect | 1 | bin 0 |
| Hann | 0.5 - 0.5 cos(2 pi n / N) | bins 0-1 |
| Flat top | 0.21557895 - 0.41663158 cos(x) + 0.277263158 cos(2x) - 0.083578947 cos(3x) + 0.006947368 cos(4x), x = 2 pi n / N | bins 0-4 |

The weights come from one Q15 quarter-wave table of a 16384-point period (`weight`, `QN`); the window is symmetric
(`w[N - n] = w[n]`). The sum of the weights is kept for the level reference (§4).

The mean of the record is taken off the spectrum after the transform (`mcu/scope-core/src/fft_mcu/mean.rs`), so the vertical
position of a trace and a DC level draw no line at 0 Hz: the line at 0 Hz is the size of the mean, and its share under the window
(`mean_shares`) goes off lines 0 (Rect), 0-1 (Hann) or 0-4 (Flat top). In a record of at most half the 8192 samples of the take the mean is
taken off the codes before the window instead, in whole codes (`pad_short`).

## 3. Transform and scaling
- **Core:** a 4096-point complex radix-2 decimation-in-frequency FFT in the 16 KB arena (4096 points of two i16),
  natural order in, bit-reversed out, twiddles from the Q15 sine table used as Q31. The 12 stages run as two fused passes
  of six stages with 32-bit scratch (8 fraction bits).
- **Real records:** 8192 samples (N = 8192): sample 2k / 2k+1 are re / im of point k, then a real split stage gives bins
  0..4095 (the Nyquist bin is dropped). 16384 samples: read 0 folds the record into the 8192 layout and gives the even
  bins; read 1 (4-point decomposition with twiddle W_16384^m) gives bins 4k+1 and, by the conjugate symmetry of a real
  record, 4k+3. Bins 0..8191.
- **Scaling:** block floating point. Pass 1 stores each 64-point column rounded once to the full i16 range (a shift per
  column); pass 2 aligns the columns to the read's largest exponent; bin powers are computed in 32-bit scratch and stored
  as monotone 32-bit pseudo-floats (relative resolution 2^-25). Only the column and peak maxima take a logarithm.
- **Accuracy:** the noise floor of an 8192-point run stays within 2.8 power codes (0.13 dB) of an f64 reference in the
  tests `small_tone_floor`, `ramp_floor_exact`; one power code = 1/64 octave of power = 0.0470 dB.
- **Compute steps:** 8 per read (pre: window or twiddle, 2 steps pass 1, 4 steps pass 2, post), one per main-loop pass.

## 4. Levels
- **Power code:** 1/64 octave of power per code (10 log10 2 / 64 = 0.0470 dB); 0 = a full-scale sine on a bin centre (0 dBFS);
  an empty bin is `FLOOR_CODE` = -4252 (-200 dB).
- **Column code (view units):** dBFS code + `ZERO_DBFS_CODE` (1792, the same for every window: a tone of one level draws at one
  row in Rect, Hann and flat top; the former per-window offsets 1920 / 1792 / 1637 left Rect 128 codes = 6 dB above the others),
  clamped to 0..4095. Column code 0 is therefore the level 84.3 dB below full scale; the FFT label and `FFT?` remove the
  offset again and read dBFS (`Run::peak_dbfs`).
- **Columns:** 300 view columns, 25 per division. One division is sample rate / (20 z) with the zoom factor z = 1, 2, 5 or
  10 (zoom 0..=3), so the grid lines stand on short, exact frequencies. The zoom is limited so that a column holds at least
  one bin (N = 1K and 2K: x2, 4K: x5). The left edge is m divisions from 0 Hz: the even m nearest to the start bin, at most
  10 z - 12 (half the sample rate at the right edge); m = 0 at x1. With B = N / 2, bin k falls in column
  ((k x 125 z) >> (log2(B) - 1)) - 25 m (`Columns` in `mcu/scope-core/src/fft_mcu/columns.rs`, the one owner of this rule); a column
  holds the maximum power of its bins (the maximum of dB is the dB of the maximum). At x1 half the sample rate is at column
  250, the tenth division; the columns beyond it have no bin.

## 5. Trace state and plot rows (`mcu/scope-core/src/fft_view.rs`)
- **State:** one value per column, code x 16 (12 + 4 fraction bits). Normal: replaced each run. Average: s += (code x 16 - s) >>
  k, k = 0..4 (the menu uses k = 3, alpha = 1/8; the average is taken in the code = log domain, so a noise floor reads
  about 2.5 dB below a power average; steady sines are unaffected). Max hold: s = max(s, code x 16). The first run
  after a restart, or a restart-causing change, loads the code. A restart happens when the view is switched on, the source,
  window, size, zoom, mode, average weight or start bin changes, or after a skipped run, and when the sample rate, the
  acquisition low-pass, or the range, coupling, invert or bandwidth limit of a channel of the source changes (`same_signal`,
  `mcu/scope-core/src/fft_view.rs`); marker, unit, reference, gain, peak table, the CH1+CH2 turn, the trigger, the positions
  and the other channel's settings do not restart.
- Numbers at the left edge: the level of grid lines 1, 3, 5 and 7 from the top in whole dB of the unit line 2 of the label names; the top line has none, as it would stand
  among the frequencies, nor has the bottom line, nor the Unit Linear. In dBV they are multiples of 10 at the default reference. `SpectrumTexts::place_left` leaves out one that would hide the tip of a table row (its first
  6 rows) or a number at a peak, or stand between the two; `draw_axis_numbers` (`mcu/ui/src/screen.rs`) one where a cursor letter, the cursor box, a REF line or a measurement stands. The numbers lie over the trace and over
  an upright cursor line, both are cut for the 12 rows. With Peaks off no tips are known: a number can hide one.
- Frequencies in the top row: of the left edge ("0Hz" at 0 Hz) and of every second grid line. Where the number of the left edge leaves no room, the one beside it is left out (`LabelText::set`).
- Numbers at the peaks: `SpectrumTexts::place_ranks` (`mcu/ui/src/screen/spectrum.rs`) puts the number of each table row, the strongest first, above the tip of its
  peak and 3 columns right of it, clear of the spike and of a cursor line on it. Where the axis numbers or the label stand there, it stands under them. A number that would
  stand on that of a tip further left goes right beside that. The number of a tip right of a level at the left edge keeps 6 columns from that level: nearer, "-10" and "1" are read as -101. Peaks of both channels with the same number in one column share it: one white number above the higher tip. It may stand on a trace or on a peak without a row.
  A number that would cut the spike of a table row (2 columns wide), stand more than a text row beside its tip or not be in the order of the tips stands left of its tip instead, as that of a weak tone two columns left of a strong one. If that is no place either, as between two spikes two columns apart,
  or if it would come below its tip (of one cut off at the top: below the axis numbers), as under the label that hides the tip, it is not drawn.
- Tips of the listed peaks (`FrameUpload::mark`, `mcu/fpgamap/src/spans.rs`): the upper 8 rows in orange, as far to each side as the trace stays in these rows, at most 4 columns. With CH1+CH2 a column has one orange piece: of two tips apart in one column the higher one has it where its spike covers the lower one, else they take turns, column by column.
- **dB rows:** y = clamp(((code - ref) x gain) >> 16, -101, 99), 200 rows from -100 (8 divisions of 25 rows); -101 (`fft_view::BELOW`) = below the range. The
  reference code is 12 bit and the same in every window; gain is 17 bit, default 7706 = 10 dB per division (8.5 codes per row). Power-up reference 935: 0 dBFS (code 1792) on the top grid line (row 100, one above the last drawn row), 10 dB
  lower on each next one: a level is drawn within a row of its place on the grid that the label names, in dBFS and in dBV.
- **Linear rows:** e = ref - code; lin = T[e mod 128] >> (e div 128) with T[f] = round(4096 x 2^(-f/128)) (amplitude ratio
  2^(-e/128) x 4096; e < 0 gives 4096, a shift of 13 or more gives 0); y = min((lin x gain) >> 16, 199) - 100, default gain
  199 x 16 = 3184 (full screen), default reference = `ZERO_DBFS_CODE`. A tone read as X dBFS by the label is drawn 199 x 10^(X/20) rows above the bottom (test
  `linear_row_is_the_dbfs_amplitude`, `db_row_of_the_same_dbfs_is_the_same_in_every_window`). A unit change sets the unit's default
  reference and gain; a window change keeps the reference.
- **Spans:** column c draws the line from y(c-1) to y(c) (top = max, bottom = min); column 0 is the point y(0). A line that ends below the range is drawn to the bottom row, one wholly below it is EMPTY.
- **Marker:** with the marker on, a tick of 8 rows (1/3 division) above the top of the column of the peak (§6), drawn in that column's span. With CH1+CH2 the one marker is on the first shown spectrum.

## 6. Peak and labels
- **Peak:** per run, the strongest tone of the displayed span outside the DC main lobe (§2), the lowest one of equal ones; none = bin 0 / `FLOOR_CODE`.
  "Pk", the marker and row 1 of the table are this one peak. With average and max hold "Pk" and the marker stay with the last run, row 1 is the strongest of the drawn trace.
  Where no tone is known (nothing above the noise threshold of the table, a record of fewer than 8192 samples) it is the strongest bin outside the lobe, also with a strong hum of less than a cycle in the lobe. Frequency =
  (bin + offset) x sample rate / N; the offset (`mcu/scope-core/src/fft_mcu/fine.rs`, -1/2 to 1/2 bin in steps of 1/128) puts a tone between two bins. With a0 the
  amplitude of the peak bin and a1 of its stronger neighbour, towards which it points: Rect a1 / (a0 + a1), Hann (2 a1 - a0) / (a0 + a1), not below 0. Flat top: (c[k+1] - c[k-1]) x 145 / 64 in 1/128 bin, c = power code (§4).
  It is 0 (the frequency of the bin) next to the DC main lobe, without power in a neighbour, with a record of fewer than 8192 samples, and with 16384 points for an odd bin without the strongest even one of its column beside it.
- **Level of the peak:** the bin of a tone between two bins is below the tone, by offset^2 x 5.6 dB (Hann, 1.4 dB at half a bin) or x 15.4 dB (Rect, 3.9 dB); flat top has no such loss. `Run::peak_dbfs` adds
  it (`Run::rise`), with the smaller one of the offsets by the two neighbours: they agree for one tone, and a second tone close by moves them apart. Without an offset nothing is added. Label, `FFT?`, the peak table and with it the
  cursor on a peak, the CSV peak section and `:FFT:PEAK?` read this level, the table on top of the averaged level or, with max hold, not below the held one. The trace, a cursor off a peak, the CSV columns and
  `SHADOWF?` keep the level of the bin, and so does the THD for a harmonic without a row.
- **Merged bins** (1024 to 4096 points): the offset is worked out at the strongest one of the 2, 4 or 8 bins of the 8K take in the bin and counted from the lowest of them, so it is up to 0.95 bin.
- **Every row of the table** has an offset and a level of its own (`Run::find_tones`): the line of each second column that may be a peak gets
  them after the last fold. With 16384 points the even bins are gone when the odd ones are known, so read 0 leaves the level of the even bin
  beyond the strongest one of each column (`Lines::beside`, 1 byte: the stronger one of the two sides, which side, and its level in steps of 6 codes, flat top 1).
  When that is not the side of the odd bin, it is of a second tone, and the even bin alone gives the offset and the level (`Tone::of_one`). With Hann the formula above then goes below 0 as well, to the other side, at most 1/2 bin: the level is within 0.2 dB.
  With Rect an even bin 9.5 dB or more below the odd one does not tell the side: the offset is 0 and nothing is added, so the level of a tone 3 or 4 bins beside a second one reads up to 3.5 dB low there. Where the second tone makes an even bin not beside the odd one the strongest of the column, the offset is 0 with every window: the level is up to 1.4 dB (Hann) or 4 dB (Rect) low. The rows are chosen and ordered by the level of the tone.
- **Label:** one panel at the top right of the trace area. Line 1 "FFT <src> <window> <Hz>/div" (src CH1, CH2, Math or CH1+2; window Rect, Hann or Flat), line 2 the vertical axis,
  "<n>dB/div", in dBV "dBV <n>dB/div" (Unit Linear: "Lin <level of the top grid line>"), below them
  "Pk <f> <dB>dB", with CH1+CH2 "CH1 .." and "CH2 ..", or the peak table; these two in the colour of the spectrum they are read from. Console `FFT?` prints `hz_per_div`, `start_hz`, `stop_hz`,
  `peak_hz`, `peak_db` of the same values (`peak2_hz`, `peak2_db` too with both spectra; `cur_a_hz`,
  `cur_a_db`, `cur_b_hz`, `cur_b_db` with Cursor Type FFT, each on the scale of the channel it reads; with CH1+CH2 `cur_a_ch` and
  `cur_b_ch` 1 or 2 name that channel),
  in the dBV unit each followed by `peak_unit` dBV or dBA; without that field the level is in dBFS.
- **Place of the label:** at the top, or below the listed tips that it and the cursor box would hide there. It moves only where that shows a tip more, so it stands still from run to run; another axis or head of the label brings it back to the top (`SpectrumTexts::free_place`).
- **Box of the FFT cursors:** right below the label, or at the top above a label that leaves no room below it, so that it hides no line at the left of the spectrum; at the top left if it would take a line from the measurements (`left_texts`, `mcu/ui/src/main_screen/ref_info.rs`).
- **Peak table** (menu item Peaks, `mcu/scope-core/src/fft_peaks.rs`): top 5 peaks of the drawn trace and the THD of the strongest;
  with two spectra shown (CH1+CH2, both channels on) the top 3 of CH1, then the top 3 of CH2, each in the ink of its channel, without THD (`PeakTable::join`). The table has a line per peak found and, of one spectrum, one for a THD that exists: the label ends below the last of them. A peak is a
  local maximum column, the bins of the DC lobe left out, however near to a stronger one (with a lower column between them: of tones in one column or in touching ones the weaker one may have no row, a higher zoom parts them), within 60 dB of the strongest shown one and at
  least 18.3 dB above the level a quarter of the lines of the whole spectrum are below (12.9 dB above the mean of white noise; one value at
  every zoom, `noise_power` in `mcu/scope-core/src/fft_mcu.rs`; with Max hold also 10 dB above the lowest shown column); its frequency is that of the strongest bin in its column with the offset. Of two columns side by side within 0.5 dB, which a tone half way between two bins has, the one of the run's peak is the peak.
  With Flat top a tone at the edge of two columns fills both, and beside a stronger tone two columns away no column between them is lower: two columns within 0.3 dB are a peak too if the levels fall by 4 dB or more from the stronger tone to them and after them. Its frequency may be one bin off.
  Of the records of one tone in noise at most 0.5 % have a row of noise with Hann or Flat top. The weakest tone, one that has its row in half of the records, is 17.7 dB above that level, at 16K points and 0.4 codes rms of noise an amplitude of 0.040 codes with Hann and 0.061 with Flat top.
  With Rect a maximum more than 30 dB below the strongest shown one is a peak only if it is at least 9 dB above the lower one of the columns two to its left and two to its right: the skirt of a tone falls slowly and has bumps of noise.
  With a record of 4000 or 8000 samples (record length 4K, 8K), which zeros follow in the 8K take, the skirt has bumps that a dip beside each parts, and with 4000 samples Hann shows them too. There a maximum is a peak only if it is above the skirt
  of every stronger row at its distance d in lines of the record, 1 / (pi d) of that row with Rect, 1 / (pi d^3) with Hann and Flat top, by 6.6 dB, or by 10.3 dB if it is more than 30 dB below the strongest one (`Peaks::in_skirt`, `mcu/scope-core/src/fft_peaks/cold.rs`).
  A second tone with Rect, 6 columns or more from the first, has its row down to 20, 26, 36, 44 dB below the first at 16, 32, 100, 318 bins from it (14 dB above the highest skirt there, at 318 bins 16 dB), if it is 18.3 dB above the noise as with every window; Hann shows weaker ones close to the first.
  The last column with a bin of the DC lobe can hold tones as well: at x1 with 16384 points it has the bins 0 to 32 (the lobe of Hann is 0 and 1), so at 2.5 MSa/s those below
  5 kHz. A run gives the level of its bins outside the lobe apart from the column (`BESIDE_DC`, `mcu/scope-core/src/fft_mcu.rs`), the trace averages
  and holds it like a column, and the table takes it for that column. DC is never a row, and a tone beside it has its own frequency and level at any DC
  offset. The drawn column shows the higher one of the two, so with a large offset the number of the row stands at the tip of DC. A cursor line
  (Cursor Type FFT) within one column of a row, of either channel, reads the row's frequency and level, of several rows the highest level shown
  (`Reading::of_lines`, `mcu/ui/src/cursor/spectrum.rs`); elsewhere the centre of its column and the spectrum that is drawn there, of two the first. Each line has the scale and the ink of its channel (`Reading::ink`;
  with the focus on the box only the name A or B has it), the line Δ the difference of the frequencies and of the levels shown. Where no spectrum is drawn at the column (`fft_view::row` gives `BELOW`) it reads "---". At column code 0 it reads
  "<-84.3dB" (in the dBV unit the same floor on the scale of the channel); that is drawn in the linear unit, in dB and dBV only with the reference moved down so far that the range holds the floor; `cur_a_db` and `cur_b_db` are "-" in both cases. THD = sqrt(sum of the powers of harmonics 2..6 inside the span) / fundamental power.
- **Peaks of the drawn spectrum** (`ShownPeaks`, `mcu/scope-core/src/fft_peaks.rs`): the table and the plot row of each tip are made when a spectrum is drawn, with Peaks Off as well, and kept in
  `TakeRunBufs` (`colour_peaks`, `mcu/fpgamap/src/take_run/done.rs`). The table, the numbers at the tips, the cursor lines and the keys Down and Up read them there.
- **Hold over the spectrum:** the Average of the Hold menu takes a column below the range as a level just under the bottom row, so a column that comes and goes stays while its average is in the range (`feed_lane`, `mcu/scope-core/src/hold/words.rs`).
- **Peak colour:** with Peaks On a spike that has a row keeps the colour of its spectrum, only its tip is orange: the upper `TIP_ROWS` rows of the columns around its highest one
  go from the span lane of the spectrum to lane 2 (`palette_10`) and out of their own lane, as lane 2 is drawn under CH1 and CH2; a span that is all tip is kept there with top below bottom (`Span::hidden`).
  This is done after the hold (`FrameUpload::mark`, `mcu/fpgamap/src/spans.rs`). Lane 2 holds one span per column: where spikes of both spectra meet, tips that touch share it, tips apart take turns column by column.
  While the Math trace is on it owns lane 2 and the tips have no colour. A REF saved from the spectrum has its spans with their tips (`Span::with_tip`); of two tips that touch both are saved up to the higher one, at most `TIP_ROWS` rows too high.
- **First shown spectrum:** with two spectra `:FFT:PEAK?`, the CSV export take CH1's, a cursor line off the peaks too where CH1's is drawn (`fft_view::first_shown`). `:FFT:PEAK?` and the CSV export give up to 5 peaks.
- **Peak of a cursor line** (`ScaledPeaks`, `mcu/ui/src/cursor/spectrum.rs`): a line within one column of peaks that have a row (3 of each of two spectra, else 5) reads the one with the highest level shown.
  The keys Down and Up start from that peak and go to the next lower or higher level shown, of both spectra in one order. A peak with a higher one in the next column is passed over, as a line on it reads the higher one.

## 7. Menu and console
- **Menu:** Measure > F3 (FFT), three pages. Page 1: FFT Off / On, Source CH1 / CH2 / Math / CH1+CH2, Window Hann / Rect /
  Flat top. Page 2: Mode Normal / Average / Max hold, Zoom x1 / x2 / x5 / x10, Unit dB / Linear / dBV. Page 3: Peaks Off / On,
  Export CSV (the held view's columns and peak table to a CSV file). The Math source is skipped while the Math trace
  is off. Switching On moves a console-set size back to 16384. Each item writes the `Fft` field that the console `FFT`
  command writes; no take command is needed.
- **dBV:** dB unit with the label read in dBV: dBFS plus the full-scale level of the channel's V/div and probe factor
  (`level_offset_tenths`, `mcu/scope-core/src/fft/level.rs`); a channel with a current probe reads in dBA (0 dBA = 1 A rms).
  The scale of the trace stays 10 dB per division. The top grid line is the next multiple of 10 dBV at or above the full-scale level
  (`dbv_top_tenths`), with CH1+CH2 and both channels on that of the higher one of the two, and each spectrum is drawn lower by the difference of that
  line and its own full-scale level (`fft_view::lanes_lower`), less than 10 dB for the higher one: equal voltages have equal height. What
  falls below the bottom row is not drawn. In dB, in Linear and of Math no spectrum is moved.
