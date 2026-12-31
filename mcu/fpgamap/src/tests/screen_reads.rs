//! Host tests of fpgamap: SCPI screen points and the screen wait over the step record.
use super::*;
use scope_core::timebase::Tb;

/// SCPI screen record: take, READY, n pops (one point each in a DUAL window), exactly `points`
/// codes, point k = sample k*n/points of the asked channel, released.
#[test]
fn screen_points_resample_the_record() {
    for (n, points) in [(1000, 600), (600, 600), (300, 600), (8, 600), (1, 3)] {
        let mut b = ramp(-100);
        let mut got = Vec::new();
        let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::Console);
        window::take(&mut b, &mut claim);
        assert!(window::ready(&mut b, &claim));
        let win = scope_core::window::Window::new(scope_core::window::Mode::Pass, 0, n as u16);
        window::screen_points_cut(
            &mut b,
            scope_core::channel::ChannelId::Ch2,
            false,
            &win,
            scope_core::window::Samples::whole(n as u32),
            window::ScreenCut { points, skip: 0, tail: 0, start: window::TraceStart::Nominal },
            |c| {
                got.push(c);
            },
        );
        assert_eq!(pops(&b), n, "{n}");
        assert_eq!(got.len(), points, "{n}");
        for (k, c) in got.iter().enumerate() {
            // CH2 = the high byte = the code of CH1 + 7
            assert_eq!(
                i64::from(*c),
                ((-100 + 7 + (k * n / points) as i64 + 128).rem_euclid(256)) - 128,
                "{n} {k}"
            );
        }
        window::release(&mut b, &mut claim);
        assert_eq!(b.ops().first(), Some(&('w', CMD_TAKE)));
        assert_eq!(b.ops().last(), Some(&('w', CMD_RELEASE)));
    }
    // CH1 = the low byte
    let mut b = ramp(0);
    let mut got = Vec::new();
    window::screen_points_cut(
        &mut b,
        scope_core::channel::ChannelId::Ch1,
        false,
        &scope_core::window::Window::new(scope_core::window::Mode::Pass, 0, 4),
        scope_core::window::Samples::whole(4),
        window::ScreenCut { points: 600, skip: 0, tail: 0, start: window::TraceStart::Nominal },
        |c| got.push(c),
    );
    assert_eq!(pops(&b), 4);
    assert_eq!(got[..150], [0i8; 150]);
    assert_eq!((got[150], got[599]), (1, 3));
    // READY comes on the 10th poll; release without pops
    let mut f = fifo(9, 1, 1);
    let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::Console);
    window::take(&mut f, &mut claim);
    assert_eq!((0..10).filter(|_| !window::ready(&mut f, &claim)).count(), 9);
    window::release(&mut f, &mut claim);
    assert_eq!(f.ops().last(), Some(&('w', CMD_RELEASE)));
}

/// A stopped scope with one `step_record` of `acq`.
fn step_fpga(acq: &scope_core::acq::Acq) -> RegFile<Take> {
    RegFile::with(Take::held(
        vec![step_record(acq)],
        regs::status::STOPPED | regs::status::DONE_ANY,
    ))
}

/// The screen read-out of channel `ch` of the step record of `setup`, as screen_wait::ScreenWait
/// does it: the 600 codes, the FPGA model after it.
fn screen_read(setup: &scope_core::setup::Setup, ch: usize) -> (Vec<i8>, RegFile<Take>) {
    let run = scope_core::record_view::RecordView::RUNNING;
    let mut f = step_fpga(&setup.acq());
    let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::Console);
    assert!(start::screen_take(&mut f, setup, &run, &mut claim));
    assert!(window::ready(&mut f, &claim));
    let part = start::screen_part(
        &mut f,
        setup,
        &run,
        &mut setup.place(&crate::tests::started(setup)),
        &mut claim,
    )
    .expect("the record has its trigger");
    let mut got = Vec::new();
    let count = start::screen_readout(
        &mut f,
        setup,
        &run,
        part,
        scope_core::channel::ChannelId::BOTH[ch],
        None,
        |c| got.push(c),
    );
    assert_eq!(count, scope_core::window::SCREEN_POINTS);
    window::release(&mut f, &mut claim);
    (got, f)
}

