//! The `SHADOW LOOP` runner and its pass decisions (the console parse results `TakeLoop` /
//! `FftRequest` are in scope-core `take_loop_args`).
use fpgamap::take_run::StepTag;
use scope_core::take::DeferMode;
use scope_core::take_loop_args::TakeLoop;

/// Gaps between the ends of ok loop runs (SHADOW LOOP? gapmax / gap60: the update unevenness of the
/// trace).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunGaps {
    /// End time of the last ok run (None: no run since the loop is switched on or the hold ends).
    end_ms: Option<u32>,
    /// The longest gap between two ok run ends in ms.
    pub max_ms: u32,
    /// Gaps longer than `long_ms` of `run_ended`.
    pub long: u32,
}

impl RunGaps {
    pub const fn new() -> Self {
        RunGaps { end_ms: None, max_ms: 0, long: 0 }
    }

    /// An ok run ended at `ms`; a gap above `long_ms` is counted as long.
    pub fn run_ended(&mut self, ms: u32, long_ms: u32) {
        if let Some(e) = self.end_ms {
            let gap = ms.wrapping_sub(e);
            self.max_ms = self.max_ms.max(gap);
            self.long = self.long.saturating_add(u32::from(gap > long_ms));
        }
        self.end_ms = Some(ms);
    }

    /// The loop paused: the next ended run starts a new series, the stay is no gap.
    pub fn restart(&mut self) {
        self.end_ms = None;
    }
}

/// How the take run of this pass ended (fpgamap::take_run::Outcome without its spans payload;
/// `RunEnd::of`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// Spans: an ok run.
    Spans,
    Failed(&'static str),
    /// No record within the READY deadline (Normal sweep): not a failure, counted apart.
    Waiting,
    /// Idle / Running: nothing to count.
    Other,
}

impl RunEnd {
    #[inline]
    pub fn of(outcome: &fpgamap::take_run::Outcome) -> RunEnd {
        match outcome {
            fpgamap::take_run::Outcome::Spans { .. } => RunEnd::Spans,
            fpgamap::take_run::Outcome::Failed(e) => RunEnd::Failed(e.text()),
            fpgamap::take_run::Outcome::Waiting => RunEnd::Waiting,
            _ => RunEnd::Other,
        }
    }
}

/// SHADOW LOOP? 'gap60': a trace update gap longer than the 50 ms period plus margin.
pub const GAP_LONG_MS: u32 = 60;
/// A failed loop `start` (no acquisition, FFT source off, record too short) is retried after this
/// time, not every pass.
pub const LOOP_RETRY_MS: u32 = 100;

/// What the fw reads at the start of a pass (`LoopRunner::begin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassStart {
    /// The loop had an FFT take at the last pass.
    pub fft_was_on: bool,
    /// The loop has an FFT take now.
    pub fft_on: bool,
    pub mode: DeferMode,
    /// A deferred FFT compute is pending.
    pub compute_pending: bool,
    /// A run is active and its current step does not wait for the pending compute.
    pub active: bool,
    /// Run-step time since the last deferred compute step.
    pub run_us: u32,
    /// Run-step time after which a deferred compute step runs inside a stepping run.
    pub spread_us: u32,
}

/// What the fw reads at the end of a pass's plan steps (`LoopRunner::tick`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopInputs {
    pub ms: u32,
    /// This pass ran a plan step (last step tag not 0, not the deferred FFT compute).
    pub stepped: bool,
    /// A take run is active after the steps.
    pub active: bool,
    /// The take-run's outcome after the steps (counted only when a loop run ended).
    pub end: RunEnd,
    /// The loop has an FFT take this pass (loop_fft_switch): the pacer counts the ended run.
    pub fft_take_on: bool,
    /// The loop hold (crate::loophold: DMM / GEN screen) holds.
    pub held: bool,
    /// The ended run's result still belongs to the shown record
    /// (fpgamap::take_run::TakeRunner::result_current); read by `tick` only while a console SHADOW
    /// run's result is kept (`LoopRunner::console_holds`).
    #[cfg(feature = "debug-cmds")]
    pub console_kept: bool,
}

