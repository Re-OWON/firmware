//! The Done step of `TakeRunner::poll`: outcome, latest results, the FFT view trace, Hold and the
//! frame upload.

use super::*;
use scope_core::channel::ChannelId;
use scope_core::fft_peaks::MAX_ROWS;

mod cold;
use cold::{MathLevel, keep_power, measured_power};

/// The Done step of `TakeRunner::poll`: the run's outcome, measurements and FFT view trace, then
/// the span frame upload. Own frame: the Setup / LatestMeas / Spectrum copies stay out of poll's;
/// once per run.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub(super) fn poll_done(
    outcome: &mut Outcome,
    run: &Run,
    res: &mut Results,
    bufs: &mut TakeRunBufs,
    rec: RecordView,
    ms: u32,
) {
    let Run { plan, setup: s, win, gen, .. } = run;
    let gen = *gen;
    // compute overlap: a deferred take that never left FftWait (FFT skipped, or the run failed
    // before its FFT pops) has no FFT_NEXT: that slot is still the pending FFT of the run before
    // (untouched, its compute goes on)
    let next_is_own = res.end_wait(run.deferred);
    if let Some(n) = plan.fft_skipped_n().filter(|_| *outcome == Outcome::Running) {
        // Fewer than N written samples: no FFT of this run (the slot of this run, not a kept
        // result). A held record gains no sample: a later take of N or more is left out
        // (`pace_fft`), so the decode read gets its run.
        res.fft_short = Some((gen, res.fft_short.filter(|s| s.0 == gen).map_or(n, |s| s.1.min(n))));
        if next_is_own {
            res.fft_next = None;
        } else {
            res.fft = None;
        }
    }
    if next_is_own && *outcome == Outcome::Running {
        // its pops are complete (not failed / aborted), compute_step may run it now: Loaded here
        // unless the replay of its input codes loaded it already (`load_next`; its early compute
        // steps stay done)
        res.load_next();
    } else if next_is_own {
        // a failed carrier leaves no FFT: also not one loaded early at its replay's end (it never
        // published: `TakeRunner::compute_pending` holds the last step back until this Done)
        res.fft_next = None;
    }
    if *outcome == Outcome::Running {
        *outcome = Outcome::Spans { setup: *s, win: *win, gen };
        if let Some(before) = &res.latest_meas {
            res.view.ran_on(&before.setup, s);
        }
        publish_meas(res, &mut bufs.meas, run, &rec, ms);
        res.view.in_frame = false; // until `draw`
        if let Some(f) = res.fft.as_mut() {
            f.done = true;
            if let Some(cfg) = f.view.filter(|_| f.kept) {
                // FFT pacing: the kept FFT trace replaces this run's CH2 spans again (no trace
                // update)
                f.view_marker =
                    res.view.draw(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, s, res.math.probe);
            } else if let Some(cfg) = f.view {
                // FFT view: trace state update (a trace-settings change restarts it), then the
                // composite's CH2 spans = the FFT trace (the FFT notes: FFT on replaces the CH2
                // trace).
                res.view.takes_from(plan.fft_start());
                res.view.update(&mut bufs.view_trace, &bufs.fft_lines, &cfg, f);
                bufs.hold.new_spectrum();
                f.view_marker =
                    res.view.draw(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, s, res.math.probe);
            }
        }
        // The Hold mode over the displayed spans (lane 1 as drawn: CH2, Math or the FFT trace)
        hold_frame(bufs, run, res, rec, ms);
        // the frame is final but for its tips (lane 1 = the FFT trace when the view is on): upload
        // it
        bufs.frame.finished(!s.xy);
        if let Some(cfg) = res.fft.as_ref().and_then(|f| f.view.as_ref()) {
            colour_peaks(res, bufs, cfg, s);
        }
        publish_latest_fft(res, bufs);
    }
}

