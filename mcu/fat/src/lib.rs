//! Minimal FAT12 file layer for the SPI0 user drive `1:` (the 8 MB serial flash the scope exports
//! as a USB disk); `no_std`, no allocation. Main types: `Volume` (mount, lookup, read, create,
//! replace, remove, in-place block rewrite), `Disk` (the sector read/write trait; the fw
//! implements it on the SPI0 flash as `Drive` in fw/src/drive.rs), `Entry`. Users: crate `settings`
//! and the fw screenshot / CSV export (the `files` crate). Host tests (cwd `mcu/`): `cargo test -p
//! fat --target x86_64-unknown-linux-gnu` (need `mkfs.fat` / `fsck.fat` from dosfstools and `mcopy`
//! from mtools). Geometry, scope and power-loss notes: below the attributes.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

// Geometry of the device's drive, kept as the original firmware formats it so a host sees the same
// volume (4096-byte sectors, read from SPI0 flash dumps): MBR, partition 0 at LBA 63 (0x3F000, LBA
// unit = 4096 B), 1985 sectors to the end of the 8 MB chip; BPB 4096 B/sector, 1 sector/cluster, 1
// reserved sector, 1 FAT of 1 sector, 512 root entries (4 sectors), 1979 data clusters, media 0xF8.
// A host may reformat the drive without an MBR (superfloppy), so a boot sector at address 0 is
// accepted too, and with more sectors per cluster (mkfs.fat's default for this drive: 4).
//
// Scope (what the app needs: settings file, screenshots, CSV export): 8.3 names only (long-name
// entries are skipped, never written), path lookup, read, create a file of N contiguous clusters,
// mkdir (one cluster), in-place rewrite of one cluster of an existing file after a re-check (same
// volume, path -> same entry, exact chain; the host may have changed the drive over USB mass
// storage meanwhile). Directories are never extended.
// Supported volumes: 4096-byte sectors, any sectors per cluster (a power of two), FAT12 with every
// entry in the first FAT sector (<= 2728 clusters, covers the whole 8 MB chip); anything else =
// Error::Unsupported (no write ever touches an unsupported volume).
// Callers read and write files in blocks of one sector, whatever the cluster size: the `index` of
// `write_block_at` and `write_block`, the counts of `create`, `create_log` and `largest_free_run`
// are such blocks.
//
// Write order for power loss: FAT chain first, then cluster contents (mkdir), then the directory
// entry: a cut between two sector writes leaves at worst lost clusters (fsck fixes), never an entry
// pointing at free clusters.
//
// A cut inside a sector write (erase 4 KB, then program: the old content is gone first):
// - FAT or directory sector on the device's layout (partition table, one partition at sector 63):
//   written through the journal (journal.rs), `recover` ends the write at the next boot. The cost
//   of a cut stays the one above.
// - FAT or directory sector on any other layout (a superfloppy has no unused sectors, a second
//   partition or another start may use them): no journal. A cut in the FAT write can lose every
//   file longer than one cluster and all free space, a cut in a directory write the 128 entries of
//   that sector.
// - Data cluster (`write_block_at`, `write_block`, `append`): no journal, that cluster of that file
//   is lost (crate `settings` keeps two).
// - Sectors the PC writes over USB mass storage: no journal, as on any USB stick.
// `recover` ends the interrupted write only on a sector that is still broken. If the PC wrote the
// sector since, or for a directory the FAT (over USB, in the app or in the bootloader's rescue
// mode), or if the write had not begun, the drive stays as it is: at worst lost clusters, or a
// broken directory sector the PC left broken. The same holds after a write the flash chip itself
// refused. How the sector tells, and the cases it cannot: journal.rs.
//
// Data log (`create_log` / `append` / `shrink_file`, user files crate `log`): the file is created
// full length over a contiguous chain, rows go in by in-place cluster rewrites only, and the stop
// writes the entry (size) before the FAT (tail freed): a cut at any step leaves at worst a
// full-length file or a chain longer than its entry.