/// What the fw must do after `LoopRunner::tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopAction {
    /// No new loop run this pass.
    Nothing,
    /// Start the next loop run unless the read-out arbiter refuses the TakeLoop holder, then report
    /// the result with `LoopRunner::started`.
    Start,
}

/// The counts of the loop runs since the loop is switched on (`SHADOW LOOP?`); no decision reads
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopCounts {
    pub since_ms: u32,
    /// Runs ended with their spans.
    pub ok: u32,
    pub failed: u32,
    pub last_fail: Option<&'static str>,
    /// Runs ended waiting (RunEnd::Waiting; not `failed`).
    pub waiting: u32,
    /// Ok runs that carried the FFT take (SHADOW LOOP? 'fft').
    pub fft: u32,
    /// Deferred FFT compute: the gaps between ok run ends (SHADOW LOOP? 'gapmax' ms, 'gap60' = gaps
    /// above GAP_LONG_MS; an 8K FFT-view cycle can exceed 60 ms, so gap60 is a diagnostic: no unit
    /// row judges it). A DMM / GEN stay is no gap (RunGaps::restart).
    pub gaps: RunGaps,
    /// Trace frames uploaded / dropped (SHADOW LOOP? 'up' / 'drop'; loop and console SHADOW runs;
    /// the clear upload not counted). A frame is dropped only when a newer run starts before its
    /// upload (or the acquisition setup is gone); a pending swap alone is retried each pass.
    pub up: u32,
    pub span_drop: u32,
}

impl LoopCounts {
    const fn new(ms: u32) -> Self {
        LoopCounts {
            since_ms: ms,
            ok: 0,
            failed: 0,
            last_fail: None,
            waiting: 0,
            fft: 0,
            gaps: RunGaps::new(),
            up: 0,
            span_drop: 0,
        }
    }

    #[inline]
    fn fail(&mut self, reason: &'static str) {
        (self.failed, self.last_fail) = (self.failed.saturating_add(1), Some(reason));
    }

    /// SHADOW LOOP? rate: ok runs/s x10 since the loop is switched on (0 at no elapsed time).
    /// Counters saturate; the elapsed time is the u32 ms clock, so the rate is right for the first
    /// 49.7 days after the switch.
    pub fn rate10(&self, ms: u32) -> u32 {
        let el = ms.wrapping_sub(self.since_ms);
        if el == 0 { 0 } else { (u64::from(self.ok) * 10_000 / u64::from(el)) as u32 }
    }
}

/// `SHADOW LOOP`: back-to-back take runs (RUN or held), their counts since it is switched on and
/// the decisions of the main-loop pass: the deferred compute first (`begin`), count the ended run
/// and start the next (`tick` / `started`). Pure state; the fw maps `LoopAction` to the take-run
/// calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopRunner {
    mode: TakeLoop,
    counts: LoopCounts,
    /// Time of the last failed `start`: the next try waits LOOP_RETRY_MS instead of clearing the
    /// results and counting a failure every pass.
    fail_ms: Option<u32>,
    /// FFT pacing: which loop runs carry the FFT take (the others keep the last FFT result).
    pacer: scope_core::take::FftPacer,
    /// Start time + FFT take of the loop run in flight (None: no loop run started yet / it is
    /// counted / preempted).
    run: Option<(u32, bool)>,
    /// `SHADOW LOOP END`: no new loop run starts; the run in flight finishes normally, then the
    /// loop is off.
    ending: bool,
    /// The last loop run was granted the decode read. With an FFT take wanted the next one yields
    /// it (`DecodeJob::run_take`): a run has one of the two, and at slow triggers each run is
    /// granted.
    pub decode_granted: bool,
    /// A console SHADOW run started (`console_started`): no loop run starts while its result is
    /// kept (LoopInputs::console_kept: its spans are the shown record's, or it failed / waited on
    /// the still held record), so `SHADOW?` / `SHADOWS?` read that run and not the loop run started
    /// in the pass it ended. Cleared when the result stops being kept (RUN, a new record or setup)
    /// or by `SHADOW LOOP` (`new`). Console SHADOW is a test command: meanwhile the loop's re-runs
    /// of the same held record (decode reads, hold modes) wait too.
    #[cfg(feature = "debug-cmds")]
    console: bool,
}

