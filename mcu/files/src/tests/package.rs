//! Host tests of the REOWON.UPP delete (package::retire) on the RAM drive: absent = no write, the matching package
//! deleted, every other case kept, Scope.upp never touched, a held MSC block = Busy.
use super::{file, fsck_clean, ram, without, Ram};
use crate::package::{retire, Retire, FILE_NAME};
use fat::{Sector, Volume};
use settings::update_file::HEADER;
use super::std::{vec, vec::Vec};

/// A file written by the packer (`package_test.py --write`): 600 bytes of app, 100 bytes of FPGA image.
const PACKED: &[u8] = include_bytes!("../../../testdata/update_file.bin");
/// The app record of the image the tests run on: (length, CRC-32).
const RECORD: (u32, u32) = (0x0003_1234, 0xDEAD_BEEF);

/// The packer's file with another app length and CRC-32 in the header, the header CRC made right.
fn package(len: u32, crc: u32) -> Vec<u8> {
    let mut p = PACKED.to_vec();
    p[0x24..0x28].copy_from_slice(&len.to_le_bytes());
    p[0x28..0x2C].copy_from_slice(&crc.to_le_bytes());
    seal(&mut p);
    p
}

fn seal(p: &mut [u8]) {
    let crc = fpgamap::crc::crc32(0, &p[..HEADER - 4]);
    p[HEADER - 4..HEADER].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn the_file_of_the_packer_is_deleted_with_and_without_fpga_part() {
    let record = (600, fpgamap::crc::crc32(0, &PACKED[HEADER..HEADER + 600]));
    let mut app_only = PACKED[..HEADER + 600].to_vec();
    app_only[0x2C..0x38].fill(0);
    seal(&mut app_only);
    for bytes in [PACKED.to_vec(), app_only] {
        let mut d = drive_with(&[(FILE_NAME, bytes)]);
        assert_eq!(retire(&mut d, Some(record)), Retire::Deleted);
    }
}

fn put(d: &mut Ram, name: &str, bytes: &[u8]) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_len(d, &mut s, "", name, bytes.len() as u32).unwrap();
    let mut block: Sector = [0u8; fat::SECTOR];
    block[..bytes.len()].copy_from_slice(bytes);
    v.write_cluster(d, name, &e, 0, &block).unwrap();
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
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Absent);
    assert_eq!(d.changed, 0);
    assert!(d.d == before, "an absent file wrote to the image");
}

#[test]
fn matching_package_is_deleted() {
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Deleted);
    assert!(file(&mut d, FILE_NAME).is_none());
    assert_eq!(d.changed, 1, "the host is told once");
    fsck_clean("after the delete", &d);
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Absent); // the next boot
    assert_eq!(d.changed, 1);
}

#[test]
fn other_image_is_kept() {
    for (len, crc) in [(RECORD.0, RECORD.1 ^ 1), (RECORD.0 + 4, RECORD.1)] {
        let bytes = package(len, crc);
        let mut d = drive_with(&[(FILE_NAME, bytes.clone())]);
        let before = d.d.clone();
        assert_eq!(retire(&mut d, Some(RECORD)), Retire::Kept);
        assert_eq!(file(&mut d, FILE_NAME).unwrap(), bytes);
        assert!(d.d == before && d.changed == 0);
    }
}

#[test]
fn no_record_keeps_the_file() {
    // the stock bootloader writes no record: the package of any image stays
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    assert_eq!(retire(&mut d, None), Retire::Kept);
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
    let mut stock = vec![0u8; 0xC8 + 16];
    stock[0x14..0x1F].copy_from_slice(b"UpgradePack");
    for bytes in (0..HEADER).map(damaged).chain([newer, stock, vec![0x55; 40], good[..HEADER - 1].to_vec()]) {
        let mut d = drive_with(&[(FILE_NAME, bytes.clone())]);
        assert_eq!(retire(&mut d, Some(RECORD)), Retire::Kept);
        assert_eq!(file(&mut d, FILE_NAME).unwrap(), bytes);
    }
}

#[test]
fn scope_upp_is_never_deleted() {
    // the stock package under the stock name matches the record too: only REOWON.UPP is the app's
    let bytes = package(RECORD.0, RECORD.1);
    let mut d = drive_with(&[("SCOPE.UPP", bytes.clone())]);
    let before = d.d.clone();
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Absent);
    assert!(d.d == before);
    put(&mut d, FILE_NAME, &bytes);
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Deleted);
    assert_eq!(file(&mut d, "SCOPE.UPP").unwrap(), bytes);
}

#[test]
fn host_holding_the_block_is_busy() {
    let mut d = drive_with(&[(FILE_NAME, package(RECORD.0, RECORD.1))]);
    d.refuse = true;
    let before = d.d.clone();
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Busy);
    assert!(d.d == before && d.changed == 0);
    d.refuse = false;
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Deleted);
}

#[test]
fn no_drive_is_absent() {
    let mut d = ram();
    d.present = false;
    assert_eq!(retire(&mut d, Some(RECORD)), Retire::Absent);
}