/// The app's one CRC-32. Its source file and not the crate: a dependency would reorder the bootloader image, which links
/// this crate too (the image on the instruments must stay reproducible byte for byte).
#[path = "../../scope-core/src/crc.rs"]
mod crc;
mod journal;
mod table_guard;
mod write;
pub use journal::recover;
pub use table_guard::{TABLE_BYTES, TableGuard, Verdict};

/// Bytes of a drive sector, the one unit callers read and write a file in (its "blocks"). A cluster
/// is `Volume::cluster_sectors` of them and matters to the chain only.
pub const SECTOR: usize = 4096;
pub type Sector = [u8; SECTOR];

const ENTRY: usize = 32;
const ATTR_DIR: u8 = 0x10;
/// Attribute of a created file.
const ATTR_ARCHIVE: u8 = 0x20;
/// Directory, volume, system, hidden and read-only: the bits that make an entry not a plain file.
const ATTR_NOT_PLAIN: u8 = 0x1F;
const ATTR_VOLUME: u8 = 0x08;
const ATTR_LFN: u8 = 0x0F;
const FREE: u8 = 0xE5;
const FAT12_EOC: u16 = 0xFFF;
const FAT12_MAX_CLUSTERS: u32 = 4084;
/// FAT12 values from here up = end of chain.
const FAT12_EOC_MIN: u16 = 0xFF8;
/// FAT spec: a directory holds at most 65536 entries; a longer chain is cyclic or corrupt (every directory walk is
/// bounded, a self-linked directory cluster must not hang the boot).
const DIR_MAX_ENTRIES: u32 = 65536;
/// Fixed time stamp of created entries (no RTC): 1980-01-01 00:00.
const FAT_DATE: u16 = 0x0021;

/// Byte-addressed drive (SPI NOR flash address = drive address).
pub trait Disk {
    type Error;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), Self::Error>;
    /// Replace one whole sector (`addr` sector-aligned): erase + program on NOR flash.
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), Self::Error>;
    /// Program `data` (inside one 256-byte page) without an erase: bits only go from 1 to 0. Ok(false) = this disk has no
    /// such write (the default), so its volumes get no journal; empty `data` only asks.
    fn program(&mut self, _addr: u32, _data: &[u8]) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// True only while the restore of `SYSTEM/TABLE.BIN` runs: the changing functions of `Volume` may then change that file.
    fn table_open(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    Disk(E),
    NoVolume,
    Unsupported,
    NotFound,
    NotADirectory,
    BadName,
    /// The name is taken (create, mkdir) or a plain file of another length is there (`open_len`).
    Exists,
    /// The entry is a directory, read-only, hidden, system or volume entry: never removed
    /// or replaced.
    NotAPlainFile,
    NoDirSpace,
    NoSpace,
    /// The entry or its chain changed since it was looked up (host write over USB): nothing written.
    Changed,
    OutOfRange,
    /// The call would change `SYSTEM/TABLE.BIN` or the directory `SYSTEM` through a chain that holds
    /// a cluster of either: nothing written.
    Protected,
}

impl<E> From<E> for Error<E> {
    fn from(e: E) -> Self {
        Error::Disk(e)
    }
}

/// A mounted volume (absolute drive addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub base: u32,
    pub fat: u32,
    pub fats: u16,
    /// Sectors per cluster: a power of two. A u16 as `fats`, so a `Volume` stays 28 bytes (the size of the app's data log is bounded).
    pub cluster_sectors: u16,
    pub root: u32,
    pub root_entries: u32,
    pub data: u32,
    pub clusters: u32,
}

/// Where a sequential read of one file stands: the cluster `cluster` is number `index` of the chain starting at
/// `first` (`first` 0 = nowhere). A `Cursor` is a local of one read loop of a file that nothing writes meanwhile
/// (read-only drive in the bootloader, a loop of reads in the app); it holds no more than a FAT position, so a
/// loop that writes or a later pass makes a new one (`Cursor::default()`). A jump back or another file starts over.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Cursor {
    first: u16,
    index: u32,
    cluster: u16,
}

/// A directory: the fixed root area or a cluster chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Root,
    Cluster(u16),
}

