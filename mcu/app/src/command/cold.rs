//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl App {
    /// Event list jump: the horizontal position that puts record sample `sample` of the shown
    /// record in the screen centre, clamped like every horizontal move (a held record pans, a
    /// running one restarts). false = nothing started.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn list_jump<P: Ports>(&mut self, ports: &mut P, sample: u32) -> bool {
        let Some(shown) = self.acq_setup else { return false };
        let acq = shown.record_acq(ports.record_split()).derive();
        self.user.h_pos_ps = scope_core::decode::table::centre_h_pos_ps(
            sample,
            acq.trig_sample,
            acq.rate_milli_sps(),
        );
        controls::clamp_ranges(&mut self.user, ports.trig_means());
        self.restart_with(ports);
        true
    }
}
