//! Main-loop pass of the shadow owner: plan steps within the pass budget, the span upload, the shadow loop.
use crate::{acquire, dma, shadow};
use fpgamap::shadow::{DEFER_TAG, SPAN_UPLOAD_TAG};
use crate::pass::acq::{loop_fft_switch, loop_fft_take};
use crate::pass::state::{AcqState, DiagState};


/// The shadow part of the USB service pass: plan steps within the pass budget, the span upload, the shadow loop's
/// run count and next start. Own frame.
#[inline(never)]
/// `page_sweep` (ui::sweep::Sweep::page_sweep): a page change's redraw is waiting or running; this
/// pass is the sweep's alone (no plan step, no span upload, no run start), so the sweep gets its full SWEEP_BUDGET_US
/// instead of the ~1 ms the 3 ms of shadow steps left of PASS_TARGET_US. The acquisition pauses for the redraw
/// (one or two sweeps, ~30 ms); a failed band push ends the pause (Sweep::step).
#[cfg_attr(target_os = "none", optimize(speed))] // FB2-FW-OPTZ: per-step shadow loop, hot (fw crate at "z")
pub(crate) fn pass_shadow(clock: crate::clock::Clock, fpga: &mut impl fpgamap::Bus, dma: &mut dma::Dma, acq: &mut AcqState, diag: &mut DiagState, ms: u32,
                          page_sweep: bool) {
    if page_sweep {
        // LOOP? / SWEEP? latch this pass's shadow time (pass_power): none
        diag.pass_sh_us = 0;
        return;
    }
    // several plan steps per pass (one step per pass = ~18 Pop passes per run, RUN
    // 24-25 runs/s at 2-20 us/div): further steps while the shadow time of this pass < app::shadow_loop::PASS_BUDGET_US;
    // a Compute step (tag >= 10, up to a few ms) only as the first step of a pass, so a pass's shadow time
    // stays <= budget + the slowest non-compute step (p99 10 ms, ../docs/30-take-plan §3); loop-p99: a further step
    // only when its tag's mean cost fits app::shadow_loop::PASS_FIT_US (Timing steps are 512 pops: take::TIMING_CHUNK_POPS);
    // run-rate: the next run's Take chains into the pass that started it (pass_usb_loop_run).
    // deferred FFT compute: a deferred FFT compute step = the only step of its pass; every pass when no run is
    // active or the active run's FFT pops wait for it (compute overlap: the loop starts the next run over the pending
    // compute, that run's display / measure takes go on and its first FFT Pop step waits until the arena is free:
    // fpgamap::shadow FftWait; every run carries the take, FFT rate = run rate). Inside a stepping run: once per
    // DEFER_SPREAD_US of run-step time, or every pass when mode 1 / mode 2 and overdue
    let pass_t0 = clock.now_cycles();
    let defer_mode = acq.shadow_defer;
    // NB fft the loop's FFT take this pass (its mode's, else an on FFT view's) paces the runs
    let (loop_fft_was_on, loop_fft_on) = loop_fft_switch(&mut acq.loop_fft_take_on, acq.shadow_loop.mode, acq.app.acq_setup().as_ref(), acq.shadow.fft_view_cfg());
    let defer_first = acq.shadow_loop.begin(loop_fft_was_on, loop_fft_on, defer_mode, acq.shadow.compute_pending(),
                                            acq.shadow.active() && !acq.shadow.fft_pop_waits(), diag.defer_run_us, acq.defer_spread_us);
    let mut tag = if defer_first { DEFER_TAG } else { acq.shadow.step_tag() };
    let mut defer_n = 0u8;
    let mut compute_n = 0u8;
    loop {
        let t0 = clock.now_cycles();
        let advanced = if tag == DEFER_TAG {
            acq.shadow.compute_step(acq.app.acq_setup().as_ref());
            false
        } else {
            acq.shadow.poll(&mut shadow::FifoIo { fpga, dma: &mut *dma }, acq.app.acq_setup().as_ref(), ms, acq.acquire.engine.record(), &mut *acq.decode)
        };
        let step_us = clock.us_since(t0);
        diag.steps.record(tag, step_us);
        diag.defer_run_us = if tag == DEFER_TAG { 0 } else { diag.defer_run_us.saturating_add(step_us) };
        diag.pass_sh_us = clock.us_since(pass_t0);
        // FFT16-RATE D5: a deferred compute step chains one further deferred compute step when the pass fits
        if tag == DEFER_TAG {
            defer_n += 1;
            if app::shadow_loop::defer_again(acq.shadow.compute_pending(), tag, defer_n, diag.pass_sh_us,
                                             app::shadow_loop::PASS_BUDGET_US, diag.steps.mean_us(DEFER_TAG)) {
                continue;
            }
        }
        // FFTRATE-CHAIN: a plan compute step chains one further plan compute step when the pass fits
        // (app::shadow_loop::compute_again; console SHADOW CHAIN 0 = one per pass)
        if app::shadow_loop::is_plan_compute(tag) {
            compute_n += 1;
        }
        let next = acq.shadow.step_tag();
        let est = diag.steps.mean_us(next);
        if !app::shadow_loop::step_again(advanced, next, diag.pass_sh_us, app::shadow_loop::PASS_BUDGET_US, est)
            && !app::shadow_loop::compute_again(acq.compute_chain, advanced, tag, next, compute_n, diag.pass_sh_us,
                                                app::shadow_loop::PASS_BUDGET_US, est) {
            break;
        }
        tag = next;
    }
    // compute overlap: the run waits for READY and the pass is short: a pending deferred compute step now, not in a
    // pass of its own (app::shadow_loop::compute_in_wait)
    if app::shadow_loop::compute_in_wait(acq.shadow.compute_pending(), acq.shadow.ready_wait(), tag, diag.pass_sh_us) {
        let t0 = clock.now_cycles();
        acq.shadow.compute_step(acq.app.acq_setup().as_ref());
        diag.steps.record(DEFER_TAG, clock.us_since(t0));
        diag.defer_run_us = 0;
        diag.pass_sh_us = clock.us_since(pass_t0);
    }
    // Interface v3 renders no trace; the compositor shows the spans the MCU uploads
    // (shadow::Shadow::upload_spans -> fpgamap::spans::FrameUpload). A finished frame goes up before the next
    // start fills the other span buffer (loop and console SHADOW runs alike); while a swap is pending it is dropped only
    // when a newer frame finishes first; otherwise retried each pass (no wait). Drops are counted where they
    // happen: here (no acquisition setup) and at `finished`. Timed as step tag 19.
    let up_t0 = clock.now_cycles();
    let up = acq.shadow.upload_spans(&mut *fpga, acq.app.acq_setup().is_some());
    acq.shadow_loop.uploaded(up.uploaded, acq.shadow.take_span_drops());
    if up.ran {
        diag.steps.record(SPAN_UPLOAD_TAG, clock.us_since(up_t0));
        diag.pass_sh_us = clock.us_since(pass_t0);
    }
    pass_usb_loop_run(fpga, dma, acq, diag, tag, defer_mode, ms, clock, pass_t0);
}

