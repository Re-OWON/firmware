//! Host tests of the decision and of what it stands on, on a model of the chip: the flash, readable
//! where the unit's is, and the CRC unit.

use crate::app::{MAGIC, valid_app, vectors_ok};
use crate::layout::*;
use crate::sequence::{Next, next};
use crate::{Chip, crc};
use settings::crash_count::{self, RESCUE_AT};
use std::{format, vec, vec::Vec};

/// 512 KB of flash and the CRC unit of the GD32F303.
#[derive(Clone)]
pub(crate) struct Flash {
    bytes: Vec<u8>,
    crc: u32,
}

impl Flash {
    /// No app: the app region is erased, the rest is not.
    pub(crate) fn new() -> Flash {
        let mut flash =
            Flash { bytes: vec![0xB0; (CALIBRATION.end - FLASH_BASE) as usize], crc: 0 };
        flash.bytes[at(APP_BASE)..at(APP_END)].fill(0xFF);
        flash
    }

    /// The app `image` with its record.
    fn with_app(image: &[u8]) -> Flash {
        let mut flash = Flash::new();
        flash.put(APP_BASE, image);
        let record = [MAGIC, image.len() as u32, zlib(image)];
        flash.put(RECORD, &record.map(u32::to_le_bytes).concat());
        flash
    }

    fn put(&mut self, address: u32, bytes: &[u8]) {
        self.bytes[at(address)..][..bytes.len()].copy_from_slice(bytes);
    }
}

impl Chip for Flash {
    fn word(&self, address: u32) -> u32 {
        assert!(readable(address), "read of {address:#x}");
        crate::u32_at(&self.bytes, at(address))
    }
    fn crc_reset(&mut self) {
        self.crc = u32::MAX;
    }
    fn crc_word(&mut self, word: u32) {
        self.crc ^= word;
        for _ in 0..32 {
            self.crc = (self.crc << 1) ^ if self.crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
        }
    }
    fn crc_state(&self) -> u32 {
        self.crc
    }
    fn kick(&mut self) {}
}

fn at(address: u32) -> usize {
    (address - FLASH_BASE) as usize
}

/// CRC-32 written down a second time, bit by bit over bytes (zlib form).
pub(crate) fn zlib(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(
            crc ^ u32::from(byte),
            |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 },
        )
    })
}

/// An app of `len` bytes with good vectors.
fn image(len: usize) -> Vec<u8> {
    let mut image: Vec<u8> = (0..len).map(|at| (at * 7 + at / 251) as u8).collect();
    image[..4].copy_from_slice(&RAM_END.to_le_bytes());
    image[4..8].copy_from_slice(&((APP_BASE + 8) | 1).to_le_bytes());
    image
}

/// The table of `sequence::next`: key held, valid app, restart count.
#[test]
fn the_app_starts_only_without_the_key_when_it_is_valid_and_below_the_crash_row() {
    const KEY: bool = true;
    const VALID: bool = true;
    let app = |restarts| Next::App { restarts };
    for (key_held, valid, restarts, wanted) in [
        (!KEY, VALID, 0, app(0)),
        (!KEY, VALID, RESCUE_AT - 1, app(RESCUE_AT - 1)),
        (!KEY, VALID, RESCUE_AT, Next::Port),
        (!KEY, VALID, u32::MAX, Next::Port),
        (!KEY, !VALID, 0, Next::Port),
        (!KEY, !VALID, RESCUE_AT, Next::Port),
        (KEY, VALID, 0, Next::Port),
        (KEY, VALID, RESCUE_AT, Next::Port),
        (KEY, !VALID, 0, Next::Port),
    ] {
        let mut flash = if valid { Flash::with_app(&image(9001)) } else { Flash::new() };
        let row = (key_held, valid, restarts);
        assert_eq!(next(&mut flash, key_held, restarts), wanted, "{row:?}");
    }
}

/// The count of each start as the hardware side keeps it: the one of `Next::App`, 0 for the port.
#[test]
fn every_third_watchdog_start_in_a_row_opens_the_port_and_the_next_one_tries_the_app() {
    let mut flash = Flash::with_app(&image(9001));
    let mut words = crash_count::words(0);
    let started = [(); 7].map(|()| {
        let next = next(&mut flash, false, crash_count::at_start(words, true));
        let (count, app) = match next {
            Next::App { restarts } => (restarts, true),
            Next::Port => (0, false),
        };
        words = crash_count::words(count);
        app
    });
    assert_eq!(started, [true, true, false, true, true, false, true]);
}

