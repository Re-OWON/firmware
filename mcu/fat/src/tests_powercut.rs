//! Power cut at every flash operation of the metadata writes (create, replace, remove, shrink,
//! mkdir): a NOR chip model that loses power inside the k-th erase or page program, then the next
//! boot, then fsck.fat (dosfstools) and a comparison of every file. Allowed after a cut: lost
//! clusters, or a chain longer than its entry; nothing else.
use super::*;
use std::collections::BTreeMap;
use std::process::Command;
use std::rc::Rc;

use crate::test_drive::record::TABLE;

const PAGE: usize = 256;
const VOLUME: u32 = 0x3F000;

/// What the interrupted flash operation leaves behind.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Torn {
    /// Nothing: the power went before the operation.
    NotStarted,
    /// The first half of the area is done, the rest keeps the old content.
    Half,
    /// In every byte half of the bits are done (an erase or a program works on all cells at the
    /// same time).
    Bits,
}
const TORN: [Torn; 3] = [Torn::NotStarted, Torn::Half, Torn::Bits];

/// The serial flash as drivers/src/drive_flash.rs `SpiFlash::write_sector` drives it: 4 KB erase to
/// 0xFF, 256-byte page programs that only clear bits, 0xFF pages skipped, read back. After the cut
/// every access fails until `power_on`.
#[derive(Clone)]
struct Chip {
    base: Rc<Vec<u8>>,
    changed: BTreeMap<u32, Rc<Sector>>,
    ops: usize,
    erased: Vec<u32>,
    cut: Option<(usize, Torn)>,
    dead: bool,
    /// False: a disk without `Disk::program`.
    journal: bool,
}

impl Chip {
    fn new(image: Vec<u8>) -> Chip {
        Chip {
            base: Rc::new(image),
            changed: BTreeMap::new(),
            ops: 0,
            erased: Vec::new(),
            cut: None,
            dead: false,
            journal: true,
        }
    }
    fn power_on(&mut self) {
        (self.dead, self.cut, self.ops) = (false, None, 0);
        self.erased.clear();
    }
    fn sector(&self, addr: u32) -> Sector {
        match self.changed.get(&addr) {
            Some(s) => **s,
            None => self.base[addr as usize..addr as usize + SECTOR].try_into().unwrap(),
        }
    }
    fn image(&self) -> Vec<u8> {
        let mut d = (*self.base).clone();
        for (&a, s) in &self.changed {
            d[a as usize..a as usize + SECTOR].copy_from_slice(&s[..]);
        }
        d
    }
    /// One flash operation: bytes `at..at + new.len()` of the sector at `addr` become `new`, or a
    /// torn mix of old and new.
    fn operation(&mut self, addr: u32, at: usize, new: &[u8]) -> Result<(), ()> {
        if self.dead {
            return Err(());
        }
        let torn = self.cut.filter(|&(k, _)| k == self.ops).map(|(_, t)| t);
        self.ops += 1;
        let mut s = self.sector(addr);
        for (i, &n) in new.iter().enumerate() {
            let b = &mut s[at + i];
            *b = match torn {
                None => n,
                Some(Torn::NotStarted) => *b,
                Some(Torn::Half) => {
                    if i < new.len() / 2 {
                        n
                    } else {
                        *b
                    }
                }
                Some(Torn::Bits) => (n & 0x55) | (*b & 0xAA),
            };
        }
        self.changed.insert(addr, Rc::new(s));
        self.dead = torn.is_some();
        if self.dead { Err(()) } else { Ok(()) }
    }
    fn erase(&mut self, addr: u32) -> Result<(), ()> {
        assert_eq!(addr as usize % SECTOR, 0, "unaligned erase {addr:#x}");
        self.erased.push(addr);
        self.operation(addr, 0, &[0xFF; SECTOR])
    }
    fn page_program(&mut self, addr: u32, data: &[u8]) -> Result<(), ()> {
        assert!(addr as usize % PAGE + data.len() <= PAGE, "program past its page {addr:#x}");
        let at = addr as usize % SECTOR;
        let sector = addr - at as u32;
        let old = self.sector(sector);
        let new: Vec<u8> = data.iter().zip(&old[at..]).map(|(d, o)| d & o).collect();
        self.operation(sector, at, &new)
    }
}

