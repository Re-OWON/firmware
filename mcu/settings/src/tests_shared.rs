//! Host tests: the PC leads NSETUP.BIN or NREF.BIN to clusters of another file while the store is
//! open. The store finds the file again, but writes nothing into those clusters.
use super::*;
use crate::nref::RefStore;
use fat::test_support::MemDisk as Mem;
use fat::{SECTOR, Volume};

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];

fn saved(k: u8) -> Saved<M> {
    Saved::new(State { setup: Setup::default(), menu: [k; M], measures: 0 })
}

/// Both stores open; then the entries of both files lead to the clusters of OTHER.BIN and
/// OTHER2.BIN (what the PC does by replacing the files). Nothing else changed.
fn crossed() -> (Mem, Store, RefStore) {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let (st, _) = Store::open(&mut m, &mut buf, true, MASTER, &mut saved(0)).unwrap();
    let refs = RefStore::open(&mut m, &mut buf, true).unwrap();
    let v = Volume::mount(&mut m).unwrap();
    let len = COPIES * SECTOR as u32;
    let other = v.create_filled(&mut m, &mut buf, "", "OTHER.BIN", len, b'o').unwrap();
    let other2 = v.create_filled(&mut m, &mut buf, "", "OTHER2.BIN", 4 * SECTOR as u32, b'p');
    for (path, to) in [(PATH, other.cluster), (nref::PATH, other2.unwrap().cluster)] {
        let e = v.lookup(&mut m, path).unwrap().unwrap();
        m.d[e.at as usize + 26..][..2].copy_from_slice(&to.to_le_bytes());
    }
    (m, st, refs)
}

#[test]
fn a_save_of_settings_over_clusters_of_another_file_writes_nothing() {
    let (mut m, mut st, _) = crossed();
    let mut buf = [0u8; SECTOR];
    let before = m.d.clone();
    let r = st.save(&mut m, &mut buf, &DEF, &saved(5), &SlotOp::Keep);
    assert_eq!(r, Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

#[test]
fn a_save_of_a_reference_over_clusters_of_another_file_writes_nothing() {
    let (mut m, _, mut refs) = crossed();
    let mut buf = [0u8; SECTOR];
    let before = m.d.clone();
    assert_eq!(refs.settle(&mut m, &mut buf), Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
    // reading is harmless: a recall still tells the slot
    assert!(refs.load_slot(&mut m, &mut buf, 0).is_ok());
}

/// A sound drive that the PC changed without cross-linking: found again, the save is written.
#[test]
fn a_save_after_the_pc_replaced_the_file_with_a_chain_of_its_own_is_written() {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = Store::open(&mut m, &mut buf, true, MASTER, &mut saved(0)).unwrap();
    let mut refs = RefStore::open(&mut m, &mut buf, true).unwrap();
    let v = Volume::mount(&mut m).unwrap();
    for path in [PATH, nref::PATH] {
        let e = v.lookup(&mut m, path).unwrap().unwrap();
        // the file moves to a chain of its own: the entry of its copy is deleted (0xE5)
        let to = v.create_filled(&mut m, &mut buf, "", "COPY.BIN", e.size, 0).unwrap();
        m.d[e.at as usize + 26..][..2].copy_from_slice(&to.cluster.to_le_bytes());
        m.d[to.at as usize] = 0xE5;
    }
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(5), &SlotOp::Keep), Ok(true));
    assert_eq!(refs.settle(&mut m, &mut buf), Ok(()));
}
