//! The fixed-size files under SYSTEM/ (NSETUP.BIN, NREF.BIN, CALIB.BIN, TABLE.BIN): one open
//! (mount, find, create at boot) and one refind (the host changed the drive), shared by `Store`,
//! `nref::RefStore`, `calib::keep` and `table::keep`.

use super::{DIR, Error};
use fat::{Disk, Entry, SECTOR, Sector, Volume};

/// What `open` does with an absent file: nothing, or make it and fill it. The value is the fill
/// byte.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Create {
    Zeros = 0,
    No = 1,
    Ones = 0xFF,
}

impl Create {
    pub(crate) fn zeros(create: bool) -> Create {
        if create { Create::Zeros } else { Create::No }
    }
}

/// One fixed file: its path and its name in DIR (the last part of the path), kept as one pair.
pub(crate) struct Fixed {
    pub path: &'static str,
    pub name: &'static str,
}

/// A plain file of exactly `len` bytes (a directory or another size = BadFile, never written).
fn usable(e: &Entry, len: u32) -> bool {
    !e.is_dir() && e.size == len
}

/// Mount the drive and open `file` (path = DIR/name); with `create` (boot, before USB starts, or
/// with the drive lent) make DIR and the file when absent: `len` bytes, every cluster filled as
/// it says.
pub(crate) fn open<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    file: &Fixed,
    len: u32,
    create: Create,
) -> Result<(Volume, Entry), Error<D::Error>> {
    let vol = Volume::mount(disk)?;
    let entry = match vol.lookup(disk, file.path)? {
        Some(e) => e,
        None => {
            if create == Create::No {
                return Err(Error::Fat(fat::Error::NotFound));
            }
            if vol.lookup(disk, DIR)?.is_none() {
                vol.mkdir(disk, buf, "", DIR)?;
            }
            let e = vol.create_len(disk, buf, DIR, file.name, len)?;
            buf.fill(create as u8);
            for i in 0..len.div_ceil(SECTOR as u32) {
                vol.write_block(disk, DIR, &e, i, buf)?;
            }
            e
        }
    };
    if !usable(&entry, len) {
        return Err(Error::BadFile);
    }
    Ok((vol, entry))
}

/// Mount again (into `vol`) and find the file (the host changed the drive over USB); never
/// creates it.
pub(crate) fn refind<D: Disk>(
    vol: &mut Volume,
    disk: &mut D,
    path: &str,
    len: u32,
) -> Result<Entry, Error<D::Error>> {
    *vol = Volume::mount(disk)?;
    let e = vol.lookup(disk, path)?.ok_or(Error::Fat(fat::Error::NotFound))?;
    if !usable(&e, len) {
        return Err(Error::BadFile);
    }
    Ok(e)
}
