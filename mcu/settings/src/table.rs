//! The original firmware's settings file SYSTEM/TABLE.BIN: its state against this unit's calibration, and its restore.
//! Layout: settings of the original firmware, from `MASTER_SHIFT` on its copy of the calibration record in the internal
//! flash, then a check value over everything in front of it. This firmware never reads the settings.
//! The restore has one content: the original firmware's default settings, this unit's calibration, the check value. That is
//! the file the original firmware makes itself when it finds none. It is written in place: a power cut leaves a file that
//! differs, or none, and the next restore writes it again. Nothing here writes the internal flash.
//! Broken or shared FAT chain: the file first moves, bytes included, to a new cluster; no cluster
//! of the old chain is written or freed, it may be another file's (`Volume::own_table_chain`).
use super::calib::{LEN, sound};
use super::fixed_file::{self, Create, Fixed};
use super::{DIR, Error};
use fat::{Disk, SECTOR, Sector, TABLE_BYTES, Volume};
use scope_core::fe::{MASTER_LEN, MASTER_SHIFT};

pub const PATH: &str = "SYSTEM/TABLE.BIN";
const FILE: Fixed = Fixed { path: PATH, name: "TABLE.BIN" };
const CAL_END: usize = MASTER_SHIFT + MASTER_LEN;
/// Place of the check value.
const CHECK: usize = TABLE_BYTES as usize - 4;

/// Two bytes in the calibration part that the original firmware writes in normal use, no calibration: 0x272 is set when a
/// menu page is drawn, 0x308 keeps the language over a settings reset.
const NOT_CAL: [usize; 2] = [0x272, 0x308];

/// What SYSTEM/TABLE.BIN holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// This unit's calibration (`NOT_CAL` left out) and a right check value.
    Equal,
    /// Anything else under the name.
    Differs,
    /// No file.
    Missing,
    /// No drive, or none that can be read.
    NoVolume,
}

impl State {
    /// The word of the console line `STAT?`.
    pub const fn name(self) -> &'static str {
        match self {
            State::Equal => "equal",
            State::Differs => "differs",
            State::Missing => "missing",
            State::NoVolume => "no_volume",
        }
    }
}

/// The state of the file against the calibration area `flash`. With `write`, a file that differs or is missing is written
/// first, if `flash` is `sound`; the answer is then what the drive holds after it, so a failed write is no `Equal`.
/// The caller of a write must have the drive to itself, look up the write guard again and report the change to the PC.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold: boot and one menu action
pub fn keep<D: Disk>(disk: &mut D, buf: &mut Sector, flash: &[u8; LEN], write: bool) -> State {
    let mut write = write
        && sound(flash)
        // refused = the file's chain is not its own, and nothing below may free or write it
        && Volume::mount(disk).is_ok_and(|vol| vol.own_table_chain(disk, buf));
    loop {
        // A new file is filled with 0xFF: all zeros carry a right check value, and a power cut would leave them to the
        // original firmware as settings.
        match fixed_file::open(
            disk,
            buf,
            &FILE,
            TABLE_BYTES,
            if write { Create::Ones } else { Create::No },
        ) {
            Ok((vol, entry)) => {
                let sealed = vol.read(disk, &entry, 0, buf).is_ok() && seal(buf);
                for at in NOT_CAL {
                    buf[at] = flash[at - MASTER_SHIFT];
                }
                if sealed
                    && buf[MASTER_SHIFT..CAL_END].first_chunk::<MASTER_LEN>() == flash.first_chunk()
                {
                    return State::Equal;
                }
                if !write {
                    return State::Differs;
                }
                defaults(buf);
                buf[MASTER_SHIFT..CAL_END].copy_from_slice(&flash[..MASTER_LEN]);
                seal(buf);
                let _ = vol.write_block(disk, DIR, &entry, 0, buf); // the next round tells
            }
            // Another size: made anew in the next round. A directory is not removed.
            Err(Error::BadFile) if write => {
                let removed = Volume::mount(disk).and_then(|vol| match vol.lookup(disk, PATH)? {
                    Some(entry) => vol.remove(disk, buf, DIR, &entry),
                    None => Err(fat::Error::NotFound),
                });
                if removed.is_ok() {
                    continue;
                }
            }
            Err(Error::BadFile) => return State::Differs,
            Err(Error::Fat(fat::Error::NotFound)) => return State::Missing,
            Err(_) if write => {}
            Err(_) => return State::NoVolume,
        }
        write = false;
    }
}

/// Puts the check value in: the original firmware's CRC, polynomial 0x1021 in a 32-bit register over signed bytes.
/// True = it was right before.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn seal(buf: &mut Sector) -> bool {
    let mut c = 0i32;
    for &b in &buf[..CHECK] {
        c ^= i32::from(b as i8) << 8;
        for _ in 0..8 {
            c = c << 1 ^ if c & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    let new = c.to_le_bytes();
    let right = buf[CHECK..CHECK + 4] == new;
    buf[CHECK..CHECK + 4].copy_from_slice(&new);
    right
}

/// The default settings, run-coded: a byte (zeros before the bytes << 3 | number of bytes), then the bytes.
static RUNS: [u8; 131] = [
    0x81, 0x01, 0x19, 0x32, 0x59, 0x01, 0x1C, 0xCD, 0xCC, 0xCC, 0x3D, 0x33, 0xF0, 0x3F, 0x07, 0x1A,
    0x40, 0x9C, 0x51, 0x01, 0x1C, 0xCE, 0xFF, 0xFF, 0xFF, 0x41, 0x01, 0x1C, 0xCD, 0xCC, 0xCC, 0x3D,
    0x33, 0xF0, 0x3F, 0x07, 0x1A, 0x40, 0x9C, 0x71, 0x32, 0x3C, 0xCE, 0xFF, 0xFF, 0xFF, 0x10, 0xF8,
    0xF9, 0x10, 0x63, 0x3C, 0x9F, 0x40, 0x81, 0x01, 0x19, 0x01, 0x61, 0x03, 0x88, 0xF8, 0xF8, 0xFE,
    0x05, 0x03, 0x01, 0x01, 0x01, 0x01, 0xB4, 0x65, 0xCD, 0xCD, 0x41, 0x24, 0x80, 0x84, 0x2E, 0x41,
    0x22, 0x62, 0x01, 0x52, 0xF4, 0x01, 0x16, 0x0C, 0xFE, 0xFF, 0xFF, 0xE8, 0x03, 0x32, 0xF4, 0x01,
    0x14, 0x0C, 0xFE, 0xFF, 0xFF, 0x22, 0x88, 0x13, 0x36, 0x80, 0x84, 0x1E, 0x41, 0x14, 0xAE, 0x07,
    0x47, 0xE1, 0x7A, 0x84, 0x9E, 0x40, 0x14, 0x07, 0xAE, 0x47, 0xE1, 0x7A, 0x84, 0x9E, 0x40, 0x21,
    0x01, 0x39, 0x32,
];

/// The original firmware's default settings, zeros behind them.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn defaults(buf: &mut Sector) {
    buf.fill(0);
    let (mut at, mut left) = (0, 0);
    for &b in &RUNS {
        if left == 0 {
            at += b as usize >> 3;
            left = b & 7;
        } else {
            buf[at % SECTOR] = b;
            at += 1;
            left -= 1;
        }
    }
}
