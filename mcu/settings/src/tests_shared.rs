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

/// A reference record that `load_slot` classifies as valid.
fn reference(k: u8) -> Sector {
    let mut b = [0; SECTOR];
    let info = scope_core::refwave::Info {
        source: k & 1,
        range: 3 + k,
        tb: scope_core::timebase::Tb::ALL[usize::from(k)],
        probe: 0,
    };
    let spans: std::vec::Vec<scope_core::spans::Span> = (0..scope_core::refwave::COLS)
        .map(|c| scope_core::spans::Span { top: (c % 50) as i8, bottom: -(k as i8) })
        .collect();
    assert!(scope_core::refwave::encode(&info, &spans, &[], &mut b));
    b
}

/// Both stores open with one saved record each; OTHER.BIN (`blocks` blocks, filled 'o') made.
fn with_other(blocks: u32) -> (Mem, Store, RefStore, Volume) {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = Store::open(&mut m, &mut buf, true, MASTER, &mut saved(0)).unwrap();
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(7), &SlotOp::Keep), Ok(true));
    let mut refs = RefStore::open(&mut m, &mut buf, true).unwrap();
    refs.save_slot(&mut m, &reference(2), 0).unwrap();
    let v = Volume::mount(&mut m).unwrap();
    v.create_filled(&mut m, &mut buf, "", "OTHER.BIN", blocks * SECTOR as u32, b'o').unwrap();
    (m, st, refs, v)
}

/// The start cluster in the directory entry of `path`.
fn point(m: &mut Mem, v: &Volume, path: &str, cluster: u16) {
    let e = v.lookup(m, path).unwrap().unwrap();
    m.d[e.at as usize + 26..][..2].copy_from_slice(&cluster.to_le_bytes());
}

fn cluster_of(m: &mut Mem, v: &Volume, path: &str) -> u16 {
    v.lookup(m, path).unwrap().unwrap().cluster
}

