//! Host tests of the take loop runner (take_loop::LoopRunner: run accounting, next-run start, hold,
//! END, deferred compute decision, step budget) and the take-run step statistics (diag::StepStats).
use crate::diag::{STEP_TAGS, StepStats};
use crate::take_loop::{
    GAP_LONG_MS, LOOP_RETRY_MS, LoopAction, LoopInputs, LoopRunner, PASS_BUDGET_US, PASS_FIT_US,
    PassStart, RunEnd, compute_in_wait, step_again,
};
use fpgamap::take_run::StepTag;
use scope_core::fft::{FftRequest, Window};
use scope_core::take::{ComputeStep, DeferMode, FftSize, FftSource, FftTake};
use scope_core::take_loop_args::TakeLoop;

const FFT: FftRequest =
    FftRequest::new(FftTake { size: FftSize::K8, source: FftSource::Ch1 }, Window::Hann);

/// `LoopRunner::begin` with its inputs in one line; `fft` = an FFT take was on, is on.
fn begin(
    l: &mut LoopRunner,
    fft: (bool, bool),
    mode: DeferMode,
    compute_pending: bool,
    active: bool,
    run_us: u32,
    spread_us: u32,
) -> bool {
    let (fft_was_on, fft_on) = fft;
    l.begin(PassStart { fft_was_on, fft_on, mode, compute_pending, active, run_us, spread_us })
}

/// End-of-pass inputs: a plan step ran, the run ended with `end` at `ms`, no FFT take, no hold.
fn ended(ms: u32, end: RunEnd) -> LoopInputs {
    LoopInputs {
        ms,
        stepped: true,
        active: false,
        end,
        fft_take_on: false,
        held: false,
        #[cfg(feature = "debug-cmds")]
        console_kept: false,
    }
}

/// A pass with the run still active (nothing ends).
fn running(ms: u32) -> LoopInputs {
    LoopInputs {
        ms,
        stepped: true,
        active: true,
        end: RunEnd::Other,
        fft_take_on: false,
        held: false,
        #[cfg(feature = "debug-cmds")]
        console_kept: false,
    }
}

/// tick + a started run at `ms` (as the fw does on LoopAction::Start).
fn tick_start(l: &mut LoopRunner, i: LoopInputs, carries_fft: bool) -> LoopAction {
    let a = l.tick(i);
    if let LoopAction::Start = a {
        l.started(i.ms, Ok(carries_fft));
    }
    a
}

#[test]
fn off_loop_does_nothing() {
    let mut l = LoopRunner::new(TakeLoop::Off, 0);
    l.run = Some((0, false));
    assert_eq!(l.tick(ended(10, RunEnd::Spans)), LoopAction::Nothing);
    assert_eq!((l.counts.ok, l.counts.failed, l.run), (0, 0, Some((0, false))));
}

#[test]
fn first_pass_starts_a_run() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    // no run yet: nothing to count, start at once
    assert_eq!(l.tick(running(5)), LoopAction::Start);
    l.started(5, Ok(false));
    assert_eq!((l.run, l.fail_ms), (Some((5, false)), None));
}

#[test]
fn ok_failed_waiting_runs_are_counted() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), true);
    // ok run carrying the FFT take
    assert!(matches!(tick_start(&mut l, ended(40, RunEnd::Spans), false), LoopAction::Start));
    assert_eq!((l.counts.ok, l.counts.fft, l.counts.failed, l.counts.waiting), (1, 1, 0, 0));
    // failed run
    tick_start(&mut l, ended(80, RunEnd::Failed("trig")), false);
    assert_eq!((l.counts.ok, l.counts.failed, l.counts.last_fail), (1, 1, Some("trig")));
    // waiting run: not a failure
    tick_start(&mut l, ended(120, RunEnd::Waiting), false);
    assert_eq!((l.counts.ok, l.counts.failed, l.counts.waiting), (1, 1, 1));
    // an Idle / Running outcome ends no counted run, but the run is consumed
    tick_start(&mut l, ended(160, RunEnd::Other), false);
    assert_eq!((l.counts.ok, l.counts.failed, l.counts.waiting), (1, 1, 1));
    assert_eq!(l.run, Some((160, false)));
}

#[test]
fn active_run_or_no_step_is_not_counted() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), false);
    // run still active: no count, and a new start is asked for (the take-run's start decides about
    // the run in flight, as before: the fw passes Start on every retry pass)
    assert!(matches!(l.tick(running(10)), LoopAction::Start));
    assert_eq!((l.counts.ok, l.run), (0, Some((0, false))));
    // deferred compute / no step this pass: not counted even if not active
    let mut i = ended(20, RunEnd::Spans);
    i.stepped = false;
    l.tick(i);
    assert_eq!((l.counts.ok, l.run), (0, Some((0, false))));
}

#[test]
fn console_run_is_not_counted() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), false);
    // a console SHADOW run preempts the loop run
    l.preempted();
    l.tick(ended(30, RunEnd::Spans));
    assert_eq!((l.counts.ok, l.counts.failed), (0, 0));
}

#[test]
fn failed_start_waits_retry_ms() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 1000);
    assert!(matches!(l.tick(running(1000)), LoopAction::Start));
    l.started(1000, Err("no acq"));
    assert_eq!(
        (l.counts.failed, l.counts.last_fail, l.fail_ms, l.run),
        (1, Some("no acq"), Some(1000), None)
    );
    assert_eq!(l.tick(running(1000 + LOOP_RETRY_MS - 1)), LoopAction::Nothing);
    assert!(matches!(l.tick(running(1000 + LOOP_RETRY_MS)), LoopAction::Start));
    l.started(1000 + LOOP_RETRY_MS, Ok(false));
    assert_eq!((l.counts.failed, l.fail_ms, l.run), (1, None, Some((1000 + LOOP_RETRY_MS, false))));
}

#[test]
fn retry_wraps_with_ms() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    l.started(u32::MAX - 10, Err("x"));
    assert_eq!(l.tick(running(u32::MAX)), LoopAction::Nothing);
    assert!(matches!(l.tick(running(LOOP_RETRY_MS - 11)), LoopAction::Start));
}

#[test]
fn hold_blocks_start_and_its_end_clears_retry_and_gap() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), false);
    tick_start(&mut l, ended(50, RunEnd::Spans), false);
    // held: the ended run is still counted, no new start
    let mut i = ended(100, RunEnd::Spans);
    i.held = true;
    assert_eq!(l.tick(i), LoopAction::Nothing);
    assert_eq!(l.counts.ok, 2);
    l.started(100, Err("late"));
    // hold ends: no retry delay, and the stay is no gap
    l.hold_ended();
    assert_eq!(l.fail_ms, None);
    assert!(matches!(tick_start(&mut l, running(5000), false), LoopAction::Start));
    tick_start(&mut l, ended(5040, RunEnd::Spans), false);
    assert_eq!((l.counts.ok, l.counts.gaps.max_ms, l.counts.gaps.long), (3, 50, 0));
}