/// The SCPI read-out (`ScreenWait`) releases its take once, after the last pop; an abort before
/// READY releases it too, and an abort without a take writes nothing.
#[test]
fn screen_wait_releases_its_take_once() {
    let (setup, run) = (setup_5ns(true), scope_core::record_view::RecordView::RUNNING);
    let readout = scope_core::readout::ReadOut::new();
    let mut wait = crate::screen_wait::ScreenWait::new();
    let mut f = step_fpga(&setup.acq());
    wait.start(&mut f, Some(&setup), run, 0, scope_core::channel::ChannelId::Ch1, &readout);
    let codes = wait.poll(&mut f, Some(&setup), run, 1, None).flatten().map(<[i8]>::len);
    assert_eq!(codes, Some(scope_core::window::SCREEN_POINTS));
    assert_eq!((f.writes_to(CMD_RELEASE), f.ops().last()), (1, Some(&('w', CMD_RELEASE))));
    wait.reply_done();
    wait.start(&mut f, Some(&setup), run, 2, scope_core::channel::ChannelId::Ch1, &readout);
    wait.abort(&mut f);
    wait.abort(&mut f);
    assert_eq!((f.writes_to(CMD_TAKE), f.writes_to(CMD_RELEASE)), (2, 2));
}

fn setup_5ns(ch2: bool) -> scope_core::setup::Setup {
    let mut s = scope_core::setup::Setup {
        tb: Tb::Ns5,
        depth: scope_core::acq::Depth::K4,
        ..Default::default()
    };
    s.ch[0].on = true;
    s.ch[1].on = ch2;
    s
}

/// Unit check at 5 ns/div (INTERP): the screen read-out puts the trigger step at the centre: CH1
/// only (250 MSa/s, 40 points per sample) crossing in (280, 320], both (125 MSa/s, 80 points per
/// sample; the HDS2202 also with CH1 only) in (240, 320]. The old read-out took the INTERP window's
/// WIN_LEN raw samples (300 samples over 600 points: the step at point 16 / 8).
#[test]
fn screen_read_interp_step_at_the_centre() {
    let ch1_only = if is_hds2202() { (false, 240, 320) } else { (false, 280, 320) };
    for (ch2, lo, hi) in [ch1_only, (true, 240, 320)] {
        let (codes, _) = screen_read(&setup_5ns(ch2), 0);
        assert_eq!(codes.len(), 600);
        let x = rising(&codes);
        assert!(lo < x && x <= hi, "ch2 {ch2}: crossing at point {x}");
        assert!(codes[x..].iter().all(|&c| c > 0), "ch2 {ch2}: one rising edge only");
    }
    // CH2 of the same words: the opposite step
    let [ch1, ch2] = [0, 1].map(|ch| screen_read(&setup_5ns(true), ch).0);
    assert!(
        ch2.iter().position(|&c| c < 0).is_some_and(|x| x.abs_diff(rising(&ch1)) <= 1),
        "{ch2:?}"
    );
}