impl Disk for Chip {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        if self.dead {
            return Err(());
        }
        for (i, b) in buf.iter_mut().enumerate() {
            let a = addr + i as u32;
            let sector = a - a % SECTOR as u32;
            *b = match self.changed.get(&sector) {
                Some(s) => s[(a - sector) as usize],
                None => self.base[a as usize],
            };
        }
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.erase(addr)?;
        for (i, page) in data.chunks(PAGE).enumerate() {
            if page.iter().any(|&b| b != 0xFF) {
                self.page_program(addr + (i * PAGE) as u32, page)?;
            }
        }
        if self.sector(addr) == *data { Ok(()) } else { Err(()) }
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if self.journal && !data.is_empty() {
            self.page_program(addr, data)?;
        }
        Ok(self.journal)
    }
}

/// What the firmware does at boot before anything else touches the drive.
fn boot(c: &mut Chip) {
    let _ = recover(c, &mut [0u8; SECTOR]); // an error = the power cut of the test
}

fn content(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed) ^ (i / SECTOR) as u8).collect()
}

fn put_file(c: &mut Chip, v: &Volume, name: &str, data: &[u8]) {
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(c, &mut buf, "", name, data.len() as u32).unwrap();
    for (i, part) in data.chunks(SECTOR).enumerate() {
        buf.fill(0);
        buf[..part.len()].copy_from_slice(part);
        v.write_block_at(c, name, &e, i as u32, &buf).unwrap();
    }
}

const KEEP: (&str, u8, usize) = ("KEEP.CSV", 3, 5000);
const OLD: (&str, u8, usize) = ("OLD.CSV", 9, 3 * SECTOR);

/// Metadata writes of `start` before the `earlier` ones: FAT and directory for each of its two
/// files.
const START_WRITES: usize = 4;

/// The drive `image` with two more files, after `earlier` further metadata writes.
fn start(image: Vec<u8>, earlier: usize) -> Chip {
    let mut c = Chip::new(image);
    boot(&mut c);
    let v = Volume::mount(&mut c).unwrap();
    for (name, seed, len) in [KEEP, OLD] {
        put_file(&mut c, &v, name, &content(seed, len));
    }
    let mut buf = [0u8; SECTOR];
    for _ in 0..earlier {
        // same chain: one directory write
        v.replace_len(&mut c, &mut buf, KEEP.0, KEEP.2 as u32).unwrap();
    }
    let mut c = Chip::new(c.image());
    c.power_on();
    c
}

type Op = fn(&mut Chip, &Volume, &mut Sector) -> Result<(), Error<()>>;
/// (name, the path whose entry it changes, the operation, the operation's first part where a cut
/// between its parts also leaves the entry of that part)
const OPS: [(&str, &str, Op, Option<Op>); 8] = [
    ("create", "NEW.CSV", |c, v, b| v.create_len(c, b, "", "NEW.CSV", 9000).map(drop), None),
    (
        "create in SYSTEM",
        "SYSTEM/NEW.BIN",
        |c, v, b| v.create(c, b, "SYSTEM", "NEW.BIN", 1).map(drop),
        None,
    ),
    (
        "replace, new chain",
        "OLD.CSV",
        |c, v, b| {
            let (_, old) = v.replace_len(c, b, "OLD.CSV", 5 * SECTOR as u32)?;
            v.free_chain(c, b, old)
        },
        None,
    ),
    (
        "replace, same chain",
        "OLD.CSV",
        |c, v, b| v.replace_len(c, b, "OLD.CSV", 2 * SECTOR as u32 + 1).map(drop),
        None,
    ),
    ("remove", "OLD.CSV", |c, v, b| crate::test_support::remove_path(v, c, b, "OLD.CSV"), None),
    (
        "shrink",
        "OLD.CSV",
        |c, v, b| {
            let e = v.lookup(c, "OLD.CSV")?.ok_or(Error::NotFound)?;
            v.shrink_file(c, b, "", &e, 4100).map(drop)
        },
        None,
    ),
    (
        "replace with a bound, then cut",
        "OLD.CSV",
        |c, v, b| {
            let (e, old) = v.replace_len(c, b, "OLD.CSV", 5 * SECTOR as u32)?;
            v.free_chain(c, b, old)?;
            v.shrink_file(c, b, "", &e, 2 * SECTOR as u32 + 1).map(drop)
        },
        Some(|c, v, b| v.replace_len(c, b, "OLD.CSV", 5 * SECTOR as u32).map(drop)),
    ),
    ("mkdir", "NEWDIR", |c, v, b| v.mkdir(c, b, "", "NEWDIR").map(drop), None),
];