#[test]
fn gaps_between_ok_runs() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), false);
    tick_start(&mut l, ended(40, RunEnd::Spans), false);
    tick_start(&mut l, ended(80, RunEnd::Spans), false);
    tick_start(&mut l, ended(80 + GAP_LONG_MS + 1, RunEnd::Spans), false);
    assert_eq!((l.counts.gaps.max_ms, l.counts.gaps.long), (GAP_LONG_MS + 1, 1));
}

#[test]
fn loop_end_finishes_the_run_in_flight() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    tick_start(&mut l, running(0), false);
    l.ending = true;
    // run in flight: stays on, no new start
    assert_eq!(l.tick(running(10)), LoopAction::Nothing);
    assert_eq!(l.mode, TakeLoop::On(None));
    // run ended: counted, then off
    assert_eq!(l.tick(ended(40, RunEnd::Spans)), LoopAction::Nothing);
    assert_eq!((l.counts.ok, l.mode, l.ending), (1, TakeLoop::Off, false));
    assert_eq!(l.tick(running(80)), LoopAction::Nothing);
}

#[test]
fn pacer_counts_fft_runs_and_every_run_carries_the_take() {
    let mut l = LoopRunner::new(TakeLoop::On(Some(FFT)), 0);
    begin(&mut l, (false, true), DeferMode::Off, false, false, 0, 0);
    // fresh pacer wants the FFT: no keep
    assert_eq!(l.tick(running(0)), LoopAction::Start);
    l.started(0, Ok(true));
    // fast ok FFT run (10 ms)
    let mut i = ended(10, RunEnd::Spans);
    i.fft_take_on = true;
    assert_eq!(tick_start(&mut l, i, true), LoopAction::Start);
    assert_eq!(l.counts.fft, 1);
    // slow FFT run (200 ms, 16K or a slow timebase): the next run carries the take all the same (
    // the 50 ms trace-period debt let this run keep the last result)
    let mut i = ended(210, RunEnd::Spans);
    i.fft_take_on = true;
    assert_eq!(tick_start(&mut l, i, false), LoopAction::Start);
    assert_eq!(l.counts.fft, 2);
    // that run kept the result (it had the decode read): counted as a run, not as an FFT
    let mut i = ended(260, RunEnd::Spans);
    i.fft_take_on = true;
    assert_eq!(tick_start(&mut l, i, false), LoopAction::Start);
    assert_eq!((l.counts.ok, l.counts.fft), (3, 2));
}

/// Cadence of the compute overlap: the next run starts in the pass the carrier ended, over its
/// pending deferred compute; the run's passes before its FFT pops go on, the FFT pop pass waits
/// while compute steps are left (`begin` then runs one every pass) and each run carries the take
/// (the model of the fw pass: `begin`, the run's steps or one compute step, `tick`, `started`).
#[test]
fn every_run_of_an_fft_view_carries_the_take() {
    // the deferred steps of an 8K FFT (a unit log: tag 18 n 542 for 68 FFTs)
    const COMPUTE_STEPS: u32 = 8;
    const RUN_PASSES: u32 = 16;
    // the run's passes before its first FFT pop (display + measure 0 takes)
    const FFT_POP_AT: u32 = 6;
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    // fw state: the run in flight (passes done, carries the take), compute steps left of the loaded
    // deferred FFT
    let (mut run, mut left): (Option<(u32, bool)>, u32) = (None, 0);
    let (mut was_on, mut starts, mut defer_passes, mut idle) = (false, 0u32, 0u32, 0u32);
    for pass in 0..2_000u32 {
        let ms = pass * 2;
        // fpgamap TakeRunner::fft_pop_waits: the run stands at its first FFT pop, the compute of
        // the run before pending
        let pop_waits =
            left > 0 && run.is_some_and(|(done, carries)| carries && done == FFT_POP_AT);
        // defer mode 2, the spread of boot (4500 us) never reached in this model: only the waiting
        // passes compute
        let defer_first = begin(
            &mut l,
            (was_on, true),
            DeferMode::Overdue,
            left > 0,
            run.is_some() && !pop_waits,
            0,
            4_500,
        );
        was_on = true;
        let mut stepped = false;
        if defer_first {
            left -= 1;
            defer_passes += 1;
            assert!(pop_waits, "pass {pass}: the compute runs while the next run's FFT pops wait");
        } else if let Some((done, carries)) = run.as_mut() {
            assert!(!pop_waits, "pass {pass}: an FFT pop over the pending compute");
            stepped = true;
            *done += 1;
            if *done == RUN_PASSES {
                // Done: the carrier's deferred FFT is loaded (the one before it was published
                // before the FFT pops)
                assert_eq!(left, 0, "pass {pass}");
                left = if *carries { COMPUTE_STEPS } else { 0 };
                run = None;
            }
        }
        let i = LoopInputs {
            ms,
            stepped,
            active: run.is_some(),
            end: if stepped && run.is_none() { RunEnd::Spans } else { RunEnd::Other },
            fft_take_on: true,
            held: false,
            #[cfg(feature = "debug-cmds")]
            console_kept: false,
        };
        match l.tick(i) {
            LoopAction::Start if run.is_none() => {
                // TakeRunner::start: over a pending deferred FFT the run defers its own take too
                // (fft_pace, FftWait)
                l.started(ms, Ok(true));
                run = Some((0, true));
                starts += 1;
            }
            // a run is active: the fw's read-out claim refuses the start
            LoopAction::Start => {}
            LoopAction::Nothing => idle += 1,
        }
    }
    assert_eq!(l.counts.fft, l.counts.ok);
    // each cycle = the run's passes + the compute passes at its FFT pop (none in the first run:
    // nothing pending); the next start is in the pass the run ended
    assert_eq!(starts, (2_000 + COMPUTE_STEPS) / (RUN_PASSES + COMPUTE_STEPS) + 1);
    assert_eq!(defer_passes, (l.counts.ok - 1) * COMPUTE_STEPS + COMPUTE_STEPS);
    assert_eq!(idle, 0, "no pass without a run");
}

/// A pending deferred compute does not hold the next run, with or without an FFT take (compute
/// overlap): the run starts over it; `begin` runs the compute every pass while no run steps (no
/// run, or its FFT pops wait: `active` false), any defer mode, and by the spread inside a stepping
/// run.
#[test]
fn compute_pending_does_not_hold_the_start() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    let pending = running(0);
    assert_eq!(l.tick(pending), LoopAction::Start);
    assert_eq!(l.tick(LoopInputs { fft_take_on: true, ..pending }), LoopAction::Start);
    for mode in [DeferMode::Wanted, DeferMode::Overdue] {
        assert!(begin(&mut l, (true, true), mode, true, false, 0, 4_500));
    }
    // a stepping run, mode 2, result not overdue: only once per spread of run-step time
    assert!(
        !begin(&mut l, (true, true), DeferMode::Overdue, true, true, 4_499, 4_500)
            && begin(&mut l, (true, true), DeferMode::Overdue, true, true, 4_500, 4_500)
    );
    assert!(
        !begin(&mut l, (true, true), DeferMode::Overdue, false, false, 9_999, 4_500),
        "nothing pending"
    );
}

