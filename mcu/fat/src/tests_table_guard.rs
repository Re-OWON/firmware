//! Host tests of the guard for `SYSTEM/TABLE.BIN`. A PC tool (mtools, mkfs.fat) works on a copy of
//! the image; the blocks it changed go through the guard in every order. The verdict and the stored
//! bytes of a block are shown to be the same after every subset of the others, so the state after a
//! subset is the same for all its orders, and TABLE.BIN is looked up in each of these states.
use super::*;
use crate::test_drive::record::TABLE;
use crate::test_support::MemDisk as Mem;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use Verdict::{Pass, Refused, Repaired};

const VOL: usize = 0x3F000;
const FAT_BLOCK: u32 = 64;
const ROOT_BLOCK: u32 = 65;

fn run(cmd: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(cmd).args(args).env("MTOOLS_SKIP_CHECK", "1").stdin(std::process::Stdio::null()).output();
    let out = out.unwrap_or_else(|_| panic!("{cmd} missing (dosfstools, mtools)"));
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

/// Gives `bytes` to `f` as a file and returns its content after it.
fn on_file(bytes: &[u8], f: impl FnOnce(&str)) -> Vec<u8> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let n = NUMBER.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("fat_guard_{}_{n}.img", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    f(p.to_str().unwrap());
    let back = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    back
}

/// The drive after an mtools command on its volume.
fn mtools(drive: &[u8], cmd: &str, args: &[&str]) -> Vec<u8> {
    let vol = on_file(&drive[VOL..], |p| {
        let (ok, text) = run(cmd, &[&["-i", p], args].concat());
        assert!(ok, "{cmd} {args:?}: {text}");
    });
    [&drive[..VOL], &vol].concat()
}

/// Copies `bytes` to `path` of the drive, over an existing file.
fn mcopy(drive: &[u8], path: &str, bytes: &[u8]) -> Vec<u8> {
    let mut after = Vec::new();
    on_file(bytes, |p| after = mtools(drive, "mcopy", &["-D", "o", "-o", p, &format!("::{path}")]));
    after
}

fn content(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect()
}

/// What fsck.fat reports besides unused clusters.
fn findings(drive: &[u8]) -> Vec<String> {
    let mut text = String::new();
    on_file(&drive[VOL..], |p| text = run("fsck.fat", &["-n", p]).1);
    let harmless = |l: &str| {
        l.is_empty() || l.starts_with("fsck.fat ") || l.contains("unused cluster") || l.contains(" files, ") || l.contains("Leaving filesystem unchanged")
    };
    text.lines().map(str::trim).filter(|l| !harmless(l)).map(String::from).collect()
}

fn file(drive: &[u8], path: &str) -> Option<Vec<u8>> {
    let mut m = Mem::new(drive.to_vec());
    let v = Volume::mount(&mut m).ok()?;
    let e = v.lookup(&mut m, path).ok()??;
    let mut b = vec![0; e.size as usize];
    let n = v.read(&mut m, &e, 0, &mut b).ok()?;
    b.truncate(n);
    Some(b)
}

const LOG_LEN: usize = 9000;

/// The user drive with more files: LOG.CSV and the directory SHOTS in the root, NSETUP.BIN and a
/// long name in SYSTEM.
fn drive() -> Vec<u8> {
    let d = mcopy(&crate::test_drive::drive(), "LOG.CSV", &content(1, LOG_LEN));
    let d = mtools(&d, "mmd", &["::SHOTS"]);
    let d = mcopy(&d, "SHOTS/SHOT1.BMP", &content(2, 5000));
    let d = mcopy(&d, "SYSTEM/A long name.txt", &content(4, 100));
    let d = mcopy(&d, "SYSTEM/NSETUP.BIN", &content(3, 8192));
    assert_eq!(findings(&d), [""; 0]);
    d
}

/// Another legal place of everything: SYSTEM is not the first root entry, TABLE.BIN is behind other
/// files and in a high cluster.
fn drive_moved() -> Vec<u8> {
    let mut d = drive();
    let (entry, last) = (0x41000, 0x41000 + 2 * ENTRY);
    assert_eq!(&d[last..last + 5], b"SHOTS");
    let (head, tail) = d.split_at_mut(last);
    head[entry..entry + ENTRY].swap_with_slice(&mut tail[..ENTRY]);
    let table = d[0x45040..0x45060].to_vec();
    // The entries behind it (long name, NSETUP.BIN, the end) move one slot to the front.
    d.copy_within(0x45060..0x45100, 0x45040);
    let at = (0x45040..0x46000).step_by(ENTRY).find(|&a| d[a] == 0).unwrap();
    d[at..at + ENTRY].copy_from_slice(&table);
    d[at + 26..at + 28].copy_from_slice(&513u16.to_le_bytes());
    fat12_set(&mut d[0x40000..0x41000], 3, 0);
    fat12_set(&mut d[0x40000..0x41000], 513, FAT12_EOC);
    d.copy_within(0x46000..0x47000, 0x45000 + 511 * SECTOR);
    d[0x46000..0x47000].fill(0xFF);
    assert_eq!(findings(&d), [""; 0]);
    assert_eq!(file(&d, "SYSTEM/TABLE.BIN").unwrap(), TABLE);
    d
}

/// Judges `after`'s content of `block` on the drive `d`; the content to store with it.
fn judge(guard: &TableGuard, d: &[u8], block: u32, after: &[u8]) -> (Verdict, Vec<u8>) {
    let at = block as usize * SECTOR;
    let mut new: Sector = after[at..at + SECTOR].try_into().unwrap();
    let verdict = guard
        .check(block, &mut new, &mut |a, b: &mut [u8]| {
            b.copy_from_slice(&d[a as usize..a as usize + b.len()]);
            true
        });
    let kept = if verdict == Refused { d[at..at + SECTOR].to_vec() } else { new.to_vec() };
    (verdict, kept)
}

/// Writes the blocks in which `after` differs from `d` through the guard, in every order. The drive
/// after it and the verdict of each block.
fn write_blocks(d: &[u8], after: &[u8]) -> (Vec<u8>, Vec<(u32, Verdict)>) {
    let guard = TableGuard::find(&mut Mem::new(d.to_vec())).unwrap();
    let range = |b: u32| b as usize * SECTOR..(b as usize + 1) * SECTOR;
    let blocks: Vec<u32> = (0..(d.len() / SECTOR) as u32).filter(|&b| d[range(b)] != after[range(b)]).collect();
    let first: Vec<_> = blocks.iter().map(|&b| judge(&guard, d, b, after)).collect();
    // More than 11 blocks: the ones that only pass and are no block of the guard go in together.
    let special: Vec<usize> = (0..blocks.len()).filter(|&i| blocks.len() <= 11 || first[i].0 != Pass || blocks[i] < 70).collect();
    assert!(special.len() <= 13, "{} blocks", special.len());
    let mut m = Mem::new(d.to_vec());
    for others in [false, true] {
        for (i, &b) in blocks.iter().enumerate().filter(|(i, _)| others && !special.contains(i)) {
            m.d[range(b)].copy_from_slice(&first[i].1);
        }
        for written in 0u32..1 << special.len() {
            for (n, &i) in special.iter().enumerate() {
                let kept = if written >> n & 1 == 1 { &first[i].1 } else { &d[range(blocks[i])] };
                m.d[range(blocks[i])].copy_from_slice(kept);
            }
            for (n, &i) in special.iter().enumerate() {
                if written >> n & 1 == 0 {
                    assert_eq!(judge(&guard, &m.d, blocks[i], after), first[i], "block {} after set {written:#b}", blocks[i]);
                }
            }
            assert_eq!(TableGuard::find(&mut m), Some(guard), "set {written:#b}");
            let v = Volume::mount(&mut m).unwrap();
            let e = v.lookup(&mut m, "SYSTEM/TABLE.BIN").unwrap().unwrap();
            let mut b = [0u8; TABLE_BYTES as usize];
            v.read(&mut m, &e, 0, &mut b).unwrap();
            assert!(b == *TABLE, "set {written:#b}");
        }
    }
    (m.d, blocks.iter().zip(&first).map(|(&b, f)| (b, f.0)).collect())
}

/// `write_blocks`, then the drive has TABLE.BIN for the PC's tools too and no finding.
fn guarded(d: &[u8], after: &[u8]) -> (Vec<u8>, Vec<(u32, Verdict)>) {
    let (now, verdicts) = write_blocks(d, after);
    assert_eq!(findings(&now), [""; 0], "{verdicts:?}");
    let mut text = String::new();
    on_file(&now[VOL..], |p| text = run("mdir", &["-b", "-i", p, "::SYSTEM"]).1);
    assert_eq!(text.lines().filter(|l| l.ends_with("/TABLE.BIN")).count(), 1, "{text}");
    (now, verdicts)
}

fn count(verdicts: &[(u32, Verdict)], v: Verdict) -> usize {
    verdicts.iter().filter(|x| x.1 == v).count()
}

fn others_intact(d: &[u8]) {
    assert_eq!(file(d, "LOG.CSV").unwrap(), content(1, LOG_LEN));
    assert_eq!(file(d, "SHOTS/SHOT1.BMP").unwrap(), content(2, 5000));
    assert_eq!(file(d, "SYSTEM/NSETUP.BIN").unwrap(), content(3, 8192));
    assert_eq!(file(d, "SYSTEM/ALONGN~1.TXT").unwrap(), content(4, 100));
}

fn both() -> [Vec<u8>; 2] {
    [drive(), drive_moved()]
}

#[test]
fn a_deleted_table_comes_back() {
    for d in both() {
        let (now, v) = guarded(&d, &mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]));
        assert_eq!((count(&v, Repaired), v.len()), (2, 2), "{v:?}"); // FAT and directory
        assert!(now == d);
    }
}

