//! The Done step of `TakeRunner::poll`: outcome, latest results, the FFT view trace, Hold and the
//! frame upload.

use super::*;
use scope_core::channel::ChannelId;
use scope_core::measure::{StatsRaw, Update};

/// The Done step of `TakeRunner::poll`: the run's outcome, measurements and FFT view trace, then
/// the span frame upload. Own frame: the Setup / LatestMeas / Spectrum copies stay out of poll's;
/// once per run.
#[inline(never)]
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
        publish_meas(res, &mut bufs.meas, run, ms);
        if let Some(f) = res.fft.as_mut() {
            f.done = true;
            if let Some(cfg) = f.view.filter(|_| f.kept) {
                // FFT pacing: the kept FFT trace replaces this run's CH2 spans again (no trace
                // update)
                f.view_marker = res.view.draw(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, s);
            } else if let Some(cfg) = f.view {
                // FFT view: trace state update (a trace-settings change restarts it), then the
                // composite's CH2 spans = the FFT trace (the FFT notes: FFT on replaces the CH2
                // trace).
                res.view.update(&mut bufs.view_trace, &cfg, f);
                bufs.hold.new_spectrum();
                f.view_marker = res.view.draw(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, s);
            }
        }
        // The Hold mode over the displayed spans (lane 1 as drawn: CH2, Math or the FFT trace)
        hold_frame(bufs, run, res, rec, ms);
        // the frame is final (lane 1 = the FFT trace when the view is on): upload it
        bufs.frame.finished(!s.xy);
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
/// no lane (a run without thinning measures every lane it measures at all).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
fn publish_meas(res: &mut Results, states: &mut [MeasState; 2], run: &Run, ms: u32) {
    let Run { plan, setup, gen, run_means, .. } = run;
    let same = res.latest_meas.as_ref().is_some_and(|l| l.setup == *setup && l.gen == *gen);
    let latest = latest_or_empty(&mut res.latest_meas, setup, *gen);
    let before = if same { mean_and_variance(latest.math.run.levels) } else { None };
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
    }
    for state in states {
        *state = MeasState::Idle;
    }
    let math_source = plan.measures_math();
    let of_source =
        if math_source { plan.measure_renews(Lane::Math.slot() as u8) } else { renewed || !kept };
    if of_source {
        res.meas_seq = res.meas_seq.wrapping_add(1);
    }
    (latest.setup, latest.gen) = (*setup, *gen);
    (latest.seq, latest.math_source) = (res.meas_seq, math_source);
    // The three results are of one signal: of one record (Math and CH1 in one run), or of the turns
    // beside an FFT take. There Math is measured only as the oldest due result
    // (scope_core::take::renew_slot), so both channels took their turns since the Math result
    // `before`, and the signal stood still if Math still gives the same.
    let one_signal = of_source
        && (plan.measured(Lane::Ch1)
            || plan.pairs_math()
                && still_the_same(before, mean_and_variance(latest.math.run.levels)));
    let shown = latest.math.power.filter(|_| same);
    latest.math.power =
        measured_power(latest).and_then(|p| if one_signal { Some(p) } else { shown });
}

/// The power values of the results as they stand; None = Math or a channel is not measured,
/// clipped, or has no full period.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
fn measured_power(l: &LatestMeas) -> Option<Power> {
    let (mean, _) = mean_and_variance(l.math.run.levels)?;
    let mut rms = [0; 2];
    for ch in ChannelId::BOTH {
        let t = &l.ch[ch.index()];
        let u = Update::of(t.levels, t.timing, t.run_mean, StatsRaw::default())?;
        rms[ch.index()] = u.power_rms(&l.setup, ch)?;
    }
    Some(Power { rms, mean, seq: l.seq })
}

/// Mean (milli-codes) and variance (code squared) of the Math stream; None = clipped or no result.
fn mean_and_variance(math: Option<SignalLevels>) -> Option<(i32, u32)> {
    math.filter(|l| !l.clipped()).map(|l| (l.mean_milli(0), l.variance()))
}

/// Two results of the Math stream agree: the means within 1/8 or 1 code, and the variances (the AC
/// part, which does not depend on the phase between the channels: the mean of their product is near
/// 0 at a quarter period) within 1/4 (1/8 of the RMS) or 1 code squared.
fn still_the_same(before: Option<(i32, u32)>, after: Option<(i32, u32)>) -> bool {
    let (Some((mean_b, var_b)), Some((mean, var))) = (before, after) else { return false };
    mean_b.abs_diff(mean) <= (mean.unsigned_abs() / 8).max(1000)
        && var_b.abs_diff(var) <= (var / 4).max(1)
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
    if bufs.hold.mode() == HoldMode::Normal {
        return;
    }
    // The record generation was held at a run's first take (`capture_run_means`; it stays held
    // until the generation changes)
    let gen_held = matches!(res.held_run_means, Some((g, _)) if g == *gen);
    let single = scope_core::setup::fed_once(s, gen_held);
    let stepped = scope_core::setup::stepped(s, gen_held);
    let feed = hold::Feed {
        setup: s,
        gen: *gen,
        stopped: rec.stopped,
        single,
        stepped,
        ms,
        lane1: owner,
        fft: view.map_or(0, |v| res.view.drawn_key(v)),
    };
    bufs.hold.apply(bufs.frame.cur_mut(), feed);
}

/// The finished run's FFT summary into `latest_fft`; a run without a finished spectrum (FFT off,
/// RAW) clears it.
#[inline(never)]
pub(super) fn publish_latest_fft(res: &Results, bufs: &mut TakeRunBufs) {
    bufs.latest_fft = res.fft.as_ref().and_then(FftState::summary);
}