impl LoopRunner {
    pub const fn new(mode: TakeLoop, ms: u32) -> Self {
        LoopRunner {
            mode,
            counts: LoopCounts::new(ms),
            fail_ms: None,
            pacer: scope_core::take::FftPacer::new(),
            run: None,
            ending: false,
            decode_granted: false,
            #[cfg(feature = "debug-cmds")]
            console: false,
        }
    }

    #[inline]
    pub fn mode(&self) -> TakeLoop {
        self.mode
    }

    #[inline]
    pub fn counts(&self) -> &LoopCounts {
        &self.counts
    }

    /// Pass start: the loop's FFT take at the last pass / now (NB fft an off -> on edge restarts
    /// the pacing) and whether the pending deferred FFT compute runs first, as the only step of
    /// this pass: once `run_us` of run steps reached `spread_us`, when no run steps (`active`
    /// false: no run, or a pop of the active run waits for this compute,
    /// fpgamap::take_run::TakeRunner::pop_waits_for_compute), or when the pacer waits for it (an
    /// FFT take on and `DeferMode::Wanted`; other modes: the FFT is overdue).
    #[inline]
    pub fn begin(&mut self, p: PassStart) -> bool {
        self.pacer.take_switched(p.fft_was_on, p.fft_on);
        let pacer_waits = p.fft_on && (p.mode == DeferMode::Wanted || self.pacer.overdue());
        p.compute_pending && (p.run_us >= p.spread_us || pacer_waits || !p.active)
    }

    /// The span upload of this pass: a frame went up; frames dropped since the last count.
    #[inline]
    pub fn uploaded(&mut self, uploaded: bool, drops: u32) {
        self.counts.up = self.counts.up.saturating_add(u32::from(uploaded));
        self.counts.span_drop = self.counts.span_drop.saturating_add(drops);
    }

    /// `SHADOW LOOP END`: the loop ends after the run in flight (see `tick`).
    #[inline]
    pub fn end(&mut self) {
        self.ending = true;
    }

    /// After the plan steps: count the loop run that ended this pass, end the loop after
    /// `SHADOW LOOP END`, or ask for the next start (RUN or held; not while held, nor within
    /// LOOP_RETRY_MS of a failed start). A console SHADOW run (`run` None) is not counted.
    #[inline]
    pub fn tick(&mut self, i: LoopInputs) -> LoopAction {
        if self.mode == TakeLoop::Off {
            return LoopAction::Nothing;
        }
        if i.stepped && !i.active {
            if let Some((t0, had_fft)) = self.run.take() {
                let ok = i.end == RunEnd::Spans;
                match i.end {
                    RunEnd::Spans => {
                        self.counts.ok = self.counts.ok.saturating_add(1);
                        self.counts.fft = self.counts.fft.saturating_add(u32::from(had_fft));
                        self.counts.gaps.run_ended(i.ms, GAP_LONG_MS);
                    }
                    RunEnd::Failed(e) => self.counts.fail(e),
                    RunEnd::Waiting => self.counts.waiting = self.counts.waiting.saturating_add(1),
                    RunEnd::Other => {}
                }
                // FFT pacing: the pacer counts every ended loop run of an FFT config; a failed FFT
                // run leaves no result
                if i.fft_take_on {
                    self.pacer.ran(i.ms.wrapping_sub(t0), had_fft && ok);
                }
            }
        }
        let retry = self.fail_ms.is_none_or(|t| i.ms.wrapping_sub(t) >= LOOP_RETRY_MS);
        // The console run in flight holds the read-out (the TakeLoop claim is refused); once it
        // ended, its result is kept until it stops belonging to the shown record
        #[cfg(feature = "debug-cmds")]
        if self.console && !i.active && !i.console_kept {
            self.console = false;
        }
        if self.ending {
            // SHADOW LOOP END: no new run; off once the run in flight has ended (counted above)
            if !i.active {
                (self.mode, self.ending) = (TakeLoop::Off, false);
            }
            LoopAction::Nothing
        } else if retry && !i.held && !self.console_holds() {
            // Compute overlap: also over a pending deferred compute; the run's own FFT pops wait
            // for it (fpgamap::take_run FftWait), its display / measure takes do not, but for a
            // Math read
            LoopAction::Start
        } else {
            LoopAction::Nothing
        }
    }

