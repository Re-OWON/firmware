//! Host tests of the screenshot save (shot::ShotIo): the lend refused mid-file, a read-back timeout and `zero_missed`.
//! The harness is the parent module's (`Ram`, `file`, `fsck_clean`).
use super::*;
use crate::shot::ShotIo;
use fpgamap::readout::Holder;
use fpgamap::glass::shot::{Shot, FILE_BYTES};
use fpgamap::regs::addr::{SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_ENABLE, SHOT_FIFO, SHOT_READY, SHOT_STROBE};


/// How the 0x64 ready of the glass read-back answers (protocol: fpgamap::glass::readback::ReadBack::window).
#[derive(Clone, Copy, PartialEq)]
enum Ready {
    /// The stale "done" (0) first, then 1.
    Normal,
    /// Windows after the first `n` strobes never get ready (0 for ever).
    DeadAfter(u32),
    /// Ready reads 1 from the start: the 0 is never seen.
    NeverZero,
}

struct Glass {
    ready: Ready,
    start: usize,
    popped: usize,
    reads: u32,
    strobes: u32,
}

fn glass(ready: Ready) -> GlassBus {
    fpga_model::RegFile::with(Glass { ready, start: 0, popped: 0, reads: 0, strobes: 0 })
}

fn pixel(p: usize) -> u16 {
    (p as u32).wrapping_mul(40503) as u16 ^ (p >> 7) as u16
}

impl fpga_model::Behaviour for Glass {
    fn write(&mut self, reg: u8, _: u16, w: &fpga_model::Written) {
        if reg == SHOT_STROBE {
            self.start = w.or(SHOT_ADDR_LO, 0) as usize | (w.or(SHOT_ADDR_HI, 0) as usize) << 16;
            (self.popped, self.reads) = (0, 0);
            self.strobes += 1;
        }
    }
    fn read(&mut self, reg: u8, _: &fpga_model::Written) -> Option<u16> {
        if reg == SHOT_READY {
            self.reads += 1;
            return Some(match self.ready {
                Ready::Normal => (self.reads > 1) as u16,
                Ready::DeadAfter(n) if self.strobes > n => 0,
                Ready::DeadAfter(_) => (self.reads > 1) as u16,
                Ready::NeverZero => 1,
            });
        }
        (reg == SHOT_FIFO).then(|| {
            self.popped += 1;
            pixel(self.start + self.popped - 1)
        })
    }
}

type GlassBus = fpga_model::RegFile<Glass>;

/// The BMP of a normal read-back (Shot::fill per cluster, cut to FILE_BYTES).
fn bmp() -> Vec<u8> {
    let mut b = glass(Ready::Normal);
    let mut shot = Shot::new();
    shot.start(&mut b, 0);
    let mut out = Vec::new();
    for n in 0..FILE_BYTES.div_ceil(SECTOR) {
        let mut s = [0u8; fat::SECTOR];
        shot.fill(&mut b, n, &mut s, |_| {}, fpgamap::glass::readback::READY_TIMEOUT_US).unwrap();
        out.extend_from_slice(&s);
    }
    out.truncate(FILE_BYTES as usize);
    out
}

fn run_shot(io: &mut ShotIo, b: &mut GlassBus, d: &mut Ram, mut ms: u32, step_ms: u32) -> (Outcome, u32) {
    for _ in 0..10_000 {
        if let Some(o) = io.poll(b, ms, |_| {}, d) {
            assert!(!io.active());
            return (o, ms);
        }
        ms += step_ms;
    }
    panic!("the shot never answered");
}

/// The (seen, missed) READY0 counts of the outcome's SAVE line.
fn ready0(o: &Outcome) -> (u16, u16) {
    match o.tail {
        crate::SaveTail::Ready0 { seen, missed } => (seen, missed),
        t => panic!("no ready0 in {t:?}"),
    }
}

/// The last 0x65 (read-back enable) write of the bus.
fn last_enable(b: &GlassBus) -> Option<u16> {
    b.writes().iter().rev().find(|w| w.0 == SHOT_ENABLE).map(|w| w.1)
}

