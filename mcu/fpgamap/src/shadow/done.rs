//! The Done step of `Shadow::poll`: outcome, latest results, the FFT view trace, Hold and the frame upload.

use super::*;

/// The Done step of `Shadow::poll`: the run's outcome, measurements and FFT view trace, then the span frame upload.
/// Own frame: the Setup / LatestMeas / Spectrum copies stay out of poll's; once per run.
#[inline(never)]
pub(super) fn poll_done(outcome: &mut Outcome, plan: &Plan, s: &Setup, win: &Window, gen: u32, deferred: bool, res: &mut Results,
             bufs: &mut ShadowBufs, at: (RecordView, u32)) {
    // compute overlap: a deferred take that never left FftWait (FFT skipped, or the run failed before its FFT pops)
    // has no FFT_NEXT: that slot is still the pending FFT of the run before (untouched, its compute goes on)
    let deferred = deferred && res.fft_wait.take().is_none();
    if plan.fft_skipped() && *outcome == Outcome::Running {
        // Fewer than N written samples: no FFT of this run (the slot of this run, not a kept result)
        if deferred {
            res.fft_next = None;
        } else {
            res.fft = None;
        }
    }
    if deferred && *outcome == Outcome::Running {
        // its pops are complete (not failed / aborted), compute_step may run it now: Loaded here unless the replay
        // of its input codes loaded it already (`load_next`; its early compute steps stay done)
        load_next(res);
    } else if deferred {
        // a failed carrier leaves no FFT: also not one loaded early at its replay's end (it never published:
        // `Shadow::compute_pending` holds the last step back until this Done)
        res.fft_next = None;
    }
    if *outcome == Outcome::Running {
        *outcome = Outcome::Spans { setup: *s, win: *win, gen };
        // the sequence number counts renewed measure values: a carry-only publish keeps it (no new measurement for
        // autoset / self-cal, fw pass_measure_update; a size-free flag: LatestMeas gets no field, AcqState bound)
        if carry_kept(res, plan, s, at.1) {
            res.meas_seq = res.meas_seq.wrapping_add(1);
        }
        let latest = res.latest_meas.insert(LatestMeas { setup: *s, gen, seq: res.meas_seq, ch: res.meas_out });
        if plan.measures_math() {
            // the FPGA running means are those of the channels, not of the Math stream: no mean bound (HYPOTHESIS: the
            // bound only corrects a sample-clock alias of a periodic input; the take mean of the math stream is exact).
            // Edited in place: a copy of `meas_out` here put poll_done at 1636 B (> 1 KB frame limit).
            for m in latest.ch.iter_mut() { m.run_mean = None; }
            latest.ch[0].math = true;
        }
        if let Some(f) = res.fft.as_mut() {
            f.done = true;
            if let Some(cfg) = f.view.filter(|_| f.kept) {
                // FFT pacing: the kept FFT trace replaces this run's CH2 spans again (no trace update)
                f.view_marker = draw_view(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, res.fft_view.as_ref(), s);
            } else if let Some(cfg) = f.view {
                // FFT view: trace state update (a trace-settings change restarts it), then the composite's
                // CH2 spans = the FFT trace (docs/45 §2 'Display': FFT on replaces the CH2 trace).
                update_view_trace(&mut bufs.view_trace, &mut res.view_last, &mut res.view_restart, &mut res.fft_view, &cfg, f);
                f.view_marker = draw_view(&bufs.view_trace, bufs.frame.cur_mut(), &cfg, res.fft_view.as_ref(), s);
            }
        }
        // The Hold mode over the displayed spans (lane 1 as drawn: CH2, Math or the FFT trace)
        let owner = LaneOwner::of(res.fft_view.is_some_and(|f| f.on), res.math.op);
        // The record generation was held at a run's first take (`capture_run_means`; it stays held until the
        // generation changes)
        let gen_held = matches!(res.held_run_means, Some((g, _)) if g == gen);
        let both = res.fft_view.is_some_and(|f| f.on && f.source.is_both());
        hold_frame(bufs, s, gen, at.0, at.1, owner, gen_held, both);
        // the frame is final (lane 1 = the FFT trace when the view is on): upload it
        bufs.frame.finished(!s.xy);
        publish_latest_fft(res, bufs);
    }
}