/// The decode job's key now, or why there is none (the conditions live in `decode_job::want`, shared
/// with `DECODE?`). The held check reads the bus only when every earlier condition holds.
/// With Measure > Decode List on, a held key becomes the event list's whole-record key of the record's written part
/// (decode_job::Key::listing_part; start::Partial::samples: a cut deep record or an unstopped roll record holds stale
/// samples outside it, read as fpgamap start's display take does).
pub(crate) fn decode_want(fpga: &mut impl fpgamap::Bus, acq: &AcqState) -> Result<fpgamap::decode_job::Key, fpgamap::decode_job::Idle> {
    let setup = acq.app.acq_setup();
    let rec = acq.acquire.engine.record();
    let key = fpgamap::decode_job::want(acq.app.settings().decode(), acq.loop_hold.held(), setup.as_ref(), &rec,
                                        |setup| acq.acquire.engine.held(&mut *fpga, setup))?;
    match setup {
        Some(s) if acq.app.settings().decode_list() && !key.live => {
            let a = s.acq();
            let part = if s.roll() && rec.stopped { fpgamap::take::Partial::Whole } else { fpgamap::take::read_part(fpga, &a, s.roll()) };
            Ok(key.listing_part(a.depth, part.samples(&a)))
        }
        _ => Ok(key),
    }
}

