//! Logic of the own bootloader: decide whether the app is valid, check the update package, write
//! it. Pure over two traits, `Chip` (internal flash, CRC unit, watchdog) and `Source` (read-only
//! view of the user drive), so every rule is host-tested; src/main.rs holds the hardware side.
#![cfg_attr(not(test), no_std)]

pub mod crc;
pub mod install;
pub mod layout;
pub mod load;
pub mod original_backup;
pub mod package;
pub mod restore;
mod source;
pub mod swap;
pub mod update;
pub mod vendor_package;

pub use source::{ReadFault, Source};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_areas;
#[cfg(test)]
mod tests_garbage;
#[cfg(test)]
mod tests_install;
#[cfg(test)]
mod tests_load;
#[cfg(test)]
mod tests_rescue_usb;
#[cfg(test)]
mod tests_restore;

/// Internal flash and helpers of the chip. `erase` / `program` get only addresses
/// `layout::writable` allows (the implementation checks it again).
pub trait Chip {
    /// The flash word at `address`, which is one `layout::readable` allows.
    fn word(&self, address: u32) -> u32;
    fn erase(&mut self, page: u32) -> Result<(), FlashFault>;
    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault>;
    /// CRC unit: state to all ones / one 32-bit word in / state out.
    fn crc_reset(&mut self);
    fn crc_word(&mut self, word: u32);
    fn crc_state(&self) -> u32;
    /// `words` flash words from `address`, each bit-reversed, into the CRC unit (the per-boot hot
    /// loop).
    fn crc_flash(&mut self, address: u32, words: u32);
    fn kick(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashFault;

/// `Source` as the `fat::Disk` the FAT layer wants; its sector write always fails.
pub struct ReadOnly<S>(pub S);

impl<S: Source> fat::Disk for ReadOnly<S> {
    type Error = ReadFault;
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ReadFault> {
        self.0.read(address, buf)
    }
    fn write_sector(&mut self, _address: u32, _data: &fat::Sector) -> Result<(), ReadFault> {
        Err(ReadFault)
    }
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
