//! Keeps `SYSTEM/TABLE.BIN` on a drive whose raw blocks a PC writes. `TableGuard::check` sees each
//! block that differs from the flash, before it is written, and lets it pass or refuses it. It
//! never changes the block and repairs nothing: the caller stops every later write of the PC after
//! the first refusal, so one refused block never meets a later one.
//!
//! Refused: the file's data block; the partition table in block 0; a first byte of block 0 that
//! brings or takes a jump (a boot loader installed on the drive may do that: without the jump
//! `mount` takes no boot sector, and a bootloader that reads any jump as a boot sector finds no
//! volume behind it); the geometry and signature in the boot sector; a
//! FAT block that frees the file or `SYSTEM`, ends the file's chain or leads a chain to either; the
//! root block and the first cluster of `SYSTEM` when the entry they hold of `SYSTEM` or of the file
//! changes in name, kind or cluster and size. A delete, a rename, a move, a copy over the file and
//! a format all change one of these. A fault of these kinds that the first FAT of the drive has
//! already passes: refused, it would stop every write of the PC, and nothing would be kept by it.
//! The PC may repair it, and cannot make it again.
//!
//! Refused as well: a FAT block, or a directory block from the start of the root to the entry of
//! `SYSTEM` or from the start of `SYSTEM` to the entry of the file, whose head `recover` would take
//! for a write of our own that was cut (`journal::whole`, the one definition). The next boot would
//! write the image of a journal record there, and a PC can write such a record too; an empty first
//! entry hides the file at once. The bytes compared, and why an ordinary PC never breaks them:
//! - FAT, bytes 0 to 2: the media byte (F0, F8) and the ones behind it are written by a format only.
//!   The top two bits of byte 2 are free: the marks "in use" and "disk errors".
//! - Directory, first entry, byte 0: zero ends the directory, and `SYSTEM` or the file comes behind
//!   it; a delete writes E5. Bytes 1 to 10: a name has no character below the space.
//! - Byte 11: the top two attribute bits are reserved, always 0; `.` is always a directory.
//! - Bytes 20 and 21: the high half of the cluster, 0 on FAT12. In a part of a long name instead
//!   bytes 12, 26 and 27: type and cluster, always 0.
//!
//! A zero as the first byte of any entry in front of the entry of `SYSTEM` (root) or of the file
//! (first cluster of `SYSTEM`) is refused in every block of that range: `lookup` ends at it and the
//! file is hidden, as by an empty first entry. 0xE5 (deleted) stays, a PC writes it on a delete.
//!
//! Verdicts depend on the block and on
//! bytes of the flash that these rules keep, so the order of the writes does not matter.
//!
//! Not guarded: the second entry a move of the file into another directory leaves on the same
//! cluster. Every entry of the FAT lies in the first block of each copy (`Volume::mount`).
use crate::journal::whole;
use crate::{ATTR_DIR, ATTR_VOLUME, Dir, Disk, ENTRY, Entry, Error, FAT12_EOC};
use crate::{FAT12_EOC_MIN, FREE, SECTOR};
use crate::{Sector, Volume, fat12_get, fat12_set, is_boot_sector};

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
    /// the first cluster of `SYSTEM`, a start of the file that is no data cluster of the volume (0,
    /// 1, an end mark or a number past the last cluster: no table is there, and the end mark of
    /// every new file of the PC would look like a link to it), or the file starts at a cluster of
    /// `SYSTEM` (no table is there, and a guard would refuse the PC's repair of the entry). A FAT
    /// that marks `SYSTEM` free is no reason: the PC takes the cluster for a new file then, and
    /// `check` refuses the bytes of that file.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn find<D: Disk>(disk: &mut D) -> Option<TableGuard> {
        let volume = Volume::mount(disk).ok()?;
        let dir = volume.lookup(disk, "SYSTEM").ok()??;
        let file = volume.lookup(disk, "SYSTEM/TABLE.BIN").ok()??;
        let first = file.at.wrapping_sub(volume.cluster_addr(dir.cluster)) < volume.cluster_bytes();
        let whole = file.size == TABLE_BYTES && volume.valid_cluster(file.cluster);
        if !first || !whole || volume.chain_holds(disk, dir.cluster, [file.cluster; 2]) {
            return None;
        }
        Some(TableGuard {
            volume,
            dir_entry: dir.at,
            file_entry: file.at,
            dir_cluster: dir.cluster,
            file_cluster: file.cluster,
        })
    }

    /// Judges `new`, the PC's content for drive block `block`, which differs from the flash, before
    /// it is written. `read` reads the drive's present bytes at an address; false = failed, the
    /// block is refused then.
    #[inline(never)] // its buffers must not lie on the caller's stack
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn check(
        &self,
        block: u32,
        new: &Sector,
        read: &mut dyn FnMut(u32, &mut [u8]) -> bool,
    ) -> Verdict {
        let v = &self.volume;
        let addr = block * SECTOR as u32;
        let is_fat =
            addr >= v.fat && addr < v.root && (addr - v.fat).is_multiple_of(v.fat_stride());
        // Cluster number of the block; no 16-bit number in front of the first cluster.
        let cluster = (addr.wrapping_sub(v.data) / v.cluster_bytes()).wrapping_add(2);
        // The directory blocks that a lookup of the file reads.
        let on_path = (addr >= v.root && addr <= self.dir_entry)
            || (cluster == u32::from(self.dir_cluster) && addr <= self.file_entry);
        if (is_fat || on_path) && !new.first_chunk().is_some_and(|head| whole(is_fat, head))
            || addr == 0 && is_boot_sector(new[0]) != (v.base == 0)
        {
            return Verdict::Refused;
        }
        if is_fat {
            return self.check_fat(new, read);
        }
        // Entries in front of the one `lookup` looks for: none may end the directory.
        let before = if cluster == u32::from(self.dir_cluster) {
            self.file_entry
        } else if addr >= v.root {
            self.dir_entry
        } else {
            0
        };
        for (at, new) in new.iter().enumerate() {
            let here = addr + at as u32;
            if *new == 0 && here.is_multiple_of(ENTRY as u32) && here < before {
                return Verdict::Refused;
            }
            // Place in the entry of `SYSTEM` (root) or of the file (`SYSTEM`) that holds this byte.
            let entry = [self.dir_entry, self.file_entry]
                .iter()
                .map(|e| here.wrapping_sub(*e))
                .find(|i| *i < ENTRY as u32);
            // The bits of the byte that stay. The file's data: all. Block 0: the partition table.
            // Boot sector: geometry and signature; byte 37 is free, a PC marks a mounted volume
            // there. Entries: name, cluster and size, and the kind (not the other attributes).
            let mask = match entry {
                _ if cluster == u32::from(self.file_cluster) => 0xFF,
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
    fn check_fat(&self, fat: &Sector, read: &mut dyn FnMut(u32, &mut [u8]) -> bool) -> Verdict {
        for c in 2..self.volume.clusters as u16 + 2 {
            // Two bytes hold the 12 bits of an entry, from bit 0 or bit 4 on.
            let link = |pair| u16::from_le_bytes(pair) >> ((c & 1) * 4) & 0xFFF;
            let at = c as usize * 3 / 2;
            let Some(pair) = fat.get(at..).and_then(|f| f.first_chunk()) else { break };
            let next = link(*pair);
            // The file is one cluster; `SYSTEM` is in use; no chain leads to either.
            if [self.dir_cluster, self.file_cluster].contains(&next)
                || (c == self.dir_cluster && next < 2)
                || (c == self.file_cluster && next < FAT12_EOC_MIN)
            {
                // Refused unless the drive's first FAT, the one a lookup reads, has it already.
                let mut old = [0; 2];
                if !read(self.volume.fat + at as u32, &mut old) || link(old) != next {
                    return Verdict::Refused;
                }
            }
        }
        Verdict::Pass
    }
}

/// Path of the file that the firmware's own writes must not change.
const TABLE_PATH: &str = "SYSTEM/TABLE.BIN";

/// Marks of `Volume::owns_chain` in its copy of the FAT: nothing known of the cluster.
const UNSEEN: u16 = 0;
/// A cluster of the chain in question.
const HELD: u16 = 1;
/// The first cluster of a folder that is to be searched.
const FOLDER: u16 = 2;
/// The first cluster of a folder that was searched.
const SEARCHED: u16 = 3;

impl Volume {
    /// The cluster of `SYSTEM/TABLE.BIN` and the last one of the directory `SYSTEM` (0 = none). A
    /// chain that runs into the directory at any cluster holds the last one too.
    #[inline(never)] // one copy for its callers
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn kept_clusters<D: Disk>(&self, disk: &mut D) -> Result<[u16; 2], Error<D::Error>> {
        let Some(dir) = self.lookup(disk, "SYSTEM")?.filter(Entry::is_dir) else {
            return Ok([0, 0]);
        };
        let table = self.lookup(disk, TABLE_PATH)?.map_or(0, |t| t.cluster);
        let mut last = dir.cluster;
        // The count ends a circle: every cluster of it was `last` once, any of them will do.
        for _ in 0..self.clusters {
            let next = if self.valid_cluster(last) { self.fat_next(disk, last)? } else { 0 };
            if !self.valid_cluster(next) {
                break;
            }
            last = next;
        }
        Ok([table, last])
    }

    /// Reads the FAT for a search of free clusters. Neither the cluster of `SYSTEM/TABLE.BIN` nor a
    /// cluster of the directory `SYSTEM` is ever one: a new file there would overwrite the table or
    /// hide it. If the FAT has it free (a PC wrote the directory and was unplugged before the FAT),
    /// `fat` holds an end mark there. The FAT write of `alloc` thus gives the cluster back.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn read_fat_in_use<D: Disk>(
        &self,
        disk: &mut D,
        fat: &mut Sector,
    ) -> Result<(), Error<D::Error>> {
        let kept = self.kept_clusters(disk)?;
        disk.read(self.fat, fat)?;
        for c in kept {
            if self.valid_cluster(c) && fat12_get(fat, c) == 0 {
                fat12_set(fat, c, FAT12_EOC);
            }
        }
        Ok(())
    }

    /// Gives `SYSTEM/TABLE.BIN` a chain of its own if its chain is broken (another number of clusters
    /// than its size needs, no end mark) or shared (a link of another chain leads into it, or it
    /// holds a cluster of the directory `SYSTEM`): a new cluster with a copy of its first block (no
    /// such block: any bytes), then the entry leads there. The old chain stays as it is: nobody can
    /// tell which of its clusters are another file's. A sound chain, or no file = no write. False =
    /// refused or failed: the entry is as before. `owns_chain` tells what counts as sharing.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn own_table_chain<D: Disk>(&self, disk: &mut D, buf: &mut Sector) -> bool {
        let e = match self.lookup(disk, TABLE_PATH) {
            Ok(Some(e)) if !e.is_dir() => e,
            other => return other.is_ok(),
        };
        if !disk.table_open() {
            return false;
        }
        let Ok(len) = self.chain_len(disk, &e) else { return false };
        let Ok(own) = self.owns_chain(disk, buf, &e) else { return false };
        if own && len == Some(self.clusters_for(e.size)) {
            return true;
        }
        let Ok(cluster) = self.alloc(disk, buf, 1) else { return false };
        let old = self.valid_cluster(e.cluster).then(|| self.cluster_addr(e.cluster));
        old.is_none_or(|at| disk.read(at, buf).is_ok())
            && disk.write_sector(self.cluster_addr(cluster), buf).is_ok()
            && self.put_entry(disk, buf, &Entry { cluster, ..e }).is_ok()
    }

    /// True = every cluster that the chain of `file` reaches belongs to `file` alone: no link of
    /// another chain leads to one, and no other file or folder of the drive starts at one. The
    /// chain itself may be broken or run in a circle. A deleted entry, a part of a long name and
    /// what stands behind the end of a folder count as nothing. Err = a read failed, nobody can
    /// tell. `buf` is used up.
    #[inline(never)] // one copy for its callers
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn owns_chain<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        file: &Entry,
    ) -> Result<bool, Error<D::Error>> {
        disk.read(self.fat, buf)?;
        let clusters = 2..self.clusters as u16 + 2;
        // In `buf` a mark takes the place of each link. No sound link has the value of `HELD`; one
        // of a damaged FAT must not look like the mark.
        for c in clusters.clone() {
            if fat12_get(buf, c) == HELD {
                fat12_set(buf, c, UNSEEN);
            }
        }
        // A circle ends at the first mark.
        let mut c = file.cluster;
        while self.valid_cluster(c) {
            let next = fat12_get(buf, c);
            fat12_set(buf, c, HELD);
            c = next;
        }
        for c in clusters.clone() {
            let next = fat12_get(buf, c);
            if self.valid_cluster(next) && fat12_get(buf, next) == HELD {
                return Ok(false);
            }
            if next != HELD {
                fat12_set(buf, c, UNSEEN);
            }
        }
        // Each folder once, from a list in the marks: the depth of the folders costs no stack.
        let mut dir = Dir::Root;
        loop {
            if self.starts_in_held(disk, buf, dir, file.at)? {
                return Ok(false);
            }
            let Some(c) = clusters.clone().find(|&c| fat12_get(buf, c) == FOLDER) else {
                return Ok(true);
            };
            fat12_set(buf, c, SEARCHED);
            dir = Dir::Cluster(c);
        }
    }

    /// True = an entry of `dir`, other than the one at `but`, starts at a cluster marked `HELD` in
    /// `marks`. The folders of `dir` that have no mark yet get `FOLDER`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn starts_in_held<D: Disk>(
        &self,
        disk: &mut D,
        marks: &mut Sector,
        dir: Dir,
        but: u32,
    ) -> Result<bool, Error<D::Error>> {
        let found = self.walk_dir(disk, dir, |disk, at| {
            let mut raw = [0; ENTRY];
            disk.read(at, &mut raw)?;
            if raw[0] == 0 {
                return Ok(Some(false)); // the end of the folder
            }
            let e = Entry::parse(at, &raw);
            // the volume bit is set in every part of a long name too
            let live = raw[0] != FREE && e.attr & ATTR_VOLUME == 0 && self.valid_cluster(e.cluster);
            if !live || at == but {
                return Ok(None);
            }
            let mark = fat12_get(marks, e.cluster);
            if mark == UNSEEN && e.is_dir() {
                fat12_set(marks, e.cluster, FOLDER);
            }
            Ok((mark == HELD).then_some(true))
        })?;
        Ok(found == Some(true))
    }

    /// True = refuse: a change of the chain that starts at `first` (an entry's first cluster) would
    /// touch `SYSTEM/TABLE.BIN` or the directory `SYSTEM`: the chain is the file's own or holds a
    /// cluster of either (a cross-link), or the drive could not tell. Every function of `Volume`
    /// that changes a file or its chain calls this before its first write and returns
    /// `Error::Protected`; a new chain (`alloc`) never gets one of the clusters
    /// (`read_fat_in_use`). The entry is identified by its first cluster: a file of 0 bytes has
    /// none and nothing to keep. A volume without the file (or with it in another directory) keeps
    /// the directory only, one without `SYSTEM` nothing; both are found by name now, whatever the
    /// PC did to the drive. Only a disk that answers `table_open` with true passes.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn locked<D: Disk>(&self, disk: &mut D, first: u16) -> bool {
        if disk.table_open() {
            return false;
        }
        let Ok(kept) = self.kept_clusters(disk) else { return true };
        self.chain_holds(disk, first, kept)
    }

    /// True = the chain that starts at `first` holds one of `wanted`, or the drive could not tell.
    #[inline(never)] // one copy for its callers
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn chain_holds<D: Disk>(&self, disk: &mut D, first: u16, wanted: [u16; 2]) -> bool {
        let mut c = first;
        for _ in 0..self.clusters {
            if !self.valid_cluster(c) {
                break;
            }
            if wanted.contains(&c) {
                return true;
            }
            let Ok(next) = self.fat_next(disk, c) else { return true };
            c = next;
        }
        false
    }
}
