//! Power switch key (HDS300 manual front-panel key #13) on PA0: pull-down input, high while
//! pressed.
//! The unit switches off when PA0 stays high for 1.65 s; switching off = PA1 (power hold) low. The
//! key is still held from the switch-on press when the app starts, so a press only counts
//! after the key was seen released once.

use crate::gpio::PortA;

/// Hold time that switches the unit off (1.65 s, the hold time the user knows from the original
/// firmware), in core cycles at 120 MHz.
const HOLD_TO_POWER_OFF_CYCLES: u32 = crate::clock::CYCLES_PER_MS * 1_650;
/// Hold time while a debugger is attached or was used this power cycle: 5 s, so a short
/// press during an SWD session does not drop PA1 under the debugger. Max 35 s (32-bit DWT cycle
/// counter at 120 MHz).
const HOLD_TO_POWER_OFF_DEBUG_CYCLES: u32 = crate::clock::SYSCLK_HZ * 5;

pub struct PowerKey {
    released_since_boot: bool,
    pressed_since: Option<u32>,
}

impl PowerKey {
    /// PA0 is configured by `gpio::PortA::take`.
    pub fn new() -> Self {
        PowerKey { released_since_boot: false, pressed_since: None }
    }
}

impl PowerKey {
    /// Call from the main loop with the DWT cycle counter; returns true when the unit must switch
    /// off now.
    pub fn poll(&mut self, port: &PortA, now_cycles: u32) -> bool {
        let pressed = port.power_key_pressed();
        if !pressed {
            self.released_since_boot = true;
            self.pressed_since = None;
            return false;
        }
        if !self.released_since_boot {
            return false;
        }
        let since = *self.pressed_since.get_or_insert(now_cycles);
        let hold = if crate::fault::debugger_seen() {
            HOLD_TO_POWER_OFF_DEBUG_CYCLES
        } else {
            HOLD_TO_POWER_OFF_CYCLES
        };
        now_cycles.wrapping_sub(since) >= hold
    }
}
