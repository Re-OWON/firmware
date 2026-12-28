//! A damaged drive on which the file that `replace_len` replaces shares clusters with another one.
use super::free_start::block;
use super::*;

const NAME: &str = "WAVE1.CSV";
const S: u32 = SECTOR as u32;
/// Blocks (= clusters) of the replaced file and of the other one.
const HAVE: u32 = 3;

/// Where the chains of the two files meet.
#[derive(Clone, Copy, Debug)]
enum Meet {
    /// Both entries lead to one cluster.
    Start,
    /// The first cluster of the replaced file leads to the second one of the other file.
    IntoOther,
    /// The first cluster of the other file leads to the second one of the replaced file.
    FromOther,
}

const SHAPES: [(Meet, &str); 6] = [
    (Meet::Start, ""),
    (Meet::Start, "DATA"),
    (Meet::IntoOther, ""),
    (Meet::IntoOther, "DATA"),
    (Meet::FromOther, ""),
    (Meet::FromOther, "DATA"),
];

/// The drive with `NAME` and OTHER.BIN (in `folder`), both of `HAVE` clusters, meeting at `meet`;
/// the entry of OTHER.BIN, its blocks written last.
fn drive_with(meet: Meet, folder: &str) -> (Mem, Volume, Entry) {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    if !folder.is_empty() {
        v.mkdir(&mut m, &mut buf, "", folder).unwrap();
    }
    let file = v.create_len(&mut m, &mut buf, "", NAME, HAVE * S).unwrap();
    let other = v.create_len(&mut m, &mut buf, folder, "OTHER.BIN", HAVE * S).unwrap();
    let (cut, link, unused) = match meet {
        Meet::Start => {
            v.put_entry(&mut m, &mut buf, &Entry { cluster: other.cluster, ..file }).unwrap();
            (0, 0, file.cluster)
        }
        Meet::IntoOther => (file.cluster, other.cluster + 1, file.cluster + 1),
        Meet::FromOther => (other.cluster, file.cluster + 1, other.cluster + 1),
    };
    v.free_chain(&mut m, &mut buf, unused).unwrap();
    if cut != 0 {
        fat12_set(&mut m.d[v.fat as usize..][..SECTOR], cut, link);
    }
    for i in 0..HAVE {
        v.write_block(&mut m, folder, &other, i, &block(1, i)).unwrap();
    }
    m.writes.clear();
    (m, v, other)
}

/// Every step of a save over `NAME` in `need` clusters, as the callers of `replace_len` do them;
/// then the saved file reads back.
fn save(m: &mut Mem, v: &Volume, need: u32) {
    let mut buf = [0u8; SECTOR];
    let (e, old) = v.replace_len(m, &mut buf, NAME, need * S).unwrap();
    v.free_chain(m, &mut buf, old).unwrap();
    for i in 0..need {
        v.write_block(m, "", &e, i, &block(2, i)).unwrap();
    }
    for i in 0..need {
        assert_eq!(v.read(m, &e, i * S, &mut buf), Ok(SECTOR));
        assert!(buf == block(2, i), "block {i} of the saved file");
    }
}

/// The new file has as many clusters as the old one.
#[test]
fn a_save_of_the_same_size_leaves_the_bytes_of_a_file_that_shares_clusters() {
    for (meet, folder) in SHAPES {
        let (mut m, v, other) = drive_with(meet, folder);
        save(&mut m, &v, HAVE);
        let mut buf = [0u8; SECTOR];
        for i in 0..HAVE {
            assert_eq!(v.read(&mut m, &other, i * S, &mut buf), Ok(SECTOR), "{meet:?} {folder}");
            assert!(buf == block(1, i), "{meet:?} {folder}: block {i} of the other file changed");
        }
        assert_eq!(v.check_entry(&mut m, folder, &other), Ok(()), "{meet:?} {folder}");
    }
}

/// The new file has another number of clusters: it gets a new chain.
#[test]
fn a_save_of_another_size_leaves_the_clusters_of_a_file_that_shares_them() {
    for (meet, folder) in SHAPES {
        for need in [1, 5] {
            let what = format!("{meet:?} {folder}, {need} clusters");
            let (mut m, v, other) = drive_with(meet, folder);
            save(&mut m, &v, need);
            assert_eq!(v.check_entry(&mut m, folder, &other), Ok(()), "{what}: clusters free");
            let mut buf = [0u8; SECTOR];
            for i in 0..HAVE {
                assert_eq!(v.read(&mut m, &other, i * S, &mut buf), Ok(SECTOR), "{what}");
                assert!(buf == block(1, i), "{what}: block {i} of the other file changed");
            }
        }
    }
}

