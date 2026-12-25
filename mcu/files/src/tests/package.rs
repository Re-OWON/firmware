//! Host tests of the REOWON.UPP delete (package::finish_update) on the RAM drive, files without an
//! FPGA part: absent = no write, the matching package deleted, every other case kept, Scope.upp
//! never touched, a held MSC block = Busy.
use super::std::{vec, vec::Vec};
use super::{Ram, file, fsck_clean, ram, without};
use crate::fpga_update::{ConfigFlash, Step, Update, WriteError};
use crate::package::{FILE_NAME, Finish, finish_update};
use fat::{Sector, Volume};
use settings::update_file::HEADER;

/// A file written by the packer (`package_test.py --write`): 600 bytes of app, 100 bytes of FPGA image.
const PACKED: &[u8] = include_bytes!("../../../testdata/update_file.bin");
/// The app record of the image the tests run on: (length, CRC-32).
const RECORD: (u32, u32) = (0x0003_1234, 0xDEAD_BEEF);

/// No access to the configuration flash but a look at the header of slot A, which holds an image: a file without an
/// FPGA part needs no more.
struct Untouched;

impl ConfigFlash for Untouched {
    fn crc(&mut self, _: u32, _: u32) -> u32 {
        unreachable!()
    }
    fn read(&mut self, address: u32, buf: &mut [u8]) {
        assert_eq!((address, buf.len()), (0, fpgamap::image::HEADER_BYTES));
        buf.fill(0);
    }
    fn erase(&mut self, _: u32) -> Result<(), WriteError> {
        unreachable!()
    }
    fn program(&mut self, _: u32, _: &[u8]) -> Result<(), WriteError> {
        unreachable!()
    }
    fn battery_ok(&mut self) -> bool {
        unreachable!()
    }
    fn show(&mut self, _: Step, _: u32) {
        unreachable!()
    }
}

const DELETED: Finish = Finish::Ours(Update::Equal);

fn finish(d: &mut Ram, record: Option<(u32, u32)>) -> Finish {
    finish_update(d, record, &mut Untouched)
}

/// The packer's file without its FPGA part and with another app length and CRC-32 in the header.
fn package(len: u32, crc: u32) -> Vec<u8> {
    let mut p = PACKED[..HEADER + 600].to_vec();
    p[0x2C..0x38].fill(0);
    p[0x24..0x28].copy_from_slice(&len.to_le_bytes());
    p[0x28..0x2C].copy_from_slice(&crc.to_le_bytes());
    seal(&mut p);
    p
}

fn seal(p: &mut [u8]) {
    let crc = scope_core::crc::crc32(0, &p[..HEADER - 4]);
    p[HEADER - 4..HEADER].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn the_file_of_the_packer_without_fpga_part_is_deleted() {
    let record = (600, scope_core::crc::crc32(0, &PACKED[HEADER..HEADER + 600]));
    let mut d = drive_with(&[(FILE_NAME, package(record.0, record.1))]);
    assert_eq!(finish(&mut d, Some(record)), DELETED);
}

fn put(d: &mut Ram, name: &str, bytes: &[u8]) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_len(d, &mut s, "", name, bytes.len() as u32).unwrap();
    let mut block: Sector = [0u8; fat::SECTOR];
    block[..bytes.len()].copy_from_slice(bytes);
    v.write_block_at(d, name, &e, 0, &block).unwrap();
}

fn drive_with(files: &[(&str, Vec<u8>)]) -> Ram {
    let mut d = ram();
    without(&mut d, FILE_NAME);
    without(&mut d, "SCOPE.UPP");
    for (name, bytes) in files {
        put(&mut d, name, bytes);
    }
    d
}

#[test]
fn absent_writes_nothing() {
    let mut d = drive_with(&[]);
    let before = d.d.clone();
    assert_eq!(finish(&mut d, Some(RECORD)), Finish::Absent);
    assert_eq!(d.changed, 0);
    assert!(d.d == before, "an absent file wrote to the image");
}

#[test]
fn matching_package_is_deleted() {
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    assert_eq!(finish(&mut d, Some(RECORD)), DELETED);
    assert!(file(&mut d, FILE_NAME).is_none());
    assert_eq!(d.changed, 1, "the host is told once");
    fsck_clean("after the delete", &d);
    assert_eq!(finish(&mut d, Some(RECORD)), Finish::Absent); // the next boot
    assert_eq!(d.changed, 1);
}

#[test]
fn other_image_is_kept() {
    for (len, crc) in [(RECORD.0, RECORD.1 ^ 1), (RECORD.0 + 4, RECORD.1)] {
        let bytes = package(len, crc);
        let mut d = drive_with(&[(FILE_NAME, bytes.clone())]);
        let before = d.d.clone();
        assert_eq!(finish(&mut d, Some(RECORD)), Finish::Kept);
        assert_eq!(file(&mut d, FILE_NAME).unwrap(), bytes);
        assert!(d.d == before && d.changed == 0);
    }
}

#[test]
fn no_record_keeps_the_file() {
    // the original bootloader writes no record: the package of any image stays
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    assert_eq!(finish(&mut d, None), Finish::Kept);
    assert!(file(&mut d, FILE_NAME).is_some());
}

#[test]
fn not_a_package_is_kept() {
    let good = package(RECORD.0, RECORD.1);
    let damaged = |at: usize| {
        let mut bytes = good.clone();
        bytes[at] ^= 0x10;
        bytes
    };
    let mut newer = damaged(8);
    seal(&mut newer);
    let mut original = vec![0u8; 0xC8 + 16];
    original[0x14..0x1F].copy_from_slice(b"UpgradePack");
    for bytes in (0..HEADER).map(damaged).chain([
        newer,
        original,
        vec![0x55; 40],
        good[..HEADER - 1].to_vec(),
    ]) {
        let mut d = drive_with(&[(FILE_NAME, bytes.clone())]);
        assert_eq!(finish(&mut d, Some(RECORD)), Finish::Kept);
        assert_eq!(file(&mut d, FILE_NAME).unwrap(), bytes);
    }
}

#[test]
fn scope_upp_is_never_deleted() {
    // the original firmware's package under its name matches the record too: only REOWON.UPP is ours
    let bytes = package(RECORD.0, RECORD.1);
    let mut d = drive_with(&[("SCOPE.UPP", bytes.clone())]);
    let before = d.d.clone();
    assert_eq!(finish(&mut d, Some(RECORD)), Finish::Absent);
    assert!(d.d == before);
    put(&mut d, FILE_NAME, &bytes);
    assert_eq!(finish(&mut d, Some(RECORD)), DELETED);
    assert_eq!(file(&mut d, "SCOPE.UPP").unwrap(), bytes);
}

#[test]
fn host_holding_the_block_is_busy() {
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    d.refuse = true;
    let before = d.d.clone();
    assert_eq!(finish(&mut d, Some(RECORD)), Finish::Busy);
    assert!(d.d == before && d.changed == 0);
    d.refuse = false;
    assert_eq!(finish(&mut d, Some(RECORD)), DELETED);
}

#[test]
fn no_drive_is_absent() {
    let mut d = ram();
    d.present = false;
    assert_eq!(finish(&mut d, Some(RECORD)), Finish::Absent);
}
