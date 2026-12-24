//! Minimal FAT12 file layer for the SPI0 user drive `1:` (the 8 MB serial flash the scope exports
//! as a USB disk); `no_std`, no allocation. Main types: `Volume` (mount, lookup, read, create,
//! replace, remove, in-place cluster rewrite), `Disk` (the sector read/write trait; the fw
//! implements it on the SPI0 flash in fw/src/settings_io.rs), `Entry`. Users: crate `settings` and
//! the fw screenshot / CSV export (the `files` crate). Host tests (cwd `mcu/`): `cargo test -p fat
//! --target x86_64-unknown-linux-gnu` (need `mkfs.fat` / `fsck.fat` from dosfstools and `mcopy`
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
// entry in the first FAT sector (<= 2729 clusters, covers the whole 8 MB chip); anything else =
// Error::Unsupported (no write ever touches an unsupported volume).
// Callers read and write files in blocks of one sector, whatever the cluster size: the `index` of
// `write_cluster`, the counts of `create`, `create_log` and `largest_free_run` are such blocks.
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
// - Data cluster (`write_cluster`, `append`): no journal, that cluster of that file is lost (crate
//   `settings` keeps two).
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
pub use journal::recover;
pub use table_guard::{TABLE_BYTES, TableGuard, Verdict};

pub const SECTOR: usize = 4096;
pub type Sector = [u8; SECTOR];

const ENTRY: usize = 32;
const ATTR_DIR: u8 = 0x10;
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
    Exists,
    NoDirSpace,
    NoSpace,
    /// The entry or its chain changed since it was looked up (host write over USB): nothing written.
    Changed,
    OutOfRange,
    /// The call would change `SYSTEM/TABLE.BIN` (its entry, or a chain that holds its cluster): nothing written.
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

/// Block 0 of the drive with the first byte `first` is a boot sector (it starts with a jump), else
/// it holds a partition table.
fn is_boot_sector(first: u8) -> bool {
    matches!(first, 0xEB | 0xE9)
}

impl Volume {
    /// Find the volume: MBR partition 0, else a boot sector at address 0.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn mount<D: Disk>(disk: &mut D) -> Result<Volume, Error<D::Error>> {
        let mut s0 = [0u8; 512];
        disk.read(0, &mut s0)?;
        if s0[510..512] != [0x55, 0xAA] {
            return Err(Error::NoVolume);
        }
        if is_boot_sector(s0[0]) {
            return Volume::from_bpb(&s0, 0);
        }
        let p = &s0[446..462];
        let lba = u32::from_le_bytes([p[8], p[9], p[10], p[11]]);
        if p[4] == 0 || lba == 0 {
            return Err(Error::NoVolume);
        }
        // A host-written partition start past 4 GB = no volume, never a wrapped address.
        let base = lba.checked_mul(SECTOR as u32).ok_or(Error::NoVolume)?;
        // One 512-byte buffer for both reads (fw stack guard: no frame > 1 KB).
        disk.read(base, &mut s0)?;
        if s0[510..512] != [0x55, 0xAA] {
            return Err(Error::NoVolume);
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

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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

    /// First free slot of `dir` (deleted or end marker).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn free_slot<D: Disk>(&self, disk: &mut D, dir: Dir) -> Result<u32, Error<D::Error>> {
        let at = self.walk_dir(disk, dir, |disk, at| {
            let mut b = [0u8; 1];
            disk.read(at, &mut b)?;
            Ok((b[0] == 0 || b[0] == FREE).then_some(at))
        })?;
        at.ok_or(Error::NoDirSpace)
    }

