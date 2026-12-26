//! The RAM loader's staging tracker: the pure state of taking a loader image into the staging
//! buffer over the console, without any hardware. The fw handler (fw console_cmd::ram_loader) owns
//! one, does the byte writes into the staging view and the start; this type decides begin / write /
//! complete / time-out / cancel and so catches a missing or a doubled line. While it is `active`
//! the fw holds the acquisition off (the staging buffer is the take-run memory); a cancel or a
//! time-out clears it and the acquisition runs again. Pure logic (host tests below); the fw feeds
//! it the uptime ms.

use settings::loader_image::MAX_LEN;

/// The take drops if no begin or write came for this long (ms). One owner (the fw feeds it to
/// `tick`); the host sends the next line well inside it.
pub const TIMEOUT_MS: u32 = 5000;

/// Why a `begin` or a `write` is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// The declared image length is 0 or over `settings::loader_image::MAX_LEN`.
    Length,
    /// A write or a start with no image being taken (`RAMLOADW` / `RAMLOADGO` before `RAMLOAD`).
    NotStarted,
    /// The write's offset is not the cursor: a line is missing or doubled.
    Gap { expected: u32, got: u32 },
    /// The write would run past the declared image length.
    Overrun,
}

/// The image being taken: its declared length, how many bytes are in, and the uptime ms of the last
/// begin or write (the time-out measures from here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Active {
    len: u32,
    cursor: u32,
    last_ms: u32,
}

/// The staging tracker. `Default` = idle (no image being taken).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RamLoader {
    active: Option<Active>,
}

impl RamLoader {
    pub const fn new() -> Self {
        RamLoader { active: None }
    }

    /// Whether an image is being taken (the fw holds the acquisition off while this is true).
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    /// The declared length of the image being taken, in bytes; None when idle. The fw stages into
    /// and checks exactly this many bytes.
    pub fn image_len(&self) -> Option<u32> {
        self.active.map(|a| a.len)
    }

    /// Bytes taken so far; None when idle.
    pub fn cursor(&self) -> Option<u32> {
        self.active.map(|a| a.cursor)
    }

    /// `RAMLOAD <len>`: start taking an image of `len` bytes (`now_ms` = the uptime). A length of 0
    /// or over `MAX_LEN` is refused and the state is unchanged; else any image in flight is dropped
    /// and the cursor starts at 0.
    pub fn begin(&mut self, len: u32, now_ms: u32) -> Result<(), LoadError> {
        if len == 0 || len as usize > MAX_LEN {
            return Err(LoadError::Length);
        }
        self.active = Some(Active { len, cursor: 0, last_ms: now_ms });
        Ok(())
    }

    /// `RAMLOADW <off> <bytes>`: `n` bytes offered at byte offset `off`. The offset must equal the
    /// cursor (so a missing or a doubled line is caught) and the write must stay inside the
    /// declared length. On success the cursor advances by `n` and the time-out clock resets to
    /// `now_ms`.
    pub fn write(&mut self, off: u32, n: u32, now_ms: u32) -> Result<(), LoadError> {
        let a = self.active.as_mut().ok_or(LoadError::NotStarted)?;
        if off != a.cursor {
            return Err(LoadError::Gap { expected: a.cursor, got: off });
        }
        if n > a.len - a.cursor {
            return Err(LoadError::Overrun);
        }
        a.cursor += n;
        a.last_ms = now_ms;
        Ok(())
    }

    /// Whether every declared byte is in (the image is whole and may be started).
    pub fn complete(&self) -> bool {
        self.active.is_some_and(|a| a.cursor == a.len)
    }

    /// A pass at uptime `now_ms`: if an image is being taken and the last begin or write was more
    /// than `timeout_ms` ago, the take is dropped (the acquisition runs again) and this returns
    /// true. Uptime ms wraps; the span is read as a wrapping difference.
    pub fn tick(&mut self, now_ms: u32, timeout_ms: u32) -> bool {
        match self.active {
            Some(a) if now_ms.wrapping_sub(a.last_ms) >= timeout_ms => {
                self.active = None;
                true
            }
            _ => false,
        }
    }

    /// `RAMLOADX`: drop any image being taken (the acquisition runs again).
    pub fn cancel(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_bounds_the_declared_length() {
        let mut rl = RamLoader::new();
        assert_eq!(rl.begin(0, 0), Err(LoadError::Length));
        assert_eq!(rl.begin(MAX_LEN as u32 + 1, 0), Err(LoadError::Length));
        assert!(!rl.active(), "a refused begin takes no image");
        assert_eq!(rl.begin(MAX_LEN as u32, 0), Ok(()));
        assert_eq!(rl.image_len(), Some(MAX_LEN as u32));
        assert_eq!(rl.begin(1, 0), Ok(()), "the exact limit and the smallest image pass");
    }

    #[test]
    fn a_write_before_a_begin_is_refused() {
        let mut rl = RamLoader::new();
        assert_eq!(rl.write(0, 4, 0), Err(LoadError::NotStarted));
    }

    #[test]
    fn writes_in_order_fill_the_image_and_complete() {
        let mut rl = RamLoader::new();
        rl.begin(300, 0).unwrap();
        assert!(!rl.complete());
        for off in (0..256).step_by(128) {
            assert_eq!(rl.write(off, 128, 0), Ok(()));
        }
        assert_eq!(rl.cursor(), Some(256));
        assert!(!rl.complete(), "not every byte is in yet");
        assert_eq!(rl.write(256, 44, 0), Ok(()));
        assert!(rl.complete());
    }

    #[test]
    fn a_missing_or_doubled_line_is_caught_by_the_offset() {
        let mut rl = RamLoader::new();
        rl.begin(300, 0).unwrap();
        rl.write(0, 128, 0).unwrap();
        // a doubled line (offset 0 again)
        assert_eq!(rl.write(0, 128, 0), Err(LoadError::Gap { expected: 128, got: 0 }));
        // a missing line (offset jumps past the cursor)
        assert_eq!(rl.write(256, 44, 0), Err(LoadError::Gap { expected: 128, got: 256 }));
        // the right next line still fits
        assert_eq!(rl.write(128, 128, 0), Ok(()));
    }

    #[test]
    fn a_write_past_the_declared_length_is_refused() {
        let mut rl = RamLoader::new();
        rl.begin(200, 0).unwrap();
        rl.write(0, 128, 0).unwrap();
        assert_eq!(rl.write(128, 128, 0), Err(LoadError::Overrun));
        assert_eq!(rl.write(128, 72, 0), Ok(()));
        assert!(rl.complete());
    }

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

    #[test]
    fn cancel_drops_the_take() {
        let mut rl = RamLoader::new();
        rl.begin(300, 0).unwrap();
        rl.write(0, 128, 0).unwrap();
        rl.cancel();
        assert!(!rl.active());
        assert_eq!(rl.write(128, 128, 0), Err(LoadError::NotStarted));
    }
}
