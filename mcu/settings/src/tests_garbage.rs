//! Random-input tests of the settings file, the reference store and the upgrade record: random
//! sectors, and valid records mutated with every checksum made right again, so the field decode
//! behind the checks is reached. After a load every field of an accepted record is inside the range
//! its user indexes with (`in_range`).
use super::*;
use crate::nref::RefStore;
use fat::SECTOR;
use fat::test_support::MemDisk as Mem;
use scope_core::refwave;
use scope_core::timebase::{TIMEBASES, Tb};
use std::vec::Vec;

#[path = "../../testdata/garbage.rs"]
mod garbage;

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];

/// A checksum over `payload` bytes at `at` written right after them.
fn seal(b: &mut Sector, at: usize, payload: usize) {
    let crc = crc32(0, &b[at..at + payload]);
    b[at + payload..at + payload + 4].copy_from_slice(&crc.to_le_bytes());
}

/// Every checksum of a copy made right for its current bytes: the record's and each block's.
fn seal_all(b: &mut Sector) {
    let m = stored_m(b);
    if (MENU_MIN..=M).contains(&m) {
        seal(b, 0, record_len(m));
    }
    for block in blocks::BLOCKS {
        seal(b, block.at, block.end() - 4 - block.at);
    }
}

fn random_setup(rng: &mut garbage::Lcg) -> Setup {
    let mut s = Setup::default();
    for i in 0..2 {
        s.ch[i] = Channel {
            on: rng.chance(2),
            coupling: *rng.pick(&[Coupling::Dc, Coupling::Ac, Coupling::Gnd]),
            range: RANGE_MIN + rng.below(u32::from(RANGE_MAX - RANGE_MIN + 1)) as u8,
            pos: rng.below(2 * POS_SPAN as u32 + 1) as i32 - POS_SPAN,
            invert: rng.chance(2),
        };
        s.bw_limit[i] = rng.chance(2);
    }
    s.tb = Tb::ALL[rng.below(TIMEBASES as u32) as usize];
    s.depth = *rng.pick(&[Depth::K4, Depth::K8, Depth::K32]);
    s.trig_source = scope_core::channel::ChannelId::of(rng.below(2) == 1);
    s.slope = *rng.pick(&[Slope::Rising, Slope::Falling]);
    s.sweep = *rng.pick(&[Sweep::Auto, Sweep::Normal, Sweep::Single]);
    s.trig_level_px = i32::from(rng.u16() as i16);
    s.h_pos_ps = i64::from(rng.u32()) << 20 ^ i64::from(rng.u32());
    s.trig_ac = rng.chance(2);
    s
}

fn random_state(rng: &mut garbage::Lcg) -> State<M> {
    let mut menu = [0u8; M];
    menu.iter_mut().for_each(|v| *v = rng.byte() % 4);
    State { setup: random_setup(rng), menu, measures: rng.u16() }
}

/// A valid copy with every block present and some slots used.
fn valid_copy(rng: &mut garbage::Lcg) -> Sector {
    let mut c = scope_core::selfcal::ZERO;
    for v in c.ends.iter_mut().flatten().flatten() {
        *v = rng.u16() as i16;
    }
    for v in c.mid.iter_mut().flatten() {
        *v = rng.byte() as i8;
    }
    let mut gen = [0u8; GEN_SAVED_LEN];
    gen.iter_mut().for_each(|v| *v = rng.byte());
    let s = Saved {
        current: random_state(rng),
        selfcal: Some(c),
        selfcal_on: Some(CalOn { image: rng.u16(), build: rng.u16(), rev: 1 + rng.u16() % 7 }),
        gen_zero: Some(rng.u16() as i16),
        half_gain: [rng.u16() as i16, rng.u16() as i16],
        phase: Some(CapPhase {
            key: PhaseKey { image: rng.u16(), build: rng.u16(), kind: rng.u16() },
            phase: rng.byte(),
        }),
        gen: Some(gen),
    };
    let mut b = [0u8; SECTOR];
    for i in 0..SLOTS {
        if rng.chance(2) {
            encode(
                &s,
                &SlotOp::Put(Slot::ALL[i], random_state(rng)),
                if i > 0 { Slots::Kept } else { Slots::Empty },
                Context { seq: rng.u32(), master: MASTER, defaults: &DEF },
                &mut b,
            );
        }
    }
    encode(
        &s,
        &SlotOp::Keep,
        Slots::Kept,
        Context { seq: rng.u32(), master: MASTER, defaults: &DEF },
        &mut b,
    );
    assert!(check::<M>(&b).is_some());
    b
}