    /// The result of the `LoopAction::Start` start: Ok(the run carries the FFT take) or the
    /// failure.
    #[inline]
    pub fn started(&mut self, ms: u32, result: Result<bool, &'static str>) {
        match result {
            Ok(carries_fft) => (self.fail_ms, self.run) = (None, Some((ms, carries_fft))),
            Err(e) => {
                self.counts.fail(e);
                self.fail_ms = Some(ms);
            }
        }
    }

    /// The loop run in flight is aborted or preempted by another run (scan, console SHADOW): it is
    /// not counted.
    #[inline]
    pub fn preempted(&mut self) {
        self.run = None;
    }

    /// A console SHADOW run's result is kept: no loop run starts.
    #[inline(always)] // read in every pass
    pub fn console_holds(&self) -> bool {
        #[cfg(feature = "debug-cmds")]
        return self.console;
        #[cfg(not(feature = "debug-cmds"))]
        false
    }

    /// A console SHADOW run started (it preempted the loop run in flight, `preempted`); no loop run
    /// starts while its result is kept (`console`).
    #[cfg(feature = "debug-cmds")]
    #[inline]
    pub fn console_started(&mut self) {
        self.preempted();
        self.console = true;
    }

    /// The loop hold ended: the next run starts at once (no retry delay) and the stay is no gap.
    #[inline]
    pub fn hold_ended(&mut self) {
        self.counts.gaps.restart();
        self.fail_ms = None;
    }
}

/// TakeRunner time per main-loop pass after which no further plan step starts (take plan in
/// fpgamap). A pass's take-run time stays below this plus the slowest single step; the fit rule
/// PASS_FIT_US bounds the chaining by the expected cost. A lower budget splits a run over more
/// passes; each pass pays its non-take-run work (draw, console, span upload) before the next run's
/// CMD_TAKE, and a run-mode take answers the first record DONE after it, so that extra work pushes
/// runs past a record boundary (a whole record period of READY wait).
pub const PASS_BUDGET_US: u32 = 3_000;

/// TakeRunner time a pass may reach with a further step: a step is chained only when the pass's
/// take-run time plus that step's expected cost stays within this. The rest of a pass (draw,
/// console, span upload) comes on top, so the level keeps a pass below the 5 ms bin edge of the
/// loop-time histogram with margin. A step that does not fit runs first next pass.
pub const PASS_FIT_US: u32 = 3_500;

/// The pass budget test of every chained step: the pass's take-run time `pass_us` is below
/// `budget_us` and stays within PASS_FIT_US with the next step's expected cost `est_us`
/// (`StepCosts::est_us`).
#[inline]
const fn fits_pass(pass_us: u32, budget_us: u32, est_us: u32) -> bool {
    pass_us < budget_us && pass_us.saturating_add(est_us) <= PASS_FIT_US
}

