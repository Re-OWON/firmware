//! Host tests of `phase::Choice` (establish / calibrate / check / traced) on the unit-eye bus model
//! `Eye` (tests.rs): stored-phase match, key mismatch -> scan, Glitch -> rescan, scan fallback, the
//! watchdog kicks in the waits, the scan log, and the register writes against a reference sequence
//! with literal budgets.
use super::{Eye, eye};
use crate::acquire::{Acquire, Outcome, StartPort};
use crate::phase::{self, Check, Choice, ScanEnv};
use crate::start;
use scope_core::fe::Cal;
use scope_core::phase::Stored;
use scope_core::phase::{CapPhase, PhaseKey};
use scope_core::readout::{Holder::Scan, test_claim};
use scope_core::setup::Setup;
use std::cell::{Cell, RefCell};

use crate::test_record::TABLE;

/// Time base of the model: one ms per poll; the log kept as (n, entry, ms).
#[derive(Default)]
struct Host {
    polls: Cell<u32>,
    kicks: Cell<u32>,
    log: RefCell<Vec<(u32, u32, u32)>>,
}
impl phase::ScanHost for Host {
    fn poll(&self) {
        self.polls.set(self.polls.get() + 1);
    }
    fn kick(&self) {
        self.kicks.set(self.kicks.get() + 1);
    }
    fn stamp(&self) -> u32 {
        self.polls.get()
    }
    fn ms_since(&self, t0: u32) -> u32 {
        self.polls.get() - t0
    }
    fn log(&self, n: u32, entry: u32, ms: u32) {
        self.log.borrow_mut().push((n, entry, ms));
    }
}

fn cal() -> Cal {
    Cal::parse(TABLE).unwrap()
}

/// establish on `eye`: (phase, kicks, host).
fn establish(choice: &mut Choice, eye: &mut Eye, stored: Stored) -> (u8, u32, Host) {
    let host = Host::default();
    let mut env = ScanEnv { cal: &cal(), setup: &Setup::default(), host: &host };
    let p = choice.establish(eye, &mut test_claim(Scan), &mut env, stored);
    let p = p.expect("no pause asked for");
    (p, host.kicks.get(), host)
}

#[test]
fn choice_stored_phase_match_is_checked_not_scanned() {
    needs_phase_stepper!();
    let mut c = Choice::new();
    let mut e = eye(0, 0);
    let (p, _, host) = establish(&mut c, &mut e, Stored::Match(12));
    assert_eq!(
        (p, c.state(), c.check_result(), c.key_use()),
        (12, Some((12, phase::How::Stored)), Some(Check::Clean), phase::KeyUse::Match)
    );
    assert_eq!(c.take_scanned(), None, "a checked stored phase is not stored again");
    // one attempt (a check), every record logged in order with its phase
    assert_eq!(c.trace().map(|(t, _)| t.attempts), Some(1));
    let log = host.log.borrow();
    assert_eq!((c.log_count(), log.len() as u32), (e.records, e.records));
    assert!(log.iter().enumerate().all(|(i, l)| l.0 == i as u32));
    assert_eq!(
        phase::log_fields(log.last().unwrap().1).phase,
        12 + phase::CHECK_MARGIN,
        "the last judged phase is +margin"
    );
}

#[test]
fn choice_key_mismatch_scans() {
    needs_phase_stepper!();
    let mut c = Choice::new();
    let mut e = eye(0, 0);
    let (p, _, _) = establish(&mut c, &mut e, Stored::Mismatch);
    assert_eq!(
        (p, c.state(), c.check_result(), c.key_use()),
        (15, Some((15, phase::How::Scan)), None, phase::KeyUse::Mismatch)
    );
    assert_eq!(
        (c.take_scanned(), c.take_scanned()),
        (Some(15), None),
        "a clean scan waits for the caller once"
    );
    // nothing stored: scanned too
    let mut c = Choice::new();
    assert_eq!(establish(&mut c, &mut eye(0, 0), Stored::NoneStored).0, 15);
    assert_eq!(c.key_use(), phase::KeyUse::None);
}

