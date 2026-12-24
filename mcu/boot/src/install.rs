//! The installer: the original bootloader starts it as its app, and it puts our bootloader in the place of the original one.
//!
//! Order: check itself and the bootloader, save the bootloader to the drive (`original_backup`), replace it (`swap`). A power
//! cut before the replacement starts the original bootloader and then this program from the top; one during it starts
//! this program, which goes on with the replacement. Nothing below its own address is written before every check passed.

use crate::layout::{APP_BASE, FLASH_BASE, PAGE};
use crate::original_backup::{self, Fault};
use crate::{Chip, crc, swap};
use fat::{Disk, Sector};

/// The pages of our bootloader: everything below its app.
const PAGES: u32 = (APP_BASE - FLASH_BASE) / PAGE;

/// Our bootloader as the installer carries it.
#[derive(Clone, Copy)]
pub struct Payload<'a> {
    pub image: &'a [u8],
    /// CRC-32 (zlib) of `image`, from the build.
    pub crc: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The installer itself is damaged.
    Payload,
    /// Not a bootloader this program may replace.
    UnknownBootloader,
    /// No whole backup on the drive.
    Backup(Fault),
    /// The flash cannot be written; `swap::bootloader_starts` tells whether the old bootloader is still there.
    Flash,
}

/// `program` = the two vector words of the installer. Ok = our bootloader is in place and read back: reset.
pub fn install<D: Disk>(
    chip: &mut impl Chip,
    disk: &mut D,
    payload: Payload,
    program: [u32; 2],
    buf: &mut Sector,
) -> Result<(), Stopped> {
    if payload.image.len() > (PAGES * PAGE) as usize || crc_of(chip, payload.image) != payload.crc {
        return Err(Stopped::Payload);
    }
    if !swap::begun(chip, program) {
        if !original_backup::known(crc::of_flash(chip, FLASH_BASE, original_backup::CODE)) {
            return Err(Stopped::UnknownBootloader);
        }
        save(chip, disk, buf).map_err(Stopped::Backup)?;
    }
    let read = |index: u32, page: &mut [u8]| {
        let rest = payload.image.get((index * PAGE) as usize..).unwrap_or(&[]);
        let count = rest.len().min(page.len());
        page[..count].copy_from_slice(&rest[..count]);
        page[count..].fill(0xFF);
        Ok(())
    };
    swap::replace(chip, program, PAGES, read, |_, _| Ok(()), buf).map_err(|_| Stopped::Flash)
}

fn crc_of(chip: &mut impl Chip, bytes: &[u8]) -> u32 {
    let mut crc = crc::Crc::start(chip);
    crc.feed(chip, bytes);
    crc.finish(chip)
}

/// A whole backup of this flash stays; one that differs from it (another unit, an older state of the status page) is
/// written again, which the caller allows only while the flash holds a known original bootloader. A file that cannot be
/// read is not taken for a damaged one. A power cut during the rewrite leaves the flash as it is; the next start finds a
/// file `open` refuses and writes it again.
fn save<D: Disk>(chip: &mut impl Chip, disk: &mut D, buf: &mut Sector) -> Result<(), Fault> {
    // a directory or FAT write that a power cut interrupted is ended first; without a volume `open` reports it
    let _ = fat::recover(disk, buf);
    match original_backup::open(chip, disk, buf) {
        Ok(kept) if kept.is_of_flash(chip) => Ok(()),
        Ok(_) | Err(Fault::Missing | Fault::Damaged) => {
            original_backup::write(chip, disk, buf).map(|_| ())
        }
        Err(fault) => Err(fault),
    }
}
