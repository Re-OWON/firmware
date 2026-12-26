//! The read-out arbiter: who may read the FPGA's record FIFOs (CMD_TAKE .. CMD_RELEASE) or the
//! 0x60-0x64 read-back, and the one window-code buffer those readers share. Before, every reader
//! asked the others' `active()` flags in its own ad-hoc condition; now a reader `claim`s a `Holder`
//! and the take sequences (`window::take`, `window::take_record`, `start::take_record`,
//! `csv::RecordExport::take`, `take::write_step`, `phase::measure`) require `&mut Claim`, so a
//! reader that forgot to claim does not compile. A claim is released when it is dropped.
//!
//! The table (`ROWS`, one row per requester, the sites named in its comments; "refuses" = the claim
//! fails while that holder holds; "preempts" = the caller aborts that holder first, then claims, as
//! the key / SCPI paths did with `TakeRunner::abort`; a claim made while a preempted holder still
//! holds fails like a refusal). Derived from the ad-hoc exclusion the sites had; host test
//! `table_rows` writes every row out.
//!
//! A holder never claims twice at once (its own bit set: refused). `Scan` claims around the phase
//! choice of a start (fw acquire.rs `Acquire::start`: the takes of `phase::measure`); its entries
//! also query the gate (`refusing`) first and preempt the take-run before the restart. The window
//! buffer (`Claim::codes`) belongs to Screen and Csv only; the table makes the two refuse each
//! other (host test `window_users_exclude_each_other`). What each holder uses is in `uses`; the
//! build fails when two that share something may hold at once.
//!
//! The take loop (on from boot) ends a run and starts the next one in the same pass, also on a held
//! record, so a TakeLoop claim is held at every console dispatch: a Console that it refused got
//! `read-out busy` for as long as the loop ran (unit: minutes, in RUN and STOP). Console now
//! preempts the loop run as the SCPI screen read-out does (`claim_preempting`); a console SHADOW
//! single run (`TakeRun`) ends by itself and still refuses.

use core::cell::{Cell, UnsafeCell};

/// A reader of the record FIFOs / read-back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Holder {
    Screen,
    Csv,
    Shot,
    RefSave,
    TakeRun,
    TakeLoop,
    Console,
    Scan,
}

/// Every holder, in the order `refusing` reports the first refuser.
pub const HOLDERS: [Holder; 8] = [
    Holder::Screen,
    Holder::Csv,
    Holder::Shot,
    Holder::RefSave,
    Holder::TakeRun,
    Holder::TakeLoop,
    Holder::Console,
    Holder::Scan,
];

/// What a requester does to a holder that holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Both may hold.
    Coexist,
    /// The claim fails while it holds.
    Refuse,
    /// The requester aborts it first (caller), then claims.
    Preempt,
}

/// One row of the table: what `req` does to the holders in the two masks (`bit`).
struct Row {
    req: Holder,
    refused_by: u16,
    preempts: u16,
}

/// The holders of `hs` as a mask.
const fn mask(hs: &[Holder]) -> u16 {
    let (mut m, mut i) = (0, 0);
    while i < hs.len() {
        m |= bit(hs[i]);
        i += 1;
    }
    m
}

const fn row(req: Holder, refused_by: &[Holder], preempts: &[Holder]) -> Row {
    Row { req, refused_by: mask(refused_by), preempts: mask(preempts) }
}

/// The table (module doc), one row per requester with its sites.
const ROWS: [Row; 8] = {
    use Holder::*;
    [
        // SCPI CHn? (usb_io, remote_facts csv flag)
        row(Screen, &[Csv], &[TakeRun, TakeLoop]),
        // CSV save (keys.rs, csv_io::request)
        row(Csv, &[Screen, Csv], &[TakeRun, TakeLoop]),
        // SHOT save (keys.rs, screen.rs)
        row(Shot, &[Shot, Csv], &[]),
        // REF save waiting (ref_io)
        row(RefSave, &[], &[]),
        // console SHADOW start / key run
        row(TakeRun, &[Screen, Csv], &[TakeRun, TakeLoop]),
        // loop run (usb_io retry)
        row(TakeLoop, &[TakeRun, TakeLoop, Screen, Csv, RefSave], &[]),
        // RTAKE / RDUMP / SHADOW DEPTH
        row(Console, &[Screen, Csv, TakeRun], &[TakeLoop]),
        // PHASE SCAN / RELOAD / Self-cal Done
        row(Scan, &[Screen, Csv, Shot], &[TakeRun, TakeLoop]),
    ]
};

