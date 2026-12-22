//! The `SHADOW LOOP` runner and its pass decisions (the console parse results `ShadowLoop` / `ShadowFft` are in
//! scope-core `shadow_args`).
use fpgamap::shadow::COMPUTE_BASE_TAG;
use fpgamap::shadow_args::ShadowLoop;

/// How the shadow run of this pass ended (fpgamap::shadow::Outcome without its spans payload; `RunEnd::of`).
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
    pub fn of(outcome: &fpgamap::shadow::Outcome) -> RunEnd {
        match outcome {
            fpgamap::shadow::Outcome::Spans { .. } => RunEnd::Spans,
            fpgamap::shadow::Outcome::Failed(e) => RunEnd::Failed(e),
            fpgamap::shadow::Outcome::Waiting => RunEnd::Waiting,
            _ => RunEnd::Other,
        }
    }
}

/// SHADOW LOOP? 'gap60': a trace update gap longer than the 50 ms period plus margin.
pub const GAP_LONG_MS: u32 = 60;
/// A failed loop `start` (no acquisition, FFT source off, record too short) is retried after this time, not every pass.
pub const LOOP_RETRY_MS: u32 = 100;

/// What the fw reads at the end of a pass's plan steps (`LoopRunner::tick`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopInputs {
    pub ms: u32,
    /// This pass ran a plan step (last step tag not 0, not the deferred FFT compute).
    pub stepped: bool,
    /// A shadow run is active after the steps.
    pub active: bool,
    /// The shadow's outcome after the steps (counted only when a loop run ended).
    pub end: RunEnd,
    /// The loop has an FFT take this pass (loop_fft_switch): the pacer counts the ended run.
    pub fft_take_on: bool,
    /// A loaded deferred FFT still has compute steps left (fpgamap::shadow::Shadow::compute_pending).
    pub compute_pending: bool,
    /// The loop hold (crate::loophold: DMM / GEN screen) holds.
    pub held: bool,
    /// The ended run's result still belongs to the shown record (fpgamap::shadow::Shadow::result_current); read
    /// by `tick` only while a console SHADOW run's result is kept (`LoopRunner::console`).
    pub console_kept: bool,
}

/// What the fw must do after `LoopRunner::tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopAction {
    /// No new loop run this pass.
    Nothing,
    /// Start the next loop run unless the read-out arbiter refuses the ShadowLoop holder, then report the result with
    /// `LoopRunner::started`. `may_keep` = the run need not carry the FFT take (the pacer does not want it).
    Start { may_keep: bool },
}

/// `SHADOW LOOP`: back-to-back shadow runs (RUN or held), their counts since it was switched on and the decisions of the
/// main-loop pass: the deferred compute first (`begin`), count the ended run and start the next (`tick` / `started`).
/// Pure state; the fw maps `LoopAction` to the shadow calls (W23d).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopRunner {
    pub mode: ShadowLoop,
    pub ok: u32,
    pub failed: u32,
    pub since_ms: u32,
    pub last_fail: Option<&'static str>,
    /// Time of the last failed `start`: the next try waits LOOP_RETRY_MS instead of clearing the results and counting a
    /// failure every pass.
    pub fail_ms: Option<u32>,
    /// FFT pacing: which loop runs carry the FFT take (the others keep the last FFT result).
    pub pacer: fpgamap::take::FftPacer,
    /// Start time + FFT take of the loop run in flight (None: no loop run started yet / it was counted / preempted).
    pub run: Option<(u32, bool)>,
    /// Ok runs that carried the FFT take (SHADOW LOOP? 'fft').
    pub fft: u32,
    /// Deferred FFT compute: the gaps between ok run ends (SHADOW LOOP? 'gapmax' ms, 'gap60' = gaps > GAP_LONG_MS; an
    /// 8K FFT-view cycle can exceed 60 ms, so gap60 is a diagnostic: no unit row judges it, V4693). A
    /// DMM / GEN stay is no gap (crate::loophold::RunGaps::restart).
    pub gaps: crate::loophold::RunGaps,
    /// Trace frames uploaded / dropped since the loop was switched (SHADOW LOOP? 'up' / 'drop'; loop
    /// and console SHADOW runs; the clear upload not counted). A frame is dropped only when a newer run starts
    /// before its upload (or the acquisition setup is gone); a pending swap alone is retried each pass.
    pub up: u32,
    pub span_drop: u32,
    /// `SHADOW LOOP END`: no new loop run starts; the run in flight finishes normally, then the loop is off.
    pub ending: bool,
    /// Loop runs ended waiting since the loop was switched (RunEnd::Waiting; not `failed`).
    pub waiting: u32,
    /// A console SHADOW run was started (`console_started`): no loop run starts while its result is kept
    /// (LoopInputs::console_kept: its spans are the shown record's, or it failed / waited on the still held record), so
    /// `SHADOW?` / `SHADOWS?` read that run and not the loop run started in the pass it ended. Cleared when the result
    /// is no longer kept (RUN, a new record or setup) or by `SHADOW LOOP` (`new`). Console SHADOW is a test command:
    /// meanwhile the loop's re-runs of the same held record (decode reads, hold modes) wait too.
    pub console: bool,
}

