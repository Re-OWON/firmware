//! Host tests of the firmware's lock on `SYSTEM/TABLE.BIN` (`Volume::locked`, `Error::Protected`):
//! every changing function of `Volume` called on the file's entry, or on a root file whose chain
//! holds the file's cluster (a cross-link the PC can make), is refused and leaves the image and the
//! write log untouched. The drive is the made-up unit drive (testdata/drive.rs, no journal: MemDisk
//! has no `program`).
use super::*;
use crate::test_support::{MemDisk as Mem, Unlocked};

const TABLE_PATH: &str = "SYSTEM/TABLE.BIN";
type R = Result<(), Error<()>>;

fn data() -> Sector {
    [0x5A; SECTOR]
}

/// The unit drive, its volume, the file's entry and a root file `LINK.BIN` whose chain is the
/// file's cluster.
fn linked() -> (Mem, Volume, Entry, Entry) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    let mut buf = [0u8; SECTOR];
    let l = v.create_len(&mut m, &mut buf, "", "LINK.BIN", SECTOR as u32).unwrap();
    m.d[l.at as usize + 26..l.at as usize + 28].copy_from_slice(&t.cluster.to_le_bytes());
    m.writes.clear();
    let l = v.lookup(&mut m, "LINK.BIN").unwrap().unwrap();
    assert_eq!(l.cluster, t.cluster);
    (m, v, t, l)
}

/// `op` on a copy of `m` is refused with Protected, and the copy is byte-identical and was never
/// written.
fn refused(what: &str, m: &Mem, v: &Volume, op: impl Fn(&Volume, &mut Mem, &mut Sector) -> R) {
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    assert_eq!(op(v, &mut c, &mut buf), Err(Error::Protected), "{what}");
    assert!(c.writes.is_empty() && c.d == m.d, "{what}: the image changed");
}

/// The name is taken by the file: an error that is not a change (only Exists: the entry is never
/// rewritten).
fn untouched(what: &str, m: &Mem, v: &Volume, op: impl Fn(&Volume, &mut Mem, &mut Sector) -> R) {
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    assert_eq!(op(v, &mut c, &mut buf), Err(Error::Exists), "{what}");
    assert!(c.writes.is_empty() && c.d == m.d, "{what}: the image changed");
}

#[test]
fn entry_of_the_file_is_refused_by_every_changing_function() {
    let (m, v, t, _) = linked();
    refused("write_block_at", &m, &v, |v, m, _| v.write_block_at(m, TABLE_PATH, &t, 0, &data()));
    refused("write_block", &m, &v, |v, m, _| v.write_block(m, "SYSTEM", &t, 0, &data()));
    refused("append", &m, &v, |v, m, b| v.append(m, b, "SYSTEM", &t, 0, &[1, 2, 3]));
    refused("shrink_file", &m, &v, |v, m, b| v.shrink_file(m, b, "SYSTEM", &t, 100).map(|_| ()));
    refused("free_chain", &m, &v, |v, m, b| v.free_chain(m, b, t.cluster));
}

