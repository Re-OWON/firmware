//! Host tests: record codec, A/B newest-wins, power cut during a save = the old copy loads, host
//! change over USB, file creation on the made-up drive image (testdata/drive.rs) and on a mkfs.fat
//! superfloppy (fsck.fat -n clean, mtools read-back).
use super::blocks::{ENDS_V1, PHASE_PERIOD};
use super::*;
use crate::store::{content_crc, newer};
use fat::Disk;
use fat::{SECTOR, Volume};
use scope_core::timebase::{TIMEBASES, Tb};
use std::process::Command;

/// Menu value count of the test records (the fw passes ui::menu::SETTINGS).
const M: usize = 37;

use fat::test_support::MemDisk as Mem;

// Places of the blocks in a copy.
const GZ_AT: usize = blocks::GEN_ZERO.at;
const PH_AT: usize = blocks::PHASE.at;
const BW_AT: usize = blocks::BW_ON.at;
const CAL2_AT: usize = blocks::ENDS.at;
const GN_AT: usize = blocks::GEN.at;
const GN_LEN: usize = blocks::GEN.end() - GN_AT;
const AD_AT: usize = blocks::HALVES.at;
const MC_AT: usize = blocks::MID.at;
const MC_LEN: usize = blocks::MID.end() - MC_AT;
/// Bytes of the centre block in front of its cells.
const MC_HEAD: usize = 4 + 3 * 2;
const HG_AT: usize = blocks::HALF_GAIN.at;
/// The capture phase block with its checksum, and without it.
const PH_LEN: usize = blocks::PHASE.end() - PH_AT;
const PH_PAYLOAD: usize = PH_LEN - 4;
/// Payload of the correction block of the first format.
const CAL_PAYLOAD: usize = 2 * 16 * 2 * 2;
const CAL_LEN: usize = 4 + CAL_PAYLOAD + 4;

/// The test unit's `master_crc`; the wrappers below bind every codec call of the tests to it, so a
/// test about the binding itself passes another master to the `super::` function.
const MASTER: u32 = 0x4D41_5354;

/// The factory menu values the tests pass (what the fw takes from ui::menu): a value no test state
/// uses at its tail.
const DEF_V: u8 = 0xDE;
const DEF: [u8; M] = [DEF_V; M];

fn encode<const N: usize>(s: &Saved<N>, op: &SlotOp<N>, from: Slots, seq: u32, out: &mut Sector) {
    super::encode(s, op, from, Context { seq, master: MASTER, defaults: &[DEF_V; N] }, out);
}

fn decode<const N: usize>(b: &Sector) -> Option<(u32, Saved<N>)> {
    super::decode(b, MASTER, &[DEF_V; N])
}

fn get_cal(b: &Sector) -> Option<Correction> {
    super::get_cal(b, MASTER)
}

fn drive() -> Mem {
    Mem::new(crate::test_drive::drive())
}

/// Unique temp file names (tests run in parallel threads of one process).
fn unique(name: &str) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("settings_test_{}_{n}_{name}.img", std::process::id()))
}

fn superfloppy() -> Mem {
    let p = unique("mkfs");
    let st = Command::new("mkfs.fat")
        .args(["-C", "-F", "12", "-S", "4096", "-s", "1", "-f", "1", "-r", "512", "-n", "HDS"])
        .arg(&p)
        .arg("8000")
        .output()
        .expect("mkfs.fat (dosfstools) missing");
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
    let m = Mem::new(std::fs::read(&p).unwrap());
    std::fs::remove_file(&p).unwrap();
    m
}

fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = unique(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

pub(super) fn fsck_clean(name: &str, vol: &[u8]) {
    let p = tmp(name, vol);
    let out = Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fsck.fat {name}: {text}");
}

fn mtype(name: &str, vol: &[u8], path: &str) -> Vec<u8> {
    let p = tmp(name, vol);
    let out = Command::new("mcopy")
        .arg("-n")
        .arg("-i")
        .arg(&p)
        .arg(format!("::{path}"))
        .arg("-")
        .output()
        .expect("mtools missing");
    std::fs::remove_file(&p).unwrap();
    assert!(out.status.success(), "mcopy {path}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn state(k: u8) -> State<M> {
    let mut s = Setup::default();
    s.ch[1] = Channel {
        on: k & 1 == 0,
        coupling: Coupling::Gnd,
        range: RANGE_MIN + k % 10,
        pos: -(i32::from(k) % POS_SPAN),
        invert: false,
    };
    s.bw_limit = [true, k & 2 != 0];
    s.tb = Tb::ALL[usize::from(k) % TIMEBASES];
    s.depth = Depth::K8;
    s.trig_source = scope_core::channel::ChannelId::Ch2;
    s.slope = Slope::Falling;
    s.sweep = Sweep::Single;
    s.trig_level_px = -300 + i32::from(k);
    s.h_pos_ps = -1_000_000_007 * i64::from(k);
    s.trig_ac = k % 2 == 1;
    let mut menu = [0u8; M];
    for (i, v) in menu.iter_mut().enumerate() {
        *v = (i as u8).wrapping_mul(7).wrapping_add(k);
    }
    State { setup: s, menu, measures: 0x5A00 | u16::from(k) }
}

fn saved(k: u8) -> Saved<M> {
    Saved {
        current: state(k),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    }
}

/// The by-value shape over the in-place API: (store, Some(content) | None); checks `out` is
/// untouched without a valid copy.
fn open_<D: Disk>(
    disk: &mut D,
    buf: &mut Sector,
    create: bool,
) -> Result<(Store, Option<Saved<M>>), Error<D::Error>> {
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let untouched = out;
    let (st, found) = Store::open(disk, buf, create, MASTER, &mut out)?;
    let mut cmp = out;
    cmp.selfcal = None; // the self-cal block loads without a valid settings record too
    assert!(found == Found::Loaded || cmp == untouched, "out written without a valid copy");
    Ok((st, (found == Found::Loaded).then_some(out)))
}

/// The setup bytes of the default Setup with `change`; it decodes to the same Setup.
fn round_trip(change: impl FnOnce(&mut Setup)) -> [u8; SETUP_LEN] {
    let mut s = Setup::default();
    change(&mut s);
    let mut b = [0; SETUP_LEN];
    encode_setup(&s, &mut b);
    assert_eq!(decode_setup(&b), Some(s));
    b
}

/// The bytes are those of the records on the drives: they never change.
#[test]
fn every_enum_value_of_the_setup_keeps_its_byte_and_loads_as_itself() {
    for (byte, tb) in (0u8..).zip(Tb::ALL) {
        assert_eq!(round_trip(|s| s.tb = tb)[at::TB], byte, "{}", tb.label());
    }
    for (byte, source) in (0u8..).zip(ChannelId::BOTH) {
        assert_eq!(round_trip(|s| s.trig_source = source)[at::TRIG_SOURCE], byte);
    }
    for (byte, sweep) in (0u8..).zip(Sweep::ALL) {
        assert_eq!(round_trip(|s| s.sweep = sweep)[at::SWEEP], byte);
    }
    use TrigKind::{Edge, Pulse, Runt, Serial, Timeout, Window};
    let kinds = [Edge, Pulse, Timeout, Runt, TrigKind::Slope, Window, Serial];
    for (byte, kind) in (0u8..).zip(kinds) {
        let mut b = round_trip(|s| s.trig_qual.kind = kind);
        assert_eq!(b[at::TRIG_KIND], byte);
        b[at::TRIG_KIND] = kinds.len() as u8;
        assert_eq!(decode_setup(&b), None, "a type no build wrote");
    }
}

#[test]
fn codec_round_trip_and_rejects() {
    let mut b = [0u8; SECTOR];
    for k in [0u8, 5, 200] {
        let s = saved(k);
        encode(&s, &SlotOp::Keep, Slots::Empty, 0xFFFF_FFF0u32.wrapping_add(u32::from(k)), &mut b);
        assert_eq!(decode::<M>(&b), Some((0xFFFF_FFF0u32.wrapping_add(u32::from(k)), s)));
        assert!(crate::tests_blocks::no_value(&b, record_len(M) + 4));
    }
    let d = Saved {
        current: State { setup: Setup::default(), menu: [0; M], measures: 0 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    encode(&d, &SlotOp::Keep, Slots::Empty, 1, &mut b);
    assert_eq!(decode::<M>(&b), Some((1, d)));
    // Other M: more menu values than the record holds loads (the rest = defaults), fewer is
    // rejected; erased, torn, one flipped bit, out-of-range field with a valid CRC.
    let wide = decode::<{ M + 1 }>(&b).unwrap();
    assert_eq!(
        (wide.0, wide.1.current.menu[..M] == d.current.menu, wide.1.current.menu[M]),
        (1, true, DEF_V)
    );
    assert_eq!(decode::<{ M - 1 }>(&b), None);
    assert_eq!(decode::<M>(&[0xFF; SECTOR]), None);
    assert_eq!(decode::<M>(&[0; SECTOR]), None);
    let mut t = b;
    t[100..].fill(0xFF);
    assert_eq!(decode::<M>(&t), None);
    for bit in [0usize, 8 * 13 + 3, 8 * (record_len(M) + 3) + 7] {
        let mut f = b;
        f[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(decode::<M>(&f), None, "bit {bit}");
    }
    let n = record_len(M);
    for (at, v) in [
        (HEADER + 2, RANGE_MAX + 1),
        (HEADER + 1, 3),
        (HEADER + 12, TIMEBASES as u8),
        (HEADER + 12, 255),
        (HEADER + 16, 3),
    ] {
        let mut f = b;
        f[at] = v;
        let crc = crc32(0, &f[..n]);
        f[n..n + 4].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(decode::<M>(&f), None, "field at {at} = {v}");
    }
    // Position past the span.
    let mut s = d;
    s.current.setup.ch[0].pos = POS_SPAN + 1;
    encode(&s, &SlotOp::Keep, Slots::Empty, 2, &mut b);
    assert_eq!(decode::<M>(&b), None);
}

#[test]
fn newer_wraps() {
    assert!(newer(2, 1) && !newer(1, 2) && !newer(5, 5));
    assert!(newer(0, u32::MAX) && newer(3, 0xFFFF_FFF0));
}

/// Create on the drive image (SYSTEM directory, TABLE.BIN untouched), alternate A/B, reopen =
/// newest.
#[test]
fn create_save_reopen_on_the_unit_drive() {
    let mut m = drive();
    let table0 = mtype("t0", &m.d[0x3F000..], "SYSTEM/TABLE.BIN");
    let mut buf = [0u8; SECTOR];
    assert_eq!(open_(&mut m, &mut buf, false).unwrap_err(), Error::Fat(fat::Error::NotFound));
    let (mut st, loaded) = open_(&mut m, &mut buf, true).unwrap();
    assert_eq!(loaded, None);
    assert_eq!(st.seq(), 0);
    let created = m.writes.len();
    let mut copies = vec![];
    for k in 0..5u8 {
        assert!(st.save(&mut m, &mut buf, &DEF, &saved(k), &SlotOp::Keep).unwrap());
        copies.push(*m.writes.last().unwrap());
        // Unchanged content: no flash write.
        let n = m.writes.len();
        assert!(!st.save(&mut m, &mut buf, &DEF, &saved(k), &SlotOp::Keep).unwrap());
        assert_eq!(m.writes.len(), n);
        let (st2, l2) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
        assert_eq!((st2.seq(), l2), (u32::from(k) + 1, Some(saved(k))));
    }
    assert_eq!(m.writes.len(), created + 5, "one sector per save");
    assert!(
        copies[0] != copies[1] && copies[0] == copies[2] && copies[1] == copies[3],
        "A/B alternate: {copies:x?}"
    );
    let vol = &m.d[0x3F000..];
    fsck_clean("unit", vol);
    let file = mtype("unit_f", vol, "SYSTEM/NSETUP.BIN");
    assert_eq!(file.len(), 2 * SECTOR);
    assert_eq!(decode::<M>(file[..SECTOR].try_into().unwrap()).unwrap().0, 5);
    assert_eq!(decode::<M>(file[SECTOR..].try_into().unwrap()).unwrap().0, 4);
    assert_eq!(mtype("t1", vol, "SYSTEM/TABLE.BIN"), table0);
}

/// Power cut during a save (torn at several points) -> the previous record loads; the next save
/// succeeds.
#[test]
fn power_cut_keeps_the_old_copy() {
    let n = record_len(M) + 4;
    for torn in [0usize, 12, 13, 400, n - 1, n, SECTOR - 1] {
        let mut m = superfloppy();
        let mut buf = [0u8; SECTOR];
        let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
        for k in 0..3u8 {
            st.save(&mut m, &mut buf, &DEF, &saved(k), &SlotOp::Keep).unwrap();
        }
        m.cut = Some((m.writes.len(), torn));
        assert_eq!(
            st.save(&mut m, &mut buf, &DEF, &saved(9), &SlotOp::Keep),
            Err(Error::Fat(fat::Error::Disk(())))
        );
        // Record incomplete -> the old copy; complete (CRC programmed) -> the new one.
        let want = if torn >= n { (4, Some(saved(9))) } else { (3, Some(saved(2))) };
        let (mut st2, l) = open_(&mut m, &mut buf, true).unwrap();
        assert_eq!((st2.seq(), l), want, "torn {torn}");
        assert!(st2.save(&mut m, &mut buf, &DEF, &saved(10), &SlotOp::Keep).unwrap());
        let (st3, l) = open_(&mut m, &mut buf, false).unwrap();
        assert_eq!((st3.seq(), l), (want.0 + 1, Some(saved(10))));
        fsck_clean("cut", &m.d);
    }
}

/// Superfloppy (host reformat without MBR): SYSTEM is created too; a deleted or replaced file is
/// never re-created by save (USB owns metadata), a host change of the entry -> remount + lookup
/// once.
#[test]
fn superfloppy_and_host_changes() {
    let mut m = superfloppy();
    let mut buf = [0u8; SECTOR];
    let (mut st, l) = open_(&mut m, &mut buf, true).unwrap();
    assert_eq!(l, None);
    st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Keep).unwrap();
    fsck_clean("sf", &m.d);
    assert_eq!(mtype("sf_f", &m.d, "SYSTEM/NSETUP.BIN").len(), 2 * SECTOR);
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, PATH).unwrap().unwrap();
    // Host deletes the file (first name byte 0xE5): save fails NotFound, nothing created.
    let mut ent = [0u8; 32];
    m.read(e.at, &mut ent).unwrap();
    let sec = e.at - e.at % SECTOR as u32;
    let mut s = [0u8; SECTOR];
    m.read(sec, &mut s).unwrap();
    s[(e.at - sec) as usize] = 0xE5;
    m.write_sector(sec, &s).unwrap();
    let n = m.writes.len();
    assert_eq!(
        st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Keep),
        Err(Error::Fat(fat::Error::NotFound))
    );
    assert_eq!(m.writes.len(), n);
    // Undelete with a wrong size: BadFile, nothing written.
    s[(e.at - sec) as usize] = ent[0];
    s[(e.at - sec) as usize + 28..(e.at - sec) as usize + 32]
        .copy_from_slice(&(3 * SECTOR as u32).to_le_bytes());
    m.write_sector(sec, &s).unwrap();
    let n = m.writes.len();
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Keep), Err(Error::BadFile));
    assert_eq!(open_(&mut m, &mut buf, true).unwrap_err(), Error::BadFile);
    assert_eq!(m.writes.len(), n);
}

/// A mask with the Gain / Phase / Delay bits (12-14) survives the record unchanged; the old
/// masks (bits 0-14) keep their types and bit 15 (Duty) is stored like any other.
#[test]
fn measures_mask_keeps_the_pair_type_bits() {
    let mut b = [0u8; SECTOR];
    for mask in [1u16 << 14, 0x7003, 0x4000 | 0x1000 | 0x0007, 0x8000, 0x8001] {
        let mut s = saved(1);
        s.current.measures = mask;
        encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
        assert_eq!(decode::<M>(&b).map(|(_, d)| d.current.measures), Some(mask));
    }
}

/// A record that a load would reject (position past the span) is never written. A time base
/// past the last step cannot be in a `Setup`; its stored byte is poked in
/// `codec_round_trip_and_rejects`.
#[test]
fn save_refuses_an_invalid_record() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut bad = saved(1);
    bad.current.setup.ch[0].pos = POS_SPAN + 1;
    let n = m.writes.len();
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &bad, &SlotOp::Keep), Err(Error::Invalid));
    assert_eq!((m.writes.len(), st.seq()), (n, 0), "nothing written, seq kept");
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Keep), Ok(true));
}

/// Through the store: after a host quick format (FAT + root cleared, the old SYSTEM directory
/// cluster still holds the stale entry) a save writes nothing anywhere.
#[test]
fn quick_format_save_writes_nothing() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Keep).unwrap();
    let v = Volume::mount(&mut m).unwrap();
    let mut fat = [0u8; SECTOR];
    fat[..3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    m.d[v.root as usize..v.data as usize].fill(0);
    let before = m.d.clone();
    let n = m.writes.len();
    assert_eq!(
        st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Keep),
        Err(Error::Fat(fat::Error::NotFound))
    );
    assert_eq!(m.writes.len(), n);
    assert!(m.d == before, "no byte changed");
}

/// The host replaces the file by a copy whose records carry higher seqs; the next save continues
/// above the highest seq on the drive (into the older copy), so it wins at the next load.
#[test]
fn host_replace_continues_from_the_highest_seq() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Keep).unwrap();
    st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Keep).unwrap();
    // Host: delete NSETUP.BIN, write a restored one into new clusters (seq 10 in copy A, 9 in copy
    // B).
    let v = Volume::mount(&mut m).unwrap();
    let old = v.lookup(&mut m, PATH).unwrap().unwrap();
    let sec = old.at - (old.at - v.base) % SECTOR as u32;
    let mut s = [0u8; SECTOR];
    m.read(sec, &mut s).unwrap();
    s[(old.at - sec) as usize] = 0xE5;
    m.write_sector(sec, &s).unwrap();
    let e = v.create(&mut m, &mut buf, DIR, FILE.name, COPIES).unwrap();
    assert_ne!(e.cluster, old.cluster);
    for (i, (k, seq)) in [(5u8, 10u32), (6, 9)].into_iter().enumerate() {
        encode(&saved(k), &SlotOp::Keep, Slots::Empty, seq, &mut buf);
        v.write_block_at(&mut m, PATH, &e, i as u32, &buf).unwrap();
    }
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(7), &SlotOp::Keep), Ok(true));
    assert_eq!(st.seq(), 11);
    let (st2, l) = open_(&mut m, &mut buf, false).unwrap();
    assert_eq!((st2.seq(), l), (11, Some(saved(7))));
    // A restored record equal to ours is not written again.
    let n = m.writes.len();
    let mut st3 = st2;
    assert_eq!(st3.save(&mut m, &mut buf, &DEF, &saved(7), &SlotOp::Keep), Ok(false));
    assert_eq!(m.writes.len(), n);
}