#[test]
fn a_file_copied_over_the_table_is_dropped() {
    for d in both() {
        for len in [2156, 100, 9000] {
            let (now, v) = guarded(&d, &mcopy(&d, "SYSTEM/TABLE.BIN", &content(9, len)));
            // A copy of the same length on the same cluster shows in its data only.
            assert!(count(&v, Pass) < v.len(), "{v:?}");
            others_intact(&now);
        }
    }
}

#[test]
fn a_renamed_table_keeps_its_name() {
    for d in both() {
        for name in ["OTHER.BIN", "Another long name of the table.bin"] {
            let (now, v) = guarded(&d, &mtools(&d, "mren", &["::SYSTEM/TABLE.BIN", name]));
            assert_eq!((count(&v, Repaired), v.len()), (1, 1), "{v:?}");
            others_intact(&now);
        }
        // Into the root and into another directory: the new entry goes.
        for to in ["::MOVED.BIN", "::SHOTS/MOVED.BIN"] {
            let (now, v) = guarded(&d, &mtools(&d, "mmove", &["::SYSTEM/TABLE.BIN", to]));
            assert_eq!((count(&v, Repaired), v.len()), (2, 2), "{v:?}");
            others_intact(&now);
        }
    }
}

#[test]
fn a_removed_or_renamed_system_directory_stays() {
    for d in both() {
        let (now, v) = guarded(&d, &mtools(&d, "mdeltree", &["::SYSTEM"]));
        assert_eq!(v.iter().find(|x| x.0 == FAT_BLOCK).unwrap().1, Refused);
        assert_eq!(v.iter().find(|x| x.0 == ROOT_BLOCK).unwrap().1, Repaired);
        assert_eq!(file(&now, "LOG.CSV").unwrap(), content(1, LOG_LEN));
        for name in ["OLD", "Old system files"] {
            let (now, v) = guarded(&d, &mtools(&d, "mren", &["::SYSTEM", name]));
            assert_eq!((count(&v, Repaired), v.len()), (1, 1), "{v:?}");
            others_intact(&now);
        }
    }
}

