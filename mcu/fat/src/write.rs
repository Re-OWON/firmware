//! Files created, replaced, written, cut and removed: every write to the volume's structure.

use crate::{
    ATTR_ARCHIVE, ATTR_DIR, ATTR_LFN, Cursor, Dir, Disk, ENTRY, Entry, Error, FAT12_EOC,
    FAT12_EOC_MIN, FREE, SECTOR, Sector, Volume, fat12_get, fat12_set, name83,
};

/// A byte of the drive after an erase.
const ERASED: u8 = 0xFF;
/// `Disk::program` writes inside one page of this many bytes.
const PAGE: usize = 256;

/// `rows` at offset `from` of a log's block, the block erased after them.
fn log_block(buf: &mut Sector, from: usize, rows: &[u8]) {
    let tail = &mut buf[from..];
    tail.fill(ERASED);
    tail.iter_mut().zip(rows).for_each(|(b, row)| *b = *row);
}

/// What is written to the blocks of a new chain before an entry leads to it.
enum Content<'a> {
    /// Nothing: the caller writes every block after it.
    Later,
    /// The first bytes of a log, in its first block.
    Rows(&'a [u8]),
    /// Every block: a copy of the file's block where its chain now reaches one, else this byte.
    Copied(u8),
}

/// What a file is checked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Read,
    /// The file or its chain is written next: the clusters kept for `SYSTEM/TABLE.BIN` are refused.
    Change,
}

