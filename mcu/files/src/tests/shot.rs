//! Host tests of the screenshot save (shot::ShotIo): the lend refused mid-file, a read-back
//! timeout. The harness is the parent module's (`Ram`, `file`, `fsck_clean`).
use super::*;
use crate::shot::ShotIo;
use fpgamap::glass::shot::{FILE_BYTES, Shot};
use fpgamap::regs::addr::{SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_FIFO, SHOT_READY, SHOT_STROBE};
use scope_core::readout::Holder;

/// How the 0x64 ready of the glass read-back answers (protocol:
/// fpgamap::glass::readback::read_window).
#[derive(Clone, Copy, PartialEq)]
enum Ready {
    /// 0 for the first read (the capture runs), then 1.
    Normal,
    /// Windows after the first `n` strobes never get ready (0 for ever).
    DeadAfter(u32),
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

/// A glass read-back without a fault.
pub(super) fn ready_glass() -> impl fpgamap::Bus {
    glass(Ready::Normal)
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
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    fn read(&mut self, reg: u8, _: &fpga_model::Written) -> Option<u16> {
        if reg == SHOT_READY {
            self.reads += 1;
            return Some(match self.ready {
                Ready::Normal => u16::from(self.reads > 1),
                Ready::DeadAfter(n) if self.strobes > n => 0,
                Ready::DeadAfter(_) => u16::from(self.reads > 1),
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
    shot.start(0);
    let mut out = Vec::new();
    for n in 0..FILE_BYTES.div_ceil(SECTOR) {
        let mut s = [0u8; fat::SECTOR];
        shot.fill(&mut b, n, &mut s, &mut NoWait).unwrap();
        out.extend_from_slice(&s);
    }
    out.truncate(FILE_BYTES as usize);
    out
}

fn run_shot(
    io: &mut ShotIo,
    b: &mut GlassBus,
    d: &mut Ram,
    mut ms: u32,
    step_ms: u32,
) -> (Outcome, u32) {
    for _ in 0..10_000 {
        if let Some(o) = io.poll(b, ms, &mut NoWait, d) {
            assert!(!io.active());
            return (o, ms);
        }
        ms += step_ms;
    }
    panic!("the shot never answered");
}

#[test]
fn shot_lend_refused_mid_file_is_busy_with_the_capture_aborted_and_the_drive_fsck_clean() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::Normal), ram(), ShotIo::new());
    without(&mut d, "IMAGE3.BMP");
    d.grants = Some(2); // the open and cluster 0; every later lend refused
    assert!(io.request(2, ro));
    let (o, ms) = run_shot(&mut io, &mut b, &mut d, 0, 100);
    assert_eq!(
        (o.note, o.name),
        (FileResult::Busy, "IMAGE3.BMP"),
        "a lend refused past the deadline ends the shot Busy"
    );
    assert!(ms >= LEND_DEADLINE_MS, "the Busy comes only after the lend deadline");
    assert!(ro.claim(Holder::Shot).is_some(), "the Shot claim of the read-out arbiter is released");
    assert!(
        !io.active() && !io.idle(),
        "the failed new file waits for a granted lend; the save is over for the screen"
    );
    let f =
        file(&mut d, "IMAGE3.BMP").expect("the new file stays while the drive refuses every lend");
    let want = bmp();
    assert_eq!(f.len(), want.len(), "the entry has the full BMP size");
    let block = |n: usize| n * SECTOR as usize..(n + 1) * SECTOR as usize;
    assert!(f[block(0)].iter().all(|&b| b == 0), "no BMP header before the last block");
    assert!(f[block(1)] == want[block(1)], "block 1, written before the refusal, is the BMP's");
    assert!(f[block(2)] != want[block(2)], "no block after the refusal was written");
    fsck_clean("after a mid-file refusal", &d);
    assert!(!io.request(2, ro), "no new save while the failed file is to remove");
    // the first granted lend removes the file: no full-size file over stale clusters
    d.grants = None;
    let changed = d.changed;
    assert!(io.poll(&mut b, ms, &mut NoWait, &mut d).is_none());
    assert!(io.idle() && file(&mut d, "IMAGE3.BMP").is_none(), "the failed new file is removed");
    assert_eq!(d.changed, changed + 1, "UNIT ATTENTION for the removal");
    fsck_clean("after the removal", &d);
    // the next shot creates it again with the full BMP
    assert!(io.request(2, ro));
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 10).0.note, FileResult::Saved);
    assert!(file(&mut d, "IMAGE3.BMP").unwrap() == want, "the retry fills the file completely");
}

