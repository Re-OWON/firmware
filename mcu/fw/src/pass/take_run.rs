//! Main-loop pass of the take-run owner: plan steps within the pass budget, the span upload, the
//! take loop.
use crate::pass::acq::loop_fft_take;
use crate::pass::state::{AcqState, DiagState};
use crate::{Fpga, Hw, clock, dma, take_run};
use app::take_loop::PASS_BUDGET_US;
use fpgamap::take_run::{RunReads, RunRecord, StepTag};
use scope_core::take::DeferMode;

/// What the take-run part of one pass works with.
struct TakeRunPass<'a> {
    clock: clock::Clock,
    fpga: &'a mut Fpga,
    dma: &'a mut dma::Dma,
    acq: &'a mut AcqState,
    diag: &'a mut DiagState,
    ms: u32,
    /// CPU cycles at the start of the take-run part (`DiagState::pass_sh_us` counts from it)
    start_cycles: u32,
    /// `Instrument::pair_asked`: a remote Gain / Phase / Delay query needs the tone bin
    pair_asked: bool,
}

impl TakeRunPass<'_> {
    /// The take-run time of this pass so far.
    #[inline]
    fn note_time(&mut self) {
        self.diag.pass_sh_us = self.clock.us_since(self.start_cycles);
    }

    /// Books the step of `tag` that began at `t0`, and the take-run time of the pass; the step's
    /// us.
    #[inline]
    fn step_done(&mut self, tag: StepTag, t0: u32) -> u32 {
        let us = self.clock.us_since(t0);
        self.diag.step_ran(tag, us);
        self.note_time();
        us
    }

    /// The current plan step of the run; true = the plan advanced.
    #[inline]
    fn poll(&mut self) -> bool {
        self.acq.take_run.poll(
            &mut take_run::FifoIo { fpga: &mut *self.fpga, dma: &mut *self.dma },
            self.acq.app.acq_setup().as_ref(),
            self.ms,
            self.acq.acquire.engine.record(),
            &mut *self.acq.decode,
        )
    }

    /// One plan step or deferred FFT compute step (`StepTag::Defer`) with its time booked: the step
    /// statistic, the run-step time since the last deferred step, the take-run time of the pass.
    #[inline]
    fn timed_step(&mut self, tag: StepTag) -> bool {
        let t0 = self.clock.now_cycles();
        let advanced = if tag == StepTag::Defer {
            self.acq.take_run.compute_step(self.acq.app.acq_setup().as_ref());
            false
        } else {
            self.poll()
        };
        let step_us = self.step_done(tag, t0);
        self.diag.defer_run_us =
            if tag == StepTag::Defer { 0 } else { self.diag.defer_run_us.saturating_add(step_us) };
        advanced
    }
}

/// The take-run part of the USB service pass: plan steps within the pass budget, the span upload,
/// the take loop's run count and next start. Own frame.
///
/// `page_sweep` (ui::sweep::Sweep::page_sweep): a page change's redraw is waiting or running; this
/// pass is the sweep's alone (no plan step, no span upload, no run start), so the sweep gets its
/// full SWEEP_BUDGET_US instead of what the take-run steps left of PASS_TARGET_US. The acquisition
/// pauses for the redraw (one or two sweeps); a failed band push ends the pause (Sweep::step).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // per-step take loop, hot (fw crate at "z")
pub(crate) fn pass_take_run(
    hw: &mut Hw,
    acq: &mut AcqState,
    diag: &mut DiagState,
    ms: u32,
    page_sweep: bool,
    pair_asked: bool,
) {
    if page_sweep {
        // LOOP? / SWEEP? latch this pass's take-run time (pass_power): none
        diag.pass_sh_us = 0;
        return;
    }
    let start_cycles = hw.clock.now_cycles();
    // an FFT take of the loop (its mode's, else an on FFT view's) paces the runs
    let fft_on = loop_fft_take(acq).is_some();
    let fft_was_on = core::mem::replace(&mut acq.loop_fft_take_on, fft_on);
    let tuning = acq.take_run_tuning();
    let defer_first = acq.take_loop.begin(app::take_loop::PassStart {
        fft_was_on,
        fft_on,
        mode: tuning.defer_mode,
        compute_pending: acq.take_run.compute_pending(),
        active: acq.take_run.active() && !acq.take_run.fft_pop_waits(),
        run_us: diag.defer_run_us,
        spread_us: tuning.defer_spread_us,
    });
    let Hw { clock, fpga, dma, .. } = hw;
    let mut p = TakeRunPass { clock: *clock, fpga, dma, acq, diag, ms, start_cycles, pair_asked };
    // the pass runs either deferred FFT compute steps or plan steps, never a plan step after a
    // deferred one; a deferred step behind plan steps only in a READY wait
    let last_tag = if defer_first {
        pass_deferred_steps(&mut p);
        StepTag::Defer
    } else {
        pass_plan_steps(&mut p, tuning.compute_chain)
    };
    // the run waits for READY and the pass is short: a pending deferred compute step runs now, not
    // in a pass of its own
    if app::take_loop::compute_in_wait(
        p.acq.take_run.compute_pending(),
        p.acq.take_run.ready_wait(),
        last_tag,
        p.diag.pass_sh_us,
    ) {
        p.timed_step(StepTag::Defer);
    }
    upload_spans(&mut p);
    pass_loop_tick(&mut p, !matches!(last_tag, StepTag::Idle | StepTag::Defer));
}

