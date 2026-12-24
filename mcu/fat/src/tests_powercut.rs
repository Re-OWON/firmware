//! Power cut at every flash operation of the metadata writes (create, replace, remove, shrink, mkdir): a NOR chip model
//! that loses power inside the k-th erase or page program, then the next boot, then fsck.fat (dosfstools) and a
//! comparison of every file. Allowed after a cut: lost clusters, or a chain longer than its entry; nothing else.
use super::*;
use std::collections::{BTreeMap, HashSet};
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
    /// The first half of the area is done, the rest is as before.
    Half,
    /// In every byte half of the bits are done (an erase or a program works on all cells at the same time).
    Bits,
}
const TORN: [Torn; 3] = [Torn::NotStarted, Torn::Half, Torn::Bits];

/// The serial flash as fw/src/spi_flash.rs `SpiFlash::write_sector` drives it: 4 KB erase to 0xFF, 256-byte page programs
/// that only clear bits, 0xFF pages skipped, read back. After the cut every access fails until `power_on`.
#[derive(Clone)]
struct Chip {
    base: Rc<Vec<u8>>,
    changed: BTreeMap<u32, Rc<Sector>>,
    ops: usize,
    erased: Vec<u32>,
    cut: Option<(usize, Torn)>,
    dead: bool,
}

impl Chip {
    fn new(image: Vec<u8>) -> Chip {
        Chip { base: Rc::new(image), changed: BTreeMap::new(), ops: 0, erased: Vec::new(), cut: None, dead: false }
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
    /// One flash operation: bytes `at..at + new.len()` of the sector at `addr` become `new`, or a torn mix of old and new.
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
                Some(Torn::Half) => if i < new.len() / 2 { n } else { *b },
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
}

/// What the firmware does at boot before anything else touches the drive.
fn boot(_c: &mut Chip) {}

fn content(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed) ^ (i / SECTOR) as u8).collect()
}

fn put_file(c: &mut Chip, v: &Volume, name: &str, data: &[u8]) {
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(c, &mut buf, "", name, data.len() as u32).unwrap();
    for (i, part) in data.chunks(SECTOR).enumerate() {
        buf.fill(0);
        buf[..part.len()].copy_from_slice(part);
        v.write_cluster(c, name, &e, i as u32, &buf).unwrap();
    }
}

const KEEP: (&str, u8, usize) = ("KEEP.CSV", 3, 5000);
const OLD: (&str, u8, usize) = ("OLD.CSV", 9, 3 * SECTOR);

/// The made-up user drive with two more files, after `earlier` pairs of metadata writes.
fn start(gap: u8, earlier: usize) -> Chip {
    let mut image = crate::test_drive::drive();
    image[SECTOR..VOLUME as usize].fill(gap);
    let mut c = Chip::new(image);
    boot(&mut c);
    let v = Volume::mount(&mut c).unwrap();
    for (name, seed, len) in [KEEP, OLD] {
        put_file(&mut c, &v, name, &content(seed, len));
    }
    let mut buf = [0u8; SECTOR];
    for i in 0..earlier {
        if i % 2 == 0 {
            v.create(&mut c, &mut buf, "", "TMP.CSV", 1).unwrap();
        } else {
            v.remove(&mut c, &mut buf, "TMP.CSV").unwrap();
        }
    }
    let mut c = Chip::new(c.image());
    c.power_on();
    c
}