/// Unit check: the INTERP read-out takes the PASS source of its window: 3 samples of the
/// interpolation filter and trig_align::SPARE (4) before the window's first sample. The screen is
/// 60 ns: CH1 only 15 samples of 4 ns, both 7.5 of 8 ns; with the 7 filter samples and 2 SPARE that
/// is 30 samples = 15 words (SINGLE) and 23 words (DUAL; the HDS2202 also with CH1 only). Three
/// window rows, the take, the pops, the release: nothing is written back.
#[test]
fn screen_read_interp_takes_the_source() {
    for ch2 in [false, true] {
        let ns8 = ch2 || is_hds2202();
        let words = if ns8 { 23u16 } else { 15 };
        let s = setup_5ns(ch2);
        let display =
            scope_core::setup::display_window(&s, &scope_core::record_view::RecordView::RUNNING);
        assert!(display.interp_source().is_some(), "5 ns/div is INTERP");
        let (_, f) = screen_read(&s, 0);
        assert_eq!(f.pops, u32::from(words), "ch2 {ch2}");
        // the trigger is in the middle of the screen: half of 15 (7.5) samples before it is the
        // window's first
        let first = (display.first() - s.acq().derive().trig_sample) as i16;
        assert!(
            if ns8 { (-4..=-3).contains(&first) } else { (-8..=-7).contains(&first) },
            "ch2 {ch2}: {first}"
        );
        assert_eq!(
            f.writes(),
            [
                (ZIP_M1, 0),
                (WIN_OFFSET, (first - 3 - 4) as u16),
                (WIN_WORDS, words),
                (CMD_TAKE, 1),
                (CMD_RELEASE, 1)
            ]
        );
        // ZIP: the display window itself
        let z = scope_core::setup::Setup { tb: Tb::Us500, ..s };
        let (_, f) = screen_read(&z, 0);
        let writes: Vec<u8> = f.writes().iter().map(|w| w.0).collect();
        assert_eq!(writes, [ZIP_M1, WIN_OFFSET, WIN_WORDS, CMD_TAKE, CMD_RELEASE]);
    }
}

/// Unit check: for every acquisition (timebase x depth x channels) at h-pos 0 the step at the
/// trigger sample crosses within one sample (in points, at least 2) of screen point 300.
#[test]
fn screen_read_step_at_the_centre_everywhere() {
    for tb in Tb::ALL {
        for depth in scope_core::acq::Depth::ALL {
            for ch_on in [[true, true], [true, false], [false, true]] {
                let a = scope_core::acq::Acq {
                    tb,
                    depth,
                    ch_on,
                    mode: scope_core::acq::AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                let display = scope_core::window::Window::of(&a);
                let at = scope_core::window::Place::of(&a, false);
                let mut f = step_fpga(&a);
                let mut claim =
                    scope_core::readout::test_claim(scope_core::readout::Holder::Console);
                assert!(window::screen_take(
                    &mut f,
                    &scope_core::window::take_window(&display),
                    at,
                    false,
                    &scope_core::record_view::RecordView::STOPPED,
                    &mut claim
                ));
                assert!(window::ready(&mut f, &claim));
                let mut codes = Vec::new();
                window::screen_points_cut(
                    &mut f,
                    scope_core::channel::ChannelId::Ch1,
                    at.single(),
                    &display,
                    scope_core::window::Samples::whole(depth.samples()),
                    window::ScreenCut {
                        points: scope_core::window::SCREEN_POINTS,
                        skip: 0,
                        tail: 0,
                        start: window::TraceStart::Nominal,
                    },
                    |c| codes.push(c),
                );
                let tol = (600.0 / display.span_samples()).max(2.0);
                let x = rising(&codes) as f64;
                assert!(
                    (x - 300.0).abs() <= tol,
                    "{a:?} {display:?}: crossing at {x}, tolerance {tol}"
                );
            }
        }
    }
}

/// screen_wait::ScreenWait over the step record: the take claims the Screen buffer; no READY =
/// still waiting; READY = the codes of `screen_read` (claim held until `reply_done`), then NoRecord
/// at once; the deadline, a new record generation or no shown acquisition end with NoRecord
/// (released, CMD_RELEASE); no setup or a busy arbiter = no take.
#[test]
fn screen_wait_ready_deadline_same_record() {
    let setup = setup_5ns(false);
    let (want, _) = screen_read(&setup, 0);
    let deadline = setup.acq().ready_deadline_ms();
    let run = scope_core::record_view::RecordView::RUNNING;
    let ro = scope_core::readout::ReadOut::new();
    let fpga = || RegFile::with(Take::running());
    let mut f = fpga();
    let mut w = crate::screen_wait::ScreenWait::new();
    w.start(&mut f, Some(&setup), run, 1000, scope_core::channel::ChannelId::Ch1, &ro);
    assert!(ro.is_held(scope_core::readout::Holder::Screen));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1001, None), None);
    f.finish(step_record(&setup.acq()));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1002, None), Some(Some(&want[..])));
    assert!(ro.is_held(scope_core::readout::Holder::Screen));
    w.reply_done();
    assert!(!ro.is_held(scope_core::readout::Holder::Screen));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1003, None), Some(None));
    // the deadline, a new record generation, no shown acquisition: NoRecord, released
    let regen = scope_core::record_view::RecordView { gen: 1, ..run };
    for (now, rec, at) in
        [(Some(&setup), run, deadline - 1), (Some(&setup), regen, 0), (None, run, 0)]
    {
        let mut f = fpga();
        w.start(&mut f, Some(&setup), run, 0, scope_core::channel::ChannelId::Ch1, &ro);
        if at > 0 {
            assert_eq!(w.poll(&mut f, now, rec, at, None), None);
        }
        assert_eq!(w.poll(&mut f, now, rec, at + 1, None), Some(None));
        assert!(!ro.is_held(scope_core::readout::Holder::Screen));
        assert_eq!(f.writes_to(CMD_RELEASE), 1);
    }
    // no setup, or the buffer held by another reader: nothing taken, NoRecord at once
    let mut f = fpga();
    let csv = ro.claim(scope_core::readout::Holder::Csv).expect("the arbiter is free");
    w.start(&mut f, Some(&setup), run, 0, scope_core::channel::ChannelId::Ch1, &ro);
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1, None), Some(None));
    drop(csv);
    w.start(&mut f, None, run, 0, scope_core::channel::ChannelId::Ch1, &ro);
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1, None), Some(None));
    assert_eq!(f.writes_to(CMD_TAKE), 0);
    assert!(!ro.is_held(scope_core::readout::Holder::Screen));
}

