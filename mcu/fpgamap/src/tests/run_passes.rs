//! Host tests of fpgamap: run loop passes: roll display, a whole run, the wait for a record.
use super::*;
use scope_core::timebase::Tb;

/// Roll display loop = take / pops / release per pass with the fw's own step writes
/// (take::write_step); 5 passes (measure on) write CMD_TAKE and CMD_RELEASE once each per pass (one
/// record per run), CMD_REWINDOW for every further FIFO read, and never CMD_ARM (ARM only in start
/// / resume).
#[test]
fn roll_display_passes_never_arm() {
    use crate::take;
    use scope_core::setup::{Setup, display_window};
    use scope_core::take::{Config, Plan, Step};
    let roll = Setup { tb: scope_core::acq::ROLL_FROM_TB, ..Setup::default() };
    let acq = roll.acq();
    assert!(roll.roll());
    let mut bus = Rec::default();
    let mut takes = 0;
    for _ in 0..5 {
        let cfg = Config {
            display: display_window(&roll, &scope_core::record_view::RecordView::RUNNING),
            depth: acq.depth.samples(),
            ch_on: acq.ch_on,
            measure: true,
            measure_math: false,
            fft: None,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: None,
        };
        let mut p = Plan::new(cfg).unwrap();
        for _ in 0..10_000 {
            let s = p.current();
            if s == Step::Done {
                break;
            }
            takes += u32::from(matches!(s, Step::Take { .. }));
            take::write_step(
                s,
                &mut bus,
                roll.place(&crate::tests::started(&roll)),
                &mut scope_core::readout::test_claim(scope_core::readout::Holder::Console),
            );
            p.done();
        }
        assert_eq!(p.current(), Step::Done);
    }
    let count = |r: u8| bus.writes().iter().filter(|w| w.0 == r).count() as u32;
    assert!(takes > 5, "measure on: more than one FIFO read per pass");
    assert_eq!(
        (
            count(crate::regs::addr::CMD_ARM),
            count(crate::regs::addr::CMD_TAKE),
            count(crate::regs::addr::CMD_RELEASE),
            count(crate::regs::addr::CMD_REWINDOW)
        ),
        (0, 5, 5, takes - 5)
    );
}

///  (unit NORMAL, one Force -> 'READY timeout', no measure): one take run (measure on, CH2
/// only, 4K) with exactly one record finishing after its first step (the Force while the display
/// take waits) reaches Done with one CMD_TAKE and one CMD_RELEASE. The old plan (a CMD_TAKE +
/// CMD_RELEASE per read) waited at the measure take's READY for a second record.
#[test]
fn one_record_feeds_the_whole_run() {
    // Points: the display window and the measurement's 4000. DUAL: the ZIP window of 600 points, a
    // FIFO word per point.
    // 5 ns/div is SINGLE, two points in a word: the 30 points of the INTERP source,
    // `screen_read_interp_takes_the_source`. The HDS2202 has it as DUAL at 125 MSa/s: 23 points, a
    // word per point.
    whole_run(scope_core::setup::Setup::default().tb, false, 600 + 4000);
    if is_hds2202() {
        whole_run(Tb::Ns5, false, 23 + 4000);
    } else {
        whole_run(Tb::Ns5, true, (30 + 4000) / 2);
    }
}

fn whole_run(tb: Tb, single: bool, words: u32) {
    use crate::take;
    use scope_core::setup::{Setup, display_window};
    use scope_core::take::{Config, Plan, Step};
    let mut s = Setup { tb, depth: scope_core::acq::Depth::K4, ..Setup::default() };
    s.ch[0].on = false;
    s.ch[1].on = true;
    let a = s.acq();
    assert!(!s.roll() && a.ch_on == [false, true], "{a:?}");
    let cfg = Config {
        display: display_window(&s, &scope_core::record_view::RecordView::RUNNING),
        depth: a.depth.samples(),
        ch_on: a.ch_on,
        measure: true,
        fft: None,
        measure_math: false,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    };
    let mut p = Plan::new(cfg).unwrap();
    // the FPGA host take in run mode: CMD_TAKE gets READY only once a record finishes after it
    let mut f = RegFile::with(Take::running());
    let (mut steps, mut polls, mut reads) = (0, 0, 0);
    let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::Console);
    while p.current() != Step::Done && steps < 10_000 {
        match p.current() {
            Step::WaitReady => {
                if !window::ready(&mut f, &claim) {
                    polls += 1;
                    assert!(
                        polls < 1000,
                        "read {reads}: READY never came (CMD_TAKE x {})",
                        f.writes_to(crate::regs::addr::CMD_TAKE)
                    );
                    continue;
                }
            }
            Step::Pop { count, .. } => {
                window::pop_points(
                    &mut f,
                    s.place(&crate::tests::started(&s)).single(),
                    count,
                    |_| (),
                );
            }
            st @ Step::Take { .. } => {
                take::write_step(st, &mut f, s.place(&crate::tests::started(&s)), &mut claim);
                reads += 1;
            }
            st => take::write_step(st, &mut f, s.place(&crate::tests::started(&s)), &mut claim),
        }
        if steps == 0 {
            // the one Force: its record finishes while the first take waits
            f.finish(step_record(&a));
        }
        steps += 1;
        p.done();
    }
    assert_eq!(p.current(), Step::Done);
    let count = |r: u8| f.writes_to(r);
    assert!(reads >= 2, "display + measure reads");
    assert_eq!((s.place(&crate::tests::started(&s)).single(), f.pops), (single, words));
    assert_eq!(
        (
            count(crate::regs::addr::CMD_TAKE),
            count(crate::regs::addr::CMD_RELEASE),
            count(crate::regs::addr::CMD_REWINDOW),
            count(crate::regs::addr::CMD_ARM)
        ),
        (1, 1, reads - 1, 0)
    );
    assert!(!f.host.owned());
}