/// `compute_in_wait`: only with a compute pending, the run at a READY wait, no compute step yet in
/// this pass and at most WAIT_COMPUTE_US of take-run time so far.
#[test]
#[expect(
    clippy::assertions_on_constants,
    reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
)]
fn compute_in_wait_truth_table() {
    use crate::take_loop::{WAIT_COMPUTE_US, compute_in_wait};
    assert!(
        compute_in_wait(true, true, StepTag::Take, 0)
            && compute_in_wait(true, true, StepTag::WaitReady, WAIT_COMPUTE_US)
    );
    assert!(!compute_in_wait(false, true, StepTag::WaitReady, 0), "nothing pending");
    assert!(!compute_in_wait(true, false, StepTag::WaitReady, 0), "the run pops (or no run)");
    assert!(!compute_in_wait(true, true, StepTag::Defer, 0), "one compute step per pass");
    assert!(
        !compute_in_wait(true, true, StepTag::WaitReady, WAIT_COMPUTE_US + 1),
        "the pass already ran pops"
    );
    // p99: the pass stays at the level of a pass of chained pops (tag 18 max 2.53 ms in a unit log)
    assert!(WAIT_COMPUTE_US + 2_530 <= crate::take_loop::PASS_FIT_US + 30);
}

const WORK_US: [u32; 4] = [2_200, 3_300, 8_300, 6_300];
const STEP_US: u32 = 1_450;

/// The cycle model of `compute_in_ready_waits_shortens_the_cycle`: per FFT cycle of 20 the time,
/// the compute
/// steps in READY waits and those in the 4th wait.
fn cycle_model_us(in_wait: bool, early: bool, period: u32) -> (u32, u32, u32) {
    // READY model (the readout block's run-mode CMD_TAKE): a run's first take answers the
    // record
    // after the newest DONE one = the next record end on the grid of the record period; a
    // re-window (CALC + FIFO refill) is READY by the next pass
    let next_record_end = |t: u32| (t / period + 1) * period;
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    // the run: take index, work left of it, READY time of its take (None = popping); compute steps
    // left
    let (mut t, mut take, mut work, mut ready_at, mut left) =
        (0u32, 0usize, WORK_US[0], Some(next_record_end(0)), 0u32);
    let (mut dones, mut t_first, mut max_pass) = (0u32, 0u32, 0u32);
    // run-step time since the last compute step (fw diag.defer_run_us); the pending compute is the
    // active
    // run's own take (loaded early); compute steps run behind a READY wait / in the 4th wait
    let (mut run_us, mut own, mut wait_steps, mut wait4_steps) = (0u32, false, 0u32, 0u32);
    while dones < 21 {
        t += 680;
        let pass_t0 = t;
        let pop_waits = left > 0 && take == 2 && ready_at.is_none() && work == WORK_US[2];
        // TakeRunner::compute_pending: not the publish step of the carrier's own take before
        // its Done
        let pending = |left: u32, own: bool| left > u32::from(own);
        let mut tag = StepTag::WaitReady;
        if begin(
            &mut l,
            (true, true),
            DeferMode::Overdue,
            pending(left, own),
            !pop_waits,
            run_us,
            4_500,
        ) {
            (t, left, tag, run_us) = (t + STEP_US, left - 1, StepTag::Defer, 0);
        } else {
            if ready_at.is_some_and(|r| t >= r) {
                ready_at = None;
            }
            while ready_at.is_none()
                && t - pass_t0 < PASS_BUDGET_US
                && !(left > 0 && take == 2 && work == WORK_US[2])
            {
                let step = work.min(500);
                (t, work, run_us) = (t + step, work - step, run_us + step);
                if work == 0 {
                    if take == 2 && early {
                        // the replay's last step: this run's take is Loaded (own until the run's
                        // Done)
                        assert_eq!(left, 0, "the FFT pops waited for the compute");
                        (left, own) = (8, true);
                    }
                    if take == 3 {
                        // Done: this run's compute is pending, the next run's take in the same pass
                        assert!(
                            if early { own && (1..8).contains(&left) } else { left == 0 },
                            "at Done: {left} steps left"
                        );
                        (dones, left, own) = (dones + 1, if early { left } else { 8 }, false);
                        if dones == 1 {
                            t_first = t;
                        }
                    }
                    take = (take + 1) % 4;
                    (work, ready_at) =
                        (WORK_US[take], Some(if take == 0 { next_record_end(t) } else { t }));
                }
            }
        }
        if in_wait && compute_in_wait(pending(left, own), ready_at.is_some(), tag, t - pass_t0) {
            (t, left, run_us) = (t + STEP_US, left - 1, 0);
            if dones >= 1 {
                (wait_steps, wait4_steps) = (wait_steps + 1, wait4_steps + u32::from(take == 3));
            }
        }
        max_pass = max_pass.max(t - pass_t0);
    }
    assert!(max_pass <= PASS_FIT_US, "take_run time of a pass {max_pass} us");
    ((t - t_first) / 20, wait_steps, wait4_steps)
}

/// The 8K FFT view cycle in a time model of the fw pass over the real `begin` / `compute_in_wait`.
///
/// The numbers are those of an older firmware, so the model compares the plans with each other; it
/// does not give the unit's time (one FFT run of the CH1 + CH2 view takes 32.8 ms there).
///
/// Numbers: pass overhead 0.68 ms, READY 2.2 ms after a take, compute step 1.74 ms, 8
/// steps, the carrier's 4 takes with 2.2 / 3.3 / 14 / 12 ms of pop + measure work, the FFT pops in
/// take 3, PASS_BUDGET_US of work per pass. The compute in passes of its own at the FFT pops = the
/// ~66 ms cycle; with the compute steps in the READY waits before the FFT pops the cycle is >= 4.5
/// ms shorter and no pass has more take-run time than a pass of chained pops. Early compute start
/// (`early`): take 3's work = the FFT pops (2 ms) + the replay of their codes (12 ms of Timing),
/// take 4 = the other lane's measure read 1 (12 ms); the take is Loaded at the replay's end
/// (fpgamap take-run `load_next`), not at Done, so a compute step overlaps the 4th READY wait
/// (measure 1) too: >= 1.7 ms shorter again. The carrier's own last step (the publish) waits for
/// its Done (fpgamap TakeRunner::compute_pending). The spread (`begin`: a compute pass per 4500 us
/// of run-step time while one is pending) is modelled in all three. Model: lanes 6.3 ms (WORK_US
/// 8.3 / 6.3 ms), compute step 1.45 ms, READY of a run's first take = the next record end of period
/// T (8.3 / 12.4 / 16.6 ms printed), of a re-window = the next pass.
#[test]
fn compute_in_ready_waits_shortens_the_cycle() {
    for period in [8_300u32, 12_400, 16_600] {
        let ((own, ..), (waits, n3, in4), (waits4, n4, in4_early)) = (
            cycle_model_us(false, false, period),
            cycle_model_us(true, false, period),
            cycle_model_us(true, true, period),
        );
        let rate = |c: u32| 1e6 / f64::from(c);
        std::eprintln!(
            "8K cycle model T={:.1} ms: own passes {:.2} ms ({:.1} FFT/s), 3 READY waits {:.2} ms ({:.1} FFT/s, {n3} steps / 20 cycles), 4 READY waits {:.2} ms ({:.1} FFT/s, {n4} steps / 20 cycles, {in4_early} in the measure-1 wait)",
            f64::from(period) / 1e3,
            f64::from(own) / 1e3,
            rate(own),
            f64::from(waits) / 1e3,
            rate(waits),
            f64::from(waits4) / 1e3,
            rate(waits4)
        );
        assert_eq!(in4, 0, "a compute step in the measure-1 wait without the early load");
        // the compute steps in the READY waits still shorten the cycle (here by 3.4 to 7.2 ms)
        assert!(
            waits + 3_000 <= own,
            "T={period}: in own passes {own} us, in the READY waits {waits} us"
        );
        // with the 1.45 ms step and the 6.3 ms lanes the 4th wait does not shorten the cycle (it
        // would by >= 1.7 ms with longer steps): the cycle is bound by the work and the record
        // grid,
        // so only the grid phase moves it (< 1 ms)
        assert!(
            waits4 <= waits + 1_000,
            "T={period}: 3 READY waits {waits} us, 4 READY waits {waits4} us"
        );
    }
}

