//! Host tests of the blocks behind the settings record in the stored form: their recorded bytes and
//! places, and the answer to a missing, damaged or foreign block. The places are written as numbers
//! on purpose: a copy on a user's drive has them, whatever the code calls them.
use super::blocks::PHASE_PERIOD;
use super::*;
use fat::SECTOR;
use fat::test_support::MemDisk;
use scope_core::fe::RANGE_MIN;
use std::string::String;

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];

/// The first byte of the blocks in a copy, and the first byte behind them.
const BLOCKS: usize = 3072;
const END: usize = 3556;

/// (block, place in the copy, magic, bytes of `full()`)
struct Stored(Part, usize, &'static [u8; 4], &'static str);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    GenZero,
    Phase,
    BwOn,
    Ends,
    Gen,
    Halves,
    Mid,
    HalfGain,
}

const STORED: [Stored; 8] = [
    Stored(Part::GenZero, 3208, b"GZER", "475a4552f1ffbd216b32"),
    Stored(Part::Phase, 3218, b"PHA3", "504841330731410202012e52d3ad5f"),
    Stored(
        Part::BwOn,
        3233,
        b"SCBW",
        "53434257000000000000000024feadfd36fdbffc48fcd1fb5afbe3fa6cfaf5f9000000000000000000000000b4f63df6c6f54ff5d8f461f4eaf373f3fcf285f200000000b912706e",
    ),
    Stored(
        Part::Ends,
        3305,
        b"SCA2",
        "534341325453414d00000000000000000000000000000000e0e4e1e5e2e6e3e7e4e8e5e9e6eae7ebe8ece9edeaeeebefecf0edf1eef2eff3f0f4f1f5f2f6f3f700000000000000000000000000000000000000000000000000050106020703080409050a060b070c080d090e0a0f0b100c110d120e130f14101511161217131800000000000000002e618c50",
    ),
    Stored(
        Part::Gen,
        3445,
        b"GENS",
        "47454e5300254a6f94b9de03284d7297bce1062b50759abfe4092e53789dc2e70c31567ba0c5ea0f34597ea3c8e3f3adf6",
    ),
    Stored(Part::Halves, 3494, b"ADHV", "414448560040fbff0140faff057feac0"),
    Stored(
        Part::Mid,
        3510,
        b"SCMC",
        "53434d43073141020200000d1a2734414e5b6875828f9ca9b6c3d0ddeaf7c6a3ce59",
    ),
    Stored(Part::HalfGain, 3544, b"HGSG", "48475347104054c079330f1b"),
];

fn hex(b: &[u8]) -> String {
    b.iter().map(|v| std::format!("{v:02x}")).collect()
}

fn correction(k: i16) -> Correction {
    let mut c = scope_core::selfcal::ZERO;
    // the words of the stored 16-wide blocks, by their place there (the first range of
    // `Correction` is range 4)
    let at = |ch: usize, r: usize| ch * 16 + r + RANGE_MIN as usize;
    for (ch, e) in c.ends.iter_mut().enumerate() {
        for (r, v) in e.iter_mut().enumerate() {
            *v = [0, 1].map(|end| k + 257 * (2 * at(ch, r) + end) as i16 - 9000);
        }
    }
    for (ch, b) in c.bw_on.iter_mut().enumerate() {
        for (r, v) in b.iter_mut().enumerate() {
            *v = k - 119 * at(ch, r) as i16;
        }
    }
    for (i, h) in c.halves.iter_mut().enumerate() {
        *h = scope_core::fe::HalfMatch::from_stored([16_384 + k + i as i16, -5 - k - i as i16]);
    }
    for (i, v) in c.mid.iter_mut().flatten().enumerate() {
        *v = (13 * i) as i8 ^ k as i8;
    }
    c
}

/// From byte `from` on, the copy holds no block: erased bytes and the marks "NONE" of the values
/// that are none (self-cal, generator zero, half gain, phase), each in the place of its block's
/// magic.
pub(crate) fn no_value(copy: &Sector, from: usize) -> bool {
    let mut left = *copy;
    for b in [blocks::ENDS, blocks::GEN_ZERO, blocks::HALF_GAIN, blocks::PHASE] {
        if b.at >= from && left[b.at..b.at + 4] == *b"NONE" {
            left[b.at..b.at + 4].fill(0xFF);
        }
    }
    left[from..].iter().all(|&v| v == 0xFF)
}

