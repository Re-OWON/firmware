//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Saver {
    /// Record the running state (a difference restarts the debounce) and the generator state (taken
    /// silently: a generator change alone arms no write (flash wear), it rides the next save).
    #[inline(never)]
    pub(super) fn note(&mut self, app: &App, ms: u32) {
        if self.saved.take(saved_form(app.saved_state()), app.gen_settings().saved_bytes()) {
            self.touch(ms);
        }
        self.stale = false;
    }
}