/// FFT-run measure thinning (FFT16-RATE D9: 8K too) (take::Config::meas_age, FFT16-RATE D4), before the publish of `meas_out`: a lane slot the
/// run measured is renewed at `ms`; a slot it skipped (`Plan::measure_kept`) carries its published values (same setup
/// and measure source as `latest_meas`, as `Results::meas_age` judged at the start), else it stays empty and unrenewed.
/// Returns whether the publish is a new measurement (`LatestMeas::seq` counts it): false only for a thinned run that measured no lane (a carry-only publish; a run
/// without thinning measures every lane it measures at all, so it is true).
/// Own frame: the MeasShadow copies stay out of poll_done's.
#[inline(never)]
pub(super) fn carry_kept(res: &mut Results, plan: &Plan, s: &Setup, ms: u32) -> bool {
    let (mut renewed, mut kept) = (false, false);
    let same = res.latest_meas.as_ref().is_some_and(|l| l.setup == *s && l.ch[0].math == plan.measures_math());
    for slot in 0..2u8 {
        let i = slot as usize;
        kept |= plan.measure_kept(slot);
        if plan.measure_renews(slot) {
            renewed = true;
            res.meas_renewed[i] = ms;
        } else if let Some(l) = res.latest_meas.as_ref().filter(|_| same && plan.measure_kept(slot)) {
            res.meas_out[i] = l.ch[i];
        } else {
            res.meas_renewed[i] = NO_RENEW;
        }
    }
    renewed || !kept
}

/// The hold mode over the finished frame `cur` (edited in place: a frame copy here breaks the 1 KB frame
/// limit). XY draws no spans: no hold. Own frame: keeps poll_done's frame small.
#[inline(never)]
pub(super) fn hold_frame(bufs: &mut ShadowBufs, s: &Setup, gen: u32, rec: RecordView, ms: u32, owner: LaneOwner, gen_held: bool, both: bool) {
    if s.xy {
        return;
    }
    // A CH1+CH2 FFT view takes both lanes: no hold over it (the menu refuses Hold then); the held state restarts, so
    // leaving the view returns lane 0 to the CH1 time trace at the next finished run
    if both {
        bufs.hold.reset();
        return;
    }
    //  (caps span3): Math and Trend own span lane 2, lane 1 shows CH2 (or the FFT view): the hold works on
    // lanes 0 / 1 with lane 1's owner CH2; the lane-2 trace is drawn live (no held copy of lane 2: RAM)
    let span3 = bufs.frame.span3();
    let owner = if span3 && owner == LaneOwner::Math { LaneOwner::Ch2 } else { owner };
    let lane1_free = owner == LaneOwner::Ch2;
    // Trend owns lane 1 (the menu keeps it exclusive with Math / the FFT view; `lane1_free` = neither is on, so a
    // console FFT view or Math still wins over Trend): the trace is drawn from the raw ring over CH2's spans, before the hold
    if lane1_free && bufs.hold.trend_owner() {
        if span3 {
            // The Trend ring stays in the hold's lane-1 half (lane 1 = CH2 then goes unheld, as today)
            bufs.hold.draw_trend(bufs.frame.lane2_mut());
        } else {
            let [_, lane1] = bufs.frame.cur_mut();
            bufs.hold.draw_trend(lane1);
        }
    }
    if bufs.hold.mode() == HoldMode::Normal {
        return;
    }
    // Lane 1's owner as drawn (Mask tests it only for CH2 / Math)
    let lane1 = if lane1_free && !span3 && bufs.hold.trend_owner() { LaneOwner::Trend } else { owner };
    let single = crate::start::fed_once(s, gen_held);
    let stepped = crate::start::stepped(s, gen_held);
    let feed = hold::Feed { key: hold::setup_key(s), gen, stopped: rec.stopped, single, stepped, ms, lane1 };
    bufs.hold.apply(bufs.frame.cur_mut(), feed);
}

/// The finished run's FFT summary into `latest_fft`; a run without a finished spectrum (FFT off, RAW) clears it.
/// Own frame: the Spectrum copy (640 B) stays out of poll_done's.
#[inline(never)]
pub(super) fn publish_latest_fft(res: &Results, bufs: &mut ShadowBufs) {
    let Some(f) = res.fft.as_ref().filter(|f| f.done && !f.raw) else {
        bufs.latest_fft = None;
        return;
    };
    let sp = f.run.spectrum();
    bufs.latest_fft = Some(LatestFft {
        gen: f.gen, kept: f.kept, take: f.take, window: f.window, peak_bin: sp.peak_bin, peak_code: sp.peak_code,
        view: f.view.map(|c| (c, f.view_marker)),
    });
}
