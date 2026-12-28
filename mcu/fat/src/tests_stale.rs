//! A record left open and then the PC: what the PC wrote after the interrupted or refused target
//! write must survive the next start of the app (journal.rs `recover`). The PC writes whole sectors
//! past the journal, only those that differ (drivers/src/msc.rs `write_phase`), and leaves whole
//! directories and FATs.
use super::*;

/// The volume sectors that ever changed, with their content now.
fn volume_state(c: &Chip) -> Vec<(u32, Sector)> {
    c.changed.keys().filter(|&&a| a >= VOLUME).map(|&a| (a, c.sector(a))).collect()
}

fn pc_writes(c: &mut Chip, addr: u32, data: Sector) {
    if c.sector(addr) != data {
        c.changed.insert(addr, Rc::new(data));
    }
}

/// The PC puts the whole volume of `want` on the drive (a repair or its own cached copy).
fn pc_restores(c: &mut Chip, want: &Chip) {
    let addrs: Vec<u32> =
        c.changed.keys().chain(want.changed.keys()).copied().filter(|&a| a >= VOLUME).collect();
    for a in addrs {
        pc_writes(c, a, want.sector(a));
    }
}

/// The sector of the first entry of the directory that holds `path`.
fn dir_of(c: &Chip, v: &Volume, path: &str) -> u32 {
    match path.split_once('/') {
        None => v.root,
        Some((dir, _)) => v.cluster_addr(v.lookup(&mut c.clone(), dir).unwrap().unwrap().cluster),
    }
}

fn free_entry(s: &Sector) -> usize {
    s.chunks(32).position(|e| e[0] == 0).unwrap() * 32
}

type Edit = fn(&mut Sector, &mut Sector);
/// What the PC changes: (name, change of the directory sector and of the FAT).
const EDITS: [(&str, Edit); 8] = [
    ("time of the first entry", |d, _| d[22..26].copy_from_slice(&[0x11, 0x62, 0x98, 0x5D])),
    ("first entry renamed", |d, _| d[..11].copy_from_slice(b"\x8EPC-01~1TXT")),
    ("first entry deleted", |d, _| d[0] = 0xE5),
    ("first entry = a long name", |d, _| {
        let entry: [u8; 32] = d[..32].try_into().unwrap();
        let at = free_entry(d);
        d[at..at + 32].copy_from_slice(&entry);
        d[..32].copy_from_slice(b"Aa\0b\0c\0\0\0\xFF\xFF\x0F\0\x5A\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\0\0\xFF\xFF\xFF\xFF");
    }),
    ("an empty file", |d, _| {
        let at = free_entry(d);
        d[at..at + 12].copy_from_slice(b"PC      TXT ");
    }),
    ("a file of one cluster", |d, fat| {
        let at = free_entry(d);
        d[at..at + 12].copy_from_slice(b"PC      TXT ");
        (d[at + 27], d[at + 28]) = (0x07, 1); // cluster 0x700 = bytes 0xA80, 0xA81
        (fat[0xA80], fat[0xA81]) = (0xFF, 0x0F);
    }),
    ("a file in the last entry", |d, _| {
        d[SECTOR - 32..SECTOR - 20].copy_from_slice(b"PC      TXT ");
    }),
    ("the FAT only", |_, fat| (fat[0xA80], fat[0xA81]) = (0xFF, 0x0F)),
];

/// After `c` has been left with an open record: the PC leaves the volume of before or after the
/// operation plus each edit, then the app starts. Returns (cases, cases whose sectors the start
/// changed).
fn pc_then_start(
    what: &str,
    c: &Chip,
    whole: [&Chip; 2],
    v: &Volume,
    path: &str,
) -> (usize, Vec<String>) {
    let mut lost = Vec::new();
    for (base, want) in ["old", "new"].iter().zip(whole) {
        let dir = dir_of(want, v, path);
        for (edit, f) in EDITS {
            let mut c = c.clone();
            pc_restores(&mut c, want);
            let (mut d, mut fat) = (c.sector(dir), c.sector(v.fat));
            f(&mut d, &mut fat);
            pc_writes(&mut c, dir, d);
            for k in 0..u32::from(v.fats) {
                pc_writes(&mut c, v.fat + k * SECTOR as u32, fat);
            }
            let pc = volume_state(&c);
            boot(&mut c);
            if volume_state(&c) != pc {
                lost.push(format!("{what}: PC on the {base} volume, {edit}: overwritten"));
            }
        }
    }
    (2 * EDITS.len(), lost)
}

