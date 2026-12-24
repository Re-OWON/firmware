//! The update package `1:/REOWON.UPP`: the container of the stock packages (toolchain/package/upp.py) under an own name,
//! so neither bootloader picks up a package made for the other. Everything is checked here, before any erase.
//!
//! Plain = file byte - KEY[position % 8]. 0x00 CRC-32 of the rest, 0x14 "UpgradePack", 0x20 two table entries of
//! 0x40 bytes (type, offset, size, CRC-32, load address), data from 0xC8. Type 1 = the MCU app; any other entry must be
//! empty (an FPGA section = not our package). LOAD_ADDRESS = the app entry's fifth word (toolchain/package/package.py
//! writes the app base of the image's link there): a package whose word is missing (0, every stock package) or differs from
//! APP_BASE is refused before any erase; the reset-vector check alone cannot tell an image linked at another base.

use crate::crc::Crc;
use crate::layout::{APP_BASE, APP_MAX, PAGE, RAM_END, RAM_START};
use crate::{u32_at, Chip, ReadOnly, Source};
use fat::{Entry, Volume};

pub const FILE_NAME: &str = "REOWON.UPP";
const KEY: [u8; 8] = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92];
const MAGIC_AT: usize = 0x14;
const MAGIC: &[u8] = b"UpgradePack";
const TABLE: usize = 0x20;
const ENTRY: usize = 0x40;
const HEADER: u32 = 0xC8;
/// Offset of the load address word inside the app entry (package.py LOAD_ADDRESS = TABLE + ENTRY + this).
const LOAD_ADDRESS: usize = 0x10;
const TYPE_APP: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// No readable volume or no such file.
    NoFile,
    Read,
    /// Not a package, an entry that is not the app, or a size that does not fit.
    Format,
    PackageCrc,
    StackPointer,
    ResetVector,
    /// The app entry holds no load address, or one that is not APP_BASE (the image is linked for another base).
    LoadAddress,
}

/// A checked package: where the app lies in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    volume: Volume,
    file: Entry,
    offset: u32,
    pub len: u32,
    pub crc: u32,
}

/// Read and decode file bytes from `offset`; the count is short at the end of the file.
fn read(volume: &Volume, file: &Entry, disk: &mut ReadOnly<impl Source>, offset: u32, buf: &mut [u8]) -> Result<usize, Refused> {
    let count = volume.read(disk, file, offset, buf).map_err(|_| Refused::Read)?;
    for (index, byte) in buf[..count].iter_mut().enumerate() {
        *byte = byte.wrapping_sub(KEY[(offset as usize + index) % 8]);
    }
    Ok(count)
}

/// `buf` holds one page. Ok = every check passed.
pub fn check(chip: &mut impl Chip, disk: &mut ReadOnly<impl Source>, buf: &mut [u8]) -> Result<Package, Refused> {
    let buf = &mut buf[..PAGE as usize];
    let volume = Volume::mount(disk).map_err(|_| Refused::NoFile)?;
    let file = match volume.lookup(disk, FILE_NAME) {
        Ok(Some(file)) if !file.is_dir() => file,
        _ => return Err(Refused::NoFile),
    };
    if file.size <= HEADER || file.size > HEADER + APP_MAX {
        return Err(Refused::Format);
    }

    // Header, then the CRC of the whole file.
    read(&volume, &file, disk, 0, buf)?;
    let stored = u32_at(buf, 0);
    if &buf[MAGIC_AT..MAGIC_AT + MAGIC.len()] != MAGIC {
        return Err(Refused::Format);
    }
    let mut app = None;
    for entry in [TABLE, TABLE + ENTRY] {
        let [kind, offset, len, crc] = [0, 4, 8, 12].map(|field| u32_at(buf, entry + field));
        match (kind, len) {
            (TYPE_APP, 8..=APP_MAX) if app.is_none() && offset >= HEADER && offset <= file.size - len.min(file.size) => {
                if u32_at(buf, entry + LOAD_ADDRESS) != APP_BASE {
                    return Err(Refused::LoadAddress);
                }
                app = Some(Package { volume, file, offset, len, crc });
            }
            (0, 0) => {}
            _ => return Err(Refused::Format),
        }
    }
    let package = app.ok_or(Refused::Format)?;
    let mut crc = Crc::start(chip);
    let mut at = 0;
    while at < file.size {
        chip.kick();
        let count = read(&volume, &file, disk, at, buf)?;
        let skip = if at == 0 { 4 } else { 0 };
        crc.feed(chip, &buf[skip..count]);
        at += count as u32;
    }
    if crc.finish(chip) != stored {
        return Err(Refused::PackageCrc);
    }

    // The app section by itself: its vectors and its CRC (compared with the flash after the write).
    let mut crc = Crc::start(chip);
    let mut at = 0;
    while at < package.len {
        chip.kick();
        let count = package.read(disk, at, buf)?;
        if at == 0 {
            check_vectors(u32_at(buf, 0), u32_at(buf, 4), package.len)?;
        }
        crc.feed(chip, &buf[..count]);
        at += count as u32;
    }
    if crc.finish(chip) != package.crc {
        return Err(Refused::PackageCrc);
    }
    Ok(package)
}

impl Package {
    /// App bytes from `at` (a multiple of 4) into the page `buf`.
    pub fn read(&self, disk: &mut ReadOnly<impl Source>, at: u32, buf: &mut [u8]) -> Result<usize, Refused> {
        let want = (buf.len() as u32).min(self.len - at) as usize;
        match read(&self.volume, &self.file, disk, self.offset + at, &mut buf[..want])? {
            count if count == want => Ok(count),
            _ => Err(Refused::Read),
        }
    }
}

/// Initial stack pointer inside the RAM, reset vector a Thumb address inside the image.
pub fn check_vectors(sp: u32, reset: u32, len: u32) -> Result<(), Refused> {
    if sp <= RAM_START || sp > RAM_END || sp % 4 != 0 {
        return Err(Refused::StackPointer);
    }
    if reset & 1 == 0 || reset < APP_BASE + 8 || reset >= APP_BASE + len {
        return Err(Refused::ResetVector);
    }
    Ok(())
}