#[test]
fn failed_fft_run_leaves_no_result() {
    let mut l = LoopRunner::new(TakeLoop::On(Some(FFT)), 0);
    l.started(0, Ok(true));
    let mut i = ended(600, RunEnd::Failed("abort"));
    i.fft_take_on = true;
    l.tick(i);
    // 600 ms without a finished FFT: overdue
    assert!(l.pacer.overdue());
    assert_eq!(l.counts.fft, 0);
}

#[test]
fn begin_defer_decision() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    // nothing pending: never defer
    assert!(!begin(&mut l, (false, false), DeferMode::Wanted, false, false, u32::MAX, 0));
    // pending, run active, spread not reached, no FFT take: no
    assert!(!begin(&mut l, (false, false), DeferMode::Wanted, true, true, 99, 100));
    // spread reached
    assert!(begin(&mut l, (false, false), DeferMode::Wanted, true, true, 100, 100));
    // no run active
    assert!(begin(&mut l, (false, false), DeferMode::Wanted, true, false, 0, 100));
    // FFT take on, mode 1: the fresh pacer wants the FFT
    assert!(begin(&mut l, (false, true), DeferMode::Wanted, true, true, 0, 100));
    // mode 2: only when overdue (fresh pacer: not)
    assert!(!begin(&mut l, (true, true), DeferMode::Overdue, true, true, 0, 100));
    l.pacer.ran(600, false);
    assert!(begin(&mut l, (true, true), DeferMode::Overdue, true, true, 0, 100));
    // an off -> on edge restarts the pacing (it is not overdue)
    assert!(!begin(&mut l, (false, true), DeferMode::Overdue, true, true, 0, 100));
}

#[test]
fn upload_counts() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    l.uploaded(true, 0);
    l.uploaded(false, 2);
    l.uploaded(true, 1);
    assert_eq!((l.counts.up, l.counts.span_drop), (2, 3));
}

#[test]
fn rate10_of_ok_runs() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 1000);
    assert_eq!(l.counts.rate10(1000), 0);
    l.counts.ok = 25;
    // 25 runs in 1 s = 25.0/s
    assert_eq!(l.counts.rate10(2000), 250);
}

#[test]
fn step_budget() {
    assert!(step_again(true, StepTag::WaitReady, 1999, 2000, 0));
    assert!(!step_again(true, StepTag::WaitReady, 2000, 2000, 0));
    assert!(!step_again(false, StepTag::WaitReady, 0, 2000, 0));
    assert!(!step_again(true, StepTag::Idle, 0, 2000, 0));
    assert!(!step_again(true, StepTag::Compute0, 0, 2000, 0));
    assert!(step_again(true, StepTag::Timing, 0, 2000, 0));
}

/// loop-p99: a step whose expected cost does not fit PASS_FIT_US waits for the next pass; one that
/// fits still chains up to the budget (the 512-pop Timing steps of the idle profile: mean ~0.5 ms,
/// so the chaining rate is unchanged).
#[test]
fn step_fits_pass() {
    use crate::take_loop::PASS_FIT_US;
    // idle unit means: tag 9 (2048 pops) ~2000 us, 512 pops ~500 us
    assert!(step_again(true, StepTag::Timing, 1999, 2000, 500));
    assert!(step_again(true, StepTag::Timing, PASS_FIT_US - 500, 4000, 500));
    assert!(!step_again(true, StepTag::Timing, PASS_FIT_US - 499, 4000, 500));
    // a 2048-pop Timing step (mean 2 ms) late in the pass: next pass
    assert!(!step_again(true, StepTag::Timing, 1900, 2000, 2000));
    assert!(step_again(true, StepTag::Timing, 1000, 2000, 2000));
    // no saturation wrap
    assert!(!step_again(true, StepTag::Timing, 0, 2000, u32::MAX));
}

/// One further deferred compute step per pass. Read 0's 8 compute steps (LOOP? tag 18: 11.74 ms per
/// run on the unit = 1468 us each) run in 4 passes of two, no pass above PASS_FIT_US of take-run
/// time; a slow first step or the cap ends the pass.
#[test]
fn defer_again_chains_one_further_compute_step() {
    use crate::take_loop::{DEFER_CHAIN_MAX, PASS_BUDGET_US, PASS_FIT_US, defer_again};
    const EST: u32 = 1468;
    let (mut left, mut passes, mut max_pass) = (8u32, 0u32, 0u32);
    while left > 0 {
        let (mut pass_us, mut n) = (0u32, 0u8);
        loop {
            (pass_us, left, n) = (pass_us + EST, left - 1, n + 1);
            if !defer_again(left > 0, StepTag::Defer, n, pass_us, PASS_BUDGET_US, EST) {
                break;
            }
        }
        (passes, max_pass) = (passes + 1, max_pass.max(pass_us));
    }
    assert_eq!(passes, 4);
    assert!(passes <= 5 && max_pass <= PASS_FIT_US, "{passes} passes, max pass {max_pass} us");
    // nothing pending, a plan step before it, the cap, a slow first step (LOOP? tag 18 max 2530
    // us), the budget
    assert!(defer_again(true, StepTag::Defer, 1, EST, PASS_BUDGET_US, EST));
    assert!(!defer_again(false, StepTag::Defer, 1, EST, PASS_BUDGET_US, EST));
    assert!(!defer_again(true, StepTag::Timing, 1, EST, PASS_BUDGET_US, EST));
    assert!(!defer_again(true, StepTag::Defer, DEFER_CHAIN_MAX, 100, PASS_BUDGET_US, 100));
    assert!(!defer_again(true, StepTag::Defer, 1, 2530, PASS_BUDGET_US, EST));
    assert!(!defer_again(true, StepTag::Defer, 1, PASS_BUDGET_US, PASS_BUDGET_US, 0));
    assert!(!defer_again(true, StepTag::Defer, 1, 0, PASS_BUDGET_US, u32::MAX));
}

