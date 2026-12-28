//! The check of a file named by its entry (`write_block`, `check_entry`): the answer to every
//! change a PC can make meanwhile, and what the drive holds after it.
use super::*;
use crate::test_support::MemDisk as Mem;
use std::format;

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

/// A change and the answer of `write_block` to it on the whole drive.
type Case = (&'static str, Change, Result<(), Error<()>>);

const CHANGES: [Case; 20] = [
    ("nothing", |_, _, _| {}, Ok(())),
    ("deleted", |m, _, e| m.d[e.at as usize] = FREE, Err(Error::Changed)),
    ("renamed", |m, _, e| m.d[e.at as usize] = b'Z', Err(Error::Changed)),
    ("size", |m, _, e| m.d[e.at as usize + 28] ^= 1, Err(Error::Changed)),
    ("read-only", |m, _, e| m.d[e.at as usize + 11] |= 1, Err(Error::Changed)),
    ("first cluster", |m, _, e| m.d[e.at as usize + 26] += 1, Err(Error::Changed)),
    ("end of the directory before it", |m, v, _| m.d[v.root as usize] = 0, Err(Error::Changed)),
    (
        "SYSTEM is a file",
        |m, v, _| {
            let at = v.lookup(m, "SYSTEM").unwrap().unwrap().at;
            m.d[at as usize + 11] = ATTR_ARCHIVE;
        },
        Err(Error::Changed),
    ),
    (
        "SYSTEM deleted",
        |m, v, _| {
            let at = v.lookup(m, "SYSTEM").unwrap().unwrap().at;
            m.d[at as usize] = FREE;
        },
        Err(Error::Changed),
    ),
    ("chain ends early", |m, v, e| set(m, v, chain(e)[1], FAT12_EOC), Err(Error::Changed)),
    (
        "chain goes on",
        |m, v, e| {
            set(m, v, chain(e)[2], v.clusters as u16);
            set(m, v, v.clusters as u16, FAT12_EOC);
        },
        Err(Error::Changed),
    ),
    ("free mark in the chain", |m, v, e| set(m, v, chain(e)[1], 0), Err(Error::Changed)),
    ("free mark at its end", |m, v, e| set(m, v, chain(e)[2], 0), Err(Error::Changed)),
    ("bad mark in the chain", |m, v, e| set(m, v, chain(e)[1], 0xFF7), Err(Error::Changed)),
    (
        "link out of the volume",
        |m, v, e| set(m, v, chain(e)[0], v.clusters as u16 + 2),
        Err(Error::Changed),
    ),
    ("circle", |m, v, e| set(m, v, chain(e)[2], chain(e)[0]), Err(Error::Changed)),
    (
        "chain runs into the table",
        |m, v, e| {
            let table = kept(m, v)[0];
            set(m, v, chain(e)[1], table);
            set(m, v, table, FAT12_EOC);
        },
        Err(Error::Protected),
    ),
    (
        "chain runs into SYSTEM",
        |m, v, e| {
            let system = kept(m, v)[1];
            set(m, v, chain(e)[1], system);
        },
        Err(Error::Protected),
    ),
    ("no volume", |m, _, _| m.d[510] = 0, Err(Error::NoVolume)),
    ("another volume", |m, v, _| m.d[v.base as usize + 19] ^= 2, Err(Error::Changed)),
];

/// `check_entry` answers as `write_block`, except that a kept cluster in the chain is only refused
/// to a write.
#[test]
fn every_change_of_the_pc_has_its_answer_and_only_a_good_write_changes_the_drive() {
    for parent in ["", "SYSTEM"] {
        let mut m = Mem::new(crate::test_drive::drive());
        let v = Volume::mount(&mut m).unwrap();
        let e = v.create_len(&mut m, &mut [0; SECTOR], parent, "DATA.BIN", LEN).unwrap();
        let blocks = LEN.div_ceil(SECTOR as u32);
        for (what, change, answer) in CHANGES {
            let mut changed = m.copy_image();
            change(&mut changed, &v, &e);
            let of_volume = ["no volume", "another volume"].contains(&what);
            // a file of the root does not hang on SYSTEM
            let answer =
                if parent.is_empty() && what.starts_with("SYSTEM") { Ok(()) } else { answer };
            // a drive that fails every read from the root on, or from the FAT on, is a change too
            // (the FAT lies before the root: cut downwards, each truncate shortens the last)
            assert!(v.fat < v.root);
            for end in [changed.d.len(), v.root as usize, v.fat as usize] {
                let whole = end == changed.d.len();
                changed.d.truncate(end);
                let what = format!("{parent}: {what}, {end:#x} bytes");
                // the boot sector is read first: a change of the volume shows before the cut
                let answer = if whole || of_volume { answer } else { Err(Error::Disk(())) };
                let read = if answer == Err(Error::Protected) { Ok(()) } else { answer };
                assert_eq!(v.check_entry(&mut changed, parent, &e), read, "{what}");
                for index in 0..=blocks {
                    let answer = if index < blocks { answer } else { Err(Error::OutOfRange) };
                    let mut after = changed.copy_image();
                    let mut expected = changed.copy_image();
                    let data = [0xA5 ^ index as u8; SECTOR];
                    let got = v.write_block(&mut after, parent, &e, index, &data);
                    assert_eq!(got, answer, "{what}, block {index}");
                    if answer.is_ok() {
                        let at = v.cluster_addr(e.cluster) + index * SECTOR as u32;
                        expected.write_sector(at, &data).unwrap();
                    }
                    let same = after.writes == expected.writes && after.d == expected.d;
                    assert!(same, "{what}, block {index}");
                }
            }
        }
    }
}
