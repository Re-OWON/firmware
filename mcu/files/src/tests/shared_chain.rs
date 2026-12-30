//! A save over a file that shares its clusters with another file (a damaged drive).
use super::*;
use crate::{FileSave, Pass, Source};

const NAME: &str = "WAVE1.CSV";
const OTHER: &str = "OTHER.BIN";
/// Blocks of the file on the drive.
const HAVE: u32 = 3;

struct Text(u32);
impl Source for Text {
    fn len(&mut self) -> u32 {
        self.0
    }
    fn fill(&mut self, _: u32, sector: &mut Sector) -> usize {
        sector.fill(b'x');
        sector.len()
    }
}

/// A drive on which the entries of `NAME` and of `OTHER` lead to one chain of `HAVE` clusters.
fn shared() -> Ram {
    let mut d = ram();
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    without(&mut d, NAME);
    let other = v.create_filled(&mut d, &mut s, "", OTHER, HAVE * SECTOR, b'o').unwrap();
    let e = v.create_len(&mut d, &mut s, "", NAME, HAVE * SECTOR).unwrap();
    v.free_chain(&mut d, &mut s, e.cluster).unwrap();
    d.d[e.at as usize + 26..][..2].copy_from_slice(&other.cluster.to_le_bytes());
    d
}

/// The end of a save of `blocks` blocks as `NAME`.
fn save(d: &mut Ram, blocks: u32) -> FileResult {
    let mut save = FileSave::new(FileName::Wave(0));
    save.begin(FileName::Wave(0), 0);
    save.open();
    let mut src = Text(blocks * SECTOR);
    for _ in 0..blocks + 3 {
        if let Pass::End { note, .. } = save.poll(d, 0, &mut src) {
            return note;
        }
    }
    panic!("the save did not end");
}

#[test]
fn a_save_over_a_file_with_shared_clusters_is_saved_and_the_other_file_stays() {
    for blocks in [HAVE, 1, 5] {
        let mut d = shared();
        assert_eq!(save(&mut d, blocks), FileResult::Saved, "{blocks} blocks");
        assert_eq!(file(&mut d, NAME), Some(vec![b'x'; (blocks * SECTOR) as usize]));
        let v = Volume::mount(&mut d).unwrap();
        let e = v.lookup(&mut d, OTHER).unwrap().unwrap();
        assert_eq!(v.check_entry(&mut d, "", &e), Ok(()), "{blocks} blocks: clusters");
        let other = file(&mut d, OTHER);
        assert!(other == Some(vec![b'o'; (HAVE * SECTOR) as usize]), "{blocks} blocks: bytes");
    }
}

/// The user sees "Full"; the drive stays as it was and the PC keeps its view of it.
#[test]
fn a_save_over_shared_clusters_without_room_for_a_new_file_is_full() {
    let mut d = shared();
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let mut fill = 0;
    while let (_, run @ 1..) = v.largest_free_run(&mut d, &mut s).unwrap() {
        v.create(&mut d, &mut s, "", &std::format!("FILL{fill}.BIN"), run).unwrap();
        fill += 1;
    }
    let before = d.d.clone();
    assert_eq!(save(&mut d, HAVE), FileResult::Full);
    assert!(d.d == before, "the drive changed");
    assert_eq!(d.changed, 0);
}