/// The deferred FFT compute steps of a pass: one, and a further one when the pass fits it
/// (`app::take_loop::defer_again`). They have the pass when no run is active, when the FFT pops of
/// the active run wait for the pending compute (its display and measure takes go on over it, its
/// first FFT Pop step waits until the arena is free), and inside a stepping run once per
/// `defer_spread_us` of run-step time or when the pacer waits for the next FFT
/// (`LoopRunner::begin`).
#[inline]
fn pass_deferred_steps(p: &mut TakeRunPass<'_>) {
    let mut ran = 0u8;
    loop {
        p.timed_step(StepTag::Defer);
        ran += 1;
        if !app::take_loop::defer_again(
            p.acq.take_run.compute_pending(),
            StepTag::Defer,
            ran,
            p.diag.pass_sh_us,
            PASS_BUDGET_US,
            p.diag.step_costs.est_us(StepTag::Defer),
        ) {
            return;
        }
    }
}

/// The plan steps of a pass: further ones while the take-run time stays below `PASS_BUDGET_US` and
/// the expected cost of the next step fits `PASS_FIT_US` (`app::take_loop::step_again`). A compute
/// step (up to a few ms) only starts a pass, `chain` = one further compute step may follow it
/// (`compute_again`): so the take-run time of a pass stays below the budget plus the slowest
/// step that is no compute step. Returns the tag of the last step (`Idle` = no run).
#[inline]
fn pass_plan_steps(p: &mut TakeRunPass<'_>, chain: bool) -> StepTag {
    let mut tag = p.acq.take_run.step_tag();
    let mut compute_ran = 0u8;
    loop {
        let advanced = p.timed_step(tag);
        if tag.is_plan_compute() {
            compute_ran += 1;
        }
        let next = p.acq.take_run.step_tag();
        let est = p.diag.step_costs.est_us(next);
        let pass_us = p.diag.pass_sh_us;
        let chained = app::take_loop::ComputeChain {
            on: chain,
            last_tag: tag,
            next_tag: next,
            ran: compute_ran,
        };
        if !app::take_loop::step_again(advanced, next, pass_us, PASS_BUDGET_US, est)
            && !app::take_loop::compute_again(chained, advanced, pass_us, PASS_BUDGET_US, est)
        {
            return tag;
        }
        tag = next;
    }
}

/// The span upload: the FPGA draws the trace from the spans the MCU uploads
/// (take_run::TakeRunner::upload_spans -> fpgamap::spans::FrameUpload). A finished frame goes up
/// before the next start fills the other span buffer (loop and console SHADOW runs alike); while a
/// swap is pending it is retried each pass (no wait) and dropped only when a newer frame finishes
/// first. Drops are counted where they happen: here (no acquisition setup) and at `finished`.
#[inline(always)] // per pass: part of pass_take_run (hot by its name)
fn upload_spans(p: &mut TakeRunPass<'_>) {
    let t0 = p.clock.now_cycles();
    let up = p.acq.take_run.upload_spans(&mut *p.fpga, p.acq.app.acq_setup().is_some());
    p.acq.take_loop.uploaded(up.uploaded, p.acq.take_run.take_span_drops());
    if up.ran {
        p.step_done(StepTag::SpanUpload, t0);
    }
}

