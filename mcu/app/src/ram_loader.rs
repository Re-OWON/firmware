//! The app's take of a RAM loader image over the console: the rules of `settings::loader_take` and
//! the time-out. The fw handler (fw console_cmd::ram_loader) owns one, does the byte writes into
//! the staging view and the start. While it is `active` the fw holds the acquisition off (the
//! staging buffer is the take-run memory); a cancel or a time-out clears it and the acquisition
//! runs again. The fw feeds it the uptime ms.

use settings::loader_take::{LoadError, Take};

/// The take drops if no begin or write came for this long (ms). One owner (the fw feeds it to
/// `tick`); the host sends the next line well inside it.
pub const TIMEOUT_MS: u32 = 5000;

/// The staging tracker. `Default` = idle (no image being taken).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RamLoader {
    take: Take,
    /// The uptime ms of the last begin or write (the time-out measures from here).
    last_ms: u32,
}

impl RamLoader {
    pub const fn new() -> Self {
        RamLoader { take: Take::new(), last_ms: 0 }
    }

    /// Whether an image is being taken (the fw holds the acquisition off while this is true).
    pub fn active(&self) -> bool {
        self.take.active()
    }

    /// The declared length of the image being taken, in bytes; None when idle. The fw stages into
    /// and checks exactly this many bytes.
    pub fn image_len(&self) -> Option<u32> {
        self.take.image_len()
    }

    /// `RAMLOAD <len>` at uptime `now_ms` (`Take::begin`).
    pub fn begin(&mut self, len: u32, now_ms: u32) -> Result<(), LoadError> {
        self.take.begin(len)?;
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

    /// A pass at uptime `now_ms`: if an image is being taken and the last begin or write was more
    /// than `timeout_ms` ago, the take is dropped (the acquisition runs again) and this returns
    /// true. Uptime ms wraps; the span is read as a wrapping difference.
    pub fn tick(&mut self, now_ms: u32, timeout_ms: u32) -> bool {
        let late = self.active() && now_ms.wrapping_sub(self.last_ms) >= timeout_ms;
        if late {
            self.cancel();
        }
        late
    }

    /// `RAMLOADX`: drop any image being taken (the acquisition runs again).
    pub fn cancel(&mut self) {
        self.take.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_times_out_but_a_write_keeps_it_alive() {
        let mut rl = RamLoader::new();
        rl.begin(300, 1_000).unwrap();
        assert!(!rl.tick(1_000 + 4_999, 5_000), "under the time-out it stays");
        rl.write(0, 128, 6_000).unwrap(); // a write resets the clock
        assert!(!rl.tick(6_000 + 4_999, 5_000));
        assert!(rl.tick(6_000 + 5_000, 5_000), "past the time-out it is dropped");
        assert!(!rl.active());
        assert!(!rl.tick(10_000_000, 5_000), "idle never times out");
    }

    #[test]
    fn time_out_reads_the_uptime_span_across_a_wrap() {
        let mut rl = RamLoader::new();
        let start = u32::MAX - 100;
        rl.begin(300, start).unwrap();
        assert!(!rl.tick(start.wrapping_add(4_999), 5_000));
        assert!(rl.tick(start.wrapping_add(5_000), 5_000));
    }
}