#[test]
fn chain_that_holds_the_cluster_is_refused_by_every_changing_function() {
    let (m, v, t, l) = linked();
    refused("remove", &m, &v, |v, m, b| crate::test_support::remove_path(v, m, b, "LINK.BIN"));
    refused("replace_len same", &m, &v, |v, m, b| {
        v.replace_len(m, b, "LINK.BIN", SECTOR as u32).map(|_| ())
    });
    refused("replace_len grown", &m, &v, |v, m, b| {
        v.replace_len(m, b, "LINK.BIN", 2 * SECTOR as u32).map(|_| ())
    });
    refused("free_chain", &m, &v, |v, m, b| v.free_chain(m, b, l.cluster));
    refused("write_block_at", &m, &v, |v, m, _| v.write_block_at(m, "LINK.BIN", &l, 0, &data()));
    refused("write_block", &m, &v, |v, m, _| v.write_block(m, "", &l, 0, &data()));
    refused("append", &m, &v, |v, m, b| v.append(m, b, "", &l, 0, &[1, 2, 3]));
    refused("shrink_file", &m, &v, |v, m, b| v.shrink_file(m, b, "", &l, 0).map(|_| ()));
    // a chain that leads to the cluster further on: the cross-linked file is the second cluster of
    // a chain
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    let long = v.create_len(&mut c, &mut buf, "", "LONG.BIN", 2 * SECTOR as u32).unwrap();
    let mut fat = [0u8; SECTOR];
    c.read(v.fat, &mut fat).unwrap();
    fat12_set(&mut fat, long.cluster + 1, t.cluster);
    c.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    c.writes.clear();
    refused("remove, table behind the first cluster", &c, &v, |v, m, b| {
        crate::test_support::remove_path(v, m, b, "LONG.BIN")
    });
    // open_len refuses a file of a chain that another file shares and that holds the table (it
    // would give it a new chain); the names the file holds are not rewritten
    let mut c = m.copy_image();
    assert_eq!(
        v.open_len(&mut c, &mut [0u8; SECTOR], "LINK.BIN", SECTOR as u32).map(|r| r.1),
        Err(Error::Protected)
    );
    assert!(c.writes.is_empty() && c.d == m.d);
    untouched("create_len", &m, &v, |v, m, b| {
        v.create_len(m, b, "SYSTEM", "TABLE.BIN", 100).map(|_| ())
    });
    untouched("create", &m, &v, |v, m, b| v.create(m, b, "SYSTEM", "TABLE.BIN", 1).map(|_| ()));
    untouched("create_log", &m, &v, |v, m, b| {
        v.create_log(m, b, "SYSTEM", "TABLE.BIN", 1, b"x").map(|_| ())
    });
    untouched("mkdir", &m, &v, |v, m, b| v.mkdir(m, b, "SYSTEM", "TABLE.BIN").map(|_| ()));
}

#[test]
fn unlocked_disk_changes_the_file() {
    let (mut m, v, t, l) = linked();
    let mut buf = [0u8; SECTOR];
    v.write_block_at(&mut Unlocked(&mut m), TABLE_PATH, &t, 0, &data()).unwrap();
    assert_eq!(&m.d[v.cluster_addr(t.cluster) as usize..][..SECTOR], &data());
    crate::test_support::remove_path(&v, &mut Unlocked(&mut m), &mut buf, "LINK.BIN").unwrap();
    assert_eq!(v.lookup(&mut m, "LINK.BIN"), Ok(None));
    // the link is gone, the file keeps its chain (read again, not the copy from before the removal)
    assert_eq!(v.lookup(&mut m, TABLE_PATH).unwrap().unwrap().cluster, l.cluster);
}

