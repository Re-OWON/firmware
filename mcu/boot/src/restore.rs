//! The restorer: our bootloader installs and starts it as its app, and it puts the original
//! bootloader back in our place.
//!
//! Order: check the backup and the original update file on the drive, replace the bootloader
//! (`swap`), and as the last step before the final page 0 write the saved status page with the
//! update flag set, so that the original bootloader installs the vendor file at its first start.
//! Nothing is erased before both files are good, also in a start after a power cut.
//!
//! All of its code lies above the pages it writes, so it can go on, or attach the USB drive, in
//! every state in between. The original bootloader starts it too, as its app, until the original
//! update file is installed.

use crate::layout::{FLASH_BASE, ORIGINAL_BOOTLOADER_END, PAGE};
use crate::original_backup::{self, Fault};
use crate::package::Refused;
use crate::update::{self, Failure};
use crate::{Chip, FlashFault, ReadOnly, Source, crc, swap, vendor_package};
use core::cell::RefCell;

pub use crate::vendor_package::check;

const PAGES: u32 = (ORIGINAL_BOOTLOADER_END - FLASH_BASE) / PAGE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The original bootloader is back already, but it did not install the original update file.
    Restored,
    /// No whole backup on the drive.
    Backup(Fault),
    /// No good original update file on the drive.
    Vendor(Refused),
    /// The flash cannot be written, or the drive not read; the next start goes on.
    Flash,
}

/// `program` = the two vector words of the restorer. Ok = the original bootloader is in place and
/// read back: reset.
pub fn restore<C: Chip>(
    chip: &mut C,
    disk: &mut ReadOnly<impl Source>,
    program: [u32; 2],
    buf: &mut [u8],
) -> Result<(), Stopped> {
    if original_bootloader_starts(chip) {
        return Err(Stopped::Restored);
    }
    let backup = original_backup::open(chip, disk, buf).map_err(Stopped::Backup)?;
    check(chip, disk, buf).map_err(Stopped::Vendor)?;
    let disk = RefCell::new(disk);
    let cursor = core::cell::Cell::new(fat::Cursor::default());
    let content = |at: u32, page: &mut [u8]| {
        let mut now = cursor.get();
        let read = backup.read(*disk.borrow_mut(), at, page, &mut now);
        cursor.set(now);
        read.map_err(|_| FlashFault)
    };
    let status = |chip: &mut C, page: &mut [u8]| {
        content(original_backup::BOOTLOADER, page)?;
        vendor_package::write_armed(chip, page)
    };
    swap::replace(chip, program, PAGES, |index, page| content(index * PAGE, page), status, buf)
        .map_err(|_| Stopped::Flash)
}

fn original_bootloader_starts(chip: &mut impl Chip) -> bool {
    original_backup::known(crc::of_flash(chip, FLASH_BASE, original_backup::CODE))
}

/// After the host has written to the drive of a stopped restorer: true = `update`, then a reset.
///
/// With the original bootloader in place: the host brought a original update file (`seen`, see
/// `vendor_package`). Else: a REOWON.UPP other than this program for our bootloader, or both files
/// of the way back are good now.
pub fn host_brought_package(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    seen: &mut Option<vendor_package::Package>,
    buf: &mut [u8],
) -> bool {
    if original_bootloader_starts(chip) {
        return vendor_package::host_brought_package(chip, disk, seen, buf);
    }
    other_app(chip, disk, buf)
        || (original_backup::open(chip, disk, buf).is_ok() && check(chip, disk, buf).is_ok())
}

/// Set the update flag of the bootloader in place if there is a file for it. Without one the reset
/// starts the restorer.
pub fn update(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    buf: &mut [u8],
) -> Result<(), Failure> {
    if original_bootloader_starts(chip) {
        return vendor_package::update(chip, disk, buf);
    }
    if other_app(chip, disk, buf) {
        return update::arm(chip, buf).map_err(|_| Failure::Write);
    }
    Ok(())
}

/// Our bootloader is in place and REOWON.UPP holds another app than the installed one, which is
/// this program.
fn other_app(chip: &mut impl Chip, disk: &mut ReadOnly<impl Source>, buf: &mut [u8]) -> bool {
    swap::bootloader_starts(chip) && update::host_brought_package(chip, disk, &mut None, buf)
}
