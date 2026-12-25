//! Saved reference waveforms R1 to R4: SYSTEM/NREF.BIN on the user drive = 4 sectors, sector n =
//! slot R(n+1), each one scope_core::refwave record (format there). No A/B copy: a torn slot fails
//! its CRC and reads as empty. Same file rules as NSETUP.BIN (crate doc): created only by
//! `RefStore::open(.., create = true)` at boot before USB starts (zero sectors = every slot
//! empty); afterwards only in-place sector rewrites, re-checked against a host change
//! (Error::Changed -> one remount + lookup, never a create).
use fat::{Disk, Entry, SECTOR, Sector, Volume};
use scope_core::refwave::{self, Info, SLOTS, Stale};

use crate::{DIR, Error, fixed_file};

const FILE: fixed_file::Fixed = fixed_file::Fixed { path: PATH, name: "NREF.BIN" };
pub const PATH: &str = "SYSTEM/NREF.BIN";
const _: () = assert!(refwave::CLUSTER == SECTOR);

/// The open NREF.BIN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefStore {
    vol: Volume,
    entry: Entry,
}

impl RefStore {
    /// Mount the drive and open SYSTEM/NREF.BIN; with `create` (boot, before USB starts only) make SYSTEM and the file
    /// when absent (every sector zeroed = every slot empty). A file of another size or a directory = BadFile (never
    /// written).
    pub fn open<D: Disk>(
        disk: &mut D,
        buf: &mut Sector,
        create: bool,
    ) -> Result<RefStore, Error<D::Error>> {
        let (vol, entry) = fixed_file::open(
            disk,
            buf,
            &FILE,
            (SLOTS * SECTOR) as u32,
            fixed_file::Create::zeros_or_as_is(create),
        )?;
        Ok(RefStore { vol, entry })
    }

    /// Mount again and find the file (the host changed the drive over USB); never creates it.
    /// `write`: a chain that another file shares is BadFile (`fixed_file::refind`).
    fn refind<D: Disk>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        write: bool,
    ) -> Result<(), Error<D::Error>> {
        let len = (SLOTS * SECTOR) as u32;
        self.entry = fixed_file::refind(&mut self.vol, disk, buf, PATH, len, write)?;
        Ok(())
    }

    /// Before the record of `save_slot` is made (`buf` is then its place, so no scratch is left
    /// for the check there): the file is found again when the host changed the drive; a chain
    /// that another file shares = BadFile, nothing written. The chain is checked on every call: the
    /// host can share it by changing the other file's entry only, and `load_slot` stores the
    /// entry of a drive it found changed without that check.
    pub fn settle<D: Disk>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
    ) -> Result<(), Error<D::Error>> {
        match self.vol.check_entry(disk, DIR, &self.entry) {
            Err(fat::Error::Changed) => self.refind(disk, buf, true),
            r => {
                r?;
                match self.vol.owns_chain(disk, buf, &self.entry)? {
                    true => Ok(()),
                    false => Err(Error::BadFile),
                }
            }
        }
    }

    /// Write `record` (an encoded refwave record, refwave::encode) as slot `slot` (0 = R1); a slot
    /// at or past SLOTS is `Error::Invalid` (`load_slot` answers Ok(Err(Stale::Empty)): nothing
    /// there to read): one in-place sector rewrite. After a host change (Err(Changed)) `settle`
    /// finds the file again; the caller calls it before it makes the record.
    pub fn save_slot<D: Disk>(
        &mut self,
        disk: &mut D,
        record: &Sector,
        slot: usize,
    ) -> Result<(), Error<D::Error>> {
        if slot >= SLOTS {
            return Err(Error::Invalid);
        }
        Ok(self.vol.write_block(disk, DIR, &self.entry, slot as u32, record)?)
    }

    /// Read slot `slot` into `buf` and classify it: Ok(info) = a valid record (its words in `buf`, refwave::words),
    /// Err(why) = no record (`Stale`). The file is re-checked first (a host change -> find it again once).
    pub fn load_slot<D: Disk>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        slot: usize,
    ) -> Result<Result<Info, Stale>, Error<D::Error>> {
        if slot >= SLOTS {
            return Ok(Err(Stale::Empty));
        }
        match self.vol.check_entry(disk, DIR, &self.entry) {
            Err(fat::Error::Changed) => self.refind(disk, buf, false)?,
            r => r?,
        }
        self.vol.read(disk, &self.entry, (slot * SECTOR) as u32, buf)?;
        Ok(refwave::classify(buf))
    }
}
