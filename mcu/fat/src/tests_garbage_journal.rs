//! Journal replay (`recover`) on journals left by cut writes and then mutated with the record
//! checksum made right again: the target, the slot, the done word, the slot image, the head of the
//! target, the FAT the record's checksum covers, the records before it, and random log sectors. The
//! drive keeps its log and slots across rounds (the metadata sectors are restored after each
//! round). Per replay: no panic, a bounded number of reads and writes, every write inside the
//! journal's own area or on the FAT / a directory sector of the volume (never the partition table,
//! the boot sector or file data), every program inside one 256-byte page.
use super::*;
use crate::crc::crc32;
use std::collections::BTreeSet;
use std::vec::Vec;

#[path = "../../testdata/garbage.rs"]
mod garbage;

pub(crate) const LOG: u32 = 0x1000;
pub(crate) const SLOTS: u32 = 0x2000;
const SLOT_COUNT: u32 = (VOLUME - SLOTS) / SECTOR as u32;
const VOLUME: u32 = 0x3F000;
const FAT: u32 = 0x40000;
const ROOT: u32 = 0x41000;
const ROOT_SECTORS: u32 = 4;
const SYSTEM_DIR: u32 = 0x45000;
const TABLE_DATA: u32 = 0x46000;
const NOT_DONE: u32 = u32::MAX;
/// Reads of one replay: the log scan (64 reads of 64 B), the FAT checksum (128 reads of 32 B), the
/// record, the slot, the head, the mount, the directories of the root and SYSTEM/TABLE.BIN.
const READ_BOUND: u32 = 400;
/// The same on a drive whose root is full or whose chains are rings: the root twice (512 entries),
/// and for each walk of a chain at most one read per cluster.
pub(crate) const READ_BOUND_HOSTILE: u32 = READ_BOUND + 2 * 512 + 2 * 1979;
/// Sector writes of one replay: the FAT copies (1) + the target + the log erase; programs: strike,
/// last byte, done.
const SECTOR_WRITE_BOUND: u32 = 3;
const PROGRAM_BOUND: u32 = 4;

/// NOR flash as the journal drives it: 4 KB erase, programs that only clear bits inside a 256-byte
/// page; a power cut at operation `cut` leaves `torn` bytes of it done, and every later access
/// fails until `power_on`.
pub(crate) struct Flash {
    pub d: Vec<u8>,
    pub read_bound: u32,
    reads: u32,
    sector_writes: u32,
    programs: u32,
    /// Sectors written since the last `forget`.
    touched: BTreeSet<u32>,
    ops: u32,
    cut: Option<(u32, usize)>,
    dead: bool,
}

impl Flash {
    pub fn new(d: Vec<u8>) -> Flash {
        Flash {
            d,
            read_bound: READ_BOUND,
            reads: 0,
            sector_writes: 0,
            programs: 0,
            touched: BTreeSet::new(),
            ops: 0,
            cut: None,
            dead: false,
        }
    }
    fn count_op(&mut self) -> Option<usize> {
        let cut = self.cut.filter(|&(at, _)| at == self.ops).map(|(_, torn)| torn);
        self.ops += 1;
        self.dead |= cut.is_some();
        cut
    }
}