#[test]
fn selfcal_block_survives_version_change_and_factory() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0][0] = -12;
    c[scope_core::channel::ChannelId::Ch2][9][1] = 300;
    c.bw_on[0][0] = 7;
    c.bw_on[1][1] = -3;
    s.selfcal = Some(c);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    // A correction-only change is written (content CRC covers the blocks, the BW cell too);
    // unchanged is not.
    let mut s2 = s;
    s2.selfcal.as_mut().unwrap()[scope_core::channel::ChannelId::Ch1][1][1] = 1;
    assert!(st.save(&mut m, &mut buf, &DEF, &s2, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s2, &SlotOp::Keep).unwrap());
    s2.selfcal.as_mut().unwrap().bw_on[1][9] = 2;
    assert!(st.save(&mut m, &mut buf, &DEF, &s2, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s2, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.unwrap().selfcal, s2.selfcal);
    // Factory reset keeps the calibration.
    // (the caller saves the defaults with the block it holds: the store writes both)
    let mut f = s2;
    f.current = state(0);
    assert!(st.save(&mut m, &mut buf, &DEF, &f, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    let l = l.unwrap();
    assert_eq!((l.selfcal, l.current), (s2.selfcal, state(0)));
    // Another settings VERSION in both copies: settings load as the caller's defaults, the
    // calibration stays and the seq continues from the highest header (the next save is the
    // newest).
    let n = m.writes.len();
    for a in [m.writes[n - 1], m.writes[n - 2]] {
        m.d[a as usize + 4] = 0x7F;
    }
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (mut st3, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_ne!(found, Found::Loaded);
    assert_eq!((out.current, out.selfcal), (state(99), s2.selfcal));
    assert_eq!(st3.seq(), 4);
    out.current = state(3);
    assert!(st3.save(&mut m, &mut buf, &DEF, &out, &SlotOp::Keep).unwrap());
    let (st4, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(st4.seq(), 5);
    let l = l.unwrap();
    assert_eq!((l.current, l.selfcal), (state(3), s2.selfcal));
    // A torn block is ignored (no calibration rather than a wrong one).
    let mut b = [0xFFu8; SECTOR];
    encode(&l, &SlotOp::Keep, Slots::Empty, 9, &mut b);
    assert_eq!(get_cal(&b), s2.selfcal);
    b[CAL2_AT + 10] ^= 1;
    assert_eq!(get_cal(&b), None);
    assert_eq!(decode::<M>(&b).unwrap().1.selfcal, None);
}

/// Both copies of another settings VERSION: the correction comes back with what that same copy says
/// it was measured on, so a Self-cal of this build asks for no new one.
#[test]
fn cal_on_is_restored_from_the_copy_of_the_correction() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0][0] = -12;
    (s.selfcal, s.selfcal_on) = (Some(c), Some(CalOn { build: 1, ..ON }));
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    c[scope_core::channel::ChannelId::Ch1][0][0] = -11;
    (s.selfcal, s.selfcal_on) = (Some(c), Some(ON));
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let n = m.writes.len();
    for a in [m.writes[n - 1], m.writes[n - 2]] {
        let at = a as usize + 4;
        assert_eq!(m.d[at..at + 2], VERSION.to_le_bytes());
        m.d[at..at + 2].copy_from_slice(&(VERSION + 1).to_le_bytes());
    }
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (_, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_ne!(found, Found::Loaded);
    assert_eq!((out.current, out.selfcal, out.selfcal_on), (state(99), Some(c), Some(ON)));
}

/// A copy written before the BW block existed (SCAL block alone, 0xFF after the phase block) loads
/// its ends unchanged with no BW cell (no forced re-cal: both limit states apply the ends as
/// before); a torn BW block reads the same, and the SCAL block stays the layout before the
/// bandwidth cell (GZER / PHA3 offsets unchanged).
#[test]
fn old_selfcal_block_loads_without_bw_cell() {
    assert_eq!(
        (CAL_AT, GZ_AT, PH_AT, BW_AT, CAL2_AT),
        (3072, 3072 + 136, 3072 + 136 + 10, 3072 + 136 + 10 + 15, 3072 + 136 + 10 + 15 + 72)
    );
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0] = [-12, 5];
    c[scope_core::channel::ChannelId::Ch2][9][1] = 300;
    c.bw_on[0][0] = 7;
    let mut s = saved(1);
    s.selfcal = Some(c);
    let mut b = [0xFFu8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 9, &mut b);
    assert_eq!(get_cal(&b), Some(c));
    let ends_only = scope_core::selfcal::Correction { bw_on: scope_core::selfcal::ZERO.bw_on, ..c };
    // the copy before the bandwidth cell: no SCBW block (the encoder's 0xFF fill)
    let mut old = b;
    old[BW_AT..BW_AT + 4 + 64 + 4].fill(0xFF);
    assert_eq!(get_cal(&old), Some(ends_only));
    assert_eq!(decode::<M>(&old).unwrap().1.selfcal, Some(ends_only));
    // a torn BW block: the ends stay, no BW cell
    let mut torn = b;
    torn[BW_AT + 6] ^= 1;
    assert_eq!(get_cal(&torn), Some(ends_only));
    // a BW block without a SCAL block is no calibration
    let mut no_scal = b;
    no_scal[CAL2_AT] = 0xFF;
    assert_eq!(get_cal(&no_scal), None);
}

/// A copy written before the ADC halves block existed loads its ends and BW cells unchanged, the
/// halves not measured; a torn block reads the same; a change of the halves alone is saved.
#[test]
fn old_selfcal_block_loads_without_adc_halves() {
    use scope_core::fe::HalfMatch;
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0] = [-12, 5];
    c.bw_on[0][0] = 7;
    let before = c;
    c.halves = [HalfMatch::measured(16089, 2), HalfMatch::measured(16679, -2)];
    let mut s = saved(1);
    s.selfcal = Some(c);
    let mut b = [0xFFu8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 9, &mut b);
    assert_eq!(get_cal(&b), Some(c));
    let mut old = b;
    old[AD_AT..].fill(0xFF);
    assert_eq!(get_cal(&old), Some(before));
    assert_eq!(decode::<M>(&old).unwrap().1.selfcal, Some(before));
    let mut torn = b;
    torn[AD_AT + 5] ^= 1;
    assert_eq!(get_cal(&torn), Some(before));
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    s.selfcal = Some(before);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    s.selfcal = Some(c);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.unwrap().selfcal, Some(c));
}

/// A record the parser accepts with every calibration word the same in all ranges (the parser
/// refuses a zeroed record): offset DAC 15000 .. 14000, ADC gain 1000, the rest 0.
fn plain_cal() -> scope_core::fe::Cal {
    let mut r = vec![0u8; 0x900];
    for cell in 0..32 {
        for (base, v) in [(0x3EA, 15_000u16), (0x42A, 14_000), (0x46A, 1000)] {
            r[base + 2 * cell..base + 2 * cell + 2].copy_from_slice(&v.to_le_bytes());
        }
    }
    scope_core::fe::Cal::parse(&r).unwrap()
}