impl LoopRunner {
    pub const fn new(mode: ShadowLoop, ms: u32) -> Self {
        LoopRunner { mode, ok: 0, failed: 0, since_ms: ms, last_fail: None, fail_ms: None,
                     pacer: fpgamap::take::FftPacer::new(), run: None, fft: 0,
                     gaps: crate::loophold::RunGaps::new(), up: 0, span_drop: 0, ending: false, waiting: 0,
                     console: false }
    }

    /// Pass start: the loop's FFT take at the last pass / now (NB fft an off -> on edge restarts the pacing) and
    /// whether the pending deferred FFT compute runs first, as the only step of this pass: once `defer_run_us` of run
    /// steps reached `spread_us`, when no run steps (`active` false: no run, or the active run's FFT pops wait for
    /// this compute, fpgamap::shadow::Shadow::fft_pop_waits), or when the pacer waits for it (an FFT take on and defer
    /// mode 1: the pacer wants the FFT; other modes: the FFT is overdue).
    /// `active` = a run is active and its current step does not wait for this compute.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn begin(&mut self, fft_was_on: bool, fft_on: bool, defer_mode: u8, compute_pending: bool, active: bool,
                 defer_run_us: u32, spread_us: u32) -> bool {
        self.pacer.take_switched(fft_was_on, fft_on);
        let pacer_waits = fft_on && if defer_mode == 1 { self.pacer.want_fft() } else { self.pacer.overdue() };
        compute_pending && (defer_run_us >= spread_us || pacer_waits || !active)
    }

    /// The span upload of this pass: a frame went up; frames dropped since the last count.
    #[inline]
    pub fn uploaded(&mut self, uploaded: bool, drops: u32) {
        self.up += uploaded as u32;
        self.span_drop += drops;
    }

    /// `SHADOW LOOP END`: the loop ends after the run in flight (see `tick`).
    #[inline]
    pub fn end(&mut self) {
        self.ending = true;
    }

    /// After the plan steps: count the loop run that ended this pass, end the loop after `SHADOW LOOP END`, or ask for
    /// the next start (RUN or held; not while held, nor within LOOP_RETRY_MS of a failed start). A console SHADOW run
    /// (`run` None) is not counted.
    #[inline]
    pub fn tick(&mut self, i: LoopInputs) -> LoopAction {
        if self.mode == ShadowLoop::Off {
            return LoopAction::Nothing;
        }
        if i.stepped && !i.active {
            if let Some((t0, had_fft)) = self.run.take() {
                let ok = i.end == RunEnd::Spans;
                match i.end {
                    RunEnd::Spans => {
                        (self.ok, self.fft) = (self.ok + 1, self.fft + had_fft as u32);
                        self.gaps.run_ended(i.ms, GAP_LONG_MS);
                    }
                    RunEnd::Failed(e) => (self.failed, self.last_fail) = (self.failed + 1, Some(e)),
                    RunEnd::Waiting => self.waiting += 1,
                    RunEnd::Other => {}
                }
                // FFT pacing: the pacer counts every ended loop run of an FFT config; a failed FFT run leaves no result
                if i.fft_take_on {
                    self.pacer.ran(i.ms.wrapping_sub(t0), had_fft && ok);
                }
            }
        }
        let retry = self.fail_ms.is_none_or(|t| i.ms.wrapping_sub(t) >= LOOP_RETRY_MS);
        // The console run in flight holds the read-out (the ShadowLoop claim is refused); once it ended, its
        // result is kept until it no longer belongs to the shown record
        if self.console && !i.active && !i.console_kept {
            self.console = false;
        }
        if self.ending {
            // SHADOW LOOP END: no new run; off once the run in flight has ended (counted above)
            if !i.active {
                (self.mode, self.ending) = (ShadowLoop::Off, false);
            }
            LoopAction::Nothing
        } else if retry && !i.held && !self.console {
            // FFT-RATE-REFRESH-2 (compute overlap): also over a pending deferred compute; the run's own FFT pops
            // wait for it (fpgamap::shadow FftWait), its display / measure takes do not
            LoopAction::Start { may_keep: !self.pacer.want_fft() }
        } else {
            LoopAction::Nothing
        }
    }

    /// The result of the `LoopAction::Start` start: Ok(the run carries the FFT take) or the failure.
    #[inline]
    pub fn started(&mut self, ms: u32, result: Result<bool, &'static str>) {
        match result {
            Ok(carries_fft) => (self.fail_ms, self.run) = (None, Some((ms, carries_fft))),
            Err(e) => {
                (self.failed, self.last_fail) = (self.failed + 1, Some(e));
                self.fail_ms = Some(ms);
            }
        }
    }

    /// The loop run in flight is aborted or preempted by another run (scan, console SHADOW): it is not counted.
    #[inline]
    pub fn preempted(&mut self) {
        self.run = None;
    }

    /// A console SHADOW run started (it preempted the loop run in flight, `preempted`); no loop run starts while
    /// its result is kept (`console`).
    #[inline]
    pub fn console_started(&mut self) {
        self.preempted();
        self.console = true;
    }

    /// The loop hold ended: the next run starts at once (no retry delay) and the stay is no gap.
    #[inline]
    pub fn hold_ended(&mut self) {
        self.gaps.restart();
        self.fail_ms = None;
    }

    /// SHADOW LOOP? rate: ok runs/s x10 since the loop was switched (0 at no elapsed time).
    pub fn rate10(&self, ms: u32) -> u32 {
        let el = ms.wrapping_sub(self.since_ms);
        if el == 0 { 0 } else { (self.ok as u64 * 10_000 / el as u64) as u32 }
    }
}