impl Disk for Flash {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        assert!(
            self.reads <= self.read_bound,
            "{} reads in one replay (unbounded loop?)",
            self.reads
        );
        if self.dead {
            return Err(());
        }
        buf.copy_from_slice(self.d.get(addr as usize..addr as usize + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        assert_eq!(addr as usize % SECTOR, 0, "unaligned sector write {addr:#x}");
        if self.dead {
            return Err(());
        }
        let a = addr as usize;
        let cut = self.count_op();
        self.touched.insert(addr);
        self.d[a..a + SECTOR].fill(0xFF);
        let len = cut.unwrap_or(SECTOR).min(SECTOR);
        self.d[a..a + len].copy_from_slice(&data[..len]);
        if cut.is_some() {
            return Err(());
        }
        // only counted for a replay: the writes of the setup are not bounded
        self.sector_writes += 1;
        Ok(())
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if data.is_empty() {
            return Ok(true);
        }
        assert!(
            addr as usize % 256 + data.len() <= 256,
            "program past its page {addr:#x}+{}",
            data.len()
        );
        if self.dead {
            return Err(());
        }
        let cut = self.count_op();
        self.touched.insert(addr - addr % SECTOR as u32);
        let len = cut.unwrap_or(data.len()).min(data.len());
        for (cell, &byte) in self.d[addr as usize..][..len].iter_mut().zip(data) {
            *cell &= byte;
        }
        if cut.is_some() {
            return Err(());
        }
        self.programs += 1;
        Ok(true)
    }
}

/// The record checksum as the journal's header describes it: CRC-32 over the FAT's checksum (0 for
/// the FAT itself), target, slot and image.
fn record_crc(fat: u32, target: u32, slot: u32, image: &[u8]) -> u32 {
    crc32(crc32(crc32(fat, &target.to_le_bytes()), &slot.to_le_bytes()), image)
}

fn fat_crc(d: &[u8], target: u32) -> u32 {
    if target == FAT { 0 } else { crc32(0, &d[FAT as usize..FAT as usize + SECTOR]) }
}

fn put_word(d: &mut [u8], at: usize, value: u32) {
    d[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn word(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().unwrap())
}

/// Number of the record after the last non-blank one of the log.
fn used(d: &[u8]) -> usize {
    d[LOG as usize..LOG as usize + SECTOR]
        .iter()
        .rposition(|&b| b != 0xFF)
        .map_or(0, |i| i / 16 + 1)
}

/// Where a write may land: the journal's own area, or the FAT, a directory sector of the volume.
fn allowed(addr: u32) -> bool {
    (LOG..LOG + SECTOR as u32).contains(&addr)
        || (SLOTS..VOLUME).contains(&addr)
        || (FAT..FAT + SECTOR as u32).contains(&addr)
        || (ROOT..ROOT + ROOT_SECTORS * SECTOR as u32).contains(&addr)
        || (SYSTEM_DIR..SYSTEM_DIR + SECTOR as u32).contains(&addr)
}

/// A valid new content of a metadata sector: the current one with a new entry or two new FAT
/// entries.
fn new_image(rng: &mut garbage::Lcg, d: &[u8], target: u32) -> Sector {
    let mut image: Sector = d[target as usize..target as usize + SECTOR].try_into().unwrap();
    if target == FAT {
        let at = 6 + 3 * rng.below(40) as usize;
        image[at..at + 3].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    } else {
        let at = 32 * (2 + rng.below(20) as usize);
        image[at..at + 11].copy_from_slice(b"NEW     TXT");
        image[at + 11] = 0x20;
    }
    image
}

#[derive(Default, Debug)]
struct Tally {
    open_checked: u32,
    repeated: u32,
    refused_crc: u32,
    errors: u32,
    log_erased: u32,
}

/// 1. A write through the journal that a power cut interrupts (or not), on the pristine metadata
///    sectors.
fn interrupted_meta_write(
    flash: &mut Flash,
    rng: &mut garbage::Lcg,
    pristine: &[u8],
    metadata: [u32; 6],
) {
    for sector in metadata {
        let a = sector as usize;
        flash.d[a..a + SECTOR].copy_from_slice(&pristine[a..a + SECTOR]);
    }
    flash.dead = false;
    if let Ok(volume) = Volume::mount(flash) {
        let target = *rng.pick(&[FAT, ROOT, ROOT, SYSTEM_DIR]);
        let mut image = new_image(rng, &flash.d, target);
        flash.cut = if rng.chance(6) {
            None
        } else {
            Some((rng.below(16), rng.below(SECTOR as u32 + 1) as usize))
        };
        flash.ops = 0;
        flash.reads = 0;
        let _ = volume.write_meta(flash, target, &mut image);
        flash.cut = None;
        flash.dead = false;
    }
}

/// The target word of the record: a sector the journal may serve, one it may not, or none at all.
fn put_random_target(flash: &mut Flash, rng: &mut garbage::Lcg, record: usize) {
    let target = *rng.pick(&[
        FAT,
        ROOT,
        ROOT + 0x1000,
        ROOT + 0x3000,
        SYSTEM_DIR,
        0,
        LOG,
        VOLUME,
        VOLUME - 0x1000,
        ROOT + 7,
        TABLE_DATA,
        TABLE_DATA + 0x1000,
    ]);
    put_word(&mut flash.d, record, target);
}

/// The slot word of the record: at or beside the slot range.
fn put_random_slot(flash: &mut Flash, rng: &mut garbage::Lcg, record: usize) {
    let random = rng.below(SLOT_COUNT);
    let slot = *rng.pick(&[0, 1, SLOT_COUNT - 1, SLOT_COUNT, SLOT_COUNT + 1, u32::MAX, random]);
    put_word(&mut flash.d, record + 4, slot);
}

/// A record made from nothing: this target, this slot, this image, open.
fn put_made_record(flash: &mut Flash, rng: &mut garbage::Lcg) {
    let target = *rng.pick(&[FAT, ROOT, SYSTEM_DIR]);
    let slot = rng.below(SLOT_COUNT);
    let image = new_image(rng, &flash.d, target);
    let slot_at = SLOTS as usize + slot as usize * SECTOR;
    flash.d[slot_at..slot_at + SECTOR].copy_from_slice(&image);
    flash.d[LOG as usize..LOG as usize + SECTOR].fill(0xFF);
    put_word(&mut flash.d, LOG as usize, target);
    put_word(&mut flash.d, LOG as usize + 4, slot);
    put_word(&mut flash.d, LOG as usize + 12, NOT_DONE);
}

/// 2. The mutation of the journal and what it points to; false = the record's checksum is left as
///    the mutation made it.
fn mutate_journal(flash: &mut Flash, rng: &mut garbage::Lcg, pristine: &[u8]) -> bool {
    let mut seal = true;
    for _ in 0..rng.below(4) {
        let last = used(&flash.d).max(1) - 1;
        let record = LOG as usize + 16 * last;
        match rng.below(12) {
            0 => put_random_target(flash, rng, record),
            1 => put_random_slot(flash, rng, record),
            2 => {
                let random = rng.u32();
                let done = *rng.pick(&[NOT_DONE, 0, 0xFFFF_FFFE, 0x7FFF_FFFF, random]);
                put_word(&mut flash.d, record + 12, done);
            }
            3 => {
                let slot = word(&flash.d, record + 4) as usize % SLOT_COUNT as usize;
                let at = (SLOTS as usize) + slot * SECTOR + rng.below(SECTOR as u32) as usize;
                flash.d[at] = rng.byte();
            }
            4 => {
                // the head of the target: struck out, whole, or random
                let target = word(&flash.d, record) as usize;
                if target + 32 <= flash.d.len() {
                    match rng.below(3) {
                        0 => flash.d[target..target + 11].fill(0),
                        1 => flash.d[target..target + 32].copy_from_slice(&rng.bytes(32)),
                        _ => flash.d[target..target + 32]
                            .copy_from_slice(&pristine[FAT as usize..][..32]),
                    }
                }
            }
            5 => {
                let at = FAT as usize + rng.below(SECTOR as u32) as usize;
                flash.d[at] = rng.byte();
            }
            6 => {
                // records before the last one: random words, done or open
                for n in 0..last.min(8) {
                    let at = LOG as usize + 16 * n;
                    flash.d[at..at + 16].copy_from_slice(&rng.bytes(16));
                }
            }
            7 => {
                // a log with foreign bytes behind a blank stretch, or full
                let from = LOG as usize + 16 * (last + 1 + rng.below(40) as usize);
                let len = rng.below(48) as usize;
                if from + len <= LOG as usize + SECTOR {
                    flash.d[from..from + len].copy_from_slice(&rng.bytes(len));
                }
            }
            8 => {
                for n in 0..255 {
                    let at = LOG as usize + 16 * n;
                    flash.d[at..at + 16]
                        .copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF]);
                }
            }
            9 => {
                seal = false;
                let at = LOG as usize + rng.below(SECTOR as u32) as usize;
                flash.d[at] ^= 1 << rng.below(8);
            }
            10 => {
                seal = false;
                flash.d[LOG as usize..LOG as usize + SECTOR].copy_from_slice(&rng.bytes(SECTOR));
            }
            _ => put_made_record(flash, rng),
        }
    }
    seal
}

