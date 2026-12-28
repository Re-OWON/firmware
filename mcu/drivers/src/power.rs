//! Watchdog and the power key, shared by the app, the own bootloader and the RAM loader: one
//! source, so all kick the same free watchdog and switch the unit off on the same key press.

use crate::clock;
use crate::gpio::PortA;
use gd32f3::gd32f303 as pac;

/// FWDGT: 40 kHz / 256, 3000 counts = 19.2 s, the span the app is built for.
const WATCHDOG_DIV_256: u32 = 6;
const WATCHDOG_RELOAD: u32 = 3000 - 1;
const DHCSR: *const u32 = 0xE000_EDF0 as *const u32;
const C_DEBUGEN: u32 = 1;
/// Power key held this long without a valid app = off.
const POWER_OFF_CYCLES: u32 = clock::SYSCLK_HZ;

pub fn debugger_attached() -> bool {
    // SAFETY: DHCSR is always readable.
    unsafe { DHCSR.read_volatile() & C_DEBUGEN != 0 }
}

/// Start the watchdog, except under a debugger (as the installed stub does): a halted core must not
/// be reset.
pub fn start_watchdog(fwdgt: &pac::FWDGT) {
    if debugger_attached() {
        return;
    }
    // SAFETY: documented key values and field ranges.
    unsafe {
        fwdgt.ctl.write(|w| w.bits(0xCCCC)); // start (switches the 40 kHz oscillator on)
        fwdgt.ctl.write(|w| w.bits(0x5555)); // allow PSC / RLD
        fwdgt.psc.write(|w| w.bits(WATCHDOG_DIV_256));
        fwdgt.rld.write(|w| w.bits(WATCHDOG_RELOAD));
        // both values must have reached the 40 kHz domain before the reload, else it reloads the
        // old one (some 100 us each; bounded: a watchdog that does not answer must not stop the
        // boot)
        for _ in 0..100_000 {
            if fwdgt.stat.read().bits() & 3 == 0 {
                break;
            }
        }
        fwdgt.ctl.write(|w| w.bits(0xAAAA));
    }
}

/// Switches the unit off on a new press of the power key (the press that switched it on does not
/// count).
pub struct PowerKey {
    released: bool,
    since: u32,
}

impl Default for PowerKey {
    fn default() -> Self {
        PowerKey::new()
    }
}

impl PowerKey {
    pub fn new() -> Self {
        PowerKey { released: false, since: 0 }
    }

    pub fn poll(&mut self, port: &PortA, now: u32) {
        if !port.power_key_pressed() {
            self.released = true;
            self.since = now;
        } else if self.released && now.wrapping_sub(self.since) > POWER_OFF_CYCLES {
            port.release_power_hold();
        }
    }
}