/// No room for a new chain: an error, also for a save that would fit in the shared clusters.
#[test]
fn a_save_over_shared_clusters_on_a_full_drive_writes_nothing() {
    for (meet, folder) in SHAPES {
        let (mut m, v, _) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let mut fill = 0;
        while let (_, run @ 1..) = v.largest_free_run(&mut m, &mut buf).unwrap() {
            v.create(&mut m, &mut buf, "", &format!("FILL{fill}.BIN"), run).unwrap();
            fill += 1;
        }
        let before = m.d.clone();
        for need in [1, HAVE, 5] {
            let r = v.replace_len(&mut m, &mut buf, NAME, need * S);
            assert_eq!(r, Err(Error::NoSpace), "{meet:?} {folder}, {need} clusters");
            assert!(m.d == before, "{meet:?} {folder}, {need} clusters: the drive changed");
        }
    }
}

/// A sound drive: the entry alone for the same number of clusters; else the FAT with the new chain,
/// the entry, and last the FAT without the old chain.
#[test]
fn a_save_over_a_file_of_its_own_clusters_writes_the_new_chain_then_the_entry() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let was = v.create_len(&mut m, &mut buf, "", NAME, HAVE * S).unwrap();
    let dir = was.at - (was.at - v.base) % S;
    m.writes.clear();
    assert_eq!(v.replace_len(&mut m, &mut buf, NAME, HAVE * S - 1).unwrap().1, 0);
    assert_eq!(m.writes, [dir]);
    m.writes.clear();
    let (e, old) = v.replace_len(&mut m, &mut buf, NAME, 5 * S).unwrap();
    assert_eq!(old, was.cluster);
    v.free_chain(&mut m, &mut buf, old).unwrap();
    assert_eq!(m.writes, [v.fat, dir, v.fat]);
    v.check_entry(&mut m, "", &e).unwrap();
    fsck_clean("replace_own", &m.d[v.base as usize..]);
}

/// The other file as `drive_with` wrote it: its blocks and its chain are still there.
fn other_stands(m: &mut Mem, v: &Volume, folder: &str, other: &Entry, what: &str) {
    let mut buf = [0u8; SECTOR];
    assert_eq!(v.check_entry(m, folder, other), Ok(()), "{what}: clusters of the other file");
    for i in 0..HAVE {
        assert_eq!(v.read(m, other, i * S, &mut buf), Ok(SECTOR), "{what}");
        assert!(buf == block(1, i), "{what}: block {i} of the other file changed");
    }
}

/// `open_len` of the screenshot: a file of the same size is written over in place only when no
/// other file has a part of it; else it gets a new chain (created = true: a failed save removes
/// it).
#[test]
fn an_open_over_shared_clusters_leaves_the_other_file_to_a_save_and_its_removal() {
    for (meet, folder) in SHAPES {
        let what = format!("{meet:?} {folder}");
        let (mut m, v, other) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let (e, created) = v.open_len(&mut m, &mut buf, NAME, HAVE * S).unwrap();
        assert!(created, "{what}: a new chain");
        for i in 0..HAVE {
            v.write_block(&mut m, "", &e, i, &block(2, i)).unwrap();
        }
        other_stands(&mut m, &v, folder, &other, &format!("{what}, saved"));
        // a failed save removes the file
        v.remove(&mut m, &mut buf, "", &e).unwrap();
        other_stands(&mut m, &v, folder, &other, &format!("{what}, removed"));
    }
}

/// No room for a new chain: an error, nothing written.
#[test]
fn an_open_over_shared_clusters_on_a_full_drive_writes_nothing() {
    for (meet, folder) in SHAPES {
        let (mut m, v, _) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let mut fill = 0;
        while let (_, run @ 1..) = v.largest_free_run(&mut m, &mut buf).unwrap() {
            v.create(&mut m, &mut buf, "", &format!("FILL{fill}.BIN"), run).unwrap();
            fill += 1;
        }
        let before = m.d.clone();
        let r = v.open_len(&mut m, &mut buf, NAME, HAVE * S);
        assert_eq!(r, Err(Error::NoSpace), "{meet:?} {folder}");
        assert!(m.d == before, "{meet:?} {folder}: the drive changed");
    }
}