#[test]
fn shot_lend_refused_mid_file_is_busy_with_the_capture_aborted_and_the_drive_fsck_clean() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::Normal), ram(), ShotIo::new());
    without(&mut d, "IMAGE3.BMP");
    d.grants = Some(2); // the open and cluster 0; every later lend refused
    io.request(2, ro);
    let (o, ms) = run_shot(&mut io, &mut b, &mut d, 0, 100);
    assert_eq!((o.note, o.name), ("Busy", "IMAGE3.BMP"), "a lend refused past the deadline ends the shot Busy");
    assert!(ms >= LEND_DEADLINE_MS, "the Busy comes only after the lend deadline");
    assert_eq!(last_enable(&b), Some(0), "the read-back is switched off (0xA5 = 0) when the shot is abandoned");
    assert!(ro.claim(Holder::Shot).is_some(), "the Shot claim of the read-out arbiter is released");
    d.grants = None;
    let f = file(&mut d, "IMAGE3.BMP").expect("the created file stays: no remove path in the shot");
    let want = bmp();
    assert_eq!(f.len(), want.len(), "the entry has the full BMP size");
    assert!(f[..SECTOR as usize] == want[..SECTOR as usize], "cluster 0, written before the refusal, is the BMP's");
    assert!(f[SECTOR as usize..2 * SECTOR as usize] != want[SECTOR as usize..2 * SECTOR as usize], "no cluster after the refusal was written");
    fsck_clean("after a mid-file refusal", &d);
    // the next shot rewrites the same file in place to the full BMP
    io.request(2, ro);
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 10).0.note, "Saved");
    assert!(file(&mut d, "IMAGE3.BMP").unwrap() == want, "the retry fills the file completely");
}

#[test]
fn shot_read_back_timeout_is_error_and_leaves_a_fsck_clean_drive() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::DeadAfter(3)), ram(), ShotIo::new());
    without(&mut d, "IMAGE6.BMP");
    io.request(5, ro);
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!((o.note, o.name), ("Error", "IMAGE6.BMP"), "a window never ready ends the shot with Error");
    assert_eq!(last_enable(&b), Some(0), "the read-back is switched off after the timeout");
    assert_eq!(b.strobes, 4, "3 ready windows, the one that timed out, and no window after it");
    assert!(ro.claim(Holder::Shot).is_some(), "the Shot claim is released");
    assert!(d.changed >= 2, "UNIT ATTENTION on create and at the end");
    fsck_clean("after a read-back timeout", &d);
    // the drive and the file are usable: a healthy read-back rewrites it completely
    let mut healthy = glass(Ready::Normal);
    io.request(5, ro);
    assert_eq!(run_shot(&mut io, &mut healthy, &mut d, 0, 10).0.note, "Saved");
    assert!(file(&mut d, "IMAGE6.BMP").unwrap() == bmp());
    fsck_clean("after the retry", &d);
}

#[test]
fn shot_zero_missed_is_error_and_the_counts_swap_seen_for_missed() {
    let ro = readout();
    let (mut d, mut io) = (ram(), ShotIo::new());
    without(&mut d, "IMAGE7.BMP");
    io.request(6, ro);
    let (normal, _) = run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10);
    assert_eq!(normal.note, "Saved");
    let (seen, missed) = ready0(&normal);
    assert!(seen > 0 && missed == 0, "a normal read-back sees every 0: {seen}/{missed}");
    io.request(6, ro);
    let (o, _) = run_shot(&mut io, &mut glass(Ready::NeverZero), &mut d, 0, 10);
    assert_eq!((o.note, o.name), ("Error", "IMAGE7.BMP"), "a window accepted without ready 0 makes the shot an Error");
    assert_eq!(ready0(&o), (0, seen), "every window counted as missed, none seen");
    assert!(file(&mut d, "IMAGE7.BMP").is_some(), "the file was written to its end");
}

/// The outcome fields of the screenshot save (saved, error without READY0, busy past the lend deadline), as in the SAVE lines
/// recorded at master 43f683f31 (filereply tests pin the lines from the same fields).
#[test]
fn shot_save_reply_lines_recorded() {
    let ro = readout();
    let (mut d, mut io) = (ram(), ShotIo::new());
    without(&mut d, "IMAGE7.BMP");
    io.request(6, ro);
    let (o, _) = run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10);
    assert_eq!(save_fields(&o), "IMAGE7.BMP Saved ms 490 ready0 75/0");
    io.request(6, ro);
    let (o, _) = run_shot(&mut io, &mut glass(Ready::NeverZero), &mut d, 0, 10);
    assert_eq!(save_fields(&o), "IMAGE7.BMP Error ms 490 ready0 0/75");
    let mut b = glass(Ready::Normal);
    without(&mut d, "IMAGE3.BMP");
    d.grants = Some(2);
    io.request(2, ro);
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 100);
    assert_eq!(save_fields(&o), "IMAGE3.BMP Busy ms 3300 ready0 2/0");
}