/// `may_keep` of the run about to start (fpgamap::shadow::Shadow::start): the pacer lets it skip the FFT take
/// (`LoopAction::Start`), or it carries the decode read. A run carrying the FFT take drops its decode read (start),
/// and since FFT-RATE-REFRESH the pacer wants the take on every run: a decode read would never run in an FFT view.
/// The run with the decode read keeps the last FFT result when there is one (else it carries the take and the
/// decode read comes with the next run).
#[inline]
pub const fn may_keep(pacer_keeps: bool, decode_read: bool) -> bool {
    pacer_keeps || decode_read
}

/// Shadow time per main-loop pass after which no further plan step starts (fw main SHADOW_PASS_BUDGET_US,
/// ../docs/30-take-plan §3). loop-p99 (12-14): with the 512-pop Timing steps (take::TIMING_CHUNK_POPS, <= ~1.35 ms each) a pass's shadow time stays below this +
/// the slowest step (~4.4 ms; the fit rule PASS_FIT_US bounds the chaining by the mean cost). run-rate
///: 3 ms (was 2.5 ms): 2.5 ms split the idle run's ~11.4 ms of busy shadow work into ~5 passes instead of 4,
/// and each pass pays ~0.5 ms of non-shadow work before the next run's CMD_TAKE; a run-mode take answers the first
/// record DONE after it, so that +0.5 ms pushed many runs past a record boundary (a whole record period of READY wait:
/// 53 instead of 63 runs/s at 500 us/div 4K AUTO).
pub const PASS_BUDGET_US: u32 = 3_000;