/// The self-cal (and its BW cells) loads only against the master it was measured against; a changed
/// master (one DAC table cell), an old format 1 "SCAL" block and a torn block read as no
/// correction, the settings record itself loads as before, and a save binds the block to the
/// Store's master.
#[test]
fn selfcal_is_bound_to_its_master() {
    let mut cal = plain_cal();
    cal.dac_lo[1][5] = 1234;
    cal.dac_hi[0][15] = 4321;
    let master = master_crc(&cal);
    let mut changed = cal.clone();
    changed.dac_hi[0][15] += 1;
    let other = master_crc(&changed);
    assert_ne!(master, other, "one table cell changes the master crc");
    assert_ne!(
        master_crc(&scope_core::fe::Cal { dac_lo: cal.dac_hi, dac_hi: cal.dac_lo, ..cal.clone() }),
        master,
        "lo and hi are not interchangeable"
    );

    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0] = [-12, 5];
    c.bw_on[1][2] = 9;
    let mut s = saved(1);
    s.selfcal = Some(c);
    let mut b = [0xFFu8; SECTOR];
    super::encode(
        &s,
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 9, master, defaults: &DEF },
        &mut b,
    );
    // the same master: the correction with its BW cells
    assert_eq!(super::get_cal(&b, master), Some(c));
    assert_eq!(super::decode::<M>(&b, master, &DEF), Some((9, s)));
    // another master: no correction, the record unchanged
    assert_eq!(super::get_cal(&b, other), None);
    let (seq, rec) = super::decode::<M>(&b, other, &DEF).unwrap();
    assert_eq!((seq, rec.selfcal, rec.current), (9, None, s.current));
    // a torn block, and a torn master field (the block CRC covers it)
    let mut torn = b;
    torn[CAL2_AT + 20] ^= 1;
    assert_eq!(super::get_cal(&torn, master), None);
    let mut torn_master = b;
    torn_master[CAL2_AT + 5] ^= 1;
    assert_eq!(super::get_cal(&torn_master, master), None);
    // an old format 1 block (what a file written before holds at CAL_AT, no SCA2 block): no
    // correction
    let mut old = [0xFFu8; SECTOR];
    super::encode(
        &saved(1),
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 9, master, defaults: &DEF },
        &mut old,
    );
    old[CAL_AT..CAL_AT + 4].copy_from_slice(&ENDS_V1.magic);
    for v in old[CAL_AT + 4..CAL_AT + 4 + CAL_PAYLOAD].as_chunks_mut::<2>().0 {
        v.copy_from_slice(&7i16.to_le_bytes());
    }
    let crc = crc32(0, &old[CAL_AT..CAL_AT + 4 + CAL_PAYLOAD]);
    old[CAL_AT + 4 + CAL_PAYLOAD..CAL_AT + CAL_LEN].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(super::get_cal(&old, master), None);
    assert_eq!(super::decode::<M>(&old, master, &DEF).unwrap().1.selfcal, None);

    // through the Store: a file saved on this unit loads here and not under another master; the
    // foreign open keeps the record
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (mut st, _) = Store::open(&mut m, &mut buf, true, master, &mut out).unwrap();
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let mut img = m.copy_image();
    let mut same = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (_, found) = Store::open(&mut img, &mut buf, false, master, &mut same).unwrap();
    assert_eq!((found == Found::Loaded, same.selfcal, same.current), (true, Some(c), s.current));
    let mut foreign = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (_, found) = Store::open(&mut img, &mut buf, false, other, &mut foreign).unwrap();
    assert_eq!((found == Found::Loaded, foreign.selfcal, foreign.current), (true, None, s.current));
}

#[test]
fn gen_zero_block_saved_loaded_and_kept() {
    // Generator zero trim: a trim-only change is written, loads back, survives a factory reset and
    // a version change; a torn block reads as None and does not touch the self-cal block.
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    s.selfcal = Some(scope_core::selfcal::ZERO);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    s.gen_zero = Some(-15);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.unwrap().gen_zero, Some(-15));
    let mut f = s;
    f.current = state(0);
    assert!(st.save(&mut m, &mut buf, &DEF, &f, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    let l = l.unwrap();
    assert_eq!((l.gen_zero, l.current), (Some(-15), state(0)));
    let n = m.writes.len();
    for a in [m.writes[n - 1], m.writes[n - 2]] {
        m.d[a as usize + 4] = 0x7F;
    }
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_eq!((out.gen_zero, out.selfcal), (Some(-15), s.selfcal));
    let mut b = [0u8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    assert_eq!(get_gz(&b), Some(-15));
    b[GZ_AT + 4] ^= 1;
    assert_eq!((get_gz(&b), get_cal(&b)), (None, s.selfcal));
}

#[test]
fn cap_phase_block_saved_loaded_and_kept() {
    // Capture phase: a phase-only change is written, loads back, survives a factory reset and a
    // version change (header torn); a torn block reads as None and touches neither the self-cal nor
    // the gen zero block.
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    s.gen_zero = Some(7);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let p = CapPhase { key: KEY, phase: 12 };
    s.phase = Some(p);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    s.phase = Some(CapPhase { phase: 13, ..p });
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    s.phase = Some(p);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.unwrap().phase, Some(p));
    let mut f = s;
    f.current = state(0);
    assert!(st.save(&mut m, &mut buf, &DEF, &f, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    let l = l.unwrap();
    assert_eq!((l.phase, l.current), (Some(p), state(0)));
    let n = m.writes.len();
    for a in [m.writes[n - 1], m.writes[n - 2]] {
        m.d[a as usize + 4] = 0x7F;
    }
    let mut out = Saved {
        current: state(99),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_eq!((out.phase, out.gen_zero), (Some(p), Some(7)));
    let mut b = [0u8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    assert_eq!(get_ph(&b), Some(p));
    b[PH_AT + 6] ^= 1;
    assert_eq!((get_ph(&b), get_gz(&b)), (None, Some(7)));
}

/// A stored phase past the last one of the period reads as an absent block (never wrapped to
/// another phase); the last valid one stays.
#[test]
fn stored_phase_of_the_period_or_more_is_absent() {
    for (phase, want) in
        [(0, true), (PHASE_PERIOD - 1, true), (PHASE_PERIOD, false), (70, false), (255, false)]
    {
        let mut s = saved(1);
        s.phase = Some(CapPhase { key: KEY, phase });
        let mut b = [0u8; SECTOR];
        encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
        assert_eq!(get_ph(&b).is_some(), want, "phase {phase}");
    }
}

/// The loaded configuration of the tests (image id 0xBE, build 0x06, image kind 0x05).
const KEY: PhaseKey = PhaseKey { image: 0x53C3, build: 0x1A2B, kind: 1 };

// The stored phase is used only on the configuration it was scanned on. Under the
// id-only rule (before) `stored_phase_for` compared `key.image` alone: the build / kind tests then
// got Stored(12).
#[test]
fn cap_phase_key_match_uses_the_stored_phase() {
    assert_eq!(stored_phase_for(Some(CapPhase { key: KEY, phase: 12 }), KEY), Stored::Match(12));
    assert_eq!(stored_phase_for(None, KEY), Stored::NoneStored);
}

#[test]
fn cap_phase_image_id_mismatch_scans() {
    let other = PhaseKey { image: KEY.image ^ 1, ..KEY };
    assert_eq!(stored_phase_for(Some(CapPhase { key: other, phase: 12 }), KEY), Stored::Mismatch);
}

#[test]
fn cap_phase_build_mismatch_scans() {
    let other = PhaseKey { build: KEY.build + 1, ..KEY };
    assert_eq!(stored_phase_for(Some(CapPhase { key: other, phase: 12 }), KEY), Stored::Mismatch);
}

#[test]
fn cap_phase_kind_mismatch_scans() {
    let other = PhaseKey { kind: 2, ..KEY };
    assert_eq!(stored_phase_for(Some(CapPhase { key: other, phase: 12 }), KEY), Stored::Mismatch);
}

/// A file written before a valid settings record (VERSION unchanged) with a format-1 phase block
/// ("PHAS", image id + phase, no build / kind). It loads with every other setting, the phase as
/// none: the first start() scans. The id-only rule read that block as the stored phase of image
/// KEY.image.
#[test]
fn cap_phase_old_format_block_scans_and_keeps_the_settings() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(3);
    s.gen_zero = Some(-5);
    s.selfcal = Some(scope_core::selfcal::ZERO);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    // the format-1 block in the copy just written (outside the record CRC, own CRC)
    let at = *m.writes.last().unwrap() as usize + PH_AT;
    m.d[at..at + 4].copy_from_slice(b"PHAS");
    m.d[at + 4..at + 6].copy_from_slice(&KEY.image.to_le_bytes());
    m.d[at + 6] = 12;
    let crc = crc32(0, &m.d[at..at + 7]);
    m.d[at + 7..at + 11].copy_from_slice(&crc.to_le_bytes());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    let l = l.expect("the settings record of the old file loads");
    assert_eq!(l.phase, None, "a format-1 block is no stored phase");
    assert_eq!(stored_phase_for(l.phase, KEY), Stored::NoneStored);
    assert_eq!(
        (l.current, l.gen_zero, l.selfcal),
        (s.current, s.gen_zero, s.selfcal),
        "other settings kept"
    );
    // by value as well (decode = the copy alone)
    let mut b = [0u8; SECTOR];
    b.copy_from_slice(&m.d[at - PH_AT..at - PH_AT + SECTOR]);
    let (_, d) = decode::<M>(&b).unwrap();
    assert_eq!((d.phase, d.current, d.gen_zero), (None, s.current, s.gen_zero));
}

/// A format-2 phase block ("PHA2", the layout of format 3, a phase chosen by the longest clean run:
/// 46 on the unit, the window that draws CH2 one ADC sample ahead of CH1) is no stored phase
/// either: the first start() scans once and stores the new choice. Every other setting of that file
/// loads; a format-3 block (what `save` writes) round-trips.
#[test]
fn cap_phase_format2_block_scans_once_and_format3_round_trips() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(3);
    s.gen_zero = Some(-5);
    let p = CapPhase { key: KEY, phase: 46 };
    s.phase = Some(p);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    // the format-3 block round-trips (the block as written starts with the new magic)
    let at = *m.writes.last().unwrap() as usize + PH_AT;
    assert_eq!(&m.d[at..at + 4], b"PHA3");
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.expect("record loads").phase, Some(p));
    // the same block under the format-2 magic with a valid CRC of its own
    m.d[at..at + 4].copy_from_slice(b"PHA2");
    let crc = crc32(0, &m.d[at..at + PH_PAYLOAD]);
    m.d[at + PH_PAYLOAD..at + PH_LEN].copy_from_slice(&crc.to_le_bytes());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    let l = l.expect("the settings record of the old file loads");
    assert_eq!(l.phase, None, "a format-2 block is no stored phase");
    assert_eq!(stored_phase_for(l.phase, KEY), Stored::NoneStored);
    assert_eq!((l.current, l.gen_zero), (s.current, s.gen_zero), "other settings kept");
    let mut b = [0u8; SECTOR];
    b.copy_from_slice(&m.d[at - PH_AT..at - PH_AT + SECTOR]);
    let (_, d) = decode::<M>(&b).unwrap();
    assert_eq!((d.phase, d.current, d.gen_zero), (None, s.current, s.gen_zero));
}

/// S1..S8 live on the drive only; every save carries them over from the newest valid copy.
#[test]
fn slots_live_on_the_drive() {
    let mut m = superfloppy();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    // A fresh file has no valid record: no slot.
    assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 0), Ok(None));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(0, state(11))), Ok(true));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(7, state(12))), Ok(true));
    // The lent buffer holds a stale record with other slots (e.g. a sector the host read): it must
    // not leak in.
    let mut stale = [0u8; SECTOR];
    encode(&saved(5), &SlotOp::Put(3, state(13)), Slots::Empty, 1, &mut stale);
    buf = stale;
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Keep), Ok(true));
    for (i, want) in [(0, Some(state(11))), (3, None), (7, Some(state(12))), (1, None)] {
        assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, i), Ok(want), "slot {i}");
    }
    // A reopened store (power cycle) reads the same slots; the current state is the last save's.
    let mut m2 = m.copy_image();
    let (mut st2, l) = open_(&mut m2, &mut buf, false).unwrap();
    assert_eq!(l.unwrap().current, state(2));
    assert_eq!(st2.load_slot::<_, M>(&mut m2, &mut buf, &DEF, 7), Ok(Some(state(12))));
    // Overwrite a slot, then Factory: every slot empty, the current state written.
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Put(0, state(14))), Ok(true));
    assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 0), Ok(Some(state(14))));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(3), &SlotOp::ClearAll), Ok(true));
    for i in 0..SLOTS {
        assert_eq!(
            st.load_slot::<_, M>(&mut m, &mut buf, &DEF, i),
            Ok(None),
            "slot {i} after factory"
        );
    }
    // A Put after Factory starts from the empty slot set.
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(3), &SlotOp::Put(2, state(15))), Ok(true));
    assert_eq!(
        (
            st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 2),
            st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 0)
        ),
        (Ok(Some(state(15))), Ok(None))
    );
    fsck_clean("slots", &m.d);
}

