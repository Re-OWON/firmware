//! Flash and RAM layout as the bootloader sees it.
//!
//! App base: chosen from the measured images (`--profile boot`, bytes of the .bin, vector table to the end of
//! .data; the reset stub is 308 B of it, the 260 B before boot_start are padding). Rule: 0x08004000 if variant R <= 14336 B, else 0x08006000 if R <= 22528 B.
//!   variant N (no USB)      6768 B
//!   variant R (`rescue`)   22404 B  -> 0x08006000, 124 B below the 22528 B limit

use core::ops::Range;

pub const PAGE: u32 = 2048;
pub const FLASH_BASE: u32 = 0x0800_0000;
/// End of the pages the original bootloader fills; erased flash from here to `ORIGINAL_APP_BASE`.
/// The restorer runs here.
pub const ORIGINAL_BOOTLOADER_END: u32 = 0x0800_8800;
/// First address of the app region of the original bootloader; the installer runs here.
pub const ORIGINAL_APP_BASE: u32 = 0x0800_C800;
// APP_BASE and APP_END: the FLASH line of mcu/fw/memory.x, taken over by build.rs.
include!(concat!(env!("OUT_DIR"), "/app_region.rs"));
/// The status page follows the app region.
pub const STATUS_PAGE: u32 = APP_END;
/// The app record = the last 16 bytes of the app region: magic, image length, CRC-32, reserved (erased).
pub const RECORD: u32 = APP_END - 16;
pub const RECORD_PAGE: u32 = APP_END - PAGE;
/// Longest image: up to the record.
pub const APP_MAX: u32 = RECORD - APP_BASE;

/// The factory identity + calibration pages (the app reads the master record at their start,
/// fpgamap fe.rs MASTER_ADDR): up to the end of the flash. Never written by our code; the original
/// programs may write them. Three tied copies: this range, MASTER_ADDR (fe.rs), `CALIBRATION` in
/// toolchain/flash/flashmap.py (flashmap_test.py).
pub const CALIBRATION: Range<u32> = 0x0807_D800..0x0808_0000;

pub const RAM_START: u32 = 0x2000_0000;
pub const RAM_END: u32 = 0x2001_0000;
/// First RAM byte that survives a reset for the app (mcu/fw/memory.x PRESERVED); link.x keeps the bootloader below it.
pub const PRESERVED: u32 = 0x2000_FF00;

/// The one owner of the word check: the start of a word (a page start is one).
/// `Chip::program` writes the word at the address it gets, so the three `*writable` ranges and
/// `readable` all refuse any other address.
const fn word_start(address: u32) -> bool {
    address.is_multiple_of(4)
}

/// A whole word of the internal flash: what `Chip::word` may read.
pub const fn readable(address: u32) -> bool {
    word_start(address) && address >= FLASH_BASE && address < CALIBRATION.end
}

/// The pages the bootloader may erase or program: the app region and the status page, nothing else.
pub const fn writable(address: u32) -> bool {
    word_start(address) && address >= APP_BASE && address < STATUS_PAGE + PAGE
}

/// The pages the installer may erase or program: the bootloader below the app, and the status page.
pub const fn installer_writable(address: u32) -> bool {
    word_start(address)
        && ((address >= FLASH_BASE && address < APP_BASE)
            || (address >= STATUS_PAGE && address < STATUS_PAGE + PAGE))
}

/// The pages the restorer may erase or program: those of the original bootloader, all below its own
/// code, and the status page.
pub const fn restorer_writable(address: u32) -> bool {
    word_start(address)
        && ((address >= FLASH_BASE && address < ORIGINAL_BOOTLOADER_END)
            || (address >= STATUS_PAGE && address < STATUS_PAGE + PAGE))
}

// Compile-time proof: no page start and no last word of the calibration range is writable by the
// bootloader, the installer or the restorer.
const _: () = {
    assert!(
        CALIBRATION.start.is_multiple_of(PAGE)
            && CALIBRATION.end.is_multiple_of(PAGE)
            && CALIBRATION.start == STATUS_PAGE + PAGE
    );
    let mut address = CALIBRATION.start;
    while address < CALIBRATION.end {
        assert!(!writable(address) && !installer_writable(address) && !restorer_writable(address));
        address += PAGE;
    }
    let last_word = CALIBRATION.end - 4;
    assert!(
        !writable(last_word) && !installer_writable(last_word) && !restorer_writable(last_word)
    );
};