#[test]
fn shot_read_back_timeout_is_error_and_leaves_a_fsck_clean_drive() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::DeadAfter(3)), ram(), ShotIo::new());
    without(&mut d, "IMAGE6.BMP");
    assert!(io.request(5, ro));
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!(
        (o.note, o.name),
        (FileResult::WriteError, "IMAGE6.BMP"),
        "a window never ready ends the shot with Error"
    );
    assert_eq!(b.strobes, 4, "3 ready windows, the one that timed out, and no window after it");
    assert!(ro.claim(Holder::Shot).is_some(), "the Shot claim is released");
    assert!(d.changed >= 2, "UNIT ATTENTION on create and at the end");
    settle(&mut io, &mut b, &mut d);
    assert!(file(&mut d, "IMAGE6.BMP").is_none(), "the new file of the timed-out shot is removed");
    fsck_clean("after a read-back timeout", &d);
    // the drive and the file are usable: a healthy read-back rewrites it completely
    let mut healthy = glass(Ready::Normal);
    assert!(io.request(5, ro));
    assert_eq!(run_shot(&mut io, &mut healthy, &mut d, 0, 10).0.note, FileResult::Saved);
    assert!(file(&mut d, "IMAGE6.BMP").unwrap() == bmp());
    fsck_clean("after the retry", &d);
}

/// Polls until the failed file's removal is done.
fn settle(io: &mut ShotIo, b: &mut GlassBus, d: &mut Ram) {
    for _ in 0..10 {
        assert!(io.poll(b, 0, &mut NoWait, d).is_none());
        if io.idle() {
            return;
        }
    }
    panic!("the removal never ended");
}

/// An older picture of the name is never left half new, half old: a save that ends after its first
/// write removes it, one
/// that ends before (the drive refused) keeps it whole, and its outcome counts the wait for the
/// drive.
#[test]
fn shot_failed_over_an_older_picture_removes_it_once_written_to() {
    let ro = readout();
    let (mut d, mut io) = (ram(), ShotIo::new());
    without(&mut d, "IMAGE2.BMP");
    assert!(io.request(1, ro));
    assert_eq!(
        run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10).0.note,
        FileResult::Saved
    );
    assert!(file(&mut d, "IMAGE2.BMP").unwrap() == bmp());
    let mut dead = glass(Ready::DeadAfter(3));
    assert!(io.request(1, ro));
    assert_eq!(run_shot(&mut io, &mut dead, &mut d, 0, 10).0.note, FileResult::WriteError);
    settle(&mut io, &mut dead, &mut d);
    assert!(file(&mut d, "IMAGE2.BMP").is_none(), "half new, half old");
    fsck_clean("after a failed rewrite", &d);
    assert!(io.request(1, ro));
    assert_eq!(
        run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10).0.note,
        FileResult::Saved
    );
    for grants in [1, 0] {
        d.grants = Some(grants); // the open; nothing
        assert!(io.request(1, ro));
        let (o, _) = run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 50_000, 100);
        assert_eq!(o.note, FileResult::Busy);
        // the clock starts late: an outcome that kept the absolute ms would be far above the wait
        assert!(
            (LEND_DEADLINE_MS..LEND_DEADLINE_MS + 1_000).contains(&o.ms),
            "the wait counts: {} ms",
            o.ms
        );
        assert!(io.idle(), "nothing to remove");
        d.grants = None;
        assert!(file(&mut d, "IMAGE2.BMP").unwrap() == bmp(), "the older picture whole");
    }
}

/// A read-back that never gets ready ends the save before the older picture of the name is touched
/// (the zero block of its header waits for the first captured block).
#[test]
fn shot_read_back_dead_from_the_start_keeps_the_older_picture_whole() {
    let ro = readout();
    let (mut d, mut io) = (ram(), ShotIo::new());
    without(&mut d, "IMAGE2.BMP");
    assert!(io.request(1, ro));
    assert_eq!(
        run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10).0.note,
        FileResult::Saved
    );
    let mut dead = glass(Ready::DeadAfter(0));
    assert!(io.request(1, ro));
    let (o, _) = run_shot(&mut io, &mut dead, &mut d, 0, 10);
    assert_eq!((o.note, o.name), (FileResult::WriteError, "IMAGE2.BMP"));
    assert!(io.idle(), "nothing was written: nothing to remove");
    assert!(file(&mut d, "IMAGE2.BMP").expect("the older picture stays") == bmp(), "whole");
    fsck_clean("after a read-back dead from the start", &d);
}