/// the PC moved the entry of NREF.BIN to the clusters of OTHER.BIN; a recall found the file again
/// (Display On) and the save after it must not write there.
#[test]
fn a_reference_save_after_a_recall_of_a_moved_entry_writes_nothing() {
    let (mut m, _, mut refs, v) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let other = cluster_of(&mut m, &v, "OTHER.BIN");
    point(&mut m, &v, nref::PATH, other);
    let before = m.d.clone();
    assert!(refs.load_slot(&mut m, &mut buf, 0).is_ok());
    assert_eq!(refs.settle(&mut m, &mut buf), Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

/// only the entry of OTHER.BIN changed (it starts in NREF.BIN now); the entry of NREF.BIN reads as
/// unchanged.
#[test]
fn a_reference_save_when_only_the_other_entry_changed_writes_nothing() {
    let (mut m, _, mut refs, v) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let refs_at = cluster_of(&mut m, &v, nref::PATH);
    point(&mut m, &v, "OTHER.BIN", refs_at);
    let before = m.d.clone();
    assert!(refs.load_slot(&mut m, &mut buf, 0).is_ok());
    assert_eq!(refs.settle(&mut m, &mut buf), Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

/// The settings of the same two PC changes (`Store::save` has the same two orders).
#[test]
fn a_settings_save_after_a_recall_of_a_moved_entry_writes_nothing() {
    let (mut m, mut st, _, v) = with_other(COPIES);
    let mut buf = [0u8; SECTOR];
    // OTHER.BIN is a copy of the file (a record the store takes for its own)
    let file = v.lookup(&mut m, PATH).unwrap().unwrap();
    let copy = v.lookup(&mut m, "OTHER.BIN").unwrap().unwrap();
    for i in 0..COPIES {
        v.read(&mut m, &file, i * SECTOR as u32, &mut buf).unwrap();
        v.write_block(&mut m, "", &copy, i, &buf).unwrap();
    }
    let other = cluster_of(&mut m, &v, "OTHER.BIN");
    point(&mut m, &v, PATH, other);
    let before = m.d.clone();
    assert!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, Slot::ALL[0]).is_ok());
    let r = st.save(&mut m, &mut buf, &DEF, &saved(5), &SlotOp::Keep);
    assert_eq!(r, Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

#[test]
fn a_settings_save_when_only_the_other_entry_changed_writes_nothing() {
    let (mut m, mut st, _, v) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let own = cluster_of(&mut m, &v, PATH);
    point(&mut m, &v, "OTHER.BIN", own);
    let before = m.d.clone();
    let r = st.save(&mut m, &mut buf, &DEF, &saved(5), &SlotOp::Keep);
    assert_eq!(r, Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

/// Fill every free cluster of the drive.
fn fill_up(m: &mut Mem, v: &Volume) {
    let mut buf = [0u8; SECTOR];
    for n in 0.. {
        let (_, free) = v.largest_free_run(m, &mut buf).unwrap();
        if free == 0 {
            break;
        }
        v.create(m, &mut buf, "", &std::format!("FULL{n}.BIN"), free).unwrap();
    }
}

/// another file starts in the clusters of NSETUP.BIN and no cluster is free for a chain of its own:
/// the start loads the saved settings (S1 = the record saved), and the refusal of a save stays.
#[test]
fn a_shared_settings_chain_on_a_full_drive_is_loaded() {
    let (mut m, _, _, v) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let own = cluster_of(&mut m, &v, PATH);
    point(&mut m, &v, "OTHER.BIN", own);
    fill_up(&mut m, &v);
    let mut out = saved(0);
    let (mut st, found) = Store::open(&mut m, &mut buf, true, MASTER, &mut out).unwrap();
    assert_eq!(found, Found::Loaded);
    assert_eq!(out.current.menu, [7; M]);
    let before = m.d.clone();
    let r = st.save(&mut m, &mut buf, &DEF, &saved(5), &SlotOp::Keep);
    assert_eq!(r, Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

#[test]
fn a_shared_reference_chain_on_a_full_drive_is_loaded() {
    let (mut m, _, _, v) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let own = cluster_of(&mut m, &v, nref::PATH);
    point(&mut m, &v, "OTHER.BIN", own);
    fill_up(&mut m, &v);
    let mut refs = RefStore::open(&mut m, &mut buf, true).unwrap();
    assert!(refs.load_slot(&mut m, &mut buf, 0).unwrap().is_ok());
    let before = m.d.clone();
    assert_eq!(refs.settle(&mut m, &mut buf), Err(Error::BadFile));
    assert!(m.d == before, "the drive changed");
}

/// A drive without room and with no file of its own still gives the error of today.
#[test]
fn a_full_drive_without_the_file_still_has_no_space() {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let v = Volume::mount(&mut m).unwrap();
    fill_up(&mut m, &v);
    let r = Store::open(&mut m, &mut buf, true, MASTER, &mut saved(0));
    assert!(matches!(r, Err(Error::Fat(fat::Error::NoSpace))));
}

/// A disk that counts the reads of a call.
struct Counting<'a>(&'a mut Mem, usize);

impl fat::Disk for Counting<'_> {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.1 += 1;
        self.0.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.0.write_sector(addr, data)
    }
}

/// What a save costs in reads of the drive: the number is printed (`--nocapture`) and bounded.
#[test]
fn the_ownership_check_of_a_save_costs_this_many_reads() {
    let (mut m, mut st, mut refs, _) = with_other(4);
    let mut buf = [0u8; SECTOR];
    let mut c = Counting(&mut m, 0);
    st.save(&mut c, &mut buf, &DEF, &saved(5), &SlotOp::Keep).unwrap();
    let settings = std::mem::take(&mut c.1);
    refs.settle(&mut c, &mut buf).unwrap();
    let references = c.1;
    let v = Volume::mount(&mut c).unwrap();
    c.1 = 0;
    let e = v.lookup(&mut c, PATH).unwrap().unwrap();
    let lookup = std::mem::take(&mut c.1);
    assert!(v.owns_chain(&mut c, &mut buf, &e).unwrap());
    std::eprintln!(
        "reads: settings save {settings}, settle {references}, lookup {lookup}, owns_chain {}",
        c.1
    );
    assert!(settings < 100 && references < 100);
}
