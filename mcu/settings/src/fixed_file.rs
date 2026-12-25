//! The fixed-size files under SYSTEM/ (NSETUP.BIN, NREF.BIN, CALIB.BIN, TABLE.BIN): one open
//! (mount, find, create or mend at boot) and one refind (the host changed the drive), shared by
//! `Store`, `nref::RefStore`, `calib::keep` and `table::keep`.

use super::{DIR, Error};
use fat::{Disk, Entry, Sector, Volume};

/// What `open` may write: nothing, or an absent file (made and filled) and a cluster chain that is
/// broken or shared (mended). `fill` is the fill byte of a new file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Create {
    Zeros,
    /// As `Zeros`; a chain that cannot be mended for want of room stays as it is (still readable).
    ZerosOrAsIs,
    No,
    Ones,
}

impl Create {
    pub(crate) fn zeros(create: bool) -> Create {
        if create { Create::Zeros } else { Create::No }
    }

    /// As `zeros`; a full drive leaves the file as it is (`Create::ZerosOrAsIs`).
    pub(crate) fn zeros_or_as_is(create: bool) -> Create {
        if create { Create::ZerosOrAsIs } else { Create::No }
    }

    fn fill(self) -> u8 {
        if self == Create::Ones { 0xFF } else { 0 }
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
/// the sectors that can still be read (`Volume::mend_chain`); without room (`ZerosOrAsIs`) the
/// file stays as it is.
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
        Some(e) => match vol.mend_chain(disk, buf, e) {
            // The data stays readable; a write is refused while the chain is shared (`refind`).
            Err(fat::Error::NoSpace) if create == Create::ZerosOrAsIs => e,
            mended => mended?,
        },
        None if create == Create::No => return Err(Error::Fat(fat::Error::NotFound)),
        None => {
            if vol.lookup(disk, DIR)?.is_none() {
                vol.mkdir(disk, buf, "", DIR)?;
            }
            vol.create_filled(disk, buf, DIR, file.name, len, create.fill())?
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
