//! The files of SYSTEM/ at a start with a broken or shared cluster chain, with a power cut at every
//! flash operation while they are made or mended, and with a flash that does not read: what is
//! kept, and that no other file changes.
use super::nref::{PATH as REFS, RefStore};
use super::tests_calib::{Chip, area, file};
use super::*;
use fat::test_support::{MemDisk, Unlocked, remove_path};
use fat::{Disk, Entry, SECTOR, Volume};
use scope_core::fe::GainCell;
use scope_core::refwave;
use scope_core::spans::Span;
use scope_core::timebase::Tb;
use std::vec::Vec;

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];
/// A link of the FAT: end of chain, and free.
const END: u16 = 0xFFF;
const FREE: u16 = 0;

fn blank() -> Saved<M> {
    Saved {
        current: State { setup: Setup::default(), menu: DEF, measures: 0 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    }
}

/// `Store::open` as the firmware calls it at a start: the store, what it found, the settings.
fn start<D: Disk>(d: &mut D) -> Result<(Store, Found, Saved<M>), Error<D::Error>> {
    let mut out = blank();
    let (store, found) = Store::open(d, &mut [0; SECTOR], true, MASTER, &mut out)?;
    Ok((store, found, out))
}

fn save<D: Disk>(d: &mut D, store: &mut Store, mark: u8) -> Result<bool, Error<D::Error>> {
    let mut s = blank();
    s.current.menu[0] = mark;
    let op = SlotOp::Put(Slot::ALL[2], State { menu: [mark; M], ..s.current });
    store.save(d, &mut [0; SECTOR], &DEF, &s, &op)
}

/// The drive with settings saved twice (mark 1 in copy A, mark 2 in copy B) and a file of the user.
fn with_settings() -> (MemDisk, Volume) {
    let mut d = MemDisk::new(crate::test_drive::drive());
    let v = Volume::mount(&mut d).unwrap();
    let mut store = start(&mut d).unwrap().0;
    for mark in [1, 2] {
        assert_eq!(save(&mut d, &mut store, mark), Ok(true));
    }
    let mut buf = [0; SECTOR];
    let user = v.create(&mut d, &mut buf, "", "USER.BIN", 3).unwrap();
    for i in 0..3 {
        v.write_block(&mut d, "", &user, i, &[0xA0 + i as u8; SECTOR]).unwrap();
    }
    d.writes.clear();
    (d, v)
}

fn reference(k: u8) -> Sector {
    let mut b = [0; SECTOR];
    let info = refwave::Info {
        source: k & 1,
        range: RANGE_MIN + k,
        tb: Tb::ALL[usize::from(k)],
        probe: 0,
    };
    let spans: Vec<Span> =
        (0..refwave::COLS).map(|c| Span { top: (c % 50) as i8, bottom: -(k as i8) }).collect();
    assert!(refwave::encode(&info, &spans, &[], &mut b));
    b
}

/// `with_settings` and R1 to R4 saved.
fn with_references() -> (MemDisk, Volume) {
    let (mut d, v) = with_settings();
    let mut refs = RefStore::open(&mut d, &mut [0; SECTOR], true).unwrap();
    for slot in 0..4 {
        refs.save_slot(&mut d, &reference(slot as u8 + 1), slot).unwrap();
    }
    d.writes.clear();
    (d, v)
}

/// The bytes of slot `slot` when it holds a reference.
fn slot<D: Disk<Error = ()>>(refs: &mut RefStore, d: &mut D, slot: usize) -> Option<Sector> {
    let mut b = [0; SECTOR];
    refs.load_slot(d, &mut b, slot).unwrap().ok().map(|_| b)
}

fn entry(d: &mut MemDisk, v: &Volume, path: &str) -> Entry {
    v.lookup(d, path).unwrap().unwrap()
}

fn link_of(d: &[u8], v: &Volume, c: u16) -> u16 {
    let at = v.fat as usize + usize::from(c) * 3 / 2;
    let word = u16::from_le_bytes([d[at], d[at + 1]]);
    if c & 1 == 1 { word >> 4 } else { word & 0xFFF }
}

/// The drive has one FAT.
fn link(d: &mut MemDisk, v: &Volume, c: u16, next: u16) {
    let at = v.fat as usize + usize::from(c) * 3 / 2;
    let word = u16::from_le_bytes([d.d[at], d.d[at + 1]]);
    let word = if c & 1 == 1 { word & 0xF | next << 4 } else { word & 0xF000 | next };
    d.d[at..at + 2].copy_from_slice(&word.to_le_bytes());
}

fn cluster<'a>(d: &'a [u8], v: &Volume, c: u16) -> &'a [u8] {
    &d[v.data as usize + (usize::from(c) - 2) * SECTOR..][..SECTOR]
}