/// Without the file where the lock looks for it, the same calls are normal.
#[test]
fn other_places_are_normal() {
    let sys_name = |m: &mut Mem, v: &Volume, f: &dyn Fn(&mut [u8])| {
        let s = v.lookup(m, "SYSTEM").unwrap().unwrap();
        f(&mut m.d[s.at as usize..s.at as usize + ENTRY]);
    };
    // SYSTEM renamed, then removed: the file is not found by its path now
    for edit in
        [(|e: &mut [u8]| e[..6].copy_from_slice(b"SYSTEX")) as fn(&mut [u8]), |e| e[0] = FREE]
    {
        let (mut m, v, _, _) = linked();
        sys_name(&mut m, &v, &edit);
        let mut buf = [0u8; SECTOR];
        crate::test_support::remove_path(&v, &mut m, &mut buf, "LINK.BIN").unwrap();
        assert_eq!(v.lookup(&mut m, "LINK.BIN"), Ok(None));
    }
    // TABLE.BIN missing in SYSTEM
    let (mut m, v, t, _) = linked();
    m.d[t.at as usize] = FREE;
    let mut buf = [0u8; SECTOR];
    crate::test_support::remove_path(&v, &mut m, &mut buf, "LINK.BIN").unwrap();
    // a file of that name in another directory, and in the root
    let (mut m, v, t, _) = linked();
    m.d[t.at as usize] = FREE;
    v.mkdir(&mut m, &mut buf, "", "OTHER").unwrap();
    let o = v.create_len(&mut m, &mut buf, "OTHER", "TABLE.BIN", SECTOR as u32).unwrap();
    v.write_block_at(&mut m, "OTHER/TABLE.BIN", &o, 0, &data()).unwrap();
    v.shrink_file(&mut m, &mut buf, "OTHER", &o, 100).unwrap();
    v.create_len(&mut m, &mut buf, "", "TABLE.BIN", 100).unwrap();
    crate::test_support::remove_path(&v, &mut m, &mut buf, "TABLE.BIN").unwrap();
    // a disk read that fails while the lock looks: refused, not passed
    let (m, v, _, _) = linked();
    let mut c = m.copy_image();
    c.d.truncate(v.root as usize);
    assert_eq!(v.free_chain(&mut c, &mut buf, 5), Err(Error::Protected));
}

/// The PC wrote the entry of TABLE.BIN but not the FAT: the file's cluster is marked free (the
/// first free one).
fn table_marked_free() -> (Mem, Volume, Entry) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    fat12_set(&mut m.d[v.fat as usize..][..SECTOR], t.cluster, 0);
    (m, v, t)
}

#[test]
fn a_new_file_never_gets_the_cluster_of_the_table() {
    type Make = fn(&Volume, &mut Mem, &mut Sector) -> Result<Entry, Error<()>>;
    let makes: [(&str, Make); 5] = [
        ("create_len", |v, m, b| v.create_len(m, b, "", "NEW.BIN", 9000)),
        ("replace_len", |v, m, b| v.replace_len(m, b, "NEW.BIN", 9000).map(|r| r.0)),
        ("open_len", |v, m, b| v.open_len(m, b, "NEW.BIN", 9000).map(|r| r.0)),
        ("create_log", |v, m, b| v.create_log(m, b, "", "NEW.BIN", u32::MAX, b"x")),
        ("mkdir", |v, m, b| v.mkdir(m, b, "", "NEW.BIN")),
    ];
    for (what, make) in makes {
        let (mut m, v, t) = table_marked_free();
        let mut buf = [0; SECTOR];
        let mut table = [0; SECTOR];
        v.read(&mut m, &t, 0, &mut table).unwrap();
        let e = make(&v, &mut m, &mut buf).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let mut c = e.cluster;
        while v.valid_cluster(c) {
            assert_ne!(c, t.cluster, "{what}");
            c = v.fat_next(&mut m, c).unwrap();
        }
        for i in 0..e.size.div_ceil(SECTOR as u32) {
            assert_eq!(v.write_block_at(&mut m, "NEW.BIN", &e, i, &data()), Ok(()), "{what}");
        }
        let mut now = [0; SECTOR];
        assert_eq!(v.lookup(&mut m, TABLE_PATH), Ok(Some(t)), "{what}");
        v.read(&mut m, &t, 0, &mut now).unwrap();
        assert!(now == table, "{what}: the bytes of the table");
        // The same FAT write gave the table its cluster back, so the PC sees it in use too.
        assert_eq!(v.check_file(&mut m, TABLE_PATH, &t), Ok(()), "{what}");
    }
}

