//! The saved copy of this unit's factory calibration: SYSTEM/CALIB.BIN on the user drive, for the
//! owner to copy to a PC. Layout, little endian: magic "CALB", length of the data (u32), CRC32 of
//! the data, then the data = the internal flash from `fe::MASTER_ADDR` to its end, unchanged.
//! `keep` writes the file at boot when it is absent or damaged, after `fixed_file::open` gave it a
//! whole cluster chain of its own. The data comes from the calibration area, never from the damaged
//! file. A valid copy is never written again, also when the flash now holds other bytes: that is
//! the case the copy exists for. Nothing here writes the internal flash.
use super::{DIR, Error, crc32, fixed_file};
use fat::{Disk, Entry, SECTOR, Sector, Volume};
use scope_core::fe::{Cal, GainCell, MASTER_LEN};

pub const PATH: &str = "SYSTEM/CALIB.BIN";
const FILE: fixed_file::Fixed = fixed_file::Fixed { path: PATH, name: "CALIB.BIN" };
/// Bytes the copy holds: the calibration area, the last 10 KiB of the internal flash.
pub const LEN: usize = 10240;
const HEAD: usize = 12;
const FILE_LEN: u32 = (HEAD + LEN) as u32;
const MAGIC: [u8; 4] = *b"CALB";

/// What SYSTEM/CALIB.BIN holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// No file.
    Absent,
    /// A valid copy whose calibration record (`MASTER_LEN` bytes) is the one now in the internal
    /// flash. The bytes behind the record do not count: the original firmware writes its own
    /// working data there each time it stores these pages.
    Equal,
    /// A valid copy of another calibration record.
    Differs,
    /// Wrong magic, length or CRC, or a broken cluster chain.
    Damaged,
}

/// The front end takes this calibration area; an erased or damaged one must never become the copy.
pub fn sound(flash: &[u8; LEN], gain_cell: GainCell) -> bool {
    Cal::parse_master(&flash[..MASTER_LEN], gain_cell).is_some()
}

/// The state of the file against the calibration area `flash`. With `write` (boot, before USB
/// starts only), an absent or damaged copy is written first if `flash` is `sound`. An entry of
/// another size or a directory = BadFile, never written.
pub fn keep<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    flash: &[u8; LEN],
    gain_cell: GainCell,
    write: bool,
) -> Result<State, Error<D::Error>> {
    let write = write && sound(flash, gain_cell);
    let (vol, entry) =
        match fixed_file::open(disk, buf, &FILE, FILE_LEN, fixed_file::Create::zeros(write)) {
            Err(Error::Fat(fat::Error::NotFound)) => return Ok(State::Absent),
            opened => opened?,
        };
    let state = match compare(&vol, disk, buf, &entry, flash) {
        Err(fat::Error::Disk(e)) => return Err(Error::Fat(fat::Error::Disk(e))),
        compared => compared.unwrap_or(State::Damaged),
    };
    if state != State::Damaged || !write {
        return Ok(state);
    }
    // The sector with the header last: the data behind a new header is whole.
    for index in (0..FILE_LEN.div_ceil(SECTOR as u32)).rev() {
        let at = index as usize * SECTOR;
        buf.fill(0);
        if index == 0 {
            buf[..4].copy_from_slice(&MAGIC);
            buf[4..8].copy_from_slice(&(LEN as u32).to_le_bytes());
            buf[8..HEAD].copy_from_slice(&crc32(0, flash).to_le_bytes());
            buf[HEAD..].copy_from_slice(&flash[..SECTOR - HEAD]);
        } else {
            let part = &flash[at - HEAD..LEN.min(at - HEAD + SECTOR)];
            buf[..part.len()].copy_from_slice(part);
        }
        vol.write_block(disk, DIR, &entry, index, buf)?;
    }
    Ok(State::Equal)
}

fn compare<D: Disk>(
    vol: &Volume,
    disk: &mut D,
    buf: &mut Sector,
    entry: &Entry,
    flash: &[u8; LEN],
) -> Result<State, fat::Error<D::Error>> {
    let mut head = [0u8; HEAD];
    vol.read(disk, entry, 0, &mut head)?;
    if head[..4] != MAGIC || head[4..8] != (LEN as u32).to_le_bytes() {
        return Ok(State::Damaged);
    }
    let (mut crc, mut equal, mut at) = (0, true, 0);
    while at < LEN {
        let n = vol.read(disk, entry, (HEAD + at) as u32, buf)?;
        crc = crc32(crc, &buf[..n]);
        let record = at.min(MASTER_LEN)..(at + n).min(MASTER_LEN);
        equal &= buf[..record.len()] == flash[record];
        at += n;
    }
    Ok(match head[8..] == crc.to_le_bytes() {
        false => State::Damaged,
        true if equal => State::Equal,
        true => State::Differs,
    })
}