/// A directory entry (8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Drive address of the 32-byte entry.
    pub at: u32,
    pub name: [u8; 11],
    pub attr: u8,
    pub cluster: u16,
    pub size: u32,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIR != 0
    }
    /// A file the app may rewrite or remove: none of the `ATTR_NOT_PLAIN` bits.
    pub fn is_plain(&self) -> bool {
        self.attr & ATTR_NOT_PLAIN == 0
    }
    fn parse(at: u32, e: &[u8]) -> Entry {
        let mut name = [0; 11];
        name.copy_from_slice(&e[..11]);
        Entry {
            at,
            name,
            attr: e[11],
            cluster: u16::from_le_bytes([e[26], e[27]]),
            size: u32::from_le_bytes([e[28], e[29], e[30], e[31]]),
        }
    }
    fn encode(&self) -> [u8; ENTRY] {
        let mut e = [0u8; ENTRY];
        e[..11].copy_from_slice(&self.name);
        e[11] = self.attr;
        e[16..18].copy_from_slice(&FAT_DATE.to_le_bytes()); // creation date
        e[18..20].copy_from_slice(&FAT_DATE.to_le_bytes()); // last access date
        e[24..26].copy_from_slice(&FAT_DATE.to_le_bytes()); // write date
        e[26..28].copy_from_slice(&self.cluster.to_le_bytes());
        e[28..32].copy_from_slice(&self.size.to_le_bytes());
        e
    }
}

/// "NAME.EXT" -> the 11-byte space-padded upper-case 8.3 form; None for anything that is not a plain 8.3 name.
pub fn name83(s: &str) -> Option<[u8; 11]> {
    let (base, ext) = match s.split_once('.') {
        Some((b, e)) => (b, e),
        None => (s, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || ext.contains('.') {
        return None;
    }
    let ok = |c: u8| c.is_ascii_alphanumeric() || b"!#$%&'()-@^_`{}~".contains(&c);
    let mut n = [b' '; 11];
    for (i, c) in base.bytes().enumerate() {
        if !ok(c) {
            return None;
        }
        n[i] = c.to_ascii_uppercase();
    }
    for (i, c) in ext.bytes().enumerate() {
        if !ok(c) {
            return None;
        }
        n[8 + i] = c.to_ascii_uppercase();
    }
    Some(n)
}

fn le16(b: &[u8], o: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[o], b[o + 1]]))
}

/// FAT12 entry `c` of a FAT sector image.
fn fat12_get(fat: &[u8], c: u16) -> u16 {
    let o = c as usize * 3 / 2;
    let v = u16::from_le_bytes([fat[o], fat[o + 1]]);
    if c & 1 == 1 { v >> 4 } else { v & 0xFFF }
}

fn fat12_set(fat: &mut [u8], c: u16, value: u16) {
    let o = c as usize * 3 / 2;
    if c & 1 == 1 {
        fat[o] = (fat[o] & 0x0F) | ((value << 4) as u8);
        fat[o + 1] = (value >> 4) as u8;
    } else {
        fat[o] = value as u8;
        fat[o + 1] = (fat[o + 1] & 0xF0) | ((value >> 8) as u8 & 0x0F);
    }
}

/// Block 0 of the drive with the first byte `first` may be the boot sector of a volume without a
/// partition table: it starts with a jump. The boot code in front of a partition table may too.
fn is_boot_sector(first: u8) -> bool {
    matches!(first, 0xEB | 0xE9)
}

impl Volume {
    /// Find the volume: a boot sector at address 0, else partition 0 of the table there. A block 0
    /// that starts with a jump and has no usable geometry is a partition table behind boot code
    /// (GRUB); without a volume in partition 0 the error is the one of the boot sector.
    pub fn mount<D: Disk>(disk: &mut D) -> Result<Volume, Error<D::Error>> {
        let mut s0 = [0u8; 512];
        disk.read(0, &mut s0)?;
        if s0[510..512] != [0x55, 0xAA] {
            return Err(Error::NoVolume);
        }
        let whole =
            if is_boot_sector(s0[0]) { Volume::from_bpb(&s0, 0) } else { Err(Error::NoVolume) };
        let p = &s0[446..462];
        let lba = u32::from_le_bytes([p[8], p[9], p[10], p[11]]);
        if whole.is_ok() || p[4] == 0 || lba == 0 {
            return whole;
        }
        // A host-written partition start past 4 GB = no volume, never a wrapped address.
        let Some(base) = lba.checked_mul(SECTOR as u32) else { return whole };
        // One 512-byte buffer for both reads (fw stack guard: no frame > 1 KB).
        disk.read(base, &mut s0)?;
        if s0[510..512] != [0x55, 0xAA] {
            return whole;
        }
        Volume::from_bpb(&s0, base)
    }