/// SYSTEM moved into another directory: it comes back whole, its ".." entry is not repaired.
#[test]
fn a_system_directory_moved_into_another_one_stays() {
    for d in both() {
        let (now, v) = write_blocks(&d, &mtools(&d, "mmove", &["::SYSTEM", "::SHOTS"]));
        assert_eq!((count(&v, Repaired), v.len()), (2, 3), "{v:?}");
        let found = findings(&now);
        assert!(found.len() == 2 && found[1].starts_with("Invalid '..' entry"), "{found:?}");
        others_intact(&now);
    }
}

/// The parts of a long name directly behind the entry belong to the next file.
#[test]
fn the_long_name_behind_a_repaired_entry_stays() {
    let d = drive();
    assert_eq!((d[0x45060], d[0x45060 + 11]), (0x42, ATTR_LFN));
    let (now, _) = guarded(&d, &mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]));
    assert_eq!(now[0x45060..0x450C0], d[0x45060..0x450C0]);
}

/// TABLE.BIN deleted and written new in another slot and cluster: one entry stays, the old one.
#[test]
fn a_second_entry_of_the_same_name_is_dropped() {
    let d = drive();
    let mut after = mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]);
    let slot = end_slot(&after, 0x45000);
    put_entry(&mut after, 0x45000, slot, b"TABLE   BIN", 700, 2156);
    fat12_set(&mut after[0x40000..0x41000], 700, FAT12_EOC);
    let (now, v) = guarded(&d, &after);
    assert_eq!(count(&v, Repaired), 2, "{v:?}");
    others_intact(&now);
}