/// What `req` does to `held` (`ROWS`).
pub const fn rule(req: Holder, held: Holder) -> Rule {
    let mut i = 0;
    while i < ROWS.len() {
        if ROWS[i].req as u8 == req as u8 {
            return if ROWS[i].refused_by & bit(held) != 0 {
                Rule::Refuse
            } else if ROWS[i].preempts & bit(held) != 0 {
                Rule::Preempt
            } else {
                Rule::Coexist
            };
        }
        i += 1;
    }
    Rule::Coexist
}

/// What a holder reads or writes while it holds.
#[derive(Clone, Copy)]
struct Uses {
    /// The record FIFOs (CMD_TAKE .. CMD_RELEASE).
    record_fifos: bool,
    /// The window-code buffer (`Claim::codes`).
    window_codes: bool,
    /// The read-back rows 0x60-0x64.
    readback_rows: bool,
}

const fn uses(h: Holder) -> Uses {
    const NOTHING: Uses = Uses { record_fifos: false, window_codes: false, readback_rows: false };
    const RECORD: Uses = Uses { record_fifos: true, ..NOTHING };
    match h {
        Holder::Screen | Holder::Csv => Uses { window_codes: true, ..RECORD },
        Holder::Shot => Uses { readback_rows: true, ..NOTHING },
        // its claim only keeps the loop from a new run (files refs.rs `PendingSave`)
        Holder::RefSave => NOTHING,
        Holder::TakeRun | Holder::TakeLoop | Holder::Console => RECORD,
        // a RELOAD behind the same gate configures the FPGA anew, which ends a read-back too
        Holder::Scan => Uses { readback_rows: true, ..RECORD },
    }
}

/// Holders that use the window-code buffer.
const fn owns_window(h: Holder) -> bool {
    uses(h).window_codes
}

/// The exceptions of the check below: a claim of these ends in the call that took it (a console
/// command, a segment choice, the phase choice of a start), so no other requester runs while it
/// holds and most rows leave it out.
const HELD_WITHIN_ONE_CALL: &[Holder] = &[Holder::Console, Holder::Scan];

/// Two holders with a common resource refuse or preempt each other, in both directions, or the
/// build fails. The window codes know no exception (`Claim::codes` relies on it); an exception that
/// no row needs fails too. A row may refuse more (Shot under Csv, TakeLoop under RefSave).
const _: () = {
    let mut needed = 0;
    let mut pair = 0;
    while pair < HOLDERS.len() * HOLDERS.len() {
        let (req, held) = (HOLDERS[pair / HOLDERS.len()], HOLDERS[pair % HOLDERS.len()]);
        pair += 1;
        let (a, b) = (uses(req), uses(held));
        let share_codes = a.window_codes && b.window_codes;
        let share =
            share_codes || a.record_fifos && b.record_fifos || a.readback_rows && b.readback_rows;
        // `claim` itself refuses a holder that holds already
        if req as u8 == held as u8 || !share || !matches!(rule(req, held), Rule::Coexist) {
            continue;
        }
        assert!(!share_codes, "two holders of the window codes may hold at once");
        assert!(
            mask(HELD_WITHIN_ONE_CALL) & bit(held) != 0,
            "two holders that share a resource may hold at once"
        );
        needed |= bit(held);
    }
    assert!(needed == mask(HELD_WITHIN_ONE_CALL), "an exception that no row needs");
};

const fn bit(h: Holder) -> u16 {
    1 << h as u8
}

/// The arbiter and the window-code buffer (~1 KB, a static buffer of the fw: a frame of main has
/// at most 2048 B, any other frame 1 KB, the stack rule of the fw).
pub struct ReadOut {
    held: Cell<u16>,
    codes: UnsafeCell<[i8; crate::window::WIN_MAX as usize]>,
}

impl ReadOut {
    pub const fn new() -> Self {
        ReadOut { held: Cell::new(0), codes: UnsafeCell::new([0; crate::window::WIN_MAX as usize]) }
    }

    /// `h` holds.
    pub fn is_held(&self, h: Holder) -> bool {
        self.held.get() & bit(h) != 0
    }

    /// `h` holds and the table makes `req` refuse it (the gate queries of the scan entries, the key
    /// and console refusals; the same test as `claim` minus the preempt rows).
    pub fn blocked_by(&self, req: Holder, h: Holder) -> bool {
        self.is_held(h) && rule(req, h) == Rule::Refuse
    }

    /// The first holder that refuses `req` now (`blocked_by`).
    pub fn refusing(&self, req: Holder) -> Option<Holder> {
        HOLDERS.into_iter().find(|&h| self.blocked_by(req, h))
    }

    /// The holder `req` has to abort before it can claim (the first held one the table preempts).
    pub fn preempts(&self, req: Holder) -> Option<Holder> {
        HOLDERS.into_iter().find(|&h| self.is_held(h) && h != req && rule(req, h) == Rule::Preempt)
    }