/// The record's checksum made right again where it still describes a whole record.
fn seal_last_record(flash: &mut Flash) {
    if used(&flash.d) > 0 {
        let record = LOG as usize + 16 * (used(&flash.d) - 1);
        let (target, slot) = (word(&flash.d, record), word(&flash.d, record + 4));
        if slot < SLOT_COUNT && (target as usize) < flash.d.len() {
            let image = &flash.d[SLOTS as usize + slot as usize * SECTOR..][..SECTOR];
            let crc = record_crc(fat_crc(&flash.d, target), target, slot, image);
            put_word(&mut flash.d, record + 8, crc);
        }
    }
}

/// 3. The replay of the mutated journal and its verdicts: the bounds of its writes, where they
///    land, what the tally counts.
fn replay_mutated_journal(flash: &mut Flash, tally: &mut Tally) {
    let before = flash.d[..0x50000].to_vec();
    flash.reads = 0;
    flash.sector_writes = 0;
    flash.programs = 0;
    flash.touched.clear();
    flash.ops = 0;
    flash.cut = None;
    flash.dead = false;
    let record = used(&flash.d).checked_sub(1).map(|n| LOG as usize + 16 * n);
    let open = record.is_some_and(|r| word(&flash.d, r + 12) == NOT_DONE);
    let result = recover(flash, &mut [0u8; SECTOR]);
    match result {
        Ok(true) => tally.open_checked += 1,
        Ok(false) => {}
        Err(_) => tally.errors += 1,
    }
    assert!(
        flash.sector_writes <= SECTOR_WRITE_BOUND && flash.programs <= PROGRAM_BOUND,
        "{} sector writes, {} programs",
        flash.sector_writes,
        flash.programs
    );
    for &sector in &flash.touched {
        assert!(
            allowed(sector),
            "write to {sector:#x}: outside the journal area, the FAT and the directories"
        );
    }
    // an open record whose target is the FAT / a directory and whose checksum is right is repeated
    // onto a broken target
    if matches!(result, Ok(true)) && flash.d[..0x50000] != before[..] {
        tally.repeated += 1;
    }
    if open && matches!(result, Ok(false)) {
        tally.refused_crc += 1;
    }
    tally.log_erased +=
        u32::from(flash.d[LOG as usize..LOG as usize + SECTOR].iter().all(|&b| b == 0xFF));
}