/// An entry of the right name, cluster and size that is no directory or no file any more.
#[test]
fn the_kind_of_a_protected_entry_is_kept() {
    let d = drive();
    for (at, kind) in [(0x41000, 0x20), (0x41000, 0x18), (0x45040, 0x30), (0x45040, 0x28)] {
        let mut after = d.clone();
        after[at + 11] = kind;
        assert!(guarded(&d, &after).0 == d);
    }
    // Read-only, hidden, system, archive and the times are free.
    for at in [0x41000, 0x45040] {
        let mut after = d.clone();
        after[at + 11] ^= 0x27;
        after[at + 12..at + 26].fill(1);
        assert_eq!(write_blocks(&d, &after).1, [((at / SECTOR) as u32, Pass)]);
    }
}

#[test]
fn a_volume_label_of_the_same_name_passes() {
    let d = drive();
    let after = mtools(&d, "mlabel", &["::SYSTEM"]);
    let label = after[0x41000..0x45000].chunks(ENTRY).filter(|e| e.starts_with(b"SYSTEM") && e[11] & ATTR_VOLUME != 0);
    assert_eq!(label.count(), 1);
    let (now, v) = write_blocks(&d, &after);
    assert_eq!(count(&v, Pass), v.len(), "{v:?}");
    others_intact(&now);
}

/// mkfs.fat with `args` on the volume (`offset` = VOL) or on the whole drive.
fn mkfs(d: &[u8], offset: usize, args: &[&str]) -> Vec<u8> {
    let made = on_file(&d[offset..], |p| {
        let (ok, text) = run("mkfs.fat", &[args, &[p]].concat());
        assert!(ok, "mkfs.fat {args:?}: {text}");
    });
    [&d[..offset], &made].concat()
}

/// The geometry of the drive's format.
const SAME: [&str; 14] = ["-S", "4096", "-s", "1", "-f", "1", "-r", "512", "-F", "12", "-R", "1", "-h", "63"];

#[test]
fn a_format_leaves_all_files() {
    for d in both() {
        for (offset, args) in [
            (VOL, &["-S", "4096"][..]),
            (VOL, &["-S", "4096", "-F", "12", "-s", "1"]),
            (VOL, &[]),
            (VOL, &SAME),
            (0, &["-I", "-S", "4096"]),
            (0, &["-I"]),
            (0, &["-I", "--mbr=y", "-S", "4096"]),
        ] {
            let after = mkfs(&d, offset, args);
            let (now, v) = guarded(&d, &after);
            assert!(count(&v, Refused) >= 1, "{args:?} {v:?}");
            others_intact(&now);
        }
    }
}

#[test]
fn normal_use_is_neither_repaired_nor_refused() {
    for mut d in both() {
        let start = d.clone();
        let names: Vec<String> = (0..20)
            .map(|i| match i % 4 {
                0 => format!("FILE{i}.CSV"),
                1 => format!("SHOTS/A long picture name {i}.bmp"),
                2 => format!("SYSTEM/PRESET{i}.BIN"),
                _ => format!("Report {i}.txt"),
            })
            .collect();
        let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
        let mut step = |after: Vec<u8>| {
            for b in 0..2048 {
                let at = b as usize * SECTOR;
                if d[at..at + SECTOR] != after[at..at + SECTOR] {
                    assert_eq!(judge(&guard, &d, b, &after).0, Pass, "block {b}");
                }
            }
            d = after.clone();
            after
        };
        let mut now = step(start.clone());
        // Mounted (byte 37 of the boot sector), and a disk signature in block 0.
        now[VOL + 37] = 1;
        now[440..444].copy_from_slice(&[1, 2, 3, 4]);
        now = step(now);
        for (i, name) in names.iter().enumerate() {
            now = step(mcopy(&now, name, &content(i as u8, 700 * i + 1)));
        }
        assert_eq!(findings(&now).iter().filter(|l| !l.to_lowercase().contains("dirty")).count(), 0);
        for (i, name) in names.iter().enumerate() {
            now = step(mcopy(&now, name, &content(i as u8, 300 * i + 1)));
            now = step(mtools(&now, "mdel", &[&format!("::{name}")]));
        }
        now = step(mtools(&now, "mdel", &["::LOG.CSV"]));
        now[VOL + 37] = 0;
        now = step(now);
        assert_eq!(file(&now, "SYSTEM/TABLE.BIN").unwrap(), TABLE);
        // Every block written once more as it is.
        for b in 0..2048 {
            assert_eq!(judge(&guard, &now, b, &now).0, Pass, "block {b}");
        }
    }
}