type Op = fn(&mut Chip, &Volume, &mut Sector) -> Result<(), Error<()>>;
/// (name, the path whose entry it changes, the operation)
const OPS: [(&str, &str, Op); 7] = [
    ("create", "NEW.CSV", |c, v, b| v.create_len(c, b, "", "NEW.CSV", 9000).map(drop)),
    ("create in SYSTEM", "SYSTEM/NEW.BIN", |c, v, b| v.create(c, b, "SYSTEM", "NEW.BIN", 1).map(drop)),
    ("replace, new chain", "OLD.CSV", |c, v, b| {
        let (_, old) = v.replace_len(c, b, "OLD.CSV", 5 * SECTOR as u32)?;
        v.free_chain(c, b, old)
    }),
    ("replace, same chain", "OLD.CSV", |c, v, b| v.replace_len(c, b, "OLD.CSV", 2 * SECTOR as u32 + 1).map(drop)),
    ("remove", "OLD.CSV", |c, v, b| v.remove(c, b, "OLD.CSV")),
    ("shrink", "OLD.CSV", |c, v, b| {
        let e = v.lookup(c, "OLD.CSV")?.ok_or(Error::NotFound)?;
        v.shrink_file(c, b, "OLD.CSV", &e, 4100).map(drop)
    }),
    ("mkdir", "NEWDIR", |c, v, b| v.mkdir(c, b, "", "NEWDIR").map(drop)),
];

/// The complaints of fsck.fat -n beyond lost clusters and a chain longer than its entry; empty = the drive is as promised.
fn fsck_complaints(volume: &[u8]) -> String {
    let p = std::env::temp_dir().join(format!("fat_cut_{}_{:?}.img", std::process::id(), std::thread::current().id()));
    std::fs::write(&p, volume).unwrap();
    let out = Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let mut bad = String::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let long_chain = lines.peek().is_some_and(|n| n.contains("cluster chain length is >"));
        let fine = l.starts_with("fsck.fat ")
            || l.starts_with("Reclaimed ")
            || l.starts_with("Leaving filesystem unchanged")
            || l.contains(" files, ")
            || l.trim().is_empty()
            || l.contains("cluster chain length is >")
            || l.trim() == "Truncating file."
            || l.trim() == "Truncating file to"
            || (l.starts_with('/') && long_chain);
        if !fine {
            bad += l;
            bad.push('\n');
        }
    }
    bad
}

/// Everything a cut must leave: the volume mounts, the other files are whole, the entry of the operation is the old or
/// the new one, fsck.fat finds at worst lost clusters. `seen` = volume states checked before.
struct Check<'a> {
    volume: Volume,
    path: &'a str,
    entries: [Option<Entry>; 2],
    seen: HashSet<Vec<(u32, Rc<Sector>)>>,
}

impl Check<'_> {
    fn run(&mut self, c: &Chip) -> Result<(), String> {
        let state: Vec<_> = c.changed.iter().filter(|(&a, _)| a >= VOLUME).map(|(&a, s)| (a, s.clone())).collect();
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
        self.seen.insert(state);
        Ok(())
    }
}

/// Run `op` on `start` with a cut at every flash operation; after each cut boot (with a cut at every flash operation of
/// that boot too), then check. Returns (cut points, cut points inside a boot, the failures).
fn cut_everywhere(name: &str, start: &Chip, path: &str, op: Op) -> (usize, usize, Vec<String>) {
    let mut buf = [0u8; SECTOR];
    let volume = Volume::mount(&mut start.clone()).unwrap();
    let mut done = start.clone();
    op(&mut done, &volume, &mut buf).unwrap();
    let entries = [start, &done].map(|c| volume.lookup(&mut c.clone(), path).unwrap());
    let mut check = Check { volume, path, entries, seen: HashSet::new() };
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
                        failures.push(format!("{name}: cut {k} {torn:?}, boot cut {j} {torn2:?}: {e}"));
                    }
                }
            }
        }
    }
    (cuts, boot_cuts, failures)
}

/// `gap` = the bytes between the partition table and the volume (0xFF = as the stock firmware leaves them).
fn all_operations(gap: u8, earlier: usize) {
    let start = start(gap, earlier);
    let mut failures = Vec::new();
    for (name, path, op) in OPS {
        let (cuts, boot_cuts, mut f) = cut_everywhere(name, &start, path, op);
        println!("{name}: {cuts} cuts, {boot_cuts} cuts inside the next boot, {} failures", f.len());
        failures.append(&mut f);
    }
    assert!(failures.is_empty(), "{} failures, the first: {}", failures.len(), failures[0]);
}

#[test]
fn a_power_cut_costs_lost_clusters_only() {
    all_operations(0xFF, 0);
}
