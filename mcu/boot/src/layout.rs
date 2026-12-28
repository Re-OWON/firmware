//! Flash and RAM layout as the bootloader sees it. Its own flash is the region of link.x, below
//! `APP_BASE`.

use core::ops::Range;

pub const FLASH_BASE: u32 = 0x0800_0000;
// APP_BASE, RECORD and APP_END (FLASH line) and PRESERVED (RAM line) of mcu/fw/memory.x, by
// build.rs.
include!(concat!(env!("OUT_DIR"), "/app_region.rs"));
/// Longest image: up to the record.
pub const APP_MAX: u32 = RECORD - APP_BASE;

/// The factory identity + calibration pages (the app reads the master record at their start,
/// `MASTER_ADDR` in mcu/fpgamap/src/fe.rs): up to the end of the flash. Tied copies: this range,
/// `MASTER_ADDR`, `CALIBRATION` in toolchain/flash/flashmap.py (flashmap_test.py).
pub const CALIBRATION: Range<u32> = 0x0807_D800..0x0808_0000;

/// The 64 KB of RAM of the chip; an app may put its stack at the end of it.
pub const RAM_START: u32 = 0x2000_0000;
pub const RAM_END: u32 = 0x2001_0000;

/// A whole word of the internal flash: what `Chip::word` may read.
pub const fn readable(address: u32) -> bool {
    address.is_multiple_of(4) && address >= FLASH_BASE && address < CALIBRATION.end
}

/// Offset of the marker of our bootloader image: right behind the 16-word vector table
/// (link.x `.boot_marker`, start.rs). The RAM loader looks for it before it writes.
pub const BOOT_MARKER_AT: u32 = FLASH_BASE + 0x40;
/// The 8 bytes of the marker as two words.
pub const BOOT_MARKER: [u32; 2] = [u32::from_le_bytes(*b"REOW"), u32::from_le_bytes(*b"BOOT")];
