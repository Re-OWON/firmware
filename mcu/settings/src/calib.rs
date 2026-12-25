//! The saved copy of this unit's factory calibration: SYSTEM/CALIB.BIN on the user drive, for the owner to copy to a PC.
//! Layout, little endian: magic "CALB", length of the data (u32), CRC-32 of the data, then the data = the internal flash
//! from `fe::MASTER_ADDR` to its end, unchanged.
//! `keep` writes the file at boot when it is absent or damaged; with a broken cluster chain the file is removed and made
//! anew, once. A damaged file that shares a cluster with another file stays as it is. The data comes from the calibration area, never from the damaged file. A valid copy is never written again, also when the flash
//! now holds other bytes: that is the case the copy exists for. Nothing here writes the internal flash.
use super::{DIR, Error, crc32, fixed_file};
use fat::{Disk, Entry, SECTOR, Sector, Volume};
use scope_core::fe::{Cal, MASTER_LEN};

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
    /// A valid copy of the bytes now in the internal flash.
    Equal,
    /// A valid copy of other bytes.
    Differs,
    /// Wrong magic, length or CRC, or a broken cluster chain. After a `keep` that may write: the
    /// chain shares a cluster with another file, and nothing was written.
    Damaged,
}

/// The front end takes this calibration area; an erased or damaged one must never become the copy.
pub fn sound(flash: &[u8; LEN]) -> bool {
    Cal::parse_master(&flash[..MASTER_LEN]).is_some()
}

/// The state of the file against the calibration area `flash`. With `write` (boot, before USB starts only), an absent or
/// damaged copy is written first if `flash` is `sound` and the file's clusters are its own alone. An entry of another size or a directory = BadFile, never written.
#[cfg_attr(target_os = "none", optimize(size))] // cold: boot and one console query
pub fn keep<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    flash: &[u8; LEN],
    write: bool,
) -> Result<State, Error<D::Error>> {
    let write = write && sound(flash);
    let mut anew = false;
    'again: loop {
        let (vol, entry) =
            match fixed_file::open(disk, buf, &FILE, FILE_LEN, fixed_file::Create::zeros(write)) {
                Err(Error::Fat(fat::Error::NotFound)) => return Ok(State::Absent),
                opened => opened?,
            };
        let state = match compare(&vol, disk, buf, &entry, flash) {
            Err(fat::Error::Disk(e)) => return Err(Error::Fat(fat::Error::Disk(e))),
            compared => compared.unwrap_or(State::Damaged),
        };
        if state != State::Damaged || !write || !vol.owns_chain(disk, buf, &entry)? {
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
            match vol.write_block(disk, DIR, &entry, index, buf) {
                // A broken cluster chain: the file is removed and made anew in the next round, once.
                Err(fat::Error::Changed) if !anew => {
                    anew = true;
                    vol.remove(disk, buf, DIR, &entry)?;
                    continue 'again;
                }
                written => written?,
            }
        }
        return Ok(State::Equal);
    }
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
        equal &= buf[..n] == flash[at..at + n];
        at += n;
    }
    Ok(match head[8..] == crc.to_le_bytes() {
        false => State::Damaged,
        true if equal => State::Equal,
        true => State::Differs,
    })
}
