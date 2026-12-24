//! Shadow-loop hold on the DMM and GEN screens: the loop starts no new run while
//! the DMM or GEN screen is shown, because nothing shows its result there and it costs loop time and DMM poll latency.
//! A Self-cal needs the runs (it reads their measurements, also when started remotely in any mode), so it lifts the hold.
//! Pure logic (host tests in loop_gate_tests.rs); the fw main loop calls `LoopHold::step` once per pass and `RunGaps` at every
//! ended run. Console SHADOW single runs and CHn? read-outs are no loop runs and stay allowed.

/// The hold decision of one pass: DMM or GEN screen (`on_dmm_or_gen`), and no Self-cal running.
pub const fn holds(on_dmm_or_gen: bool, selfcal_running: bool) -> bool {
    on_dmm_or_gen && !selfcal_running
}

/// What changed in the hold at this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldStep {
    Same,
    /// The hold starts: the measurement values of the scope run are stale.
    Begins,
    /// The hold ends: the next run starts as a fresh one (no gap across the stay, no retry delay).
    Ends,
}

/// The hold state across passes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoopHold {
    held: bool,
}

impl LoopHold {
    pub const fn new() -> Self {
        LoopHold { held: false }
    }

    /// True = no new loop run starts.
    pub const fn held(&self) -> bool {
        self.held
    }

    /// The hold of this pass (`holds`) and its edge against the previous pass.
    pub fn step(&mut self, on_dmm_or_gen: bool, selfcal_running: bool) -> HoldStep {
        let now = holds(on_dmm_or_gen, selfcal_running);
        let step = match (self.held, now) {
            (false, true) => HoldStep::Begins,
            (true, false) => HoldStep::Ends,
            _ => HoldStep::Same,
        };
        self.held = now;
        step
    }
}

/// Gaps between the ends of ok loop runs (SHADOW LOOP? gapmax / gap60: the update unevenness of the trace).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunGaps {
    /// End time of the last ok run (None: no run since the loop was switched on or the hold ended).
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