/// The shadow loop after the plan steps: count the run that just ended, start the next one (app::shadow_loop::LoopRunner
/// decides, this maps its action to the shadow calls). Own frame.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn pass_usb_loop_run(fpga: &mut impl fpgamap::Bus, dma: &mut dma::Dma, acq: &mut AcqState, diag: &mut DiagState, tag: u8, defer_mode: u8, ms: u32,
                     clock: crate::clock::Clock, pass_t0: u32) {
    // count the run that just ended, start the next one (RUN or held; a host read-out first).
    // Runs also during self-cal and autoset: their passes read the measurements of these runs (a pass's
    // restart fails the run in flight, `same`); PHASE SCAN, RELOAD and the Self-cal Done rescan do not wait
    // for the run: past their gate (scan_gate) they abort it first (scan_preempt: no failed count, no
    // LOOP_RETRY_MS delay), and PHASE SCAN / RELOAD then run inside their command handler, so no pass
    // (and no run) happens during the scan. A pending Save -> Reference takes the finished run's spans first (8.x-REF).
    // The decode job's key (RUN and held alike; the reason for none goes to the bus row); its reads ride
    // on the loop's runs (no own take, no claim): held runs read until the job is Done, RUN runs paced (decode_job)
    let want = decode_want(fpga, acq);
    acq.decode.note_idle(want.err());
    let action = acq.shadow_loop.tick(app::shadow_loop::LoopInputs {
        ms,
        stepped: tag != 0 && tag != DEFER_TAG,
        active: acq.shadow.active(),
        end: app::shadow_loop::RunEnd::of(&acq.shadow.outcome),
        fft_take_on: acq.loop_fft_take_on,
        compute_pending: acq.shadow.compute_pending(),
        held: acq.loop_hold.held(),
        // Only while a console SHADOW result is kept (the held check reads the bus only for a failed / waiting one)
        console_kept: acq.shadow_loop.console
            && acq.shadow.result_current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record(),
                                         || acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut *fpga, s))),
    });
    if let app::shadow_loop::LoopAction::Start { may_keep } = action {
        loop_start(fpga, dma, acq, diag, defer_mode, ms, clock, pass_t0, may_keep, want);
    }
}

