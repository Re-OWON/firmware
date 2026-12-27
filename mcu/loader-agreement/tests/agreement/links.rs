//! The loader's copies that a text file owns: `boot/link.x` (the length of the bootloader's FLASH
//! region and the marker) and the sample time of `fpgamap::spi1bus` (the loader's chip module is
//! target only, so its source text is read).

use ramloader::bootwrite::BOOTLOADER_MAX;
use ramloader::formats::{BOOT_MARKER, BOOT_MARKER_AT};
use ramloader::layout::FLASH_BASE;

const LINK_X: &str = include_str!("../../../boot/link.x");
const CHIP_RS: &str = include_str!("../../../ramloader/src/chip.rs");

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text.trim_start_matches("0x"), 16).expect("a hex number")
}

#[test]
fn bootloader_max_is_the_flash_length_of_the_bootloader_link_script() {
    let line = LINK_X.lines().find(|line| line.trim_start().starts_with("FLASH :")).expect("FLASH");
    let length = line.split("LENGTH = ").nth(1).expect("LENGTH").split(',').next().unwrap();
    assert_eq!(BOOTLOADER_MAX, hex(length.split_whitespace().next().unwrap()));
}

#[test]
fn boot_marker_is_where_the_bootloader_link_script_puts_it() {
    let line = LINK_X.lines().find(|line| line.contains(".marker ORIGIN(FLASH)")).expect(".marker");
    let offset = line.split("ORIGIN(FLASH) + ").nth(1).expect("offset").split_whitespace().next();
    assert_eq!(BOOT_MARKER_AT, FLASH_BASE + hex(offset.unwrap()));
    assert_eq!(BOOT_MARKER.map(u32::to_le_bytes).concat(), b"REOWBOOT");
}

#[test]
fn quiet_time_is_that_of_the_spi1_bus_rule() {
    let line =
        CHIP_RS.lines().find(|line| line.starts_with("const QUIET_MS: u32 =")).expect("QUIET_MS");
    let value = line.split('=').nth(1).unwrap().trim().trim_end_matches(';');
    assert_eq!(value.parse::<u32>().unwrap(), fpgamap::spi1bus::QUIET_MS);
}