/// The complaints of fsck.fat -n beyond lost clusters and a chain longer than its entry; empty =
/// the drive is as promised.
fn fsck_complaints(volume: &[u8]) -> String {
    let p = std::env::temp_dir().join(format!(
        "fat_cut_{}_{:?}.img",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&p, volume).unwrap();
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let mut bad = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let long_chain =
        |i: usize| lines.get(i).is_some_and(|l| l.contains("cluster chain length is >"));
    for (i, l) in lines.iter().enumerate() {
        let fine = l.starts_with("fsck.fat ")
            || l.starts_with("Reclaimed ")
            || l.starts_with("Leaving filesystem unchanged")
            || l.contains(" files, ")
            || l.trim().is_empty()
            || long_chain(i)
            || (l.starts_with('/') && long_chain(i + 1))
            || (l.trim().starts_with("Truncating file") && i > 0 && long_chain(i - 1));
        if !fine {
            bad += l;
            bad.push('\n');
        }
    }
    bad
}

/// Everything a cut must leave: the volume mounts, the other files are whole, the entry of the
/// operation is the old or the new one, fsck.fat finds at worst lost clusters. `seen` = volume
/// states checked before.
struct Check<'a> {
    volume: Volume,
    path: &'a str,
    entries: Vec<Option<Entry>>,
    seen: Vec<Vec<(u32, Rc<Sector>)>>,
}

impl Check<'_> {
    fn run(&mut self, c: &Chip) -> Result<(), String> {
        let state: Vec<_> =
            c.changed.iter().filter(|(&a, _)| a >= VOLUME).map(|(&a, s)| (a, s.clone())).collect();
        if self.seen.contains(&state) {
            return Ok(());
        }
        let mut c = c.clone();
        let v = Volume::mount(&mut c).map_err(|e| format!("mount: {e:?}"))?;
        if v != self.volume {
            return Err("another volume".into());
        }
        let bad = fsck_complaints(&c.image()[VOLUME as usize..]);
        if !bad.is_empty() {
            return Err(format!("fsck.fat: {bad}"));
        }
        let keep = content(KEEP.1, KEEP.2);
        for (path, data) in [("SYSTEM/TABLE.BIN", TABLE), (KEEP.0, &keep[..])] {
            let e = v.lookup(&mut c, path).ok().flatten().ok_or(format!("{path} lost"))?;
            let mut back = vec![0; data.len()];
            v.read(&mut c, &e, 0, &mut back).map_err(|e| format!("{path}: {e:?}"))?;
            if e.size as usize != data.len() || back != data {
                return Err(format!("{path} changed"));
            }
        }
        let now = v.lookup(&mut c, self.path).map_err(|e| format!("{}: {e:?}", self.path))?;
        if !self.entries.contains(&now) {
            return Err(format!("{} is neither old nor new: {now:?}", self.path));
        }
        self.seen.push(state);
        Ok(())
    }
}

