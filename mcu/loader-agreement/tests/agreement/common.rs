//! A flash double that is the bootloader's `Chip` and the loader's `BootFlash` + `CrcUnit` at once,
//! a seeded generator and a bitwise CRC-32 that shares nothing with either side.

use boot::Chip;
use ramloader::crc::{CrcUnit, SoftUnit};
use ramloader::flash::BootFlash;

/// One step of the flash that changes it, in the order it was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Erase(u32),
    Program(u32, u32),
}

/// The internal flash from `FLASH_BASE`: erase sets a page to ones, a program clears bits. After
/// `cut_after` steps every erase and program fails and changes nothing (the power is gone).
pub struct Double {
    pub flash: Vec<u8>,
    pub ops: Vec<(Op, bool)>,
    pub cut_after: Option<usize>,
    soft: SoftUnit,
}

impl Double {
    pub fn erased(len: usize) -> Double {
        Double { flash: vec![0xFF; len], ops: Vec::new(), cut_after: None, soft: SoftUnit::new() }
    }

    pub fn set(&mut self, address: u32, word: u32) {
        let at = (address - ramloader::layout::FLASH_BASE) as usize;
        self.flash[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }

    pub fn set_bytes(&mut self, address: u32, bytes: &[u8]) {
        let at = (address - ramloader::layout::FLASH_BASE) as usize;
        self.flash[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn read_word(&self, address: u32) -> u32 {
        assert!(address.is_multiple_of(4), "read of {address:#x}");
        let at = address.checked_sub(ramloader::layout::FLASH_BASE).expect("read below the flash");
        let at = at as usize;
        let word = self.flash.get(at..at + 4).unwrap_or_else(|| panic!("read of {address:#x}"));
        u32::from_le_bytes([word[0], word[1], word[2], word[3]])
    }

    fn live(&self) -> bool {
        self.cut_after.is_none_or(|steps| self.ops.len() < steps)
    }

    fn erase_page(&mut self, page: u32) -> bool {
        let ok = self.live();
        self.ops.push((Op::Erase(page), ok));
        if ok {
            let at = (page - ramloader::layout::FLASH_BASE) as usize;
            let size = ramloader::layout::PAGE as usize;
            self.flash[at..at + size].fill(0xFF);
        }
        ok
    }

    fn program_word(&mut self, address: u32, word: u32) -> bool {
        let ok = self.live();
        self.ops.push((Op::Program(address, word), ok));
        if ok {
            let old = self.read_word(address);
            self.set(address, old & word);
        }
        ok
    }
}

/// A copy has a fresh CRC unit: every CRC starts with a reset of the unit.
impl Clone for Double {
    fn clone(&self) -> Double {
        Double {
            flash: self.flash.clone(),
            ops: self.ops.clone(),
            cut_after: self.cut_after,
            soft: SoftUnit::new(),
        }
    }
}

impl Chip for Double {
    fn word(&self, address: u32) -> u32 {
        self.read_word(address)
    }
    fn erase(&mut self, page: u32) -> Result<(), boot::FlashFault> {
        self.erase_page(page).then_some(()).ok_or(boot::FlashFault)
    }
    fn program(&mut self, address: u32, word: u32) -> Result<(), boot::FlashFault> {
        self.program_word(address, word).then_some(()).ok_or(boot::FlashFault)
    }
    fn crc_reset(&mut self) {
        self.soft.crc_reset();
    }
    fn crc_word(&mut self, word: u32) {
        self.soft.crc_word(word);
    }
    fn crc_state(&self) -> u32 {
        self.soft.crc_state()
    }
    fn crc_flash(&mut self, address: u32, words: u32) {
        for index in 0..words {
            let word = self.read_word(address + index * 4);
            self.soft.crc_word(word.reverse_bits());
        }
    }
    fn kick(&mut self) {}
}

impl BootFlash for Double {
    fn word(&self, address: u32) -> u32 {
        self.read_word(address)
    }
    fn erase(&mut self, page: u32) -> Result<(), ramloader::flash::FlashFault> {
        self.erase_page(page).then_some(()).ok_or(ramloader::flash::FlashFault)
    }
    fn program(&mut self, address: u32, word: u32) -> Result<(), ramloader::flash::FlashFault> {
        self.program_word(address, word).then_some(()).ok_or(ramloader::flash::FlashFault)
    }
    fn kick(&mut self) {}
}

impl CrcUnit for Double {
    fn crc_reset(&mut self) {
        self.soft.crc_reset();
    }
    fn crc_word(&mut self, word: u32) {
        self.soft.crc_word(word);
    }
    fn crc_state(&self) -> u32 {
        self.soft.crc_state()
    }
}

/// xorshift64*: the same bytes on every run.
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u32(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next_u32().to_le_bytes()[1]).collect()
    }
}

/// CRC-32 of zlib, bit by bit.
pub fn zlib_crc(bytes: &[u8]) -> u32 {
    let mut state = u32::MAX;
    for &byte in bytes {
        state ^= u32::from(byte);
        for _ in 0..8 {
            state = (state >> 1) ^ (0xEDB8_8320 & (state & 1).wrapping_neg());
        }
    }
    !state
}

/// Addresses around every page edge of the internal flash and its system memory: the edge, one
/// byte after, one word before and after, the last word of the page, and the extremes.
pub fn addresses() -> Vec<u32> {
    let page = ramloader::layout::PAGE;
    let first = ramloader::layout::FLASH_BASE - 2 * page;
    let last = ramloader::layout::CALIBRATION.end + 2 * page;
    let mut out = vec![0, 4, u32::MAX, u32::MAX - 3];
    out.extend(ramloader::layout::OPT.start - 4..ramloader::layout::OPT.end + 4);
    for edge in (first..=last).step_by(page as usize) {
        for delta in [0, 1, 2, 3, 4, 8, page - 4, page - 1] {
            out.push(edge.wrapping_add(delta));
            out.push(edge.wrapping_sub(delta));
        }
    }
    out
}