/// A sound drive: the file as it is, nothing written.
#[test]
fn an_open_over_a_file_of_its_own_clusters_writes_nothing() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let was = v.create_len(&mut m, &mut buf, "", NAME, HAVE * S).unwrap();
    m.writes.clear();
    assert_eq!(v.open_len(&mut m, &mut buf, NAME, HAVE * S), Ok((was, false)));
    assert!(m.writes.is_empty());
}

/// `remove` of a file that shares clusters: its entry goes, the clusters stay.
#[test]
fn a_removal_of_a_file_that_shares_clusters_frees_none_of_the_other_file() {
    for (meet, folder) in SHAPES {
        let (mut m, v, other) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let file = v.lookup(&mut m, NAME).unwrap().unwrap();
        v.remove(&mut m, &mut buf, "", &file).unwrap();
        assert_eq!(v.lookup(&mut m, NAME), Ok(None), "{meet:?} {folder}");
        other_stands(&mut m, &v, folder, &other, &format!("{meet:?} {folder}"));
    }
}

/// A sound drive: the entry first, then the FAT with the chain freed.
#[test]
fn a_removal_of_a_file_of_its_own_clusters_writes_the_entry_then_the_fat() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let was = v.create_len(&mut m, &mut buf, "", NAME, HAVE * S).unwrap();
    let dir = was.at - (was.at - v.base) % S;
    let free = v.largest_free_run(&mut m, &mut buf).unwrap().1;
    m.writes.clear();
    v.remove(&mut m, &mut buf, "", &was).unwrap();
    assert_eq!(m.writes, [dir, v.fat]);
    assert_eq!(v.largest_free_run(&mut m, &mut buf).unwrap().1, free + HAVE);
}

/// The cut of a log: the entry gets the new size; the FAT is written only for a chain of the file
/// alone.
#[test]
fn a_cut_of_a_file_that_shares_clusters_frees_none_of_the_other_file() {
    for (meet, folder) in SHAPES {
        let what = format!("{meet:?} {folder}");
        let (mut m, v, other) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let file = v.lookup(&mut m, NAME).unwrap().unwrap();
        let cut = v.shrink_file(&mut m, &mut buf, "", &file, S).unwrap();
        assert_eq!((cut.size, cut.cluster), (S, file.cluster), "{what}");
        assert_eq!(v.lookup(&mut m, NAME), Ok(Some(cut)), "{what}");
        other_stands(&mut m, &v, folder, &other, &what);
    }
}

/// A sound drive: the entry, then the FAT.
#[test]
fn a_cut_of_a_file_of_its_own_clusters_writes_the_entry_then_the_fat() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let was = v.create_len(&mut m, &mut buf, "", NAME, HAVE * S).unwrap();
    let dir = was.at - (was.at - v.base) % S;
    m.writes.clear();
    v.shrink_file(&mut m, &mut buf, "", &was, S).unwrap();
    assert_eq!(m.writes, [dir, v.fat]);
}

/// A PC can leave an entry of 0 bytes that has a cluster: a chain for 0 bytes is refused before the
/// first write, whoever has the cluster.
#[test]
fn a_file_of_0_bytes_with_a_cluster_is_refused_and_stays() {
    for (meet, folder) in SHAPES {
        let (mut m, v, _) = drive_with(meet, folder);
        let mut buf = [0u8; SECTOR];
        let file = v.lookup(&mut m, NAME).unwrap().unwrap();
        let empty = Entry { size: 0, ..file };
        v.put_entry(&mut m, &mut buf, &empty).unwrap();
        m.writes.clear();
        assert_eq!(v.mend_chain(&mut m, &mut buf, empty), Err(Error::OutOfRange));
        assert_eq!(v.replace_len(&mut m, &mut buf, NAME, 0), Err(Error::OutOfRange));
        assert_eq!(v.open_len(&mut m, &mut buf, NAME, 0), Err(Error::OutOfRange));
        assert_eq!(m.writes, [], "{meet:?} {folder}");
    }
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let own = v.create_len(&mut m, &mut buf, "", NAME, S).unwrap();
    let empty = Entry { size: 0, ..own };
    v.put_entry(&mut m, &mut buf, &empty).unwrap();
    m.writes.clear();
    assert_eq!(v.mend_chain(&mut m, &mut buf, empty), Err(Error::OutOfRange));
    assert_eq!(v.replace_len(&mut m, &mut buf, NAME, 0), Err(Error::OutOfRange));
    assert_eq!(v.open_len(&mut m, &mut buf, NAME, 0), Ok((empty, false)), "its own: as it is");
    assert_eq!(m.writes, []);
}