#[test]
fn journal_replay_mutated_and_random() {
    let pristine = crate::test_drive::drive();
    let mut flash = Flash::new(pristine.clone());
    let metadata = [FAT, ROOT, ROOT + 0x1000, ROOT + 0x2000, ROOT + 0x3000, SYSTEM_DIR];
    let mut tally = Tally::default();
    garbage::run("journal replay", 0x70C0_0001, garbage::ROUNDS, |rng, _| {
        interrupted_meta_write(&mut flash, rng, &pristine, metadata);
        let seal = mutate_journal(&mut flash, rng, &pristine);
        if seal {
            seal_last_record(&mut flash);
        }
        replay_mutated_journal(&mut flash, &mut tally);
    });
    std::eprintln!("journal replay tally: {tally:?}");
    assert!(tally.open_checked > 100, "open records accepted: {tally:?}");
    assert!(tally.repeated > 20, "target repaired: {tally:?}");
    assert!(tally.refused_crc > 20, "open records refused: {tally:?}");
}

/// The log with one open record, its checksum right for the drive as it is: `image` for `target`,
/// in slot 0.
pub(crate) fn put_open_record(d: &mut [u8], target: u32, image: &Sector) {
    d[LOG as usize..LOG as usize + SECTOR].fill(0xFF);
    d[SLOTS as usize..SLOTS as usize + SECTOR].copy_from_slice(image);
    let crc = record_crc(fat_crc(d, target), target, 0, image);
    for (i, word) in [target, 0, crc, NOT_DONE].into_iter().enumerate() {
        put_word(d, LOG as usize + 4 * i, word);
    }
}

