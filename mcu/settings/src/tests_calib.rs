//! Host tests of SYSTEM/CALIB.BIN (`calib::keep`): what it does with an absent, valid, damaged or
//! foreign file, with a full drive and with a damaged master, and a power cut at every flash
//! operation of the first write and of the repair.
use super::calib::{LEN, PATH as CALIB, State, keep, sound};
use super::*;
use fat::test_support::MemDisk;
use fat::{Disk, SECTOR, Volume};
use scope_core::fe::{GainCell, MASTER_LEN, MASTER_SHIFT};

/// A made-up calibration area: the master part of the made-up record, then a pattern.
pub(super) fn area() -> [u8; LEN] {
    let mut a: [u8; LEN] = core::array::from_fn(|i| (i * 7 + i / 251) as u8);
    let master = &crate::test_drive::record::TABLE[MASTER_SHIFT..];
    a[..master.len()].copy_from_slice(master);
    a
}

/// The same area with one bit changed at offset `at`.
fn changed(at: usize) -> [u8; LEN] {
    let mut a = area();
    a[at] ^= 1;
    a
}

fn drive() -> MemDisk {
    MemDisk::new(crate::test_drive::drive())
}

fn boot<D: Disk>(d: &mut D, flash: &[u8; LEN]) -> Result<State, Error<D::Error>> {
    keep(d, &mut [0; SECTOR], flash, GainCell::Factor, true)
}

fn query<D: Disk>(d: &mut D, flash: &[u8; LEN]) -> Result<State, Error<D::Error>> {
    keep(d, &mut [0; SECTOR], flash, GainCell::Factor, false)
}

/// The whole file `path`, None = absent.
pub(super) fn file<D: Disk<Error = ()>>(d: &mut D, path: &str) -> Option<std::vec::Vec<u8>> {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, path).unwrap()?;
    let mut b = std::vec![0; e.size as usize];
    assert_eq!(v.read(d, &e, 0, &mut b).unwrap(), b.len());
    Some(b)
}

/// Flip one bit of the file at offset `at`.
fn damage(d: &mut MemDisk, at: usize) {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, CALIB).unwrap().unwrap();
    let mut b = [0; SECTOR];
    v.read(d, &e, (at - at % SECTOR) as u32, &mut b).unwrap();
    b[at % SECTOR] ^= 0x10;
    v.write_block(d, DIR, &e, (at / SECTOR) as u32, &b).unwrap();
}

#[test]
fn absent_is_written_once() {
    let (mut d, a) = (drive(), area());
    assert_eq!(query(&mut d, &a), Ok(State::Absent));
    assert!(d.writes.is_empty(), "the query writes nothing");
    assert_eq!(boot(&mut d, &a), Ok(State::Equal));
    let f = file(&mut d, CALIB).unwrap();
    assert_eq!(f.len(), 10252);
    assert_eq!(f[..8], *b"CALB\0\x28\0\0");
    assert_eq!(f[8..12], crc32(0, &a).to_le_bytes());
    assert_eq!(f[12..], a);
    let n = d.writes.len();
    assert_eq!((boot(&mut d, &a), query(&mut d, &a)), (Ok(State::Equal), Ok(State::Equal)));
    assert_eq!(d.writes.len(), n, "a valid copy is not written again");
}

#[test]
fn system_directory_is_made() {
    let mut d = drive();
    let v = Volume::mount(&mut d).unwrap();
    let e = v.lookup(&mut d, DIR).unwrap().unwrap();
    d.d[e.at as usize] = 0xE5; // deleted by the PC
    assert_eq!(boot(&mut d, &area()), Ok(State::Equal));
}

#[test]
fn valid_copy_of_other_bytes_is_kept() {
    let mut d = drive();
    boot(&mut d, &area()).unwrap();
    let (f, n) = (file(&mut d, CALIB), d.writes.len());
    for flash in [changed(0), changed(512), changed(MASTER_LEN - 1), [0xFF; LEN], [0; LEN]] {
        assert_eq!(boot(&mut d, &flash), Ok(State::Differs));
        assert_eq!(query(&mut d, &flash), Ok(State::Differs));
    }
    assert_eq!((file(&mut d, CALIB), d.writes.len()), (f, n));
}

