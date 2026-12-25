//! A file named by its entry (`write_block`, `check_entry`) is checked as the one named by its path
//! (`write_block_at`, `check_file`): on every change a PC can make meanwhile both give the same
//! answer and leave the same bytes.
use super::*;
use crate::test_support::MemDisk as Mem;
use std::{format, vec::Vec};

const LEN: u32 = 2 * SECTOR as u32 + 100;

/// What the PC did to the drive; the entry is the one of the file, the address the FAT's.
type Change = fn(&mut Mem, &Volume, &Entry);

fn set(m: &mut Mem, v: &Volume, cluster: u16, next: u16) {
    fat12_set(&mut m.d[v.fat as usize..][..SECTOR], cluster, next);
}

/// The chain of the file, 3 clusters in a row.
fn chain(e: &Entry) -> [u16; 3] {
    [e.cluster, e.cluster + 1, e.cluster + 2]
}

/// The clusters that no file of ours may write.
fn kept(m: &mut Mem, v: &Volume) -> [u16; 2] {
    v.kept_clusters(m).unwrap()
}

const CHANGES: [(&str, Change); 20] = [
    ("nothing", |_, _, _| {}),
    ("deleted", |m, _, e| m.d[e.at as usize] = FREE),
    ("renamed", |m, _, e| m.d[e.at as usize] = b'Z'),
    ("size", |m, _, e| m.d[e.at as usize + 28] ^= 1),
    ("read-only", |m, _, e| m.d[e.at as usize + 11] |= 1),
    ("first cluster", |m, _, e| m.d[e.at as usize + 26] += 1),
    ("end of the directory before it", |m, v, _| m.d[v.root as usize] = 0),
    ("SYSTEM is a file", |m, v, _| {
        let at = v.lookup(m, "SYSTEM").unwrap().unwrap().at;
        m.d[at as usize + 11] = ATTR_ARCHIVE;
    }),
    ("SYSTEM deleted", |m, v, _| {
        let at = v.lookup(m, "SYSTEM").unwrap().unwrap().at;
        m.d[at as usize] = FREE;
    }),
    ("chain ends early", |m, v, e| set(m, v, chain(e)[1], FAT12_EOC)),
    ("chain goes on", |m, v, e| {
        set(m, v, chain(e)[2], v.clusters as u16);
        set(m, v, v.clusters as u16, FAT12_EOC);
    }),
    ("free mark in the chain", |m, v, e| set(m, v, chain(e)[1], 0)),
    ("free mark at its end", |m, v, e| set(m, v, chain(e)[2], 0)),
    ("bad mark in the chain", |m, v, e| set(m, v, chain(e)[1], 0xFF7)),
    ("link out of the volume", |m, v, e| set(m, v, chain(e)[0], v.clusters as u16 + 2)),
    ("circle", |m, v, e| set(m, v, chain(e)[2], chain(e)[0])),
    ("chain runs into the table", |m, v, e| {
        let table = kept(m, v)[0];
        set(m, v, chain(e)[1], table);
        set(m, v, table, FAT12_EOC);
    }),
    ("chain runs into SYSTEM", |m, v, e| {
        let system = kept(m, v)[1];
        set(m, v, chain(e)[1], system);
    }),
    ("no volume", |m, _, _| m.d[510] = 0),
    ("another volume", |m, v, _| m.d[v.base as usize + 19] ^= 2),
];

#[test]
fn a_file_by_its_entry_is_checked_as_by_its_path() {
    let mut seen = Vec::new();
    for (parent, path) in [("", "DATA.BIN"), ("SYSTEM", "SYSTEM/DATA.BIN")] {
        let mut m = Mem::new(crate::test_drive::drive());
        let v = Volume::mount(&mut m).unwrap();
        let e = v.create_len(&mut m, &mut [0; SECTOR], parent, "DATA.BIN", LEN).unwrap();
        for (what, change) in CHANGES {
            let mut changed = m.copy_image();
            change(&mut changed, &v, &e);
            // a drive that fails every read from the root on, or from the FAT on, is a change too
            // (the FAT lies before the root: cut downwards, each truncate shortens the last)
            assert!(v.fat < v.root);
            for end in [changed.d.len(), v.root as usize, v.fat as usize] {
                changed.d.truncate(end);
                let what = format!("{path}: {what}, {end:#x} bytes");
                let by_path = v.check_file(&mut changed, path, &e);
                assert_eq!(v.check_entry(&mut changed, parent, &e), by_path, "{what}");
                for index in 0..4 {
                    let (mut a, mut b) = (changed.copy_image(), changed.copy_image());
                    let data = [0xA5 ^ index as u8; SECTOR];
                    let by_path = v.write_block_at(&mut a, path, &e, index, &data);
                    let by_entry = v.write_block(&mut b, parent, &e, index, &data);
                    assert_eq!(by_entry, by_path, "{what}, block {index}");
                    assert!(a.writes == b.writes && a.d == b.d, "{what}, block {index}");
                    if !seen.contains(&by_path) {
                        seen.push(by_path);
                    }
                }
            }
        }
    }
    for answer in [
        Ok(()),
        Err(Error::OutOfRange),
        Err(Error::Changed),
        Err(Error::Protected),
        Err(Error::NoVolume),
        Err(Error::Disk(())),
    ] {
        assert!(seen.contains(&answer), "no case gives {answer:?}");
    }
}
