//! Keeps `SYSTEM/TABLE.BIN` on a drive whose raw blocks a PC writes. `TableGuard::check` sees each
//! block before it goes to the flash and lets it pass, puts the protected bytes back into it, or
//! refuses it. The file cannot be deleted, replaced, renamed or formatted away.
//!
//! Protected: the file's data block, its directory entry, its FAT entry, the `SYSTEM` entry in the
//! root, the first cluster of `SYSTEM` as a directory of the root, and the geometry in the partition table and boot sector.
//! Invariant: a verdict depends on the block and on protected bytes only, and those never change
//! while the guard is used, so the order of the writes does not matter.

// Repair or refuse: the FAT block holds the chains of all files and a directory block the entries
// of all its files, so refusing one for the protected file alone would damage the others. They are
// refused only when repair would keep nothing of value: a FAT block without the directory, a
// directory block that ends before the protected entry (a format, or the cluster in another use).
//
// A second entry for the protected file or directory (a rename to another slot, a new file of the
// same name, a new file on the cluster the PC took for free) is removed: it would share a cluster,
// or be found first. Only root blocks and first clusters of a directory show that they are
// directories; an entry in a later cluster of a long directory stays, and shares the cluster.
//
// What the PC did with space it took for free is lost: a new file in the slot of a protected entry
// or starting at a protected cluster disappears, one whose chain runs through the file's cluster
// ends there, and all files written after a removal of `SYSTEM` have no chain.
use crate::{
    fat12_get, fat12_set, le16, Dir, Disk, Error, Sector, Volume, ATTR_DIR, ATTR_LFN, ATTR_VOLUME, ENTRY, FAT12_EOC, FAT12_EOC_MIN,
    FREE, SECTOR,
};

/// The size of a complete TABLE.BIN; a file of another size is not protected.
pub const TABLE_BYTES: u32 = 2156;

const DOT: &[u8; 11] = b".          ";

/// What to do with a block of the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Write the block as it came.
    Pass,
    /// Write the block: protected bytes were put back into it.
    Repaired,
    /// Do not write the block; its buffer may be changed.
    Refused,
}

