//! Keeps `SYSTEM/TABLE.BIN` on a drive whose raw blocks a PC writes. `TableGuard::check` sees each
//! block that differs from the flash, before it is written, and lets it pass or refuses it. It
//! never changes the block and repairs nothing: the caller stops every later write of the PC after
//! the first refusal, so one refused block never meets a later one.
//!
//! Refused: the file's data block; the partition table in block 0 and the geometry and signature in
//! the boot sector; a FAT block that frees the file or `SYSTEM`, ends the file's chain or leads a
//! chain to either; the root block and the first cluster of `SYSTEM` when the entry they hold of
//! `SYSTEM` or of the file changes in name, kind or cluster and size. A delete, a rename, a move,
//! a copy over the file and a format all change one of these. Verdicts depend on the block and on
//! bytes of the flash that these rules keep, so the order of the writes does not matter.
//!
//! Not guarded: the second entry a move of the file into another directory leaves on the same
//! cluster, and the FAT is taken as one block per copy (the drive's format).
use crate::{Disk, Error, Sector, Volume, ATTR_DIR, ATTR_VOLUME, ENTRY, FAT12_EOC_MIN, SECTOR};

/// The size of a complete TABLE.BIN; a file of another size is not protected.
pub const TABLE_BYTES: u32 = 2156;

/// What to do with a block of the PC that differs from the flash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Write the block as it came.
    Pass,
    /// Do not write the block.
    Refused,
}

/// The places of `SYSTEM/TABLE.BIN` on the mounted volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableGuard {
    volume: Volume,
    /// Drive address of the `SYSTEM` entry in the root.
    dir_entry: u32,
    /// Drive address of the TABLE.BIN entry in `SYSTEM`.
    file_entry: u32,
    dir_cluster: u16,
    file_cluster: u16,
}

impl TableGuard {
    /// Looks the file up. A guard is stale once the app itself creates the file or formats the
    /// drive. None = nothing is protected: no volume, no file of `TABLE_BYTES`, its entry not in
    /// the first cluster of `SYSTEM`, or no chain for `SYSTEM` (every FAT block of the PC would be
    /// refused then).
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn find<D: Disk>(disk: &mut D) -> Option<TableGuard> {
        let volume = Volume::mount(disk).ok()?;
        let dir = volume.lookup(disk, "SYSTEM").ok()??;
        let file = volume.lookup(disk, "SYSTEM/TABLE.BIN").ok()??;
        let first = file.at.wrapping_sub(volume.cluster_addr(dir.cluster)) < SECTOR as u32;
        let whole = file.size == TABLE_BYTES && file.cluster >= 2;
        if !first || !whole || volume.fat_next(disk, dir.cluster).ok()? < 2 {
            return None;
        }
        Some(TableGuard { volume, dir_entry: dir.at, file_entry: file.at, dir_cluster: dir.cluster, file_cluster: file.cluster })
    }