/// The unit drive with clusters of the directory `SYSTEM` marked free: its only one (`long` false),
/// or the second of two, the one that holds the entry of TABLE.BIN.
fn system_marked_free(long: bool) -> (Mem, Volume, Vec<u16>) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let first = v.lookup(&mut m, "SYSTEM").unwrap().unwrap().cluster;
    let mut chain = vec![first];
    if long {
        let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap().at as usize;
        let mut buf = [0; SECTOR];
        let second = v.alloc(&mut m, &mut buf, 1).unwrap();
        chain.push(second);
        let entry = m.d[t..t + ENTRY].to_vec();
        let (from, to) = (v.cluster_addr(first) as usize, v.cluster_addr(second) as usize);
        m.d[to..to + SECTOR].fill(0);
        m.d[to..to + ENTRY].copy_from_slice(&entry);
        for at in (from..from + SECTOR).step_by(ENTRY) {
            if at == t || m.d[at] == 0 {
                m.d[at] = FREE;
            }
        }
        fat12_set(&mut m.d[v.fat as usize..][..SECTOR], first, second);
    }
    fat12_set(&mut m.d[v.fat as usize..][..SECTOR], *chain.last().unwrap(), 0);
    (m, v, chain)
}

/// The PC wrote the entry of `SYSTEM` but not the FAT. A new file in the cluster of the directory
/// would overwrite the entry of TABLE.BIN.
#[test]
fn a_new_file_never_gets_a_cluster_of_the_directory_of_the_table() {
    for (long, table_free) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("two clusters {long}, table free {table_free}");
        let (mut m, v, chain) = system_marked_free(long);
        let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        if table_free {
            fat12_set(&mut m.d[v.fat as usize..][..SECTOR], t.cluster, 0);
        }
        let (mut table, mut now, mut buf) = ([0; SECTOR], [0; SECTOR], [0; SECTOR]);
        v.read(&mut m, &t, 0, &mut table).unwrap();
        let e = v.create_len(&mut m, &mut buf, "", "NEW.BIN", 9000).unwrap();
        for i in 0..3 {
            assert_eq!(v.write_block_at(&mut m, "NEW.BIN", &e, i, &data()), Ok(()), "{what}");
        }
        assert_eq!(v.lookup(&mut m, TABLE_PATH), Ok(Some(t)), "{what}");
        v.read(&mut m, &t, 0, &mut now).unwrap();
        assert!(now == table, "{what}: the bytes of the table");
        // The same FAT write gave the directory its cluster back: the PC sees it in use too, and
        // the guard finds the file.
        let last = *chain.last().unwrap();
        assert!(v.fat_next(&mut m, last).unwrap() >= FAT12_EOC_MIN, "{what}");
        assert_eq!(TableGuard::find(&mut m).is_some(), !long, "{what}");
    }
}

/// Only a free mark is changed: a chain of `SYSTEM` that is in use, runs in a circle or leaves the
/// volume stays as it is.
#[test]
fn a_new_file_leaves_the_chain_of_the_directory_as_it_is() {
    for next in [FAT12_EOC_MIN, 1, 0xFF7, 0xFF0, 2] {
        let (mut m, v, chain) = system_marked_free(false);
        let next = if next == 2 { chain[0] } else { next };
        fat12_set(&mut m.d[v.fat as usize..][..SECTOR], chain[0], next);
        v.create_len(&mut m, &mut [0; SECTOR], "", "NEW.BIN", 9000).unwrap();
        assert_eq!(v.fat_next(&mut m, chain[0]), Ok(next));
    }
}

/// The change of a file at a path that the test asks for, on the file's entry.
type Change = fn(&Volume, &mut Mem, &mut Sector, &str, &Entry) -> R;