/// Every cluster in use before keeps its link and its bytes, but for the directory SYSTEM and the
/// clusters in `own`.
fn only_own_clusters_changed(before: &[u8], after: &[u8], v: &Volume, own: &[u16], what: &str) {
    for c in 3..v.clusters as u16 + 2 {
        if link_of(before, v, c) != FREE && !own.contains(&c) {
            assert_eq!(link_of(before, v, c), link_of(after, v, c), "{what}: link of {c}");
            assert!(cluster(before, v, c) == cluster(after, v, c), "{what}: bytes of {c}");
        }
    }
}

/// The settings a start loads from copy A, and that a save reaches the drive.
fn copy_a_is_kept_and_a_save_works(d: &mut MemDisk, what: &str) {
    let (mut store, found, out) = start(d).unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!((found, out.current.menu[0], store.seq()), (Found::Loaded, 1, 1), "{what}");
    let s3 = store.load_slot::<_, M>(d, &mut [0; SECTOR], &DEF, Slot::ALL[2]).unwrap();
    assert_eq!(s3.unwrap().menu, [1; M], "{what}: a saved setup");
    assert_eq!(save(d, &mut store, 7), Ok(true), "{what}");
    let n = d.writes.len();
    let (store, found, out) = start(d).unwrap();
    assert_eq!((found, out.current.menu[0], store.seq()), (Found::Loaded, 7, 2), "{what}");
    assert_eq!(d.writes.len(), n, "{what}: a whole chain is not written again");
}

#[test]
fn settings_with_a_broken_chain_keep_the_copy_that_reads_and_save_again() {
    // links of the two clusters: end mark or free too early, too long, a value that is no cluster
    for (a, b) in [(END, FREE), (FREE, FREE), (FREE, END), (0xFF7, FREE), (1, END)] {
        let (mut d, v) = with_settings();
        let c = entry(&mut d, &v, PATH).cluster;
        link(&mut d, &v, c, a);
        link(&mut d, &v, c + 1, b);
        let before = d.d.clone();
        let what = std::format!("{a:#x} {b:#x}");
        copy_a_is_kept_and_a_save_works(&mut d, &what);
        only_own_clusters_changed(&before, &d.d, &v, &[c, c + 1], &what);
        if b == FREE {
            super::tests::fsck_clean("setup_chain", &d.d[v.base as usize..]);
        }
    }
}

#[test]
fn settings_with_a_chain_that_is_too_long_keep_the_newest_copy() {
    let (mut d, v) = with_settings();
    let c = entry(&mut d, &v, PATH).cluster;
    let (_, free) = v.largest_free_run(&mut d, &mut [0; SECTOR]).unwrap();
    let extra = v.clusters as u16 + 1;
    assert!(free > 2 && link_of(&d.d, &v, extra) == FREE);
    link(&mut d, &v, c + 1, extra);
    link(&mut d, &v, extra, END);
    let (mut store, found, out) = start(&mut d).unwrap();
    assert_eq!((found, out.current.menu[0]), (Found::Loaded, 2));
    assert_eq!(save(&mut d, &mut store, 7), Ok(true));
    super::tests::fsck_clean("setup_long", &d.d[v.base as usize..]);
}

/// An entry that starts at no cluster: nothing reads, the settings are lost, and the start says so.
#[test]
fn settings_without_a_first_cluster_are_damaged_and_save_again() {
    for first in [0u16, 1, 0xFFFF] {
        let (mut d, v) = with_settings();
        let e = entry(&mut d, &v, PATH);
        d.d[e.at as usize + 26..][..2].copy_from_slice(&first.to_le_bytes());
        let before = d.d.clone();
        let (mut store, found, _) = start(&mut d).unwrap();
        assert_eq!(found, Found::Damaged, "{first}");
        assert_eq!(save(&mut d, &mut store, 7), Ok(true), "{first}");
        assert_eq!(start(&mut d).unwrap().1, Found::Loaded, "{first}");
        only_own_clusters_changed(&before, &d.d, &v, &[], "no first cluster");
    }
}

/// The chain leads into the user's file at any place, also so that its length is right.
#[test]
fn settings_that_share_a_cluster_with_another_file_move_away_from_it() {
    for at in 0..3 {
        let (mut d, v) = with_settings();
        let (c, user) = (entry(&mut d, &v, PATH).cluster, entry(&mut d, &v, "USER.BIN").cluster);
        link(&mut d, &v, c, user + at);
        let before = d.d.clone();
        let what = std::format!("cluster {at} of the user's file");
        copy_a_is_kept_and_a_save_works(&mut d, &what);
        only_own_clusters_changed(&before, &d.d, &v, &[], &what);
    }
    // both entries start at the user's first cluster
    let (mut d, v) = with_settings();
    let (e, user) = (entry(&mut d, &v, PATH), entry(&mut d, &v, "USER.BIN").cluster);
    d.d[e.at as usize + 26..][..2].copy_from_slice(&user.to_le_bytes());
    let before = d.d.clone();
    let (mut store, found, _) = start(&mut d).unwrap();
    assert_eq!((found, save(&mut d, &mut store, 7)), (Found::Damaged, Ok(true)));
    only_own_clusters_changed(&before, &d.d, &v, &[], "same first cluster");
}

