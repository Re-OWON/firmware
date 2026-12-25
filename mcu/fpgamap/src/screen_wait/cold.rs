//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl<'r> ScreenWait<'r> {
    /// Releases a taken record (the message was dropped by a device clear, the deadline passed,
    /// the acquisition
    /// changed).
    pub fn abort<B: Bus>(&mut self, bus: &mut B) {
        if let (Some(_), Some(mut claim)) = (self.taken.take(), self.claim.take()) {
            crate::window::release(bus, &mut claim);
        }
    }
}
