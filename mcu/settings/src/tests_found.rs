//! Host tests: what `Store::open` reports when no copy of NSETUP.BIN is valid (`Found`), per cause.
use super::*;
use fat::SECTOR;
use fat::test_support::MemDisk as Mem;

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];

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

fn open(m: &mut Mem, create: bool) -> Result<Found, Error<()>> {
    let mut buf = [0u8; SECTOR];
    Store::open(m, &mut buf, create, MASTER, &mut blank()).map(|(_, f)| f)
}

/// A drive whose file holds a valid record in both copies, and the byte offset of each copy.
fn saved_twice() -> (Mem, [usize; 2]) {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let mut out = blank();
    let (mut st, found) = Store::open(&mut m, &mut buf, true, MASTER, &mut out).unwrap();
    assert_eq!(found, Found::Fresh, "a file made at this start");
    for k in 0..2u8 {
        out.current.menu[0] = k;
        assert_eq!(st.save(&mut m, &mut buf, &DEF, &out, &SlotOp::Keep), Ok(true));
    }
    let at: Vec<usize> =
        (0..m.d.len() / SECTOR).map(|i| i * SECTOR).filter(|&a| m.d[a..a + 4] == MAGIC).collect();
    assert_eq!(open(&mut m, false), Ok(Found::Loaded));
    (m, at.try_into().expect("both copies written"))
}

/// `edit` applied to every copy in `which`, then the result of an open.
fn after(which: &[usize], edit: impl Fn(&mut [u8])) -> Result<Found, Error<()>> {
    let (mut m, at) = saved_twice();
    for &i in which {
        edit(&mut m.d[at[i]..at[i] + SECTOR]);
    }
    open(&mut m, false)
}

#[test]
fn file_made_at_this_start_is_fresh() {
    let mut m = Mem::new(crate::test_drive::drive());
    assert_eq!(
        open(&mut m, false),
        Err(Error::Fat(fat::Error::NotFound)),
        "absent and not created: no store"
    );
    assert_eq!(open(&mut m, true), Ok(Found::Fresh));
    assert_eq!(open(&mut m, false), Ok(Found::Fresh), "still all zero at the next start");
}

#[test]
fn zeroed_copies_are_fresh() {
    assert_eq!(after(&[0, 1], |c| c.fill(0)), Ok(Found::Fresh));
    assert_eq!(
        after(&[0, 1], |c| c[..4].fill(0)),
        Ok(Found::Fresh),
        "only the first 4 bytes decide"
    );
}

#[test]
fn one_bad_copy_still_loads() {
    for bad in 0..2 {
        assert_eq!(after(&[bad], |c| c[40] ^= 0xFF), Ok(Found::Loaded), "bad CRC in copy {bad}");
        assert_eq!(after(&[bad], |c| c.fill(0)), Ok(Found::Loaded), "zeroed copy {bad}");
        assert_eq!(
            after(&[bad], |c| c[..16].fill(0xFF)),
            Ok(Found::Loaded),
            "torn header of copy {bad}"
        );
    }
}

#[test]
fn both_copies_bad_is_damaged() {
    assert_eq!(after(&[0, 1], |c| c[40] ^= 0xFF), Ok(Found::Damaged), "CRC");
    // one copy zero, one with a bad CRC: not a fresh file
    let (mut m, at) = saved_twice();
    m.d[at[0]..at[0] + SECTOR].fill(0);
    m.d[at[1] + 40] ^= 0xFF;
    assert_eq!(open(&mut m, false), Ok(Found::Damaged));
}

#[test]
fn torn_header_is_damaged() {
    assert_eq!(
        after(&[0, 1], |c| c[..16].fill(0xFF)),
        Ok(Found::Damaged),
        "erased bytes, no magic"
    );
    assert_eq!(after(&[0, 1], |c| c[..4].fill(0xFF)), Ok(Found::Damaged));
    let (mut m, at) = saved_twice();
    m.d[at[0]..at[0] + 16].fill(0xFF);
    m.d[at[1]..at[1] + SECTOR].fill(0);
    assert_eq!(open(&mut m, false), Ok(Found::Damaged), "one torn, one zero is not a fresh file");
}

#[test]
fn other_version_is_a_planned_reset() {
    let bump = |c: &mut [u8]| c[4..6].copy_from_slice(&(VERSION + 1).to_le_bytes());
    assert_eq!(after(&[0, 1], bump), Ok(Found::OtherVersion));
    assert_eq!(
        after(&[0, 1], |c| c[4..6].copy_from_slice(&(VERSION - 1).to_le_bytes())),
        Ok(Found::OtherVersion)
    );
    // the other copy zero (never written): still a format change
    let (mut m, at) = saved_twice();
    bump(&mut m.d[at[0]..at[0] + SECTOR]);
    m.d[at[1]..at[1] + SECTOR].fill(0);
    assert_eq!(open(&mut m, false), Ok(Found::OtherVersion));
    // one copy of another format, one damaged
    let (mut m, at) = saved_twice();
    bump(&mut m.d[at[0]..at[0] + SECTOR]);
    m.d[at[1] + 40] ^= 0xFF;
    assert_eq!(open(&mut m, false), Ok(Found::Damaged));
    // a valid copy beats an old one
    assert_eq!(after(&[0], bump), Ok(Found::Loaded));
}

#[test]
fn more_menu_values_than_this_build_is_a_planned_reset() {
    assert_eq!(
        after(&[0, 1], |c| c[6..8].copy_from_slice(&(M as u16 + 1).to_le_bytes())),
        Ok(Found::OtherVersion)
    );
    assert_eq!(
        after(&[0, 1], |c| c[6..8].copy_from_slice(&(MENU_MIN as u16 - 1).to_le_bytes())),
        Ok(Found::Damaged),
        "fewer than any release stored"
    );
}

#[test]
fn foreign_file_is_no_store() {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let v = fat::Volume::mount(&mut m).unwrap();
    v.create_len(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 3 * SECTOR as u32).unwrap();
    assert_eq!(open(&mut m, true), Err(Error::BadFile));
}