/// Console `SLOT CLR n`: one slot empty, the others stay (SlotOp::Clear).
#[test]
fn clear_one_slot_keeps_the_others() {
    let mut m = superfloppy();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(0, state(11))), Ok(true));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(7, state(12))), Ok(true));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Clear(7)), Ok(true));
    for (i, want) in [(0, Some(state(11))), (7, None), (3, None)] {
        assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, i), Ok(want), "slot {i}");
    }
    // a Put after the clear starts the slot again; a reopened store reads the same
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(7, state(13))), Ok(true));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Clear(0)), Ok(true));
    let mut m2 = m.copy_image();
    let (mut st2, _) = open_(&mut m2, &mut buf, false).unwrap();
    assert_eq!(
        (
            st2.load_slot::<_, M>(&mut m2, &mut buf, &DEF, 0),
            st2.load_slot::<_, M>(&mut m2, &mut buf, &DEF, 7)
        ),
        (Ok(None), Ok(Some(state(13))))
    );
    fsck_clean("clear one", &m.d);
}

/// The newest copy does not check any more (the host rewrote the file in place): the save finds
/// the file again and takes the slots from the copy that is valid now (never an empty slot set by
/// mistake).
#[test]
fn slots_survive_a_host_rewrite_of_the_newest_copy() {
    let mut m = superfloppy();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(4, state(21))).unwrap();
    st.save(&mut m, &mut buf, &DEF, &saved(2), &SlotOp::Put(5, state(22))).unwrap();
    // Corrupt the newest copy (current = state(2)) on the medium: one byte of its current state,
    // CRC now wrong.
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, PATH).unwrap().unwrap();
    let mut probe = [0u8; SECTOR];
    for i in 0..2u32 {
        v.read(&mut m, &e, i * SECTOR as u32, &mut probe).unwrap();
        if decode::<M>(&probe).is_some_and(|(_, s)| s.current == state(2)) {
            break;
        }
    }
    assert!(
        decode::<M>(&probe).is_some_and(|(_, s)| s.current == state(2)),
        "the newest copy was found"
    );
    let pos = m.d.windows(SECTOR).position(|w| w == &probe[..]).unwrap();
    m.d[pos + HEADER] ^= 0xFF;
    // Slot 5 was only in the corrupted copy; slot 4 is in the older one, which wins now.
    assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 4), Ok(Some(state(21))));
    assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 5), Ok(None));
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &saved(3), &SlotOp::Keep), Ok(true));
    assert_eq!(st.load_slot::<_, M>(&mut m, &mut buf, &DEF, 4), Ok(Some(state(21))));
}

/// Deep-depth settings byte 13 value 2 = K32, round trip.
#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn setup_k32_round_trip() {
    let mut s = Setup::default();
    s.depth = Depth::K32;
    let mut b = [0u8; SETUP_LEN];
    encode_setup(&s, &mut b);
    assert_eq!(b[13], 2);
    assert_eq!(decode_setup(&b).map(|d| d.depth), Some(Depth::K32));
}

/// Deep-depth byte 13 value 3 = K64, round trip with one channel on; loaded with two channels on it
/// becomes 32K.
#[test]
fn setup_k64_one_channel_only() {
    let mut s = Setup::default();
    s.ch[1].on = false;
    s.depth = Depth::K64;
    let mut b = [0u8; SETUP_LEN];
    encode_setup(&s, &mut b);
    assert_eq!(b[13], 3);
    assert_eq!(decode_setup(&b).map(|d| d.depth), Some(Depth::K64));
    b[6] = 1; // CH2 on
    assert_eq!(decode_setup(&b).map(|d| d.depth), Some(Depth::K32));
}

// ---- SYSTEM/NREF.BIN: reference waveforms R1 to R4 ----

mod nref_store {
    use super::*;
    use crate::nref::{PATH as REF_PATH, RefStore};
    use scope_core::refwave::{self, Info};
    use scope_core::spans::Span;
    use scope_core::timebase::{TIMEBASES, Tb};

    fn info(k: u8) -> Info {
        Info {
            source: k & 1,
            range: RANGE_MIN + k % 10,
            tb: Tb::ALL[usize::from(k) % TIMEBASES],
            probe: (k >> 1) & 1,
        }
    }

    fn spans(k: u8) -> Vec<Span> {
        (0..refwave::COLS)
            .map(|c| {
                let y = ((c as i32 * (i32::from(k) + 1)) % 150 - 75) as i8;
                Span { top: y + 10, bottom: y }
            })
            .collect()
    }

    fn record(k: u8) -> Sector {
        let mut b = [0u8; SECTOR];
        assert!(refwave::encode(&info(k), &spans(k), &mut b));
        b
    }

    /// (info, words) of a slot, None = empty.
    fn load(st: &mut RefStore, disk: &mut Mem, slot: usize) -> Option<(Info, Vec<u16>)> {
        let mut buf = [0u8; SECTOR];
        st.load_slot(disk, &mut buf, slot)
            .unwrap()
            .ok()
            .map(|i| (i, refwave::words(&buf).collect()))
    }

    fn want(k: u8) -> Option<(Info, Vec<u16>)> {
        Some((info(k), spans(k).iter().map(|&s| refwave::word(s)).collect()))
    }

    /// The unit drive: absent + no create -> NotFound (fw: no store, "No drive"); created at boot
    /// (16384 B, all empty); save R1 and R4, reload after a reopen; fsck clean, mtools reads the
    /// file, the original firmware's file untouched.
    #[test]
    fn save_reload_on_the_unit_drive() {
        let mut m = drive();
        let table0 = mtype("rt0", &m.d[0x3F000..], "SYSTEM/TABLE.BIN");
        let mut buf = [0u8; SECTOR];
        assert_eq!(
            RefStore::open(&mut m, &mut buf, false).unwrap_err(),
            Error::Fat(fat::Error::NotFound)
        );
        let mut st = RefStore::open(&mut m, &mut buf, true).unwrap();
        for slot in 0..4 {
            assert_eq!(load(&mut st, &mut m, slot), None, "fresh file: R{} empty", slot + 1);
        }
        let n = m.writes.len();
        st.save_slot(&mut m, &record(1), 0).unwrap();
        st.save_slot(&mut m, &record(4), 3).unwrap();
        assert_eq!(m.writes.len(), n + 2, "one sector per slot save");
        let mut st2 = RefStore::open(&mut m, &mut buf, false).unwrap();
        assert_eq!(load(&mut st2, &mut m, 0), want(1));
        assert_eq!(load(&mut st2, &mut m, 3), want(4));
        assert_eq!((load(&mut st2, &mut m, 1), load(&mut st2, &mut m, 2)), (None, None));
        assert_eq!(
            st2.save_slot(&mut m, &record(2), 4),
            Err(Error::Invalid),
            "slot 5 does not exist"
        );
        let vol = &m.d[0x3F000..];
        fsck_clean("ref_unit", vol);
        let file = mtype("ref_unit_f", vol, REF_PATH);
        assert_eq!(file.len(), 4 * SECTOR);
        assert_eq!(refwave::decode(file[..SECTOR].try_into().unwrap()), Some(info(1)));
        assert_eq!(refwave::decode(file[3 * SECTOR..].try_into().unwrap()), Some(info(4)));
        assert_eq!(mtype("rt1", vol, "SYSTEM/TABLE.BIN"), table0);
    }