fn none() -> Saved<M> {
    let mut menu = [0; M];
    menu.iter_mut().enumerate().for_each(|(i, v)| *v = i as u8);
    Saved {
        current: State { setup: Setup::default(), menu, measures: 0x5A03 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    }
}

/// Every block present, its values made from `k`.
fn full(k: i16) -> Saved<M> {
    let u = k as u16;
    Saved {
        selfcal: Some(correction(k)),
        selfcal_on: Some(CalOn { image: 0x3107 + u, build: 0x0241 + u, rev: 2 }),
        gen_zero: Some(-15 - k),
        half_gain: [16_400 + k, -16_300 - k],
        phase: Some(CapPhase {
            key: PhaseKey { image: 0x3107 + u, build: 0x0241 + u, kind: 0x0102 },
            phase: 46 + k as u8,
        }),
        gen: Some(core::array::from_fn(|i| (i as u8).wrapping_mul(37) ^ k as u8)),
        ..none()
    }
}

fn copy_of(s: &Saved<M>, seq: u32) -> Sector {
    let mut b = [0; SECTOR];
    encode(s, &SlotOp::Keep, Slots::Empty, Context { seq, master: MASTER, defaults: &DEF }, &mut b);
    b
}

/// What `full(k)` loads as when `part` is not there.
fn without(k: i16, part: Part) -> Saved<M> {
    let mut s = full(k);
    let c = s.selfcal.as_mut().unwrap();
    let zero = scope_core::selfcal::ZERO;
    match part {
        Part::GenZero => s.gen_zero = None,
        Part::Phase => s.phase = None,
        Part::BwOn => c.bw_on = zero.bw_on,
        Part::Ends => (s.selfcal, s.selfcal_on) = (None, None),
        Part::Gen => s.gen = None,
        Part::Halves => c.halves = zero.halves,
        Part::Mid => {
            c.mid = zero.mid;
            s.selfcal_on = None;
        }
        Part::HalfGain => s.half_gain = [0; 2],
    }
    s
}

/// The checksum of the `len` bytes of a whole block at `at` made right for its bytes.
fn seal(b: &mut [u8], at: usize, len: usize) {
    let crc = crc32(0, &b[at..at + len - 4]);
    b[at + len - 4..at + len].copy_from_slice(&crc.to_le_bytes());
}

/// A drive whose copy A is `a` and copy B is `b`, and the places of the copies in it.
fn drive(a: &Sector, b: &Sector) -> (MemDisk, [usize; 2]) {
    let mut d = MemDisk::new(crate::test_drive::drive());
    let mut buf = [0; SECTOR];
    let (mut st, _) = Store::open(&mut d, &mut buf, true, MASTER, &mut none()).unwrap();
    d.writes.clear();
    for k in 0..2 {
        st.save(&mut d, &mut buf, &DEF, &full(k), &SlotOp::Keep).unwrap();
    }
    let mut at = [0, 0];
    d.writes.iter().map(|&a| a as usize).filter(|&w| d.d[w..w + 4] == MAGIC).for_each(|w| {
        let seq = d.d[w + 8];
        at[usize::from(seq - 1)] = w;
    });
    for (w, copy) in at.iter().zip([a, b]) {
        d.d[*w..w + SECTOR].copy_from_slice(copy);
    }
    (d, at)
}

fn open(d: &mut MemDisk) -> (Store, Found, Saved<M>) {
    let mut out = Saved { gen_zero: Some(1), half_gain: [1; 2], ..full(9) };
    out.current.menu = DEF;
    let (st, found) = Store::open(d, &mut [0; SECTOR], false, MASTER, &mut out).unwrap();
    (st, found, out)
}

#[test]
fn every_block_is_stored_as_the_recorded_bytes() {
    let b = copy_of(&full(0), 7);
    let mut at = 3208;
    for Stored(part, place, magic, bytes) in &STORED {
        assert_eq!(*place, at, "{part:?} follows the block before it");
        at += bytes.len() / 2;
        assert_eq!(b[*place..place + 4], **magic, "{part:?}");
        assert_eq!(hex(&b[*place..at]), *bytes, "{part:?}");
    }
    assert_eq!(at, END);
    assert!(b[BLOCKS..3208].iter().all(|&v| v == 0xFF), "the reserved place of the first format");
    assert!(b[END..].iter().all(|&v| v == 0xFF));
}

/// The `ENDS` and `BW_ON` blocks stay 16 ranges wide: the word of range r, end e is at
/// 2 * (16 * ch + r) + e, the ranges below RANGE_MIN and above RANGE_MAX hold 0 (the first layout,
/// which stored one word per range 0..16).
#[test]
fn the_correction_blocks_stay_sixteen_ranges_wide() {
    let c = full(5).selfcal.unwrap();
    let b = copy_of(&full(5), 7);
    let word = |at: usize, i: usize| i16::from_le_bytes([b[at + 2 * i], b[at + 2 * i + 1]]);
    let (ends, bw) = (3305 + 8, 3233 + 4); // behind the magic (and the master CRC of the ends)
    for ch in 0..2 {
        for r in 0..16_usize {
            let k = r.wrapping_sub(RANGE_MIN as usize);
            let has = k < scope_core::fe::RANGES;
            for (e, want) in (if has { c.ends[ch][k] } else { [0; 2] }).into_iter().enumerate() {
                assert_eq!(word(ends, 2 * (16 * ch + r) + e), want, "ends ch{ch} r{r} e{e}");
            }
            assert_eq!(
                word(bw, 16 * ch + r),
                if has { c.bw_on[ch][k] } else { 0 },
                "bw ch{ch} r{r}"
            );
        }
    }
}

#[test]
fn a_copy_without_values_has_no_block() {
    assert!(no_value(&copy_of(&none(), 7), BLOCKS));
    let all_but_one = copy_of(&Saved { selfcal: None, ..full(0) }, 7);
    for Stored(part, at, magic, _) in &STORED {
        let there = all_but_one[*at..at + 4] == **magic;
        let of_the_correction = matches!(part, Part::Ends | Part::BwOn | Part::Halves | Part::Mid);
        assert_eq!(there, !of_the_correction, "{part:?}");
    }
}

#[test]
fn the_recorded_bytes_load_and_are_stored_equal() {
    let mut b = copy_of(&none(), 7);
    for Stored(_, at, _, bytes) in &STORED {
        for i in 0..bytes.len() / 2 {
            b[at + i] = u8::from_str_radix(&bytes[2 * i..2 * i + 2], 16).unwrap();
        }
    }
    let (mut d, at) = drive(&b, &[0; SECTOR]);
    let (mut st, found, got) = open(&mut d);
    assert_eq!((found, got), (Found::Loaded, full(0)));
    // the next record holds the same bytes in the other copy
    let mut next = got;
    next.current.measures ^= 1;
    assert!(st.save(&mut d, &mut [0; SECTOR], &DEF, &next, &SlotOp::Keep).unwrap());
    assert_eq!(d.d[at[1] + BLOCKS..at[1] + SECTOR], b[BLOCKS..]);
}

/// A block that is missing, erased, of another magic or damaged in any one byte is not there; every
/// other value loads.
#[test]
fn a_missing_damaged_or_foreign_block_costs_only_itself() {
    let good = copy_of(&full(3), 7);
    for Stored(part, at, _, bytes) in &STORED {
        let len = bytes.len() / 2;
        let want = Some((7, without(3, *part)));
        let answer = |b: &Sector| decode::<M>(b, MASTER, &DEF);
        for fill in [0x00, 0xFF] {
            let mut b = good;
            b[*at..at + len].fill(fill);
            assert_eq!(answer(&b), want, "{part:?} filled with {fill:#x}");
        }
        for i in 0..len {
            let mut b = good;
            b[at + i] ^= 1;
            assert_eq!(answer(&b), want, "{part:?} byte {i}");
        }
        for i in 0..4 {
            let mut b = good;
            b[at + i] ^= 1;
            seal(&mut b, *at, len);
            assert_eq!(answer(&b), want, "{part:?} another magic with a right checksum");
        }
    }
    assert_eq!(decode::<M>(&good, MASTER, &DEF), Some((7, full(3))));
}

/// Values that no build of this firmware stores, under a right checksum.
#[test]
fn a_sound_block_with_unusable_values() {
    let good = copy_of(&full(3), 7);
    // the correction of another master: none of its four blocks is used
    assert_eq!(decode::<M>(&good, MASTER ^ 1, &DEF), Some((7, without(3, Part::Ends))));
    let mut phase = good;
    phase[3218 + 10] = PHASE_PERIOD;
    seal(&mut phase, 3218, 15);
    assert_eq!(decode::<M>(&phase, MASTER, &DEF), Some((7, without(3, Part::Phase))));
    // revision 0: the centre cells count, what they were measured on is not known
    let mut unknown = good;
    unknown[3510 + 8..3510 + 10].fill(0);
    seal(&mut unknown, 3510, 34);
    let want = Saved { selfcal_on: None, ..full(3) };
    assert_eq!(decode::<M>(&unknown, MASTER, &DEF), Some((7, want)));
    unknown[3510 + 4..3510 + 8].fill(0);
    seal(&mut unknown, 3510, 34);
    assert!(copy_of(&want, 7) == unknown, "not known is stored as three zeroes");
}

/// The newest copy lost one block: what belongs to the hardware comes from the older copy, a part
/// of a correction only from the copy of its ends, the generator state only from the record that
/// loads.
#[test]
fn a_block_lost_in_the_newest_copy() {
    let (old, new) = (copy_of(&full(1), 1), copy_of(&full(2), 2));
    for Stored(part, at, _, _) in &STORED {
        let mut torn = new;
        torn[at + 5] ^= 1;
        let older = full(1);
        let want = match part {
            Part::GenZero => Saved { gen_zero: older.gen_zero, ..full(2) },
            Part::Phase => Saved { phase: older.phase, ..full(2) },
            Part::HalfGain => Saved { half_gain: older.half_gain, ..full(2) },
            Part::Ends => Saved { selfcal: older.selfcal, selfcal_on: older.selfcal_on, ..full(2) },
            Part::BwOn | Part::Halves | Part::Mid | Part::Gen => without(2, *part),
        };
        for (a, b) in [(&old, &torn), (&torn, &old)] {
            let (st, found, got) = open(&mut drive(a, b).0);
            assert_eq!((found, st.seq(), got), (Found::Loaded, 2, want), "{part:?}");
        }
    }
}

/// No copy has a valid record (another version, a damaged one): the hardware's blocks load, the
/// settings and the generator state stay the caller's.
#[test]
fn the_blocks_load_without_a_valid_record() {
    let caller = Saved { gen_zero: None, half_gain: [0; 2], ..full(9) };
    for (at, found) in [(4, Found::OtherVersion), (HEADER, Found::Damaged)] {
        let (mut old, mut new) = (copy_of(&full(1), 1), copy_of(&full(2), 2));
        old[at] ^= 1;
        new[at] ^= 1;
        let (st, got_found, got) = open(&mut drive(&old, &new).0);
        let mut want = Saved { gen: caller.gen, ..full(2) };
        want.current.menu = DEF;
        assert_eq!((got_found, st.seq(), got), (found, 2, want));
        // and none at all: every value of the hardware is "never measured"
        for copy in [&mut old, &mut new] {
            copy[BLOCKS..].fill(0xFF);
        }
        let mut want = Saved { gen: caller.gen, ..none() };
        want.current.menu = DEF;
        assert_eq!(open(&mut drive(&old, &new).0).2, want);
    }
}

/// A value that the newest valid record stored as none (a cleared Self-cal correction, a
/// generator zero never set) stays none after a restart: the block of the older copy does not come
/// back. A torn block in the newest copy (`a_block_lost_in_the_newest_copy`) still falls back to
/// the older one.
#[test]
fn a_cleared_value_does_not_come_back_from_the_older_copy() {
    let cleared = Saved { gen: full(2).gen, ..Saved { current: full(2).current, ..none() } };
    for (a, b) in
        [(copy_of(&full(1), 1), copy_of(&cleared, 2)), (copy_of(&cleared, 2), copy_of(&full(1), 1))]
    {
        let (st, found, got) = open(&mut drive(&a, &b).0);
        assert_eq!((found, st.seq(), got), (Found::Loaded, 2, cleared));
    }
    // one value cleared, the others kept
    let part = Saved { gen_zero: None, ..full(2) };
    let (st, _, got) = open(&mut drive(&copy_of(&full(1), 1), &copy_of(&part, 2)).0);
    assert_eq!((st.seq(), got), (2, part));
}

/// A power cut between the flash pages of a save: the record of the newest copy is whole, the
/// pages behind it are still erased. The blocks of the older copy count.
#[test]
fn a_power_cut_before_the_blocks_keeps_the_values_of_the_older_copy() {
    const PAGE: usize = 256;
    let (old, new) = (copy_of(&full(1), 1), copy_of(&full(2), 2));
    let blocks_from = super::CAL_AT;
    assert_eq!(blocks_from % PAGE, 0);
    let mut cut = new;
    cut[blocks_from..].fill(0xFF);
    let (st, found, got) = open(&mut drive(&old, &cut).0);
    assert_eq!((found, st.seq()), (Found::Loaded, 2));
    let (want, now) = (full(1), full(2).current);
    assert_eq!((got.selfcal, got.selfcal_on), (want.selfcal, want.selfcal_on));
    assert_eq!(
        (got.gen_zero, got.half_gain, got.phase),
        (want.gen_zero, want.half_gain, want.phase)
    );
    assert_eq!(got.current, now);
    // the generator state comes only from the record that loads: its block is erased, so none
    // (not full(1).gen)
    assert_eq!(got.gen, None);
}