#[test]
fn references_with_a_broken_chain_keep_the_slots_that_read_and_save_again() {
    for (whole, next) in [(1, END), (2, FREE), (3, END), (3, FREE)] {
        let (mut d, v) = with_references();
        let c = entry(&mut d, &v, REFS).cluster;
        for i in whole..4 {
            link(&mut d, &v, c + i, FREE);
        }
        link(&mut d, &v, c + whole - 1, next);
        let before = d.d.clone();
        let mut refs = RefStore::open(&mut d, &mut [0; SECTOR], true).unwrap();
        for i in 0..4 {
            let want = (i < usize::from(whole)).then(|| reference(i as u8 + 1));
            assert!(slot(&mut refs, &mut d, i) == want, "{whole} clusters, R{}", i + 1);
        }
        assert_eq!(refs.save_slot(&mut d, &reference(9), 3), Ok(()), "{whole} clusters");
        assert!(slot(&mut refs, &mut d, 3) == Some(reference(9)));
        let own: Vec<u16> = (c..c + 4).collect();
        only_own_clusters_changed(&before, &d.d, &v, &own, "references");
        super::tests::fsck_clean("ref_chain", &d.d[v.base as usize..]);
    }
}

#[test]
fn a_file_of_another_size_or_a_directory_is_not_written_whatever_its_chain() {
    for (at, value) in [(28, 0xFF), (11, 0x10)] {
        let (mut d, v) = with_references();
        for path in [PATH, REFS] {
            let e = entry(&mut d, &v, path);
            link(&mut d, &v, e.cluster, FREE);
            d.d[e.at as usize + at] = value;
        }
        let before = d.d.clone();
        assert_eq!(start(&mut d).unwrap_err(), Error::BadFile);
        assert_eq!(RefStore::open(&mut d, &mut [0; SECTOR], true), Err(Error::BadFile));
        assert!(d.d == before && d.writes.is_empty());
    }
}

#[test]
fn an_open_that_may_not_make_the_file_mends_nothing() {
    let (mut d, v) = with_settings();
    let c = entry(&mut d, &v, PATH).cluster;
    link(&mut d, &v, c, FREE);
    assert!(Store::open(&mut d, &mut [0; SECTOR], false, MASTER, &mut blank()).is_err());
    assert!(d.writes.is_empty());
}

/// Read call `fail` ends in an error, every other one works.
struct BadRead {
    disk: MemDisk,
    reads: usize,
    fail: usize,
}

impl Disk for BadRead {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        if self.reads == self.fail { Err(()) } else { self.disk.read(addr, buf) }
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.disk.write_sector(addr, data)
    }
}

/// Every read of a start fails once: with a whole chain nothing is written; with a broken one the
/// entry is not changed before the copy is made, so the next start still finds copy A.
#[test]
fn a_read_error_is_no_broken_chain() {
    for broken in [false, true] {
        let (mut d, v) = with_settings();
        let e = entry(&mut d, &v, PATH);
        if broken {
            link(&mut d, &v, e.cluster, FREE);
        }
        for fail in 1.. {
            let mut bad = BadRead { disk: d.copy_image(), reads: 0, fail };
            let end = start(&mut bad);
            if bad.reads < fail {
                assert!(end.is_ok() && fail > 10);
                break;
            }
            // Protected: the read that tells whose clusters the old chain has
            let error = end.unwrap_err();
            assert!(
                error == Error::Fat(fat::Error::Disk(()))
                    || broken && error == Error::Fat(fat::Error::Protected),
                "read {fail}: {error:?}"
            );
            let mut after = bad.disk;
            if broken {
                copy_a_is_kept_and_a_save_works(&mut after, &std::format!("read {fail}"));
            } else {
                assert!(after.writes.is_empty(), "read {fail}");
            }
        }
    }
}

