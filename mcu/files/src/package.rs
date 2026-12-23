//! The update package `1:/REOWON.UPP` after the update: the own bootloader (mcu/boot package.rs, update.rs) flashes it and
//! leaves the file; the app deletes it once it runs on exactly that image, so the next boot does not look at it again.
//!
//! The file is the stock package container (toolchain/package/upp.py): plain = byte - KEY[position % 8]; "UpgradePack" at
//! 0x14; two table entries of 0x40 bytes from 0x20 (type, offset, length, CRC-32, load address). The app entry (type 1)
//! length + CRC-32 are compared with the bootloader's app record (`status_page::app_record`: magic "ReOW", length, CRC-32 of
//! the flashed image, which the bootloader verified against the file). Equal = this image came from this file: delete.
//! Anything else = kept: another package, a stale file, no record (the stock bootloader writes none), a file that does not
//! decode. Scope.upp (the stock name) is never touched. No write when the file is absent. The whole step runs in one lend:
//! a host that holds the MSC block (a transfer in progress) = `Busy`, nothing deleted.
use crate::{Lend, NotLent};
use fat::{Sector, Volume};

pub const FILE_NAME: &str = "REOWON.UPP";
const KEY: [u8; 8] = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92];
const MAGIC_AT: usize = 0x14;
const MAGIC: &[u8] = b"UpgradePack";
const TABLE: usize = 0x20;
const ENTRY: usize = 0x40;
/// Table end (two entries); the container's data starts at 0xC8.
const HEADER: usize = TABLE + 2 * ENTRY;
const TYPE_APP: u32 = 1;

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

fn word(plain: &[u8; HEADER], at: usize) -> u32 {
    u32::from_le_bytes([plain[at], plain[at + 1], plain[at + 2], plain[at + 3]])
}

/// (length, CRC-32) of the container's app entry, None if the header is not a package with an app entry.
fn app_entry(plain: &[u8; HEADER]) -> Option<(u32, u32)> {
    if &plain[MAGIC_AT..MAGIC_AT + MAGIC.len()] != MAGIC {
        return None;
    }
    [TABLE, TABLE + ENTRY].into_iter().find(|&e| word(plain, e) == TYPE_APP).map(|e| (word(plain, e + 8), word(plain, e + 12)))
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
        let mut plain = [0u8; HEADER];
        match volume.read(d, &file, 0, &mut plain) {
            Ok(count) if count == HEADER => {}
            _ => return Retire::Kept,
        }
        for (at, byte) in plain.iter_mut().enumerate() {
            *byte = byte.wrapping_sub(KEY[at % 8]);
        }
        if record.is_none() || app_entry(&plain) != record {
            return Retire::Kept;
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