/// `recover` twice. The second one must find no open record: a boot judges a record once, whatever
/// the verdict.
fn replay_once(d: Vec<u8>) -> Flash {
    let mut flash = Flash::new(d);
    flash.read_bound = READ_BOUND_HOSTILE;
    let _ = recover(&mut flash, &mut [0u8; SECTOR]);
    let after = flash.d.clone();
    (flash.reads, flash.touched) = (0, BTreeSet::new());
    assert_eq!(recover(&mut flash, &mut [0u8; SECTOR]), Ok(false), "the record is still open");
    assert!(flash.d == after && flash.touched.is_empty());
    flash
}

fn sector_of(d: &[u8], addr: u32) -> Sector {
    d[addr as usize..addr as usize + SECTOR].try_into().unwrap()
}

fn cluster(c: u16) -> u32 {
    SYSTEM_DIR + (u32::from(c) - 2) * SECTOR as u32
}

fn put_fat(d: &mut [u8], c: u16, next: u16) {
    fat12_set(&mut d[FAT as usize..FAT as usize + SECTOR], c, next);
}

fn put_dir_entry(d: &mut [u8], at: u32, name: &[u8; 11], first: u16) {
    d[at as usize..at as usize + 32].copy_from_slice(
        &Entry { at, name: *name, attr: ATTR_DIR, cluster: first, size: 0 }.encode(),
    );
}

/// The made-up drive with a file of two clusters in the root (4, 5), a deleted directory (6, reused
/// by nobody) and a second cluster of `SYSTEM` (7), whose first cluster is full.
fn drive_with_files() -> Vec<u8> {
    let mut d = crate::test_drive::drive();
    let file = Entry {
        at: ROOT + 32,
        name: *b"DATA    CSV",
        attr: 0x20,
        cluster: 4,
        size: 2 * SECTOR as u32,
    };
    d[ROOT as usize + 32..][..32].copy_from_slice(&file.encode());
    put_dir_entry(&mut d, ROOT + 64, b"\xE5LD        ", 6);
    for (c, next) in [(4, 5), (5, FAT12_EOC), (2, 7), (7, FAT12_EOC)] {
        put_fat(&mut d, c, next);
    }
    d[cluster(4) as usize..cluster(6) as usize].fill(b'\n'); // no head of a directory sector
    for n in 3..SECTOR as u32 / 32 {
        let e = Entry { at: 0, name: *b"FULL    BIN", attr: 0x20, cluster: 0, size: 0 };
        d[(SYSTEM_DIR + 32 * n) as usize..][..32].copy_from_slice(&e.encode());
    }
    d[cluster(7) as usize..cluster(8) as usize].fill(0);
    d
}

/// A PC writes a record with a right checksum for a cluster that holds no directory. The cluster
/// stays, the record is done.
#[test]
fn a_crafted_record_never_overwrites_file_data() {
    let mut linked = drive_with_files();
    // a directory entry that leads to TABLE.BIN's cluster
    put_dir_entry(&mut linked, ROOT + 96, b"EVIL       ", 3);
    let mut chained = drive_with_files();
    // a directory whose second cluster is TABLE.BIN's
    put_dir_entry(&mut chained, ROOT + 96, b"EVIL       ", 8);
    put_fat(&mut chained, 8, 3);
    let mut ring = drive_with_files();
    for n in 3..512 {
        put_dir_entry(&mut ring, ROOT + 32 * n, b"RING       ", 8);
    }
    put_fat(&mut ring, 8, 9);
    put_fat(&mut ring, 9, 8);
    let image = [0x20; SECTOR];
    let mut written = Vec::new();
    for (name, drive, targets) in [
        (
            "plain",
            drive_with_files(),
            &[
                TABLE_DATA,
                cluster(4),
                cluster(5),
                cluster(6),
                cluster(100),
                cluster(1980),
                cluster(1981),
                FAT - 0x1000,
                ROOT + 7,
                u32::MAX,
            ][..],
        ),
        ("entry to TABLE.BIN", linked, &[TABLE_DATA]),
        ("chain to TABLE.BIN", chained, &[TABLE_DATA]),
        ("ring", ring, &[TABLE_DATA, cluster(5)]),
    ] {
        for &target in targets {
            let mut d = drive.clone();
            put_open_record(&mut d, target, &image);
            let flash = replay_once(d.clone());
            if flash.d[SLOTS as usize..] != d[SLOTS as usize..]
                || flash.d[..LOG as usize] != d[..LOG as usize]
            {
                written.push(std::format!("{name}: {target:#x}"));
            }
        }
    }
    assert!(written.is_empty(), "overwritten: {written:?}");
}