    /// A power cut in a slot save: that slot reads empty (CRC), the other slots stay.
    #[test]
    fn torn_slot_reads_empty() {
        let mut m = superfloppy();
        let mut buf = [0u8; SECTOR];
        let mut st = RefStore::open(&mut m, &mut buf, true).unwrap();
        st.save_slot(&mut m, &record(5), 0).unwrap();
        st.save_slot(&mut m, &record(6), 1).unwrap();
        m.cut = Some((m.writes.len(), 300));
        assert_eq!(st.save_slot(&mut m, &record(7), 1), Err(Error::Fat(fat::Error::Disk(()))));
        assert_eq!(load(&mut st, &mut m, 0), want(5));
        assert_eq!(load(&mut st, &mut m, 1), None);
    }

    /// A foreign NREF.BIN (wrong size) -> BadFile at open, nothing written (fw: "No drive"); a file
    /// the host deleted while USB runs is never created again by a save.
    #[test]
    fn foreign_and_host_deleted_file() {
        let mut m = superfloppy();
        let mut buf = [0u8; SECTOR];
        let v = Volume::mount(&mut m).unwrap();
        v.mkdir(&mut m, &mut buf, "", DIR).unwrap();
        v.create(&mut m, &mut buf, DIR, "NREF.BIN", 2).unwrap();
        let n = m.writes.len();
        assert_eq!(RefStore::open(&mut m, &mut buf, true).unwrap_err(), Error::BadFile);
        assert_eq!(m.writes.len(), n, "a foreign file is never written");

        let mut m = superfloppy();
        let mut st = RefStore::open(&mut m, &mut buf, true).unwrap();
        st.save_slot(&mut m, &record(1), 0).unwrap();
        let v = Volume::mount(&mut m).unwrap();
        let e = v.lookup(&mut m, REF_PATH).unwrap().unwrap();
        let sec = e.at - e.at % SECTOR as u32;
        let mut s = [0u8; SECTOR];
        m.read(sec, &mut s).unwrap();
        s[(e.at - sec) as usize] = 0xE5; // the host deletes the file
        m.write_sector(sec, &s).unwrap();
        let n = m.writes.len();
        assert_eq!(st.settle(&mut m, &mut buf), Err(Error::Fat(fat::Error::NotFound)));
        assert_eq!(st.save_slot(&mut m, &record(2), 1), Err(Error::Fat(fat::Error::Changed)));
        assert_eq!(st.load_slot(&mut m, &mut buf, 0), Err(Error::Fat(fat::Error::NotFound)));
        assert_eq!(m.writes.len(), n, "nothing written, no file created");
        assert_eq!(Volume::mount(&mut m).unwrap().lookup(&mut m, REF_PATH), Ok(None));
    }
}

/// A record stored with M menu values (current + S1 + S8) loads in a build with M + 3: the current
/// state and the slots read at the stored stride, the three appended values at the caller's
/// defaults; the next save writes M + 3 and keeps the slots; a build with fewer values rejects the
/// new record; a stored count below MENU_MIN is rejected.
#[test]
fn record_with_fewer_menu_values_loads_and_the_next_save_widens_it() {
    const N: usize = M + 3;
    const DEFN: [u8; N] = [DEF_V; N];
    fn wide(s: State<M>) -> State<N> {
        let mut menu = DEFN;
        menu[..M].copy_from_slice(&s.menu);
        State { setup: s.setup, menu, measures: s.measures }
    }
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    assert!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(0, state(11))).unwrap());
    assert!(st.save(&mut m, &mut buf, &DEF, &saved(1), &SlotOp::Put(7, state(12))).unwrap());
    // the build with M + 3 menu values
    let mut out: Saved<N> = Saved {
        current: wide(state(0)),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
    let (mut st, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_eq!(found, Found::Loaded);
    assert_eq!(out.current, wide(state(1)));
    assert_eq!(out.current.menu[M..], [DEF_V; 3]);
    assert_eq!(st.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 0), Ok(Some(wide(state(11)))));
    assert_eq!(st.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 7), Ok(Some(wide(state(12)))));
    assert_eq!(st.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 3), Ok(None));
    // the next save writes M + 3, S1 and S8 intact, S4 still empty; a change keeps the new menu
    // values
    let mut next = out;
    next.current.menu[M + 1] = 5;
    assert_eq!(st.save(&mut m, &mut buf, &DEFN, &next, &SlotOp::Keep), Ok(true));
    let (mut st2, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_eq!(found, Found::Loaded);
    assert_eq!(out.current, next.current);
    assert_eq!(st2.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 0), Ok(Some(wide(state(11)))));
    assert_eq!(st2.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 7), Ok(Some(wide(state(12)))));
    assert_eq!(st2.load_slot::<_, N>(&mut m, &mut buf, &DEFN, 3), Ok(None));
    // the old build (M) does not read the new record (more stored values than it knows): it falls
    // back to the other copy, the record of the first two saves
    let mut old = saved(0);
    let (st_old, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut old).unwrap();
    assert!(found == Found::Loaded && st_old.seq() < st2.seq());
    assert_eq!(old.current, state(1));
    // a stored count below the first VERSION 6 count: rejected even with a valid CRC
    let mut b = [0xFFu8; SECTOR];
    encode(&saved(1), &SlotOp::Keep, Slots::Empty, 1, &mut b);
    b[6..8].copy_from_slice(&(MENU_MIN as u16 - 1).to_le_bytes());
    let n = record_len(MENU_MIN - 1);
    let crc = crc32(0, &b[..n]);
    b[n..n + 4].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(check::<M>(&b), None);
}

/// A record of VERSION 5 (the previous format) loads as the caller's defaults; the self-cal
/// block of the same copy is kept.
#[test]
fn v5_record_loads_as_defaults_and_keeps_the_selfcal_block() {
    let mut s = saved(1);
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0][0] = -12;
    s.selfcal = Some(c);
    let mut b = [0xFFu8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    assert_eq!(check::<M>(&b), Some(7));
    b[4..6].copy_from_slice(&5u16.to_le_bytes());
    let n = record_len(M);
    let crc = crc32(0, &b[..n]);
    // a well-formed old record: only the version differs
    b[n..n + 4].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(check::<M>(&b), None);
    assert_eq!(decode_slot::<M>(&b, &DEF, 0), None);
    assert_eq!(decode::<M>(&b), None);
    assert_eq!(get_cal(&b), s.selfcal);
}

#[test]
fn serial_value_above_12_bits_is_rejected() {
    let mut s = [0u8; SETUP_LEN];
    encode_setup(&Setup::default(), &mut s);
    s[33..35].copy_from_slice(&0x1000u16.to_le_bytes());
    assert_eq!(decode_setup(&s), None);
}

/// Copy A of a NSETUP.BIN written by the build before the generator block (master 05c45d7ec encode,
/// VERSION 6, M 37): seq 7, current = state(3), gen zero -12, S1 = state(1), S3 = state(5).
const FIXTURE_V6: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/nsetup_v6_m37.bin");

/// The saved generator: Square 12.345 kHz 1.5 Vpp.
fn gen_square() -> GenSaved {
    use scope_core::gen_settings::{Field, GenSettings, Kind};
    let mut g = GenSettings::new();
    g.set_kind(Kind::Square);
    g.set(Field::Freq, 12_345_000_000);
    g.set(Field::Ampl, 1500);
    g.saved_bytes()
}

#[recorded::recorded("testdata/nsetup_v6_m37.bin")]
#[test]
fn checked_in_v6_record_loads_with_slots() {
    record_without_generator_loads(std::fs::read(FIXTURE_V6).unwrap().try_into().unwrap());
}

/// The old record through the user's settings: the choices it holds come back byte for byte, the
/// decode options it does not hold are the power-on word, and any decode word then stored
/// survives save and load.
#[recorded::recorded("testdata/nsetup_v6_m37.bin")]
#[test]
fn checked_in_v6_record_round_trips_through_the_user_settings() {
    use scope_core::user::{SETTINGS, Setting, UserSettings, appended_values};
    let b: Sector = std::fs::read(FIXTURE_V6).unwrap().try_into().unwrap();
    let defaults = appended_values();
    let (_, mut record) = super::decode::<SETTINGS>(&b, MASTER, &defaults).unwrap();
    let load = |menu: &[u8; SETTINGS]| {
        let mut u = UserSettings::new();
        u.load_decode(menu);
        u.set_values(menu, &[u8::MAX; SETTINGS]);
        u.values()
    };
    let decode = [Setting::DecodeLo as usize, Setting::DecodeHi as usize];
    let stored = record.current.menu;
    let values = load(&stored);
    assert_eq!(values[..M], stored[..M], "the stored choices");
    assert_eq!(decode.map(|i| values[i]), [0x0C, 0x00], "decode options that were not stored");
    for word in [0x000Cu16, 0x000D, 0x1DBF, 0x8A0D, 0x6A6E, 0x2015, 0x1C3D] {
        let mut menu = values;
        [menu[decode[0]], menu[decode[1]]] = word.to_le_bytes();
        record.current.menu = load(&menu);
        assert_eq!(record.current.menu, menu, "{word:#06x}");
        let mut out = [0u8; SECTOR];
        super::encode(
            &record,
            &SlotOp::Keep,
            Slots::Empty,
            Context { seq: 8, master: MASTER, defaults: &defaults },
            &mut out,
        );
        let (_, again) = super::decode::<SETTINGS>(&out, MASTER, &defaults).unwrap();
        assert_eq!(load(&again.current.menu), menu, "{word:#06x} after save and load");
    }
}

