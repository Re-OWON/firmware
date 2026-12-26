//! Mount + directory walk + lookup + file read on byte-mutated copies of the made-up drive image
//! (testdata/drive.rs); never a panic, every library call reads a bounded number of times (a
//! corrupt chain, a self-linked directory, a host-written BPB must not hang the boot). The image is
//! mutated in place and restored after each round (an undo log), 8 MB are not copied per round.
use super::*;
use crate::test_support::MemDisk;

#[path = "../../testdata/garbage.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "the shared garbage-input test file is loaded by path into this test and into the other crates that run it; one copy is the point (the same file under testdata/)"
)]
mod garbage;

/// Reads one library call may make: every directory walk is bounded by DIR_MAX_ENTRIES slots (one
/// entry read per slot + one FAT read per 16 slots), a file read by its 4 GB size over the buffer
/// given (64 B).
const CALL_READS: u32 = 3 * DIR_MAX_ENTRIES;

/// `MemDisk` that counts the reads of the current call.
struct Counting {
    m: MemDisk,
    reads: u32,
}

impl Disk for Counting {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        assert!(self.reads <= CALL_READS, "{} reads in one call (unbounded walk?)", self.reads);
        self.m.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.m.write_sector(addr, data)
    }
}

/// Every directory of the volume (depth <= 4, at most `*budget` entries looked at in all), files
/// read 64 B.
fn walk(v: &Volume, d: &mut Counting, dir: Dir, depth: u32, budget: &mut u32) {
    let mut found: Vec<Entry> = Vec::new();
    d.reads = 0;
    let _ = v.walk_dir(d, dir, |disk, at| {
        let mut e = [0u8; ENTRY];
        disk.read(at, &mut e)?;
        if e[0] == 0 {
            return Ok(Some(()));
        }
        if e[0] != 0xE5 && found.len() < 64 {
            found.push(Entry::parse(at, &e));
        }
        Ok(None)
    });
    for e in found {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        d.reads = 0;
        if e.is_dir() && e.name[0] != b'.' {
            if depth < 4 {
                walk(v, d, Dir::Cluster(e.cluster), depth + 1, budget);
            }
        } else if e.attr & 0x08 == 0 {
            let mut b = [0u8; 64];
            let _ = v.read(d, &e, 0, &mut b);
            d.reads = 0;
            let _ = v.read(d, &e, e.size / 2, &mut b);
        }
    }
}

#[test]
fn garbage_mount_and_walk() {
    let image = crate::test_drive::drive();
    let mut d = Counting { m: MemDisk::new(image), reads: 0 };
    let v0 = Volume::mount(&mut d).expect("the unmutated drive mounts");
    // The metadata of the volume (boot sectors, FAT, root, the first data clusters) takes most
    // hits.
    let meta_end = (v0.data + 64 * SECTOR as u32) as usize;
    let len = d.m.d.len();
    let mut mounted = 0u32;
    garbage::run("fat mount + walk", 0xFA70_0001, garbage::ROUNDS, |rng, _| {
        let mut undo: Vec<(usize, u8)> = Vec::new();
        for _ in 0..1 + rng.below(8) {
            let at = match rng.below(10) {
                0..=3 => rng.below(meta_end.min(len) as u32) as usize,
                4..=5 => rng.below(512) as usize,
                6 => (v0.fat + rng.below(512)) as usize,
                7 => (v0.root + rng.below(v0.root_entries * ENTRY as u32)) as usize,
                _ => rng.below(len as u32) as usize,
            };
            undo.push((at, d.m.d[at]));
            d.m.d[at] = if rng.chance(3) { *rng.pick(&[0x00, 0xFF, 0xE5]) } else { rng.byte() };
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            d.reads = 0;
            if let Ok(v) = Volume::mount(&mut d) {
                mounted += 1;
                let mut budget = 2000;
                walk(&v, &mut d, Dir::Root, 0, &mut budget);
                for path in ["", "/", "SETTINGS.BIN", "ARB1.CSV", "A/B/C.TXT", "SYSTEM~1/X"] {
                    d.reads = 0;
                    let _ = v.lookup(&mut d, path);
                    d.reads = 0;
                    let _ = v.dir(&mut d, path);
                }
                let mut s = [0u8; SECTOR];
                d.reads = 0;
                let _ = v.largest_free_run(&mut d, &mut s);
            }
        }));
        for (at, b) in undo.into_iter().rev() {
            d.m.d[at] = b;
        }
        if let Err(e) = r {
            std::panic::resume_unwind(e);
        }
    });
    // the garbage must leave most volumes mountable, or the walk below the mount is not exercised
    assert!(mounted > garbage::ROUNDS / 2, "{mounted} of {} rounds mounted", garbage::ROUNDS);
}