/// The original firmware rewrites the bytes behind the record: the copy still counts as equal, and
/// it is not written again.
#[test]
fn bytes_behind_the_record_do_not_count() {
    let mut d = drive();
    boot(&mut d, &area()).unwrap();
    let (f, n) = (file(&mut d, CALIB), d.writes.len());
    for at in [MASTER_LEN, 2048, LEN - 1] {
        assert_eq!(boot(&mut d, &changed(at)), Ok(State::Equal), "byte {at}");
        assert_eq!(query(&mut d, &changed(at)), Ok(State::Equal), "byte {at}");
    }
    assert_eq!((file(&mut d, CALIB), d.writes.len()), (f, n));
}

#[test]
fn damaged_copy_is_written_again() {
    for at in [0, 5, 9, 12, 4096, 10251] {
        let (mut d, a) = (drive(), area());
        boot(&mut d, &a).unwrap();
        damage(&mut d, at);
        let n = d.writes.len();
        assert_eq!(query(&mut d, &a), Ok(State::Damaged), "byte {at}");
        assert_eq!(
            boot(&mut d, &[0xFF; LEN]),
            Ok(State::Damaged),
            "an erased master repairs nothing"
        );
        assert_eq!(d.writes.len(), n);
        assert_eq!(boot(&mut d, &a), Ok(State::Equal));
        assert_eq!(file(&mut d, CALIB).unwrap()[12..], a);
    }
}

/// An erased or damaged master is never saved: no file, no write.
#[test]
fn damaged_master_is_never_saved() {
    let mut torn = area();
    torn[..2048].fill(0xFF); // the master's flash page
    for flash in [[0xFF; LEN], torn] {
        let mut d = drive();
        assert!(!sound(&flash, GainCell::Factor));
        assert_eq!(boot(&mut d, &flash), Ok(State::Absent));
        assert!(d.writes.is_empty());
    }
}

#[test]
fn no_room_and_foreign_file() {
    let (mut d, a, mut buf) = (drive(), area(), [0; SECTOR]);
    let v = Volume::mount(&mut d).unwrap();
    let (_, free) = v.largest_free_run(&mut d, &mut buf).unwrap();
    // two clusters left, three needed
    v.create(&mut d, &mut buf, "", "FULL.BIN", free - 2).unwrap();
    let n = d.writes.len();
    assert_eq!(boot(&mut d, &a), Err(Error::Fat(fat::Error::NoSpace)));
    assert_eq!((query(&mut d, &a), d.writes.len()), (Ok(State::Absent), n));

    let mut d = drive();
    v.create(&mut d, &mut buf, DIR, "CALIB.BIN", 1).unwrap(); // not the size of a copy
    let n = d.writes.len();
    assert_eq!((boot(&mut d, &a), query(&mut d, &a)), (Err(Error::BadFile), Err(Error::BadFile)));
    assert_eq!(d.writes.len(), n);

    let mut empty = MemDisk::new(std::vec![0xFF; 0x80_0000]); // no volume
    assert!(
        boot(&mut empty, &a).is_err() && query(&mut empty, &a).is_err() && empty.writes.is_empty()
    );
}

/// The serial flash as in fat/src/tests_powercut.rs `Chip`: 4 KB erase, 256-byte page programs that
/// only clear bits. Operation `cut.0` stops part way (`cut.1`: 0 = not started, 1 = first half, 2 =
/// half of the bits of every byte); then every access fails.
#[derive(Clone)]
pub(super) struct Chip {
    pub(super) d: std::vec::Vec<u8>,
    pub(super) ops: usize,
    /// Bytes read, and read calls.
    pub(super) read: (usize, usize),
    pub(super) cut: Option<(usize, u8)>,
    pub(super) dead: bool,
}

impl Chip {
    fn operation(&mut self, addr: usize, new: &[u8]) -> Result<(), ()> {
        if self.dead {
            return Err(());
        }
        let torn = self.cut.filter(|c| c.0 == self.ops).map(|c| c.1);
        self.ops += 1;
        for (i, (b, &n)) in self.d[addr..addr + new.len()].iter_mut().zip(new).enumerate() {
            *b = match torn {
                None => n,
                Some(1) if i < new.len() / 2 => n,
                Some(2) => (n & 0x55) | (*b & 0xAA),
                Some(_) => *b,
            };
        }
        self.dead = torn.is_some();
        if self.dead { Err(()) } else { Ok(()) }
    }
    fn page(&mut self, addr: usize, data: &[u8]) -> Result<(), ()> {
        assert!(addr % 256 + data.len() <= 256);
        let new: std::vec::Vec<u8> = data.iter().zip(&self.d[addr..]).map(|(d, o)| d & o).collect();
        self.operation(addr, &new)
    }
}