/// Values a byte of a record is mutated to: the bounds of the ranges the decode checks, else any
/// byte.
fn mutated_byte(rng: &mut garbage::Lcg) -> u8 {
    if rng.chance(2) {
        *rng.pick(&[
            0,
            1,
            2,
            3,
            4,
            13,
            14,
            15,
            16,
            27,
            28,
            29,
            63,
            64,
            0x7F,
            0x80,
            0xFE,
            0xFF,
            RANGE_MIN,
            RANGE_MAX,
            RANGE_MIN - 1,
            RANGE_MAX + 1,
        ])
    } else {
        rng.byte()
    }
}

/// 1..=4 byte changes in a valid copy (setup fields most often), then every checksum right again
/// (one round in eight keeps the damaged ones: the rejects).
fn mutate(rng: &mut garbage::Lcg, b: &mut Sector) {
    let l = state_len(stored_m(b).clamp(MENU_MIN, M));
    for _ in 0..1 + rng.below(4) {
        let at = match rng.below(8) {
            0 => rng.below(HEADER as u32) as usize,
            1..=3 => HEADER + rng.below(SETUP_LEN as u32) as usize,
            4 => {
                HEADER
                    + (1 + rng.below(SLOTS as u32) as usize) * l
                    + rng.below(SETUP_LEN as u32) as usize
            }
            5 => HEADER + rng.below(((1 + SLOTS) * l) as u32) as usize,
            6 => CAL_AT + rng.below((blocks::HALF_GAIN.end() - CAL_AT) as u32) as usize,
            _ => rng.below(SECTOR as u32) as usize,
        };
        b[at] = mutated_byte(rng);
    }
    if !rng.chance(8) {
        seal_all(b);
    }
}

/// Every field of a loaded Setup is inside the range its user indexes with: the channel range and
/// position (front end tables), the timebase (`TB_LABEL`), the trigger source (2 channels), the
/// trigger qualifier indices (time, band, holdoff tables), the depth (it fits the channel count). A
/// byte that is read as any value (trigger level, horizontal position, measures mask) is re-clamped
/// by its user, see `decode_setup`.
fn in_range(s: &Setup) {
    for c in &s.ch {
        assert!((RANGE_MIN..=RANGE_MAX).contains(&c.range), "range {}", c.range);
        assert!((-POS_SPAN..=POS_SPAN).contains(&c.pos), "pos {}", c.pos);
    }
    assert!((s.tb as usize) < TIMEBASES);
    assert!(s.trig_source as u8 <= 1);
    assert!(
        (s.trig_qual.time as usize) < TRIG_TIMES
            && (s.trig_qual.band as usize) < TRIG_BANDS
            && (s.trig_qual.holdoff as usize) < TRIG_HOLDOFFS
    );
    let on = [s.ch[0].on, s.ch[1].on];
    assert_eq!(
        scope_core::focus::coerce_depth(on, s.depth, false),
        s.depth,
        "depth {:?} with channels {on:?}",
        s.depth
    );
    // the record a load accepted encodes and decodes to itself
    let mut e = [0u8; SETUP_LEN];
    encode_setup(s, &mut e);
    assert_eq!(decode_setup(&e).as_ref(), Some(s));
}

#[derive(Default, Debug)]
struct Reached {
    accepted: u32,
    rejected: u32,
    /// Accepted copies whose Setup differs from the one the round started from: the field decode
    /// was reached.
    changed: u32,
    blocks: u32,
    opened: u32,
    slots: u32,
}