/// An FFT run's plan compute steps (LOOP? tags 10..17) as the fw pass loop chains
/// them (fw pass/take_run.rs pass_take_run: step_again, else compute_again; a compute step only
/// starts a pass). Step times = means of one unit log (LOOP SUMS? ms / LOOP NS? n 209:
/// 10 43, 11 2550, 12 2560, 13 1349, 14 1263, 15 1263, 16 1191, 17 947 us). Returns each pass's
/// tags and take-run us.
fn compute_passes(on: bool, tags_us: &[(u8, u32)]) -> std::vec::Vec<(std::vec::Vec<u8>, u32)> {
    use crate::take_loop::{ComputeChain, PASS_BUDGET_US, compute_again};
    let (mut out, mut tags, mut pass_us, mut compute_n) =
        (std::vec::Vec::new(), std::vec::Vec::new(), 0u32, 0u8);
    for (i, &(tag, us)) in tags_us.iter().enumerate() {
        tags.push(tag);
        pass_us += us;
        let compute =
            |tag: u8| StepTag::compute(ComputeStep::at(u32::from(tag - StepTag::Compute0 as u8)));
        if compute(tag).is_plan_compute() {
            compute_n += 1;
        }
        let chained = match tags_us.get(i + 1) {
            Some(&(next, est)) => {
                let chain = ComputeChain {
                    on,
                    last_tag: compute(tag),
                    next_tag: compute(next),
                    ran: compute_n,
                };
                step_again(true, compute(next), pass_us, PASS_BUDGET_US, est)
                    || compute_again(chain, true, pass_us, PASS_BUDGET_US, est)
            }
            None => false,
        };
        if !chained {
            out.push((core::mem::take(&mut tags), core::mem::take(&mut pass_us)));
            compute_n = 0;
        }
    }
    out
}

const FFT_COMPUTE_1222: [(u8, u32); 8] =
    [(10, 43), (11, 2550), (12, 2560), (13, 1349), (14, 1263), (15, 1263), (16, 1191), (17, 947)];

#[test]
fn compute_again_pairs_fitting_compute_steps() {
    use crate::take_loop::PASS_FIT_US;
    let on = compute_passes(true, &FFT_COMPUTE_1222);
    let tags: std::vec::Vec<_> = on.iter().map(|(t, _)| t.clone()).collect();
    // 13+14 and 15+16 chain; 12 stays alone (2560 + 13's 1349 > PASS_FIT_US); 11 is chained only
    // behind the ~43 us step 10 and never with 12; 17 alone (16 was the second compute step of its
    // pass)
    assert_eq!(
        tags,
        [std::vec![10, 11], std::vec![12], std::vec![13, 14], std::vec![15, 16], std::vec![17]],
        "{on:?}"
    );
    assert!(on.iter().all(|&(_, us)| us <= PASS_FIT_US), "{on:?}");
    // switch off = the old behaviour: one compute step per pass (8 passes)
    let off = compute_passes(false, &FFT_COMPUTE_1222);
    assert_eq!(off.len(), 8, "{off:?}");
    assert!(off.iter().all(|(t, _)| t.len() == 1));
    // 11 and 12 never chain with each other or with 13 (each ~2.6 ms)
    assert_eq!(
        compute_passes(true, &FFT_COMPUTE_1222[1..4])
            .iter()
            .map(|(t, _)| t.len())
            .collect::<std::vec::Vec<_>>(),
        [1, 1, 1]
    );
    // the cap: three cheap compute steps make a pass of two and one more
    let cheap = [(13u8, 300u32), (14, 300), (15, 300)];
    let capped = compute_passes(true, &cheap);
    assert_eq!(
        capped.iter().map(|(t, _)| t.clone()).collect::<std::vec::Vec<_>>(),
        [std::vec![13, 14], std::vec![15]]
    );
}

#[test]
fn compute_again_conditions() {
    use crate::take_loop::{
        COMPUTE_CHAIN_MAX, ComputeChain, PASS_BUDGET_US, PASS_FIT_US, compute_again,
    };
    let chain =
        ComputeChain { on: true, last_tag: StepTag::Compute3, next_tag: StepTag::Compute4, ran: 1 };
    assert!(compute_again(chain, true, 1349, PASS_BUDGET_US, 1263));
    // switch off, not advanced, last step no compute step, next no plan compute step, the cap, the
    // budget, the fit
    assert!(!compute_again(ComputeChain { on: false, ..chain }, true, 1349, PASS_BUDGET_US, 1263));
    assert!(!compute_again(chain, false, 1349, PASS_BUDGET_US, 1263));
    assert!(!compute_again(
        ComputeChain { last_tag: StepTag::Pop, next_tag: StepTag::Compute0, ran: 0, ..chain },
        true,
        800,
        PASS_BUDGET_US,
        43
    ));
    for next in [
        StepTag::Pop,
        StepTag::Timing,
        StepTag::Defer,
        StepTag::SpanUpload,
        StepTag::Decode,
        StepTag::Idle,
    ] {
        assert!(
            !compute_again(ComputeChain { next_tag: next, ..chain }, true, 100, PASS_BUDGET_US, 0),
            "next {next:?}"
        );
    }
    assert!(!compute_again(
        ComputeChain { last_tag: StepTag::Defer, ..chain },
        true,
        100,
        PASS_BUDGET_US,
        0
    ));
    assert!(!compute_again(
        ComputeChain { ran: COMPUTE_CHAIN_MAX, ..chain },
        true,
        100,
        PASS_BUDGET_US,
        100
    ));
    assert!(!compute_again(chain, true, PASS_BUDGET_US, PASS_BUDGET_US, 0));
    assert!(compute_again(chain, true, PASS_FIT_US - 1263, PASS_BUDGET_US, 1263));
    assert!(!compute_again(chain, true, PASS_FIT_US - 1262, PASS_BUDGET_US, 1263));
    assert!(!compute_again(chain, true, 0, PASS_BUDGET_US, u32::MAX));
    assert!(ComputeStep::ALL.into_iter().map(StepTag::compute).all(StepTag::is_plan_compute));
    assert!(
        ![StepTag::Idle, StepTag::Timing, StepTag::Defer, StepTag::SpanUpload, StepTag::Decode]
            .into_iter()
            .any(StepTag::is_plan_compute)
    );
}

#[test]
fn run_end_of_outcome() {
    use fpgamap::take_run::{Fail, Outcome};
    let failed = Outcome::Failed(Fail::Preempted);
    assert_eq!(RunEnd::of(&failed), RunEnd::Failed("preempted"));
    assert_eq!(RunEnd::of(&Outcome::Waiting), RunEnd::Waiting);
    assert_eq!(RunEnd::of(&Outcome::Idle), RunEnd::Other);
    assert_eq!(RunEnd::of(&Outcome::Running), RunEnd::Other);
}