/// `make` on `image` with the power cut at every flash operation, then what the next start does
/// before it opens a file. `check` gets that drive.
fn cut_everywhere(
    image: &[u8],
    make: impl Fn(&mut Chip) -> bool,
    mut check: impl FnMut(&mut Chip, &str),
) {
    let new = |cut| Chip { d: image.to_vec(), ops: 0, read: (0, 0), cut, dead: false };
    let mut whole = new(None);
    assert!(make(&mut whole) && whole.ops > 20, "{} operations", whole.ops);
    for cut in (0..whole.ops).flat_map(|k| [(k, 0), (k, 1), (k, 2)]) {
        let mut c = new(Some(cut));
        make(&mut c);
        assert!(c.dead, "cut {cut:?}");
        (c.cut, c.dead) = (None, false);
        let _ = fat::recover(&mut c, &mut [0; SECTOR]);
        check(&mut c, &std::format!("cut {cut:?}"));
    }
}

/// `d` without the file `path`; every free cluster holds one of its old clusters, in their order.
fn deleted(mut d: MemDisk, v: &Volume, path: &str) -> Vec<u8> {
    let mut old = file(&mut d, path).unwrap();
    old.resize(old.len().next_multiple_of(SECTOR), 0);
    let first = entry(&mut d, v, path).cluster;
    remove_path(v, &mut Unlocked(&mut d), &mut [0; SECTOR], path).unwrap();
    for c in first..v.clusters as u16 + 2 {
        if link_of(&d.d, v, c) == FREE {
            let i = usize::from(c - first) * SECTOR % old.len();
            d.d[v.data as usize + (usize::from(c) - 2) * SECTOR..][..SECTOR]
                .copy_from_slice(&old[i..i + SECTOR]);
        }
    }
    d.d
}

#[test]
fn a_cut_while_the_settings_file_is_made_never_loads_deleted_settings() {
    let (d, v) = with_settings();
    cut_everywhere(
        &deleted(d, &v, PATH),
        |c| start(c).is_ok(),
        |c, what| {
            let (mut store, found, out) = start(c).unwrap();
            assert_eq!((found, out == blank()), (Found::Fresh, true), "{what}");
            assert_eq!(save(c, &mut store, 7), Ok(true), "{what}");
        },
    );
}

#[test]
fn a_cut_while_the_reference_file_is_made_never_shows_deleted_references() {
    let (d, v) = with_references();
    let open = |c: &mut Chip| RefStore::open(c, &mut [0; SECTOR], true);
    cut_everywhere(
        &deleted(d, &v, REFS),
        |c| open(c).is_ok(),
        |c, what| {
            let mut refs = open(c).unwrap();
            for i in 0..4 {
                assert!(slot(&mut refs, c, i).is_none(), "{what}: R{}", i + 1);
            }
        },
    );
}

#[test]
fn a_cut_while_the_calibration_files_are_made_leaves_no_deleted_bytes() {
    let mut other = area();
    other[calib::LEN - 1] ^= 1;
    let (mut d, v) = with_settings();
    calib::keep(&mut d, &mut [0; SECTOR], &other, GainCell::Factor, true).unwrap();
    let old = file(&mut d, calib::PATH).unwrap();
    cut_everywhere(
        &deleted(d, &v, calib::PATH),
        |c| calib::keep(c, &mut [0; SECTOR], &area(), GainCell::Factor, true).is_ok(),
        |c, what| {
            let found = calib::keep(c, &mut [0; SECTOR], &area(), GainCell::Factor, false).unwrap();
            assert_ne!(found, calib::State::Differs, "{what}: the deleted copy");
            assert!(file(c, calib::PATH) != Some(old.clone()), "{what}");
        },
    );

    let (mut d, v) = with_settings();
    let old = file(&mut d, table::PATH).unwrap();
    cut_everywhere(
        &deleted(d, &v, table::PATH),
        |c| {
            table::keep(&mut Unlocked(c), &mut [0; SECTOR], &area(), GainCell::Factor, true)
                == table::State::Equal
        },
        |c, what| assert!(file(c, table::PATH) != Some(old.clone()), "{what}"),
    );
}

/// The settings survive a cut at any place of the repair, and so does the user's file.
#[test]
fn a_cut_while_the_chain_is_mended_keeps_the_copy_that_reads() {
    let (mut d, v) = with_settings();
    let c = entry(&mut d, &v, PATH).cluster;
    link(&mut d, &v, c, FREE);
    link(&mut d, &v, c + 1, FREE);
    let (user, before) = (file(&mut d, "USER.BIN"), d.d.clone());
    cut_everywhere(
        &before,
        |c| start(c).is_ok(),
        |chip, what| {
            let (mut store, found, out) = start(chip).unwrap();
            assert_eq!((found, out.current.menu[0]), (Found::Loaded, 1), "{what}");
            assert_eq!(save(chip, &mut store, 7), Ok(true), "{what}");
            assert!(file(chip, "USER.BIN") == user, "{what}");
            only_own_clusters_changed(&before, &chip.d, &v, &[c, c + 1], what);
        },
    );
}