    fn from_bpb<E>(b: &[u8], base: u32) -> Result<Volume, Error<E>> {
        let bps = le16(b, 11);
        let spc = u32::from(b[13]);
        let reserved = le16(b, 14);
        let fats = u32::from(b[16]);
        let root_entries = le16(b, 17);
        let total = match le16(b, 19) {
            0 => u32::from_le_bytes([b[32], b[33], b[34], b[35]]),
            t => t,
        };
        let fat_sectors = le16(b, 22);
        if bps != SECTOR as u32
            || !spc.is_power_of_two()
            || reserved == 0
            || fats == 0
            || fat_sectors == 0
        {
            return Err(Error::Unsupported);
        }
        let root_sectors = (root_entries * ENTRY as u32).div_ceil(SECTOR as u32);
        let meta = reserved + fats * fat_sectors + root_sectors;
        if root_entries == 0 || total <= meta {
            return Err(Error::Unsupported);
        }
        let clusters = (total - meta) / spc;
        // FAT12 only, and every entry inside the first FAT sector (1.5 B per entry, clusters 0..clusters+1).
        if clusters == 0
            || clusters > FAT12_MAX_CLUSTERS
            || (clusters + 2) * 3 / 2 + 1 > SECTOR as u32
        {
            return Err(Error::Unsupported);
        }
        // Checked layout math (host-written BPB), the last data cluster's end included.
        let s = SECTOR as u32;
        let at = |start: u32, sectors: u32| {
            sectors.checked_mul(s).and_then(|n| start.checked_add(n)).ok_or(Error::NoVolume)
        };
        let fat = at(base, reserved)?;
        let root = at(fat, fats * fat_sectors)?;
        let data = at(root, root_sectors)?;
        at(data, clusters * spc)?;
        Ok(Volume {
            base,
            fat,
            fats: fats as u16,
            cluster_sectors: spc as u16,
            root,
            root_entries,
            data,
            clusters,
        })
    }

    pub(crate) fn cluster_bytes(&self) -> u32 {
        u32::from(self.cluster_sectors) * SECTOR as u32
    }

    fn cluster_addr(&self, c: u16) -> u32 {
        self.data + (u32::from(c) - 2) * self.cluster_bytes()
    }

    /// The clusters a file of `len` bytes takes.
    fn clusters_for(&self, len: u32) -> u32 {
        len.div_ceil(self.cluster_bytes())
    }

    fn valid_cluster(&self, c: u16) -> bool {
        c >= 2 && u32::from(c) < self.clusters + 2
    }

    fn fat_next<D: Disk>(&self, disk: &mut D, c: u16) -> Result<u16, Error<D::Error>> {
        let mut b = [0u8; 2];
        disk.read(self.fat + u32::from(c) * 3 / 2, &mut b)?;
        let v = u16::from_le_bytes(b);
        Ok(if c & 1 == 1 { v >> 4 } else { v & 0xFFF })
    }