#[test]
fn geometry_changes_are_refused() {
    let d = drive();
    let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
    let verdict = |at: usize| {
        let mut after = d.clone();
        after[at] ^= 0x41;
        judge(&guard, &d, (at / SECTOR) as u32, &after).0
    };
    for at in 0..SECTOR {
        // Byte 0: boot code with a jump would hide the partition table.
        let fixed = at == 0 || (446..512).contains(&at);
        assert_eq!(verdict(at), if fixed { Refused } else { Pass }, "block 0 byte {at}");
        let fixed = (11..36).contains(&at) || (510..512).contains(&at);
        assert_eq!(verdict(VOL + at), if fixed { Refused } else { Pass }, "boot sector byte {at}");
        assert_eq!(verdict(0x46000 + at), Refused, "data byte {at}");
    }
    // A block that cannot be compared is refused.
    let mut new = [0; SECTOR];
    assert_eq!(guard.check(0, &mut new, &mut |_, _| false), Refused);
}

#[test]
fn a_volume_without_a_partition_table_is_guarded() {
    let d = drive();
    let vol = [&d[VOL..], &vec![0xFF; VOL]].concat();
    let guard = TableGuard::find(&mut Mem::new(vol.clone())).unwrap();
    let mut after = vol.clone();
    after[37] = 1;
    assert_eq!(judge(&guard, &vol, 0, &after).0, Pass);
    after[0] = 0;
    assert_eq!(judge(&guard, &vol, 0, &after).0, Refused);
    let mut after = vol.clone();
    fat12_set(&mut after[SECTOR..2 * SECTOR], 3, 0);
    assert_eq!(judge(&guard, &vol, 1, &after), (Repaired, vol[SECTOR..2 * SECTOR].to_vec()));
}

#[test]
fn no_guard_without_a_complete_table() {
    let find = |d: Vec<u8>| TableGuard::find(&mut Mem::new(d));
    let d = drive();
    assert_eq!(find(mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"])), None);
    assert_eq!(find(mcopy(&d, "SYSTEM/TABLE.BIN", &TABLE[1..])), None);
    assert_eq!(find(mtools(&d, "mdeltree", &["::SYSTEM"])), None);
    let mut freed = d.clone();
    fat12_set(&mut freed[0x40000..0x41000], 2, 0);
    assert_eq!(find(freed), None);
    assert_eq!(find(vec![0xFF; 0x80_0000]), None);
}

// Another file is damaged: one test for each way.

/// An entry in slot `slot` of the directory block at `dir`.
fn put_entry(d: &mut [u8], dir: usize, slot: usize, name: &[u8; 11], cluster: u16, size: usize) {
    let e = Entry { at: 0, name: *name, attr: 0x20, cluster, size: size as u32 };
    d[dir + slot * ENTRY..dir + (slot + 1) * ENTRY].copy_from_slice(&e.encode());
}

fn end_slot(d: &[u8], dir: usize) -> usize {
    (0..128).find(|i| d[dir + i * ENTRY] == 0).unwrap()
}

/// TABLE.BIN deleted, then a new file on its cluster: the new file is not there.
#[test]
fn a_new_file_on_the_freed_cluster_is_lost() {
    let d = drive();
    let mut after = mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]);
    fat12_set(&mut after[0x40000..0x41000], 3, FAT12_EOC);
    let slot = end_slot(&after, 0x41000);
    put_entry(&mut after, 0x41000, slot, b"NEW     BIN", 3, 300);
    after[0x46000..0x47000].copy_from_slice(&content(7, SECTOR));
    let (now, v) = guarded(&d, &after);
    assert_eq!(v.iter().find(|x| x.0 == 70).unwrap().1, Refused);
    assert_eq!(file(&now, "NEW.BIN"), None);
    others_intact(&now);
}