impl Disk for Chip {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.read = (self.read.0 + buf.len(), self.read.1 + 1);
        buf.copy_from_slice(&self.d[addr as usize..addr as usize + buf.len()]);
        if self.dead { Err(()) } else { Ok(()) }
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.operation(addr as usize, &[0xFF; SECTOR])?;
        for (i, page) in data.chunks(256).enumerate().filter(|(_, p)| p.iter().any(|&b| b != 0xFF))
        {
            self.page(addr as usize + i * 256, page)?;
        }
        Ok(())
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if !data.is_empty() {
            self.page(addr as usize, data)?;
        }
        Ok(true)
    }
}

/// Cut `boot` on `image` at every flash operation. The file is then absent, damaged or whole, never
/// a valid copy of other bytes; the next boot ends with a whole one and the other file of the drive
/// is unchanged.
fn cut_everywhere(image: std::vec::Vec<u8>, least_ops: usize) {
    let a = area();
    let start = Chip { d: image, ops: 0, read: (0, 0), cut: None, dead: false };
    let table = file(&mut start.clone(), "SYSTEM/TABLE.BIN").unwrap();
    let mut whole = start.clone();
    assert_eq!(boot(&mut whole, &a), Ok(State::Equal));
    assert!(whole.ops >= least_ops, "{} operations", whole.ops);
    for cut in (0..whole.ops).flat_map(|k| [(k, 0), (k, 1), (k, 2)]) {
        let mut c = Chip { cut: Some(cut), ..start.clone() };
        assert_eq!(boot(&mut c, &a), Err(Error::Fat(fat::Error::Disk(()))), "cut {cut:?}");
        (c.cut, c.dead) = (None, false);
        let _ = fat::recover(&mut c, &mut [0; SECTOR]);
        assert!(
            matches!(query(&mut c, &a), Ok(State::Absent | State::Damaged | State::Equal)),
            "cut {cut:?}"
        );
        assert_eq!(boot(&mut c, &a), Ok(State::Equal), "cut {cut:?}");
        assert_eq!(file(&mut c, CALIB).unwrap()[12..], a, "cut {cut:?}");
        assert_eq!(file(&mut c, "SYSTEM/TABLE.BIN").unwrap(), table, "cut {cut:?}");
    }
}

#[test]
fn power_cut_in_the_first_write() {
    cut_everywhere(crate::test_drive::drive(), 6 * 17); // three clusters zeroed, then written
}

#[test]
fn power_cut_in_the_repair() {
    let mut d = drive();
    boot(&mut d, &area()).unwrap();
    damage(&mut d, 5000);
    cut_everywhere(d.d, 40);
}

/// What every later boot pays for a valid copy: the file once, the FAT sector and about 1.4 KB of
/// boot sector and directories.
#[test]
fn boot_reads_a_valid_copy_once() {
    let mut d = drive();
    boot(&mut d, &area()).unwrap();
    let mut c = Chip { d: d.d, ops: 0, read: (0, 0), cut: None, dead: false };
    assert_eq!(boot(&mut c, &area()), Ok(State::Equal));
    assert!(
        c.ops == 0 && c.read.0 < 16_000 && c.read.1 < 30,
        "{} operations, read {:?}",
        c.ops,
        c.read
    );
}

/// FAT12 entry `c` of the (first) FAT of the drive image.
fn fat_entry(d: &[u8], fat: u32, c: u16) -> u16 {
    let at = (fat + u32::from(c) * 3 / 2) as usize;
    let word = u16::from_le_bytes([d[at], d[at + 1]]);
    if c & 1 == 1 { word >> 4 } else { word & 0xFFF }
}

fn set_fat_entry(d: &mut [u8], fat: u32, c: u16, value: u16) {
    let at = (fat + u32::from(c) * 3 / 2) as usize;
    let word = u16::from_le_bytes([d[at], d[at + 1]]);
    let word = if c & 1 == 1 { (word & 0x000F) | (value << 4) } else { (word & 0xF000) | value };
    d[at..at + 2].copy_from_slice(&word.to_le_bytes());
}

/// Make the FAT chain of SYSTEM/CALIB.BIN too short: it ends after its second cluster and the third
/// is free, in every FAT copy. The file reads as damaged and no block of it can be written.
fn break_chain(d: &mut MemDisk) {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, CALIB).unwrap().unwrap();
    let second = fat_entry(&d.d, v.fat, e.cluster);
    let third = fat_entry(&d.d, v.fat, second);
    assert!(third < 0xFF8 && fat_entry(&d.d, v.fat, third) >= 0xFF8, "three clusters");
    for copy in 0..u32::from(v.fats) {
        let fat = v.fat + copy * (v.root - v.fat) / u32::from(v.fats);
        set_fat_entry(&mut d.d, fat, second, 0xFFF);
        set_fat_entry(&mut d.d, fat, third, 0);
    }
}

