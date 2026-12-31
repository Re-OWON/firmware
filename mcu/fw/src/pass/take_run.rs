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
#[cfg(test)]
pub(crate) use hot::loop_reads;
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

    /// The stop that waits for a finished deep record (`Acquire::finish_stop`).
    #[inline]
    fn finish_stop(&mut self, owns_record: bool) {
        if let Some(setup) = self.acq.app.acq_setup() {
            self.acq.acquire.engine.finish_stop(&mut *self.fpga, setup, owns_record, self.ms);
        }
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
            let advanced = self.poll();
            // a run aborted in the wait advances too: its step was the release
            if advanced && tag == StepTag::WaitReady && self.acq.take_run.owns_record() {
                self.finish_stop(true);
                self.acq.decode.record_ready(self.ms);
            }
            advanced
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
    if let Some(setup) = acq.app.acq_setup() {
        // before a step releases the record the read-out owns; else the time limit
        let owns_record = acq.take_run.owns_record();
        acq.acquire.engine.finish_stop(&mut hw.fpga, setup, owns_record, ms);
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
        active: acq.take_run.active() && !acq.take_run.pop_waits_for_compute(),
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
/// first FFT Pop step waits until the arena is free; a Math read waits too), and inside a
/// stepping run once per `defer_spread_us` of run-step time or when the pacer waits for the next
/// FFT (`LoopRunner::begin`).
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
/// (`compute_again`): so the take-run time of a pass stays below the budget plus the slowest step
/// that is no compute step. Returns the tag of the last step (`Idle` = no run).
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
    let settings = p.acq.app.settings();
    let probe = scope_core::channel::ChannelId::each(|c| settings.probe(c).factor());
    p.acq.take_run.follow_view(probe);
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
    // Runs also during self-cal: its passes read the measurements of these runs (a
    // pass's restart fails the run in flight, `same`); PHASE SCAN, RELOAD and the Self-cal Done
    // rescan do not wait for the run: past their gate (scan_gate) they abort it first
    // (scan_preempt: no failed count, no LOOP_RETRY_MS delay), and PHASE SCAN / RELOAD then run
    // inside their command handler, so no pass (and no run) happens during the scan. A pending Save
    // -> Reference takes the finished run's spans first. The decode job's key (RUN and held alike;
    // the reason for none goes to the bus row); its reads ride on the loop's runs (no own take, no
    // claim): held runs read until the job is Done, RUN runs paced (decode::job)
    let want = decode_want(p.fpga, p.acq);
    let acq = &mut *p.acq;
    acq.decode.note_idle(want.err(), p.ms);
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
/// Self-cal Done restart. held = RUN/STOP stopped or a finished Single (RecordView::held counts the
/// Single). On None the entry preempts the take run (`scan_preempt`).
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

#[cfg(test)]
mod old_record_tests;
#[cfg(test)]
mod tests {
    use crate::console_cmd::host_harness::{Harness, drive_with};
    use app::command::Command;
    use fpgamap::regs;
    use scope_core::setup::Setup;
    use scope_core::timebase::Tb;
    use ui::menu::Act;

    /// A running 32K record behind a stop: no record is finished yet.
    fn stopping() -> Harness {
        let mut h = Harness::boot(drive_with(&[]));
        h.line(":HORizontal:SCALe 2.0ms");
        h.line(":ACQuire:DEPMEM 32K");
        h.line(":RUNN STOP");
        assert!(h.s.acq.stop_waits());
        h
    }

    fn record_ready(h: &mut Harness) {
        let rows = &mut h.s.hw.fpga.ungated().0.rows;
        rows.answer(regs::STATUS.addr(), regs::status::TAKE_READY);
    }

    fn passes_until_stopped(h: &mut Harness) -> u32 {
        let start = h.ms;
        while h.s.acq.stop_waits() {
            h.passes(1);
            assert!(h.ms - start < 1000, "RUN/STOP never stopped the record");
        }
        assert!(h.s.acq.acquire.engine.is_stopped());
        h.ms - start
    }

    /// RUN/STOP on a running long record: the stop is written when the read-out gets the finished
    /// record, else after the time limit; the status text says STOP from then on.
    #[test]
    fn run_stop_of_a_long_record_is_written_at_ready_or_at_the_limit() {
        let mut h = stopping();
        assert!(!h.line(":TRIGger:STATus?").contains("STOP"));
        record_ready(&mut h);
        assert!(passes_until_stopped(&mut h) < 100);
        // the recorder's answer to STOP_REQ (docs/developer/47-record-contract.md)
        h.s.hw.fpga.ungated().0.rows.answer(regs::STATUS.addr(), regs::status::STOPPED);
        assert!(h.line(":TRIGger:STATus?").contains("STOP"));
        let ms = passes_until_stopped(&mut stopping());
        assert!((100..=510).contains(&ms), "{ms} ms");
    }

    /// `:RUNning RUN` in the wait: the scope runs on, and no later pass stops it.
    #[test]
    fn a_remote_run_takes_the_waiting_stop_back() {
        let mut h = stopping();
        h.line(":RUNN RUN");
        record_ready(&mut h);
        h.passes(20);
        let engine = &h.s.acq.acquire.engine;
        assert!(!engine.is_stopped() && !engine.is_stopping());
    }

    fn apply(h: &mut Harness, c: Command<'_>) {
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        app.apply(c, &mut ports).expect("applied");
    }

    /// RUN/STOP waits, the user's time base goes from 2 ms to 200 us.
    fn zoomed_in_the_wait() -> Harness {
        let mut h = stopping();
        let user = Setup { tb: Tb::Us200, ..*h.s.acq.app.user() };
        apply(&mut h, Command::SetUser(user));
        assert!(h.s.acq.stop_waits());
        h
    }

    /// The time base of the record and the one of its picture.
    fn tbs(h: &Harness) -> (Tb, Tb) {
        let shown = h.s.acq.app.acq_setup().unwrap().tb;
        (shown, h.s.acq.acquire.engine.record().picture_tb(shown))
    }

    /// A faster time base in the wait is the one of the picture, whether a finished record or the
    /// time limit ends the wait. Else the scope shows the old picture beside the new setting.
    #[test]
    fn a_faster_time_base_in_the_wait_zooms_the_record_that_is_held() {
        for ready in [true, false] {
            let mut h = zoomed_in_the_wait();
            assert_eq!(h.s.acq.app.take_start_note(), None, "no `applies at Run`");
            if ready {
                record_ready(&mut h);
            }
            passes_until_stopped(&mut h);
            assert_eq!(tbs(&h), (Tb::Ms2, Tb::Us200), "ready {ready}");
        }
    }

    /// The zoom ends the take run that waits for the record. Its release is no READY: a stop at
    /// that moment cuts the record in flight and leaves an empty screen.
    #[test]
    fn a_zoom_in_the_wait_does_not_end_the_record_in_flight() {
        let ms = passes_until_stopped(&mut zoomed_in_the_wait());
        assert!((100..=510).contains(&ms), "stopped {ms} ms after the zoom, no record finished");
    }

    /// RUN/STOP again after that: the new record has the time base itself, and its picture no zoom.
    #[test]
    fn run_in_the_wait_starts_a_record_without_the_zoom() {
        let mut h = zoomed_in_the_wait();
        assert_eq!(tbs(&h), (Tb::Ms2, Tb::Us200));
        apply(&mut h, Command::RunStopToggle);
        let engine = &h.s.acq.acquire.engine;
        assert!(!engine.is_stopped() && !engine.is_stopping());
        assert_eq!((engine.record().view, tbs(&h).0), (None, Tb::Us200));
    }

    /// Save of a waveform in the wait: it starts once the record is held, not on the running one.
    #[test]
    fn a_file_save_waits_for_the_stop() {
        let mut h = stopping();
        h.s.ui.act = Some(Act::SaveFile);
        h.passes(1);
        assert!(h.s.ui.act.is_some() && h.s.acq.stop_waits());
        passes_until_stopped(&mut h);
        h.passes(1);
        assert!(h.s.ui.act.is_none());
    }
}