/// Weight of the newest step in the expected cost of its tag: 1 / 2^3. After FOLLOW_STEPS steps at
/// a new cost at most 1/8 of the change is left ((7/8)^16 = 0.12). A larger weight lets one outlier
/// or the mixed step sizes of one run move the estimate across PASS_FIT_US; a smaller one follows a
/// timebase change slower than the ~2 runs that 16 Timing steps take.
const FOLLOW_SHIFT: u32 = 3;

/// Steps of one tag after which its estimate has followed a change of the step cost (FOLLOW_SHIFT).
pub const FOLLOW_STEPS: usize = 16;

/// A longer step counts as this: it fits no pass, how much longer it is decides nothing. So one
/// outlier (an interrupt burst in a step) raises an estimate by at most 1/8 of it, 438 us.
const COST_CAP_US: u32 = PASS_FIT_US + 1;

/// The scheduler's expected cost of the next step per step tag: a running mean of that tag's steps.
/// It steers which step still runs in a pass, so no console command resets it.
/// Tags above `StepTag::Defer` (span upload, decode read) are never chained and have no estimate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepCosts {
    /// Expected cost << FOLLOW_SHIFT, us (at most COST_CAP_US << 3 = 28008); None = no step yet.
    scaled: [Option<u16>; StepTag::Defer as usize + 1],
}

const _: () = assert!(((COST_CAP_US + 1) << FOLLOW_SHIFT) <= u16::MAX as u32);

impl StepCosts {
    pub const fn new() -> Self {
        StepCosts { scaled: [None; StepTag::Defer as usize + 1] }
    }

    /// A step of `tag` took `us`. The first step of a tag is its estimate.
    #[inline]
    pub fn ran(&mut self, tag: StepTag, us: u32) {
        if let Some(cost) = self.scaled.get_mut(tag as usize) {
            let us = us.min(COST_CAP_US) as u16;
            *cost = Some(match *cost {
                None => us << FOLLOW_SHIFT,
                Some(c) => c - (c >> FOLLOW_SHIFT) + us,
            });
        }
    }

    /// Expected cost of the next step of `tag`, us; 0 before its first step, so that step chains
    /// whenever the pass is below its budget.
    #[inline]
    pub fn est_us(&self, tag: StepTag) -> u32 {
        match self.scaled.get(tag as usize) {
            Some(&Some(c)) => u32::from(c >> FOLLOW_SHIFT),
            _ => 0,
        }
    }
}

impl Default for StepCosts {
    fn default() -> Self {
        Self::new()
    }
}

/// Another plan step in the same pass: the last one advanced, the next is a plan step but no
/// compute step (those take up to a few ms, only as the first step of a pass), and it fits the pass
/// (`fits_pass`).
#[inline]
pub const fn step_again(
    advanced: bool,
    next_tag: StepTag,
    pass_us: u32,
    budget_us: u32,
    est_us: u32,
) -> bool {
    advanced && next_tag.is_short_plan_step() && fits_pass(pass_us, budget_us, est_us)
}

/// Deferred FFT compute steps per pass: the first (`LoopRunner::begin`) and one further
/// (`defer_again`).
pub const DEFER_CHAIN_MAX: u8 = 2;

/// One further deferred FFT compute step in the same pass. A K16 run has 8 compute steps (LOOP?
/// tag 18), and a pass of its own costs each the non-take-run work of a pass. Chained when the last
/// step is a deferred compute step, another is pending, fewer than DEFER_CHAIN_MAX ran in this pass
/// (`defer_n`) and it fits the pass (`fits_pass`, `est_us` of `StepTag::Defer`).
#[inline]
pub const fn defer_again(
    compute_pending: bool,
    last_tag: StepTag,
    defer_n: u8,
    pass_us: u32,
    budget_us: u32,
    est_us: u32,
) -> bool {
    compute_pending
        && matches!(last_tag, StepTag::Defer)
        && defer_n < DEFER_CHAIN_MAX
        && fits_pass(pass_us, budget_us, est_us)
}