/// Shadow time a pass may reach with a further step (loop-p99, PLAN loop p99 <= 5 ms): a step is
/// chained only when the pass's shadow time plus that step's expected cost stays within this; the rest of a pass
/// (draw, console, span upload) is ~0.5 ms on the idle unit (12-14: 20 s / 8159 passes minus the LOOP SUMS? shadow
/// sums), so 3.5 ms keeps a pass below the 5 ms bin edge with margin. A step that does not fit runs first next pass.
pub const PASS_FIT_US: u32 = 3_500;

/// Another plan step in the same pass: the last one advanced, the next is a plan step but no compute step (tag >= 10:
/// up to a few ms, only as the first step of a pass), the pass's shadow time is still below the budget and the next
/// step's expected cost (`est_us`, the mean of its tag: diag::StepStats::mean_us) fits PASS_FIT_US.
#[inline]
pub const fn step_again(advanced: bool, next_tag: u8, pass_us: u32, budget_us: u32, est_us: u32) -> bool {
    advanced && next_tag != 0 && next_tag < COMPUTE_BASE_TAG && pass_us < budget_us && pass_us.saturating_add(est_us) <= PASS_FIT_US
}

/// Deferred FFT compute steps per pass: the first (`LoopRunner::begin`) and one further (`defer_again`).
pub const DEFER_CHAIN_MAX: u8 = 2;

/// FFT16-RATE D5: one further deferred FFT compute step in the same pass. A K16 run has 8 compute steps of ~1.47 ms
/// (LOOP? tag 18, 11.74 ms/run on 12-19 unit f18) that ran one per pass: 16 compute passes of ~0.5 ms non-shadow
/// work each (state8 F2). Chained when the last step was a deferred compute step, another is pending, fewer than
/// DEFER_CHAIN_MAX ran in this pass (`defer_n`), the pass is below `budget_us` and the pass's shadow time plus the
/// tag's expected cost (`est_us`: the mean of DEFER_TAG) fits PASS_FIT_US, as `step_again`.
#[inline]
pub const fn defer_again(compute_pending: bool, last_tag: u8, defer_n: u8, pass_us: u32, budget_us: u32, est_us: u32) -> bool {
    compute_pending && last_tag == fpgamap::shadow::DEFER_TAG && defer_n < DEFER_CHAIN_MAX && pass_us < budget_us
        && pass_us.saturating_add(est_us) <= PASS_FIT_US
}

/// Plan compute steps per pass (FFTRATE-CHAIN): the pass's first (a compute step only starts a pass: `step_again`) and
/// one further (`compute_again`).
pub const COMPUTE_CHAIN_MAX: u8 = 2;

/// A plan Compute step's LOOP? tag (COMPUTE_BASE_TAG + n, below DEFER_TAG): not a deferred compute step, the span
/// upload or a decode Pop step (DECODE_TAG is above COMPUTE_BASE_TAG too).
#[inline]
pub const fn is_plan_compute(tag: u8) -> bool {
    tag >= COMPUTE_BASE_TAG && tag < fpgamap::shadow::DEFER_TAG
}

