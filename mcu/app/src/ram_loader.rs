//! The app's take of a RAM loader image over the console: the rules of `settings::loader_take`,
//! the time-out and the one-way rule. The fw handler (fw console_cmd::ram_loader) owns one, does
//! the byte writes into the staging view and the start. The staging buffer is the take-run memory,
//! so from the first `RAMLOAD` on the take owns it for good: it ends in the loader or, on a cancel,
//! a time-out or a refused start, in a restart of the scope (`ended`). The fw feeds the uptime ms.

use settings::loader_take::{LoadError, Take};

/// The take ends if no begin or write came for this long (ms). One owner (the fw feeds it to
/// `tick`); the host sends the next line well inside it.
pub const TIMEOUT_MS: u32 = 5000;

/// Why `RAMLOAD <len>` was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginRefusal {
    /// `len` is not the length of a loader image.
    Length,
    /// A take has ended: the scope restarts, no new take before that.
    Restarting,
}

/// The staging tracker. `Default` = idle (no image was taken since the start of the scope).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RamLoader {
    take: Take,
    /// The uptime ms of the last begin or write (the time-out measures from here).
    last_ms: u32,
    /// A take was begun and has ended without a start: the fw restarts the scope.
    ended: bool,
}

impl RamLoader {
    pub const fn new() -> Self {
        RamLoader { take: Take::new(), last_ms: 0, ended: false }
    }

    /// Whether a take owns the staging buffer: from the first accepted `RAMLOAD` until the reset
    /// (never false again). The fw runs no user of the take-run memory while this is true.
    pub fn active(&self) -> bool {
        self.take.active() || self.ended
    }

    /// Whether a take has ended without a start: the fw restarts the scope.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The declared length of the image being taken, in bytes; None when idle or ended. The fw
    /// stages into and checks exactly this many bytes.
    pub fn image_len(&self) -> Option<u32> {
        self.take.image_len()
    }

    /// `RAMLOAD <len>` at uptime `now_ms` (`Take::begin`); a running take starts over.
    pub fn begin(&mut self, len: u32, now_ms: u32) -> Result<(), BeginRefusal> {
        if self.ended {
            return Err(BeginRefusal::Restarting);
        }
        self.take.begin(len).map_err(|_| BeginRefusal::Length)?;
        self.last_ms = now_ms;
        Ok(())
    }

    /// `RAMLOADW <off> <bytes>`: `n` bytes at `off` (`Take::write`). A good one resets the
    /// time-out clock to `now_ms`.
    pub fn write(&mut self, off: u32, n: u32, now_ms: u32) -> Result<(), LoadError> {
        self.take.write(off, n)?;
        self.last_ms = now_ms;
        Ok(())
    }

    /// Whether every declared byte is in (the image is whole and may be started).
    pub fn complete(&self) -> bool {
        self.take.complete()
    }

    /// A pass at uptime `now_ms`: an image being taken whose last begin or write was `timeout_ms`
    /// or more ago ends the take (`end`). Uptime ms wraps; the span is read as a wrapping
    /// difference.
    pub fn tick(&mut self, now_ms: u32, timeout_ms: u32) {
        if self.take.active() && now_ms.wrapping_sub(self.last_ms) >= timeout_ms {
            self.end();
        }
    }

    /// `RAMLOADX`, the time-out or a refused start: the image being taken is dropped and the take
    /// has ended. Without a take nothing happens.
    pub fn end(&mut self) {
        if self.take.active() {
            self.take.cancel();
            self.ended = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_times_out_but_a_write_keeps_it_alive() {
        let mut rl = RamLoader::new();
        rl.begin(300, 1_000).unwrap();
        rl.tick(1_000 + 4_999, 5_000);
        assert!(!rl.ended(), "under the time-out it stays");
        rl.write(0, 128, 6_000).unwrap(); // a write resets the clock
        rl.tick(6_000 + 4_999, 5_000);
        assert!(!rl.ended());
        rl.tick(6_000 + 5_000, 5_000);
        assert!(rl.ended(), "past the time-out it has ended");
    }

    #[test]
    fn time_out_reads_the_uptime_span_across_a_wrap() {
        let mut rl = RamLoader::new();
        let start = u32::MAX - 100;
        rl.begin(300, start).unwrap();
        rl.tick(start.wrapping_add(4_999), 5_000);
        assert!(!rl.ended());
        rl.tick(start.wrapping_add(5_000), 5_000);
        assert!(rl.ended());
    }

    #[test]
    fn an_ended_take_owns_the_buffer_for_good_and_refuses_a_new_one() {
        let mut rl = RamLoader::new();
        rl.begin(300, 0).unwrap();
        rl.begin(300, 0).unwrap(); // a running take starts over
        rl.end();
        assert!(rl.active() && rl.ended());
        assert_eq!(rl.begin(300, 0), Err(BeginRefusal::Restarting));
        assert_eq!(rl.write(0, 4, 0), Err(LoadError::NotStarted));
        assert_eq!(rl.image_len(), None);
    }

    #[test]
    fn without_a_take_nothing_ends_and_nothing_times_out() {
        let mut rl = RamLoader::new();
        rl.end();
        rl.tick(10_000_000, 5_000);
        assert!(!rl.active() && !rl.ended());
        assert_eq!(rl.begin(0, 0), Err(BeginRefusal::Length));
        assert!(!rl.active(), "a refused begin starts no take");
    }
}