#[test]
fn an_app_is_valid_only_with_its_magic_length_and_crc() {
    // one length for each count of bytes behind the last whole word
    for len in [9000, 9001, 9002, 9003] {
        let image = image(len);
        let good = Flash::with_app(&image);
        assert_eq!(valid_app(&mut good.clone()), Some((len as u32, zlib(&image))));
        let last = APP_BASE + len as u32 - 1;
        for address in [APP_BASE, APP_BASE + 0x900, last, RECORD, RECORD + 4, RECORD + 8] {
            let mut flash = good.clone();
            flash.bytes[at(address)] ^= 1;
            assert_eq!(valid_app(&mut flash), None, "{len} bytes, {address:#x}");
        }
    }
}

#[test]
fn an_app_may_fill_the_region_up_to_its_record_and_no_more() {
    assert!(valid_app(&mut Flash::with_app(&image(APP_MAX as usize))).is_some());
    for len in [0, 7, APP_MAX + 1, u32::MAX] {
        let mut flash = Flash::with_app(&image(APP_MAX as usize));
        flash.put(RECORD + 4, &len.to_le_bytes());
        assert_eq!(valid_app(&mut flash), None, "{len}");
    }
}

#[test]
fn an_app_with_a_good_crc_and_bad_vectors_is_not_valid() {
    for (field, value) in [(0, RAM_END + 4), (4, APP_BASE + 8), (4, APP_END + 1)] {
        let mut image = image(9000);
        image[field..field + 4].copy_from_slice(&value.to_le_bytes());
        assert_eq!(valid_app(&mut Flash::with_app(&image)), None, "{value:#x}");
    }
}

#[test]
fn vector_check_refuses_at_the_edges_and_takes_the_edges() {
    let (len, reset) = (0x1000, (APP_BASE + 8) | 1);
    for sp in [RAM_START + 4, RAM_END] {
        assert!(vectors_ok(sp, reset, len), "{sp:#x}");
    }
    for sp in [RAM_START, RAM_END + 4, RAM_START + 6, RAM_END - 1] {
        assert!(!vectors_ok(sp, reset, len), "{sp:#x}");
    }
    assert!(vectors_ok(RAM_END, (APP_BASE + len - 2) | 1, len), "the last halfword of the image");
    // no Thumb bit, inside the vector table, at the end of the image, past it
    for reset in [APP_BASE + 8, APP_BASE + 7, APP_BASE + len + 1, APP_BASE + len + 9] {
        assert!(!vectors_ok(RAM_END, reset, len), "{reset:#x}");
    }
}

#[test]
fn crc_equals_zlib_for_every_tail_length() {
    let data = image(64);
    let mut flash = Flash::with_app(&data);
    let mut crc = crc::Crc::start(&mut flash);
    crc.feed(&mut flash, b"123456789");
    assert_eq!(crc.finish(&mut flash), 0xCBF4_3926);
    for len in 8..=64 {
        assert_eq!(crc::of_flash(&mut flash, APP_BASE, len), zlib(&data[..len as usize]), "{len}");
    }
}

#[test]
fn a_crc_up_to_the_end_of_the_flash_reads_no_word_behind_it() {
    let mut flash = Flash::new();
    let wanted = zlib(&flash.bytes[at(CALIBRATION.start)..]);
    let len = CALIBRATION.end - CALIBRATION.start;
    assert_eq!(crc::of_flash(&mut flash, CALIBRATION.start, len), wanted);
}

#[test]
#[should_panic = "no multiple of 4"]
fn a_part_after_one_with_a_tail_is_refused() {
    let mut flash = Flash::new();
    let mut crc = crc::Crc::start(&mut flash);
    crc.feed(&mut flash, b"12345");
    crc.feed(&mut flash, b"6789");
}

#[test]
fn only_whole_words_of_the_flash_are_readable() {
    assert!(readable(FLASH_BASE) && readable(CALIBRATION.end - 4));
    let end = CALIBRATION.end;
    for address in [FLASH_BASE - 4, FLASH_BASE + 2, end - 2, end, RAM_START] {
        assert!(!readable(address), "{address:#x}");
    }
}

/// The FLASH line of link.x against the app base, which mcu/fw/memory.x owns.
#[test]
fn the_bootloader_region_ends_one_reserve_page_below_the_app() {
    const PAGE_BYTES: u32 = 2048;
    let length = APP_BASE - PAGE_BYTES - FLASH_BASE;
    let region = format!("FLASH : ORIGIN = {FLASH_BASE:#010X}, LENGTH = {length:#X}\n");
    assert!(include_str!("../link.x").contains(&region), "link.x has no line {region}");
}

#[test]
fn the_restart_count_lies_behind_the_ram_of_both_programs() {
    assert!((PRESERVED..RAM_END - 7).contains(&crash_count::ADDRESS));
}