fn assert_kept(cases: usize, lost: Vec<String>) {
    println!("{cases} cases, {} overwritten", lost.len());
    assert!(
        cases > 0 && lost.is_empty(),
        "{} of {cases} overwritten, the first: {}",
        lost.len(),
        lost[0]
    );
}

/// Rescue: a power cut at every flash operation, no app code until the PC is done, then the app
/// starts.
#[test]
fn what_the_pc_wrote_in_the_rescue_stays() {
    let mut buf = [0u8; SECTOR];
    let start = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut start.clone()).unwrap();
    let (mut cases, mut lost) = (0, Vec::new());
    for (name, path, op, _) in OPS {
        let mut done = start.clone();
        op(&mut done, &v, &mut buf).unwrap();
        for torn in TORN {
            for k in 0..done.ops {
                let mut c = start.clone();
                c.cut = Some((k, torn));
                let _ = op(&mut c, &v, &mut buf);
                c.power_on();
                let (n, mut l) = pc_then_start(
                    &format!("{name}: cut {k} {torn:?}"),
                    &c,
                    [&start, &done],
                    &v,
                    path,
                );
                cases += n;
                lost.append(&mut l);
            }
        }
    }
    assert_kept(cases, lost);
}

/// A flash that refuses the `nth` sector write to the volume, before or after its erase, and does
/// everything else.
struct Refusing {
    chip: Chip,
    nth: usize,
    erase: bool,
}

impl Disk for Refusing {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.chip.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        if addr >= VOLUME {
            self.nth = self.nth.wrapping_sub(1);
            if self.nth == usize::MAX {
                if self.erase {
                    self.chip.erase(addr)?;
                }
                return Err(());
            }
        }
        self.chip.write_sector(addr, data)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        self.chip.program(addr, data)
    }
}

/// The running app: the flash refuses the target write, the app goes on, the PC changes the drive
/// over USB, the instrument is switched off and on.
#[test]
fn what_the_pc_wrote_after_a_refused_write_stays() {
    type Refused = fn(&mut Refusing, &Volume, &mut Sector) -> Result<(), Error<()>>;
    const OPS: [(&str, &str, Refused); 4] = [
        ("create", "NEW.CSV", |c, v, b| v.create_len(c, b, "", "NEW.CSV", 9000).map(drop)),
        ("create in SYSTEM", "SYSTEM/NEW.BIN", |c, v, b| {
            v.create(c, b, "SYSTEM", "NEW.BIN", 1).map(drop)
        }),
        ("replace", "OLD.CSV", |c, v, b| {
            v.replace_len(c, b, "OLD.CSV", 5 * SECTOR as u32).map(drop)
        }),
        ("remove", "OLD.CSV", |c, v, b| crate::test_support::remove_path(v, c, b, "OLD.CSV")),
    ];
    let mut buf = [0u8; SECTOR];
    let start = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut start.clone()).unwrap();
    let (mut cases, mut lost) = (0, Vec::new());
    for (name, path, op) in OPS {
        let mut done = Refusing { chip: start.clone(), nth: usize::MAX, erase: false };
        op(&mut done, &v, &mut buf).unwrap();
        for (nth, erase) in [(0, false), (0, true), (1, false), (1, true)] {
            let mut c = Refusing { chip: start.clone(), nth, erase };
            assert_eq!(op(&mut c, &v, &mut buf), Err(Error::Disk(())));
            let what = format!("{name}: write {nth} refused, erased {erase}");
            let (n, mut l) = pc_then_start(&what, &c.chip, [&start, &done.chip], &v, path);
            cases += n;
            lost.append(&mut l);
        }
    }
    assert_kept(cases, lost);
}