/// Plan compute steps per pass: the pass's first (a compute step only starts a pass: `step_again`)
/// and one further (`compute_again`).
pub const COMPUTE_CHAIN_MAX: u8 = 2;

/// The plan compute steps of a pass so far and the step that would follow (`compute_again`).
#[derive(Clone, Copy, Debug)]
pub struct ComputeChain {
    /// Chaining is allowed (fixed at boot, default 1).
    pub on: bool,
    /// Step tag of the last step.
    pub last_tag: StepTag,
    /// Step tag of the step that would follow.
    pub next_tag: StepTag,
    /// Plan compute steps run in this pass.
    pub ran: u8,
}

/// One further plan compute step in the same pass, as `defer_again` does for the deferred ones: a
/// pass of its own costs each step the non-take-run work of a pass. Chained when `chain.on`, the
/// last step is a plan compute step and advanced, the next is one too, fewer than COMPUTE_CHAIN_MAX
/// ran in this pass and it fits the pass (`fits_pass`). Of an FFT run's steps (LOOP? tags 10..17)
/// 10+11, 13+14 and 15+16 pair; 12 stays alone (12 and 13 exceed PASS_FIT_US), 17 too (the cap
/// after 16).
#[inline]
pub const fn compute_again(
    chain: ComputeChain,
    advanced: bool,
    pass_us: u32,
    budget_us: u32,
    est_us: u32,
) -> bool {
    chain.on
        && advanced
        && chain.last_tag.is_plan_compute()
        && chain.next_tag.is_plan_compute()
        && chain.ran < COMPUTE_CHAIN_MAX
        && fits_pass(pass_us, budget_us, est_us)
}

/// Compute overlap: take-run time of a pass up to which a pending deferred FFT compute step is
/// added behind a READY wait that did not advance (`compute_in_wait`). Such a pass then has at most
/// this + the slowest compute step (2.53 ms, LOOP? tag 18) = 3.53 ms of take-run time: the
/// PASS_FIT_US level of a pass of chained pops, so the loop time keeps its margin.
pub const WAIT_COMPUTE_US: u32 = 1_000;

/// Compute overlap: after this pass's plan steps the run stands at a READY wait (`ready_wait`,
/// fpgamap::take_run::TakeRunner::ready_wait: the FPGA prepares the read, the MCU has nothing to
/// pop), a deferred FFT compute is pending and the pass is still short: one compute step runs in
/// this pass instead of in a pass of its own later (while the run's FFT pops wait for it, or by the
/// spread). `last_tag` = the last step tag of the pass: not after a compute step (one per pass).
/// The step may end after READY came (by at most its own time); it still saves its own pass, so the
/// run never ends later than without it.
#[inline]
pub const fn compute_in_wait(
    compute_pending: bool,
    ready_wait: bool,
    last_tag: StepTag,
    pass_us: u32,
) -> bool {
    compute_pending
        && ready_wait
        && !matches!(last_tag, StepTag::Defer)
        && pass_us <= WAIT_COMPUTE_US
}

/// The run just started this pass takes its record in the same pass (its first step, the CMD_TAKE)
/// when that step fits the pass like a chained step (`step_again`). A run-mode take answers the
/// first record DONE after the take (the readout block marks the slot), and the recorder records
/// continuously, so the READY wait of a run is the time to the next record end: a take one pass
/// later (after the non-take-run work of a pass) misses that record end more often and then waits
/// one whole record period more.
#[inline]
pub const fn take_at_start(
    started: bool,
    next_tag: StepTag,
    pass_us: u32,
    budget_us: u32,
    est_us: u32,
) -> bool {
    started
        && matches!(next_tag, StepTag::Take)
        && step_again(true, next_tag, pass_us, budget_us, est_us)
}

#[cfg(test)]
#[path = "loop_runner_tests.rs"]
mod loop_runner_tests;