#[test]
fn choice_glitch_at_the_stored_phase_rescans() {
    needs_phase_stepper!();
    // 0 lies in CH1's bad zone: the check glitches, the rescan finds the eye centre
    let mut c = Choice::new();
    let (p, _, _) = establish(&mut c, &mut eye(0, 0), Stored::Match(0));
    assert_eq!(
        (p, c.state(), c.check_result(), c.take_scanned()),
        (15, Some((15, phase::How::Scan)), Some(Check::Glitch), Some(15))
    );
}

#[test]
fn choice_scan_fallback() {
    needs_phase_stepper!();
    // lanes never flip at GND: nothing stored -> FALLBACK (unsettled)
    let mut c = Choice::new();
    let (p, _, _) = establish(&mut c, &mut eye(0, u32::MAX), Stored::NoneStored);
    assert_eq!(
        (p, c.state(), c.take_scanned()),
        (phase::FALLBACK, Some((phase::FALLBACK, phase::How::Unsettled)), None)
    );
    // a stored phase whose check cannot settle is kept (Unproven)
    let mut c = Choice::new();
    let (p, _, _) = establish(&mut c, &mut eye(0, u32::MAX), Stored::Match(12));
    assert_eq!(
        (p, c.state(), c.check_result()),
        (12, Some((12, phase::How::Stored)), Some(Check::Unproven))
    );
    // a forced scan (PHASE SCAN) that does not settle keeps the stored phase; the force is one-shot
    c.rescan();
    assert_eq!(c.state(), None);
    let (p, _, _) = establish(&mut c, &mut eye(0, u32::MAX), Stored::Match(12));
    assert_eq!((p, c.state(), c.check_result()), (12, Some((12, phase::How::Stored)), None));
    let (_, _, _) = establish(&mut c, &mut eye(0, 0), Stored::Match(12));
    assert_eq!(c.check_result(), Some(Check::Clean), "the force was spent: checked again");
    // a dropped force (start refused before the choice) does not scan later
    c.rescan();
    c.drop_forced_scan();
    establish(&mut c, &mut eye(0, 0), Stored::Match(12));
    assert_eq!(c.check_result(), Some(Check::Clean));
}

/// A scan that sees no bad phase at all has not seen the edges of the capture window: it names no
/// centre, so the stored phase stays and nothing is handed over to be stored.
#[test]
fn a_scan_with_64_clean_phases_keeps_the_stored_phase() {
    let mut no_zone = eye(0, 0);
    no_zone.zone_a = false;
    no_zone.zone_b = 100..=100;
    let mut c = Choice::new();
    c.rescan();
    let (p, _, _) = establish(&mut c, &mut no_zone, Stored::Match(12));
    assert_eq!((p, c.state(), c.take_scanned()), (12, Some((12, phase::How::Stored)), None));
    // nothing stored: the fallback phase, not stored as a measured one
    let mut c = Choice::new();
    let (p, _, _) = establish(&mut c, &mut no_zone, Stored::NoneStored);
    assert_eq!(
        (p, c.state(), c.take_scanned()),
        (phase::FALLBACK, Some((phase::FALLBACK, phase::How::Fallback)), None)
    );
}

#[test]
fn choice_waits_kick_the_watchdog_and_stay_in_budget() {
    // READY never comes: every record waits SCAN_RECORD_POLLS; a kick every SCAN_KICK_POLLS polls
    let mut c = Choice::new();
    let mut e = eye(0, 0);
    e.ready = false;
    let (p, kicks, host) = establish(&mut c, &mut e, Stored::NoneStored);
    let polls = host.polls.get();
    assert_eq!((p, c.state().map(|s| s.1)), (phase::FALLBACK, Some(phase::How::Unsettled)));
    assert!(polls > phase::SCAN_KICK_POLLS && polls <= phase::SCAN_BUDGET_POLLS, "polls {polls}");
    assert_eq!(kicks, polls / phase::SCAN_KICK_POLLS);
    assert_eq!(
        c.trace().map(|(t, ms)| (t.no_ready, ms)),
        Some((true, polls)),
        "no READY, ms = polls in this model"
    );
}