/// A broken cluster chain (too short): the file is made anew from the calibration area in the same
/// boot call, whole, and the FAT has no fault afterwards.
#[test]
fn broken_chain_is_made_anew() {
    let (mut d, a) = (drive(), area());
    boot(&mut d, &a).unwrap();
    break_chain(&mut d);
    assert_eq!(query(&mut d, &a), Ok(State::Damaged));
    let n = d.writes.len();
    assert_eq!(boot(&mut d, &[0xFF; LEN]), Ok(State::Damaged), "an erased master repairs nothing");
    assert_eq!(d.writes.len(), n);
    assert_eq!(boot(&mut d, &a), Ok(State::Equal));
    let f = file(&mut d, CALIB).unwrap();
    assert_eq!(
        (f.len(), f[..4].to_vec(), f[8..12].to_vec()),
        (10252, b"CALB".to_vec(), crc32(0, &a).to_le_bytes().to_vec())
    );
    assert_eq!(f[12..], a);
    assert_eq!((query(&mut d, &a), boot(&mut d, &a)), (Ok(State::Equal), Ok(State::Equal)));
    let base = Volume::mount(&mut d).unwrap().base as usize;
    super::tests::fsck_clean("calib_chain", &d.d[base..]);
}

/// The FAT as the second try sees it: every link to the next cluster is an end mark, so a file of
/// more than one cluster has a broken chain, the made-anew file too. Only the 2-byte entry reads of
/// the chain walk are changed.
struct EndMarks(MemDisk);

impl Disk for EndMarks {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.0.read(addr, buf)?;
        let v = Volume::mount(&mut self.0).unwrap();
        if buf.len() == 2 && (v.fat..v.root).contains(&addr) {
            let o = addr - v.fat; // entry c = 2k at 3k, c = 2k + 1 at 3k + 1
            let (c, word) = (2 * (o / 3) + o % 3, u16::from_le_bytes([buf[0], buf[1]]));
            let next = if o % 3 == 1 { word >> 4 } else { word & 0xFFF };
            if next == c as u16 + 1 {
                let word = if o % 3 == 1 { word | 0xFF0 } else { word | 0xFFF };
                buf.copy_from_slice(&word.to_le_bytes());
            }
        }
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.0.write_sector(addr, data)
    }
}

/// The chain reads as broken after it was mended too: the error is returned after one repair; no
/// other file changes.
#[test]
fn second_failure_is_returned_once() {
    let (mut d, a, mut buf) = (drive(), area(), [0; SECTOR]);
    boot(&mut d, &a).unwrap();
    let others = file(&mut d, "SYSTEM/TABLE.BIN");
    d.writes.clear();
    // the one repair by hand
    let mut by_hand = EndMarks(d.copy_image());
    let v = Volume::mount(&mut by_hand).unwrap();
    let copy = v.lookup(&mut by_hand, CALIB).unwrap().unwrap();
    v.mend_chain(&mut by_hand, &mut buf, copy).unwrap();
    let mut e = EndMarks(d);
    assert_eq!(boot(&mut e, &a), Err(Error::Fat(fat::Error::Changed)));
    assert_eq!(e.0.writes, by_hand.0.writes, "one repair, no further write");
    assert_eq!(file(&mut e.0, "SYSTEM/TABLE.BIN"), others);
}

/// Set the link of cluster `c` in every FAT copy.
fn link(d: &mut MemDisk, v: &Volume, c: u16, next: u16) {
    for copy in 0..u32::from(v.fats) {
        let fat = v.fat + copy * (v.root - v.fat) / u32::from(v.fats);
        set_fat_entry(&mut d.d, fat, c, next);
    }
}

/// Flip one bit of the header of the copy, in its first cluster `c`.
fn garble(d: &mut MemDisk, v: &Volume, c: u16) {
    d.d[v.data as usize + (usize::from(c) - 2) * SECTOR + 9] ^= 0x10;
}