#[test]
fn step_stats_record() {
    let mut s = StepStats::new();
    s.record(StepTag::WaitReady, 100);
    s.record(StepTag::WaitReady, 50);
    s.record(StepTag::Decode, 400);
    // the last slot is the decode read's; a shorter step leaves the max and its tag
    s.record(StepTag::Decode, 10);
    assert_eq!((s.max_us, s.max_tag), (400, StepTag::Decode));
    assert_eq!((s.step_n[3], s.step_sum_us[3], s.step_max_us[3]), (2, 150, 100));
    assert_eq!(
        (s.step_n[STEP_TAGS - 1], s.step_sum_us[STEP_TAGS - 1], s.step_max_us[STEP_TAGS - 1]),
        (2, 410, 400)
    );
    // equal time does not move the max tag
    s.record(StepTag::Pop, 400);
    assert_eq!(s.max_tag, StepTag::Decode);
    s.step_sum_us[5] = u64::MAX - 1;
    s.record(StepTag::Release, 10);
    assert_eq!(s.step_sum_us[5], u64::MAX);
}

impl StepStats {
    /// The mean a host computes from `LOOP SUMS?` / `LOOP NS?`.
    fn mean_us(&self, tag: usize) -> u32 {
        (self.step_sum_us[tag] / u64::from(self.step_n[tag])) as u32
    }
}

/// loop-rate side finding: the per-tag sum passes u32::MAX (~71 min of tag 9) and the mean stays
/// exact
#[test]
fn step_mean_past_u32_sum() {
    let mut s = StepStats::new();
    s.step_sum_us[9] = u64::from(u32::MAX);
    s.step_n[9] = 4_000_000;
    s.record(StepTag::Timing, 1_000);
    assert_eq!(s.step_sum_us[9], u64::from(u32::MAX) + 1_000);
    // 4_294_968_295 us over 4_000_001 steps; a mean of the wrapped u32 sum would be 0
    assert_eq!(s.mean_us(9), 1_073);
}

/// APP-62: after 2^32 steps of one kind the count stops with its sum (the mean stays)
#[test]
fn step_count_stops_at_u32_max_with_its_sum() {
    let mut s = StepStats::new();
    s.step_sum_us[9] = 1_000_000;
    s.step_n[9] = u32::MAX;
    s.record(StepTag::Timing, 700);
    assert_eq!((s.step_n[9], s.step_sum_us[9]), (u32::MAX, 1_000_000));
    assert_eq!(s.step_max_us[9], 700, "the maximum still follows");
}

/// run-rate: the busy part of an idle 500 us/div 4K AUTO run (READY.. Done, step means of LOOP
/// SUMS? / NS? of a unit log: tag 3 53, 4 810, 2 115, 8 511, 5 40, 9 459, 6 40, 7 35 us; plan
/// take::Plan: WaitReady, 2 display pops, re-window Take + WaitReady, 4 measure read 0 pops,
/// Release, 16 replays, Restore, Done) packs into 4 passes under PASS_BUDGET_US / PASS_FIT_US (2.5
/// ms made 5: +0.5 ms non-take-run work per run before the next CMD_TAKE), each pass's take-run
/// time within PASS_FIT_US.
#[test]
fn idle_run_busy_passes() {
    use crate::take_loop::{PASS_BUDGET_US, PASS_FIT_US};
    let mut steps = std::vec![
        (StepTag::WaitReady, 53u32),
        (StepTag::Pop, 810),
        (StepTag::Pop, 810),
        (StepTag::Take, 115),
        (StepTag::WaitReady, 53),
        (StepTag::LevelHistogram, 511),
        (StepTag::LevelHistogram, 511),
        (StepTag::LevelHistogram, 511),
        (StepTag::LevelHistogram, 511),
        (StepTag::Release, 40)
    ];
    steps.extend([(StepTag::Timing, 459); 16]);
    steps.extend([(StepTag::Release, 40), (StepTag::Done, 35)]);
    let passes = |budget: u32| {
        let (mut passes, mut pass_us) = (std::vec::Vec::new(), 0u32);
        for (i, &(_, us)) in steps.iter().enumerate() {
            pass_us += us;
            match steps.get(i + 1) {
                Some(&(tag, est)) if step_again(true, tag, pass_us, budget, est) => {}
                _ => passes.push(core::mem::take(&mut pass_us)),
            }
        }
        passes
    };
    let now = passes(PASS_BUDGET_US);
    assert_eq!(now.len(), 4, "{now:?}");
    assert!(now.iter().all(|&p| p <= PASS_FIT_US), "{now:?}");
    assert_eq!(passes(2_500).len(), 5);
}

/// run-rate: a started run's Take chains into the starting pass when it fits; a failed start, a
/// first step other than the Take, or a full pass leave it to the next pass.
#[test]
fn take_at_start_fits() {
    use crate::take_loop::{PASS_BUDGET_US, PASS_FIT_US, take_at_start};
    assert!(take_at_start(true, StepTag::Take, 3_000 - 1, PASS_BUDGET_US, 115));
    assert!(take_at_start(true, StepTag::Take, 0, PASS_BUDGET_US, 0));
    assert!(!take_at_start(false, StepTag::Take, 0, PASS_BUDGET_US, 115));
    assert!(!take_at_start(true, StepTag::WaitReady, 0, PASS_BUDGET_US, 53));
    assert!(!take_at_start(true, StepTag::Idle, 0, PASS_BUDGET_US, 0));
    assert!(!take_at_start(true, StepTag::Take, PASS_BUDGET_US, PASS_BUDGET_US, 115));
    assert!(!take_at_start(true, StepTag::Take, PASS_FIT_US - 114, PASS_FIT_US + 1, 115));
}

/// (a unit log): the log sequence on the take-run over a held FIFO model with the loop on
/// (boot default, fw pass/boot.rs; the scope page: no DMM / GEN loop hold): loop runs on the held
/// record, then a console `SHADOW` (fw console_cmd/take_run.rs TakeRunCmd::Start), then the passes
/// of the 10 s `SHADOW?` poll. Each pass as fw pass/take_run.rs `pass_take_run`: one plan step,
/// then the loop tick and its start. `SHADOW?` reads the outcome between passes (console_dispatch
/// runs before pass_take_run). The console run's result must stay readable (was: the loop's next
/// run started in the pass the console run ended and `SHADOW?` read 'running' for the whole poll,
/// SHADOWS? '-').
#[cfg(feature = "debug-cmds")]
mod console_take_run {
    use super::*;
    use crate::take_loop::RunEnd;
    use fpgamap::take_run::{Outcome, RunReads, RunRecord, TakeRunBufs, TakeRunner};
    use scope_core::readout::{Holder, ReadOut};
    use scope_core::record_view::RecordView;
    use scope_core::setup::Setup;
    use scope_core::take::ARENA_POINTS;
    use std::boxed::Box;
    use std::vec::Vec;

    type Model = fpga_model::RegFile<fpga_model::Take>;

