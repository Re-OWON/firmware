//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl App {
    /// The held record the horizontal position moves (`HeldRecord`); None = running, or nothing
    /// started.
    #[inline(never)]
    pub(crate) fn held_record<P: Ports>(&self, ports: &mut P) -> Option<HeldRecord> {
        let shown = self.acq_setup?;
        ports.held(&shown).then(|| HeldRecord { shown, rec: ports.record() })
    }

    /// The user's Setup as the next record starts with it: a horizontal position that a held
    /// record allowed comes back into the range of the record this Setup makes.
    #[inline(never)]
    pub(crate) fn setup_to_start(&mut self) -> Setup {
        let mut user = *self.user;
        controls::clamp_h_pos(&mut user, None);
        if user != *self.user {
            *self.user = user;
        }
        user
    }

    /// Event list jump: the horizontal position that puts record sample `sample` of the shown
    /// record in the screen centre, clamped like every horizontal move (a held record pans, a
    /// running one restarts). false = nothing started.
    #[inline(never)]
    pub fn list_jump<P: Ports>(&mut self, ports: &mut P, sample: u32) -> bool {
        let Some(shown) = self.acq_setup else { return false };
        let acq = shown.record_acq(ports.record().split).derive();
        self.user.h_pos_ps = scope_core::decode::table::centre_h_pos_ps(
            sample,
            acq.trig_sample,
            acq.rate_milli_sps(),
        );
        let held = self.held_record(ports);
        controls::clamp_h_pos(&mut self.user, held.as_ref());
        self.restart_with(ports);
        true
    }
}
