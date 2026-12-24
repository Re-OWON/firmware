//! Keeps `SYSTEM/TABLE.BIN` on a drive whose raw blocks a PC writes. `TableGuard::check` sees each
//! block before it goes to the flash and lets it pass, puts the protected bytes back into it, or
//! refuses it. The file cannot be deleted, replaced, renamed or formatted away.
//!
//! Protected: the file's data block, its directory entry, its FAT entry, the `SYSTEM` entry in the
//! root, the first cluster of `SYSTEM`, and the geometry in the partition table and boot sector.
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
// ends there, and all files written after a removal of `SYSTEM` have no chain. A `SYSTEM` moved
// into another directory comes back, but its ".." entry keeps the number of that directory.
use crate::{Disk, Sector, Volume, ATTR_DIR, ATTR_LFN, ATTR_VOLUME, ENTRY, FAT12_EOC, FAT12_EOC_MIN, FREE, SECTOR};

/// The size of a complete TABLE.BIN; a file of another size is not protected.
pub const TABLE_BYTES: u32 = 2156;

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
    /// refused then, also the one of a repair).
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

    /// Judges `new`, the PC's content for drive block `block`, before it is written. `read` reads
    /// the drive's present bytes at an address; false = failed, the block is refused then.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn check(&self, block: u32, new: &mut Sector, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) -> Verdict {
        let v = &self.volume;
        let addr = block * SECTOR as u32;
        if addr >= v.fat && addr < v.root {
            return self.check_fat(new);
        }
        // Cluster number of the block; no 16-bit number in front of the first cluster.
        let cluster = (addr.wrapping_sub(v.data) / SECTOR as u32).wrapping_add(2);
        for (at, new) in new.iter().enumerate() {
            // Block 0: the partition table, and no jump at the start (it means a volume without a
            // partition table). Boot sector: geometry and signature; byte 37 is free, a PC marks a
            // mounted volume there. The file's data: all.
            let fixed = cluster == self.file_cluster as u32
                || (addr == 0 && (at == 0 || (446..512).contains(&at)))
                || (addr == v.base && ((11..36).contains(&at) || (510..512).contains(&at)));
            let mut old = [0];
            if fixed && (!read(addr + at as u32, &mut old) || old[0] != *new) {
                return Verdict::Refused;
            }
        }
        let system = cluster == self.dir_cluster as u32;
        // The first entry of a directory has the name "." and the directory's own cluster.
        let own = new[..4] == *b".   " && u16::from_le_bytes([new[26], new[27]]) as u32 == cluster;
        if addr >= v.root && addr < v.data {
            self.check_directory(addr, new, self.dir_entry, read)
        } else if own {
            // Address 0 is no entry, and the bytes there are no entry's name.
            self.check_directory(addr, new, if system { self.file_entry } else { 0 }, read)
        } else if system {
            Verdict::Refused
        } else {
            Verdict::Pass
        }
    }

    /// Checks a directory block; `entry_at` = drive address of the directory's protected entry.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn check_directory(&self, addr: u32, new: &mut Sector, entry_at: u32, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) -> Verdict {
        let mut old = [0u8; ENTRY];
        if !read(entry_at, &mut old) {
            return Verdict::Refused;
        }
        let (entries, _) = new.as_chunks_mut::<ENTRY>();
        let mut verdict = Verdict::Pass;
        let mut here = addr;
        // The protected entry took the place of a part of the long name that goes on here.
        let mut cut_name = false;
        for i in 0..entries.len() {
            let e = &mut entries[i];
            // The end of the directory; or no name: the FAT copy of a format with another geometry.
            if e[0] == 0 || e[1..3] == [0xFF; 2] {
                if here <= entry_at {
                    verdict = Verdict::Refused;
                }
                break;
            }
            let same_name = e[..11] == old[..11];
            let own = here == entry_at;
            here += ENTRY as u32;
            // The first part of a long name has bit 6 set, a free entry too.
            cut_name &= e[11] == ATTR_LFN && e[0] & 0x40 == 0;
            let gone = if own {
                cut_name = !same_name || (e[11] ^ old[11]) & (ATTR_DIR | ATTR_VOLUME) != 0 || e[26..] != old[26..];
                cut_name
            } else {
                let cluster = u16::from_le_bytes([e[26], e[27]]);
                let second = same_name || [self.dir_cluster, self.file_cluster].contains(&cluster);
                cut_name || (second && e[11] & ATTR_VOLUME == 0 && e[0] != FREE && e[0] != b'.')
            };
            if !gone {
                continue;
            }
            verdict = Verdict::Repaired;
            // The long name in front belonged to the entry that is gone.
            let mut first = i;
            loop {
                entries[first][0] = FREE;
                if first == 0 || entries[first - 1][11] != ATTR_LFN {
                    break;
                }
                first -= 1;
            }
            if own {
                entries[i] = old;
            }
        }
        verdict
    }

    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn check_fat(&self, fat: &mut Sector) -> Verdict {
        let mut verdict = Verdict::Pass;
        for c in 2..self.volume.clusters as u16 + 2 {
            // Two bytes hold the 12 bits of an entry, from bit 0 or bit 4 on.
            let Some(pair) = fat.get_mut(c as usize * 3 / 2..).and_then(|f| f.first_chunk_mut()) else { break };
            let shift = (c & 1) * 4;
            let bits = u16::from_le_bytes(*pair);
            let next = bits >> shift & 0xFFF;
            // Freed, or freed and used again: no chain leads to the first cluster of a directory.
            if next == self.dir_cluster || (c == self.dir_cluster && next < 2) {
                return Verdict::Refused;
            }
            // The file is one cluster: nothing before it, nothing behind it.
            if next == self.file_cluster || (c == self.file_cluster && next < FAT12_EOC_MIN) {
                *pair = (bits | FAT12_EOC << shift).to_le_bytes();
                verdict = Verdict::Repaired;
            }
        }
        verdict
    }
}
