//! Host tests of the guard for `SYSTEM/TABLE.BIN`. A PC tool (mtools, mkfs.fat) works on a copy of
//! the image; the blocks it changed go through the guard in every order. The verdict and the stored
//! bytes of a block are shown to be the same after every subset of the others, so the state after a
//! subset is the same for all its orders, and TABLE.BIN is looked up in each of these states.
use super::*;
use crate::test_drive::record::TABLE;
use crate::test_support::MemDisk as Mem;
use crate::tests_garbage_journal::{Flash, LOG, READ_BOUND_HOSTILE, SLOTS, put_open_record};
use Verdict::{Pass, Refused};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const VOL: usize = 0x3F000;
const FAT_BLOCK: u32 = 64;

fn run(cmd: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(cmd)
        .args(args)
        .env("MTOOLS_SKIP_CHECK", "1")
        .stdin(std::process::Stdio::null())
        .output();
    let out = out.unwrap_or_else(|_| panic!("{cmd} missing (dosfstools, mtools)"));
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
    )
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
        l.is_empty()
            || l.starts_with("fsck.fat ")
            || l.contains("unused cluster")
            || l.contains(" files, ")
            || l.contains("Leaving filesystem unchanged")
    };
    text.lines().map(str::trim).filter(|l| !harmless(l)).map(String::from).collect()
}

fn file_in(m: &mut Mem, path: &str) -> Option<Vec<u8>> {
    let v = Volume::mount(m).ok()?;
    let e = v.lookup(m, path).ok()??;
    let mut b = vec![0; e.size as usize];
    let n = v.read(m, &e, 0, &mut b).ok()?;
    b.truncate(n);
    Some(b)
}

fn file(drive: &[u8], path: &str) -> Option<Vec<u8>> {
    file_in(&mut Mem::new(drive.to_vec()), path)
}

const LOG_LEN: usize = 9000;

/// The user drive with more files: LOG.CSV and the directory SHOTS in the root, NSETUP.BIN and a
/// long name in SYSTEM.
fn drive() -> Vec<u8> {
    filled(crate::test_drive::drive())
}

/// The same files after a PC formatted the partition with `args` and the app restored TABLE.BIN.
fn formatted(args: &[&str]) -> Vec<u8> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let name = format!("guard{}", NUMBER.fetch_add(1, Ordering::Relaxed));
    let mut m = Mem::new(crate::tests::clusters::formatted(&name, false, args));
    crate::tests::clusters::restore_table(&mut m);
    filled(m.d)
}