/// The start of the next shadow run (`pass_usb_loop_run` got a Start action): set the run's views, start it, chain its
/// first take. Not named pass_*: cold (mcu/fw/memory.x, once per run start), CHECK 6 of toolchain/check/mcu_arch.sh keeps
/// every main-loop pass_* hot. Own frame.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(size))] // FS2-FWS: cold, fw crate at "s" (the hot path keeps s)
fn loop_start(fpga: &mut impl fpgamap::Bus, dma: &mut dma::Dma, acq: &mut AcqState, diag: &mut DiagState, defer_mode: u8, ms: u32,
              clock: crate::clock::Clock, pass_t0: u32, may_keep: bool, want: Result<fpgamap::decode_job::Key, fpgamap::decode_job::Idle>) {
    if crate::readout::get().refusing(fpgamap::readout::Holder::ShadowLoop).is_none() {
        // FFT pacing: the FFT take on every run (FFT rate = run rate; over a pending deferred compute the run's
        // FFT pops wait for it: fpgamap::shadow FftWait); a run with the decode read keeps the last result when
        // `start` can (same setup / take / window / view), else it carries the take too
        // the Math trace (CH menu page 2) owns span lane 1 of this run when on
        let u = acq.app.settings();
        acq.shadow.set_math(u.math_packed(), [u.probe_factor(0), u.probe_factor(1)], u.measure_math());
        // The HOR page 2 Hold mode of this run's finished frame (a change resets the held state)
        acq.shadow.set_hold(u.hold());
        // Acquisition ETS (fpgamap hold_ets.rs): the bins live in the hold buffer (Hold is Normal then)
        acq.shadow.set_ets(u.ets());
        // Trend owns span lane 1 (Measure > Auto > Trend; a switch resets lane 1's half of the hold buffer)
        acq.shadow.set_trend(u.trend());
        // Gain / Phase / Delay and the Bode sweep: the measure reads bin the generator tone (fpgamap::tone)
        acq.shadow.set_tone(acq.app.tone_uhz());
        // The run carries the job's decode read (run_take: held until Done, RUN paced; dropped on
        // an FFT run by start)
        let decode = acq.decode.run_take(want.ok(), ms);
        let started = acq.shadow.start(&mut *fpga, acq.app.acq_setup().as_ref(), true, ms, loop_fft_take(acq.shadow_loop.mode, acq.app.acq_setup().as_ref(), acq.shadow.fft_view_cfg()), app::shadow_loop::may_keep(may_keep, decode.is_some()), defer_mode != 0, acq.acquire.engine.record(), fpgamap::readout::Holder::ShadowLoop, decode);
        // a frame still owed stays owed across this start (ping-pong spans); drops are counted at `finished`
        acq.shadow_loop.uploaded(false, acq.shadow.take_span_drops());
        acq.shadow_loop.started(ms, started);
        // run-rate: the new run's CMD_TAKE in this pass when it fits (app::shadow_loop::take_at_start). A run-mode
        // take answers the first record DONE after it (fpga readout.py cmd_take mark), so a take one pass later
        // (~0.5 ms of non-shadow work) can miss a record and wait a whole record period.
        let next = acq.shadow.step_tag();
        diag.pass_sh_us = clock.us_since(pass_t0);
        if app::shadow_loop::take_at_start(started.is_ok(), next, diag.pass_sh_us, app::shadow_loop::PASS_BUDGET_US, diag.steps.mean_us(next)) {
            let t0 = clock.now_cycles();
            acq.shadow.poll(&mut shadow::FifoIo { fpga: &mut *fpga, dma: &mut *dma }, acq.app.acq_setup().as_ref(), ms, acq.acquire.engine.record(), &mut *acq.decode);
            diag.steps.record(next, clock.us_since(t0));
            diag.pass_sh_us = clock.us_since(pass_t0);
        }
    }
}

/// The scan entry gate (app::scangate::scan_gate, row) with the fw state of PHASE SCAN, RELOAD and the Self-cal Done
/// restart. held = RUN/STOP stopped or a finished Single (RecordView::held counts the Single). On Go the entry preempts
/// the shadow run (`scan_preempt`).
#[inline(never)]
pub(crate) fn scan_gate_now(
    entry: app::scangate::ScanEntry,
    acq_setup: &Option<fpgamap::start::Setup>,
    rec: acquire::RecordView,
    fpga: &mut impl fpgamap::Bus,
) -> app::scangate::ScanGate {
    let held = rec.stopped || acq_setup.as_ref().is_some_and(|s| fpgamap::start::held(&rec, s, fpga.read_row(fpgamap::regs::STATUS)));
    app::scangate::scan_gate(entry, {
        // the Scan row of the read-out table (fpgamap::readout): refused by the screen wait, the CSV save, the screenshot
        let ro = crate::readout::get();
        let blocked = |h| ro.blocked_by(fpgamap::readout::Holder::Scan, h);
        app::scangate::ScanBusy { screen_wait: blocked(fpgamap::readout::Holder::Screen), csv: blocked(fpgamap::readout::Holder::Csv), shot: blocked(fpgamap::readout::Holder::Shot), held }
    })
}

/// A scan entry that passed the gate ends the shadow run in flight (as a host read-out would): the run is not counted
/// failed and the loop restarts without the LOOP_RETRY_MS delay.
#[inline(never)]
pub(crate) fn scan_preempt(fpga: &mut impl fpgamap::Bus, shadow: &mut shadow::Shadow, shadow_loop: &mut app::shadow_loop::LoopRunner, acq_setup: &Option<fpgamap::start::Setup>) {
    shadow.abort(fpga, acq_setup.as_ref());
    shadow_loop.preempted();
}