impl Volume {
    /// Write the FAT sector `buf` (every FAT copy, through the journal on the device's layout).
    pub(crate) fn write_fat<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
    ) -> Result<(), Error<D::Error>> {
        self.write_meta(disk, self.fat, buf)
    }

    /// First free slot of `dir` (deleted or end marker).
    fn free_slot<D: Disk>(&self, disk: &mut D, dir: Dir) -> Result<u32, Error<D::Error>> {
        let at = self.walk_dir(disk, dir, |disk, at| {
            let mut b = [0u8; 1];
            disk.read(at, &mut b)?;
            Ok((b[0] == 0 || b[0] == FREE).then_some(at))
        })?;
        at.ok_or(Error::NoDirSpace)
    }

    /// Allocate `n` contiguous free clusters as one chain (FAT written to every copy, `buf` not
    /// kept); returns the first.
    pub(crate) fn alloc<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        n: u32,
    ) -> Result<u16, Error<D::Error>> {
        self.alloc_beside(disk, buf, n, 0)
    }

    /// `alloc` that takes no cluster of the chain starting at `old` (< 2 = no chain). If the FAT
    /// has one of them free (the end of a chain that is too short), it gets an end mark in the
    /// same write.
    fn alloc_beside<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        n: u32,
        old: u16,
    ) -> Result<u16, Error<D::Error>> {
        if n == 0 {
            return Err(Error::OutOfRange);
        }
        self.read_fat_in_use(disk, buf)?;
        let mut c = old;
        // the count ends a circle
        for _ in 0..self.clusters {
            if !self.valid_cluster(c) {
                break;
            }
            let next = fat12_get(buf, c);
            if next == 0 {
                fat12_set(buf, c, FAT12_EOC);
            }
            c = next;
        }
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
                    self.write_fat(disk, buf)?;
                    return Ok(first as u16);
                }
            }
        }
        Err(Error::NoSpace)
    }

    /// Write the 32-byte entry `e` at e.at (read-modify-write of its sector).
    pub(crate) fn put_entry<D: Disk>(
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

    /// Create file `name` of `blocks` x 4096 bytes in contiguous clusters in directory `parent`
    /// (the contents are whatever the clusters held: write every block after this). `blocks` = 0,
    /// or a length that does not fit 32 bits, is OutOfRange, nothing written (the firmware calls
    /// `create_len`).
    pub fn create<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        blocks: u32,
    ) -> Result<Entry, Error<D::Error>> {
        let len = blocks.checked_mul(SECTOR as u32).ok_or(Error::OutOfRange)?;
        self.create_len(disk, buf, parent, name, len)
    }

    /// As `create`, with the file size `len` bytes (whole clusters; bytes past `len` are not part
    /// of the file).
    pub fn create_len<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        self.create_with(disk, buf, parent, name, len, Content::Later)
    }

    /// `create_len` with `fill` in every byte. The blocks are written before the entry: no cut
    /// leaves a file with the bytes its clusters held before.
    pub fn create_filled<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        len: u32,
        fill: u8,
    ) -> Result<Entry, Error<D::Error>> {
        self.create_with(disk, buf, parent, name, len, Content::Copied(fill))
    }

    /// `create_len` with `content` written before the entry, so no cut leaves an entry over blocks
    /// without it.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn create_with<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        len: u32,
        content: Content,
    ) -> Result<Entry, Error<D::Error>> {
        let dir = self.dir(disk, parent)?;
        let n = name83(name).ok_or(Error::BadName)?;
        if self.find_in(disk, dir, &n)?.is_some() {
            return Err(Error::Exists);
        }
        let at = self.free_slot(disk, dir)?;
        // no chain yet: nothing to copy, nothing to keep clear of
        let e = Entry { at, name: n, attr: ATTR_ARCHIVE, cluster: 0, size: len };
        self.put_on_new_chain(disk, buf, &e, content)
    }

    /// Entry `e` over a new chain for its size. Order: FAT, `content`, entry. The chain `e` has now
    /// is only read; the new one takes no cluster of it.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn put_on_new_chain<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        e: &Entry,
        content: Content,
    ) -> Result<Entry, Error<D::Error>> {
        let first = self.alloc_beside(disk, buf, self.clusters_for(e.size), e.cluster)?;
        let start = self.cluster_addr(first);
        match content {
            Content::Later => {}
            Content::Rows(rows) => {
                log_block(buf, 0, rows);
                disk.write_sector(start, buf)?;
            }
            Content::Copied(fill) => {
                for offset in (0..e.size).step_by(SECTOR) {
                    buf.fill(fill);
                    match self.read(disk, e, offset, buf) {
                        Err(Error::Changed) => {} // the chain does not reach this block
                        read => drop(read?),
                    }
                    disk.write_sector(start + offset, buf)?;
                }
            }
        }
        let e = Entry { cluster: first, ..*e };
        self.put_entry(disk, buf, &e)?;
        Ok(e)
    }

    /// File `e` as it is when its chain has exactly the clusters its size needs and no other file
    /// has a part of it (`owns_chain`). Else (a PC was unplugged between its writes of the
    /// directory and the FAT) the file moves to a new chain: the blocks the old chain still reaches
    /// are copied, the others are erased (0xFF), then the entry leads there. The old chain is freed
    /// only when it was the file's alone; no other cluster is changed. NoSpace = the file stays as
    /// it is.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn mend_chain<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        e: Entry,
    ) -> Result<Entry, Error<D::Error>> {
        let own = self.owns_chain(disk, buf, &e)?;
        if own && self.chain_len(disk, &e)? == Some(self.clusters_for(e.size)) {
            return Ok(e);
        }
        let mended = self.put_on_new_chain(disk, buf, &e, Content::Copied(ERASED))?;
        if own {
            self.free_chain(disk, buf, e.cluster)?;
        }
        Ok(mended)
    }

    /// Open file `name` (a name in the root, never a path: BadName) for an in-place rewrite of
    /// exactly `len` bytes, creating it
    /// when missing (`lookup` answers Ok(None) for a missing name). An existing entry is reused
    /// only as a plain file (no directory, read-only, hidden, system or volume bit) of exactly
    /// `len` bytes; another plain file under the name = Exists, any other entry =
    /// NotAPlainFile (never overwritten). Returns (entry,
    /// created).
    pub fn open_len<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        name: &str,
        len: u32,
    ) -> Result<(Entry, bool), Error<D::Error>> {
        // a path ("DIR/F") or an empty name is no root name
        let n = name83(name).ok_or(Error::BadName)?;
        match self.find_in(disk, Dir::Root, &n)? {
            Some(e) if e.is_plain() && e.size == len => self.own_or_moved(disk, buf, e),
            Some(e) if e.is_plain() => Err(Error::Exists),
            Some(_) => Err(Error::NotAPlainFile),
            None => self.create_len(disk, buf, "", name, len).map(|e| (e, true)),
        }
    }

    /// `open_len` of a file of the right size: as it is when no other file has a part of its chain
    /// (`owns_chain`), else on a new chain like `replace_len` (created = true; NoSpace = nothing
    /// written); the old chain is never freed.
    fn own_or_moved<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        e: Entry,
    ) -> Result<(Entry, bool), Error<D::Error>> {
        if self.owns_chain(disk, buf, &e)? {
            return Ok((e, false));
        }
        if self.locked(disk, e.cluster) {
            return Err(Error::Protected);
        }
        let first = self.alloc_beside(disk, buf, self.clusters_for(e.size), e.cluster)?;
        let e = Entry { cluster: first, ..e };
        self.put_entry(disk, buf, &e)?;
        Ok((e, true))
    }

    /// Delete file `e` of directory `parent` ("" = root), only while the drive still has it
    /// (`same_file`, else Changed) and only a plain file (`Entry::is_plain`, else NotAPlainFile).
    /// Its entry and the long-name entries right before it are marked deleted first (directory
    /// sector), then its chain is freed (FAT, bounded walk): power loss in between leaves lost
    /// clusters only (fsck), never a cross-link.
    /// A name that crosses a directory sector takes two sector writes; a cut between them is
    /// accepted, no data is lost: the file stays whole under its short name (what callers look up),
    /// at most one long-name fragment in front of it, and a retry deletes it (tests_lfn_cut.rs).
    /// The reverse order would lose the entry and the clusters. A chain that another file shares
    /// (`owns_chain`) is not freed: the entry goes, the clusters stay.
    pub fn remove<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        e: &Entry,
    ) -> Result<(), Error<D::Error>> {
        let e = self.same_file(disk, parent, e)?.ok_or(Error::Changed)?;
        if !e.is_plain() {
            return Err(Error::NotAPlainFile);
        }
        if self.locked(disk, e.cluster) {
            return Err(Error::Protected);
        }
        // a chain that another file shares stays as it is (its entry goes, like `mend_chain`)
        let own = self.owns_chain(disk, buf, &e)?;
        // Walk back over this file's long-name entries: the root is one contiguous area, a
        // directory ends at its cluster.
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
        if own { self.free_chain(disk, buf, e.cluster) } else { Ok(()) }
    }

    /// The entry of file `e` as directory `parent` ("" = root) has it now, if it is still the file
    /// that was looked up: the same volume, slot, name, first cluster and size (the attributes may
    /// differ). None = the PC replaced, moved or deleted the file, or formatted the drive.
    #[inline(never)] // one copy for its callers
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn same_file<D: Disk>(
        &self,
        disk: &mut D,
        parent: &str,
        e: &Entry,
    ) -> Result<Option<Entry>, Error<D::Error>> {
        if Volume::mount(disk)? != *self {
            return Ok(None);
        }
        let dir = match self.dir(disk, parent) {
            Err(Error::NotFound | Error::NotADirectory) => return Ok(None),
            dir => dir?,
        };
        let now = self.find_in(disk, dir, &e.name)?;
        Ok(now.filter(|now| (now.at, now.cluster, now.size) == (e.at, e.cluster, e.size)))
    }

    /// Free the FAT chain starting at `first` (bounded walk, every FAT copy written, `buf` not
    /// kept); `first` < 2 = no chain, no write. Callers unlink the entry first: power loss before
    /// this leaves lost clusters only (fsck), never a cross-link.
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
        self.write_fat(disk, buf)
    }

    /// Number of clusters in the chain of `e` when it is a well-formed chain (valid clusters,
    /// end-of-chain mark within the volume's cluster count), else None. A file without clusters =
    /// Some(0).
    pub(crate) fn chain_len<D: Disk>(
        &self,
        disk: &mut D,
        e: &Entry,
    ) -> Result<Option<u32>, Error<D::Error>> {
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

    /// Replace root file `name` by a file of `len` bytes whose content the caller then writes
    /// cluster by cluster (used by the CSV export). Missing name = create. An existing plain file
    /// (`Entry::is_plain`, else NotAPlainFile) whose well-formed chain already has the clusters for
    /// `len` bytes and is its own (`owns_chain`) keeps entry + chain, only the size changes (one
    /// directory-sector write). Otherwise a new contiguous chain is allocated FIRST (NoSpace = the
    /// old file stays untouched), of no cluster of the old chain even where the FAT has one free
    /// (`alloc_beside`), then the entry is pointed at it; so this needs the old AND the new
    /// clusters at once. The old chain is NOT freed here: the returned `old` (first cluster, 0 =
    /// none) goes to `free_chain` in a later step (metadata work split over main-loop passes; a
    /// lost `old` = lost clusters, fsck). A chain that another file shares is left as it is and
    /// never returned. Returns (entry, old).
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
        if !old.is_plain() {
            return Err(Error::NotAPlainFile);
        }
        if self.locked(disk, old.cluster) {
            return Err(Error::Protected);
        }
        let own = self.owns_chain(disk, buf, &old)?;
        let need = self.clusters_for(len);
        if own && need > 0 && self.chain_len(disk, &old)? == Some(need) {
            let e = Entry { size: len, ..old };
            self.put_entry(disk, buf, &e)?;
            return Ok((e, 0));
        }
        let first = self.alloc_beside(disk, buf, need, old.cluster)?;
        let e = Entry { cluster: first, size: len, ..old };
        self.put_entry(disk, buf, &e)?;
        Ok((e, if own { old.cluster } else { 0 }))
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

    /// Ok when the drive still holds file `e` at `path` exactly as looked up: the same volume (a
    /// host reformat changes or removes it), `path` from the root resolves to the same entry (slot,
    /// name, attributes, first cluster, size), and the FAT chain has exactly the file's cluster
    /// count, ending in an end-of-chain mark (a stale entry in an old directory cluster must never
    /// be written through). Else Error::Changed; a mount that fails (NoVolume, Unsupported, Disk)
    /// is passed on as it is.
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

    /// Rewrite block `index` (4096 bytes) of file `e` (found at `path`) in place, only if
    /// `check_file` passes; else Error::Changed and nothing is written. The bootloader's one: any
    /// other code here changes its image, which must stay reproducible byte for byte. The app uses
    /// `write_block`.
    pub fn write_block_at<D: Disk>(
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

    /// `write_block_at` for a caller that knows the file by its entry: `e` is in the directory
    /// `parent` ("" = root) under `e.name`. The check gives the block's address, so the chain is
    /// walked once.
    pub fn write_block<D: Disk>(
        &self,
        disk: &mut D,
        parent: &str,
        e: &Entry,
        index: u32,
        data: &Sector,
    ) -> Result<(), Error<D::Error>> {
        if e.is_dir() || index >= e.size.div_ceil(SECTOR as u32) {
            return Err(Error::OutOfRange);
        }
        let at = self.checked_block(disk, parent, e, index, Purpose::Change)?;
        disk.write_sector(at, data)?;
        Ok(())
    }

    /// `check_file` for a caller that knows the file by its entry, as `write_block`.
    pub fn check_entry<D: Disk>(
        &self,
        disk: &mut D,
        parent: &str,
        e: &Entry,
    ) -> Result<(), Error<D::Error>> {
        self.checked_block(disk, parent, e, 0, Purpose::Read).map(drop)
    }

    /// The one walk of file `e`'s chain behind every check of a file known by its entry. Returns
    /// the drive address of its block `index` (no use past the file's end). It is good within one
    /// lend: after that the PC may have changed the drive. Error::Changed as `check_file` tells;
    /// for `Purpose::Change` then Error::Protected as `locked` tells.
    #[inline(never)] // one copy for its callers
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn checked_block<D: Disk>(
        &self,
        disk: &mut D,
        parent: &str,
        e: &Entry,
        index: u32,
        purpose: Purpose,
    ) -> Result<u32, Error<D::Error>> {
        let clusters = self.clusters_for(e.size);
        if self.same_file(disk, parent, e)? != Some(*e) || clusters > self.clusters {
            return Err(Error::Changed);
        }
        let kept = if purpose == Purpose::Read || disk.table_open() {
            [0; 2] // no chain holds cluster 0
        } else {
            // the drive could not tell: the file counts as kept
            self.kept_clusters(disk).unwrap_or([e.cluster; 2])
        };
        let sectors = u32::from(self.cluster_sectors);
        let (mut c, mut at, mut held) = (e.cluster, 0, false);
        for k in 0..clusters {
            // an end mark before the last cluster is no valid cluster either
            if !self.valid_cluster(c) {
                return Err(Error::Changed);
            }
            held |= c == kept[0] || c == kept[1];
            if k == index / sectors {
                at = self.cluster_addr(c) + index % sectors * SECTOR as u32;
            }
            c = self.fat_next(disk, c)?;
        }
        if clusters > 0 && c < FAT12_EOC_MIN {
            return Err(Error::Changed);
        }
        if held { Err(Error::Protected) } else { Ok(at) }
    }

    /// The longest run of free clusters: (first cluster, its 4096-byte blocks); 0 blocks = no free
    /// cluster (first is then 0).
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

    /// Create the file of a data log in `parent`: min(largest free run, `max_blocks`) blocks of
    /// 4096 bytes in contiguous clusters, the entry full length. `rows` (less than one block) are
    /// its first bytes, the rest of their block is erased. Order: FAT, first block, directory
    /// entry, so a cut leaves no entry pointing at free clusters (at worst lost clusters). No free
    /// cluster = NoSpace, nothing written. The log then fills it with `append` and ends with
    /// `shrink_file`.
    pub fn create_log<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        name: &str,
        max_blocks: u32,
        rows: &[u8],
    ) -> Result<Entry, Error<D::Error>> {
        let (_, run) = self.largest_free_run(disk, buf)?;
        let n = run.min(max_blocks);
        if n == 0 {
            return Err(Error::NoSpace);
        }
        self.create_with(disk, buf, parent, name, n * SECTOR as u32, Content::Rows(rows))
    }

    /// Append `bytes` to file `e` of directory `parent` at file offset `at` (= the end of its data
    /// so far; `bytes` at most one block of 4096, so at most two blocks are touched), each block
    /// after the checks of `write_block` (Changed = that block not written). From the end of the
    /// data to the end of its block the file is erased (0xFF): a log's text has no such byte, so
    /// the first one marks the end after a power cut. The next block is therefore written before
    /// the data reaches it. An erased range is programmed without an erase, so a block is erased
    /// once. The directory and the FAT are not written. `at + bytes.len()` past the file size =
    /// OutOfRange.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn append<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        e: &Entry,
        at: u32,
        bytes: &[u8],
    ) -> Result<(), Error<D::Error>> {
        let end = at.checked_add(bytes.len() as u32).ok_or(Error::OutOfRange)?;
        if e.is_dir() || bytes.len() > SECTOR || end > e.size {
            return Err(Error::OutOfRange);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let s = SECTOR as u32;
        let (index, from) = (at / s, (at % s) as usize);
        let (here, rest) = bytes.split_at(bytes.len().min(SECTOR - from));
        if end / s != index && end / s * s < e.size {
            let next = self.checked_block(disk, parent, e, end / s, Purpose::Change)?;
            log_block(buf, 0, rest);
            disk.write_sector(next, buf)?;
        }
        let block = self.checked_block(disk, parent, e, index, Purpose::Change)?;
        disk.read(block, buf)?;
        let erased = buf[from..].iter().all(|&b| b == ERASED);
        log_block(buf, from, here);
        if !erased || !disk.program(block, &[])? {
            disk.write_sector(block, buf)?;
            return Ok(());
        }
        // whole pages: the bytes before the rows are there already, the ones after them stay erased
        for page in from / PAGE..(from + here.len()).div_ceil(PAGE) {
            let at = page * PAGE;
            disk.program(block + at as u32, &buf[at..at + PAGE])?;
        }
        Ok(())
    }

    /// End file `e` of directory `parent` at `len` bytes (<= its size; a log's stop): after the
    /// checks of `write_block` (Changed = nothing written), the directory entry first (size `len`;
    /// `len` 0 = an empty file without clusters), then one FAT write ending the chain after the
    /// clusters for `len` bytes and freeing the rest. A cut between the two writes leaves a chain
    /// longer than the entry's size (fsck truncates it: lost clusters only), never an entry past
    /// its chain or pointing at free clusters. A chain that another file shares (`owns_chain`) is
    /// not written: only the size changes. Returns the new entry.
    pub fn shrink_file<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        parent: &str,
        e: &Entry,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        if e.is_dir() || len > e.size {
            return Err(Error::OutOfRange);
        }
        self.checked_block(disk, parent, e, 0, Purpose::Change)?;
        let (keep, have) = (self.clusters_for(len), self.clusters_for(e.size));
        // a chain that another file shares keeps its links: only the size changes
        let own = keep >= have || self.owns_chain(disk, buf, e)?;
        let new = Entry { size: len, cluster: if keep == 0 { 0 } else { e.cluster }, ..*e };
        if new != *e {
            self.put_entry(disk, buf, &new)?;
        }
        if keep < have && own {
            disk.read(self.fat, buf)?;
            // the check walked this chain: `have` valid clusters ending in an end-of-chain mark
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
            self.write_fat(disk, buf)?;
        }
        Ok(new)
    }
}