/// The screenshot part of the compositor (`fpga/scope` module `compose`, `_screenshot`): a strobe
/// while a request is open is ignored; the open request gets ready after `busy` more reads of the
/// ready row, and the words are those of the accepted start pixel.
struct SlowGlass {
    busy: u32,
    start: u16,
}

impl fpga_model::Behaviour for SlowGlass {
    fn write(&mut self, reg: u8, _: u16, written: &fpga_model::Written) {
        if reg == regs::addr::SHOT_STROBE && self.busy == 0 {
            self.start = written.or(regs::addr::SHOT_ADDR_LO, 0);
            self.busy = 3;
        }
    }
    fn read(&mut self, reg: u8, _: &fpga_model::Written) -> Option<u16> {
        match reg {
            regs::addr::SHOT_READY => {
                self.busy = self.busy.saturating_sub(1);
                Some(u16::from(self.busy == 0))
            }
            regs::addr::SHOT_FIFO => Some(self.start),
            _ => None,
        }
    }
}

/// After a window that timed out its request is still open: the next window waits for it to end and
/// then reads its own pixels, not those of the old request.
#[test]
fn a_window_after_a_timeout_reads_its_own_pixels() {
    use crate::glass::readback::{READY_TIMEOUT_US, Waiter, Window, read_window};
    struct NoWait;
    impl Waiter for NoWait {
        fn wait_us(&mut self, _: u32) {}
        fn kick(&mut self) {}
    }
    let mut bus = RegFile::with(SlowGlass { busy: 0, start: 0 });
    let mut words = Vec::new();
    let mut read = |bus: &mut RegFile<SlowGlass>, start| {
        words.clear();
        let end = read_window(bus, start, &mut NoWait, |_, _, w| {
            words.push(w);
            true
        });
        (end, words.first().copied())
    };
    assert_eq!(read(&mut bus, 1920), (Window::Read, Some(1920)));
    bus.rows.busy = 2 * READY_TIMEOUT_US;
    assert_eq!(read(&mut bus, 3840), (Window::Timeout, None));
    bus.rows.busy = 100;
    assert_eq!(read(&mut bus, 5760), (Window::Read, Some(5760)));
}