/// Records without the trigger qualifier load it Off: the checked-in one, and one with every menu
/// value before it, whose last value stays the setting it is.
#[recorded::recorded("testdata/nsetup_v6_m37.bin")]
#[test]
fn a_record_without_the_qualifier_loads_it_off() {
    use scope_core::user::{SETTINGS, Setting, appended_values};
    const BEFORE: usize = Setting::TriggerQualifier as usize;
    assert_eq!(Setting::MeasuresHigh as usize + 1, BEFORE, "the stored order");
    let defaults = appended_values();
    let loaded = |b: &Sector| super::decode::<SETTINGS>(b, MASTER, &defaults).unwrap().1.current;
    let b: Sector = std::fs::read(FIXTURE_V6).unwrap().try_into().unwrap();
    assert_eq!(loaded(&b).menu[BEFORE], 0);

    let menu: [u8; BEFORE] = core::array::from_fn(|i| 1 + i as u8 % 2);
    let current = State { setup: Setup::default(), menu, measures: 0 };
    let mut b = [0u8; SECTOR];
    super::encode(
        &Saved::new(current),
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 1, master: MASTER, defaults: &menu },
        &mut b,
    );
    let after = loaded(&b).menu;
    assert_eq!(after[..BEFORE], menu);
    assert_eq!(after[BEFORE], 0);
}

/// The same content written by this build: two saves, S1 then S3, without a generator block.
#[test]
fn record_without_generator_block_loads_with_slots() {
    let mut s = saved(3);
    s.gen_zero = Some(-12);
    let mut b = [0u8; SECTOR];
    encode(&s, &SlotOp::Put(0, state(1)), Slots::Empty, 6, &mut b);
    encode(&s, &SlotOp::Put(2, state(5)), Slots::Kept, 7, &mut b);
    record_without_generator_loads(b);
}

fn record_without_generator_loads(b: Sector) {
    let mut want = saved(3);
    want.gen_zero = Some(-12);
    assert_eq!(
        decode::<M>(&b),
        Some((7, want)),
        "the record before the block loads: no generator block = None"
    );
    let slots = |c: &Sector| [0, 1, 2].map(|i| decode_slot::<M>(c, &DEF, i));
    assert_eq!(slots(&b), [Some(state(1)), None, Some(state(5))]);
    // this build's next save (slots kept) adds the block after the record, the slots stay
    let mut with = saved(3);
    (with.gen_zero, with.gen) = (Some(-12), Some(gen_square()));
    let mut n = b;
    encode(&with, &SlotOp::Keep, Slots::Kept, 8, &mut n);
    assert_eq!(
        (decode::<M>(&n), slots(&n)),
        (Some((8, with)), [Some(state(1)), None, Some(state(5))])
    );
    // VERSION unchanged: every byte before the block equals the save without it (what a build
    // without the block validates and loads), the block region alone differs
    let mut old = b;
    encode(&want, &SlotOp::Keep, Slots::Kept, 8, &mut old);
    assert_eq!((old[..GN_AT] == n[..GN_AT], u16::from_le_bytes([n[4], n[5]])), (true, 6));
    assert!(
        crate::tests_blocks::no_value(&old, GN_AT)
            && crate::tests_blocks::no_value(&n, GN_AT + GN_LEN)
    );
}

#[test]
fn gen_block_round_trip_torn_and_content() {
    let mut b = [0u8; SECTOR];
    let mut s = saved(4);
    s.gen = Some(gen_square());
    encode(&s, &SlotOp::Keep, Slots::Empty, 3, &mut b);
    assert_eq!(decode::<M>(&b), Some((3, s)));
    let mut torn = b;
    torn[GN_AT + 9] ^= 1;
    assert_eq!(
        decode::<M>(&torn),
        Some((3, Saved { gen: None, ..s })),
        "torn block = power-up generator; the record loads"
    );
    // a generator-only difference is content: the save it rides writes it (not skipped as an equal
    // record)
    let mut g = gen_square();
    g[3] ^= 1;
    let mut b2 = [0u8; SECTOR];
    encode(&Saved { gen: Some(g), ..s }, &SlotOp::Keep, Slots::Empty, 3, &mut b2);
    assert_ne!(content_crc(&b2, record_len(M)), content_crc(&b, record_len(M)));
}

#[test]
fn gen_change_alone_arms_no_save() {
    let mut s = saved(1);
    assert!(!s.take(state(1), gen_square()), "a generator change alone arms no write");
    assert_eq!(s.gen, Some(gen_square()), "taken: it rides the next save");
    assert!(!s.take(state(1), [0; GEN_SAVED_LEN]));
    assert!(s.take(state(2), [0; GEN_SAVED_LEN]), "a setting change arms the save");
    // on the drive: the record saved, a generator-only change (no save armed) leaves it, the next
    // setting save carries it
    let mut m = superfloppy();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    // no save is armed (the caller saves only when `take` says so; `take` has no drive), so
    // the drive stays as saved; a save of that state would write the generator block
    assert!(!s.take(state(1), gen_square()));
    assert!(s.take(state(2), gen_square()));
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let (_, back) = open_(&mut m, &mut buf, false).unwrap();
    assert_eq!(back.map(|b| (b.current, b.gen)), Some((state(2), Some(gen_square()))));
}

const ON: CalOn = CalOn { image: 0x53C4, build: 0xC1C1, rev: scope_core::selfcal::ARITH_REV };

/// A record with centre cells survives save and load; the record before the block and a torn block
/// load everything else unchanged, without centre cells and without `CalOn`; a change of the cells
/// or of `CalOn` alone is a new content.
#[test]
fn centre_cells_and_cal_on_are_stored() {
    let mut c = scope_core::selfcal::ZERO;
    c[scope_core::channel::ChannelId::Ch1][0] = [-12, 5];
    c.bw_on[0][0] = 7;
    let before = c;
    (c.mid[0][0], c.mid[0][9], c.mid[1][5]) = (1, -128, 127);
    let mut s = saved(1);
    (s.selfcal, s.selfcal_on) = (Some(c), Some(ON));
    let coded = |s: &Saved<M>| {
        let mut b = [0xFFu8; SECTOR];
        encode(s, &SlotOp::Keep, Slots::Empty, 9, &mut b);
        b
    };
    let read = |b: &Sector| {
        let s = decode::<M>(b).unwrap().1;
        (s.selfcal, s.selfcal_on)
    };
    let b = coded(&s);
    assert_eq!(decode::<M>(&b).unwrap().1, s);
    let mut old = b;
    old[MC_AT..MC_AT + MC_LEN].fill(0xFF);
    assert_eq!(read(&old), (Some(before), None));
    for at in [0, 5, MC_HEAD + 3, MC_LEN - 1] {
        let mut torn = b;
        torn[MC_AT + at] ^= 1;
        assert_eq!(read(&torn), (Some(before), None), "byte {at}");
    }
    // an old record saved again by a settings change does not claim a build
    let mut again = s;
    (again.selfcal, again.selfcal_on) = (Some(before), None);
    assert_eq!(read(&coded(&again)), (Some(before), None));
    let n = record_len(M);
    let crc = |s: &Saved<M>| content_crc(&coded(s), n);
    let mut other = s;
    other.selfcal_on = Some(CalOn { build: 1, ..ON });
    assert_ne!(crc(&s), crc(&other));
    other = s;
    other.selfcal.as_mut().unwrap().mid[1][0] = 1;
    assert_ne!(crc(&s), crc(&other));
}

/// The rule for a stored correction: applied whenever there is one, the note on any mismatch.
#[test]
fn selfcal_check_table() {
    let now = CalOn::now(0x53C4, 0xC1C1);
    assert_eq!(now, ON);
    let table = [
        ("match", true, Some(ON), CalCheck::Fits, true, false),
        ("other build", true, Some(CalOn { build: 0xC1C2, ..ON }), CalCheck::Repeat, true, true),
        ("other image", true, Some(CalOn { image: 0x53C3, ..ON }), CalCheck::Repeat, true, true),
        (
            "other arithmetic",
            true,
            Some(CalOn { rev: ON.rev + 1, ..ON }),
            CalCheck::Repeat,
            true,
            true,
        ),
        ("old record without the fields", true, None, CalCheck::Repeat, true, true),
        ("no Self-cal stored", false, None, CalCheck::NoneStored, false, false),
    ];
    for (what, stored, on, want, applies, note) in table {
        let got = selfcal_check(stored, on, now);
        assert_eq!((got, got.applies(), got.note()), (want, applies, note), "{what}");
    }
}