/// Run `op` on `start` with a cut at every flash operation; after each cut boot (with a cut at
/// every flash operation of that boot too), then check. Returns (cut points, cut points inside a
/// boot, the failures).
fn cut_everywhere(
    name: &str,
    start: &Chip,
    path: &str,
    op: Op,
    mid: Option<Op>,
) -> (usize, usize, Vec<String>) {
    let mut buf = [0u8; SECTOR];
    let volume = Volume::mount(&mut start.clone()).unwrap();
    let mut done = start.clone();
    op(&mut done, &volume, &mut buf).unwrap();
    let mut entries: Vec<_> =
        [start, &done].map(|c| volume.lookup(&mut c.clone(), path).unwrap()).into();
    if let Some(first) = mid {
        let mut c = start.clone();
        first(&mut c, &volume, &mut buf).unwrap();
        entries.push(volume.lookup(&mut c, path).unwrap());
    }
    let mut check = Check { volume, path, entries, seen: Vec::new() };
    check.run(start).unwrap();
    check.run(&done).unwrap();
    let (mut cuts, mut boot_cuts, mut failures) = (0, 0, Vec::new());
    for torn in TORN {
        for k in 0..done.ops {
            let mut c = start.clone();
            c.cut = Some((k, torn));
            let _ = op(&mut c, &volume, &mut buf);
            assert!(c.dead, "{name}: operation {k} not reached");
            c.power_on();
            cuts += 1;
            let mut booted = c.clone();
            boot(&mut booted);
            if let Err(e) = check.run(&booted) {
                failures.push(format!("{name}: cut {k} {torn:?}: {e}"));
            }
            for torn2 in TORN {
                for j in 0..booted.ops {
                    let mut c = c.clone();
                    c.cut = Some((j, torn2));
                    boot(&mut c);
                    assert!(c.dead, "{name}: boot operation {j} not reached");
                    c.power_on();
                    boot_cuts += 1;
                    boot(&mut c);
                    if let Err(e) = check.run(&c) {
                        failures
                            .push(format!("{name}: cut {k} {torn:?}, boot cut {j} {torn2:?}: {e}"));
                    }
                }
            }
        }
    }
    (cuts, boot_cuts, failures)
}

fn all_operations(image: Vec<u8>, earlier: usize) {
    let start = start(image, earlier);
    let mut failures = Vec::new();
    for (name, path, op, mid) in OPS {
        let (cuts, boot_cuts, mut f) = cut_everywhere(name, &start, path, op, mid);
        println!(
            "{name}: {cuts} cuts, {boot_cuts} cuts inside the next boot, {} failures",
            f.len()
        );
        failures.append(&mut f);
    }
    assert!(failures.is_empty(), "{} failures, the first: {}", failures.len(), failures[0]);
}

#[test]
fn a_power_cut_costs_lost_clusters_only() {
    all_operations(crate::test_drive::drive(), 0);
}

/// The log of 256 records fills up and is erased inside the operation.
#[test]
fn a_power_cut_around_the_log_erase() {
    for free in 1..=3 {
        // START_WRITES is the real count: `free` records are left, and with one left an operation
        // erases the log
        let mut c = start(crate::test_drive::drive(), 256 - START_WRITES - free);
        let used = c.sector(0x1000).chunks(16).filter(|r| r[..4] != [0xFF; 4]).count();
        assert_eq!(used, 256 - free, "records used before the operation");
        let v = Volume::mount(&mut c).unwrap();
        v.create_len(&mut c, &mut [0u8; SECTOR], "", "NEW.CSV", 9000).unwrap();
        assert_eq!(
            c.erased.contains(&0x1000),
            free < 3,
            "free {free}: the log erase is inside the operation"
        );
        all_operations(crate::test_drive::drive(), 256 - START_WRITES - free);
    }
}

/// Foreign bytes in the gap (a drive partitioned over older content): the boot clears the log.
#[test]
fn a_power_cut_with_foreign_bytes_in_the_gap() {
    for gap in [0x00, 0xA5] {
        let mut image = crate::test_drive::drive();
        image[SECTOR..VOLUME as usize].fill(gap);
        all_operations(image, 0);
    }
}

