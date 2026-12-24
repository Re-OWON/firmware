//! The update file `1:/REOWON.UPP` (layout: `settings::update_file`) as the bootloader takes it.
//! Everything about the app is checked here, before any erase. The FPGA part belongs to the app:
//! only its length is looked at, as part of the file size. The load address must be `APP_BASE`; the
//! reset vector alone cannot tell an image linked at another base.

use core::cmp::Ordering;

use crate::crc::Crc;
use crate::layout::{APP_BASE, APP_MAX, PAGE, RAM_END, RAM_START};
use crate::{Chip, ReadOnly, Source, u32_at};
use fat::{Cursor, Entry, Volume};
use settings::update_file::{FILE_NAME, HEADER, Header, HeaderError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// No update file: no volume the FAT layer mounts (none, unsupported layout, unreadable drive:
    /// docs/17-dualboot-mcu.md, section Update file) or no such file.
    NoFile,
    Read,
    /// Not an update file (the original firmware's container is none), a newer version, or a
    /// damaged header.
    Header(HeaderError),
    /// Linked for another base than `APP_BASE`.
    LoadAddress,
    /// No image fits this length between `APP_BASE` and the app record.
    AppLength,
    /// The file ends before its last part does.
    CutShort,
    /// Bytes after the last part.
    TooLong,
    AppCrc,
    StackPointer,
    ResetVector,
}

/// A checked update file: where it lies and which app is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    volume: Volume,
    file: Entry,
    pub len: u32,
    pub crc: u32,
}

/// `buf` holds one page. Ok = every check passed.
pub fn check(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    buf: &mut [u8],
) -> Result<Package, Refused> {
    let buf = &mut buf[..PAGE as usize];
    let volume = Volume::mount(disk).map_err(|_| Refused::NoFile)?;
    let file = match volume.lookup(disk, FILE_NAME) {
        Ok(Some(file)) if !file.is_dir() => file,
        _ => return Err(Refused::NoFile),
    };
    let mut bytes = [0; HEADER];
    if file.size < HEADER as u32 {
        return Err(Refused::CutShort);
    }
    if volume.read(disk, &file, 0, &mut bytes) != Ok(HEADER) {
        return Err(Refused::Read);
    }
    let header = Header::parse(&bytes).map_err(Refused::Header)?;
    if header.app.load_address != APP_BASE {
        return Err(Refused::LoadAddress);
    }
    if !(8..=APP_MAX).contains(&header.app.len) {
        return Err(Refused::AppLength);
    }
    match file.size.cmp(&header.file_len()) {
        Ordering::Less => return Err(Refused::CutShort),
        Ordering::Greater => return Err(Refused::TooLong),
        Ordering::Equal => {}
    }
    let package = Package { volume, file, len: header.app.len, crc: header.app.crc };

    let mut crc = Crc::start(chip);
    let mut vectors = [0; 2];
    let mut cursor = Cursor::default();
    let mut at = 0;
    while at < package.len {
        chip.kick();
        let count = package.read(disk, at, buf, &mut cursor)?;
        if at == 0 {
            vectors = [u32_at(buf, 0), u32_at(buf, 4)];
        }
        crc.feed(chip, &buf[..count]);
        at += count as u32;
    }
    if crc.finish(chip) != package.crc {
        return Err(Refused::AppCrc);
    }
    check_vectors(vectors[0], vectors[1], package.len)?;
    Ok(package)
}

impl Package {
    /// App bytes from `at` (a multiple of 4) into the page `buf`; `cursor` = the chain position of the last read of this
    /// loop (the drive is read-only here).
    pub fn read(
        &self,
        disk: &mut ReadOnly<impl Source>,
        at: u32,
        buf: &mut [u8],
        cursor: &mut Cursor,
    ) -> Result<usize, Refused> {
        let want = (buf.len() as u32).min(self.len - at) as usize;
        match self.volume.read_from(
            disk,
            &self.file,
            Header::APP_OFFSET + at,
            &mut buf[..want],
            cursor,
        ) {
            Ok(count) if count == want => Ok(count),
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
