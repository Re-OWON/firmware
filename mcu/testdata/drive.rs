//! A made-up image of the 8 MB user drive for the host tests, in the layout of the device's drive
//! (the original firmware's format): partition table in sector 0, one FAT12 volume at 0x3F000 with
//! 4096-byte sectors, one FAT, directory `SYSTEM` with `TABLE.BIN` (the made-up record of
//! `record.rs`). Used as `#[cfg(test)] #[path = "../../testdata/drive.rs"] mod test_drive;`.
#![allow(dead_code)] // each crate uses its part

#[path = "record.rs"]
pub mod record;

extern crate std;
use std::{vec, vec::Vec};

pub fn drive() -> Vec<u8> {
    let mut d = vec![0xFF; 0x80_0000]; // erased flash
    let mut put = |at: usize, b: &[u8]| d[at..at + b.len()].copy_from_slice(b);
    // sector 0: one FAT12 partition, 1985 sectors from sector 63
    put(0, &[0; 4096]);
    put(446, &[0, 1, 1, 0, 1, 0xFE, 0x3F, 0]);
    put(454, &63u32.to_le_bytes());
    put(458, &1985u32.to_le_bytes());
    put(510, &[0x55, 0xAA]);
    // boot sector 0x3F000, FAT 0x40000, root directory 0x41000 (4 sectors), clusters from 0x45000
    put(0x3F000, &[0; 0x9000]);
    put(0x3F000, &[0xEB, 0xFE, 0x90]);
    put(0x3F003, b"MSDOS5.0");
    put(0x3F00B, &4096u16.to_le_bytes()); // bytes per sector
    put(0x3F00D, &[1, 1, 0, 1]); // sectors per cluster, 1 reserved sector, 1 FAT
    put(0x3F011, &512u16.to_le_bytes()); // root entries
    put(0x3F013, &1985u16.to_le_bytes()); // sectors
    put(0x3F015, &[0xF8, 1, 0, 63, 0, 255, 0]); // medium, sectors per FAT, geometry
    put(0x3F01C, &63u32.to_le_bytes()); // hidden sectors
    put(0x3F024, &[0x80, 0, 0x29]);
    put(0x3F02B, b"NO NAME    FAT     ");
    put(0x3F1FE, &[0x55, 0xAA]);
    put(0x40000, &[0xF8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]); // clusters 2 and 3 = end of chain
    let entry = |name: &[u8; 11], attr: u8, cluster: u8, size: usize| {
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(name);
        e[11] = attr;
        e[26] = cluster;
        e[28..].copy_from_slice(&(size as u32).to_le_bytes());
        e
    };
    put(0x41000, &entry(b"SYSTEM     ", 0x10, 2, 0));
    put(0x45000, &entry(b".          ", 0x10, 2, 0));
    put(0x45020, &entry(b"..         ", 0x10, 0, 0));
    put(0x45040, &entry(b"TABLE   BIN", 0x20, 3, record::TABLE.len()));
    put(0x46000, &[0; 4096]);
    put(0x46000, record::TABLE);
    d
}