///  (b27_trig log: NORMAL idle, 'failed' +1 every 3 s, last 'READY timeout'): with no record (no
/// trigger event) the run's CMD_TAKE never gets READY; in Normal that deadline is 'waiting', in
/// Auto / Single a failure; a deadline at a re-window's READY (a claimed record) is a failure in
/// every sweep.
#[test]
fn normal_wait_without_trigger_is_waiting() {
    use crate::take;
    use scope_core::setup::{Setup, display_window};
    use scope_core::take::{Config, Plan, Step};
    let mut s =
        Setup { depth: scope_core::acq::Depth::K4, sweep: Sweep::Normal, ..Setup::default() };
    s.ch[0].on = true;
    s.ch[1].on = true;
    let a = s.acq();
    let cfg = Config {
        display: display_window(&s, &scope_core::record_view::RecordView::RUNNING),
        depth: a.depth.samples(),
        ch_on: a.ch_on,
        measure: true,
        fft: None,
        measure_math: false,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    };
    // no record: the first WaitReady never gets READY (the fw deadline ends the run here)
    let mut p = Plan::new(cfg).unwrap();
    let mut f = RegFile::with(Take::running());
    assert!(!p.ready_timeout_waits(Sweep::Normal), "Take step");
    let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::Console);
    take::write_step(p.current(), &mut f, s.place(&crate::tests::started(&s)), &mut claim);
    p.done();
    assert_eq!(p.current(), Step::WaitReady);
    for _ in 0..100 {
        assert!(!window::ready(&mut f, &claim));
    }
    assert_eq!(
        [Sweep::Normal, Sweep::Auto, Sweep::Single].map(|w| p.ready_timeout_waits(w)),
        [true, false, false]
    );
    p.abort();
    assert!(!p.ready_timeout_waits(Sweep::Normal), "aborted: Release next");
    // every plan shape: 'waits' exactly at the WaitReady right after CMD_TAKE (test in take/);
    // later ones follow a re-window of the claimed record: a deadline there fails, Normal too
    use scope_core::take::{FftSize, FftTake};
    use scope_core::window::{Mode, Window};
    let interp = Window::new(Mode::Interp(10), 2000 - 8 - 1, 300);
    let mut plans = 0;
    for display in [cfg.display, interp] {
        for (depth, fft) in [
            (4096, None),
            (8192, Some(FftSize::K8)),
            (16384, Some(FftSize::K16)),
            (16384, Some(FftSize::K8)),
        ] {
            for (ch_on, measure, defer, busy, src2) in [
                ([true, true], true, false, false, true),
                ([false, true], true, true, false, true),
                ([true, false], false, true, true, false),
                ([true, true], true, false, true, false),
            ] {
                let fft = fft.map(|size| FftTake {
                    size,
                    source: scope_core::take::FftSource::channel(src2),
                });
                let c = Config {
                    display,
                    depth,
                    ch_on,
                    measure,
                    measure_math: false,
                    fft,
                    defer_compute: defer,
                    arena_busy: busy,
                    decode: None,
                    meas_age: None,
                };
                let Ok(mut p) = Plan::new(c) else { continue };
                plans += 1;
                let (mut prev, mut waits, mut steps) = (Step::Done, 0, 0);
                while p.current() != Step::Done && steps < 100_000 {
                    let first_wait = p.current() == Step::WaitReady
                        && matches!(prev, Step::Take { rewindow: false, .. });
                    assert_eq!(
                        p.ready_timeout_waits(Sweep::Normal),
                        first_wait,
                        "{c:?} step {steps} {:?}",
                        p.current()
                    );
                    assert!(
                        !p.ready_timeout_waits(Sweep::Auto)
                            && !p.ready_timeout_waits(Sweep::Single)
                    );
                    waits += u32::from(p.current() == Step::WaitReady);
                    (prev, steps) = (p.current(), steps + 1);
                    p.done();
                }
                assert_eq!(p.current(), Step::Done);
                assert!(waits >= 1, "{c:?}");
            }
        }
    }
    assert!(plans >= 20, "{plans}");
}
