//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl App {
    /// Start the model's current step (its correction in force); false when the acquisition does
    /// not
    /// start. In place (moving the run by value cost a 2660 B frame); own frame (stack-frame budget
    /// check).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn selfcal_apply<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        let Some(r) = self.selfcal.step_mut() else {
            return false;
        };
        let s = r.model.setup();
        ports.set_correction(r.model.current());
        r.due_ms = ms.wrapping_add(r.model.settle_ms());
        r.give_up_ms = r.due_ms.wrapping_add(Self::update_wait_ms(&s, u32::from(AVG_UPDATES)));
        r.acc = Acc::default();
        let _ = self.start(Start::SelfCalStep(s), ports);
        self.acq_setup.is_some()
    }
}
