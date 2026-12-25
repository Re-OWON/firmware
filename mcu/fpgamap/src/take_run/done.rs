//! The Done step of `TakeRunner::poll`: outcome, latest results, the FFT view trace, Hold and the
//! frame upload.

use super::*;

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
    // compute overlap: a deferred take that never left FftWait (FFT skipped, or the run failed before its FFT pops)
    // has no FFT_NEXT: that slot is still the pending FFT of the run before (untouched, its compute goes on)
    let next_is_own = res.end_wait(run.deferred);
    if plan.fft_skipped() && *outcome == Outcome::Running {
        // Fewer than N written samples: no FFT of this run (the slot of this run, not a kept result)
        if next_is_own {
            res.fft_next = None;
        } else {
            res.fft = None;
        }
    }
    if next_is_own && *outcome == Outcome::Running {
        // its pops are complete (not failed / aborted), compute_step may run it now: Loaded here unless the replay
        // of its input codes loaded it already (`load_next`; its early compute steps stay done)
        res.load_next();
    } else if next_is_own {
        // a failed carrier leaves no FFT: also not one loaded early at its replay's end (it never published:
        // `TakeRunner::compute_pending` holds the last step back until this Done)
        res.fft_next = None;
    }
    if *outcome == Outcome::Running {
        *outcome = Outcome::Spans { setup: *s, win: *win, gen };
        // the sequence number counts renewed measure values: a carry-only publish keeps it (no new measurement for
        // autoset / self-cal, fw pass_measure_update; a size-free flag: LatestMeas gets no field, AcqState bound)
        if carry_kept(res, plan, s, gen, ms) {
            res.meas_seq = res.meas_seq.wrapping_add(1);
        }
        // Math has no `run_mean`: the FPGA running means are those of the channels, so its mean has
        // no bound.
        // HYPOTHESIS: the bound only fixes a clock alias; a Math mean off the take mean shows it
        //     wrong.
        res.latest_meas = Some(LatestMeas {
            setup: *s,
            gen,
            seq: res.meas_seq,
            ch: [res.meas_out[0], res.meas_out[1]],
            math: res.meas_out[Lane::Math.slot()],
            math_source: plan.measures_math(),
        });
        if let Some(f) = res.fft.as_mut() {
            f.done = true;
            if let Some(cfg) = f.view.filter(|_| f.kept) {
                // FFT pacing: the kept FFT trace replaces this run's CH2 spans again (no trace update)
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

/// Measure thinning (scope_core::take::Config::meas_age), before the publish of `meas_out`: a lane
/// slot the run measured is renewed at `ms`; a slot it skipped (`Plan::measure_kept`) carries its
/// published values (same setup and record generation as `latest_meas`, as `Results::meas_age`
/// judged at the start), else it stays empty and unrenewed. Returns whether the publish is a new
/// measurement of the measure source (`LatestMeas::seq` counts it). Math source: the run measured
/// the Math stream; the channels beside it never count. Channel source: false only for a thinned
/// run that measured no lane (a carry-only publish; a run without thinning measures every lane it
/// measures at all, so it is true). Own frame: the RunMeas copies stay out of poll_done's.
#[inline(never)]
pub(super) fn carry_kept(res: &mut Results, plan: &Plan, s: &Setup, gen: u32, ms: u32) -> bool {
    let (mut renewed, mut kept) = (false, false);
    let same = res.latest_meas.as_ref().is_some_and(|l| l.setup == *s && l.gen == gen);
    for lane in [Lane::Ch1, Lane::Ch2, Lane::Math] {
        let i = lane.slot();
        let slot = i as u8;
        let carried = plan.measure_kept(slot);
        kept |= carried;
        if plan.measure_renews(slot) {
            renewed = true;
            res.meas_renewed[i] = RenewedAt::at(ms);
        } else if let Some(l) = res.latest_meas.as_ref().filter(|_| same && carried) {
            res.meas_out[i] = if lane == Lane::Math { l.math } else { l.ch[i] };
        } else {
            res.meas_renewed[i] = RenewedAt::NEVER;
        }
    }
    if plan.measures_math() {
        plan.measure_renews(Lane::Math.slot() as u8)
    } else {
        renewed || !kept
    }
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
    // A CH1+CH2 FFT view takes both lanes: no hold over it (the menu refuses Hold then); the held state restarts, so
    // leaving the view returns lane 0 to the CH1 time trace at the next finished run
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
    // The record generation was held at a run's first take (`capture_run_means`; it stays held until
    // the generation changes)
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

/// The finished run's FFT summary into `latest_fft`; a run without a finished spectrum (FFT off, RAW) clears it.
#[inline(never)]
pub(super) fn publish_latest_fft(res: &Results, bufs: &mut TakeRunBufs) {
    bufs.latest_fft = res.fft.as_ref().and_then(FftState::summary);
}