/// A chain that shares clusters with a file of the user: the copy moves to clusters of its own and
/// is whole; the file of the user keeps its bytes, wherever the chains meet and wherever its entry
/// is.
#[test]
fn chain_shared_with_another_file_is_left_to_it() {
    let a = area();
    for dir in ["", DIR, "SYSTEM/SUB", "SYSTEM/SUB/DEEP"] {
        // from this cluster of the copy to this one of the user's file: 2 to 6 clusters in all
        for (own, other) in [0, 1, 2].into_iter().flat_map(|o| [(o, 0), (o, 1), (o, 2)]) {
            let (mut d, mut buf) = (drive(), [0; SECTOR]);
            boot(&mut d, &a).unwrap();
            let v = Volume::mount(&mut d).unwrap();
            v.mkdir(&mut d, &mut buf, DIR, "SUB").unwrap();
            v.mkdir(&mut d, &mut buf, "SYSTEM/SUB", "DEEP").unwrap();
            let user = v.create(&mut d, &mut buf, dir, "USER.BIN", 3).unwrap();
            for i in 0..3 {
                v.write_block(&mut d, dir, &user, i, &[0xA0 + i as u8; SECTOR]).unwrap();
            }
            let copy = v.lookup(&mut d, CALIB).unwrap().unwrap();
            link(&mut d, &v, copy.cluster + own, user.cluster + other);
            garble(&mut d, &v, copy.cluster);
            let path = format!("{dir}/USER.BIN");
            let (before, links) = (file(&mut d, &path), links_from(&d, &v, user.cluster));
            let what = format!("{dir}: {own} -> {other}");
            assert_eq!(query(&mut d, &a), Ok(State::Damaged), "{what}");
            assert_eq!(boot(&mut d, &a), Ok(State::Equal), "{what}");
            assert_eq!(file(&mut d, CALIB).unwrap()[12..], a, "{what}");
            assert!(file(&mut d, &path) == before, "{what}");
            assert_eq!(links_from(&d, &v, user.cluster), links, "{what}");
        }
    }
}

/// The FAT links of the three clusters from `c` on.
fn links_from(d: &MemDisk, v: &Volume, c: u16) -> [u16; 3] {
    [0, 1, 2].map(|i| fat_entry(&d.d, v.fat, c + i))
}

/// The other direction: the user's file leads into the copy, or its entry starts there. The
/// clusters stay as they are for the user's file.
#[test]
fn copy_used_by_another_file_moves_away() {
    let a = area();
    for (by_entry, at) in [false, true].into_iter().flat_map(|b| [(b, 0), (b, 1), (b, 2)]) {
        let (mut d, mut buf) = (drive(), [0; SECTOR]);
        boot(&mut d, &a).unwrap();
        let v = Volume::mount(&mut d).unwrap();
        let user = v.create(&mut d, &mut buf, "", "USER.BIN", 1).unwrap();
        let copy = v.lookup(&mut d, CALIB).unwrap().unwrap();
        let shared = copy.cluster + at;
        if by_entry {
            d.d[user.at as usize + 26..][..2].copy_from_slice(&shared.to_le_bytes());
        } else {
            link(&mut d, &v, user.cluster, shared);
        }
        garble(&mut d, &v, copy.cluster);
        let clusters = v.data as usize + (usize::from(copy.cluster) - 2) * SECTOR;
        let (links, bytes) =
            (links_from(&d, &v, copy.cluster), d.d[clusters..][..3 * SECTOR].to_vec());
        let what = format!("entry {by_entry}, cluster {at}");
        assert_eq!(boot(&mut d, &a), Ok(State::Equal), "{what}");
        assert_eq!(links_from(&d, &v, copy.cluster), links, "{what}");
        assert!(d.d[clusters..][..3 * SECTOR] == bytes, "{what}");
        assert_eq!(file(&mut d, CALIB).unwrap()[12..], a, "{what}");
    }
}

/// A chain that runs in a circle through its own clusters, or that starts at no cluster, is nobody
/// else's: the file is made anew.
#[test]
fn circular_chain_of_its_own_is_made_anew() {
    let a = area();
    for to in [Some(0), Some(1), Some(2), None] {
        let mut d = drive();
        boot(&mut d, &a).unwrap();
        let v = Volume::mount(&mut d).unwrap();
        let copy = v.lookup(&mut d, CALIB).unwrap().unwrap();
        garble(&mut d, &v, copy.cluster);
        match to {
            Some(to) => link(&mut d, &v, copy.cluster + 2, copy.cluster + to),
            None => d.d[copy.at as usize + 26..][..2].fill(0xFF),
        }
        assert_eq!(boot(&mut d, &a), Ok(State::Equal), "to {to:?}");
        assert_eq!(file(&mut d, CALIB).unwrap()[12..], a, "to {to:?}");
    }
}