/// C28-6: a file the USB host put under the name while the removal waited stays (Partial::remove
/// compares the entry).
#[test]
fn shot_failed_new_file_removal_keeps_a_file_the_host_put_there() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::DeadAfter(3)), ram(), ShotIo::new());
    without(&mut d, "IMAGE4.BMP");
    assert!(io.request(3, ro));
    d.grants = Some(1); // the open; the first cluster's lend is refused up to the deadline: Busy
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 100).0.note, FileResult::Busy);
    // the host replaces the file with its own, shorter one
    d.grants = None;
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    delete(&mut d, "IMAGE4.BMP");
    v.create_len(&mut d, &mut s, "", "IMAGE4.BMP", 100).unwrap();
    settle(&mut io, &mut b, &mut d);
    assert_eq!(file(&mut d, "IMAGE4.BMP").expect("the host's file stays").len(), 100);
    fsck_clean("after the removal skipped the host's file", &d);
}

/// C28-7: a refused request says so and the running save goes on.
#[test]
fn shot_request_reports_a_refusal_and_does_not_disturb_the_running_save() {
    let ro = readout();
    let (mut b, mut d, mut io) = (glass(Ready::Normal), ram(), ShotIo::new());
    without(&mut d, "IMAGE1.BMP");
    assert!(io.request(0, ro));
    assert!(!io.request(5, ro), "a save runs");
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!(
        (o.note, o.name),
        (FileResult::Saved, "IMAGE1.BMP"),
        "the first request's save ran undisturbed"
    );
    // a holder of the read-out arbiter refuses the claim
    let _csv = ro.claim(Holder::Csv).expect("csv claim");
    assert!(!io.request(0, ro), "the read-out refuses the Shot claim");
    assert!(io.idle());
}

/// The outcome fields of the screenshot save (saved, busy past the lend deadline; no tail), as in
/// the SAVE lines recorded at master 43f683f31 (fw file_lines tests pin the lines of the same
/// fields).
#[test]
fn shot_save_reply_lines_recorded() {
    let ro = readout();
    let (mut d, mut io) = (ram(), ShotIo::new());
    without(&mut d, "IMAGE7.BMP");
    assert!(io.request(6, ro));
    let (o, _) = run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10);
    assert_eq!(save_fields(&o), "IMAGE7.BMP Saved ms 490");
    let mut b = glass(Ready::Normal);
    without(&mut d, "IMAGE3.BMP");
    d.grants = Some(2);
    assert!(io.request(2, ro));
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 100);
    assert_eq!(save_fields(&o), "IMAGE3.BMP Busy ms 3300");
}

/// A drive on which `name` and OTHER.BIN, both of the BMP size, lead to one chain (damaged).
fn shared_image(name: &str) -> Ram {
    let mut d = ram();
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    without(&mut d, name);
    let other = v.create_filled(&mut d, &mut s, "", "OTHER.BIN", FILE_BYTES, b'o').unwrap();
    let e = v.create_len(&mut d, &mut s, "", name, FILE_BYTES).unwrap();
    v.free_chain(&mut d, &mut s, e.cluster).unwrap();
    d.d[e.at as usize + 26..][..2].copy_from_slice(&other.cluster.to_le_bytes());
    d
}

/// The other file as it was: its bytes and its clusters.
fn other_file_stays(d: &mut Ram, what: &str) {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, "OTHER.BIN").unwrap().unwrap();
    assert_eq!(v.check_entry(d, "", &e), Ok(()), "{what}: clusters of the other file");
    assert!(file(d, "OTHER.BIN").unwrap() == vec![b'o'; FILE_BYTES as usize], "{what}: bytes");
}

/// A screenshot over a BMP whose clusters another file shares: the picture goes to a new chain.
#[test]
fn shot_over_a_bmp_with_shared_clusters_leaves_the_other_file() {
    let (mut d, mut io) = (shared_image("IMAGE2.BMP"), ShotIo::new());
    assert!(io.request(1, readout()));
    let note = run_shot(&mut io, &mut glass(Ready::Normal), &mut d, 0, 10).0.note;
    assert_eq!(note, FileResult::Saved);
    assert!(file(&mut d, "IMAGE2.BMP").unwrap() == bmp());
    other_file_stays(&mut d, "saved");
}

/// A failed one removes its own file and frees none of the other file's clusters.
#[test]
fn a_failed_shot_over_a_bmp_with_shared_clusters_frees_none_of_the_other_file() {
    let (mut d, mut io) = (shared_image("IMAGE2.BMP"), ShotIo::new());
    let mut b = glass(Ready::DeadAfter(3));
    assert!(io.request(1, readout()));
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 10).0.note, FileResult::WriteError);
    settle(&mut io, &mut b, &mut d);
    assert!(file(&mut d, "IMAGE2.BMP").is_none());
    other_file_stays(&mut d, "failed");
}
