//! The fixed-size files under SYSTEM/ (NSETUP.BIN, NREF.BIN, CALIB.BIN, TABLE.BIN): one open
//! (mount, find, create or mend at boot) and one refind (the host changed the drive), shared by
//! `Store`, `nref::RefStore`, `calib::keep` and `table::keep`.

use super::{DIR, Error};
use fat::{Disk, Entry, Sector, Volume};

/// What `open` may write: nothing, or an absent file (made and filled) and a cluster chain that is
/// broken or shared (mended). The value is the fill byte of a new file.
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
/// with the drive lent) make DIR and the file when absent: `len` bytes, every sector filled as
/// it says before the file has its name, so a power cut never leaves one with older bytes. A file
/// whose cluster chain is broken or shared with another file then gets a whole one of its own, with
/// the sectors that can still be read (`Volume::mend_chain`).
pub(crate) fn open<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    file: &Fixed,
    len: u32,
    create: Create,
) -> Result<(Volume, Entry), Error<D::Error>> {
    let vol = Volume::mount(disk)?;
    let entry = match vol.lookup(disk, file.path)? {
        Some(e) if !usable(&e, len) => return Err(Error::BadFile),
        Some(e) if create == Create::No => e,
        Some(e) => vol.mend_chain(disk, buf, e)?,
        None if create == Create::No => return Err(Error::Fat(fat::Error::NotFound)),
        None => {
            if vol.lookup(disk, DIR)?.is_none() {
                vol.mkdir(disk, buf, "", DIR)?;
            }
            vol.create_filled(disk, buf, DIR, file.name, len, create as u8)?
        }
    };
    Ok((vol, entry))
}

/// Mount again (into `vol`) and find the file (the host changed the drive over USB); never
/// creates it. `write`: the caller writes into the file next, so a chain that another file shares
/// (`Volume::owns_chain`) is BadFile and nothing is written; a restart gives the file a chain of
/// its own (`open`). `buf` is used up.
pub(crate) fn refind<D: Disk>(
    vol: &mut Volume,
    disk: &mut D,
    buf: &mut Sector,
    path: &str,
    len: u32,
    write: bool,
) -> Result<Entry, Error<D::Error>> {
    *vol = Volume::mount(disk)?;
    let e = vol.lookup(disk, path)?.ok_or(Error::Fat(fat::Error::NotFound))?;
    if !usable(&e, len) || (write && !vol.owns_chain(disk, buf, &e)?) {
        return Err(Error::BadFile);
    }
    Ok(e)
}

/// `open` for the files that hold the user's data (NSETUP.BIN, NREF.BIN). `create` as in `open`;
/// when it finds no room to mend a chain, the file is opened as it is: its data stays readable, and
/// a write into it is refused while the chain is shared (`refind`, `Volume::owns_chain`).
pub(crate) fn open_readable<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    file: &Fixed,
    len: u32,
    create: bool,
) -> Result<(Volume, Entry), Error<D::Error>> {
    match open(disk, buf, file, len, Create::zeros(create)) {
        Err(Error::Fat(fat::Error::NoSpace)) => match open(disk, buf, file, len, Create::No) {
            Err(Error::Fat(fat::Error::NotFound)) => Err(Error::Fat(fat::Error::NoSpace)),
            as_is => as_is,
        },
        opened => opened,
    }
}
