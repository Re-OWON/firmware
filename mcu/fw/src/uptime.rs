//! App time base: no timer peripheral is taken. The DWT cycle counter (enabled in main, 120 MHz,
//! wraps every 35.8 s) is extended to 64 bit by polling: `update` must run at least once per wrap.
//! It runs every main-loop pass AND from the watchdog kick closure because one pass can exceed 35.8
//! s (spi_flash waits, status_page), but kick() runs inside those waits at least once per FWDGT
//! period (~19 s < 35.8 s), so no wrap is lost. `update` takes `&self` (Cell) so the kick closure
//! and the main loop share one Uptime.
//! Users: auto power-off, UI timing, key repeat (ms resolution).

use core::cell::Cell;

pub struct Uptime {
    last: Cell<u32>,
    cycles: Cell<u64>,
}

impl Uptime {
    pub fn new(now: u32) -> Self {
        Uptime { last: Cell::new(now), cycles: Cell::new(0) }
    }

    /// Call with Clock::now_cycles() every main-loop pass and from the kick closure (at least once per 35.8 s wrap).
    pub fn update(&self, now: u32) {
        self.cycles.set(self.cycles.get() + u64::from(now.wrapping_sub(self.last.get())));
        self.last.set(now);
    }

    pub fn ms(&self) -> u64 {
        self.cycles.get() / u64::from(crate::clock::CYCLES_PER_MS)
    }

    /// `ms` on the wrapping 32-bit counter the passes compare with (`app::timers::reached`).
    pub fn ms32(&self) -> u32 {
        self.ms() as u32
    }
}
