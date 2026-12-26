//! App time base: no timer peripheral is taken. The DWT cycle counter (enabled in main, 120 MHz,
//! wraps every 35.8 s) is extended to 64 bit by polling: `update` must run at least once per wrap.
//! It runs every main-loop pass AND from the watchdog kick closure because one pass can exceed 35.8
//! s (drive_flash waits, status_page), but kick() runs inside those waits at least once per FWDGT
//! period (~19 s < 35.8 s), so no wrap is lost. `update` takes `&self` (Cell) so the kick closure
//! and the main loop share one Uptime.
//! Users: auto power-off, UI timing, key repeat (ms resolution).

use core::cell::Cell;

pub struct Uptime {
    last: Cell<u32>,
    /// Whole milliseconds since `new`.
    ms: Cell<u64>,
    /// Cycles since the last whole millisecond (< `CYCLES_PER_MS`).
    rest: Cell<u32>,
}

impl Uptime {
    pub fn new(now: u32) -> Self {
        Uptime { last: Cell::new(now), ms: Cell::new(0), rest: Cell::new(0) }
    }

    /// Call with Clock::now_cycles() every main-loop pass and from the kick closure (at least once
    /// per 35.8 s wrap).
    pub fn update(&self, now: u32) {
        const CYCLES_PER_MS: u32 = crate::clock::CYCLES_PER_MS;
        let elapsed = now.wrapping_sub(self.last.get());
        // rest < CYCLES_PER_MS and elapsed % CYCLES_PER_MS < CYCLES_PER_MS: the sum fits u32.
        let rest = self.rest.get() + elapsed % CYCLES_PER_MS;
        let carry = u64::from(elapsed / CYCLES_PER_MS) + u64::from(rest >= CYCLES_PER_MS);
        self.ms.set(self.ms.get() + carry);
        self.rest.set(rest % CYCLES_PER_MS);
        self.last.set(now);
    }

    pub fn ms(&self) -> u64 {
        self.ms.get()
    }

    /// `ms` on the wrapping 32-bit counter the passes compare with (`app::timers::reached`).
    pub fn ms32(&self) -> u32 {
        self.ms() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::Uptime;
    use crate::clock::CYCLES_PER_MS;

    #[test]
    fn ms_is_the_floor_of_total_cycles_over_a_wrap_and_short_steps() {
        let up = Uptime::new(0xFFFF_0000);
        let mut now = 0xFFFF_0000u32;
        let mut total = 0u64;
        for step in [1, CYCLES_PER_MS - 1, 2, CYCLES_PER_MS, 0x8000_0000, 7 * CYCLES_PER_MS + 5] {
            now = now.wrapping_add(step);
            total += u64::from(step);
            up.update(now);
            assert_eq!(up.ms(), total / u64::from(CYCLES_PER_MS));
        }
        assert_eq!(up.ms32(), up.ms() as u32);
    }
}