    /// A held record (STOP): CMD_TAKE claims it at once (fpga-model Take::held, as files tests
    /// `bus`): the ring of the S8K setup the tests run with, the trigger at its trigger sample.
    fn model() -> Model {
        let acq = Setup { depth: scope_core::acq::Depth::S8K, ..Setup::default() }.acq();
        let n = acq.derive().regs.ring_log2();
        let lane = |l: usize| -> Vec<i8> {
            (0..fpga_model::Record::capacity(fpga_model::Fmt::Dual, n))
                .map(|k| (((k * 3 + l * 17) % 120) as i32 - 60) as i8)
                .collect()
        };
        let (a, b) = (lane(0), lane(1));
        let record = fpga_model::Record::new(
            fpga_model::Fmt::Dual,
            n,
            0,
            [&a, &b],
            Some((acq.derive().trig_sample as usize, 0)),
        );
        fpga_model::RegFile::with(fpga_model::Take::held(
            std::vec![record],
            fpgamap::regs::status::DONE_ANY,
        ))
    }

    const REC: RecordView = RecordView { stopped: true, gen: 91, gain: [1024; 2], split: 0 };

    fn take_run() -> (TakeRunner<'static>, &'static ReadOut) {
        let ro: &'static ReadOut = Box::leak(Box::new(ReadOut::new()));
        let arena = Box::leak(Box::new([[0i16; 2]; ARENA_POINTS]));
        (TakeRunner::new(arena, Box::leak(Box::new(TakeRunBufs::new())), ro, || 0), ro)
    }

    /// One main-loop pass of the take-run owner (fw pass/take_run.rs pass_take_run +
    /// pass_usb_loop_run, no FFT, no decode).
    fn pass(
        sh: &mut TakeRunner,
        ro: &ReadOut,
        l: &mut LoopRunner,
        m: &mut Model,
        s: &Setup,
        rec: RecordView,
        ms: u32,
    ) {
        let stepped = sh.step_tag() != StepTag::Idle;
        sh.poll(m, Some(s), ms, rec, &mut ());
        let console_kept = l.console && sh.result_current(Some(s), rec, || rec.stopped);
        let inputs = LoopInputs {
            ms,
            stepped,
            active: sh.active(),
            end: RunEnd::of(sh.outcome()),
            fft_take_on: false,
            held: false,
            console_kept,
        };
        if l.tick(inputs) == LoopAction::Start && ro.refusing(Holder::TakeLoop).is_none() {
            let r = sh.start(
                &mut *m,
                RunRecord { setup: Some(s), held: true, view: rec },
                RunReads::default(),
                ms,
                Holder::TakeLoop,
            );
            l.started(ms, r);
        }
    }

    #[test]
    fn console_take_run_result_survives_the_loop() {
        let s = Setup { depth: scope_core::acq::Depth::S8K, ..Setup::default() };
        let (mut sh, ro) = take_run();
        let mut m = model();
        let mut l = LoopRunner::new(TakeLoop::On(None), 0);
        // the loop runs on the held record before the console command
        for ms in 0..2000 {
            pass(&mut sh, ro, &mut l, &mut m, &s, REC, ms);
        }
        assert!(l.counts.ok > 0, "loop runs on the held record: {l:?}");
        // console SHADOW (fw console_cmd/take_run.rs TakeRunCmd::Start)
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), held: true, view: REC },
                RunReads::default(),
                2000,
                Holder::TakeRun
            ),
            Ok(false)
        );
        l.console_started();
        // the SHADOW? poll: 2000 passes
        let mut seen = Vec::new();
        for ms in 2001..4001 {
            pass(&mut sh, ro, &mut l, &mut m, &s, REC, ms);
            seen.push(*sh.outcome());
        }
        let last = *seen.last().unwrap();
        assert!(
            matches!(last, Outcome::Spans { gen: 91, .. }),
            "SHADOW? after the poll: {last:?} (running at {} of {} passes)",
            seen.iter().filter(|o| **o == Outcome::Running).count(),
            seen.len()
        );
        assert!(
            sh.current(Some(&s), REC).is_some(),
            "SHADOWS? pages: the console run's spans of the shown record"
        );
        assert!(l.console && l.run.is_none(), "{l:?}");
        // RUN (a new record generation): the result is not the shown record's, the loop runs again
        let (ok, run) =
            (l.counts.ok, RecordView { stopped: false, gen: 92, gain: [1024; 2], split: 0 });
        for ms in 4001..6001 {
            pass(&mut sh, ro, &mut l, &mut m, &s, run, ms);
        }
        assert!(!l.console && l.counts.ok > ok, "the loop resumes after RUN: {l:?}");
    }
}

/// A kept console result stops loop starts (also with no run in flight); not kept any more =
/// cleared, the loop starts again; `SHADOW LOOP` (new) clears it too.
#[test]
#[cfg(feature = "debug-cmds")]
fn console_result_pauses_the_loop_until_not_kept() {
    let mut l = LoopRunner::new(TakeLoop::On(None), 0);
    l.console_started();
    // the console run in flight: not kept yet, not cleared (the read-out refuses the loop's claim
    // meanwhile)
    let a = l.tick(LoopInputs { console_kept: false, ..running(5) });
    assert!(l.console && matches!(a, LoopAction::Nothing), "{a:?}");
    // ended, kept: no start, nothing counted (a console run is no loop run)
    let kept = LoopInputs { console_kept: true, ..ended(10, RunEnd::Spans) };
    assert_eq!(l.tick(kept), LoopAction::Nothing);
    assert_eq!(l.tick(LoopInputs { ms: 500, ..kept }), LoopAction::Nothing);
    assert_eq!((l.counts.ok, l.counts.failed, l.console), (0, 0, true));
    // not kept (RUN / new record / setup): the loop starts in that pass
    assert!(matches!(l.tick(ended(600, RunEnd::Spans)), LoopAction::Start));
    assert!(!l.console);
    l.console_started();
    assert!(!LoopRunner::new(TakeLoop::On(None), 700).console);
}

