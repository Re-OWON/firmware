//! The backup of the original bootloader on the user drive, `1:/STOCKBL.BIN`: written by the installer before it replaces
//! that bootloader, read by the restorer that puts it back. Header (little endian), then the flash content:
//!   0x00  8  magic `REOWONBL`
//!   0x08  4  version, 1
//!   0x0C  4  length of the content
//!   0x10  4  CRC-32 (zlib) of the content
//!   0x14     flash from `FLASH_BASE` to `ORIGINAL_APP_BASE`, then the status page

use crate::crc::Crc;
use crate::layout::{FLASH_BASE, ORIGINAL_APP_BASE, PAGE, STATUS_PAGE};
use crate::{Chip, u32_at};
use fat::{Cursor, Disk, Entry, Error, SECTOR, Sector, Volume};

pub const FILE_NAME: &str = "STOCKBL.BIN";
pub const MAGIC: [u8; 8] = *b"REOWONBL";
pub const VERSION: u32 = 1;
pub const HEADER: u32 = 0x14;
/// The flash below the original app: the bootloader and the erased gap behind it.
pub const BOOTLOADER: u32 = ORIGINAL_APP_BASE - FLASH_BASE;
pub const CONTENT: u32 = BOOTLOADER + PAGE;
pub const FILE_LEN: u32 = HEADER + CONTENT;

/// Bytes of the bootloader that differ from erased flash; `KNOWN` is the CRC-32 of these.
pub const CODE: u32 = 0x8004;
/// Original bootloaders that may be replaced.
const KNOWN: [u32; 1] = [0xD859_BAE6];

pub fn known(code_crc: u32) -> bool {
    KNOWN.contains(&code_crc)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// No readable volume.
    NoVolume,
    /// No such file.
    Missing,
    /// Another magic, version, length or CRC than a whole backup has.
    Damaged,
    /// A whole file, but of a bootloader that is not on the list.
    UnknownBootloader,
    /// No contiguous room for the file, or a directory or protected file has its name.
    NoRoom,
    Read,
    Write,
}

/// A checked backup file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backup {
    volume: Volume,
    file: Entry,
    /// The CRC-32 of the content, as the header and the read-through agree on it.
    crc: u32,
}

/// The backup on the drive, whole and of a known bootloader. `buf` holds a multiple of 4 bytes.
pub fn open<D: Disk>(chip: &mut impl Chip, disk: &mut D, buf: &mut [u8]) -> Result<Backup, Fault> {
    let volume = Volume::mount(disk).map_err(|_| Fault::NoVolume)?;
    let file = match volume.lookup(disk, FILE_NAME) {
        Ok(Some(file)) => file,
        Ok(None) => return Err(Fault::Missing),
        Err(_) => return Err(Fault::Read),
    };
    if file.is_dir() || file.size != FILE_LEN {
        return Err(Fault::Damaged);
    }
    let mut header = [0; HEADER as usize];
    if !matches!(volume.read(disk, &file, 0, &mut header), Ok(count) if count == header.len()) {
        return Err(Fault::Read);
    }
    if header[..8] != MAGIC || u32_at(&header, 8) != VERSION || u32_at(&header, 12) != CONTENT {
        return Err(Fault::Damaged);
    }
    let backup = Backup { volume, file, crc: u32_at(&header, 16) };
    let mut crc = Crc::start(chip);
    let mut code = 0;
    let (mut at, mut cursor) = (0, Cursor::default());
    while at < CONTENT {
        chip.kick();
        // one read ends where the code ends: its CRC is an intermediate value of the whole one
        let end = if at < CODE { CODE } else { CONTENT };
        let count = (buf.len() as u32).min(end - at) as usize;
        backup.read(disk, at, &mut buf[..count], &mut cursor)?;
        crc.feed(chip, &buf[..count]);
        at += count as u32;
        if at == CODE {
            code = crc.so_far(chip);
        }
    }
    if crc.finish(chip) != u32_at(&header, 16) {
        return Err(Fault::Damaged);
    }
    if !known(code) {
        return Err(Fault::UnknownBootloader);
    }
    Ok(backup)
}

/// The CRC-32 of what `write` puts in the content now: the flash below the original app, then the status page.
pub fn flash_crc(chip: &mut impl Chip) -> u32 {
    let crc = Crc::start(chip);
    chip.crc_flash(FLASH_BASE, BOOTLOADER / 4);
    chip.crc_flash(STATUS_PAGE, PAGE / 4);
    crc.finish(chip)
}

impl Backup {
    /// The file holds what the flash holds now (gap and status page too).
    pub fn is_of_flash(&self, chip: &mut impl Chip) -> bool {
        self.crc == flash_crc(chip)
    }

    /// Fill `buf` with the content from `at` (offset in the content, not in the file); `cursor` = the chain position of
    /// the last read of this loop (nothing writes the drive meanwhile).
    pub fn read<D: Disk>(
        &self,
        disk: &mut D,
        at: u32,
        buf: &mut [u8],
        cursor: &mut Cursor,
    ) -> Result<(), Fault> {
        match self.volume.read_from(disk, &self.file, HEADER + at, buf, cursor) {
            Ok(count) if count == buf.len() => Ok(()),
            _ => Err(Fault::Read),
        }
    }
}

/// Write the file from the flash and read it back. The caller has checked that the flash holds a known bootloader.
///
/// A file of that name is replaced, so the caller keeps a whole one by asking `open` first. A power cut leaves a file
/// that `open` refuses.
pub fn write<D: Disk>(
    chip: &mut impl Chip,
    disk: &mut D,
    buf: &mut Sector,
) -> Result<Backup, Fault> {
    let volume = Volume::mount(disk).map_err(|_| Fault::NoVolume)?;
    chip.kick();
    let crc = flash_crc(chip);
    let mut header = [0; HEADER as usize];
    header[..8].copy_from_slice(&MAGIC);
    for (field, value) in [(8, VERSION), (12, CONTENT), (16, crc)] {
        header[field..field + 4].copy_from_slice(&value.to_le_bytes());
    }

    let (file, old_chain) =
        volume.replace_len(disk, buf, FILE_NAME, FILE_LEN).map_err(create_fault)?;
    for index in 0..FILE_LEN.div_ceil(SECTOR as u32) {
        chip.kick();
        for (word, bytes) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = index * SECTOR as u32 + word as u32 * 4;
            let content = match at.checked_sub(HEADER) {
                None => u32_at(&header, at as usize),
                Some(at) if at < BOOTLOADER => chip.word(FLASH_BASE + at),
                Some(at) if at < CONTENT => chip.word(STATUS_PAGE + at - BOOTLOADER),
                Some(_) => u32::MAX,
            };
            bytes.copy_from_slice(&content.to_le_bytes());
        }
        volume.write_block_at(disk, FILE_NAME, &file, index, buf).map_err(|_| Fault::Write)?;
    }
    volume.free_chain(disk, buf, old_chain).map_err(|_| Fault::Write)?;
    open(chip, disk, buf)
}

fn create_fault<E>(error: Error<E>) -> Fault {
    match error {
        Error::NoSpace | Error::NoDirSpace | Error::Exists => Fault::NoRoom,
        _ => Fault::Write,
    }
}
