//! Logic of the own bootloader: start a valid app, or open the serial port that takes the RAM
//! loader (`sequence`). It writes no flash: the RAM loader is the one that does. Pure over the
//! traits `Chip` and `load::Port`, so every rule is host-tested; src/main.rs holds the hardware
//! side.
#![cfg_attr(not(test), no_std)]

pub mod app;
pub mod crc;
pub mod layout;
pub mod load;
pub mod sequence;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_load;
#[cfg(test)]
mod tests_rescue_usb;

/// Internal flash (read only), CRC unit and watchdog of the chip.
pub trait Chip {
    /// The flash word at `address`, which is one `layout::readable` allows.
    fn word(&self, address: u32) -> u32;
    /// CRC unit: state to all ones / one 32-bit word in / state out.
    fn crc_reset(&mut self);
    fn crc_word(&mut self, word: u32);
    fn crc_state(&self) -> u32;
    fn kick(&mut self);
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
