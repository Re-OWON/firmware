//! CRC-32 as in zlib (reflected polynomial 0xEDB88320) on the GD32 CRC unit, which only knows the unreflected form
//! (polynomial 0x04C11DB7, start value all ones, 32 bits per write): every word goes in bit-reversed and the state
//! comes out bit-reversed. Bytes after the last whole word are added in software.

use crate::Chip;

/// One running CRC. Feed every part but the last with a length that is a multiple of 4.
pub struct Crc {
    state: Option<u32>,
}

impl Crc {
    pub fn start(chip: &mut impl Chip) -> Crc {
        chip.crc_reset();
        Crc { state: None }
    }

    #[expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
    )]
    pub fn feed(&mut self, chip: &mut impl Chip, bytes: &[u8]) {
        let words = bytes.chunks_exact(4);
        let tail = words.remainder();
        for word in words {
            chip.crc_word(crate::u32_at(word, 0).reverse_bits());
        }
        self.tail(chip, tail);
    }

    fn tail(&mut self, chip: &mut impl Chip, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut state = chip.crc_state().reverse_bits();
        for &byte in bytes {
            state ^= u32::from(byte);
            for _ in 0..8 {
                state = (state >> 1) ^ (0xEDB8_8320 & (state & 1).wrapping_neg());
            }
        }
        self.state = Some(state);
    }

    /// The CRC of the bytes fed so far, a multiple of 4; more may follow.
    pub fn so_far(&self, chip: &mut impl Chip) -> u32 {
        !chip.crc_state().reverse_bits()
    }

    pub fn finish(self, chip: &mut impl Chip) -> u32 {
        !self.state.unwrap_or_else(|| chip.crc_state().reverse_bits())
    }
}

/// CRC-32 of `len` bytes of internal flash at `address` (word aligned).
pub fn of_flash(chip: &mut impl Chip, address: u32, len: u32) -> u32 {
    let mut crc = Crc::start(chip);
    chip.crc_flash(address, len / 4);
    let last = chip.word(address + (len & !3)).to_le_bytes();
    crc.tail(chip, &last[..(len % 4) as usize]);
    crc.finish(chip)
}