/// A root file that a PC linked to the directory `SYSTEM` is neither rewritten nor deleted: either
/// would overwrite or free the directory, and the table would be hidden.
#[test]
fn a_file_linked_to_the_directory_of_the_table_is_never_changed() {
    let changes: [(&str, Change); 8] = [
        ("remove", |v, m, b, _, e| v.remove(m, b, "", e)),
        ("replace_len same", |v, m, b, n, e| v.replace_len(m, b, n, e.size).map(|_| ())),
        ("replace_len grown", |v, m, b, n, _| v.replace_len(m, b, n, 0x5000).map(|_| ())),
        ("free_chain", |v, m, b, _, e| v.free_chain(m, b, e.cluster)),
        ("write_block_at", |v, m, _, n, e| {
            v.write_block_at(m, n, e, (e.size - 1) / SECTOR as u32, &data())
        }),
        ("write_block", |v, m, _, _, e| {
            v.write_block(m, "", e, (e.size - 1) / SECTOR as u32, &data())
        }),
        ("append", |v, m, b, _, e| v.append(m, b, "", e, e.size - 3, &[1, 2, 3])),
        ("shrink_file", |v, m, b, _, e| v.shrink_file(m, b, "", e, 1).map(|_| ())),
    ];
    // The directory has one or two clusters; the file starts at its last one, or leads there; the
    // directory holds TABLE.BIN or only other files.
    for case in 0..8 {
        let (two, behind, table) = (case & 1 != 0, case & 2 != 0, case & 4 == 0);
        let (mut m, v, chain) = system_marked_free(two);
        let last = *chain.last().unwrap();
        fat12_set(&mut m.d[v.fat as usize..][..SECTOR], last, FAT12_EOC);
        let mut buf = [0; SECTOR];
        let clusters = if behind { 2 } else { 1 };
        let len = clusters * v.cluster_bytes();
        let e = v.create_len(&mut m, &mut buf, "", "LINK.BIN", len).unwrap();
        if behind {
            fat12_set(&mut m.d[v.fat as usize..][..SECTOR], e.cluster, last);
        } else {
            m.d[e.at as usize + 26..][..2].copy_from_slice(&last.to_le_bytes());
        }
        if !table {
            let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
            m.d[t.at as usize] = FREE;
        }
        m.writes.clear();
        let e = v.lookup(&mut m, "LINK.BIN").unwrap().unwrap();
        assert_eq!(v.check_file(&mut m, "LINK.BIN", &e), Ok(()));
        for (what, change) in changes {
            let what = format!("{what}, two {two}, behind {behind}, table {table}");
            refused(&what, &m, &v, |v, m, b| change(v, m, b, "LINK.BIN", &e));
        }
        // Other files change as ever.
        let e = v.create_len(&mut m, &mut buf, "", "OWN.BIN", 9000).unwrap();
        v.write_block_at(&mut m, "OWN.BIN", &e, 2, &data()).unwrap();
        v.replace_len(&mut m, &mut buf, "OWN.BIN", 100).unwrap();
        crate::test_support::remove_path(&v, &mut m, &mut buf, "OWN.BIN").unwrap();
    }
}

/// The unit drive with TABLE.BIN of `size` bytes linked to the directory `SYSTEM`, which has one or
/// two clusters: the file starts at the directory's cluster `at`, or its own cluster leads there.
fn linked_to_directory(two: bool, behind: bool, at: usize, size: u32) -> (Mem, Volume, Vec<u16>) {
    let (mut m, v, chain) = system_marked_free(two);
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    let fat = &mut m.d[v.fat as usize..][..SECTOR];
    fat12_set(fat, *chain.last().unwrap(), FAT12_EOC);
    if behind {
        fat12_set(fat, t.cluster, chain[at]);
    }
    let first = if behind { t.cluster } else { chain[at] };
    m.d[t.at as usize + 26..][..2].copy_from_slice(&first.to_le_bytes());
    m.d[t.at as usize + 28..][..4].copy_from_slice(&size.to_le_bytes());
    m.writes.clear();
    (m, v, chain)
}