/// The PC repairs only the FAT (frees the lost clusters of an interrupted create): the entry must
/// not come back and point at free clusters, whatever the cut left of the directory sector.
#[test]
fn no_entry_returns_onto_clusters_the_pc_freed() {
    let mut buf = [0u8; SECTOR];
    let start = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut start.clone()).unwrap();
    let (name, _, op, _) = OPS[0];
    let mut done = start.clone();
    op(&mut done, &v, &mut buf).unwrap();
    let (mut cases, mut lost) = (0, Vec::new());
    for torn in TORN {
        for k in 0..done.ops {
            let mut c = start.clone();
            c.cut = Some((k, torn));
            let _ = op(&mut c, &v, &mut buf);
            c.power_on();
            if c.sector(v.fat) != done.sector(v.fat) || c.sector(v.root) == done.sector(v.root) {
                continue;
            }
            pc_writes(&mut c, v.fat, start.sector(v.fat));
            let pc = volume_state(&c);
            boot(&mut c);
            cases += 1;
            if volume_state(&c) != pc {
                lost.push(format!("{name}: cut {k} {torn:?}, FAT repaired: entry back"));
            }
        }
    }
    assert_kept(cases, lost);
}

/// The other way round: the PC changed another directory and neither the broken sector nor the FAT.
/// The interrupted write is still repeated, the PC's change stays.
#[test]
fn a_broken_sector_is_repeated_beside_a_change_of_the_pc() {
    let mut buf = [0u8; SECTOR];
    let start = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut start.clone()).unwrap();
    let (_, _, op, _) = OPS[0];
    let mut done = start.clone();
    op(&mut done, &v, &mut buf).unwrap();
    let system = dir_of(&start, &v, "SYSTEM/X");
    let mut repeated = 0;
    for torn in TORN {
        for k in 0..done.ops {
            let mut c = start.clone();
            c.cut = Some((k, torn));
            let _ = op(&mut c, &v, &mut buf);
            c.power_on();
            let root = c.sector(v.root);
            if c.sector(v.fat) != done.sector(v.fat)
                || root == start.sector(v.root)
                || root == done.sector(v.root)
            {
                continue;
            }
            let mut d = c.sector(system);
            d[22..26].copy_from_slice(&[0x11, 0x62, 0x98, 0x5D]);
            pc_writes(&mut c, system, d);
            boot(&mut c);
            assert!(c.sector(v.root) == done.sector(v.root), "cut {k} {torn:?}: not repeated");
            assert!(
                c.sector(system) == d && c.sector(v.fat) == done.sector(v.fat),
                "cut {k} {torn:?}"
            );
            repeated += 1;
        }
    }
    println!("{repeated} broken sectors repeated");
    assert!(repeated > 3 * 16);
}

/// An open record with a valid checksum (the FAT included) for an address outside the volume: only
/// its done word is written, so the next boot does not judge it again.
#[test]
fn a_target_outside_the_volume_is_never_written() {
    let mut buf = [0u8; SECTOR];
    let mut c = start(crate::test_drive::drive(), 0);
    let v = Volume::mount(&mut c).unwrap();
    v.mkdir(&mut c, &mut buf, "", "NEWDIR").unwrap();
    let mut log = c.sector(0x1000);
    let last = log.iter().rposition(|&b| b != 0xFF).unwrap() / 16 * 16;
    let slot =
        0x2000 + SECTOR as u32 * u32::from_le_bytes(log[last + 4..last + 8].try_into().unwrap());
    let mut results = Vec::new();
    for target in [v.root, 0, v.base, v.data + v.clusters * SECTOR as u32] {
        log[last..last + 4].copy_from_slice(&target.to_le_bytes());
        let fat = crc32::crc32(0, &c.sector(v.fat));
        let crc = crc32::crc32(crc32::crc32(fat, &log[last..last + 8]), &c.sector(slot));
        log[last + 8..last + 12].copy_from_slice(&crc.to_le_bytes());
        log[last + 12..last + 16].fill(0xFF);
        let mut c = c.clone();
        c.power_on();
        c.changed.insert(0x1000, Rc::new(log));
        let before = c.image();
        results.push((
            recover(&mut c, &mut buf).unwrap(),
            c.ops,
            recover(&mut c, &mut buf).unwrap(),
        ));
        log[last + 12..last + 16].fill(0);
        assert!(
            c.sector(0x1000) == log
                && c.image()[0x2000..] == before[0x2000..]
                && c.image()[..0x1000] == before[..0x1000]
        );
    }
    assert_eq!(results, [(true, 1, false); 4]); // the first: whole
}
