//! The halves sweep of the console `SCAL HALF? .. SWEEP` (a debug command: the `debug-cmds` feature
//! only): the
//! position steps over the Self-cal run of the parent module.
use super::{NoStart, SWEEP_READ_MS, SelfCalState, SweepAnswer, SweepEvent};
use crate::command::{App, Ports};
use crate::timers::reached;
use fpgamap::selfcal::{Correction, Fail, SWEEP_POINTS, SelfCal, SweepStep};

impl App {
    /// Console `SCAL HALF? <ch> <range> SWEEP` (ch 0-based): the same call returns `Run` until the
    /// next position is measured, then that position once (its index, the means of the even and of
    /// the odd samples or the failure); the following position is measured after that reply. So
    /// nothing is kept beyond one position, and the sweep waits for the console. It ends after the
    /// position SWEEP_POINTS - 1 with `in_force` and the user's acquisition back, or at a key /
    /// console restart (`selfcal_cancel`). Nothing is stored; refused while a Self-cal, probe or
    /// autoset runs.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_sweep<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
        ch: u8,
        range: u8,
        in_force: &Correction,
    ) -> SweepAnswer {
        if let Some(r) = self.selfcal.run_mut() {
            if !r.model.is_sweep() || r.probe_of() != Some((ch, range)) {
                return SweepAnswer::Busy;
            }
            let Some(ev) = SweepEvent::of(core::mem::replace(&mut r.sweep_done, SweepStep::Again))
            else {
                return SweepAnswer::Run;
            };
            if ev.idx() + 1 < SWEEP_POINTS {
                // the position is answered; no acquisition for the next one: it ends as a failure
                // (`sweep_step`), the console's next call goes on or ends the sweep
                if !self.selfcal_apply(ports, ms) {
                    if let Some(r) = self.selfcal.step_mut() {
                        r.sweep_done = r.model.sweep_fail(Fail::NoAcq);
                        r.due_ms = ms.wrapping_add(SWEEP_READ_MS);
                    }
                }
                return SweepAnswer::Event(ev);
            }
            let back = self.selfcal.back();
            self.selfcal = SelfCalState::Idle;
            self.probe_end(ports, back);
            return SweepAnswer::Event(ev);
        }
        match self.probe_start(ports, ms, SelfCal::sweep, (ch, range), in_force) {
            Ok(()) => SweepAnswer::Run,
            Err(NoStart::Busy) => SweepAnswer::Busy,
            Err(NoStart::NoCal) => SweepAnswer::NoCal,
            Err(NoStart::NoAcq) => SweepAnswer::NoAcq,
        }
    }

    /// A sweep's step on the averaged samples: the next record of the position, or the position's
    /// result kept in the model until the console reads it. A position the console does not read
    /// within SWEEP_READ_MS ends the sweep (the host went away): the user's acquisition and the
    /// correction in force before it come back, and the Self-cal does not hold the auto power-off
    /// any more.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn sweep_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let Some(r) = self.selfcal.step_mut() else {
            return;
        };
        if r.sweep_done != SweepStep::Again {
            if reached(ms, r.due_ms) {
                let back = self.selfcal.back();
                self.selfcal = SelfCalState::Idle;
                self.probe_end(ports, back);
            }
            return;
        }
        r.last_m = r.acc.result();
        let step = match ports.cal_master() {
            None => r.model.sweep_fail(Fail::NoMaster),
            Some(master) => r.model.sweep_step(&master, r.last_m),
        };
        r.sweep_done = step;
        if step != SweepStep::Again {
            r.due_ms = ms.wrapping_add(SWEEP_READ_MS);
            return;
        }
        // no acquisition: the position fails, the console's next call goes on or ends the sweep
        if !self.selfcal_apply(ports, ms) {
            if let Some(r) = self.selfcal.step_mut() {
                r.sweep_done = r.model.sweep_fail(Fail::NoAcq);
                r.due_ms = ms.wrapping_add(SWEEP_READ_MS);
            }
        }
    }
}
