//! Main-loop pass of the take-run owner: plan steps within the pass budget, the span upload, the
//! take loop.
use crate::pass::acq::loop_fft_take;
use crate::pass::state::{AcqState, DiagState};
use crate::{Fpga, Hw, clock, dma, take_run};
use app::take_loop::PASS_BUDGET_US;
use fpgamap::take_run::{RunReads, RunRecord, StepTag};
use scope_core::take::DeferMode;

mod hot;
pub(crate) use hot::decode_want;
use hot::loop_start;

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
    // While the rescue RAM loader takes an image, the staging buffer is this part's memory: no
    // FIFO read, no compute, no upload. `tick` drops a take that saw no line for the time-out (the
    // next pass then refills the buffers: the acquisition runs again).
    acq.ram_loader.tick(ms, app::ram_loader::TIMEOUT_MS);
    if acq.ram_loader.active() {
        diag.pass_sh_us = 0;
        return;
    }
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

/// The take loop after the plan steps: count the run that just ended, start the next one
/// (app::take_loop::LoopRunner decides, this maps its action to the take-run calls). `stepped` = a
/// plan step ran in this pass. Own frame.
#[inline(never)]
fn pass_loop_tick(p: &mut TakeRunPass<'_>, stepped: bool) {
    // count the run that just ended, start the next one (RUN or held; a host read-out first).
    // Runs also during self-cal and autoset: their passes read the measurements of these runs (a
    // pass's restart fails the run in flight, `same`); PHASE SCAN, RELOAD and the Self-cal Done
    // rescan do not wait for the run: past their gate (scan_gate) they abort it first
    // (scan_preempt: no failed count, no LOOP_RETRY_MS delay), and PHASE SCAN / RELOAD then run
    // inside their command handler, so no pass (and no run) happens during the scan. A pending Save
    // -> Reference takes the finished run's spans first (8.x-REF). The decode job's key (RUN and
    // held alike; the reason for none goes to the bus row); its reads ride on the loop's runs (no
    // own take, no claim): held runs read until the job is Done, RUN runs paced (decode::job)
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
        // Only while a console SHADOW result is kept (the held check reads the bus only for a
        // failed / waiting one)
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

/// The scan entry gate (`app::scangate::scan_gate`) with the fw state of PHASE SCAN, RELOAD and the
/// Self-cal Done
/// restart. held = RUN/STOP stopped or a finished Single (RecordView::held counts the Single). On
/// None the entry preempts
/// the take run (`scan_preempt`).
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