    /// Claim for `holder`: None while a holder refuses it, one it preempts still holds, or it holds
    /// already.
    pub fn claim(&self, holder: Holder) -> Option<Claim<'_>> {
        let blocked = HOLDERS
            .into_iter()
            .any(|h| self.is_held(h) && (h == holder || rule(holder, h) != Rule::Coexist));
        if blocked {
            return None;
        }
        self.held.set(self.held.get() | bit(holder));
        Some(Claim { owner: self, holder })
    }

    /// Claim for `holder` after the holder it preempts (`preempts`) is aborted by `abort` (the
    /// caller drops that claim, e.g. fw `TakeRunner::abort` for a loop run); Err(the first holder
    /// in the way: a refuser, a preempted one `abort` left holding, or `holder` itself) for the
    /// busy reply.
    pub fn claim_preempting(
        &self,
        holder: Holder,
        abort: impl FnOnce(Holder),
    ) -> Result<Claim<'_>, Holder> {
        if let Some(h) = self.refusing(holder) {
            return Err(h);
        }
        if let Some(h) = self.preempts(holder) {
            abort(h);
        }
        self.claim(holder)
            .ok_or_else(|| self.refusing(holder).or(self.preempts(holder)).unwrap_or(holder))
    }
}

impl Default for ReadOut {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for ReadOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReadOut({:#06x})", self.held.get())
    }
}

/// A held claim; released on drop. The take sequences require `&mut Claim`.
#[derive(Debug)]
pub struct Claim<'a> {
    owner: &'a ReadOut,
    holder: Holder,
}

impl<'a> Claim<'a> {
    pub fn holder(&self) -> Holder {
        self.holder
    }

    /// The window-code buffer (Screen and Csv claims only: the table keeps the two apart).
    pub fn codes(&mut self) -> &mut [i8; crate::window::WIN_MAX as usize] {
        assert!(owns_window(self.holder), "{:?} has no window buffer", self.holder);
        // The check after `uses` proves the exclusion for every holder of the window codes.
        // SAFETY: only a Screen or Csv claim gets here, they refuse each other and a holder claims
        // once, so this is the only live claim with the buffer; the returned `&mut` is tied to this
        // `&mut self`, as every `view` slice is to a `&self` of it, so neither outlives the claim
        // nor overlaps the other (main loop only, no interrupts).
        unsafe { &mut *self.owner.codes.get() }
    }

    /// The first `n` codes written through `codes` (the CSV save's rows, the SCPI reply of a screen
    /// read-out), borrowed from this claim: no `codes` call and no release while the slice lives.
    pub fn view(&self, n: usize) -> &[i8] {
        assert!(owns_window(self.holder), "{:?} has no window buffer", self.holder);
        // SAFETY: as `codes` (this claim owns the buffer, no other claim can write it); the slice
        // borrows `self`, so `codes` (`&mut self`) and the release (drop) of this claim wait for
        // its end.
        unsafe { &(&*self.owner.codes.get())[..n] }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.owner.held.set(self.owner.held.get() & !bit(self.holder));
    }
}

/// A fresh arbiter that lives for the program (host tests).
#[cfg(any(test, feature = "test-support"))]
pub fn leaked() -> &'static ReadOut {
    std::boxed::Box::leak(std::boxed::Box::new(ReadOut::new()))
}