    /// Call `f` with the drive address of each entry slot of `dir` in order, until it returns Some; None past the end
    /// (root area end, end of chain, broken chain, a cycle, DIR_MAX_ENTRIES slots). One FAT read per directory
    /// cluster; a cyclic chain is detected within twice its length (Brent: compare with a mark moved at powers of 2).
    fn walk_dir<D: Disk, R>(
        &self,
        disk: &mut D,
        dir: Dir,
        mut f: impl FnMut(&mut D, u32) -> Result<Option<R>, Error<D::Error>>,
    ) -> Result<Option<R>, Error<D::Error>> {
        let per = self.cluster_bytes() / ENTRY as u32;
        let mut c = match dir {
            Dir::Root => 0,
            Dir::Cluster(first) => first,
        };
        let (mut mark, mut hops, mut power) = (c, 0u32, 1u32);
        for i in 0..DIR_MAX_ENTRIES {
            let at = match dir {
                Dir::Root if i < self.root_entries => self.root + i * ENTRY as u32,
                Dir::Root => return Ok(None),
                Dir::Cluster(_) => {
                    if i > 0 && i % per == 0 {
                        c = self.fat_next(disk, c)?;
                        if c == mark {
                            return Ok(None); // cycle: every slot of it was visited
                        }
                        hops += 1;
                        if hops == power {
                            (mark, hops, power) = (c, 0, power * 2);
                        }
                    }
                    if !self.valid_cluster(c) {
                        return Ok(None);
                    }
                    self.cluster_addr(c) + (i % per) * ENTRY as u32
                }
            };
            if let Some(r) = f(disk, at)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Look `name` (11-byte 8.3 form) up in `dir`.
    pub fn find_in<D: Disk>(
        &self,
        disk: &mut D,
        dir: Dir,
        name: &[u8; 11],
    ) -> Result<Option<Entry>, Error<D::Error>> {
        // Inner Some(None) = the 0x00 end marker: stop, not found.
        let found = self.walk_dir(disk, dir, |disk, at| {
            let mut e = [0u8; ENTRY];
            disk.read(at, &mut e)?;
            Ok(if e[0] == 0 {
                Some(None)
            } else if e[0] != FREE
                && e[11] != ATTR_LFN
                && e[11] & ATTR_VOLUME == 0
                && &e[..11] == name
            {
                Some(Some(Entry::parse(at, &e)))
            } else {
                None
            })
        })?;
        Ok(found.flatten())
    }

    /// Resolve a '/'-separated 8.3 path from the root. None = the root itself ("") or a missing component (a missing
    /// file is not an error: the caller creates it or reports it).
    pub fn lookup<D: Disk>(
        &self,
        disk: &mut D,
        path: &str,
    ) -> Result<Option<Entry>, Error<D::Error>> {
        let mut dir = Dir::Root;
        let mut last = None;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if let Some(e) = last {
                let e: Entry = e;
                if !e.is_dir() {
                    return Err(Error::NotADirectory);
                }
                dir = Dir::Cluster(e.cluster);
            }
            let n = name83(part).ok_or(Error::BadName)?;
            let Some(e) = self.find_in(disk, dir, &n)? else { return Ok(None) };
            last = Some(e);
        }
        Ok(last)
    }

    /// The directory at `path` ("" or "/" = root).
    pub fn dir<D: Disk>(&self, disk: &mut D, path: &str) -> Result<Dir, Error<D::Error>> {
        match self.lookup(disk, path)? {
            None if path.split('/').all(str::is_empty) => Ok(Dir::Root),
            None => Err(Error::NotFound),
            Some(e) if e.is_dir() => Ok(Dir::Cluster(e.cluster)),
            Some(_) => Err(Error::NotADirectory),
        }
    }

    /// Drive address of byte `offset` of the chain starting at `first` (walks the FAT from `cur` when it is the same
    /// chain at or before the target, else from `first`; Changed on a short/broken chain).
    fn chain_addr<D: Disk>(
        &self,
        disk: &mut D,
        first: u16,
        offset: u32,
        cur: &mut Cursor,
    ) -> Result<u32, Error<D::Error>> {
        let want = offset / self.cluster_bytes();
        let (mut c, mut left) = if cur.first == first && cur.index <= want {
            (cur.cluster, want - cur.index)
        } else {
            (first, want)
        };
        loop {
            if !self.valid_cluster(c) {
                return Err(Error::Changed);
            }
            if left == 0 {
                *cur = Cursor { first, index: want, cluster: c };
                return Ok(self.cluster_addr(c) + offset % self.cluster_bytes());
            }
            left -= 1;
            c = self.fat_next(disk, c)?;
        }
    }

    /// Read up to buf.len() bytes of file `e` from `offset`; returns the count (0 at/after the end).
    pub fn read<D: Disk>(
        &self,
        disk: &mut D,
        e: &Entry,
        offset: u32,
        buf: &mut [u8],
    ) -> Result<usize, Error<D::Error>> {
        self.read_from(disk, e, offset, buf, &mut Cursor::default())
    }

    /// `read` that continues from `cur` (the chain position the last call left) instead of the first cluster: a
    /// sequential read costs one FAT step per cluster, not per sector.
    pub fn read_from<D: Disk>(
        &self,
        disk: &mut D,
        e: &Entry,
        offset: u32,
        buf: &mut [u8],
        cur: &mut Cursor,
    ) -> Result<usize, Error<D::Error>> {
        let end = e.size.min(offset.saturating_add(buf.len() as u32));
        let mut pos = offset;
        while pos < end {
            let at = self.chain_addr(disk, e.cluster, pos, cur)?;
            let n = (SECTOR as u32 - pos % SECTOR as u32).min(end - pos);
            let dst = &mut buf[(pos - offset) as usize..(pos - offset + n) as usize];
            disk.read(at, dst)?;
            pos += n;
        }
        Ok((end.max(offset) - offset) as usize)
    }
}

/// The "NAME.EXT" text of an 11-byte 8.3 name (`name83` reversed; spaces dropped) in `out`.
pub fn name83_text<'a>(n: &[u8; 11], out: &'a mut [u8; 12]) -> &'a str {
    let mut len = 0;
    for &c in n[..8].iter().filter(|&&c| c != b' ') {
        out[len] = c;
        len += 1;
    }
    if n[8] != b' ' {
        out[len] = b'.';
        len += 1;
        for &c in n[8..].iter().filter(|&&c| c != b' ') {
            out[len] = c;
            len += 1;
        }
    }
    core::str::from_utf8(&out[..len]).unwrap_or("")
}