/// TABLE.BIN deleted, then a longer new file with its cluster in the middle: the new file ends in
/// front of that cluster.
#[test]
fn a_new_file_through_the_freed_cluster_is_cut() {
    let d = drive();
    let mut after = mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]);
    for (c, next) in [(700, 3), (3, 701), (701, FAT12_EOC)] {
        fat12_set(&mut after[0x40000..0x41000], c, next);
    }
    let slot = end_slot(&after, 0x41000);
    put_entry(&mut after, 0x41000, slot, b"NEW     BIN", 700, 3 * SECTOR);
    after[0x46000..0x47000].copy_from_slice(&content(7, SECTOR));
    let (now, v) = write_blocks(&d, &after);
    assert_eq!(count(&v, Refused), 1, "{v:?}");
    assert_eq!(findings(&now).iter().filter(|l| l.contains("NEW.BIN")).count(), 1, "{:?}", findings(&now));
    others_intact(&now);
}

/// TABLE.BIN deleted, then a new file in SYSTEM in the free slot of its entry: the new file is not
/// there, and no block is refused.
#[test]
fn a_new_file_in_the_freed_slot_is_lost() {
    let d = drive();
    let mut after = mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]);
    put_entry(&mut after, 0x45000, 2, b"NEW     BIN", 700, 300);
    fat12_set(&mut after[0x40000..0x41000], 700, FAT12_EOC);
    let (now, v) = guarded(&d, &after);
    assert_eq!(count(&v, Refused), 0, "{v:?}");
    assert_eq!(file(&now, "SYSTEM/NEW.BIN"), None);
    others_intact(&now);
}

/// TABLE.BIN deleted, then a new file with a long name whose first part takes the free slot: the
/// new file keeps its short name only.
#[test]
fn a_new_long_name_over_the_freed_slot_is_cut() {
    let d = drive_moved();
    let slot = end_slot(&d, 0x45000) - 1;
    let after = mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]);
    let after = mcopy(&after, "SYSTEM/New file with a long name.txt", &content(7, 300));
    assert_eq!(after[0x45000 + slot * ENTRY + 11], ATTR_LFN);
    let (now, v) = guarded(&d, &after);
    assert_eq!(count(&v, Refused), 0, "{v:?}");
    assert_eq!(file(&now, "SYSTEM/NEWFIL~1.TXT").unwrap(), content(7, 300));
    others_intact(&now);
}

/// SYSTEM removed, then a new file with its cluster in the middle: that FAT is not taken.
#[test]
fn a_chain_through_the_cluster_of_system_is_refused() {
    let d = drive();
    let mut after = mtools(&d, "mdeltree", &["::SYSTEM"]);
    for (c, next) in [(700, 2), (2, FAT12_EOC)] {
        fat12_set(&mut after[0x40000..0x41000], c, next);
    }
    let (_, v) = guarded(&d, &after);
    assert_eq!(v.iter().find(|x| x.0 == FAT_BLOCK).unwrap().1, Refused);
}

/// SYSTEM removed, then other work in the same session: the FAT of the PC is not taken, so a new
/// file has no chain, and an old file that grew keeps its old length of chain.
#[test]
fn files_written_after_a_removal_of_system_are_damaged() {
    let d = drive();
    let mut after = mtools(&d, "mdeltree", &["::SYSTEM"]);
    let slot = end_slot(&after, 0x41000);
    put_entry(&mut after, 0x41000, slot, b"NEW     BIN", 700, 300);
    let grown = (0..slot).find(|i| after[0x41000 + i * ENTRY..].starts_with(b"LOG     CSV")).unwrap();
    let at = 0x41000 + grown * ENTRY;
    let last = Entry::parse(0, &after[at..at + ENTRY]).cluster + 2;
    after[at + 28..at + 32].copy_from_slice(&15000u32.to_le_bytes());
    for (c, next) in [(700, FAT12_EOC), (last, 701), (701, FAT12_EOC)] {
        fat12_set(&mut after[0x40000..0x41000], c, next);
    }
    let (now, v) = write_blocks(&d, &after);
    assert_eq!(v.iter().find(|x| x.0 == FAT_BLOCK).unwrap().1, Refused);
    let text = findings(&now).join("\n");
    assert!(text.contains("NEW.BIN") && text.contains("LOG.CSV"), "{text}");
    // The bytes the old file had are still there.
    let mut m = Mem::new(now);
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, "LOG.CSV").unwrap().unwrap();
    let mut b = vec![0; LOG_LEN];
    v.read(&mut m, &e, 0, &mut b).unwrap();
    assert_eq!(b, content(1, LOG_LEN));
}

