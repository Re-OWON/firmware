//! The update file `1:/REOWON.UPP` after the bootloader (`mcu/boot`) wrote its app: the app that
//! runs on exactly that image writes the FPGA part (`fpga_update`), then deletes the file.
//!
//! Length and CRC-32 of the app in the file's header (`settings::update_file`) are compared with
//! the bootloader's app record. Anything but equal is kept and not used: another image, no record,
//! no update file. `Scope.upp` is never touched. The whole step runs in one lend: while the host
//! holds the drive nothing happens (`Busy`).
use crate::fpga_update::{self, ConfigFlash, Update};
use crate::{Lend, NotLent};
use fat::{Sector, Volume};
pub use settings::update_file::FILE_NAME;
use settings::update_file::{HEADER, Header};

/// What `finish_update` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Finish {
    /// No such file (or no drive): nothing written.
    Absent,
    /// The app is the one of the file. The file is gone after `Equal` and `Written`, and stays
    /// after the others. `SlotAOpen` also without such a file.
    Ours(Update),
    /// Not the file of this app, or a read or FAT error: nothing written.
    Kept,
    /// The host holds the MSC block: nothing done.
    Busy,
}

/// End the update the file started. `record` = the bootloader's app record: length and CRC-32 of
/// the flashed image; None = no record. Whatever else came out, a slot A without an image is
/// `SlotAOpen`: an earlier start may have left it so.
pub fn finish_update<L: Lend>(
    drive: &mut L,
    record: Option<(u32, u32)>,
    flash: &mut impl ConfigFlash,
) -> Finish {
    let mut deleted = false;
    let lent = drive.lend(|d, sector: &mut Sector| {
        let Ok(volume) = Volume::mount(d) else { return Finish::Kept };
        let file = match volume.lookup(d, FILE_NAME) {
            Ok(None) => return Finish::Absent,
            Ok(Some(file)) if !file.is_dir() => file,
            _ => return Finish::Kept,
        };
        let mut bytes = [0u8; HEADER];
        if !matches!(volume.read(d, &file, 0, &mut bytes), Ok(HEADER)) {
            return Finish::Kept;
        }
        let header = match Header::parse(&bytes) {
            Ok(header) if record == Some((header.app.len, header.app.crc)) => header,
            _ => return Finish::Kept,
        };
        let done = fpga_update::update(d, &volume, &file, &header, sector, flash);
        if matches!(done, Update::Equal | Update::Written) {
            // a file that stays is found equal and deleted at the next start
            deleted = volume.remove(d, sector, "", &file).is_ok();
        }
        Finish::Ours(done)
    });
    if deleted {
        drive.medium_changed(); // the host's view of the directory changed
    }
    let done = match lent {
        Ok(done) => done,
        Err(NotLent::NoDrive) => Finish::Absent,
        Err(NotLent::Busy) => Finish::Busy,
    };
    if done != Finish::Ours(Update::Written) && fpga_update::slot_a_open(flash) {
        return Finish::Ours(Update::SlotAOpen);
    }
    done
}
