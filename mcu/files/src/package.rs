//! The update file `1:/REOWON.UPP` after the update: the bootloader (`mcu/boot`) flashes it and leaves it there; the app
//! deletes it once it runs on exactly that image, so the next boot does not look at it again.
//!
//! Length and CRC-32 of the app in the file's header (`settings::update_file`) are compared with the bootloader's app
//! record (`status_page::app_record`). Equal = this image came from this file: delete. Anything else is kept: another
//! image, no record, a file that is no update file. `Scope.upp` is never touched. No write when the file is absent. The
//! whole step runs in one lend: while the host holds the drive nothing is deleted (`Busy`).
use crate::{Lend, NotLent};
use fat::{Sector, Volume};
use settings::update_file::{Header, HEADER};
pub use settings::update_file::FILE_NAME;

/// What `retire` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Retire {
    /// No such file (or no drive): nothing written.
    Absent,
    /// The file belongs to the running image and was removed.
    Deleted,
    /// The file stays: another image, no app record, not a package, a read or FAT error.
    Kept,
    /// The host holds the MSC block: nothing done, a later attempt may retry.
    Busy,
}

/// Delete `1:/REOWON.UPP` if it is the package of the running image (`record` = the bootloader's app record: length and
/// CRC-32 of the flashed image; None = no record).
pub fn retire<L: Lend>(drive: &mut L, record: Option<(u32, u32)>) -> Retire {
    let lent = drive.lend(|d, sector: &mut Sector| {
        let Ok(volume) = Volume::mount(d) else { return Retire::Kept };
        let file = match volume.lookup(d, FILE_NAME) {
            Ok(None) => return Retire::Absent,
            Ok(Some(file)) if !file.is_dir() => file,
            _ => return Retire::Kept,
        };
        let mut bytes = [0u8; HEADER];
        if !matches!(volume.read(d, &file, 0, &mut bytes), Ok(HEADER)) {
            return Retire::Kept;
        }
        match Header::parse(&bytes) {
            Ok(header) if record == Some((header.app.len, header.app.crc)) => {}
            _ => return Retire::Kept,
        }
        match volume.remove(d, sector, FILE_NAME) {
            Ok(()) => Retire::Deleted,
            Err(_) => Retire::Kept,
        }
    });
    match lent {
        Ok(Retire::Deleted) => {
            drive.medium_changed(); // the host's view of the directory changed
            Retire::Deleted
        }
        Ok(done) => done,
        Err(NotLent::NoDrive) => Retire::Absent,
        Err(NotLent::Busy) => Retire::Busy,
    }
}