#[test]
fn choice_chosen_establishes_once_per_configuration() {
    needs_phase_stepper!();
    let mut c = Choice::new();
    let host = Host::default();
    let mut e = eye(0, 0);
    let mut lookups = 0;
    let pick = |c: &mut Choice, e: &mut Eye, lookups: &mut u32| {
        let mut env = ScanEnv { cal: &cal(), setup: &Setup::default(), host: &host };
        c.chosen(e, &mut test_claim(Scan), &mut env, |_| {
            *lookups += 1;
            Stored::Mismatch
        })
    };
    assert_eq!(pick(&mut c, &mut e, &mut lookups), Some(15));
    let records = e.records;
    assert_eq!(
        (pick(&mut c, &mut e, &mut lookups), e.records, lookups),
        (Some(15), records, 1),
        "chosen: no bus access"
    );
    c.set(&mut e, 64 + 7);
    assert_eq!(c.state(), Some((7, phase::How::Set)));
    c.forget();
    assert_eq!(
        (pick(&mut c, &mut e, &mut lookups), lookups),
        (Some(15), 2),
        "RELOAD: chosen again"
    );
}

/// The reference sequence with literal budgets: scan setup written, then the check (stored match)
/// and / or the scan.
fn reference(bus: &mut Eye, stored: Stored) {
    let (cal, setup) = (cal(), Setup::default());
    let traced = |bus: &mut Eye, run: &mut dyn FnMut(&mut Eye, &phase::Offsets) -> bool| {
        let scan = phase::scan_setup(&setup);
        start::start(bus, &cal, &scan);
        run(bus, &phase::scan_offsets(&cal, &scan))
    };
    let scan = |bus: &mut Eye| {
        traced(bus, &mut |b, ofs| {
            let cx = phase::ScanCtx {
                window: phase::ScanWindow::of(&phase::scan_setup(&setup)),
                polls: 80_000,
                trace: &mut phase::Trace::default(),
                log: &mut |_, _| {},
                ofs: Some(ofs),
            };
            phase::calibrate(b, &mut test_claim(Scan), 1_000_000, &mut || {}, cx);
            true
        });
    };
    match stored {
        Stored::Match(p) => {
            let glitch = traced(bus, &mut |b, ofs| {
                let budget = phase::CheckBudget { centre: 250_000, verdict: 150_000 };
                let cx = phase::ScanCtx {
                    window: phase::ScanWindow::of(&phase::scan_setup(&setup)),
                    polls: 80_000,
                    trace: &mut phase::Trace::default(),
                    log: &mut |_, _| {},
                    ofs: Some(ofs),
                };
                phase::check_logged(b, &mut test_claim(Scan), budget, &mut || {}, cx, p)
                    == phase::Check::Glitch
            });
            if glitch {
                scan(bus);
            }
        }
        _ => scan(bus),
    }
}

#[test]
fn choice_register_writes_match_the_pre_move_fw() {
    for stored in [Stored::Match(12), Stored::Match(0), Stored::Mismatch, Stored::NoneStored] {
        // READY after 3 polls (budgets far) or 2_000 (unsettled: the check's and the scan's budgets
        // run out)
        for (unsettled, ready_after) in [(0, 3), (u32::MAX, 3), (0, 2_000), (u32::MAX, 2_000)] {
            let (mut a, mut b) = (eye(0, unsettled), eye(0, unsettled));
            (a.ready_after, b.ready_after) = (ready_after, ready_after);
            let after = &mut a;
            let host = Host::default();
            let mut env = ScanEnv { cal: &cal(), setup: &Setup::default(), host: &host };
            Choice::new().establish(after, &mut test_claim(Scan), &mut env, stored);
            let before = &mut b;
            reference(before, stored);
            // the model log keeps every write in order
            let (after, before) = (a.writes(), b.writes());
            assert!(after.len() > 100, "{stored:?}: {} writes", after.len());
            assert!(
                after == before,
                "{stored:?} unsettled {unsettled} ready {ready_after}: write sequences differ"
            );
        }
    }
}