/// What every decode entry does on one sector: never a panic; an accepted copy is in range.
fn load_all(b: &Sector, reached: &mut Reached) -> Option<Saved<M>> {
    let master =
        u32::from_le_bytes(b[blocks::ENDS.at + 4..blocks::ENDS.at + 8].try_into().unwrap());
    // the blocks are read one by one as the scan does, valid copy or not
    let _ = (get_cal(b, master), get_cal_on(b), blocks::get_gn(b), get_ph(b), get_gz(b), get_hg(b));
    let mut slots = 0;
    for slot in Slot::ALL {
        if let Some(st) = decode_slot::<M>(b, &DEF, slot) {
            in_range(&st.setup);
            slots += 1;
        }
    }
    match decode::<M>(b, master, &DEF) {
        Some((seq, s)) => {
            assert_eq!(check::<M>(b), Some(seq));
            in_range(&s.current.setup);
            reached.accepted += 1;
            reached.slots += slots;
            reached.blocks += u32::from(s.selfcal.is_some())
                + u32::from(s.gen.is_some())
                + u32::from(s.phase.is_some());
            Some(s)
        }
        None => {
            assert_eq!(check::<M>(b), None);
            assert_eq!(slots, 0, "slots of a copy that does not check");
            reached.rejected += 1;
            None
        }
    }
}

#[test]
fn settings_record_survives_mutated_and_random_sectors() {
    let mut reached = Reached::default();
    garbage::run("settings record", 0x5E71_0001, garbage::ROUNDS, |rng, round| {
        let b = if round % 4 == 3 {
            // random bytes behind a right magic, version and stored M, checksums right: the field
            // decode on noise
            let mut b = [0u8; SECTOR];
            b.iter_mut().for_each(|v| *v = rng.byte());
            b[0..4].copy_from_slice(&MAGIC);
            b[4..6].copy_from_slice(&VERSION.to_le_bytes());
            b[6..8].copy_from_slice(
                &((MENU_MIN + rng.below((M - MENU_MIN) as u32 + 1) as usize) as u16).to_le_bytes(),
            );
            b[12] = rng.byte();
            seal_all(&mut b);
            b
        } else if round % 4 == 2 {
            // fully random sector
            let mut b = [0u8; SECTOR];
            b.iter_mut().for_each(|v| *v = rng.byte());
            b
        } else {
            let mut b = valid_copy(rng);
            let first = decode::<M>(&b, MASTER, &DEF).unwrap().1.current.setup;
            mutate(rng, &mut b);
            if let Some(s) = load_all(&b, &mut reached) {
                reached.changed += u32::from(s.current.setup != first);
            }
            return;
        };
        load_all(&b, &mut reached);
    });
    std::eprintln!("settings record: {reached:?}");
    assert!(reached.accepted > 200 && reached.rejected > 200, "{reached:?}");
    assert!(reached.changed > 50, "mutated fields reached the field decode: {reached:?}");
    assert!(reached.blocks > 0 && reached.slots > 0, "{reached:?}");
}

/// The first byte offset of each stored copy of NSETUP.BIN on the made-up drive (a sector holding
/// the magic).
fn copy_offsets(m: &Mem) -> Vec<usize> {
    (0..m.d.len() / SECTOR).map(|i| i * SECTOR).filter(|&a| m.d[a..a + 4] == MAGIC).collect()
}