/// Reads the drive's present bytes at an address.
type Reader<'a, E> = &'a mut dyn FnMut(u32, &mut [u8]) -> Result<(), E>;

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
    /// Looks the file up. After a change of its place (a new file, a format) the guard is stale.
    ///
    /// # Errors
    /// `NotFound`: no such file of `TABLE_BYTES`. `Unsupported`: its entry is not in the first
    /// cluster of `SYSTEM`, or a cluster number is wrong. Or the error of the mount or lookup.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn find<D: Disk>(disk: &mut D) -> Result<TableGuard, Error<D::Error>> {
        let volume = Volume::mount(disk)?;
        let dir = volume.find_in(disk, Dir::Root, b"SYSTEM     ")?.filter(|e| e.is_dir()).ok_or(Error::NotFound)?;
        let file = volume.find_in(disk, Dir::Cluster(dir.cluster), b"TABLE   BIN")?;
        let file = file.filter(|e| !e.is_dir() && e.size == TABLE_BYTES).ok_or(Error::NotFound)?;
        let guard = TableGuard {
            volume,
            dir_entry: dir.at,
            file_entry: file.at,
            dir_cluster: dir.cluster,
            file_cluster: file.cluster,
        };
        // A directory without a chain would make every FAT block of the PC a refused one.
        let next = volume.fat_next(disk, dir.cluster)?;
        let first = file.at & !(SECTOR as u32 - 1) == volume.cluster_addr(dir.cluster);
        if !first || !volume.valid_cluster(file.cluster) || !guard.in_chain(next) {
            return Err(Error::Unsupported);
        }
        Ok(guard)
    }

    /// Judges `new`, the PC's content for drive block `block`, before it is written.
    ///
    /// # Errors
    /// Those of `read`; the block must not be written then.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn check<E>(&self, block: u32, new: &mut Sector, read: Reader<'_, E>) -> Result<Verdict, E> {
        let v = &self.volume;
        let addr = block * SECTOR as u32;
        // A jump at the start of block 0 means a volume without a partition table.
        let moved = addr == 0 && (matches!(new[0], 0xEB | 0xE9) != (v.base == 0) || differs(read, addr, new, 446, SECTOR_END)?);
        // Byte 37 of the boot sector is free: a PC marks a mounted volume there.
        let resized = addr == v.base && (differs(read, addr, new, 11, 36)? || differs(read, addr, new, 510, SECTOR_END)?);
        if moved || resized {
            return Ok(Verdict::Refused);
        }
        if addr >= v.fat && addr < v.root {
            return Ok(self.check_fat(new));
        }
        if addr == v.cluster_addr(self.file_cluster) {
            return Ok(if differs(read, addr, new, 0, SECTOR)? { Verdict::Refused } else { Verdict::Pass });
        }
        if addr >= v.root && addr < v.data {
            // No name at the start: the FAT copy of a format with another geometry.
            if new[0] != 0 && new[11] != ATTR_LFN && new[1..11].iter().any(|&c| c < b' ') {
                return Ok(Verdict::Refused);
            }
            return self.check_directory(addr, new, self.dir_entry, read);
        }
        let system = addr == v.cluster_addr(self.dir_cluster);
        // The first entry of a directory names the directory's own cluster.
        let cluster = addr.wrapping_sub(v.data) / SECTOR as u32 + 2;
        let own = new[..11] == *DOT && new[11] & ATTR_DIR != 0 && le16(new, 26) == cluster;
        if !own {
            return Ok(if system { Verdict::Refused } else { Verdict::Pass });
        }
        // The second entry names the parent: 0 = the root, other = the PC moved the directory.
        let away = system && new[ENTRY..ENTRY + 2] == *b".." && le16(new, ENTRY + 26) != 0;
        if away {
            new[ENTRY + 26..ENTRY + 28].fill(0);
        }
        let verdict = self.check_directory(addr, new, if system { self.file_entry } else { 0 }, read)?;
        Ok(if away && verdict == Verdict::Pass { Verdict::Repaired } else { verdict })
    }

    /// The FAT value `next` belongs to an allocated cluster.
    fn in_chain(&self, next: u16) -> bool {
        next >= FAT12_EOC_MIN || self.volume.valid_cluster(next)
    }

    fn check_fat(&self, fat: &mut Sector) -> Verdict {
        if !self.in_chain(fat12_get(fat, self.dir_cluster)) {
            return Verdict::Refused;
        }
        let mut verdict = Verdict::Pass;
        for c in 2..self.volume.clusters as u16 + 2 {
            let next = fat12_get(fat, c);
            // No chain leads to the first cluster of a directory: it was freed and used again.
            if next == self.dir_cluster {
                return Verdict::Refused;
            }
            // The file is one cluster: nothing before it, nothing behind it.
            if next == self.file_cluster || (c == self.file_cluster && next < FAT12_EOC_MIN) {
                fat12_set(fat, c, FAT12_EOC);
                verdict = Verdict::Repaired;
            }
        }
        verdict
    }

    /// Checks a directory block; `entry_at` = drive address of the protected entry of that
    /// directory, 0 = it has none.
    fn check_directory<E>(&self, addr: u32, new: &mut Sector, entry_at: u32, read: Reader<'_, E>) -> Result<Verdict, E> {
        let mut old = [0u8; ENTRY]; // a name of zeros is no entry's name
        if entry_at != 0 {
            read(entry_at, &mut old)?;
        }
        let mut verdict = Verdict::Pass;
        for at in (0..SECTOR).step_by(ENTRY) {
            let here = addr + at as u32;
            let e = &mut new[at..at + ENTRY];
            if e[0] == 0 {
                return Ok(if here <= entry_at { Verdict::Refused } else { verdict });
            }
            let kind = ATTR_DIR | ATTR_VOLUME;
            if here == entry_at {
                if e[..11] == old[..11] && (e[11] ^ old[11]) & kind == 0 && e[26..] == old[26..] {
                    continue;
                }
                e.copy_from_slice(&old);
                // The entry took the place of a part of a long name: the parts behind it go too, up
                // to the first part of another name (or a free slot: both have bit 6 set).
                let mut next = at + ENTRY;
                while next < SECTOR && new[next + 11] == ATTR_LFN && new[next] & 0x40 == 0 && new[next] != 0 {
                    new[next] = FREE;
                    next += ENTRY;
                }
            } else {
                let cluster = le16(e, 26) as u16;
                let second = e[..11] == old[..11] || cluster == self.dir_cluster || cluster == self.file_cluster;
                if !second || matches!(e[0], FREE | b'.') || e[11] & ATTR_VOLUME != 0 {
                    continue;
                }
                e[0] = FREE;
            }
            // The long name in front belonged to the entry that is gone.
            let mut part = at;
            while part >= ENTRY && new[part - ENTRY + 11] == ATTR_LFN {
                part -= ENTRY;
                new[part] = FREE;
            }
            verdict = Verdict::Repaired;
        }
        Ok(verdict)
    }
}

/// The end of the boot signature.
const SECTOR_END: usize = 512;

/// Bytes `from..to` of block `new` are not the ones on the drive at `addr`.
fn differs<E>(read: Reader<'_, E>, addr: u32, new: &Sector, from: usize, to: usize) -> Result<bool, E> {
    let mut old = [0u8; 64];
    for at in (from..to).step_by(old.len()) {
        let part = &new[at..to.min(at + old.len())];
        let old = &mut old[..part.len()];
        read(addr + at as u32, old)?;
        if old != part {
            return Ok(true);
        }
    }
    Ok(false)
}