#[test]
fn choice_reports_the_scan_trace_only_after_a_scan_ran() {
    let mut c = Choice::new();
    assert_eq!((c.state(), c.trace(), c.log_count()), (None, None, 0));
    // lanes that never flip: the check's budget and settle results come back field by field
    establish(&mut c, &mut eye(0, u32::MAX), Stored::Match(12));
    let unproven = c.trace().unwrap();
    assert_eq!(
        (unproven.0.attempts, unproven.0.no_ready, c.check_result()),
        (1, false, Some(Check::Unproven))
    );
    assert!(unproven.0.settle_records <= phase::SETTLE_RECORDS);
    // a new configuration drops the choice, not the report of the last scan
    c.forget();
    assert_eq!((c.state(), c.trace()), (None, Some(unproven)));
}

#[test]
fn choice_wraps_a_stored_phase_beyond_the_period() {
    let mut c = Choice::new();
    let (p, _, _) = establish(&mut c, &mut eye(0, 0), Stored::Match(phase::PERIOD + 12));
    assert_eq!((p, c.state()), (12, Some((12, phase::How::Stored))));
}

/// A paused choice stops before the scan, after the check of a stored phase; the next one scans
/// without a second check and keeps the check's result. A stored phase that passes never pauses.
#[test]
fn choice_pauses_once_before_a_scan_it_needs() {
    needs_phase_stepper!();
    let cal = cal();
    let run = |c: &mut Choice, stored| {
        let host = Host::default();
        let mut env = ScanEnv { cal: &cal, setup: &Setup::default(), host: &host };
        c.establish(&mut eye(0, 0), &mut test_claim(Scan), &mut env, stored)
    };
    for (stored, checked) in [(Stored::NoneStored, None), (Stored::Match(0), Some(Check::Glitch))] {
        let mut c = Choice::new();
        c.pause_before_scan();
        assert_eq!((run(&mut c, stored), c.state(), c.check_result()), (None, None, checked));
        assert_eq!((run(&mut c, stored), c.check_result()), (Some(15), checked));
        assert_eq!(c.take_scanned(), Some(15));
    }
    let mut c = Choice::new();
    c.pause_before_scan();
    assert_eq!((run(&mut c, Stored::Match(12)), c.take_scanned()), (Some(12), None));
    c.forget();
    assert_eq!(
        run(&mut c, Stored::NoneStored),
        Some(15),
        "the pause was for the first choice only"
    );
}

/// A forced scan (Self-cal, PHASE SCAN) pauses too and stays forced: the stored phase is not
/// checked in its place, before or after the pause.
#[test]
fn choice_pauses_before_a_forced_scan_and_keeps_it_forced() {
    needs_phase_stepper!();
    let cal = cal();
    let host = Host::default();
    let mut c = Choice::new();
    let run = |c: &mut Choice| {
        let mut env = ScanEnv { cal: &cal, setup: &Setup::default(), host: &host };
        c.establish(&mut eye(0, 0), &mut test_claim(Scan), &mut env, Stored::Match(12))
    };
    c.rescan();
    c.pause_before_scan();
    assert_eq!((run(&mut c), c.state(), c.check_result()), (None, None, None));
    assert_eq!((run(&mut c), c.check_result()), (Some(15), None));
    assert_eq!(c.take_scanned(), Some(15), "scanned, not the stored 12");
}

/// The unit eye behind the identity rows of the product image, for a whole start.
struct Scope(Eye);
impl crate::Bus for Scope {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.0.write_raw(reg, value);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        use crate::regs::{self, addr};
        match reg {
            addr::FPGA_READY => 1,
            addr::IMAGE_ID => regs::IMAGE_ID_V3,
            addr::MAP_REV => regs::MAP_REV_V3,
            addr::BUILD => 0x0241,
            addr::IMAGE_KIND => regs::image_kind::PRODUCT_WORD,
            _ => self.0.read_raw(reg),
        }
    }
}