/// The measure results of the finished `run` into `latest_meas`, in place (a copy costs 0.5 KB of
/// stack). Measure thinning (scope_core::take::Config::meas_age): a lane slot the run measured is
/// renewed at `ms`; a slot it skipped (`Plan::measure_kept`) keeps its published values if they are
/// of the same setup and record generation (as `Results::meas_age` judged at the start), else it is
/// empty and unrenewed.
/// `LatestMeas::seq` counts new measurements of the measure source (autoset, self-cal and the
/// statistics count it, fw pass_measure_update). Math source: the run measured the Math stream; the
/// channels beside it never count. Channel source: not counted only for a thinned run that measured
/// no lane (a run without thinning measures every lane it measures at all). A lane of a held record
/// that has its value already (a run after a pan or `Acquire::view`) is no new measurement, nor is
/// the record that a screenshot holds (`RecordView::shot_hold`).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
fn publish_meas(
    res: &mut Results,
    states: &mut [MeasState; 2],
    run: &Run,
    rec: &RecordView,
    ms: u32,
) {
    let Run { plan, setup, run_means, .. } = run;
    let gen = rec.record_gen();
    let same = res.latest_meas.as_ref().is_some_and(|l| l.is_of(setup, gen));
    let math_source = plan.measures_math();
    let held = res.held_record.is_some_and(|h| h.gen == gen);
    let latest = latest_or_empty(&mut res.latest_meas, setup, gen);
    // a held record gives each lane one measurement for each measure source
    let mut again = same && held && latest.math_source == math_source;
    let before = MathLevel::of(latest);
    let (mut renewed, mut kept) = (false, false);
    for lane in [Lane::Ch1, Lane::Ch2, Lane::Math] {
        let i = lane.slot();
        let carried = plan.measure_kept(i as u8);
        kept |= carried;
        let result = if !plan.measure_renews(i as u8) {
            if same && carried {
                continue;
            }
            res.meas_renewed[i] = RenewedAt::NEVER;
            None
        } else {
            renewed = true;
            again &= res.meas_renewed[i].0.is_some();
            res.meas_renewed[i] = RenewedAt::at(ms);
            match (lane, &states[lane.half()]) {
                (Lane::Math, _) => res.math_result,
                (_, MeasState::Done(r)) => Some(*r),
                _ => None,
            }
        };
        // Math has no `run_mean`: the FPGA running means are those of the channels, so its mean has
        // no bound.
        // HYPOTHESIS: the bound only fixes a clock alias; a Math mean off the take mean shows it
        //     wrong.
        let run_mean = run_means.and_then(|m| m.get(i).copied());
        *latest.of_slot_mut(i) = RunMeas::new(result, run_mean);
        if lane == Lane::Math {
            latest.math.at_rail = run.math_at_rail;
            latest.math.variances = run.math_variances;
        }
    }
    for state in states {
        *state = MeasState::Idle;
    }
    let of_source =
        if math_source { plan.measure_renews(Lane::Math.slot() as u8) } else { renewed || !kept };
    if of_source && !again && !rec.shot_hold {
        res.meas_seq = res.meas_seq.wrapping_add(1);
    }
    (latest.setup, latest.picture_tb, latest.gen) = (*setup, rec.picture_tb(setup.tb), gen);
    (latest.seq, latest.math_source) = (res.meas_seq, math_source);
    let math = MathLevel::of(latest);
    // The three results are of one signal: of one record (Math and CH1 in one run), or of the turns
    // beside an FFT take. There Math is measured only as the oldest due result
    // (scope_core::take::renew_slot), so both channels took their turns since the Math result
    // `before`, and the signal stood still if Math still gives the same.
    let pairs = of_source && plan.pairs_math();
    let one_signal = pairs && (plan.measured(Lane::Ch1) || MathLevel::agree(before, math));
    // The first run of a setup measures CH1, alone (no value yet) or with the other two, so the
    // values that stay are of this setup.
    let now = math.and_then(|m| measured_power(latest, m));
    keep_power(latest, now, one_signal, pairs);
}

/// The published values to renew in place; before the first ones: an empty set of `setup` and
/// `gen`. Own frame: the empty set is built on the stack (528 B), beside publish_meas's results it
/// breaks the 1 KB frame limit.
#[inline(never)]
fn latest_or_empty<'a>(
    latest: &'a mut Option<LatestMeas>,
    setup: &Setup,
    gen: u32,
) -> &'a mut LatestMeas {
    latest.get_or_insert(LatestMeas {
        setup: *setup,
        picture_tb: setup.tb,
        gen,
        seq: 0,
        ch: [RunMeas::NONE; 2],
        math: MathMeas::NONE,
        math_source: false,
    })
}