/// The restore gives the file a cluster outside the directory; of the directory's blocks and links
/// only the file's entry changes.
fn leaves_the_directory(behind: bool) {
    // One cluster has 4096 bytes: in every case one of the sizes fits the length of the chain.
    for case in 0..9 {
        let (two, at) = [(false, 0), (true, 0), (true, 1)][case / 3];
        let size = [2156, 5000, 9000][case % 3];
        let what = format!("two {two}, behind {behind}, at {at}, {size} bytes");
        let (mut m, v, chain) = linked_to_directory(two, behind, at, size);
        let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        let before = m.d.clone();
        let mut buf = [0; SECTOR];
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf), "{what}");
        let now = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        assert!(now.cluster != t.cluster && !chain.contains(&now.cluster), "{what}");
        assert_eq!(now, Entry { cluster: now.cluster, ..t }, "{what}");
        assert!(v.fat_next(&mut m, now.cluster).unwrap() >= FAT12_EOC_MIN, "{what}");
        for &c in &chain {
            let old = v.fat_next(&mut Mem::new(before.clone()), c);
            assert_eq!(v.fat_next(&mut m, c), old, "{what}: link of {c}");
            let block = v.cluster_addr(c) as usize;
            for i in (block..block + SECTOR)
                .filter(|i| !(0..ENTRY).contains(&i.wrapping_sub(t.at as usize)))
            {
                assert_eq!(m.d[i], before[i], "{what}: directory byte {i:#x}");
            }
        }
        let writes = m.writes.len();
        // Another number of clusters than the size needs moves the file again, never back.
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf), "{what}");
        assert!(size > SECTOR as u32 || m.writes.len() == writes, "{what}: written again");
        // whatever it does, the file is not back in the directory's chain and keeps its size
        let again = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        assert!(!chain.contains(&again.cluster), "{what}: back in the directory");
        assert_eq!(again.size, t.size, "{what}");
        assert!(v.fat_next(&mut m, again.cluster).unwrap() >= FAT12_EOC_MIN, "{what}");
    }
}

#[test]
fn a_table_that_starts_at_its_directory_gets_a_cluster_of_its_own() {
    leaves_the_directory(false);
}

#[test]
fn a_table_that_leads_into_its_directory_gets_a_cluster_of_its_own() {
    leaves_the_directory(true);
}

/// The unit drive with `TWIN.BIN` in `dir`, starting at the cluster of `SYSTEM/TABLE.BIN`.
fn with_twin(dir: &str) -> (Mem, Volume, Entry, Entry) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    let twin = v.create_len(&mut m, &mut [0; SECTOR], dir, "TWIN.BIN", SECTOR as u32).unwrap();
    m.d[twin.at as usize + 26..][..2].copy_from_slice(&t.cluster.to_le_bytes());
    m.writes.clear();
    let path = if dir.is_empty() { "TWIN.BIN".to_string() } else { format!("{dir}/TWIN.BIN") };
    let twin = v.lookup(&mut m, &path).unwrap().unwrap();
    assert_eq!(twin.cluster, t.cluster);
    (m, v, t, twin)
}

/// A second entry in the root or in a folder of the root that starts where the file starts: the
/// file gets a cluster of its own, and the other entry keeps its cluster and every byte of it.
#[test]
fn a_second_entry_at_the_cluster_of_the_table_leaves_it_to_that_file() {
    for dir in ["", "SYSTEM"] {
        let (mut m, v, t, twin) = with_twin(dir);
        let before = m.d.clone();
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut [0; SECTOR]), "{dir}");
        let now = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        assert!(now.cluster != t.cluster, "{dir}: the table kept the cluster");
        assert_eq!(now, Entry { cluster: now.cluster, ..t }, "{dir}");
        assert!(v.fat_next(&mut m, now.cluster).unwrap() >= FAT12_EOC_MIN, "{dir}");
        let old = v.cluster_addr(t.cluster) as usize;
        assert!(m.d[old..old + SECTOR] == before[old..old + SECTOR], "{dir}: bytes of the twin");
        let at = twin.at as usize;
        assert!(m.d[at..at + ENTRY] == before[at..at + ENTRY], "{dir}: entry of the twin");
        let writes = m.writes.len();
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut [0; SECTOR]), "{dir}");
        assert_eq!(m.writes.len(), writes, "{dir}: written again");
    }
}