/// The port of a start whose settings hold `stored`.
struct Settings {
    stored: Stored,
    host: Host,
    readout: scope_core::readout::ReadOut,
}
impl Settings {
    fn holding(stored: Stored) -> Settings {
        let readout = scope_core::readout::ReadOut::new();
        Settings { stored, host: Host::default(), readout }
    }
}
impl StartPort for Settings {
    fn cal(&self, _bw_limit: [bool; 2]) -> Option<Cal> {
        Some(cal())
    }
    fn stored(&self, _key: PhaseKey) -> Stored {
        self.stored
    }
    fn readout(&self) -> &scope_core::readout::ReadOut {
        &self.readout
    }
    fn host(&self) -> &dyn phase::ScanHost {
        &self.host
    }
    fn adc_down(&self) -> Option<crate::adc_side::BoardAdcDown> {
        None
    }
}

/// A start that scans hands out one record for the settings: the phase with the configuration it
/// was scanned on.
#[test]
fn a_clean_scan_of_a_start_is_taken_once_with_its_configuration() {
    needs_phase_stepper!();
    let port = Settings::holding(Stored::NoneStored);
    let (mut a, mut bus) = (Acquire::new(), Scope(eye(0, 0)));
    assert!(matches!(a.start(&mut bus, &port, &Setup::default()), Outcome::Started));
    let key = PhaseKey {
        image: crate::regs::IMAGE_ID_V3,
        build: 0x0241,
        kind: crate::regs::image_kind::PRODUCT_WORD,
    };
    assert_eq!(a.loaded_key(), Some(key));
    assert_eq!((a.take_scan(), a.take_scan()), (Some(CapPhase { key, phase: 15 }), None));
}

/// A start with the pause set whose stored phase passes its check starts at once.
#[test]
fn a_stored_phase_that_passes_its_check_starts_without_the_pause() {
    needs_phase_stepper!();
    let port = Settings::holding(Stored::Match(12));
    let (mut a, mut bus) = (Acquire::new(), Scope(eye(0, 0)));
    a.pause_before_scan();
    assert!(matches!(a.start(&mut bus, &port, &Setup::default()), Outcome::Started));
    assert_eq!(a.phase().state(), Some((12, phase::How::Stored)));
}

/// A paused start leaves no acquisition of its own running: without a stored phase it wrote
/// nothing, the acquisition of a check that glitched is stopped. The next start scans at once: the
/// settings then hold a phase that would pass, and it is not checked.
#[test]
fn a_paused_start_leaves_nothing_running_and_the_next_one_scans() {
    needs_phase_stepper!();
    use crate::regs::addr::{RUN, STOP_REQ};
    for (stored, last_run_stop) in
        [(Stored::Match(0), [Some(0), Some(1)]), (Stored::NoneStored, [None, None])]
    {
        let mut port = Settings::holding(stored);
        let (mut a, mut bus) = (Acquire::new(), Scope(eye(0, 0)));
        a.pause_before_scan();
        assert!(matches!(a.start(&mut bus, &port, &Setup::default()), Outcome::ScanDue));
        let writes = bus.0.writes();
        let last = |reg| writes.iter().rfind(|w| w.0 == reg).map(|w| w.1);
        assert_eq!([RUN, STOP_REQ].map(last), last_run_stop, "{stored:?}");
        assert_eq!(writes.is_empty(), stored == Stored::NoneStored, "{stored:?}");
        assert_eq!(a.phase().state(), None);
        port.stored = Stored::Match(12);
        assert!(matches!(a.start(&mut bus, &port, &Setup::default()), Outcome::Started));
        assert_eq!(a.phase().state(), Some((15, phase::How::Scan)), "{stored:?}");
    }
}
