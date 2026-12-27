//! Taking a RAM loader image (`loader_image`) row by row: the rules both starters share, our app
//! (its console) and the own bootloader (the serial port of its rescue). `Take` decides whether a
//! row fits, so a missing or a doubled row is caught; the caller owns the buffer and writes the
//! bytes. No clock: the app's time-out is its own (`app::ram_loader`).

use crate::loader_image::MAX_LEN;

/// Why a `begin` or a `write` is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// The declared image length is 0 or over `MAX_LEN`.
    Length,
    /// A write with no image being taken.
    NotStarted,
    /// The write's offset is not the cursor: a row is missing or doubled.
    Gap { expected: u32, got: u32 },
    /// The write would run past the declared image length.
    Overrun,
}

/// The image being taken: its declared length and how many bytes are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Active {
    len: u32,
    cursor: u32,
}

/// The take. `Default` = idle (no image being taken).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Take {
    active: Option<Active>,
}

impl Take {
    pub const fn new() -> Self {
        Take { active: None }
    }

    /// Whether an image is being taken.
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    /// The declared length of the image being taken, in bytes; None when idle.
    pub fn image_len(&self) -> Option<u32> {
        self.active.map(|a| a.len)
    }

    /// Start taking an image of `len` bytes. A length of 0 or over `MAX_LEN` is refused and the
    /// state is unchanged; else any image in flight is dropped and the cursor starts at 0.
    pub fn begin(&mut self, len: u32) -> Result<(), LoadError> {
        if len == 0 || len as usize > MAX_LEN {
            return Err(LoadError::Length);
        }
        self.active = Some(Active { len, cursor: 0 });
        Ok(())
    }

    /// `n` bytes offered at byte offset `off`. The offset must equal the cursor and the bytes must
    /// stay inside the declared length; then the cursor advances by `n`. A refused write changes
    /// nothing.
    pub fn write(&mut self, off: u32, n: u32) -> Result<(), LoadError> {
        let a = self.active.as_mut().ok_or(LoadError::NotStarted)?;
        if off != a.cursor {
            return Err(LoadError::Gap { expected: a.cursor, got: off });
        }
        if n > a.len - a.cursor {
            return Err(LoadError::Overrun);
        }
        a.cursor += n;
        Ok(())
    }

    /// Whether every declared byte is in (the image is whole and may be checked).
    pub fn complete(&self) -> bool {
        self.active.is_some_and(|a| a.cursor == a.len)
    }

    /// Drop any image being taken.
    pub fn cancel(&mut self) {
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_bounds_the_declared_length() {
        let mut take = Take::new();
        assert_eq!(take.begin(0), Err(LoadError::Length));
        assert_eq!(take.begin(MAX_LEN as u32 + 1), Err(LoadError::Length));
        assert!(!take.active(), "a refused begin takes no image");
        assert_eq!(take.begin(MAX_LEN as u32), Ok(()));
        assert_eq!(take.image_len(), Some(MAX_LEN as u32));
        assert_eq!(take.begin(1), Ok(()), "the exact limit and the smallest image pass");
    }

    #[test]
    fn a_write_before_a_begin_is_refused() {
        assert_eq!(Take::new().write(0, 4), Err(LoadError::NotStarted));
    }

    #[test]
    fn writes_in_order_fill_the_image_and_complete() {
        let mut take = Take::new();
        take.begin(300).unwrap();
        for off in (0..256).step_by(128) {
            assert!(!take.complete());
            assert_eq!(take.write(off, 128), Ok(()));
        }
        assert!(!take.complete(), "not every byte is in yet");
        assert_eq!(take.write(256, 44), Ok(()));
        assert!(take.complete());
    }

    #[test]
    fn a_missing_or_doubled_row_is_caught_by_the_offset() {
        let mut take = Take::new();
        take.begin(300).unwrap();
        take.write(0, 128).unwrap();
        assert_eq!(take.write(0, 128), Err(LoadError::Gap { expected: 128, got: 0 }), "doubled");
        assert_eq!(take.write(256, 44), Err(LoadError::Gap { expected: 128, got: 256 }), "missing");
        assert_eq!(take.write(128, 128), Ok(()), "the right next row still fits");
    }

    #[test]
    fn a_write_past_the_declared_length_is_refused() {
        let mut take = Take::new();
        take.begin(200).unwrap();
        take.write(0, 128).unwrap();
        assert_eq!(take.write(128, 128), Err(LoadError::Overrun));
        assert_eq!(take.write(128, 72), Ok(()));
        assert!(take.complete());
    }

    #[test]
    fn cancel_drops_the_take() {
        let mut take = Take::new();
        take.begin(300).unwrap();
        take.write(0, 128).unwrap();
        take.cancel();
        assert!(!take.active());
        assert_eq!(take.write(128, 128), Err(LoadError::NotStarted));
    }
}