#[test]
fn settings_store_survives_mutated_copies_on_the_drive() {
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let mut out = Saved {
        current: State { setup: Setup::default(), menu: DEF, measures: 0 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (mut st, _) = Store::open(&mut m, &mut buf, true, MASTER, &mut out).unwrap();
    let mut rng0 = garbage::Lcg::new(1);
    for k in 0..2 {
        out.current = random_state(&mut rng0);
        assert_eq!(
            st.save(&mut m, &mut buf, &DEF, &out, &SlotOp::Put(Slot::ALL[k], out.current)),
            Ok(true)
        );
    }
    let at = copy_offsets(&m);
    assert_eq!(at.len(), 2, "both copies written");
    let mut reached = Reached::default();
    garbage::run("settings store", 0x5E71_0002, garbage::ROUNDS / 4, |rng, _| {
        // state kept across rounds: the drive keeps what the last round's open / save left
        for &a in &at {
            let mut copy = if rng.chance(3) {
                m.d[a..a + SECTOR].try_into().unwrap()
            } else {
                valid_copy(rng)
            };
            if rng.chance(4) {
                copy.iter_mut().for_each(|v| *v = rng.byte());
            } else {
                mutate(rng, &mut copy);
            }
            m.d[a..a + SECTOR].copy_from_slice(&copy);
        }
        m.writes.clear();
        let mut out = Saved {
            current: State { setup: Setup::default(), menu: DEF, measures: 0 },
            selfcal: None,
            selfcal_on: None,
            gen_zero: None,
            half_gain: [0; 2],
            phase: None,
            gen: None,
        };
        let opened = Store::open(&mut m, &mut buf, false, MASTER, &mut out);
        let Ok((mut st, found)) = opened else { return };
        if found == Found::Loaded {
            reached.opened += 1;
            in_range(&out.current.setup);
        }
        for slot in Slot::ALL {
            if let Ok(Some(s)) = st.load_slot(&mut m, &mut buf, &DEF, slot) {
                in_range(&s.setup);
                reached.slots += 1;
            }
        }
        // a save over what is found: writes only the two copies, one sector each
        let _ = st.save(
            &mut m,
            &mut buf,
            &DEF,
            &out,
            &SlotOp::Put(Slot::ALL[rng.below(SLOTS as u32) as usize], out.current),
        );
        assert!(
            m.writes.len() <= 2 && m.writes.iter().all(|&w| at.contains(&(w as usize))),
            "writes {:x?}",
            m.writes
        );
    });
    std::eprintln!("settings store: {reached:?}");
    assert!(reached.opened > 100 && reached.slots > 100, "{reached:?}");
}

/// The reference store: random and mutated NREF.BIN clusters (record CRC right again) load or read
/// empty, never a panic; a loaded record is inside the ranges its user indexes with.
#[test]
fn reference_store_survives_mutated_clusters() {
    use scope_core::spans::Span;
    let mut m = Mem::new(crate::test_drive::drive());
    let mut buf = [0u8; SECTOR];
    let mut st = RefStore::open(&mut m, &mut buf, true).unwrap();
    let info = refwave::Info { source: 0, range: RANGE_MIN, tb: Tb::Ns50, probe: 0 };
    let spans: Vec<Span> = (0..refwave::COLS)
        .map(|c| Span { top: (c % 50) as i8, bottom: -((c % 40) as i8) })
        .collect();
    let mut rec = [0u8; SECTOR];
    assert!(refwave::encode(&info, &spans, &mut rec));
    let mut at = Vec::new();
    for slot in 0..refwave::SLOTS {
        m.writes.clear();
        st.save_slot(&mut m, &rec, slot).unwrap();
        at.push(m.writes[0] as usize);
    }
    let mut reached = (0u32, 0u32);
    garbage::run("reference store", 0x5E71_0003, 4 * garbage::ROUNDS, |rng, _| {
        let slot = rng.below(refwave::SLOTS as u32) as usize;
        let mut c = rec;
        match rng.below(10) {
            0 => c.iter_mut().for_each(|v| *v = rng.byte()),
            _ => {
                for _ in 0..1 + rng.below(4) {
                    // header, scales, words or anywhere; 0xFF = the erased state of an unwritten
                    // cluster
                    let i = if rng.chance(3) {
                        rng.below(10)
                    } else {
                        rng.below(refwave::RECORD_LEN as u32)
                    } as usize;
                    c[i] = mutated_byte(rng);
                }
                if !rng.chance(8) {
                    let n = refwave::RECORD_LEN - 4;
                    let crc = crc32(0, &c[..n]);
                    c[n..refwave::RECORD_LEN].copy_from_slice(&crc.to_le_bytes());
                }
            }
        }
        m.d[at[slot]..at[slot] + SECTOR].copy_from_slice(&c);
        m.writes.clear();
        match st.load_slot(&mut m, &mut buf, slot).unwrap().ok() {
            Some(i) => {
                reached.0 += 1;
                assert!(
                    i.source <= 1
                        && (RANGE_MIN..=RANGE_MAX).contains(&i.range)
                        && (i.tb as usize) < TIMEBASES
                );
                assert!((i.probe as usize) < scope_core::user::PROBE_FACTOR.len());
                for w in refwave::words(&buf) {
                    let (bottom, top) = (i32::from(w & 0xFF) - 128, i32::from(w >> 8) - 128);
                    assert!(
                        w == refwave::EMPTY_RECORD_WORD
                            || (-100 <= bottom && bottom <= top && top <= 99),
                        "word {w:#x}"
                    );
                }
            }
            None => reached.1 += 1,
        }
        assert!(m.writes.is_empty(), "a load writes nothing");
    });
    std::eprintln!("reference store: loaded {} empty {}", reached.0, reached.1);
    assert!(reached.0 > 100 && reached.1 > 100);
}

/// The upgrade record: `plan` on random flash pages (random log, torn words, any word 2) never
/// panics, never writes words 0 to 3 outside a rewrite, programs only erased words, reaches the
/// wanted flag, and refuses an unknown flag.
#[test]
fn upgrade_record_plan_on_random_pages() {
    use crate::upgrade_record::{
        Flag, LOG_PAIRS, PAGE_BYTES, PAGE_WORDS, PageSource, Plan, Wanted, holds, plan, state, word,
    };
    let mut seen = [0u32; 5];
    garbage::run("upgrade record", 0x5E71_0004, garbage::ROUNDS, |rng, _| {
        let mut flash: Vec<u32> =
            (0..PAGE_WORDS).map(|_| if rng.chance(2) { 0xFFFF_FFFF } else { rng.u32() }).collect();
        let any = rng.u32();
        flash[2] = *rng.pick(&[0, 1, 0xFFFF_FFFF, 2, any, 0x8000_0000]);
        // a log of random length: marks, torn words and erased words in random places
        let used = match rng.below(6) {
            0 => 0,
            1 => LOG_PAIRS,
            _ => rng.below(LOG_PAIRS as u32 + 1) as usize,
        };
        for pair in 0..LOG_PAIRS {
            for half in 0..2 {
                let at = 4 + 2 * pair + half;
                flash[at] = if pair >= used {
                    0xFFFF_FFFF
                } else {
                    let any = rng.u32();
                    *rng.pick(&[
                        0xA5A5_A5A5,
                        0x5A5A_5A5A,
                        0xFFFF_FFFF,
                        0xFFFF_FFFF,
                        0xA5A5_A5A5 | 0xF00,
                        any,
                    ])
                };
            }
        }
        let len = PAGE_BYTES + rng.below(2048) as usize;
        let mut page: Vec<u8> = rng.bytes(len);
        let before = page.clone();
        let (held, armed) = (rng.chance(3), rng.chance(2));
        let source = if held { PageSource::Kept } else { PageSource::Flash };
        let wanted = if armed { Wanted::Armed } else { Wanted::Idle };
        match plan(&mut page, source, wanted, |i| flash[i]) {
            Ok(Plan::Append { .. }) => {
                assert!(!held);
                assert_eq!(page, before, "an append leaves the block alone");
                let writes = plan(&mut page, PageSource::Flash, wanted, |i| flash[i])
                    .unwrap()
                    .writes()
                    .to_vec();
                assert!(!writes.is_empty());
                for (index, _) in &writes {
                    assert!(*index >= 4, "word {index} of the fixed head");
                    assert_eq!(flash[*index], 0xFFFF_FFFF, "program of a word that is not erased");
                }
                let mut after = flash.clone();
                for (index, value) in writes {
                    after[index] = value;
                }
                assert!(holds(wanted, |i| after[i]), "the writes do not reach the flag");
                seen[0] += 1;
            }
            Ok(Plan::Rewrite) => {
                assert_eq!(word(&page, 2), u32::from(armed));
                for i in (0..PAGE_WORDS).filter(|&i| i != 2) {
                    let want = match (held, i) {
                        (true, _) => word(&before, i),
                        (false, 0 | 1 | 3) => flash[i],
                        _ => 0xFFFF_FFFF,
                    };
                    assert_eq!(word(&page, i), want, "word {i}");
                }
                assert_eq!(page[PAGE_BYTES..], before[PAGE_BYTES..], "the block past the page");
                seen[1] += u32::from(!held);
                seen[2] += u32::from(held);
            }
            Ok(Plan::Done) => {
                assert!(!held && holds(wanted, |i| flash[i]));
                seen[3] += 1;
            }
            Err(w) => {
                assert!(!held && state(|i| flash[i]) == Flag::Unknown && w == flash[2]);
                seen[4] += 1;
            }
        }
    });
    assert!(seen.iter().all(|&n| n > 20), "{seen:?}");
}