/// A claim of `holder` on a fresh arbiter (host tests of take sequences).
#[cfg(any(test, feature = "test-support"))]
pub fn test_claim(holder: Holder) -> Claim<'static> {
    leaked().claim(holder).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// Every (requester, holder) pair: the claim result is the table row; a holder with its claim
    /// dropped is free again.
    #[test]
    fn every_holder_pair() {
        for req in HOLDERS {
            for held in HOLDERS {
                let ro = ReadOut::new();
                let first = ro.claim(held).unwrap();
                let second = ro.claim(req);
                let expect_ok = req != held && rule(req, held) == Rule::Coexist;
                assert_eq!(second.is_some(), expect_ok, "{req:?} while {held:?} holds");
                drop(second);
                assert_eq!(ro.refusing(req), (rule(req, held) == Rule::Refuse).then_some(held));
                assert_eq!(ro.blocked_by(req, held), rule(req, held) == Rule::Refuse);
                assert_eq!(
                    ro.preempts(req),
                    (req != held && rule(req, held) == Rule::Preempt).then_some(held)
                );
                drop(first);
                assert!(ro.claim(req).is_some(), "{req:?} free after {held:?} dropped");
            }
        }
    }

    /// The table, written out (module doc).
    #[test]
    fn table_rows() {
        use Holder::*;
        let of = |req: Holder, r: Rule| {
            HOLDERS.into_iter().filter(|&h| rule(req, h) == r).collect::<Vec<_>>()
        };
        assert_eq!(of(Screen, Rule::Refuse), [Csv]);
        assert_eq!(of(Csv, Rule::Refuse), [Screen, Csv]);
        assert_eq!(of(Shot, Rule::Refuse), [Csv, Shot]);
        assert_eq!(of(RefSave, Rule::Refuse), []);
        assert_eq!(of(TakeRun, Rule::Refuse), [Screen, Csv]);
        assert_eq!(of(TakeLoop, Rule::Refuse), [Screen, Csv, RefSave, TakeRun, TakeLoop]);
        assert_eq!(of(Console, Rule::Refuse), [Screen, Csv, TakeRun]);
        assert_eq!(of(Console, Rule::Preempt), [TakeLoop]);
        assert_eq!(of(Scan, Rule::Refuse), [Screen, Csv, Shot]);
        for r in [Screen, Csv, TakeRun, Scan] {
            assert_eq!(of(r, Rule::Preempt), [TakeRun, TakeLoop], "{r:?}");
        }
        for r in [Shot, RefSave, TakeLoop] {
            assert!(of(r, Rule::Preempt).is_empty(), "{r:?}");
        }
    }

    /// The window buffer is shared by Screen and Csv: they never hold together.
    #[test]
    fn window_users_exclude_each_other() {
        let ro = ReadOut::new();
        let mut c = ro.claim(Holder::Csv).unwrap();
        assert!(ro.claim(Holder::Screen).is_none());
        c.codes()[0] = 7;
        assert_eq!(c.view(1), [7]);
        drop(c);
        let mut s = ro.claim(Holder::Screen).unwrap();
        assert!(ro.claim(Holder::Csv).is_none());
        s.codes()[1] = -3;
        assert_eq!(s.view(2), [7, -3]);
    }

    /// The take loop starts its next run in the pass its last one ended, so a loop claim is held at
    /// every console dispatch. The console read-out (fw console_cmd record.rs `record_dump`)
    /// preempts it and gets the read-out; before, `TakeLoop` refused `Console` and RDUMP? answered
    /// `read-out busy` for as long as the loop ran.
    #[test]
    fn console_read_out_preempts_the_running_loop() {
        use core::cell::RefCell;
        let ro = leaked();
        // the loop run of the pass (pass/take_run.rs pass_usb_loop_run: start after every ended
        // run)
        let run: RefCell<Option<Claim<'static>>> = RefCell::new(None);
        for pass in 0..3 {
            *run.borrow_mut() = Some(ro.claim(Holder::TakeLoop).expect("the loop restarts"));
            // the console dispatch of this pass
            let mut aborted = None;
            let got = ro.claim_preempting(Holder::Console, |h| {
                aborted = Some(h);
                *run.borrow_mut() = None; // TakeRunner::abort drops the run's claim
            });
            assert_eq!(
                got.as_ref().map(Claim::holder),
                Ok(Holder::Console),
                "pass {pass}: RDUMP? gets the read-out"
            );
            assert_eq!(aborted, Some(Holder::TakeLoop));
            assert!(run.borrow().is_none(), "the loop run was aborted");
        }
        // a console SHADOW single run and the window users still refuse, named for the busy reply;
        // nothing aborted
        for held in [Holder::TakeRun, Holder::Screen, Holder::Csv] {
            let ro = ReadOut::new();
            let _h = ro.claim(held).unwrap();
            assert_eq!(
                ro.claim_preempting(Holder::Console, |h| panic!("{h:?} aborted")).err(),
                Some(held)
            );
        }
        // an abort that leaves the loop holding: busy, named
        let ro = ReadOut::new();
        let _loop = ro.claim(Holder::TakeLoop).unwrap();
        assert_eq!(ro.claim_preempting(Holder::Console, |_| {}).err(), Some(Holder::TakeLoop));
    }

    #[test]
    #[should_panic(expected = "no window buffer")]
    fn only_window_users_get_the_buffer() {
        let ro = ReadOut::new();
        let mut c = ro.claim(Holder::Shot).unwrap();
        c.codes();
    }

    /// The scan's claim: refused under the screen wait, the CSV save and the screenshot; coexists
    /// with a waiting REF save and a console read.
    #[test]
    fn scan_claim_under_each_holder() {
        use Holder::*;
        for (held, ok) in
            [(Screen, false), (Csv, false), (Shot, false), (RefSave, true), (Console, true)]
        {
            let ro = ReadOut::new();
            let _held = ro.claim(held).unwrap();
            assert_eq!(ro.claim(Scan).is_some(), ok, "Scan while {held:?} holds");
        }
    }
}