/// A PC formats the partition with two FAT copies: one record covers both.
#[test]
fn a_power_cut_with_two_fat_copies() {
    let mut image = crate::test_drive::drive();
    let fat = VOLUME as usize + SECTOR;
    image.copy_within(fat..0x80_0000 - SECTOR, fat + SECTOR);
    image[VOLUME as usize + 16] = 2;
    assert_eq!(Volume::mount(&mut Chip::new(image.clone())).unwrap().fats, 2);
    all_operations(image, 0);
}

/// A PC formatted the partition: the default (4 sectors per cluster, two FAT copies) and 2 sectors
/// per cluster.
#[test]
fn a_power_cut_after_a_pc_format() {
    for (name, args) in [("cut_default", &[][..]), ("cut_s2", &["-s", "2"])] {
        let mut c = Chip::new(crate::tests::clusters::formatted(name, false, args));
        crate::tests::clusters::restore_table(&mut c);
        all_operations(c.image(), 0);
    }
}

/// The first entry in the second sector of a directory cluster: that sector is all zeros before.
#[test]
fn a_power_cut_in_the_second_sector_of_a_directory() {
    let mut c = Chip::new(crate::tests::clusters::formatted("cut_dir", false, &[]));
    crate::tests::clusters::restore_table(&mut c);
    let v = Volume::mount(&mut c).unwrap();
    for i in 0..SECTOR / ENTRY - 3 {
        v.create_len(&mut c, &mut [0u8; SECTOR], "SYSTEM", &format!("N{i}"), 1).unwrap();
    }
    let start = start(c.image(), 0);
    let (_, path, op, mid) = OPS[1];
    let mut after = start.clone();
    op(&mut after, &v, &mut [0u8; SECTOR]).unwrap();
    let dir = v.lookup(&mut after, "SYSTEM").unwrap().unwrap().cluster;
    assert_eq!(
        v.lookup(&mut after, path).unwrap().unwrap().at,
        v.cluster_addr(dir) + SECTOR as u32
    );
    let (_, _, failures) = cut_everywhere("second sector", &start, path, op, mid);
    assert!(failures.is_empty(), "{} failures, the first: {}", failures.len(), failures[0]);
}

/// No gap that is surely free = the same flash operations as on a disk without the journal: a
/// superfloppy, a second partition, a partition at another sector.
#[test]
fn other_layouts_are_written_directly() {
    let superfloppy = {
        let mut d = crate::test_drive::drive()[VOLUME as usize..].to_vec();
        d.resize(0x80_0000, 0xFF);
        d
    };
    let mut second = crate::test_drive::drive();
    second[462 + 4] = 1;
    let mut later = crate::test_drive::drive();
    later.copy_within(VOLUME as usize..0x80_0000 - SECTOR, VOLUME as usize + SECTOR);
    later[454] = 64;
    for (layout, image) in
        [("superfloppy", superfloppy), ("second partition", second), ("start 64", later)]
    {
        for (name, _, op, _) in OPS {
            let mut buf = [0u8; SECTOR];
            let [with, without] = [true, false].map(|journal| {
                let mut c = start(image.clone(), 0);
                c.journal = journal;
                boot(&mut c);
                let v = Volume::mount(&mut c).unwrap();
                let before = c.image();
                op(&mut c, &v, &mut buf).unwrap();
                (c.image() != before, c.ops, c.erased.clone(), c.image())
            });
            assert!(with == without && with.0, "{layout}: {name}: the operation wrote");
        }
    }
}

