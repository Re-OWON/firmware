//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

impl Timers {
    /// The backlight duty (per mille) to write now.
    #[inline(never)] // one copy: every screen view asks for it
    pub fn duty(&self, settings: &UserSettings) -> u16 {
        self.lamp.duty(self.curve, settings)
    }
}