/// The decode job's key now, or why there is none (the conditions live in `decode::job::want`,
/// shared with `DECODE?`). The held check reads the bus only when every earlier condition holds.
/// With Measure > Decode List on, a held key becomes the event list's whole-record key of the record's written part
/// (decode::job::Key::listing_part; start::Partial::samples: a cut deep record or an unstopped roll
/// record holds stale samples outside it, read as fpgamap start's display take does).
pub(crate) fn decode_want(
    fpga: &mut impl fpgamap::Bus,
    acq: &AcqState,
) -> Result<scope_core::decode::job::Key, scope_core::decode::job::Idle> {
    let setup = acq.app.acq_setup();
    let rec = acq.acquire.engine.record();
    let key = scope_core::decode::job::want(
        acq.app.settings().decode(),
        acq.loop_hold.held(),
        setup.as_ref(),
        &rec,
        |setup| acq.acquire.engine.held(&mut *fpga, setup),
    )?;
    match setup {
        Some(s) if acq.app.settings().decode_list() && !key.live => {
            let a = s.record_acq(rec.split);
            let part = if s.roll() && rec.stopped {
                scope_core::start::Partial::Whole
            } else {
                fpgamap::take::read_part(fpga, &a, s.roll())
            };
            let written = part.samples(&a);
            Ok(key.listing_part(a.depth, (written.lo, written.hi)))
        }
        _ => Ok(key),
    }
}

/// The take loop after the plan steps: count the run that just ended, start the next one
/// (app::take_loop::LoopRunner decides, this maps its action to the take-run calls). `stepped` = a
/// plan step ran in this pass. Own frame.
#[inline(never)]
fn pass_loop_tick(p: &mut TakeRunPass<'_>, stepped: bool) {
    // count the run that just ended, start the next one (RUN or held; a host read-out first).
    // Runs also during self-cal and autoset: their passes read the measurements of these runs (a pass's
    // restart fails the run in flight, `same`); PHASE SCAN, RELOAD and the Self-cal Done rescan do not wait
    // for the run: past their gate (scan_gate) they abort it first (scan_preempt: no failed count, no
    // LOOP_RETRY_MS delay), and PHASE SCAN / RELOAD then run inside their command handler, so no pass
    // (and no run) happens during the scan. A pending Save -> Reference takes the finished run's spans first (8.x-REF).
    // The decode job's key (RUN and held alike; the reason for none goes to the bus row); its reads ride
    // on the loop's runs (no own take, no claim): held runs read until the job is Done, RUN runs
    // paced (decode::job)
    let want = decode_want(p.fpga, p.acq);
    let acq = &mut *p.acq;
    acq.decode.note_idle(want.err());
    let action = acq.take_loop.tick(app::take_loop::LoopInputs {
        ms: p.ms,
        stepped,
        active: acq.take_run.active(),
        end: app::take_loop::RunEnd::of(acq.take_run.outcome()),
        fft_take_on: acq.loop_fft_take_on,
        held: acq.loop_hold.held(),
        // Only while a console SHADOW result is kept (the held check reads the bus only for a failed / waiting one)
        #[cfg(feature = "debug-cmds")]
        console_kept: acq.take_loop.console_holds()
            && acq.take_run.result_current(
                acq.app.acq_setup().as_ref(),
                acq.acquire.engine.record(),
                || {
                    acq.app
                        .acq_setup()
                        .as_ref()
                        .is_some_and(|s| acq.acquire.engine.held(&mut *p.fpga, s))
                },
            ),
    });
    if action == app::take_loop::LoopAction::Start {
        loop_start(p, want);
    }
}