/// FFTRATE-CHAIN (review 12-22 D8): one further plan compute step in the same pass, as `defer_again` does for the
/// deferred ones. An FFT run's compute steps (LOOP? tags 10..17) ran one per pass, ~0.8 ms of non-shadow work each
/// (unit 12-22 work/main/logs/fftsplit_1222_0109.log, LOOP STEPS? max 106 / 2609 / 2621 / 1411 / 1324 / 1324 / 1259 /
/// 1012 us). Chained when the switch is on (`on`, console `SHADOW CHAIN 0|1`, default 1), the last step was a plan
/// compute step and advanced, the next is one too, fewer than COMPUTE_CHAIN_MAX ran in this pass (`compute_n`), the
/// pass is below `budget_us` and the pass's shadow time plus the next tag's mean (`est_us`) fits PASS_FIT_US, as
/// `step_again`: 10+11, 13+14 and 15+16 pair; 12 alone (2.6 ms + 13's 1.35 ms > PASS_FIT_US), 17 alone (cap after 16).
#[inline]
#[allow(clippy::too_many_arguments)]
pub const fn compute_again(on: bool, advanced: bool, last_tag: u8, next_tag: u8, compute_n: u8, pass_us: u32, budget_us: u32,
                           est_us: u32) -> bool {
    on && advanced && is_plan_compute(last_tag) && is_plan_compute(next_tag) && compute_n < COMPUTE_CHAIN_MAX
        && pass_us < budget_us && pass_us.saturating_add(est_us) <= PASS_FIT_US
}

/// FFT-RATE-REFRESH-2 (compute overlap): shadow time of a pass up to which a pending deferred FFT compute step is
/// added behind a READY wait that did not advance (`compute_in_wait`). Such a pass then has at most this + the
/// slowest compute step (2.53 ms, LOOP? tag 18 max of the 12-19 log) = 3.53 ms of shadow time: the PASS_FIT_US level
/// of a pass of chained pops, so the loop p99 keeps its margin.
pub const WAIT_COMPUTE_US: u32 = 1_000;

/// Compute overlap: after this pass's plan steps the run stands at a READY wait (`ready_wait`,
/// fpgamap::shadow::Shadow::ready_wait: the FPGA prepares the read, the MCU has nothing to pop), a deferred FFT
/// compute is pending and the pass is still short: one compute step runs in this pass instead of in a pass of its
/// own later (while the run's FFT pops wait for it, or by the spread). `last_tag` = the last step tag of the pass:
/// not after a compute step (one per pass). The step may end after READY came (by at most its own time); it
/// still saves its own pass, so the run never ends later than without it.
#[inline]
pub const fn compute_in_wait(compute_pending: bool, ready_wait: bool, last_tag: u8, pass_us: u32) -> bool {
    compute_pending && ready_wait && last_tag != fpgamap::shadow::DEFER_TAG && pass_us <= WAIT_COMPUTE_US
}

/// LOOP? step tag of a Take step (fpgamap::shadow::Shadow::step_tag: CMD_TAKE / CMD_REWINDOW).
pub use fpgamap::shadow::TAKE_TAG;

/// run-rate: the run just started this pass takes its record in the same pass (its first step, the CMD_TAKE,
/// ~0.12 ms) when that step fits the pass like a chained step (`step_again`). A run-mode take answers the first record
/// DONE after the take (fpga/hds307s readout.py cmd_take: slot.mark), and the recorder records continuously, so the
/// READY wait of a run is the time to the next record end: a take one pass later (~0.5 ms of non-shadow work) misses
/// that record end more often and then waits one whole record period more.
#[inline]
pub const fn take_at_start(started: bool, next_tag: u8, pass_us: u32, budget_us: u32, est_us: u32) -> bool {
    started && next_tag == TAKE_TAG && step_again(true, next_tag, pass_us, budget_us, est_us)
}
