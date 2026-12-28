//! A drive left by a PC that got unplugged after it wrote a directory entry and before it wrote the
//! FAT: the entry starts at clusters that the FAT has free.
use super::*;

const NAME: &str = "WAVE1.CSV";
const S: u32 = SECTOR as u32;

/// Content that differs in every block.
pub(super) fn block(seed: u8, i: u32) -> Sector {
    core::array::from_fn(|at| (at as u8).wrapping_mul(13) ^ seed.wrapping_add(i as u8))
}

fn next_of(m: &mut Mem, v: &Volume, c: u16) -> u16 {
    v.fat_next(m, c).unwrap()
}

/// File `name` of `blocks` written blocks; then the FAT has all its clusters but the first `kept`
/// free.
fn file_without_fat(m: &mut Mem, v: &Volume, name: &str, blocks: u32, kept: u32) -> Entry {
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(m, &mut buf, "", name, blocks * S).unwrap();
    for i in 0..blocks {
        v.write_block(m, "", &e, i, &block(1, i)).unwrap();
    }
    for i in kept..blocks {
        fat12_set(&mut m.d[v.fat as usize..][..SECTOR], e.cluster + i as u16, 0);
    }
    e
}

/// The old file starts at a free cluster, or its chain leads to one: the new chain keeps clear of
/// them, so the caller's `free_chain` of the old one leaves the new file whole.
#[test]
fn replace_len_takes_no_cluster_of_an_old_file_that_the_fat_has_free() {
    // clusters of the old file, how many of them the FAT has in use, clusters of the new file
    for (have, kept, need) in [(1, 0, 1), (1, 0, 3), (3, 0, 1), (3, 0, 3), (3, 1, 3), (3, 2, 2)] {
        let what = format!("{have} clusters, {kept} in the FAT, new {need}");
        let mut m = drive();
        let v = Volume::mount(&mut m).unwrap();
        let mut buf = [0u8; SECTOR];
        let was = file_without_fat(&mut m, &v, NAME, have, kept);
        let (e, old) = v.replace_len(&mut m, &mut buf, NAME, need * S).unwrap();
        assert_eq!(old, was.cluster, "{what}");
        let known = was.cluster..=was.cluster + kept as u16;
        for c in e.cluster..e.cluster + need as u16 {
            assert!(!known.contains(&c), "{what}: cluster {c} is in both chains");
        }
        for i in 0..need {
            v.write_block(&mut m, "", &e, i, &block(2, i)).unwrap();
        }
        v.free_chain(&mut m, &mut buf, old).unwrap();
        v.check_entry(&mut m, "", &e).unwrap();
        for i in 0..need {
            assert_eq!(v.read(&mut m, &e, i * S, &mut buf), Ok(SECTOR), "{what}");
            assert!(buf == block(2, i), "{what}: block {i}");
        }
        for c in known {
            assert_eq!(next_of(&mut m, &v, c), 0, "{what}: cluster {c} of the old file is lost");
        }
        fsck_clean("replace_free_start", &m.d[v.base as usize..]);
    }
}

/// The one free cluster is the old file's own: no room, nothing written.
#[test]
fn replace_len_on_a_full_drive_with_a_free_start_is_no_space() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let was = file_without_fat(&mut m, &v, NAME, 1, 1);
    let (free, _) = free_runs(&mut m, &v);
    v.create(&mut m, &mut buf, "", "FILL.BIN", free).unwrap();
    fat12_set(&mut m.d[v.fat as usize..][..SECTOR], was.cluster, 0);
    let before = m.d.clone();
    assert_eq!(v.replace_len(&mut m, &mut buf, NAME, S), Err(Error::NoSpace));
    assert!(m.d == before, "the drive changed");
}