/// The start of the next take run (`pass_loop_tick` got a Start action): set the run's views,
/// start it, chain its first take. Not named pass_*: once per run start, with its own row in
/// mcu/fw/memory.x. Own frame.
#[inline(never)]
fn loop_start(
    p: &mut TakeRunPass<'_>,
    want: Result<scope_core::decode::job::Key, scope_core::decode::job::Idle>,
) {
    if p.acq.acquire.readout().refusing(scope_core::readout::Holder::TakeLoop).is_some() {
        return;
    }
    let acq = &mut *p.acq;
    // FFT pacing: the FFT take on every run (FFT rate = run rate; over a pending deferred compute the run's
    // FFT pops wait for it: fpgamap::take_run FftWait); a run with the decode read keeps the last
    // result when `start` can (same setup / take / window / view), else it carries the take too
    // the Math trace (CH menu page 2) is on span lane 2 of this run when on
    let u = acq.app.settings();
    let math = scope_core::chan_math::OpChoice::of(u.math_packed());
    acq.take_run.set_math(math, [u.probe(0).factor(), u.probe(1).factor()], u.measure_math());
    // The HOR page 2 Hold mode of this run's finished frame (a change resets the held state)
    acq.take_run.set_hold(scope_core::hold::HoldMode::of(u.hold()));
    // Acquisition ETS (fpgamap hold_ets.rs): the bins live in the hold buffer (Hold is Normal then)
    acq.take_run.set_ets(u.ets());
    // Trend draws on span lane 2 (Measure > Auto > Trend); a switch resets lane 1's half of the
    // hold buffer
    acq.take_run.set_trend(u.trend());
    // Gain / Phase / Delay and the Bode sweep: the measure reads bin the generator tone
    // (scope_core::tone)
    acq.take_run.set_tone(acq.app.tone_uhz(p.pair_asked));
    // The run carries the job's decode read (run_take: held until Done, RUN paced; dropped on
    // an FFT run by start)
    let decode = acq.decode.run_take(want.ok(), p.ms);
    let started = acq.take_run.start(
        &mut *p.fpga,
        RunRecord {
            setup: acq.app.acq_setup().as_ref(),
            held: true,
            view: acq.acquire.engine.record(),
        },
        RunReads {
            fft: loop_fft_take(acq),
            // The FFT take goes on every run and `start` drops the decode read of a run that carries
            // it: only a run that may keep the last FFT result gets its decode read done
            may_keep: decode.is_some(),
            defer: acq.take_run_tuning().defer_mode != DeferMode::Off,
            decode,
        },
        p.ms,
        scope_core::readout::Holder::TakeLoop,
    );
    // a frame still owed stays owed across this start (ping-pong spans); drops are counted at `finished`
    acq.take_loop.uploaded(false, acq.take_run.take_span_drops());
    acq.take_loop.started(p.ms, started);
    // the new run's CMD_TAKE in this pass when it fits (app::take_loop::take_at_start). A run-mode
    // take answers the first record DONE after it (the readout block marks the slot), so a take one
    // pass later can miss a record and wait a whole record period.
    let next = acq.take_run.step_tag();
    p.note_time();
    if app::take_loop::take_at_start(
        started.is_ok(),
        next,
        p.diag.pass_sh_us,
        PASS_BUDGET_US,
        p.diag.step_costs.est_us(next),
    ) {
        let t0 = p.clock.now_cycles();
        p.poll();
        p.step_done(next, t0);
    }
}

/// The scan entry gate (`app::scangate::scan_gate`) with the fw state of PHASE SCAN, RELOAD and the
/// Self-cal Done
/// restart. held = RUN/STOP stopped or a finished Single (RecordView::held counts the Single). On
/// None the entry preempts
/// the take run (`scan_preempt`).
#[inline(never)]
pub(crate) fn scan_gate_now(
    entry: app::scangate::ScanEntry,
    acq: &AcqState,
    fpga: &mut impl fpgamap::Bus,
) -> Option<app::scangate::Busy> {
    let rec = acq.acquire.engine.record();
    let held =
        rec.stopped
            || acq.app.acq_setup().as_ref().is_some_and(|s| {
                fpgamap::start::held(&rec, s, fpga.read_row(fpgamap::regs::STATUS))
            });
    app::scangate::scan_gate(entry, {
        // the Scan row of the read-out table (scope_core::readout): refused by the screen wait, the
        // CSV save, the screenshot
        let ro = acq.acquire.readout();
        let blocked = |h| ro.blocked_by(scope_core::readout::Holder::Scan, h);
        app::scangate::ScanBusy {
            screen_wait: blocked(scope_core::readout::Holder::Screen),
            csv: blocked(scope_core::readout::Holder::Csv),
            shot: blocked(scope_core::readout::Holder::Shot),
            held,
        }
    })
}

/// A scan entry that passed the gate ends the take run in flight (as a host read-out would): the
/// run is not counted failed and the loop restarts without the LOOP_RETRY_MS delay.
#[inline(never)]
pub(crate) fn scan_preempt(
    fpga: &mut impl fpgamap::Bus,
    take_run: &mut take_run::TakeRunner,
    take_loop: &mut app::take_loop::LoopRunner,
) {
    take_run.abort(fpga);
    take_loop.preempted();
}