/// The same with the second entry in a folder of a folder, and with a folder that starts there.
#[test]
fn a_deep_second_entry_at_the_cluster_of_the_table_is_found() {
    let mut buf = [0; SECTOR];
    for folder in [false, true] {
        let mut m = Mem::new(crate::test_drive::drive());
        let v = Volume::mount(&mut m).unwrap();
        v.mkdir(&mut m, &mut buf, "SYSTEM", "SUB").unwrap();
        v.mkdir(&mut m, &mut buf, "SYSTEM/SUB", "DEEP").unwrap();
        let deep = "SYSTEM/SUB/DEEP";
        let twin = if folder {
            v.mkdir(&mut m, &mut buf, deep, "TWIN").unwrap()
        } else {
            v.create_len(&mut m, &mut buf, deep, "TWIN.BIN", 9).unwrap()
        };
        let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf));
        assert_eq!(v.lookup(&mut m, TABLE_PATH).unwrap(), Some(t), "no second entry yet");
        m.d[twin.at as usize + 26..][..2].copy_from_slice(&t.cluster.to_le_bytes());
        assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf));
        let now = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
        assert!(now.cluster != t.cluster, "folder {folder}");
    }
}

/// Damage that has nothing to do with the table is no sharing: a link of the value 1, and what
/// stands behind the end of a folder. The table keeps its cluster at every start.
#[test]
fn damage_elsewhere_leaves_the_table_where_it_is() {
    let mut buf = [0; SECTOR];
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    let user = v.create_len(&mut m, &mut buf, "", "USER.BIN", 9).unwrap();
    fat12_set(&mut m.d[v.fat as usize..], user.cluster, 1);
    let sub = v.mkdir(&mut m, &mut buf, "SYSTEM", "SUB").unwrap();
    let behind = v.cluster_addr(sub.cluster) as usize + 3 * ENTRY;
    let stale = Entry { size: 9, ..t }.encode();
    m.d[behind..][..ENTRY].copy_from_slice(&stale);
    let image = m.d.clone();
    assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf));
    assert!(m.d == image);
    // in front of the end it counts
    m.d[behind - ENTRY..][..ENTRY].copy_from_slice(&stale);
    assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut buf));
    assert!(v.lookup(&mut m, TABLE_PATH).unwrap().unwrap().cluster != t.cluster);
}

/// The drive of `Mem` whose reads of one entry slot fail.
struct Unreadable<'a>(&'a mut Mem, u32);

impl Disk for Unreadable<'_> {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        if addr.wrapping_sub(self.1) < ENTRY as u32 {
            return Err(());
        }
        self.0.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.0.write_sector(addr, data)
    }
    fn table_open(&self) -> bool {
        true
    }
}

/// A sound chain and a root slot behind `SYSTEM` that cannot be read: the search for a second entry
/// has not finished, so the file is not declared its own; nothing is written.
#[test]
fn a_failed_read_in_the_search_for_a_second_entry_refuses_the_restore() {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let end =
        (0..v.root_entries).map(|i| v.root + i * ENTRY as u32).find(|a| m.d[*a as usize] == 0);
    assert!(v.own_table_chain(&mut Unlocked(&mut m), &mut [0; SECTOR]));
    let mut disk = Unreadable(&mut m, end.unwrap());
    assert!(!v.own_table_chain(&mut disk, &mut [0; SECTOR]));
    assert!(m.writes.is_empty());
}

/// A file of 0 bytes has no cluster: the entries of other files that have none are no second entry.
#[test]
fn an_empty_table_has_no_second_entry() {
    let (mut m, v, t, _) = with_twin("");
    m.d[t.at as usize + 26..][..2].fill(0);
    m.d[t.at as usize + 28..][..4].fill(0);
    let mut disk = Unlocked(&mut m);
    assert!(v.own_table_chain(&mut disk, &mut [0; SECTOR]));
    assert!(m.writes.is_empty());
}