    /// Allocate `n` contiguous free clusters as one chain (FAT written to every copy, `buf` not kept); returns the first.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn alloc<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        n: u32,
    ) -> Result<u16, Error<D::Error>> {
        if n == 0 {
            return Err(Error::OutOfRange);
        }
        self.read_fat_in_use(disk, buf)?;
        let last = self.clusters + 2;
        let mut first = 2u32;
        while first + n <= last {
            match (first..first + n).find(|&c| fat12_get(buf, c as u16) != 0) {
                Some(used) => first = used + 1,
                None => {
                    for c in first..first + n {
                        let next = if c + 1 == first + n { FAT12_EOC } else { (c + 1) as u16 };
                        fat12_set(buf, c as u16, next);
                    }
                    self.write_meta(disk, self.fat, buf)?;
                    return Ok(first as u16);
                }
            }
        }
        Err(Error::NoSpace)
    }

    /// Write the 32-byte entry `e` at e.at (read-modify-write of its sector).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn put_entry<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        e: &Entry,
    ) -> Result<(), Error<D::Error>> {
        let sector = e.at - (e.at - self.base) % SECTOR as u32;
        disk.read(sector, buf)?;
        let o = (e.at - sector) as usize;
        buf[o..o + ENTRY].copy_from_slice(&e.encode());
        self.write_meta(disk, sector, buf)
    }

    /// Create file `name` of `blocks` x 4096 bytes in contiguous clusters in directory `parent` (the
    /// contents are whatever the clusters held: write every block after this).
    pub fn create<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        blocks: u32,
    ) -> Result<Entry, Error<D::Error>> {
        self.create_len(disk, buf, parent, name, blocks * SECTOR as u32)
    }

    /// As `create`, with the file size `len` bytes (whole clusters; bytes past `len` are not part of the file).
    pub fn create_len<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        let clusters = self.clusters_for(len);
        let dir = self.dir(disk, parent)?;
        let n = name83(name).ok_or(Error::BadName)?;
        if self.find_in(disk, dir, &n)?.is_some() {
            return Err(Error::Exists);
        }
        let at = self.free_slot(disk, dir)?;
        let first = self.alloc(disk, buf, clusters)?;
        let e = Entry { at, name: n, attr: 0x20, cluster: first, size: len };
        self.put_entry(disk, buf, &e)?;
        Ok(e)
    }

    /// Open file `name` in the root for an in-place rewrite of exactly `len` bytes, creating it when missing
    /// (`lookup` answers Ok(None) for a missing name). An existing entry is
    /// reused only as a plain file (no directory, read-only, hidden, system or volume bit) of exactly
    /// `len` bytes; anything else under the name = Exists (never overwritten). Returns (entry, created).
    pub fn open_len<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        name: &str,
        len: u32,
    ) -> Result<(Entry, bool), Error<D::Error>> {
        match self.lookup(disk, name) {
            Ok(Some(e)) if e.attr & 0x1F == 0 && e.size == len => Ok((e, false)),
            Ok(Some(_)) => Err(Error::Exists),
            Ok(None) => self.create_len(disk, buf, "", name, len).map(|e| (e, true)), // missing (an empty name = BadName)
            Err(e) => Err(e),
        }
    }

    /// Delete the file `path` (a new CSV export replaces the old file). Only a plain file (attr &
    /// 0x1F == 0, else Exists). Its entry and the long-name entries right before it are marked
    /// deleted first (directory sector), then its chain is freed (FAT, bounded walk): power loss in
    /// between leaves lost clusters only (fsck), never a cross-link.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn remove<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        path: &str,
    ) -> Result<(), Error<D::Error>> {
        let e = self.lookup(disk, path)?.ok_or(Error::NotFound)?;
        if self.locked(disk, e.cluster) {
            return Err(Error::Protected);
        }
        if e.attr & 0x1F != 0 {
            return Err(Error::Exists);
        }
        // Walk back over this file's long-name entries: the root is one contiguous area, a directory ends at its cluster.
        let mut first = e.at;
        while first > self.root
            && (first < self.data || !(first - self.data).is_multiple_of(self.cluster_bytes()))
        {
            let mut b = [0u8; ENTRY];
            disk.read(first - ENTRY as u32, &mut b)?;
            if b[0] == FREE || b[0] == 0 || b[11] != ATTR_LFN {
                break;
            }
            first -= ENTRY as u32;
        }
        let mut at = first;
        while at <= e.at {
            let sector = at - (at - self.base) % SECTOR as u32;
            disk.read(sector, buf)?;
            while at <= e.at && at < sector + SECTOR as u32 {
                buf[(at - sector) as usize] = FREE;
                at += ENTRY as u32;
            }
            self.write_meta(disk, sector, buf)?;
        }
        self.free_chain(disk, buf, e.cluster)
    }

    /// Free the FAT chain starting at `first` (bounded walk, every FAT copy written, `buf` not kept); `first` < 2 = no chain, no write.
    /// Callers unlink the entry first: power loss before this leaves lost clusters only (fsck), never a cross-link.
    pub fn free_chain<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        first: u16,
    ) -> Result<(), Error<D::Error>> {
        if first < 2 {
            return Ok(());
        }
        if self.locked(disk, first) {
            return Err(Error::Protected);
        }
        disk.read(self.fat, buf)?;
        let mut c = first;
        for _ in 0..self.clusters {
            if c < 2 || u32::from(c) >= self.clusters + 2 {
                break;
            }
            let next = fat12_get(buf, c);
            fat12_set(buf, c, 0);
            if next >= FAT12_EOC_MIN {
                break;
            }
            c = next;
        }
        self.write_meta(disk, self.fat, buf)
    }

    /// Number of clusters in the chain of `e` when it is a well-formed chain (valid clusters, end-of-chain mark within
    /// the volume's cluster count), else None. A file without clusters = Some(0).
    fn chain_len<D: Disk>(&self, disk: &mut D, e: &Entry) -> Result<Option<u32>, Error<D::Error>> {
        if e.cluster == 0 {
            return Ok(Some(0));
        }
        let mut c = e.cluster;
        for k in 0..self.clusters {
            if !self.valid_cluster(c) {
                return Ok(None);
            }
            let next = self.fat_next(disk, c)?;
            if next >= FAT12_EOC_MIN {
                return Ok(Some(k + 1));
            }
            c = next;
        }
        Ok(None)
    }

    /// Replace root file `name` by a file of `len` bytes whose content the caller then writes cluster by cluster
    /// (used by the CSV export). Missing name = create. An existing plain file (attr & 0x1F == 0, else Exists) whose well-formed
    /// chain already has the clusters for `len` bytes keeps entry + chain, only the size changes (one directory-sector
    /// write). Otherwise a new contiguous chain is allocated FIRST (NoSpace = the old file stays untouched), then the
    /// entry is pointed at it; the old chain is NOT freed here: the returned `old` (first cluster, 0 = none) goes to
    /// `free_chain` in a later step (metadata work split over main-loop passes; a lost `old` = lost clusters, fsck).
    /// Returns (entry, old).
    pub fn replace_len<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        name: &str,
        len: u32,
    ) -> Result<(Entry, u16), Error<D::Error>> {
        let n = name83(name).ok_or(Error::BadName)?;
        let Some(old) = self.find_in(disk, Dir::Root, &n)? else {
            return self.create_len(disk, buf, "", name, len).map(|e| (e, 0));
        };
        if self.locked(disk, old.cluster) {
            return Err(Error::Protected);
        }
        if old.attr & 0x1F != 0 {
            return Err(Error::Exists);
        }
        let need = self.clusters_for(len);
        if need > 0 && self.chain_len(disk, &old)? == Some(need) {
            let e = Entry { size: len, ..old };
            self.put_entry(disk, buf, &e)?;
            return Ok((e, 0));
        }
        let first = self.alloc(disk, buf, need)?;
        let e = Entry { cluster: first, size: len, ..old };
        self.put_entry(disk, buf, &e)?;
        Ok((e, old.cluster))
    }

    /// Create directory `name` in `parent` (one cluster: '.', '..', rest empty).
    pub fn mkdir<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
    ) -> Result<Entry, Error<D::Error>> {
        let dir = self.dir(disk, parent)?;
        let n = name83(name).ok_or(Error::BadName)?;
        if self.find_in(disk, dir, &n)?.is_some() {
            return Err(Error::Exists);
        }
        let at = self.free_slot(disk, dir)?;
        let c = self.alloc(disk, buf, 1)?;
        buf.fill(0);
        for at in (SECTOR as u32..self.cluster_bytes()).step_by(SECTOR) {
            disk.write_sector(self.cluster_addr(c) + at, buf)?;
        }
        let parent_cluster = match dir {
            Dir::Root => 0,
            Dir::Cluster(p) => p,
        };
        let dot = Entry { at: 0, name: *b".          ", attr: ATTR_DIR, cluster: c, size: 0 };
        let dotdot = Entry {
            at: 0,
            name: *b"..         ",
            attr: ATTR_DIR,
            cluster: parent_cluster,
            size: 0,
        };
        buf[..ENTRY].copy_from_slice(&dot.encode());
        buf[ENTRY..2 * ENTRY].copy_from_slice(&dotdot.encode());
        disk.write_sector(self.cluster_addr(c), buf)?;
        let e = Entry { at, name: n, attr: ATTR_DIR, cluster: c, size: 0 };
        self.put_entry(disk, buf, &e)?;
        Ok(e)
    }

    /// Ok when the drive still holds file `e` at `path` exactly as looked up: the same volume (a host reformat
    /// changes or removes it), `path` from the root resolves to the same entry (slot, name, attributes, first
    /// cluster, size), and the FAT chain has exactly the file's cluster count, ending in an end-of-chain mark (a stale
    /// entry in an old directory cluster must never be written through). Else Error::Changed.
    pub fn check_file<D: Disk>(
        &self,
        disk: &mut D,
        path: &str,
        e: &Entry,
    ) -> Result<(), Error<D::Error>> {
        if Volume::mount(disk)? != *self {
            return Err(Error::Changed);
        }
        match self.lookup(disk, path) {
            Ok(Some(now)) if now == *e => {}
            Ok(_) | Err(Error::NotADirectory) => return Err(Error::Changed),
            Err(x) => return Err(x),
        }
        if e.size != 0 && self.chain_len(disk, e)? != Some(self.clusters_for(e.size)) {
            return Err(Error::Changed);
        }
        Ok(())
    }

    /// Rewrite block `index` (4096 bytes) of file `e` (found at `path`) in place, only if `check_file` passes; else
    /// Error::Changed and nothing is written.
    pub fn write_cluster<D: Disk>(
        &self,
        disk: &mut D,
        path: &str,
        e: &Entry,
        index: u32,
        data: &Sector,
    ) -> Result<(), Error<D::Error>> {
        if e.is_dir() || index >= e.size.div_ceil(SECTOR as u32) {
            return Err(Error::OutOfRange);
        }
        self.check_file(disk, path, e)?;
        if self.locked(disk, e.cluster) {
            return Err(Error::Protected);
        }
        let at = self.chain_addr(disk, e.cluster, index * SECTOR as u32, &mut Cursor::default())?;
        disk.write_sector(at, data)?;
        Ok(())
    }

    /// The longest run of free clusters: (first cluster, its 4096-byte blocks); 0 blocks = no free cluster (first is then 0).
    pub fn largest_free_run<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
    ) -> Result<(u16, u32), Error<D::Error>> {
        self.read_fat_in_use(disk, buf)?;
        let (mut best, mut run_first, mut run) = ((0u16, 0u32), 0u16, 0u32);
        for c in 2..self.clusters + 2 {
            if fat12_get(buf, c as u16) == 0 {
                if run == 0 {
                    run_first = c as u16;
                }
                run += 1;
                if run > best.1 {
                    best = (run_first, run);
                }
            } else {
                run = 0;
            }
        }
        Ok((best.0, best.1 * u32::from(self.cluster_sectors)))
    }

    /// Create the file of a data log in `parent`: min(largest free run, `max_blocks`) blocks of 4096 bytes in
    /// contiguous clusters, the entry full length. Order as `create_len`: FAT first, then the directory entry, so a cut
    /// leaves no entry pointing at free clusters (at worst lost clusters). No free cluster = NoSpace, nothing written.
    /// The log then fills it with `append` and ends with `shrink_file`.
    pub fn create_log<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        max_blocks: u32,
    ) -> Result<Entry, Error<D::Error>> {
        let (_, run) = self.largest_free_run(disk, buf)?;
        let n = run.min(max_blocks);
        if n == 0 {
            return Err(Error::NoSpace);
        }
        self.create_len(disk, buf, parent, name, n * SECTOR as u32)
    }

    /// Append `bytes` to file `e` (found at `path`) at file offset `at` (= the end of its data so far; `bytes` at most
    /// one block of 4096, so at most two blocks are touched): read-modify-write of each touched block through
    /// `write_cluster` (the host-change re-check before every write; Changed = that block not written). In each
    /// written block the bytes before `at` are kept, the bytes after the appended data become 0 (nothing logged
    /// there yet). The directory and the FAT are not written. `at + bytes.len()` past the file size = OutOfRange.
    pub fn append<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        path: &str,
        e: &Entry,
        at: u32,
        bytes: &[u8],
    ) -> Result<(), Error<D::Error>> {
        let end = at.checked_add(bytes.len() as u32).ok_or(Error::OutOfRange)?;
        if bytes.len() > SECTOR || end > e.size {
            return Err(Error::OutOfRange);
        }
        let s = SECTOR as u32;
        let mut pos = at;
        while pos < end {
            let index = pos / s;
            let keep = (pos % s) as usize;
            buf.fill(0);
            if keep > 0 {
                // the logged part of the current block (its own data, bounded by the file size)
                let from = self.chain_addr(disk, e.cluster, index * s, &mut Cursor::default())?;
                disk.read(from, &mut buf[..keep])?;
            }
            let n = (s - pos % s).min(end - pos) as usize;
            let src = (pos - at) as usize;
            buf[keep..keep + n].copy_from_slice(&bytes[src..src + n]);
            self.write_cluster(disk, path, e, index, buf)?;
            pos += n as u32;
        }
        Ok(())
    }

    /// End file `e` (found at `path`) at `len` bytes (<= its size; a log's stop): after the `check_file` re-check
    /// (Changed = nothing written), the directory entry first (size `len`; `len` 0 = an empty file without clusters),
    /// then one FAT write ending the chain after the clusters for `len` bytes and freeing the rest. A cut between the two
    /// writes leaves a chain longer than the entry's size (fsck truncates it: lost clusters only), never an entry
    /// past its chain or pointing at free clusters. Returns the new entry.
    pub fn shrink_file<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        path: &str,
        e: &Entry,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        if e.is_dir() || len > e.size {
            return Err(Error::OutOfRange);
        }
        self.check_file(disk, path, e)?;
        if self.locked(disk, e.cluster) {
            return Err(Error::Protected);
        }
        let (keep, have) = (self.clusters_for(len), self.clusters_for(e.size));
        let new = Entry { size: len, cluster: if keep == 0 { 0 } else { e.cluster }, ..*e };
        if new != *e {
            self.put_entry(disk, buf, &new)?;
        }
        if keep < have {
            disk.read(self.fat, buf)?;
            // check_file walked this chain: `have` valid clusters ending in an end-of-chain mark
            let mut c = e.cluster;
            for k in 0..have {
                let next = fat12_get(buf, c);
                if k + 1 == keep {
                    fat12_set(buf, c, FAT12_EOC);
                } else if k + 1 > keep {
                    fat12_set(buf, c, 0);
                }
                c = next;
            }
            self.write_meta(disk, self.fat, buf)?;
        }
        Ok(new)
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
