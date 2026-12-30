//! The unfinished file of a save: what `Partial::remove` takes off the drive and what it leaves.
use super::{Ram, fsck_clean, ram};
use crate::partial::Partial;
use fat::{Disk, Error, SECTOR, Sector, Volume};

fn pattern(seed: u8) -> Sector {
    core::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(seed))
}

/// Clusters whose FAT12 entry is 0.
fn free(m: &mut Ram, v: &Volume) -> u32 {
    let mut fat = [0u8; SECTOR];
    m.read(v.fat, &mut fat).unwrap();
    let used = |c: usize| {
        let pair = u16::from_le_bytes([fat[c * 3 / 2], fat[c * 3 / 2 + 1]]);
        (if c % 2 == 1 { pair >> 4 } else { pair & 0xFFF }) != 0
    };
    (2..v.clusters as usize + 2).filter(|&c| !used(c)).count() as u32
}

/// A CSV export can end early while the drive is refused (MSC transfer: fw `disk.lend` = None).
/// Abandoned there, it would leave a full-size WAVE1.CSV over stale clusters (and, from the Free
/// step, the replaced file's chain as lost clusters). So the export keeps a `Partial` and removes
/// it in a later granted lend: refused passes write nothing, the granted one leaves no file, every
/// cluster free again, fsck clean. A file the host put under the name meanwhile is kept; another
/// volume is not written.
#[test]
fn abort_with_refused_lend_leaves_no_file() {
    let mut m = ram();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let free0 = free(&mut m, &v);
    // one export pass of the pending removal: `granted` = the fw's lend outcome
    let pass = |m: &mut Ram, granted: bool, p: &Partial, old: u16| -> Option<()> {
        let mut buf = [0u8; SECTOR];
        granted.then(|| p.remove(m, &mut buf, old).unwrap())
    };
    // an earlier export (3 clusters written)
    let (e0, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    for i in 0..3 {
        v.write_block(&mut m, "", &e0, i, &pattern(60 + i as u8)).unwrap();
    }
    // (a) Free step: a new export of another size = new chain, the old chain not yet freed; record
    // changes, refused
    let (e1, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, e0.cluster);
    let p = Partial { volume: v, entry: e1 };
    for _ in 0..3 {
        m.writes = 0;
        assert_eq!(pass(&mut m, false, &p, old), None);
        assert!(m.writes == 0, "refused pass wrote {} sectors", m.writes);
    }
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e1)), "pending: the old code's end state");
    assert_eq!(pass(&mut m, true, &p, old), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None));
    assert_eq!(free(&mut m, &v), free0, "old and new chain freed");
    fsck_clean("d5_free", &m);
    // (b) Write step: 2 of 5 clusters written (old = 0), refused, then granted
    let (e2, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, 0);
    for i in 0..2 {
        v.write_block(&mut m, "", &e2, i, &pattern(70 + i as u8)).unwrap();
    }
    let p = Partial { volume: v, entry: e2 };
    assert_eq!(pass(&mut m, false, &p, old), None);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e2)));
    assert_eq!(pass(&mut m, true, &p, old), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None));
    assert_eq!(free(&mut m, &v), free0);
    fsck_clean("d5_write", &m);
    // (c) the host replaced the partial file before the granted lend: its file stays; the old chain
    // is not freed, because it may be referenced again
    // (`partial_remove_frees_old_only_with_its_own_entry...`): 3 lost clusters
    let (e3, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    let (e4, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, e3.cluster);
    v.remove(&mut m, &mut buf, "", &e4).unwrap();
    let host = v.create_len(&mut m, &mut buf, "", "WAVE1.CSV", 5_000).unwrap();
    assert_ne!((host.cluster, host.size), (e4.cluster, e4.size));
    assert_eq!(pass(&mut m, true, &Partial { volume: v, entry: e4 }, old), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(host)), "host file kept");
    assert_eq!(
        free(&mut m, &v),
        free0 - 2 - 3,
        "the host file's 2 clusters in use + the 3 lost ones of `old`"
    );
    // (d) another volume (host reformat): nothing written
    let other = Partial { volume: Volume { clusters: v.clusters - 1, ..v }, entry: host };
    m.writes = 0;
    assert_eq!(pass(&mut m, true, &other, 0), Some(()));
    assert!(m.writes == 0, "{} sectors", m.writes);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(host)));
}

/// `Partial::remove` frees `old` only while the export's entry is still the one on the drive. A
/// host reformat (same geometry: the same `Volume`) with files that took `old`'s clusters is not
/// written at all; and when freeing `old` fails the entry is removed all the same (no full-size
/// file of stale clusters), the error returned.
#[test]
fn partial_remove_frees_old_only_with_its_own_entry_and_removes_the_entry_when_freeing_old_fails() {
    let mut buf = [0u8; SECTOR];
    let exported = || {
        let mut m = ram();
        let v = Volume::mount(&mut m).unwrap();
        let mut buf = [0u8; SECTOR];
        let (e0, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
        let (e1, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
        assert_eq!(old, e0.cluster);
        (m, v, Partial { volume: v, entry: e1 }, old)
    };
    // (a) the host reformats and writes files that take the clusters of `old`: nothing of ours is
    // written
    let (mut m, v, p, old) = exported();
    m.d = crate::test_drive::drive();
    let host = v.create_len(&mut m, &mut buf, "", "HOST.BIN", 8 * SECTOR as u32).unwrap();
    assert!((host.cluster..host.cluster + 8).contains(&old), "the host file holds `old`");
    let image = m.d.clone();
    m.writes = 0;
    assert_eq!(p.remove(&mut m, &mut buf, old), Ok(()));
    assert!(m.writes == 0 && m.d == image, "wrote {} sectors", m.writes);
    // (b) freeing `old` fails (the first FAT write): the entry and its chain are removed all the
    // same, the error comes back
    let (mut m, v, p, old) = exported();
    m.writes = 0;
    m.fail_after = Some(0);
    assert_eq!(p.remove(&mut m, &mut buf, old), Err(Error::Disk(())));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None), "no full-size file of stale clusters");
}