    /// Judges `new`, the PC's content for drive block `block`, which differs from the flash, before
    /// it is written. `read` reads the drive's present bytes at an address; false = failed, the
    /// block is refused then.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn check(&self, block: u32, new: &Sector, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) -> Verdict {
        let v = &self.volume;
        let addr = block * SECTOR as u32;
        if addr >= v.fat && addr < v.root {
            return self.check_fat(new);
        }
        // Cluster number of the block; no 16-bit number in front of the first cluster.
        let cluster = (addr.wrapping_sub(v.data) / SECTOR as u32).wrapping_add(2);
        for (at, new) in new.iter().enumerate() {
            let here = addr + at as u32;
            // Place in the entry of `SYSTEM` (root) or of the file (`SYSTEM`) that holds this byte.
            let entry = [self.dir_entry, self.file_entry].iter().map(|e| here.wrapping_sub(*e)).find(|i| *i < ENTRY as u32);
            // The bits of the byte that stay. The file's data: all. Block 0: the partition table.
            // Boot sector: geometry and signature; byte 37 is free, a PC marks a mounted volume
            // there. Entries: name, cluster and size, and the kind (not the other attributes).
            let mask = match entry {
                _ if cluster == self.file_cluster as u32 => 0xFF,
                _ if addr == 0 && (446..512).contains(&at) => 0xFF,
                _ if addr == v.base && ((11..36).contains(&at) || (510..512).contains(&at)) => 0xFF,
                Some(11) => ATTR_DIR | ATTR_VOLUME,
                Some(0..11 | 26..) => 0xFF,
                _ => 0,
            };
            let mut old = [0];
            if mask != 0 && (!read(here, &mut old) || (old[0] ^ new) & mask != 0) {
                return Verdict::Refused;
            }
        }
        Verdict::Pass
    }

    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn check_fat(&self, fat: &Sector) -> Verdict {
        for c in 2..self.volume.clusters as u16 + 2 {
            // Two bytes hold the 12 bits of an entry, from bit 0 or bit 4 on.
            let Some(pair) = fat.get(c as usize * 3 / 2..).and_then(|f| f.first_chunk()) else { break };
            let next = u16::from_le_bytes(*pair) >> (c & 1) * 4 & 0xFFF;
            // The file is one cluster; `SYSTEM` is in use; no chain leads to either.
            if [self.dir_cluster, self.file_cluster].contains(&next)
                || (c == self.dir_cluster && next < 2)
                || (c == self.file_cluster && next < FAT12_EOC_MIN)
            {
                return Verdict::Refused;
            }
        }
        Verdict::Pass
    }
}

/// Path of the file that the firmware's own writes must not change.
const TABLE_PATH: &str = "SYSTEM/TABLE.BIN";

impl Volume {
    /// True = refuse: a change of the chain that starts at `first` (an entry's first cluster) would
    /// touch `SYSTEM/TABLE.BIN`: the chain is the file's own or holds its cluster (a cross-link),
    /// or the drive could not tell. Every changing function of `Volume` calls this before its first
    /// write and returns `Error::Protected`. The entry is identified by that cluster: a file of 0
    /// bytes has none and nothing to keep. A volume without the file (no SYSTEM, the file in another
    /// directory) is not protected; the file is found by name now, whatever the PC did to the drive.
    /// Only an `Unlocked` disk passes.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn locked<D: Disk>(&self, disk: &mut D, first: u16) -> bool {
        if disk.table_open() {
            return false;
        }
        let table = match self.lookup(disk, TABLE_PATH) {
            Ok(Some(t)) => t,
            Ok(None) => return false,
            Err(e) => return !matches!(e, Error::NotADirectory),
        };
        let mut c = first;
        for _ in 0..self.clusters {
            if !self.valid_cluster(c) {
                break;
            }
            if c == table.cluster {
                return true;
            }
            // a failed read counts as the file's cluster: the next round refuses
            c = self.fat_next(disk, c).unwrap_or(table.cluster);
        }
        false
    }
}

/// The one way past the lock: a disk handed to `Volume` through this wrapper may change
/// `SYSTEM/TABLE.BIN`. Only the restore of the factory table uses it; every other caller passes its
/// plain disk, so no other code path reaches the file by accident.
pub struct Unlocked<'a, D: Disk>(&'a mut D);

impl<'a, D: Disk> Unlocked<'a, D> {
    /// The named entry point of the exemption (the restore of TABLE.BIN).
    pub fn for_table_restore(disk: &'a mut D) -> Self {
        Unlocked(disk)
    }
}

impl<D: Disk> Disk for Unlocked<'_, D> {
    type Error = D::Error;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), D::Error> {
        self.0.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), D::Error> {
        self.0.write_sector(addr, data)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, D::Error> {
        self.0.program(addr, data)
    }
    fn table_open(&self) -> bool {
        true
    }
}
