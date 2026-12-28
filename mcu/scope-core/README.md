# scope-core

Model and pure analysis of the app. No bus access and no row address: register values and the generated field packers
(`regs::gen_mode` / `fe_ch` / `ser_cfg`) only, held by mcu_arch check 3 (no path to `fpgamap`, so `Bus` is not in reach).
Tests: per module, `cargo test -p scope-core`; test data: `mcu/README.md`.

## Modules

- acquisition / front-end / trigger / window settings, the held-record take plan and its readers
- measurements, channel math (`chan_math`), hold modes (`hold`)
- MCU FFT, UART decode, autoset, self-calibration, reference-waveform format, span types
- the generator model: `gen`, `gen_field`, `gen_settings`, `wave_math` (shapes, calibration record, register values, modulation steps, file preview)
- the key focus model
- the one `crc32`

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