/// SYSTEM removed, then a new file on its cluster: the FAT looks as if SYSTEM were there and is
/// taken, so the other files of SYSTEM stay in the list and have lost their clusters.
#[test]
fn a_new_file_on_the_cluster_of_system_damages_the_files_of_system() {
    let d = drive();
    let after = mtools(&d, "mdeltree", &["::SYSTEM"]);
    let after = mcopy(&after, "SHOTS/NEW.BIN", &content(7, 300));
    let (now, v) = write_blocks(&d, &after);
    assert_eq!(v.iter().find(|x| x.0 == FAT_BLOCK).unwrap().1, Repaired);
    assert_eq!(v.iter().find(|x| x.0 == 69).unwrap().1, Refused);
    assert_eq!(file(&now, "SHOTS/NEW.BIN"), None);
    assert!(findings(&now).join("\n").contains("NSETUP.BIN"), "{:?}", findings(&now));
    assert_eq!(file(&now, "LOG.CSV").unwrap(), content(1, LOG_LEN));
}

/// SYSTEM removed, then a new file in the root in the free slot of its entry: the new file is not
/// there.
#[test]
fn a_new_root_file_in_the_slot_of_system_is_lost() {
    let d = drive();
    let mut after = mtools(&d, "mdeltree", &["::SYSTEM"]);
    put_entry(&mut after, 0x41000, 0, b"NEW     BIN", 700, 300);
    fat12_set(&mut after[0x40000..0x41000], 700, FAT12_EOC);
    let (now, _) = guarded(&d, &after);
    assert_eq!(file(&now, "NEW.BIN"), None);
    assert_eq!(file(&now, "LOG.CSV").unwrap(), content(1, LOG_LEN));
}

/// A format of the volume with the drive's own geometry and a volume label: the root block starts
/// with an entry and is taken, so the other files of the root are gone.
#[test]
fn a_format_with_a_label_empties_the_root() {
    let d = drive();
    let (now, v) = guarded(&d, &mkfs(&d, VOL, &[&SAME[..], &["-n", "NEW"]].concat()));
    assert_eq!(v, [(63, Refused), (FAT_BLOCK, Refused), (ROOT_BLOCK, Repaired)]);
    assert_eq!(file(&now, "LOG.CSV"), None);
    assert_eq!(file(&now, "SYSTEM/NSETUP.BIN").unwrap(), content(3, 8192));
}

/// A format with another geometry has its tables in blocks that are file data here, and these are
/// taken: the files on the first clusters lose their content.
#[test]
fn a_format_with_longer_tables_overwrites_the_first_clusters() {
    let d = mcopy(&drive_moved(), "FIRST.BIN", &content(7, SECTOR));
    let (now, v) = write_blocks(&d, &mkfs(&d, VOL, &["-S", "4096", "-r", "2048"]));
    assert!(v.contains(&(63, Refused)) && v.contains(&(70, Pass)), "{v:?}");
    assert_eq!(file(&now, "FIRST.BIN").unwrap(), [0; SECTOR]);
}

/// SYSTEM/TABLE.BIN renamed into a later cluster of a long directory: that block does not show that
/// it is a directory, so the second entry stays and shares the cluster.
#[test]
fn an_entry_in_a_later_directory_cluster_shares_the_cluster() {
    let mut d = drive();
    for i in 0..130 {
        d = mcopy(&d, &format!("SHOTS/F{i}.BIN"), &[1]);
    }
    let (now, _) = write_blocks(&d, &mtools(&d, "mmove", &["::SYSTEM/TABLE.BIN", "::SHOTS/MOVED.BIN"]));
    assert_eq!(file(&now, "SHOTS/MOVED.BIN").unwrap(), TABLE);
    assert!(findings(&now).join("\n").contains("share clusters"), "{:?}", findings(&now));
    others_intact(&now);
}