fn filled(d: Vec<u8>) -> Vec<u8> {
    let d = mcopy(&d, "LOG.CSV", &content(1, LOG_LEN));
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

/// The files the PC's operations in these tests do not name, with their content.
fn others() -> [(&'static str, Vec<u8>); 4] {
    [
        ("LOG.CSV", content(1, LOG_LEN)),
        ("SHOTS/SHOT1.BMP", content(2, 5000)),
        ("SYSTEM/NSETUP.BIN", content(3, 8192)),
        ("SYSTEM/ALONGN~1.TXT", content(4, 100)),
    ]
}

/// The cluster of the file at `path`.
fn cluster_of(d: &[u8], path: &str) -> u16 {
    let mut m = Mem::new(d.to_vec());
    Volume::mount(&mut m).unwrap().lookup(&mut m, path).unwrap().unwrap().cluster
}

/// Judges `after`'s content of `block` on the drive `d`.
fn judge(guard: &TableGuard, d: &[u8], block: u32, after: &[u8]) -> Verdict {
    let at = block as usize * SECTOR;
    let new: Sector = after[at..at + SECTOR].try_into().unwrap();
    guard.check(at as u32, &new, &mut |a, b: &mut [u8]| {
        b.copy_from_slice(&d[a as usize..a as usize + b.len()]);
        true
    })
}

/// What must hold in every state: TABLE.BIN is the same bytes, found by lookup, its FAT entry is
/// the end of the chain, and the files not in `exempt` (named by the PC's operation) are the same.
fn intact(m: &mut Mem, exempt: &[&str], state: &str) {
    assert!(file_in(m, "SYSTEM/TABLE.BIN").as_deref() == Some(TABLE), "TABLE.BIN, {state}");
    let v = Volume::mount(m).unwrap();
    let cluster = v.lookup(m, "SYSTEM/TABLE.BIN").unwrap().unwrap().cluster;
    assert!(v.fat_next(m, cluster).unwrap() >= FAT12_EOC_MIN, "FAT entry, {state}");
    for (name, bytes) in others().iter().filter(|o| !exempt.contains(&o.0)) {
        assert!(file_in(m, name).as_ref() == Some(bytes), "{name}, {state}");
    }
}

/// Writes the blocks in which `after` differs from `d` through the guard: the drive with every
/// subset of the passing blocks and none of the refused ones is `intact` (but for the `exempt`
/// files), the verdict of each block is the same in each, and TABLE.BIN is found. The drive after
/// all passing blocks, and the verdict of each block.
fn write_blocks(d: &[u8], after: &[u8], exempt: &[&str]) -> (Vec<u8>, Vec<(u32, Verdict)>) {
    let guard = TableGuard::find(&mut Mem::new(d.to_vec())).unwrap();
    let range = |b: u32| b as usize * SECTOR..(b as usize + 1) * SECTOR;
    let blocks: Vec<u32> =
        (0..(d.len() / SECTOR) as u32).filter(|&b| d[range(b)] != after[range(b)]).collect();
    let verdicts: Vec<_> = blocks.iter().map(|&b| judge(&guard, d, b, after)).collect();
    // Blocks of the guard (below the data area) or refused are written in every subset; of the
    // others, only more than 11 are written in two groups: none, all.
    let passing: Vec<usize> = (0..blocks.len()).filter(|&i| verdicts[i] == Pass).collect();
    let single: Vec<usize> =
        passing.iter().copied().filter(|&i| passing.len() <= 11 || blocks[i] < 70).collect();
    assert!(single.len() <= 13, "{} blocks", single.len());
    let mut m = Mem::new(d.to_vec());
    for rest in [false, true] {
        for &i in passing.iter().filter(|i| rest && !single.contains(i)) {
            m.d[range(blocks[i])].copy_from_slice(&after[range(blocks[i])]);
        }
        for written in 0u32..1 << single.len() {
            for (n, &i) in single.iter().enumerate() {
                let kept = if written >> n & 1 == 1 { after } else { d };
                m.d[range(blocks[i])].copy_from_slice(&kept[range(blocks[i])]);
            }
            let state = format!("set {written:#b}, rest {rest}");
            for (&b, &v) in blocks.iter().zip(&verdicts) {
                let unwritten = !passing.iter().any(|&i| {
                    blocks[i] == b
                        && (rest && !single.contains(&i)
                            || single
                                .iter()
                                .position(|&s| s == i)
                                .is_some_and(|n| written >> n & 1 == 1))
                });
                if unwritten {
                    assert_eq!(judge(&guard, &m.d, b, after), v, "block {b}, {state}");
                }
            }
            assert_eq!(TableGuard::find(&mut m), Some(guard), "{state}");
            intact(&mut m, exempt, &state);
        }
    }
    (m.d, blocks.into_iter().zip(verdicts).collect())
}

fn count(verdicts: &[(u32, Verdict)], v: Verdict) -> usize {
    verdicts.iter().filter(|x| x.1 == v).count()
}

/// The device's format (two places of the files), and formats of a PC: the default (4 sectors per
/// cluster), 2 and 8.
fn drives() -> [Vec<u8>; 5] {
    [drive(), drive_moved(), formatted(&[]), formatted(&["-s", "2"]), formatted(&["-s", "8"])]
}

/// `write_blocks` with every block refused and nothing written.
fn all_refused(d: &[u8], after: &[u8]) {
    let (now, v) = write_blocks(d, after, &[]);
    assert_eq!(count(&v, Refused), v.len(), "{v:?}");
    assert!(now == d);
}

#[test]
fn a_deleted_table_stays() {
    for d in drives() {
        all_refused(&d, &mtools(&d, "mdel", &["::SYSTEM/TABLE.BIN"]));
    }
}

#[test]
fn a_file_copied_over_the_table_stays() {
    for d in drives() {
        for len in [2156, 100, 9000] {
            let (now, v) = write_blocks(&d, &mcopy(&d, "SYSTEM/TABLE.BIN", &content(9, len)), &[]);
            // A copy of the same length on the same cluster shows in its data only.
            assert!(count(&v, Refused) >= 1, "{v:?}");
            assert_eq!(file(&now, "SYSTEM/TABLE.BIN").unwrap(), TABLE);
        }
    }
}

#[test]
fn a_renamed_table_stays() {
    for d in drives() {
        for name in ["OTHER.BIN", "Another long name of the table.bin"] {
            all_refused(&d, &mtools(&d, "mren", &["::SYSTEM/TABLE.BIN", name]));
        }
    }
}

/// A move into another directory: the entry of SYSTEM is refused, the new entry in the other
/// directory passes and stays on the same cluster; that is the one thing not guarded.
#[test]
fn a_table_moved_into_another_directory_stays() {
    for d in drives() {
        for to in ["::MOVED.BIN", "::SHOTS/MOVED.BIN"] {
            let (now, v) = write_blocks(&d, &mtools(&d, "mmove", &["::SYSTEM/TABLE.BIN", to]), &[]);
            assert_eq!(count(&v, Refused), 1, "{v:?}");
            assert_eq!(file(&now, to.trim_start_matches(':')).unwrap(), TABLE);
            assert!(findings(&now).join("\n").contains("share clusters"), "{:?}", findings(&now));
        }
    }
}

#[test]
fn a_removed_or_moved_system_directory_stays() {
    for d in drives() {
        let root = Volume::mount(&mut Mem::new(d.clone())).unwrap().root / SECTOR as u32;
        let (now, v) = write_blocks(&d, &mtools(&d, "mdeltree", &["::SYSTEM"]), &[]);
        assert_eq!(v.iter().find(|x| x.0 == FAT_BLOCK).unwrap().1, Refused);
        assert_eq!(v.iter().find(|x| x.0 == root).unwrap().1, Refused);
        assert!(now == d);
        all_refused(&d, &mtools(&d, "mren", &["::SYSTEM", "Old system files"]));
        let (now, v) = write_blocks(&d, &mtools(&d, "mmove", &["::SYSTEM", "::SHOTS"]), &[]);
        assert_eq!(v.iter().find(|x| x.0 == root).unwrap().1, Refused);
        assert_eq!(file(&now, "SYSTEM/TABLE.BIN").unwrap(), TABLE);
    }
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
const SAME: [&str; 14] =
    ["-S", "4096", "-s", "1", "-f", "1", "-r", "512", "-F", "12", "-R", "1", "-h", "63"];

/// A format with the drive's geometry and a label changes no file.
#[test]
fn a_format_with_the_same_geometry_stays() {
    for d in drives() {
        let (now, v) = write_blocks(&d, &mkfs(&d, VOL, &[&SAME[..], &["-n", "NEW"]].concat()), &[]);
        assert!(count(&v, Refused) >= 1, "{v:?}");
        assert!(file(&now, "LOG.CSV").is_some());
    }
}

/// A format with other tables or on the whole drive: the PC names every file, so only TABLE.BIN is
/// required. The blocks of the first clusters that pass hold what the PC wrote.
#[test]
fn a_format_with_other_tables_or_of_the_whole_drive_stays() {
    let all = others().map(|o| o.0);
    for d in drives() {
        for (offset, args) in [
            (VOL, &["-S", "4096", "-r", "2048"][..]),
            (VOL, &["-S", "4096"]),
            (VOL, &[]),
            (0, &["-I", "-S", "4096"]),
            (0, &["-I"]),
            (0, &["-I", "--mbr=y", "-S", "4096"]),
        ] {
            let (_, v) = write_blocks(&d, &mkfs(&d, offset, args), &all);
            assert!(count(&v, Refused) >= 1, "{args:?} {v:?}");
        }
    }
}

#[test]
fn normal_use_is_not_refused() {
    for mut d in drives() {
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
                    assert_eq!(judge(&guard, &d, b, &after), Pass, "block {b}");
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
        assert_eq!(
            findings(&now).iter().filter(|l| !l.to_lowercase().contains("dirty")).count(),
            0
        );
        for (i, name) in names.iter().enumerate() {
            now = step(mcopy(&now, name, &content(i as u8, 300 * i + 1)));
            now = step(mtools(&now, "mdel", &[&format!("::{name}")]));
        }
        now = step(mtools(&now, "mdel", &["::LOG.CSV"]));
        now[VOL + 37] = 0;
        now = step(now);
        assert_eq!(file(&now, "SYSTEM/TABLE.BIN").unwrap(), TABLE);
        assert_eq!(
            findings(&now).iter().filter(|l| !l.to_lowercase().contains("dirty")).count(),
            0
        );
    }
}

#[test]
fn geometry_and_entry_changes_are_refused() {
    let d = drive();
    let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
    let verdict = |at: usize, flip: u8| {
        let mut after = d.clone();
        after[at] ^= flip;
        judge(&guard, &d, (at / SECTOR) as u32, &after)
    };
    let refused_if = |fixed: bool| if fixed { Refused } else { Pass };
    for at in 0..SECTOR {
        assert_eq!(verdict(at, 0x41), refused_if((446..512).contains(&at)), "block 0 byte {at}");
        let fixed = (11..36).contains(&at) || (510..512).contains(&at);
        assert_eq!(verdict(VOL + at, 0x41), refused_if(fixed), "boot sector byte {at}");
        assert_eq!(verdict(0x46000 + at, 0x41), Refused, "data byte {at}");
    }
    // The entries of SYSTEM (root) and of the file (SYSTEM): name, cluster and size, and the kind
    // bits; the other attributes and the times are free; so is every other entry of the block. But
    // the first entry of the block keeps what `recover` looks at: the two attribute bits and the
    // cluster's high half that are always 0.
    for entry in [0x41000, 0x45040] {
        for at in entry - entry % SECTOR..entry - entry % SECTOR + SECTOR {
            let head = [11, 20, 21].contains(&(at % SECTOR));
            let fixed =
                head || (entry..entry + 11).contains(&at) || (entry + 26..entry + 32).contains(&at);
            assert_eq!(verdict(at, 0x41), refused_if(fixed), "entry {entry:#x} byte {at:#x}");
        }
        assert_eq!(verdict(entry + 11, 0x10), Refused);
        assert_eq!(verdict(entry + 11, 0x08), Refused);
        assert_eq!(verdict(entry + 11, 0x27), Pass);
        assert_eq!(verdict(entry + 12, 0xFF), Pass);
    }
    // A block that cannot be compared is refused: block 0, boot sector, the entries.
    for block in [0, 63, 65, 69] {
        let new = [0; SECTOR];
        let refused = guard.check(block * SECTOR as u32, &new, &mut |_, _| false);
        assert_eq!(refused, Refused, "block {block}");
    }
}

/// What the guard reads of the flash: nothing for the file's data, whole ranges elsewhere, nothing
/// for a block that holds none of them, up to the last address.
#[test]
fn the_flash_is_read_in_ranges() {
    let d = drive();
    let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
    let reads = |addr: u32, new: &Sector| {
        let mut reads = Vec::new();
        let verdict = guard.check(addr, new, &mut |a, b: &mut [u8]| {
            reads.push((a, b.len()));
            b.copy_from_slice(&d[a as usize..][..b.len()]);
            true
        });
        (verdict, reads)
    };
    // The last byte of the block differs, a free one in every block but the file's.
    let changed = |addr: usize| {
        let mut new: Sector = d[addr..][..SECTOR].try_into().unwrap();
        new[SECTOR - 1] ^= 0x41;
        reads(addr as u32, &new)
    };
    assert_eq!(changed(0x46000), (Refused, vec![]));
    assert_eq!(changed(0), (Pass, vec![(446, 66)]));
    let vol = VOL as u32;
    assert_eq!(changed(VOL), (Pass, vec![(vol + 11, 25), (vol + 510, 2)]));
    let entry = |at| vec![(at, 11), (at + 11, 1), (at + 26, 6)];
    assert_eq!(changed(0x41000), (Pass, entry(0x41000)));
    assert_eq!(changed(0x45000), (Pass, entry(0x45040)));
    for addr in [d.len() as u32, u32::MAX - SECTOR as u32 + 1] {
        assert_eq!(reads(addr, &[0; SECTOR]), (Pass, vec![]), "{addr:#x}");
    }
}

#[test]
fn fat_blocks_that_free_or_link_the_file_are_refused() {
    for d in drives() {
        let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
        let (file, system) = (cluster_of(&d, "SYSTEM/TABLE.BIN"), cluster_of(&d, "SYSTEM"));
        let free = (3..2000)
            .find(|&c| c != file && c != system && fat12_get(&d[0x40000..0x41000], c) == 0)
            .unwrap();
        let verdict = |edit: &[(u16, u16)]| {
            let mut after = d.clone();
            for &(c, next) in edit {
                fat12_set(&mut after[0x40000..0x41000], c, next);
            }
            judge(&guard, &d, FAT_BLOCK, &after)
        };
        assert_eq!(verdict(&[(free, FAT12_EOC)]), Pass); // a new file
        assert_eq!(verdict(&[(file, 0)]), Refused); // the file is freed
        assert_eq!(verdict(&[(file, free)]), Refused); // the file gets a second cluster
        assert_eq!(verdict(&[(system, 0)]), Refused); // SYSTEM is freed
        assert_eq!(verdict(&[(free, file)]), Refused); // a chain leads to the file
        assert_eq!(verdict(&[(free, system)]), Refused); // a chain leads to SYSTEM
    }
}

#[test]
fn a_volume_without_a_partition_table_is_guarded() {
    let d = drive();
    let vol = [&d[VOL..], &vec![0xFF; VOL]].concat();
    let guard = TableGuard::find(&mut Mem::new(vol.clone())).unwrap();
    let mut after = vol.clone();
    after[37] = 1;
    assert_eq!(judge(&guard, &vol, 0, &after), Pass);
    after[12] ^= 1;
    assert_eq!(judge(&guard, &vol, 0, &after), Refused);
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
    assert!(find(freed).is_some()); // the PC can still overwrite the directory
    assert_eq!(find(vec![0xFF; 0x80_0000]), None);
}

/// A drive whose lookup of TABLE.BIN reads four directory blocks: `SYSTEM` is in the second block
/// of the root, TABLE.BIN in the second block of `SYSTEM`'s first cluster, and the root starts with
/// a deleted entry.
fn drive_deep() -> Vec<u8> {
    let mut d = formatted(&["-s", "2"]);
    let (v, system, table) = places(&d);
    let mut deleted = [0; ENTRY];
    deleted[..12].copy_from_slice(b"\xE5LD        \x20");
    for (from, start) in [(system, v.root), (table, table - table % SECTOR as u32)] {
        let (from, start) = (from as usize, start as usize);
        let moved = d[from..from + ENTRY].to_vec();
        d[from] = FREE;
        for at in (start..start + SECTOR + 2 * ENTRY)
            .step_by(ENTRY)
            .filter(|at| at - start >= SECTOR || d[*at] == 0)
            .collect::<Vec<_>>()
        {
            d[at..at + ENTRY].copy_from_slice(&deleted);
        }
        d[start + SECTOR + ENTRY..][..ENTRY].copy_from_slice(&moved);
        d[start + SECTOR + 2 * ENTRY..start + 2 * SECTOR].fill(0);
    }
    // The first entry of the root (a label, or a file that goes behind SYSTEM) is a deleted one.
    let root = v.root as usize;
    let first = d[root..root + ENTRY].to_vec();
    d[root..root + ENTRY].copy_from_slice(&deleted);
    if first[0] != FREE {
        d[root + SECTOR + 2 * ENTRY..][..ENTRY].copy_from_slice(&first);
    }
    assert_eq!(findings(&d), [""; 0]);
    intact(&mut Mem::new(d.clone()), &[], "deep");
    d
}

/// The volume, and the addresses of the entries of `SYSTEM` and of TABLE.BIN.
fn places(d: &[u8]) -> (Volume, u32, u32) {
    let mut m = Mem::new(d.to_vec());
    let v = Volume::mount(&mut m).unwrap();
    let mut at = |path| v.lookup(&mut m, path).unwrap().unwrap().at;
    let (system, table) = (at("SYSTEM"), at("SYSTEM/TABLE.BIN"));
    (v, system, table)
}

/// A PC makes the journal hold an open record of `image` for the block at `target`, and then
/// changes the bytes of the block at `edit` so that the next boot takes it for a write of our own
/// that a power cut interrupted. The PC is stopped at the first refusal. The drive after that boot.
fn boot_after_crafted_record(
    d: &[u8],
    target: u32,
    edit: &[(usize, u8)],
    image: &Sector,
) -> Vec<u8> {
    let guard = TableGuard::find(&mut Mem::new(d.to_vec())).unwrap();
    let mut after = d.to_vec();
    put_open_record(&mut after, target, image);
    for &(at, byte) in edit {
        after[target as usize + at] = byte;
    }
    let mut flash = Flash::new(d.to_vec());
    flash.read_bound = READ_BOUND_HOSTILE;
    for at in [LOG, SLOTS, target] {
        if judge(&guard, &flash.d, at / SECTOR as u32, &after) == Refused {
            break;
        }
        flash.d[at as usize..at as usize + SECTOR]
            .copy_from_slice(&after[at as usize..at as usize + SECTOR]);
    }
    recover(&mut flash, &mut [0; SECTOR]).unwrap();
    flash.d
}

/// The state of TABLE.BIN on the drive `d`: "" = whole, found, its cluster in use.
fn table_fault(d: &[u8]) -> &'static str {
    let mut m = Mem::new(d.to_vec());
    let Some(v) = Volume::mount(&mut m).ok() else { return "no volume" };
    match v.lookup(&mut m, "SYSTEM/TABLE.BIN") {
        Ok(Some(e)) if v.fat_next(&mut m, e.cluster).unwrap() < FAT12_EOC_MIN => {
            "its cluster is free"
        }
        Ok(Some(_)) if file(d, "SYSTEM/TABLE.BIN").as_deref() != Some(TABLE) => "other content",
        Ok(Some(_)) => "",
        _ => "not found",
    }
}

#[test]
fn a_fat_head_broken_for_a_crafted_record_keeps_the_table() {
    let mut faults = Vec::new();
    for (n, d) in drives().into_iter().chain([drive_deep()]).enumerate() {
        let fat = places(&d).0.fat;
        let mut image: Sector = d[fat as usize..fat as usize + SECTOR].try_into().unwrap();
        fat12_set(&mut image, cluster_of(&d, "SYSTEM/TABLE.BIN"), 0);
        for edit in
            [&[(0, 0), (1, 0)][..], &[(0, 0), (1, 0), (2, 0)], &[(0, 0xFF)], &[(1, 0)], &[(2, 0)]]
        {
            let fault = table_fault(&boot_after_crafted_record(&d, fat, edit, &image));
            if !fault.is_empty() {
                faults.push(std::format!("drive {n}, {edit:x?}: {fault}"));
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// Every directory block that the lookup of TABLE.BIN reads: its first entry zeroed, or made one
/// that no PC writes.
#[test]
fn a_directory_head_broken_for_a_crafted_record_keeps_the_table() {
    let zeroed: Vec<(usize, u8)> = (0..ENTRY).map(|i| (i, 0)).collect();
    let mut image = [0; SECTOR];
    image[..12].copy_from_slice(b"EVIL       \x20");
    let mut faults = Vec::new();
    for (n, d) in drives().into_iter().chain([drive_deep()]).enumerate() {
        let (v, system, table) = places(&d);
        let first = v.cluster_addr(cluster_of(&d, "SYSTEM"));
        for target in (v.root..=system).chain(first..=table).filter(|a| a % SECTOR as u32 == 0) {
            for edit in [&zeroed[..], &[(0, 0)], &[(11, 0xFF)], &[(20, 1)], &[(5, 1)]] {
                let fault = table_fault(&boot_after_crafted_record(&d, target, edit, &image));
                if !fault.is_empty() {
                    faults.push(std::format!(
                        "drive {n}, block {target:#x}, {} bytes from {:?}: {fault}",
                        edit.len(),
                        edit[0]
                    ));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// The zeroed first entry of `SYSTEM` alone hides the file, and the file's own cluster is then a
/// target of the journal through any directory entry that leads there.
#[test]
fn a_hidden_table_is_not_overwritten() {
    let mut d = drive();
    let (v, _, table) = places(&d);
    let system = table - table % SECTOR as u32;
    let data = v.cluster_addr(cluster_of(&d, "SYSTEM/TABLE.BIN"));
    let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
    let mut after = d.clone();
    let free = (v.root as usize..).step_by(ENTRY).find(|&a| d[a] == 0).unwrap();
    let evil = Entry {
        at: 0,
        name: *b"EVIL       ",
        attr: ATTR_DIR,
        cluster: cluster_of(&d, "SYSTEM/TABLE.BIN"),
        size: 0,
    };
    after[free..free + ENTRY].copy_from_slice(&evil.encode());
    after[system as usize..system as usize + ENTRY].fill(0);
    put_open_record(&mut after, data, &[0x20; SECTOR]);
    for at in [v.root, LOG, SLOTS, system] {
        if judge(&guard, &d, at / SECTOR as u32, &after) == Refused {
            break;
        }
        d[at as usize..at as usize + SECTOR]
            .copy_from_slice(&after[at as usize..at as usize + SECTOR]);
    }
    let hidden = table_fault(&d);
    let mut flash = Flash::new(d);
    flash.read_bound = READ_BOUND_HOSTILE;
    recover(&mut flash, &mut [0; SECTOR]).unwrap();
    let kept = flash.d[data as usize..].starts_with(TABLE);
    assert!(hidden.is_empty() && kept, "before the boot: {hidden:?}, content kept: {kept}");
}

/// A zero as the first byte of any entry in front of `SYSTEM` (root) or TABLE.BIN (`SYSTEM`), in
/// the block of that entry or in an earlier one, hides the file for `lookup`; the guard refuses it.
/// A deleted mark (byte 0xE5) in its place passes.
#[test]
fn a_zero_in_a_later_entry_in_front_of_the_file_is_refused() {
    let mut faults = Vec::new();
    for (n, d) in drives().into_iter().chain([drive_deep()]).enumerate() {
        let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
        let (v, system, table) = places(&d);
        let first = v.cluster_addr(cluster_of(&d, "SYSTEM"));
        for at in (v.root..system)
            .chain(first..table)
            .filter(|a| a % ENTRY as u32 == 0 && d[*a as usize] != 0)
        {
            for (mark, hides) in [(0, true), (FREE, false)] {
                let mut after = d.clone();
                after[at as usize] = mark;
                let block = at / SECTOR as u32;
                let verdict = judge(&guard, &d, block, &after);
                let mut written = d.clone();
                if verdict == Pass {
                    let b = block as usize * SECTOR;
                    written[b..b + SECTOR].copy_from_slice(&after[b..b + SECTOR]);
                }
                let fault = table_fault(&written);
                if hides && (verdict != Refused || !fault.is_empty()) || !hides && verdict != Pass {
                    faults.push(std::format!(
                        "drive {n}, entry {at:#x}, mark {mark:#x}: {verdict:?}, {fault}"
                    ));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// What some systems do while a volume is mounted: the top two bits of FAT entry 1 say "in use" and
/// "disk errors".
#[test]
fn a_dirty_mark_in_the_fat_passes() {
    for d in drives().into_iter().chain([drive_deep()]) {
        let fat = places(&d).0.fat as usize;
        for mark in [0x80, 0x40, 0xC0] {
            let mut dirty = d.clone();
            dirty[fat + 2] &= !mark;
            let (now, v) = write_blocks(&d, &dirty, &[]);
            assert_eq!(v, [(FAT_BLOCK, Pass)]);
            assert!(now == dirty);
            assert_eq!(write_blocks(&dirty, &d, &[]).1, [(FAT_BLOCK, Pass)]);
        }
    }
}

/// A label goes into the first free entry of the root, also when that is the first one of a block,
/// and is changed there.
#[test]
fn a_new_volume_label_passes() {
    for (n, d) in drives().into_iter().chain([drive_deep()]).enumerate() {
        let mut now = d;
        for label in ["SCOPE", "MY DRIVE 2"] {
            let after = mtools(&now, "mlabel", &[&std::format!("::{label}")]);
            let v = write_blocks(&now, &after, &[]).1;
            assert!(!v.is_empty() && count(&v, Refused) == 0, "drive {n}, {label}: {v:?}");
            let root = places(&after).0.root as usize;
            let at = (root..root + 2 * SECTOR)
                .step_by(ENTRY)
                .find(|&a| after[a..].starts_with(label.as_bytes()))
                .unwrap();
            assert!(
                after[at + 11] & ATTR_VOLUME != 0 && (n != 5 || at == root),
                "drive {n}, {label}: {at:#x}"
            );
            now = after;
        }
    }
}

/// A fault of the FAT that exists when the PC attached: the PC copies files and may repair the
/// fault, but it cannot make a new one, and the file's bytes stay.
#[test]
fn a_fat_fault_from_before_does_not_stop_the_pc() {
    for d in drives() {
        let (table, system) = (cluster_of(&d, "SYSTEM/TABLE.BIN"), cluster_of(&d, "SYSTEM"));
        let v = Volume::mount(&mut Mem::new(d.clone())).unwrap();
        let data = v.cluster_addr(table) / SECTOR as u32;
        let free: Vec<u16> = (3..v.clusters as u16)
            .filter(|&c| fat12_get(&d[0x40000..0x41000], c) == 0)
            .take(3)
            .collect();
        let faults = [
            ("marked free", vec![(table, 0)]),
            ("two clusters", vec![(table, free[0]), (free[0], FAT12_EOC)]),
            ("a chain leads to the file", vec![(free[0], table)]),
            ("a chain leads to SYSTEM", vec![(free[0], system)]),
        ];
        for (what, fault) in faults {
            let edit = |d: &[u8], entries: &[(u16, u16)]| {
                let mut d = d.to_vec();
                for &(c, next) in entries {
                    fat12_set(&mut d[0x40000..0x41000], c, next);
                }
                d
            };
            let d = edit(&d, &fault);
            let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
            let verdict = |after: Vec<u8>| judge(&guard, &d, FAT_BLOCK, &after);
            assert_eq!(verdict(edit(&d, &[(free[1], FAT12_EOC)])), Pass, "{what}: a new file");
            assert_eq!(
                verdict(edit(&d, &[(table, FAT12_EOC), (free[0], 0)])),
                Pass,
                "{what}: repair"
            );
            assert_eq!(verdict(edit(&d, &[(table, free[2])])), Refused, "{what}: another chain");
            assert_eq!(verdict(edit(&d, &[(free[2], table)])), Refused, "{what}: another link");
            assert_eq!(verdict(edit(&d, &[(system, 0)])), Refused, "{what}: SYSTEM freed");
            assert_eq!(judge(&guard, &d, data, &vec![0; d.len()]), Refused, "{what}");
        }
    }
}

/// The FAT marks the cluster of `SYSTEM` free, that of the file too or not: a PC takes it for a new
/// file. It cannot overwrite the directory with that file, and it may repair the FAT.
#[test]
fn a_directory_marked_free_is_not_overwritten() {
    for (n, d) in drives().into_iter().enumerate() {
        let (table, system) = (cluster_of(&d, "SYSTEM/TABLE.BIN"), cluster_of(&d, "SYSTEM"));
        let edit = |d: &[u8], entries: &[(u16, u16)]| {
            let mut d = d.to_vec();
            for &(c, next) in entries {
                fat12_set(&mut d[0x40000..0x41000], c, next);
            }
            d
        };
        for table_next in [FAT12_EOC, 0] {
            let what = format!("drive {n}, table {table_next:#x}");
            let d = edit(&d, &[(system, 0), (table, table_next)]);
            let mut m = Mem::new(d.clone());
            let v = Volume::mount(&mut m).unwrap();
            let guard = TableGuard::find(&mut m).unwrap_or_else(|| panic!("{what}: no guard"));
            let free = (3..v.clusters as u16)
                .find(|&c| ![system, table].contains(&c) && fat12_get(&d[0x40000..], c) == 0)
                .unwrap();
            let fat = |entries: &[(u16, u16)]| judge(&guard, &d, FAT_BLOCK, &edit(&d, entries));
            let repaired = [(system, FAT12_EOC), (table, FAT12_EOC)];
            assert_eq!(fat(&repaired), Pass, "{what}: repair");
            assert_eq!(fat(&[(free, FAT12_EOC)]), Pass, "{what}: a new file elsewhere");
            assert_eq!(fat(&[(free, system)]), Refused, "{what}: a chain leads to SYSTEM");
            assert_eq!(fat(&[(free, table)]), Refused, "{what}: a chain leads to the file");
            // The cluster of the directory as the first one of a new file: its bytes are refused.
            let at = v.cluster_addr(system) as usize;
            let mut after = d.clone();
            after[at..at + SECTOR].copy_from_slice(&content(7, SECTOR));
            assert_eq!(judge(&guard, &d, (at / SECTOR) as u32, &after), Refused, "{what}");
            // After the repair the mark cannot come back.
            let now = edit(&d, &repaired);
            assert_eq!(judge(&guard, &now, FAT_BLOCK, &d), Refused, "{what}: freed again");
            // What a PC writes for a new file, in any order.
            if table_next == FAT12_EOC {
                let verdicts = write_blocks(&d, &mcopy(&d, "NEW.BIN", &content(8, 9000)), &[]).1;
                assert!(count(&verdicts, Pass) > 0, "{what}: {verdicts:?}");
            }
        }
    }
}

/// The first byte of block 0 tells `mount` whether a boot sector or a partition table is there: a
/// change hides the volume.
#[test]
fn block_0_stays_the_kind_of_sector_it_is() {
    let parted = drive();
    let whole_drive = [&parted[VOL..], &vec![0xFF; VOL]].concat();
    for (d, is_boot_sector) in [(parted, false), (whole_drive, true)] {
        let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
        for first in 0..=255u8 {
            let mut after = d.clone();
            after[0] = first;
            let same_kind = matches!(first, 0xEB | 0xE9) == is_boot_sector;
            let want = if same_kind { Pass } else { Refused };
            assert_eq!(judge(&guard, &d, 0, &after), want, "first byte {first:#x}");
            if want == Pass {
                assert!(TableGuard::find(&mut Mem::new(after)) == Some(guard));
            }
        }
    }
}

/// `fsck.fat -a` on the drive `d`: it repairs it, and the verdict of each block it writes.
fn fsck_repair(d: &[u8]) -> (Vec<u8>, Vec<Verdict>) {
    let vol = on_file(&d[VOL..], |p| drop(run("fsck.fat", &["-a", p])));
    let after = [&d[..VOL], &vol].concat();
    let guard = TableGuard::find(&mut Mem::new(d.to_vec()));
    let changed = (0..d.len() / SECTOR).filter(|b| {
        let at = b * SECTOR;
        d[at..at + SECTOR] != after[at..at + SECTOR]
    });
    let verdicts = changed.map(|b| guard.map_or(Pass, |g| judge(&g, d, b as u32, &after)));
    let verdicts = verdicts.collect();
    (after, verdicts)
}

/// Room that a power cut in a save left without a file comes back with a check on the PC, which
/// makes a file of it, and the delete of that file: the guard refuses no block of either. A refusal
/// would end every write of the PC, and the room stayed lost.
#[test]
fn a_check_on_the_pc_gives_a_lost_chain_back() {
    for good in drives() {
        let v = places(&good).0;
        let is_free = |c: &u16| fat12_get(&good[v.fat as usize..], *c) == 0;
        let free: Vec<u16> = (2..v.clusters as u16 + 2).filter(is_free).take(256).collect();
        let mut lost = good.clone();
        for fat in (v.fat..v.root).step_by(v.fat_stride() as usize) {
            for (i, &c) in free.iter().enumerate() {
                let next = free.get(i + 1).copied().unwrap_or(FAT12_EOC);
                fat12_set(&mut lost[fat as usize..][..SECTOR], c, next);
            }
        }
        let check = |d: &[u8]| {
            let mut text = String::new();
            on_file(&d[VOL..], |p| text = run("fsck.fat", &["-n", p]).1);
            text
        };
        assert!(check(&lost).contains("unused cluster"), "{}", check(&lost));
        assert!(TableGuard::find(&mut Mem::new(lost.clone())).is_some());
        let (after, verdicts) = fsck_repair(&lost);
        assert!(!verdicts.is_empty() && verdicts.iter().all(|v| *v == Pass), "{verdicts:?}");
        assert!(!check(&after).contains("unused cluster"), "{}", check(&after));
        let deleted = mtools(&after, "mdel", &["::FSCK0000.REC"]);
        let (now, verdicts) = write_blocks(&after, &deleted, &[]);
        assert_eq!(count(&verdicts, Pass), verdicts.len(), "{verdicts:?}");
        assert!(free.iter().all(|&c| fat12_get(&now[v.fat as usize..], c) == 0));
        assert!(!check(&now).contains("unused cluster"), "{}", check(&now));
    }
}

/// TABLE.BIN starts at a cluster of its own directory: there is no table to keep, and the PC can
/// repair the drive. Its own cluster leads into the directory: the table is kept, and a repair that
/// frees the directory is refused; one that ends the file's chain passes. The restore leaves a
/// drive that the PC may repair in both cases.
#[test]
fn a_table_linked_to_its_directory_can_be_repaired() {
    for good in drives() {
        let (v, system, table) = places(&good);
        let directory = Entry::parse(system, &good[system as usize..][..ENTRY]).cluster;
        let own = cluster_of(&good, "SYSTEM/TABLE.BIN");
        let mut starts = good.clone();
        starts[table as usize + 26..][..2].copy_from_slice(&directory.to_le_bytes());
        let mut leads = good.clone();
        for fat in (v.fat..v.root).step_by(v.fat_stride() as usize) {
            fat12_set(&mut leads[fat as usize..][..SECTOR], own, directory);
        }
        let guard = TableGuard::find(&mut Mem::new(leads.clone())).unwrap();
        assert_eq!(judge(&guard, &leads, FAT_BLOCK, &good), Pass);
        assert!(fsck_repair(&leads).1.contains(&Refused));
        let restored = [&starts, &leads].map(|d| {
            let mut m = Mem::new(d.clone());
            let mut disk = crate::test_support::Unlocked(&mut m);
            assert!(v.own_table_chain(&mut disk, &mut [0; SECTOR]));
            assert!(TableGuard::find(&mut m).is_some());
            m.d
        });
        assert!(file(&restored[1], "SYSTEM/TABLE.BIN").as_deref() == Some(TABLE));
        for d in [&starts, &restored[0], &restored[1]] {
            let (after, verdicts) = fsck_repair(d);
            assert!(verdicts.iter().all(|v| *v == Pass), "{verdicts:?}");
            assert_eq!(findings(&after), [""; 0]);
            for (path, bytes) in others() {
                assert!(file(&after, path).as_ref() == Some(&bytes), "{path}");
            }
        }
    }
}

/// A TABLE.BIN entry that starts at a number that is no data cluster of the volume (an end mark, a
/// bad-cluster mark, the first number past the last cluster) protects nothing: every block of a new
/// file of the PC is written, its chain ends with the same mark. The last data cluster is guarded.
#[test]
fn a_table_that_starts_outside_the_data_clusters_leaves_the_drive_to_the_pc() {
    let good = drive();
    let (v, _, table) = places(&good);
    let last = (v.clusters + 1) as u16;
    let damaged = |start: u16| {
        let mut d = good.clone();
        d[table as usize + 26..][..2].copy_from_slice(&start.to_le_bytes());
        d
    };
    for start in [0xFFF, 0xFF7, last + 1] {
        let d = damaged(start);
        let after = mcopy(&d, "NEW.TXT", &content(5, 3000));
        let guard = TableGuard::find(&mut Mem::new(d.clone()));
        let changed = (0..d.len() / SECTOR).filter(|b| {
            let at = b * SECTOR;
            d[at..at + SECTOR] != after[at..at + SECTOR]
        });
        for b in changed {
            let verdict = guard.map_or(Pass, |g| judge(&g, &d, b as u32, &after));
            assert_eq!(verdict, Pass, "block {b}, start {start:#x}");
        }
        assert_eq!(guard, None, "start {start:#x}");
        assert!(file(&after, "NEW.TXT").as_deref() == Some(&content(5, 3000)[..]), "{start:#x}");
    }
    // The last data cluster is a place of the table: a chain that leads to it is refused.
    let d = damaged(last);
    let guard = TableGuard::find(&mut Mem::new(d.clone())).unwrap();
    let free = (2..last).find(|&c| fat12_get(&d[v.fat as usize..][..SECTOR], c) == 0).unwrap();
    let mut after = d.clone();
    fat12_set(&mut after[v.fat as usize..][..SECTOR], free, last);
    assert_eq!(judge(&guard, &d, FAT_BLOCK, &after), Refused);
}
