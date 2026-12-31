# acq: the capture side of scope-core

The modules that turn the user's settings into what the recorder and the trigger do, read a finished
record, and show or search it. All are pure: no bus, no heap. The module headers in the sources give
the short form; the sections at the end hold the rules of the hold, the ETS fill and the trigger
alignment.

## Modules

- `acq`: the acquisition setting (timebase, depth, channels, mode) and the register values of the
  recorder it gives
- `acq/trig`: the trigger kinds, their qualifier and serial word, and the times and levels the
  trigger registers take
- `window`: the read-out window of a record and the mapping of its samples to the screen
- `setup`: the whole instrument setup as the user sets it, and what follows from it
- `take`: the plan by which the MCU reads a finished record in small steps
- `take/lanes`: what one run reads: the lanes, the FFT and decode takes, the run configuration
- `take/pacer`: how old the last FFT result is and when it is overdue
- `take/steps`: what a plan hands out, who owns the arena, the plan errors
- `take/walk`: the steps of each entry of the take list and the cursor that stands in one of them
- `take/tests`: host tests of the plan by topic; its `walk` steps through whole plans
- `take_loop_args`: the values of the console's take-loop command
- `spans`: the trace spans of the display window, one per window point
- `selfcal`: self-calibration of the offset DAC and the ADC-halves match; `correction` is its
  table, `halves` the match, `measure` one step's readings, `cold` the event-time parts
- `autoset`: the AUTO key: range, position, trigger and timebase for an unknown signal
- `fe`: the front-end register values from the settings and the calibration record; `cold` holds
  the event-time parts
- `hold`: the display hold (Normal, Average, Envelope, Persist, Mask); `cold`, `trend` and `words`
  are its event-time parts, the Trend scales and the per-lane words
- `hold_ets`: equivalent-time sampling on top of the hold buffer
- `hold_tests`: host tests of the hold
- `trig_align`: sub-sample alignment of the drawn edge to the trigger column; `cold` holds its
  event-time parts and the place of a held record (`HeldTrace`): one crossing for all its pictures,
  the ends of the trace on the first and the last sample

## hold

The display hold of the span frame, HOR menu page 2 F3 "Hold". The take run's finished frame goes
through `Hold::apply`, which updates the per-column state from it and writes the held view back into
the same frame (in place: no frame copy on the stack). Measurements keep reading the raw record;
only the displayed column spans are held (lane 1 is CH2, the Math or the FFT trace, as drawn).

Storage: one buffer of 2 lanes of one word per column, whose words are per-mode views of the same
bytes:
- Average: top and bottom as signed fixed-point rows (`avg_word`), a recursive mean;
- Envelope / Persist: two `Span` generations, newer and older (`gens_word`; Envelope uses the newer
  only, the union since the last reset);
- Mask: the band per column in the newer `Span` half (`gens_word`, older half empty), taken on entry
  from the Envelope union (when Envelope was fed) or else from the first frame after entry, widened
  by `MASK_COLS` columns and `MASK_ROWS` rows each way (`widen`). The frame is shown unchanged;
  every later running frame is tested;
- lane 1 only, while Trend is on: the same words are the raw trend values (`trend_push`), a ring;
  the trace is drawn from them with the statistics range (`draw_trend`).

A mode change refills the words (`reset`; Envelope to Mask re-views the union in place, same `Span`
half), so a word is only ever read in the view it was written in. Switching the lane-1 owner to or
from Trend refills lane 1's half in place (`set_trend_owner`, no temporary copy).