/// The gain ratio of the ADC halves measured with a signal has its own block: a change of it alone
/// is written, it loads back, survives a factory reset, a cleared correction and another settings
/// VERSION. A record without the block and a torn block load everything else unchanged with "not
/// measured".
#[test]
fn half_gain_block_saved_loaded_and_kept() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let mut s = saved(1);
    (s.selfcal, s.selfcal_on) = (Some(scope_core::selfcal::ZERO), Some(ON));
    let mut b = [0xFFu8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    assert!(
        crate::tests_blocks::no_value(&b, HG_AT),
        "not measured = no block, only the mark that says so"
    );
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    s.half_gain = [16_094, 0];
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    assert!(!st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let (_, l) = open_(&mut m.copy_image(), &mut buf, false).unwrap();
    assert_eq!(l.unwrap(), s);
    s.half_gain[1] = 16_063;
    s.current = state(0);
    (s.selfcal, s.selfcal_on) = (None, None);
    assert!(st.save(&mut m, &mut buf, &DEF, &s, &SlotOp::Keep).unwrap());
    let n = m.writes.len();
    for a in [m.writes[n - 1], m.writes[n - 2]] {
        let at = a as usize + 4;
        assert_eq!(m.d[at..at + 2], VERSION.to_le_bytes());
        m.d[at..at + 2].copy_from_slice(&(VERSION + 1).to_le_bytes());
    }
    let mut out = Saved { half_gain: [0; 2], ..saved(99) };
    let (_, found) = Store::open(&mut m, &mut buf, false, MASTER, &mut out).unwrap();
    assert_ne!(found, Found::Loaded);
    assert_eq!(out.half_gain, [16_094, 16_063]);

    (s.selfcal, s.selfcal_on) = (Some(scope_core::selfcal::ZERO), Some(ON));
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    assert_eq!(decode::<M>(&b).unwrap().1, s);
    b[HG_AT + 5] ^= 1;
    assert_eq!(decode::<M>(&b).unwrap().1, Saved { half_gain: [0; 2], ..s });
}

/// A stored signal gain replaces the gain of a Self-cal result and of the stored correction; the
/// trims stay. A correction without a match of the halves gets no gain alone, and no Self-cal fills
/// the stored signal gain.
#[test]
fn half_gain_replaces_the_gain_of_a_measured_match_only() {
    use scope_core::fe::HalfMatch;
    let halves = |a, b| [HalfMatch::measured(a, 2), HalfMatch::measured(b, -2)];
    let mut run = scope_core::selfcal::ZERO;
    run.halves = halves(16_140, 16_550);
    let mut s = saved(1);
    assert!(!s.set_half_gain(scope_core::channel::ChannelId::Ch1, 16_094), "no stored correction");
    assert_eq!((s.half_gain, s.selfcal), ([16_094, 0], None));
    s.set_selfcal(run, Some(ON));
    assert_eq!(s.selfcal.unwrap().halves, halves(16_094, 16_550));
    assert_eq!((s.half_gain, s.selfcal_on), ([16_094, 0], Some(ON)));
    assert!(s.set_half_gain(scope_core::channel::ChannelId::Ch2, 16_063));
    assert_eq!(s.selfcal.unwrap().halves, halves(16_094, 16_063));

    let mut s = saved(1);
    s.set_selfcal(scope_core::selfcal::ZERO, None);
    assert!(
        !s.set_half_gain(scope_core::channel::ChannelId::Ch1, 16_094),
        "a record without the block of the halves"
    );
    assert_eq!((s.half_gain, s.selfcal), ([16_094, 0], Some(scope_core::selfcal::ZERO)));
}

/// A correction of arithmetic revision 1 (its gain of the halves from two points) loads with that
/// gain, is applied and asks for a new Self-cal; the stored signal gain stays "not measured".
#[test]
fn revision_1_applies_and_asks_for_selfcal() {
    let mut c = scope_core::selfcal::ZERO;
    c.halves[0] = scope_core::fe::HalfMatch::measured(16_277, 1);
    let mut s = saved(1);
    (s.selfcal, s.selfcal_on) = (Some(c), Some(CalOn { rev: 1, ..ON }));
    let mut b = [0xFFu8; SECTOR];
    encode(&s, &SlotOp::Keep, Slots::Empty, 7, &mut b);
    let l = decode::<M>(&b).unwrap().1;
    assert_eq!((l.selfcal, l.half_gain), (Some(c), [0; 2]));
    let check = selfcal_check(true, l.selfcal_on, ON);
    assert_eq!((check, check.applies(), check.note()), (CalCheck::Repeat, true, true));
}

#[test]
fn a_setup_with_a_trigger_source_past_ch2_is_refused() {
    let mut b = [0u8; SETUP_LEN];
    encode_setup(&Setup::default(), &mut b);
    let source = |b: &[u8; SETUP_LEN]| decode_setup(b).map(|s| s.trig_source as u8);
    for (stored, loaded) in [(0, Some(0)), (1, Some(1)), (2, None), (u8::MAX, None)] {
        b[at::TRIG_SOURCE] = stored;
        assert_eq!(source(&b), loaded, "stored {stored}");
    }
}

/// A slot index past S8 is refused before any byte is encoded or written.
#[test]
fn a_slot_index_past_s8_is_invalid_and_writes_nothing() {
    let mut m = drive();
    let mut buf = [0u8; SECTOR];
    let (mut st, _) = open_(&mut m, &mut buf, true).unwrap();
    let st1 = saved(1);
    let n = m.writes.len();
    for op in [SlotOp::Put(SLOTS, st1.current), SlotOp::Clear(SLOTS), SlotOp::Clear(usize::MAX)] {
        assert_eq!(st.save(&mut m, &mut buf, &DEF, &st1, &op), Err(Error::Invalid));
    }
    assert_eq!(m.writes.len(), n);
    assert_eq!(st.save(&mut m, &mut buf, &DEF, &st1, &SlotOp::Clear(SLOTS - 1)), Ok(true));
}

/// Invert of each channel is bit 1 of its on byte, in the current state and in a saved slot; the
/// bits above it are refused.
#[test]
fn invert_is_stored_per_channel_in_the_state_and_in_a_slot() {
    for (ch0, ch1) in [(true, false), (false, true), (true, true)] {
        let (mut now, mut slot) = (saved(1), state(2));
        (now.current.setup.ch[0].invert, now.current.setup.ch[1].invert) = (ch0, ch1);
        (slot.setup.ch[0].invert, slot.setup.ch[1].invert) = (ch1, ch0);
        let mut b = [0u8; SECTOR];
        encode(&now, &SlotOp::Put(0, slot), Slots::Empty, 1, &mut b);
        assert_eq!(decode::<M>(&b).map(|(_, d)| d.current), Some(now.current));
        assert_eq!(decode_slot::<M>(&b, &DEF, 0), Some(slot));
    }
    let mut b = [0u8; SETUP_LEN];
    encode_setup(&Setup::default(), &mut b);
    for (stored, loaded) in [(2, Some((false, true))), (3, Some((true, true))), (4, None)] {
        b[at::ON] = stored;
        assert_eq!(decode_setup(&b).map(|s| (s.ch[0].on, s.ch[0].invert)), loaded, "{stored}");
    }
}

/// The setup bytes as a build without the Invert bit wrote them (both channels On, byte by byte):
/// a record with them in the current state and in S1 loads, Invert Off. This build writes the same
/// bytes while Invert is Off, so that build reads them too.
#[test]
fn a_record_written_before_invert_was_stored_loads_with_invert_off() {
    #[rustfmt::skip]
    const OLD: [u8; SETUP_LEN] = [
        1, 0, 5, 0xF6, 0xFF, 1, // CH1: on, DC, range 5, position -10, 20 MHz limit
        1, 1, 7, 20, 0, 0, // CH2: on, AC, range 7, position 20, full bandwidth
        11, 1, 1, 1, 1, // timebase, 8K, source CH2, falling, Normal
        0xE2, 0xFF, // level -30
        0x40, 0x42, 0x0F, 0, 0, 0, 0, 0, // horizontal position 1_000_000 ps
        1, 0, 0, 0, 0, 0, 0, 0, // trigger AC, edge, no qualifier
    ];
    let mut b = [0u8; SECTOR];
    encode(&saved(1), &SlotOp::Put(0, state(2)), Slots::Empty, 1, &mut b);
    for place in [HEADER, HEADER + state_len(M)] {
        b[place..place + SETUP_LEN].copy_from_slice(&OLD);
    }
    let n = record_len(M);
    let crc = crc32(0, &b[..n]);
    b[n..n + 4].copy_from_slice(&crc.to_le_bytes());

    let now = decode::<M>(&b).expect("the old record loads").1.current;
    let slot = decode_slot::<M>(&b, &DEF, 0).expect("the old S1 loads");
    for s in [now.setup, slot.setup] {
        assert_eq!(
            s.ch.map(|c| (c.on, c.range, c.pos, c.invert)),
            [(true, 5, -10, false), (true, 7, 20, false)]
        );
        assert_eq!((s.tb, s.trig_level_px, s.h_pos_ps), (Tb::Us20, -30, 1_000_000));
        let mut again = [0u8; SETUP_LEN];
        encode_setup(&s, &mut again);
        assert_eq!(again, OLD);
    }
}