/// A record is used for the write it belongs to only: a finished one, one with another image,
/// target or slot, and one for an address outside the FAT, directories and clusters change nothing
/// at boot.
#[test]
#[expect(
    clippy::redundant_locals,
    reason = "the test patches a copy of the log; the rebinding as mut makes the copy explicit and keeps the unpatched log for the later cases"
)]
fn boot_repeats_an_open_record_only() {
    let mut buf = [0u8; SECTOR];
    let mut c = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut c).unwrap();
    v.mkdir(&mut c, &mut buf, "", "NEWDIR").unwrap();
    let after = c.image();
    let records = c.sector(0x1000);
    let last = records.iter().rposition(|&b| b != 0xFF).unwrap() / 16 * 16;
    // the finished record with its done word set back = the open record of a cut right after the
    // target write
    let mut open = Chip::new(after.clone());
    let mut log = records;
    log[last + 12..last + 16].fill(0xFF);
    open.changed.insert(0x1000, Rc::new(log));
    let target = u32::from_le_bytes(log[last..last + 4].try_into().unwrap());
    assert_eq!(target, v.root);
    assert_eq!(recover(&mut open.clone(), &mut buf), Ok(true));
    let mut finished = Chip::new(after.clone());
    assert_eq!((recover(&mut finished, &mut buf), finished.ops), (Ok(false), 0));
    for at in 0..12 {
        let mut c = open.clone();
        let mut log = log;
        log[last + at] ^= 0x10;
        c.changed.insert(0x1000, Rc::new(log));
        assert_eq!((recover(&mut c, &mut buf), c.ops), (Ok(false), 0), "record byte {at}");
    }
    let slot =
        0x2000 + SECTOR as u32 * u32::from_le_bytes(log[last + 4..last + 8].try_into().unwrap());
    let mut c = open.clone();
    let mut image = c.sector(slot);
    image[77] ^= 1;
    c.changed.insert(slot, Rc::new(image));
    assert_eq!((recover(&mut c, &mut buf), c.ops), (Ok(false), 0), "another image");
    // valid checksum (seeded as recover does), address of the partition table
    let mut c = open.clone();
    let mut log = log;
    log[last..last + 4].fill(0);
    // the seed of a record for a sector other than the FAT is the FAT's crc (journal.rs fat_crc)
    let seed = crc32::crc32(0, &c.sector(v.fat));
    let crc = crc32::crc32(crc32::crc32(seed, &log[last..last + 8]), &c.sector(slot));
    log[last + 8..last + 12].copy_from_slice(&crc.to_le_bytes());
    c.changed.insert(0x1000, Rc::new(log));
    // judged and closed (its done word, one program), the target itself never written
    assert_eq!((recover(&mut c, &mut buf), c.ops), (Ok(true), 1), "target outside the volume");
    assert_eq!(c.sector(0), open.sector(0), "the sector at the target address");
}

/// The wear of the journal: one more sector erase per metadata write, one for the log every 256.
#[test]
fn erases_per_save() {
    let mut buf = [0u8; SECTOR];
    let image = start(crate::test_drive::drive(), 0).image();
    // a CSV export of 5 clusters over an old file of 3: FAT, directory, 5 data clusters, FAT (old
    // chain freed)
    let [with, without] = [true, false].map(|journal| {
        let mut c = Chip::new(image.clone());
        c.journal = journal;
        let v = Volume::mount(&mut c).unwrap();
        let (e, old) = v.replace_len(&mut c, &mut buf, OLD.0, 5 * SECTOR as u32).unwrap();
        for i in 0..5 {
            v.write_block_at(&mut c, OLD.0, &e, i, &[i as u8; SECTOR]).unwrap();
        }
        v.free_chain(&mut c, &mut buf, old).unwrap();
        c.erased.len()
    });
    println!(
        "export of 5 clusters over an old file: {without} erases without, {with} with the journal"
    );
    assert_eq!((without, with), (8, 11));

    let mut c = Chip::new(crate::test_drive::drive());
    let v = Volume::mount(&mut c).unwrap();
    put_file(&mut c, &v, KEEP.0, &content(KEEP.1, KEEP.2));
    c.power_on();
    for _ in 0..256 {
        v.replace_len(&mut c, &mut buf, KEEP.0, KEEP.2 as u32).unwrap();
    }
    assert_eq!(c.erased.len(), 256 + 256 + 1);
    let most = (2..63)
        .map(|s| c.erased.iter().filter(|&&a| a == s * SECTOR as u32).count())
        .max()
        .unwrap();
    assert!(most <= 256usize.div_ceil(61) + 1, "one slot erased {most} times");
}

#[path = "tests_stale.rs"]
mod stale;