Reset rules: a mode change, a Setup change (`Hold::adopt`) and the first running record after a
RUN/STOP stop (RUN after STOP). Trend leaving lane 1 is no reset: lane 0's state, the Mask band and
the counts stay, lane 1 starts empty (no band: Mask takes it from the next running frame that feeds
lane 1 and tests it from the frame after; a held record shows its own lane 1). Another trace on
lane 1 (CH2 and FFT, an FFT config that draws it another way, or an FFT of another Math choice)
restarts lane 1 alone (`own_lane1`) in Average / Envelope / Persist. Mask keeps lane 1's band: a
band taken while the FFT view drew lane 1 is replaced the way Trend's is (the first running Ch2 /
Math frame gives it, the next is tested); a Ch2 / Math band stays, and lane 1 is untested while
another owner draws it. With Acquisition ETS on, a Trend switch in either direction restarts the
bins. A Setup change leaves Mask (mode Normal, `take_mask_off` is the menu's "Mask off"); a RUN
after STOP keeps the band and the counts. On a held record (a STOP-held record, a Single record
already fed, a stepped segment) the hold only shows its state and never updates it; Mask never
counts there and never asks for a stop.

## hold_ets

Equivalent-time sampling, HOR page 1 Acquisition "ETS". The FPGA has no trigger-fraction register;
the phase of a record against the sample clock is the `trig_align::phase_of` skip. The trace is
drawn `skip` interpolated outputs late, so a source sample lands on output (column)
`(s - 3) * ratio - skip` (the phase-0 output of `interp::point` is the sample itself). Over records
of an asynchronous signal the residue of the skip modulo the ratio takes every value, so the columns
between the samples of one record are filled by the samples of other records.

Storage: the Hold buffer's words (Hold mode Normal while ETS is chosen, so they are unused
otherwise), one bin per column (two columns per bin above `ETS_WIDE_RATIO`); a bin word holds the
mean in fixed point and the stamp of the last fed record. The first hit sets the mean to the
sample, later hits move it a fraction towards the new value; a bin that stays unhit for `ETS_AGE`
fed records is empty.

Lock: coverage (no run of more than `ETS_MAX_GAP` empty bins among the trigger lane's) and a
residue histogram without excess (`ets_locked`: no residue holds far more than its share of the
records; the lock is taken at a lower limit than the one that drops it, so it does not flap). An
edge faster than one sample gives one residue for most records and the rest scattered, so its bins
can fill without a phase. The histogram refuses that lock, and takes a lock of the signal before away
within 3 x `ETS_AGE` records. A residue that is starved is the coverage test's case. The histogram is halved every `ETS_AGE` fed records.

Locked: both channel lanes are drawn from the bin means, an empty bin linearly between its nearest
filled neighbours (through the caller's `ColumnSpans`). Otherwise the real-time trace is drawn,
pixel for pixel the Sample trace. The bins clear on a setup change, a change of the bin ratio, RUN
after STOP, a running frame ETS did not read (Math, XY, Single), and after `ETS_AGE` records
without a lock (the timeout, shown as "ETS?"). STOP freezes the bins and keeps the shown state.
Over a record ETS did not take the state shown is `Fill`, also after a lock or a timeout.

## trig_align

At the fastest timebases (INTERP windows, `MIN_RATIO` or more columns per sample) the trigger fires
on a whole sample (the trigger compares per clock, two slot samples), so the edge's true crossing
lies up to a sample or two before the trigger sample and the drawn trace jitters by up to `ratio`
columns from record to record. The record already holds the samples around the crossing (the
display's INTERP source take reads them: `Window::interp_source`, `SPARE` samples beyond the window
on each side). The MCU finds where the drawn edge crosses the trigger level (`crossing_out`: a line
fit through the drawn columns around the bracket of samples at the level, the edge as the eye sees
it, not one step of the phase staircase) and starts the interpolated trace that many outputs later
(`interp::Shift::with_skip`): the drawn edge lands on the trigger column (column 150) within half a
column, because the skip is whole outputs. A shift below one output is not done.

The host tests in fpgamap (`spans.rs`) measure the drawn edge with a line fit over many sub-sample
phases and all INTERP settings, for a synthetic ramp and a recorded edge; they hold the mean and
the spread of its column inside fixed bounds.

ETS uses this alignment: `ets_place` places each eligible record's crossing by a windowed sinc on
the raw samples, and the ETS bins take that placement modulo the ratio. The drawn skip above stays
the path of the Sample trace and of an unlocked ETS.

- Search: the crossing the trigger fired on (`Edge::of`: the level of an edge, the threshold a pulse
  or runt ends at, the second one of a slope, the nearer one of a window) nearest the trigger
  sample, among the positions within `SPARE` samples (the shift the spare samples allow). None (no
  edge there: AUTO free run, the trigger panned outside the window, Timeout, Serial) gives the
  nominal start, the window exactly as without alignment.
- Every lane is drawn with the trigger lane's skip, so CH1 and CH2 keep their relative timing: the
  take plan pops every lane in one pass with that skip.
- The FPGA needs no trigger-fraction register for the centred trigger. A trigger panned more than
  `SPARE` samples outside the window is not aligned, because its samples are not read; a
  trigger-fraction register or an extra take would cover that case.