/// What the firmware writes through the journal is still repeated: the FAT, every root sector, both
/// clusters of a directory; struck out, erased, or programmed without the last byte.
#[test]
fn records_of_the_fat_and_directories_are_repeated() {
    let drive = drive_with_files();
    for target in [FAT, ROOT, ROOT + 0x1000, ROOT + 0x2000, ROOT + 0x3000, cluster(2), cluster(7)] {
        let mut image = sector_of(&drive, target);
        if target == FAT {
            image[30..33].fill(0xFF);
        } else {
            image[..32].copy_from_slice(
                &Entry { at: 0, name: *b"NEW     TXT", attr: 0x20, cluster: 0, size: 0 }.encode(),
            );
        }
        for damage in 0..3 {
            let mut d = drive.clone();
            put_open_record(&mut d, target, &image);
            let t = target as usize;
            match damage {
                0 => d[t..t + 11].fill(0),
                1 => d[t..t + SECTOR].fill(0xFF),
                _ => {
                    d[t..t + SECTOR].copy_from_slice(&image);
                    d[t + if target == FAT { 0 } else { 11 }] = 0xFF;
                }
            }
            let flash = replay_once(d.clone());
            assert!(
                sector_of(&flash.d, target) == image,
                "{target:#x}, damage {damage}: not repeated"
            );
            d[t..t + SECTOR].copy_from_slice(&image);
            assert!(
                flash.d[SLOTS as usize..] == d[SLOTS as usize..],
                "{target:#x}, damage {damage}: another sector changed"
            );
        }
    }
}

/// A PC marked the volume dirty in entry 1 of the FAT it wrote after the record was made: that FAT
/// is whole and stays.
#[test]
fn a_fat_with_a_dirty_mark_is_not_overwritten() {
    for mark in [0x80, 0x40, 0xC0] {
        let mut d = drive_with_files();
        let mut image = sector_of(&d, FAT);
        image[30..33].fill(0xFF);
        put_open_record(&mut d, FAT, &image);
        d[FAT as usize + 2] &= !mark;
        assert!(
            replay_once(d.clone()).d[SLOTS as usize..] == d[SLOTS as usize..],
            "mark {mark:#x}"
        );
    }
}

/// Two FAT copies: only the first says which clusters a directory has. The second, half written or
/// with another chain, neither stops a repeat nor makes a cluster a target; and a directory record
/// for another first FAT is not repeated.
#[test]
fn the_first_fat_decides_about_a_directory_cluster() {
    let mut drive = drive_with_files();
    drive.copy_within(FAT as usize..0x80_0000 - SECTOR, FAT as usize + SECTOR);
    drive[VOLUME as usize + 16] = 2;
    let at = |c: u16| cluster(c) + SECTOR as u32;
    let second = FAT as usize + SECTOR;
    drive[second + 9..second + SECTOR].fill(0xFF);
    fat12_set(&mut drive[second..second + SECTOR], 2, 4); // SYSTEM goes on in the file's cluster
    let image = [0x20; SECTOR];
    for (c, repeated) in [(7, true), (4, false)] {
        let mut d = drive.clone();
        put_open_record(&mut d, at(c), &image);
        let flash = replay_once(d.clone());
        assert_eq!(sector_of(&flash.d, at(c)) == image, repeated, "cluster {c}");
    }
    // the second FAT copy itself is no target
    let mut d = drive.clone();
    put_open_record(&mut d, second as u32, &image);
    assert!(replay_once(d.clone()).d[SLOTS as usize..] == d[SLOTS as usize..]);
    // the first FAT half written after the record was made: nothing is repeated
    let mut d = drive;
    put_open_record(&mut d, at(7), &image);
    d[FAT as usize + 9..FAT as usize + SECTOR].fill(0xFF);
    let mut flash = Flash::new(d.clone());
    assert_eq!(recover(&mut flash, &mut [0u8; SECTOR]), Ok(false));
    assert!(flash.d == d);
}
