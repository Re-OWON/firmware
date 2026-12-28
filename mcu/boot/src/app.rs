//! Whether the flash holds an app to start.
//!
//! The app is valid when its record (last 16 bytes of the app region) holds a length and the
//! CRC-32 of the flash matches it. The RAM loader erases the record first and writes it last (its
//! magic last of all), so a power cut in a write leaves an app that is not valid.

use crate::layout::{APP_BASE, APP_MAX, RAM_END, RAM_START, RECORD};
use crate::{Chip, crc};

pub const MAGIC: u32 = u32::from_le_bytes(*b"ReOW");

/// Length and CRC of the app if the flash holds exactly that image.
pub fn valid_app(chip: &mut impl Chip) -> Option<(u32, u32)> {
    let [magic, len, stored] = [0, 4, 8].map(|field| chip.word(RECORD + field));
    if magic != MAGIC
        || !(8..=APP_MAX).contains(&len)
        || !vectors_ok(chip.word(APP_BASE), chip.word(APP_BASE + 4), len)
    {
        return None;
    }
    chip.kick();
    (crc::of_flash(chip, APP_BASE, len) == stored).then_some((len, stored))
}

/// Initial stack pointer inside the RAM, reset vector a Thumb address inside an image of `len`
/// bytes at `APP_BASE`, behind its first two vectors.
pub fn vectors_ok(sp: u32, reset: u32, len: u32) -> bool {
    let sp_ok = sp > RAM_START && sp <= RAM_END && sp.is_multiple_of(4);
    sp_ok && reset & 1 == 1 && (APP_BASE + 8..APP_BASE + len).contains(&reset)
}
