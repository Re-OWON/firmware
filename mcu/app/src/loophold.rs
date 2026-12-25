//! TakeRunner-loop hold on the DMM and GEN screens: the loop starts no new run while
//! the DMM or GEN screen is shown, because nothing shows its result there and it costs loop time and DMM poll latency.
//! A Self-cal needs the runs (it reads their measurements, also when started remotely in any mode), so it lifts the hold.
//! Pure logic (host tests in loop_gate_tests.rs); the fw main loop calls `LoopHold::step` once per pass
//! (`RunGaps` is in take_loop.rs). Console SHADOW single runs and CHn? read-outs are no loop runs
//! and stay allowed.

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