/// Loop time model of a K16 loop (16K at SHADOW DEPTH 16384, CH1 + CH2 on, FFT CH1), from the unit
/// sums (two unit runs): 116 ms/run with both lanes measured
/// each run, of it tag 9 (Timing) 32.5 ms = 2 x 16.25 ms (both lanes' read 1) and tag 8 (levels)
/// 3.86 ms (CH2's read 0; CH1's levels ride on FFT read 0). A run costs 79.64 ms without a measure
/// take plus the takes of its measured lanes (take::Plan::measured / levels_lane); the run's
/// renewed lane gets age 0 at its end (fw take-run done). Before (meas_age None): 116 ms/run;
/// after: one lane per run at most, each >= 500 ms old.
#[test]
fn k16_loop_time_model_measure_thinning() {
    use scope_core::take::{Config, FftSize, FftSource, FftTake, Lane, Plan, record_window};
    const BASE_US: u32 = 116_000 - 32_500 - 3_860;
    const TIMING_US: u32 = 16_250;
    const LEVELS_US: u32 = 3_860;
    let fft = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    let run_us = |age: Option<[u32; 2]>| -> (u32, [bool; 2]) {
        let c = Config {
            display: record_window(600),
            depth: 16384,
            ch_on: [true, true],
            measure: true,
            measure_math: false,
            fft,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: age.map(|[ch1, ch2]| [ch1, ch2, u32::MAX]),
        };
        let p = Plan::new(c).unwrap();
        let lanes = [p.measured(Lane::Ch1), p.measured(Lane::Ch2)];
        let us = [Lane::Ch1, Lane::Ch2]
            .into_iter()
            .filter(|l| lanes[l.slot()])
            .map(|l| TIMING_US + if p.levels_lane() == Some(l) { 0 } else { LEVELS_US })
            .sum::<u32>();
        (BASE_US + us, lanes)
    };
    // mean ms/run over 10 s of runs; the longest gap between two renewals of a lane
    let model = |thin: bool| -> (u32, u32) {
        let (mut t_us, mut runs, mut renewed, mut gap) = (0u32, 0u32, [None::<u32>; 2], 0u32);
        while t_us < 10_000_000 {
            let ms = t_us / 1000;
            let age = renewed.map(|r: Option<u32>| r.map_or(u32::MAX, |r| ms - r));
            let (us, lanes) = run_us(thin.then_some(age));
            t_us += us;
            runs += 1;
            for l in 0..2 {
                if lanes[l] {
                    gap = gap.max(renewed[l].map_or(0, |r| t_us / 1000 - r));
                    renewed[l] = Some(t_us / 1000);
                }
            }
        }
        (t_us / runs, gap)
    };
    let (before, before_gap) = model(false);
    let (after, after_gap) = model(true);
    std::println!(
        "K16 model: before {before} us/run (gap {before_gap} ms), after {after} us/run (gap {after_gap} ms)"
    );
    // BASE_US is this 116 ms less both measure takes, so this checks that the plan measures both
    // lanes with the levels on one lane only; the unit sum itself is a log, not a check
    assert_eq!(before, 116_000);
    assert!(before_gap <= 116);
    // both lanes renewed inside 1 s (unit check; model 674 ms); the ms/run of this model (no record
    // period, 3-read compute) is superseded by k16_loop_time_model_record_period
    assert!((500..1000).contains(&after_gap), "{after_gap}");
}

/// Loop time model with a record-period term: SHADOW DEPTH 16384, CH1 + CH2 on, FFT CH1, measure
/// thinning. A run's CMD_TAKE (its first step) claims the next record boundary (record period P);
/// the READY wait until it runs the pending deferred compute steps (one per pass), the rest of them
/// run before the run's FFT pops (FftWait); only an unfilled wait is idle.
///
/// The constants are those of an older firmware, so the model compares the plans with each other;
/// the unit runs this loop in 51.9 ms/run.
///
/// P = 16.7 ms; a compute step pass = 1.45 ms (23.2 ms / 16 steps) + 0.49 ms pass; a plain run's
/// MCU work 43.0 ms (16 compute passes 31.0 + pops 9.36 + tag 3 0.91 + other 1.6); a measure run
/// +24.0 ms (measure runs take 5P). The inline fit gives plain runs 3P, measure runs 5P, READY wait
/// 8.9 ms/run, 55.8 +- 2 ms/run. The deferred plan
/// (take::Plan::deferred_read: read 1's 8 steps after the run) <= 48.0 ms/run.
#[test]
fn k16_loop_time_model_record_period() {
    use scope_core::take::{Config, FftSize, FftSource, FftTake, Lane, Plan, Step, record_window};
    const P_US: u32 = 16_700;
    const STEP_US: u32 = 1_450 + 490;
    const PLAIN_US: u32 = 43_000;
    const MEAS_US: u32 = 24_000;
    const PRE_US: u32 = 500; // run start + its CMD_TAKE pass
    let fft = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    // (MCU work of the run outside its compute steps, its in-plan compute steps, its deferred ones,
    // a lane measured)
    let plan_of = |defer: bool, age: [u32; 2]| -> (u32, u32, u32, [bool; 2]) {
        let c = Config {
            display: record_window(600),
            depth: 16384,
            ch_on: [true, true],
            measure: true,
            measure_math: false,
            fft,
            defer_compute: defer,
            arena_busy: false,
            decode: None,
            meas_age: Some([age[0], age[1], u32::MAX]),
        };
        let mut p = Plan::new(c).unwrap();
        let lanes = [p.measured(Lane::Ch1), p.measured(Lane::Ch2)];
        let deferred =
            p.deferred_read().map_or(0, |_| u32::from(scope_core::take::FFT_COMPUTE_STEPS));
        let mut inline = 0;
        while p.current() != Step::Done {
            inline += u32::from(matches!(p.current(), Step::Compute { .. }));
            p.done();
        }
        let meas = if lanes.iter().any(|&l| l) { MEAS_US } else { 0 };
        (PLAIN_US - 16 * STEP_US + meas, inline, deferred, lanes)
    };
    // 10 s of back-to-back loop runs (the first run inline: nothing to keep): (mean us/run, mean
    // READY idle us/run, runs whose cycle is 3P, measure runs whose cycle is 5P)
    let model = |defer: bool| -> (u32, u32, u32, u32) {
        let (mut t, mut runs, mut pend, mut idle, mut renewed) =
            (0u32, 0u32, 0u32, 0u32, [None::<u32>; 2]);
        let (mut plain3, mut meas5) = (0u32, 0u32);
        while t < 10_000_000 {
            let (t0, ms) = (t, t / 1000);
            let age = renewed.map(|r: Option<u32>| r.map_or(u32::MAX, |r| ms - r));
            let (work, inline, deferred, lanes) = plan_of(defer && runs > 0, age);
            t += PRE_US;
            let boundary = t.div_ceil(P_US) * P_US;
            while pend > 0 && t < boundary {
                t += STEP_US;
                pend -= 1;
            }
            idle += boundary.saturating_sub(t);
            t = t.max(boundary) + pend * STEP_US + work - PRE_US + inline * STEP_US;
            pend = deferred;
            runs += 1;
            let periods = ((t - t0) as f32 / P_US as f32).round() as u32;
            let measured = lanes.iter().any(|&l| l);
            plain3 += u32::from(!measured && periods == 3);
            meas5 += u32::from(measured && periods == 5);
            for l in 0..2 {
                if lanes[l] {
                    renewed[l] = Some(t / 1000);
                }
            }
        }
        (t / runs, idle / runs, plain3 * 100 / runs, meas5 * 100 / runs)
    };
    let (inline, inline_idle, plain3, meas5) = model(false);
    let (deferred, deferred_idle, _, _) = model(true);
    std::println!(
        "K16 record-period model: inline {inline} us/run (READY idle {inline_idle}, {plain3}% plain 3P, {meas5}% measure 5P), \
                   deferred {deferred} us/run (idle {deferred_idle})"
    );
    // the fit: plain runs 3P, measure runs 5P, the READY wait (8.69 ms on the unit), 55.8 ms/run
    assert!(plain3 >= 60 && meas5 >= 8, "{plain3} {meas5}");
    assert!((7_700..9_700).contains(&inline_idle), "{inline_idle}");
    assert!((53_800..=57_800).contains(&inline), "{inline}");
    assert!(deferred <= 48_000, "{deferred}");
}