/// The root file of an export that ended before its last cluster (fw csv_io.rs: record changed, lend deadline, save
/// deadline): after `Volume::replace_len` the entry `entry` is full size over unwritten (stale) clusters, and a
/// replaced file's chain `old` (first cluster, < 2 = none) may still be allocated with no entry. The export keeps it
/// pending and calls `remove` in the first granted lend (retried every pass while the drive is refused), so no
/// partial file and no lost chain stay behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partial {
    pub volume: Volume,
    pub entry: Entry,
    pub old: u16,
}

impl Partial {
    /// Remove root file `name` while it is still this export's entry (same slot, first cluster, size), and free `old`
    /// (only then: `old` is orphaned and allocated only as long as the drive is the one of the export). The host may
    /// have changed the drive since (USB mass storage): a file it put under the name is kept, an already deleted one
    /// is fine, and another volume (a reformat) is not written at all; `old` is freed with the entry only, so a
    /// cluster the host's new files took is never freed. Order as `remove`: the unreferenced old chain first, then the
    /// entry, then its chain (power loss: lost clusters at worst, fsck). A failed free of `old` does not keep the
    /// entry: both are tried, the first error is returned.
    pub fn remove<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        name: &str,
    ) -> Result<(), Error<D::Error>> {
        if Volume::mount(disk)? != self.volume {
            return Ok(());
        }
        let v = &self.volume;
        let n = name83(name).ok_or(Error::BadName)?;
        match v.find_in(disk, Dir::Root, &n)? {
            Some(e)
                if (e.at, e.cluster, e.size)
                    == (self.entry.at, self.entry.cluster, self.entry.size) =>
            {
                let freed = v.free_chain(disk, buf, self.old);
                let removed = v.remove(disk, buf, name);
                freed.and(removed)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_by_entry;
#[cfg(test)]
mod tests_garbage;
#[cfg(test)]
mod tests_garbage_journal;
#[cfg(test)]
mod tests_lock;
#[cfg(test)]
mod tests_powercut;
#[cfg(test)]
mod tests_seqread;
#[cfg(test)]
mod tests_table_guard;

#[cfg(test)]
#[path = "../../testdata/drive.rs"]
mod test_drive;