/// The hold mode over the finished frame `cur` of `run` (edited in place: a frame copy here breaks
/// the 1 KB frame limit). XY draws no spans: no hold. Own frame: keeps poll_done's frame small.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub(super) fn hold_frame(
    bufs: &mut TakeRunBufs,
    run: &Run,
    res: &Results,
    rec: RecordView,
    ms: u32,
) {
    let Run { setup: s, gen, .. } = run;
    bufs.hold.ets_frame_finished(rec.stopped);
    if s.xy {
        return;
    }
    // The view this frame was drawn with (None: FFT off, or this run has no FFT and lane 1 shows
    // CH2)
    let view = res.fft.as_ref().and_then(|f| f.view.as_ref());
    // A CH1+CH2 FFT view takes both lanes: no hold over it (the menu refuses Hold then); the held
    // state restarts, so leaving the view returns lane 0 to the CH1 time trace at the next finished
    // run
    if view.is_some_and(|f| f.source.is_both()) {
        bufs.hold.reset();
        return;
    }
    // Math and Trend are drawn on span lane 2, lane 1 shows CH2 or the FFT view: the hold works on
    // lanes 0 / 1; the lane-2 trace is drawn live (no held copy of lane 2: RAM)
    let owner = if view.is_some() { LaneOwner::Fft } else { LaneOwner::Ch2 };
    // The Trend trace, drawn from the raw ring. `UserSettings::take_lane1` keeps Trend exclusive
    // with Math and the FFT view, so there is no Math trace on lane 2 here
    if view.is_none() && bufs.hold.trend_owner() {
        // The Trend ring stays in the hold's lane-1 half (lane 1 = CH2 then goes unheld)
        bufs.hold.draw_trend(bufs.frame.lane2_mut());
    }
    // Mask shows the frame as it is; the record that a screenshot holds is not tested again
    let untested = bufs.hold.mode() == HoldMode::Mask && rec.shot_hold;
    if bufs.hold.mode() == HoldMode::Normal || untested {
        return;
    }
    // The record generation was held at a run's first take (`capture_run_means`; it stays held
    // until the generation changes)
    let gen_held = res.held_record.is_some_and(|h| h.gen == rec.record_gen());
    let single = scope_core::setup::fed_once(s, gen_held);
    let stepped = scope_core::setup::stepped(s, gen_held);
    // another time base of the picture restarts the hold as another setup does
    let pictured = Setup { tb: rec.picture_tb(s.tb), ..*s };
    let feed = hold::Feed {
        setup: &pictured,
        gen: *gen,
        stopped: rec.stopped,
        shot_hold: rec.shot_hold,
        single,
        stepped,
        ms,
        lane1: owner,
        fft: view.map(|v| res.view.drawn_key(v)),
    };
    bufs.hold.apply(bufs.frame.cur_mut(), feed);
}

/// The peaks of the FFT view `cfg` as drawn over `s`: their table, and with the Peaks item on their
/// tips in the frame go to span lane 2, unless the Math trace is on it or the signal is too large
/// (the label then gives no peaks). After the hold, so that a held picture keeps every column;
/// right after `finished` or `redraw`.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn colour_peaks(res: &Results, bufs: &mut TakeRunBufs, cfg: &fft::Fft, s: &Setup) {
    let drawn = res.view.drawn(cfg);
    bufs.peaks = ShownPeaks::of(&bufs.view_trace, &drawn, s, res.view.lower);
    // tips there are of this frame drawn before, also with Math turned on since
    if res.math.of_run(s).is_none() || !bufs.frame.tips().is_empty() {
        bufs.frame.unmark();
        let marked = drawn.peaks && res.view.too_large(s).is_none();
        // the weakest first: the tip of a lower spike does not go on into the cut one beside it
        for n in (0..MAX_ROWS).rev().filter(|_| marked) {
            let Some(col) = bufs.peaks.table.column(n) else { continue };
            // the one spectrum of a view is drawn in the lane of CH2
            let lane = if drawn.source.is_both() { bufs.peaks.lane_of(n) } else { 1 };
            bufs.frame.mark(ChannelId::BOTH[lane], col);
        }
    }
}

/// A key of the view of the last finished run (0 = no spectrum), another one from a change of a
/// setting on. Two views of one key would keep a saved spectrum drawn or hidden until the next
/// change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewKey(pub(super) u32);

impl ViewKey {
    pub(super) fn changed(self) -> ViewKey {
        ViewKey(self.0.wrapping_add(1))
    }
}

impl TakeRunner<'_> {
    /// Another one after every change of `shown_spectrum`.
    #[inline(always)] // a load, asked in every pass
    pub fn shown_view_key(&self) -> ViewKey {
        self.bufs.view_key
    }
}

/// The finished run's FFT summary into `latest_fft`; a run without a finished spectrum (FFT off,
/// RAW) clears it.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub(super) fn publish_latest_fft(res: &Results, bufs: &mut TakeRunBufs) {
    bufs.latest_fft = res.fft.as_ref().and_then(FftState::summary);
    let key = bufs.latest_fft.and_then(|l| l.view).zip(res.latest_meas.as_ref());
    bufs.view_key = ViewKey(key.map_or(0, |((cfg, _), of)| {
        let rate = of.setup.acq().derive().rate_milli_sps() as u32;
        res.view.drawn_key(&cfg) ^ rate
    }));
}
