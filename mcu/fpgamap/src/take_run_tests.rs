//! Host tests of the take-run step machine on a FIFO model (Bus + Burst): one full run (display
//! spans, measure, 8K FFT) equals the direct results (spans::display_lanes on the record,
//! meas_stream Levels / Timing over the whole measure record in one call, fft_mcu::Run loaded with
//! the whole FFT read), and a failed burst ends the run. Every test has its own arena, TakeRunBufs
//! and read-out arbiter (no shared state, no lock).

use super::*;
use scope_core::acq::Depth;
use scope_core::fft_mcu::Spectrum;
use scope_core::spans::EMPTY;
use scope_core::take::FFT_COMPUTE_STEPS;
use scope_core::timebase::Tb;
use std::boxed::Box;
use std::vec::Vec;

impl RunFft<'_> {
    /// The result as `Run::spectrum` of a direct run has it.
    fn spectrum(&self) -> Spectrum {
        let LatestFft { peak_bin, peak_code, .. } = self.summary;
        Spectrum { cols: *self.cols, peak_bin, peak_code }
    }
}

#[path = "take_run/poll_log_tests.rs"]
mod poll_log;

#[path = "take_run/math_filter_tests.rs"]
mod math_filter;

#[path = "take_run/peak_math_tests.rs"]
mod peak_math;

#[path = "take_run/rail_tests.rs"]
mod rail;

#[path = "take_run/short_record_fft_tests.rs"]
mod short_record_fft;

/// The samples of a channel: a sine of period 97, +-60 codes, plus a deterministic +-5 jitter, so
/// that neighbours and channels differ.
fn record(lane: usize) -> Vec<i8> {
    let code = |k: usize| -> i8 {
        let ph = 2.0 * core::f64::consts::PI * k as f64 / 97.0 + lane as f64;
        ((60.0 * libm::sin(ph)) as i32 + ((k * 7919 + lane * 13) % 11) as i32 - 5) as i8
    };
    (0..65536).map(code).collect()
}

/// The bus of a stopped scope: the model of the read-out (fpga_model::Take) holds one record.
type Model = fpga_model::RegFile<fpga_model::Take>;

/// Ring position of the first sample of a record.
const START: usize = 1000;

/// A whole DUAL record of the setup `s`: sample k of the record = `ch[..][k]`, the trigger at its
/// place. A roll record has no trigger and is the one in flight.
fn take_of(s: &Setup, ch: [&[i8]; 2]) -> fpga_model::Take {
    let acq = s.acq();
    let (n, regs) = (acq.depth.samples() as usize, acq.derive().regs);
    assert!(!regs.single() && !acq.derive().peak_active(), "a DUAL record");
    let roll = acq.roll(s.sweep, s.xy);
    let trigger = (!roll).then_some((acq.derive().trig_sample as usize, 0));
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        regs.ring_log2(),
        START,
        [&ch[0][..n], &ch[1][..n]],
        trigger,
    );
    let mut take = fpga_model::Take::held(
        vec![record.clone()],
        regs::status::STOPPED | regs::status::DONE_ANY,
    );
    take.live = roll.then_some(record);
    take
}

fn model_of(s: &Setup, ch: [&[i8]; 2]) -> Model {
    let take = take_of(s, ch);
    let (live, roll) = (take.live.clone(), s.acq().roll(s.sweep, s.xy));
    let mut m = fpga_model::RegFile::with(take);
    regs::Bus::set(&mut m, crate::regs::ROLL, u16::from(roll));
    if roll {
        // ROLL acts at a record start, which drops the record in flight: the filling record comes
        // after the arm
        regs::Bus::strobe(&mut m, crate::regs::CMD_ARM);
        m.live = live;
    }
    m
}

fn model(s: &Setup) -> Model {
    model_of(s, [&record(0), &record(1)])
}

/// The first `n` samples of a channel of the model's record as pops of one lane (the code in the
/// low byte), read from the ring's bytes.
fn lane_pops(m: &Model, ch: usize, n: usize) -> Vec<u16> {
    let bytes = &m.records[0].bytes;
    (0..n).map(|k| u16::from(bytes[(2 * (START + k) + ch) % bytes.len()])).collect()
}

/// A model whose first burst fails.
fn failing_model(s: &Setup) -> Model {
    let mut m = model(s);
    m.fail_after = Some(0);
    m
}

/// The bus with the window `win` of the record taken and ready, and the written part.
fn taken(mut m: Model, s: &Setup, win: &Window) -> (Model, scope_core::setup::Partial) {
    let (acq, roll) = (s.acq(), s.acq().roll(s.sweep, s.xy));
    crate::window::write(
        &mut m,
        &scope_core::window::take_window(win),
        s.place(&crate::tests::started(s)),
    );
    regs::Bus::strobe(&mut m, crate::regs::CMD_TAKE);
    assert!(crate::window::ready(&mut m, &scope_core::readout::test_claim(Holder::TakeRun)));
    let part = crate::take::read_part(&mut m, &acq, roll);
    (m, part)
}

/// Both lanes of the display window of `s`, read directly (spans::display_lanes; its columns:
/// tests/display_reads.rs).
fn direct_lanes(m: Model, s: &Setup) -> [[Span; SPAN_COLS]; 2] {
    let win = scope_core::setup::display_window(s, &REC);
    let (mut m, part) = taken(m, s, &win);
    let (mut out, r) = ([[EMPTY; SPAN_COLS]; 2], Render::default());
    let count = scope_core::window::take_pops(&win);
    crate::spans::display_lanes(
        &mut m,
        &crate::spans::DisplayRead { win: &win, acq: &s.acq(), part },
        false,
        count,
        crate::spans::ChannelLanes { on: [true; 2], out: &mut out, y: r.y },
        &mut Default::default(),
        None,
    );
    out
}

/// The model has no cycle counter: the measure split counters read 0.
fn no_cycles() -> u32 {
    0
}

fn setup() -> Setup {
    let s = Setup { depth: Depth::S8K, ..Setup::default() };
    let acq = s.acq();
    // a whole record: no written part to read
    assert!(!acq.roll(s.sweep, s.xy) && !acq.derive().deep());
    s
}

const REC: RecordView = RecordView { stopped: true, gen: 7, ..RecordView::RUNNING };
/// The record of a running acquisition: every run measures a new one.
const LIVE: RecordView = RecordView { stopped: false, ..REC };
const FFT8K: FftTake = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };

fn arena() -> &'static mut Arena {
    Box::leak(Box::new([[0; 2]; ARENA_POINTS]))
}

/// A fresh TakeRunBufs that lives for the test.
fn bufs() -> &'static mut TakeRunBufs {
    Box::leak(Box::new(TakeRunBufs::new()))
}

/// The sizes behind the TakeRunBufs note (the fw's TakeRunner is a main-loop local, its buffers are
/// not).
#[test]
fn take_run_sizes() {
    let (sh, bu) = (core::mem::size_of::<TakeRunner>(), core::mem::size_of::<TakeRunBufs>());
    assert!(bu > 4096 && sh < bu, "TakeRunner {sh} B, TakeRunBufs {bu} B");
}

/// `TakeRunBufs::init` (the fw's in-place boot write into its .bss static) gives the values of
/// `new()`, from a 0xAA-filled slot (stale .bss). The exhaustive destructuring stops compiling when
/// a field is added, so `init` cannot silently miss one (item 7 (b)); `hold` is Hold::new() by
/// construction (no Debug / PartialEq), FrameUpload's own fields: spans.rs `init_matches_new`.
#[test]
fn bufs_init_matches_new() {
    let mut slot: Box<core::mem::MaybeUninit<TakeRunBufs>> =
        Box::new(core::mem::MaybeUninit::uninit());
    // SAFETY: a byte fill of the slot's own memory; init then writes every field.
    unsafe {
        slot.as_mut_ptr().cast::<u8>().write_bytes(0xAA, core::mem::size_of::<TakeRunBufs>());
    }
    let b = Box::new(TakeRunBufs::new());
    let TakeRunBufs { frame, meas, view_trace, fft_lines, peaks, latest_fft, view_key, hold: _ } =
        TakeRunBufs::init(&mut slot);
    assert!(latest_fft.is_none() && b.latest_fft.is_none());
    assert_eq!((*view_key, b.view_key), (ViewKey(0), ViewKey(0)));
    assert!(meas.iter().all(|m| matches!(m, MeasState::Idle)));
    assert!(view_trace.iter().all(|t| !t.is_valid() && t.peak().is_none()));
    assert_eq!(*fft_lines, fft_mcu::Lines::EMPTY);
    assert!(*peaks == ShownPeaks::EMPTY);
    assert!(frame.cur() == b.frame.cur() && frame.shown() == b.frame.shown());
}

/// The SHADOW? compare extents live in the arena after the REF words. Arena free: compare_bufs
/// lends both (disjoint: a REF word write leaves the extents), SHADOWC? (`seen`) answers them for
/// that generation only. Arena owned (a run with an FFT take): neither is lent, `seen` answers None
/// ('-'); `start` drops a kept compare.
#[test]
#[cfg(feature = "debug-cmds")]
fn compare_extents_in_arena() {
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m = model(&s);
    // free arena (no run yet): both lent; the extents are that generation's
    let mark = Span { top: 9, bottom: -9 };
    {
        let (words, seen) = sh.compare_bufs(7).arena.expect("free arena lends both");
        *seen = [[mark; SPAN_COLS]; 2];
        *words = [[0xFFFF; scope_core::refwave::COLS]; scope_core::refwave::SLOTS];
    }
    assert_eq!(sh.seen(7), Some(&[[mark; SPAN_COLS]; 2]), "REF words leave the extents");
    assert_eq!(sh.seen(8), None, "another generation");
    // the REF words alone (ref_arena) leave them too
    *sh.ref_arena().unwrap() = [[0x1234; scope_core::refwave::COLS]; scope_core::refwave::SLOTS];
    assert_eq!(sh.seen(7), Some(&[[mark; SPAN_COLS]; 2]));
    // owned arena: a run with an FFT take (Owner::Run); start drops the compare
    let carries = sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads {
            fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
            ..Default::default()
        },
        0,
        Holder::TakeRun,
    );
    assert_eq!(carries, Ok(true));
    assert!(sh.active());
    assert_eq!(sh.seen(7), None, "start drops the compare");
    {
        assert_eq!(sh.compare_bufs(7).arena.err(), Some("shadow run"));
    }
    assert_eq!(sh.seen(7), None, "owned arena: '-'");
    // the run fills the arena; once it is free again a new compare lends the extents afresh
    run(&mut sh, &mut m, &s);
    assert_eq!(sh.seen(7), None);
    assert!(sh.compare_bufs(7).arena.is_ok());
    assert!(sh.seen(7).is_some());
}

/// Runs the started plan to its end (main.rs order: a pending deferred compute step, else the plan
/// step).
fn run(sh: &mut TakeRunner, m: &mut Model, s: &Setup) -> usize {
    let mut passes = 0;
    while sh.active() {
        if sh.compute_pending() {
            sh.compute_step(Some(s));
        } else {
            sh.poll(m, Some(s), 0, REC, &mut ());
        }
        passes += 1;
        assert!(passes < 100_000, "run does not end");
    }
    passes
}

#[test]
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn full_run_equals_direct() {
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m = model(&s);
    let carries = sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads {
            fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
            ..Default::default()
        },
        0,
        scope_core::readout::Holder::TakeRun,
    );
    assert_eq!(carries, Ok(true));
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
    // measure and FFT popped by bursts, the display by register reads
    assert!(
        m.burst_pops >= FftSize::K8.n() as usize && (m.pops as usize - m.burst_pops) > 0,
        "{} {}",
        m.burst_pops,
        (m.pops as usize - m.burst_pops)
    );

    // spans: the same window read directly
    let acq = s.acq();
    let direct = direct_lanes(model(&s), &s);
    for ch in 0..2 {
        assert!(direct[ch].iter().any(|sp| !sp.is_empty()), "lane {ch}: empty direct spans");
        assert_eq!(sh.spans()[ch], direct[ch], "spans lane {ch}");
    }

    // The 8K run measured the due lane 0 only; the next run (same ms, lane 0 now fresh) measures
    // lane 1 and carries lane 0's values: both lanes' results stand
    assert!(
        sh.meas(0).levels.is_some() && sh.meas(1).levels.is_none() && sh.meas(1).timing.is_none()
    );
    let mut m = model(&s);
    assert_eq!(
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads {
                fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
                ..Default::default()
            },
            0,
            scope_core::readout::Holder::TakeRun
        ),
        Ok(true)
    );
    run(&mut sh, &mut m, &s);

    // measure: Levels over the lane's measure record, Timing over its codes, each in one call the
    // whole record is measured (below the histogram's 65535), whatever the plan counts: Levels and
    // Timing over this many pops of the model must equal the run's
    let n = acq.depth.samples() as usize;
    for ch in 0..2 {
        let pops = &lane_pops(&m, ch, n)[..];
        let mut lv = LevelHistogram::default();
        lv.add(pops);
        let levels = lv.finish();
        let pairs = acq.derive().peak_active();
        let mut t = Timing::of(levels.as_ref().unwrap(), pairs).unwrap();
        let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
        t.add(&codes[..]);
        let got = sh.meas(ch);
        assert_eq!(got.levels, levels, "levels lane {ch}");
        assert_eq!(got.timing, Some(t.finish()), "timing lane {ch}");
        assert!(got.timing.unwrap().period().is_some(), "lane {ch}: no period in the test signal");
    }

    // 8K FFT: one read of 8192 pops of CH1 loaded at once, then every compute step
    let mut direct = fft_mcu::Run::view(FftSize::K8, fft::Window::Hann, fft_mcu::Fold::default());
    let a = arena();
    direct.load(0, 0, &lane_pops(&m, 0, FftSize::K8.n() as usize), a);
    for step in ComputeStep::ALL {
        direct.compute(0, step, a, &mut { fft_mcu::Lines::EMPTY });
    }
    {
        let f = sh.fft();
        let f = f.expect("no FFT result");
        assert_eq!((f.summary.gen, f.summary.kept, f.summary.take), (7, false, FFT8K));
        assert_eq!(f.spectrum(), direct.spectrum(), "8K spectrum");
    }
}

/// `SHADOWF?` without a page answers from the newest finished FFT run while the next loop run is
/// Running (the run-bound FFT result / pages are gone then); a changed record or setup, and a
/// finished run without an FFT take, end it.
#[test]
fn latest_fft_summary_survives_a_running_loop_run() {
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m = model(&s);
    let start = |sh: &mut TakeRunner, m: &mut Model, fft| {
        sh.start(
            m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads { fft, ..Default::default() },
            0,
            scope_core::readout::Holder::TakeRun,
        )
    };
    assert_eq!(
        start(&mut sh, &mut m, Some(fft::FftRequest::new(FFT8K, fft::Window::Hann))),
        Ok(true)
    );
    assert!(sh.latest_fft(Some(&s), REC).is_none(), "no summary before the first Done");
    run(&mut sh, &mut m, &s);
    let done = sh.latest_fft(Some(&s), REC).expect("summary after Done");
    assert_eq!((done.gen, done.kept, done.take, done.window), (7, false, FFT8K, fft::Window::Hann));
    {
        let f = sh.fft();
        assert_eq!(
            (done.peak_bin, done.peak_code),
            (f.unwrap().summary.peak_bin, f.unwrap().summary.peak_code)
        );
    }

    // the next loop run is Running: the page source is gone, the summary stays
    let mut m = model(&s);
    assert_eq!(
        start(&mut sh, &mut m, Some(fft::FftRequest::new(FFT8K, fft::Window::Hann))),
        Ok(true)
    );
    assert_eq!(sh.outcome, Outcome::Running);
    assert!(sh.current(Some(&s), REC).is_none(), "the run-bound result is gone while Running");
    assert!(sh.fft().is_none(), "pages stay run-bound");
    let running = sh.latest_fft(Some(&s), REC).expect("summary while a run is Running");
    assert_eq!(
        (running.gen, running.peak_bin, running.peak_code),
        (done.gen, done.peak_bin, done.peak_code)
    );

    // another record generation or setup: no summary
    assert!(sh.latest_fft(Some(&s), RecordView { stopped: true, gen: 8, ..REC }).is_none());
    assert!(sh.latest_fft(Some(&Setup { xy: true, ..s }), REC).is_none());

    // a finished run without an FFT take clears it
    run(&mut sh, &mut m, &s);
    assert!(sh.latest_fft(Some(&s), REC).is_some());
    assert_eq!(start(&mut sh, &mut m, None), Ok(false));
    run(&mut sh, &mut m, &s);
    assert!(sh.latest_fft(Some(&s), REC).is_none());
}

#[test]
fn burst_error_fails_the_run() {
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m = failing_model(&s);
    assert_eq!(
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun
        ),
        Ok(false)
    );
    run(&mut sh, &mut m, &s);
    assert_eq!(sh.outcome, Outcome::Failed(Fail::MeasurePop));
    assert_eq!(m.burst_pops, 0);
}

use scope_core::readout::{Holder, ReadOut};

fn fresh() -> (TakeRunner<'static>, &'static ReadOut) {
    let ro = scope_core::readout::leaked();
    (TakeRunner::new(arena(), bufs(), ro, no_cycles), ro)
}

/// A run that reaches Done releases its claim.
#[test]
fn done_releases_the_take_run_claim() {
    let s = setup();
    let (mut sh, ro) = fresh();
    let mut m = model(&s);
    assert_eq!(
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            Holder::TakeRun
        ),
        Ok(false)
    );
    assert!(ro.is_held(Holder::TakeRun), "the run holds from start");
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    assert!(!ro.is_held(Holder::TakeRun));
    assert!(!ro.is_held(Holder::TakeLoop));
}

/// Abort mid-run and a failed poll (burst error, changed record) end with no claim held.
#[test]
fn abort_and_failed_poll_release_the_claims() {
    let s = setup();
    for who in [Holder::TakeRun, Holder::TakeLoop] {
        // abort after some polls
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        assert_eq!(
            sh.start(&mut m, RunRecord { setup: Some(&s), view: REC }, RunReads::default(), 0, who),
            Ok(false)
        );
        for _ in 0..3 {
            sh.poll(&mut m, Some(&s), 0, REC, &mut ());
        }
        assert!(sh.active() && ro.is_held(who), "mid-run");
        sh.abort(&mut m);
        assert!(!sh.active());
        assert!(!ro.is_held(Holder::TakeRun) && !ro.is_held(Holder::TakeLoop), "abort {who:?}");
        // a failed poll: the burst error
        let (mut sh, ro) = fresh();
        let mut m = failing_model(&s);
        assert_eq!(
            sh.start(&mut m, RunRecord { setup: Some(&s), view: REC }, RunReads::default(), 0, who),
            Ok(false)
        );
        run(&mut sh, &mut m, &s);
        assert_eq!(sh.outcome, Outcome::Failed(Fail::MeasurePop));
        assert!(
            !ro.is_held(Holder::TakeRun) && !ro.is_held(Holder::TakeLoop),
            "burst error {who:?}"
        );
        // a failed poll: the record changed under the run
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        assert_eq!(
            sh.start(&mut m, RunRecord { setup: Some(&s), view: REC }, RunReads::default(), 0, who),
            Ok(false)
        );
        let other = RecordView { stopped: true, gen: REC.gen + 1, ..REC };
        let mut passes = 0;
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, other, &mut ());
            passes += 1;
            assert!(passes < 100_000, "run does not end");
        }
        assert!(matches!(sh.outcome, Outcome::Failed(_)), "{:?}", sh.outcome);
        assert!(
            !ro.is_held(Holder::TakeRun) && !ro.is_held(Holder::TakeLoop),
            "record changed {who:?}"
        );
    }
}

/// A Screen or Csv claim makes `start` refuse (the table: TakeRunner refuses both) and no CMD_TAKE
/// is written.
#[test]
fn start_is_busy_while_screen_or_csv_holds() {
    let s = setup();
    for holder in [Holder::Screen, Holder::Csv] {
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        let _held = ro.claim(holder).unwrap();
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads::default(),
                0,
                Holder::TakeRun
            ),
            Err("read-out busy"),
            "{holder:?}"
        );
        assert_eq!(m.writes_to(crate::regs::addr::CMD_TAKE), 0, "no CMD_TAKE under {holder:?}");
        assert!(!sh.active() && !ro.is_held(Holder::TakeRun));
    }
}

/// A refused start leaves the finished run before it as it is: outcome, frame, measurements.
#[test]
fn a_refused_start_keeps_the_results_of_the_run_before() {
    let s = setup();
    let (mut sh, ro) = fresh();
    let mut m = model(&s);
    let rec = || RunRecord { setup: Some(&s), view: REC };
    sh.start(&mut m, rec(), RunReads::default(), 0, Holder::TakeRun).expect("start");
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }) && sh.meas(0).levels.is_some());
    let results = |sh: &TakeRunner| {
        std::format!("{:?}", (&sh.outcome, sh.bufs.frame.cur(), sh.meas(0), sh.meas(1)))
    };
    let before = results(&sh);
    let _held = ro.claim(Holder::Screen).unwrap();
    let refused = sh.start(&mut m, rec(), RunReads::default(), 0, Holder::TakeRun);
    assert_eq!(refused, Err("read-out busy"));
    assert!(results(&sh) == before, "the refused start changed a result");
}

/// The user turns the FFT zoom and start bin while a run computes its own FFT (not deferred).
/// The run's result is of the old view: at its Done it must not clear the restart, so the next run
/// (even with `may_keep`) takes a new FFT of the live view. Without the change the same next run
/// keeps the result.
#[test]
fn fft_view_turned_during_a_run_is_taken_again() {
    let s = setup();
    let view_a = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let view_b = fft::Fft { zoom: 1, start_bin: 100, ..view_a };
    let one_run = |sh: &mut TakeRunner, turn: Option<&fft::Fft>, may_keep: bool| {
        let mut m = model(&s);
        let reads = RunReads {
            fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
            may_keep,
            ..Default::default()
        };
        let rec = RunRecord { setup: Some(&s), view: REC };
        sh.start(&mut m, rec, reads, 0, Holder::TakeRun).expect("start");
        if let Some(v) = turn {
            sh.set_fft_view(v);
        }
        run(sh, &mut m, &s);
        sh.upload_spans(&mut m, true);
    };
    let start = || {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(&view_a);
        sh
    };
    // the drawing of a run of the view alone
    let alone = |v: &fft::Fft| {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(v);
        one_run(&mut sh, None, false);
        sh.bufs.frame.shown()[1]
    };
    let (shown_a, shown_b) = (alone(&view_a), alone(&view_b));
    assert!(shown_a != shown_b, "premise: zoom x2 and the start bin change the drawing");
    // the view turned during run 1: run 2 (may_keep) takes a new FFT and draws view B
    let mut sh = start();
    one_run(&mut sh, Some(&view_b), false);
    one_run(&mut sh, None, true);
    let kept = sh.fft().expect("no FFT result").summary.kept;
    assert!(!kept, "run 2 kept the spectrum of the old view");
    assert!(sh.bufs.frame.shown()[1] == shown_b, "run 2 does not show view B");
    // control: no turn, the same run 2 keeps the result
    let mut sh = start();
    one_run(&mut sh, None, false);
    one_run(&mut sh, None, true);
    assert!(sh.fft().expect("no FFT result").summary.kept, "no turn: run 2 keeps the result");
    assert!(sh.bufs.frame.shown()[1] == shown_a);
}

/// The drawn composite lane 1 follows a trace-restarting FFT view change (Zoom / Mode / Window)
/// within a few loop runs, whatever the press hits: between runs, a run carrying a fresh take, a
/// kept run with a deferred FFT pending. Loop emulation of fw pass/take_run.rs: FFT pacing
/// (may_keep on 2 of 3 runs), deferred compute on, a compute step before each plan step while one
/// is pending, the span upload after the run's Done.
#[test]
fn fft_view_change_reaches_the_drawn_lane() {
    use scope_core::fft_view;
    let s = setup();
    let cfg0 = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let cfg1 = fft::Fft { zoom: 1, ..cfg0 };
    // the expected drawing of a config: the whole record's spectrum, one Normal trace update
    let want = |cfg: &fft::Fft| {
        let mut r =
            fft_mcu::Run::view(FftSize::K8, cfg.window, fft_mcu::Fold { start: 0, zoom: cfg.zoom });
        let a = arena();
        r.load(0, 0, &lane_pops(&model(&s), 0, FftSize::K8.n() as usize), a);
        for step in ComputeStep::ALL {
            r.compute(0, step, a, &mut { fft_mcu::Lines::EMPTY });
        }
        let mut t = fft_view::Trace::new();
        t.update(r.cols(), cfg.mode, cfg.avg_k, r.peak_dbfs());
        let mut out = [EMPTY; SPAN_COLS];
        fft_view::view_spans(&t, cfg, 0, &mut out);
        out
    };
    let (want0, want1) = (want(&cfg0), want(&cfg1));
    assert!(want0 != want1, "premise: zoom x2 changes the drawing");
    // press_at: the plan step (counted over the whole loop, from run 1) at which the view changes;
    // every step of runs 1..6 is tried, then RUNS_AFTER runs (2 pacer periods) must show the new
    // view
    const RUNS_AFTER: usize = 6;
    for press_at in 0usize.. {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(&cfg0);
        let (mut steps, mut pressed, mut after) = (0usize, false, 0usize);
        for i in 0..6 + RUNS_AFTER {
            if pressed {
                after += 1;
                if after > RUNS_AFTER {
                    break;
                }
            } else if i == 6 {
                break;
            }
            let mut m = model(&s);
            let may_keep = i % 3 != 0;
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads {
                    fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
                    may_keep,
                    defer: true,
                    ..Default::default()
                },
                0,
                Holder::TakeRun,
            )
            .expect("start");
            while sh.active() {
                if !pressed && i > 0 && steps >= press_at {
                    sh.set_fft_view(&cfg1);
                    pressed = true;
                }
                if sh.compute_pending() {
                    sh.compute_step(Some(&s));
                }
                sh.poll(&mut m, Some(&s), 0, REC, &mut ());
                steps += usize::from(i > 0);
                assert!(steps < 1_000_000, "run does not end");
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
            sh.upload_spans(&mut m, true);
            if i == 0 {
                assert!(sh.bufs.frame.shown()[1] == want0, "first run: the zoom x1 trace");
            }
        }
        if !pressed {
            assert!(press_at > 20, "the loop has steps");
            break; // every step of runs 1..6 tried
        }
        let shown = sh.bufs.frame.shown()[1];
        assert!(
            shown == want1,
            "press_at {press_at} (of {steps} steps): drawn lane 1 {} the zoom x1 trace",
            if shown == want0 { "still =" } else { "!= (and not the zoom x2)" }
        );
    }
}

/// The Math trace on lane 1 from the FIFO model. The same sine on both
/// lanes (+-40 codes, no jitter: A+B stays inside the screen rows) gives A-B = the zero row in all
/// 300 columns and A+B = 2x the CH1 span +- 1 row; CH1's lane equals the direct read of the lane
/// (the paired read leaves it as is). A PASS display window (every sample one point) is the base
/// case; a ZIP window's (max, min) pairs combine as interval bounds, so there A-B of the same sine
/// = the band [min - max, max - min] about the zero row (`math_trace_zip_bounds`).
#[test]
fn math_trace_on_lane_2() {
    let s = Tb::ALL
        .into_iter()
        .take_while(|&tb| tb < scope_core::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| {
            !s.acq().roll(s.sweep, s.xy)
                && scope_core::setup::display_window(s, &REC).mode == scope_core::window::Mode::Pass
        })
        .expect("a PASS timebase");
    let (sub, add, ch1) = math_lanes(&s);
    for (x, sp) in sub.iter().enumerate() {
        assert_eq!(*sp, Span { top: 0, bottom: 0 }, "A-B column {x}: the zero row");
    }
    for (x, (m, c)) in add.iter().zip(&ch1).enumerate() {
        assert!(
            (i32::from(m.top) - 2 * i32::from(c.top)).abs() <= 1
                && (i32::from(m.bottom) - 2 * i32::from(c.bottom)).abs() <= 1,
            "A+B column {x}: {m:?} vs 2 x {c:?}"
        );
    }
}

/// In a ZIP window (the default 8K setup): A+B = 2x the CH1 span (min+min.. max+max; columns that
/// touch in CH1 leave a free row in A+B, whose join reaches over it, 2 rows further), A-B =
/// the interval bound of the pair: symmetric about the zero row, as tall as the CH1 column's zip
/// spread (min - max .. max - min).
#[test]
fn math_trace_zip_bounds() {
    let s = setup();
    assert!(matches!(
        scope_core::setup::display_window(&s, &REC).mode,
        scope_core::window::Mode::Zip(_)
    ));
    let (sub, add, ch1) = math_lanes(&s);
    for (x, ((d, m), c)) in sub.iter().zip(&add).zip(&ch1).enumerate() {
        assert!(
            (i32::from(m.top) - 2 * i32::from(c.top)).abs() <= 2
                && (i32::from(m.bottom) - 2 * i32::from(c.bottom)).abs() <= 2,
            "A+B column {x}: {m:?} vs 2 x {c:?}"
        );
        assert!(
            d.top >= 0
                && i32::from(d.top) == -i32::from(d.bottom)
                && i32::from(d.top) <= i32::from(c.top) - i32::from(c.bottom),
            "A-B column {x}: {d:?} (CH1 {c:?})"
        );
    }
}

/// The (A-B, A+B, CH1) lanes of runs of `s` on the same sine in both channels; asserts the CH1 lane
/// of both math runs = the direct read of the lane, all columns drawn.
fn math_lanes(s: &Setup) -> ([Span; SPAN_COLS], [Span; SPAN_COLS], [Span; SPAN_COLS]) {
    let sine: Vec<i8> = (0..65536)
        .map(|k| (40.0 * libm::sin(2.0 * core::f64::consts::PI * f64::from(k) / 97.0)) as i32 as i8)
        .collect();
    let s = *s;
    let held = || model_of(&s, [&sine, &sine]);
    let acq = s.acq();
    assert_eq!(acq.ch_on, [true, true], "both lanes on (chan_math::ch_on_with_math)");
    let ch1 = direct_lanes(held(), &s)[0];
    assert!(ch1.iter().all(|sp| !sp.is_empty()), "CH1 drawn in all columns");
    let lanes = |op: u8| {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        let mut m = held();
        sh.set_math(OpChoice::of(op), [1, 1], false);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        run(&mut sh, &mut m, &s);
        assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
        [sh.spans()[0], *sh.shown_lane2()]
    };
    let sub = lanes(2);
    assert_eq!(sub[0], ch1, "A-B run: CH1 lane");
    let add = lanes(1);
    assert_eq!(add[0], ch1, "A+B run: CH1 lane");
    assert!(
        add[1].iter().all(|sp| !sp.is_empty()) && add[1].iter().any(|sp| sp.top > 50),
        "A+B drawn, 2x tall"
    );
    (sub[1], add[1], ch1)
}

/// The A+B run draws CH1 on lane 0, CH2 on lane 1 (= its direct read) and the Math trace on lane 2;
/// the upload writes all three lanes (S 3 = the Math trace).
#[test]
fn math_on_lane_2_keeps_ch2() {
    let s = Tb::ALL
        .into_iter()
        .take_while(|&tb| tb < scope_core::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| {
            !s.acq().roll(s.sweep, s.xy)
                && scope_core::setup::display_window(s, &REC).mode == scope_core::window::Mode::Pass
        })
        .expect("a PASS timebase");
    let (_, add, ch1) = math_lanes(&s);
    let sine: Vec<i8> = (0..65536)
        .map(|k| (40.0 * libm::sin(2.0 * core::f64::consts::PI * f64::from(k) / 97.0)) as i32 as i8)
        .collect();
    let held = || model_of(&s, [&sine, &sine]);
    let ch2 = direct_lanes(held(), &s)[1];
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m = held();
    sh.set_math(OpChoice::of(1), [1, 1], false);
    sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads::default(),
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
    assert_eq!(sh.spans()[0], ch1, "lane 0: CH1");
    assert_eq!(sh.spans()[1], ch2, "lane 1: CH2 stays drawn");
    let mut port = crate::span_port::SpanPort::bus();
    assert!(sh.bufs.frame.pass(&mut port, true).uploaded);
    port.frame();
    assert_eq!(sh.shown_lane2(), &add, "lane 2: the A+B trace");
    let w: Vec<u16> = add.iter().map(|s| s.port_word()).collect();
    assert_eq!(port.front(2), &w[..]);
    assert_eq!((port.pending_writes, port.overruns), (0, 0));
}

/// Trend draws on lane 2 (hold::Hold::draw_trend of the ring), lane 1 keeps CH2 (the run's own
/// read).
#[test]
fn trend_on_lane_2_keeps_ch2() {
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.hold().set_trend_owner(true);
    for k in 0..40 {
        sh.hold().trend_push(0, k * 10, false);
    }
    sh.hold().set_trend_range(Some((0, 400)));
    let mut want = [EMPTY; SPAN_COLS];
    sh.hold().draw_trend(&mut want);
    assert_eq!(want.iter().filter(|s| !s.is_empty()).count(), 40);
    let mut m = model(&s);
    sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads::default(),
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    let mut port = crate::span_port::SpanPort::bus();
    assert!(sh.bufs.frame.pass(&mut port, true).uploaded);
    assert_eq!(sh.shown_lane2(), &want, "Trend on lane 2");
    let drawn = |lane: &[Span; SPAN_COLS]| lane.iter().filter(|s| !s.is_empty()).count() >= 280;
    assert!(sh.spans()[1] != want && drawn(&sh.spans()[1]), "lane 1 = CH2 drawn");
    assert!(drawn(&sh.spans()[0]), "lane 0 = CH1 drawn");
}

/// Both lanes carry a tone of `cycles` periods per 8K samples and `a` codes, around their ground.
fn tone_model(s: &Setup, cycles: usize, a: f64) -> Model {
    tone_model_shifted(s, cycles, a, 0.0)
}

/// `tone_model` with CH2 `shift` periods behind CH1 (0.25: the mean of the product is 0).
fn tone_model_shifted(s: &Setup, cycles: usize, a: f64, shift: f64) -> Model {
    let n = f64::from(FftSize::K8.n());
    let lane = |c: usize| -> Vec<i8> {
        (0..65536)
            .map(|k| {
                let late = if c == 1 { shift } else { 0.0 };
                let phase = 2.0 * core::f64::consts::PI * ((cycles * k) as f64 / n - late);
                libm::round(f64::from(s.ch[c].pos) + a * libm::sin(phase)) as i32 as i8
            })
            .collect()
    };
    model_of(s, [&lane(0), &lane(1)])
}

/// AxB of a bin-centred tone f (8K record, `CYCLES` periods) of amplitude A on both lanes (around
/// each channel's ground `pos`) = A^2 / 2 x (1 - cos 2 f): the Math FFT source (8K, paired chunks
/// per read through fft_mcu::Run::load) peaks at bin 2f, and the Math measure source (Levels /
/// Timing, the slot of `Lane::Math`, slot 0) measures the period of 2f within 1 step and the mean
/// A^2 / 2 (math units: A = 2 div -> 2 div = 50 codes) within 1 code.
#[test]
fn math_source_fft_and_measure() {
    const CYCLES: usize = 100;
    const A: f64 = 50.0; // codes = 2 div
    let s = setup();
    let acq = s.acq();
    assert_eq!(acq.ch_on, [true, true]);
    let n = FftSize::K8.n() as usize;
    let held = || tone_model(&s, CYCLES, A);
    let mut m = held();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(3), [1, 1], true); // AxB, Measure Source Math
    let math_take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Math };
    // the runs measure one lane each: CH1, CH2, then Math
    for _ in 0..3 {
        let started = sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads {
                fft: Some(fft::FftRequest::new(math_take, fft::Window::Hann)),
                ..Default::default()
            },
            0,
            scope_core::readout::Holder::TakeRun,
        );
        assert_eq!(started, Ok(true));
        run(&mut sh, &mut m, &s);
        sh.upload_spans(&mut m, true);
    }
    assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
    {
        let f = sh.fft();
        let f = f.expect("no FFT result");
        assert_eq!(f.summary.take, math_take);
        assert_eq!(f.summary.peak_bin as usize, 2 * CYCLES, "FFT peak bin");
    }
    let got = sh.meas(Lane::Math.slot());
    let levels = got.levels.expect("Math levels");
    let mean_codes = f64::from(levels.mean_milli(0)) / 1000.0;
    assert!(
        (mean_codes - A * A / 50.0).abs() <= 1.0,
        "mean {mean_codes} codes vs A^2 / 2 = {}",
        A * A / 50.0
    );
    let period_steps = got.timing.and_then(|t| t.period()).expect("Math period") as f64 / 256.0;
    let want = n as f64 / (2 * CYCLES) as f64;
    assert!((period_steps - want).abs() <= 1.0, "period {period_steps} steps vs {want} (2f)");
    // the CH1 FFT / measure of the same record: the tone at bin f, mean = its ground (lane 0's
    // FIFO, not the Math stream)
    let mut sh1 = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut m1 = held();
    sh1.set_math(OpChoice::of(3), [1, 1], false);
    sh1.start(
        &mut m1,
        RunRecord { setup: Some(&s), view: REC },
        RunReads {
            fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
            ..Default::default()
        },
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    run(&mut sh1, &mut m1, &s);
    assert_eq!(sh1.fft().expect("CH1 FFT").summary.peak_bin as usize, CYCLES, "CH1 FFT peak bin");
    let ch1 = sh1.meas(0).levels.expect("CH1 levels");
    assert!(
        (f64::from(ch1.mean_milli(s.ch[0].pos)) / 1000.0).abs() <= 1.0,
        "CH1 mean = its ground"
    );
}

/// An averaged FFT view on Math starts again when the Math operation changes: one run after AxB ->
/// A+B the drawn trace is that of A+B alone, and no summary of AxB is given out in between. A view
/// on CH1 (Math off: one owner of lane 1) keeps its average over a changed probe factor.
#[test]
fn a_changed_math_operation_restarts_the_fft_of_math() {
    let s = setup();
    // (operation, probe factors): the choice before and after the change
    let ops = [(OpChoice::of(3), [1, 1]), (OpChoice::of(1), [1, 1])];
    let probes = [(None, [1, 1]), (None, [10, 1])];
    let mut m = [tone_model(&s, 100, 50.0), tone_model(&s, 300, 20.0)];
    let mut one_run =
        |sh: &mut TakeRunner, source: scope_core::take::FftSource, math: (_, _), record: usize| {
            let take = FftTake { size: FftSize::K8, source };
            sh.set_math(math.0, math.1, false);
            let between = sh.latest_fft(Some(&s), REC).is_some();
            let reads = RunReads {
                fft: Some(fft::FftRequest::new(take, fft::Window::Hann)),
                ..Default::default()
            };
            let rec = RunRecord { setup: Some(&s), view: REC };
            sh.start(&mut m[record], rec, reads, 0, Holder::TakeRun).expect("start");
            run(sh, &mut m[record], &s);
            sh.upload_spans(&mut m[record], true);
            between
        };
    let view = |source| fft::Fft {
        on: true,
        size: fft::Size::K8,
        mode: fft::Mode::Average,
        avg_k: 2,
        source,
        ..fft::Fft::DEFAULT
    };
    let with_view = |source| {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(&view(source));
        sh
    };
    for (shown, source, [before, after], restarts) in [
        (fft::Source::Math, scope_core::take::FftSource::Math, ops, true),
        (fft::Source::Ch1, scope_core::take::FftSource::Ch1, probes, false),
    ] {
        let mut sh = with_view(shown);
        one_run(&mut sh, source, before, 0);
        assert!(one_run(&mut sh, source, before, 0), "{source:?}: the same choice keeps it");
        let summary_kept = one_run(&mut sh, source, after, 1);
        let mut fresh = with_view(shown);
        one_run(&mut fresh, source, after, 1);
        let alone = sh.bufs.frame.shown()[1] == fresh.bufs.frame.shown()[1];
        assert_eq!((alone, summary_kept), (restarts, !restarts), "{source:?}");
    }
}

/// Hold over an FFT of Math starts lane 1 again when the Math choice changes, running and in STOP:
/// the first frame after it is what an unheld run draws. A view on CH1 keeps its held trace over a
/// changed probe factor.
#[test]
fn a_changed_math_operation_restarts_the_held_fft_of_math() {
    let s = setup();
    let ops = [(OpChoice::of(3), [1, 1]), (OpChoice::of(1), [1, 1])];
    let probes = [(None, [1, 1]), (None, [10, 1])];
    let tones = [(100, 50.0), (300, 20.0)];
    let lane_1 = |mode, stopped, source, shown, choices: [(_, _); 2]| {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_hold(mode);
        let size = fft::Size::K8;
        sh.set_fft_view(&fft::Fft { on: true, size, source: shown, ..fft::Fft::DEFAULT });
        for (i, (op, probe)) in choices.into_iter().enumerate() {
            sh.set_math(op, probe, false);
            let take = FftTake { size: FftSize::K8, source };
            let reads = RunReads {
                fft: Some(fft::FftRequest::new(take, fft::Window::Hann)),
                ..Default::default()
            };
            let view = RecordView { stopped: stopped && i == 1, ..REC };
            let rec = RunRecord { setup: Some(&s), view };
            let mut m = tone_model(&s, tones[i].0, tones[i].1);
            sh.start(&mut m, rec, reads, 0, Holder::TakeRun).expect("start");
            let mut ms = 0;
            while sh.active() {
                sh.poll(&mut m, Some(&s), ms, view, &mut ());
                ms += 1;
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
            sh.upload_spans(&mut m, true);
        }
        sh.shown_spans()[1]
    };
    for mode in [HoldMode::Average, HoldMode::Envelope, HoldMode::Persist] {
        for stopped in [false, true] {
            for (shown, source, choices, restarts) in [
                (fft::Source::Math, scope_core::take::FftSource::Math, ops, true),
                (fft::Source::Ch1, scope_core::take::FftSource::Ch1, probes, false),
            ] {
                let [held, plain] =
                    [mode, HoldMode::Normal].map(|m| lane_1(m, stopped, source, shown, choices));
                assert_eq!(held == plain, restarts, "{mode:?} stopped {stopped} {source:?}");
            }
        }
    }
}

/// The Hold mode reaches the finished frame (`hold_frame` before `finished`): a running record
/// feeds it (the held view of one record = its spans), a STOP-held record with nothing fed passes
/// the spans unchanged.
#[test]
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn hold_mode_reaches_the_finished_frame() {
    let s = setup();
    let once = |sh: &mut TakeRunner, rec: RecordView| {
        let mut m = model(&s);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: rec },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, rec, &mut ());
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        *sh.spans()
    };
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let normal = once(&mut sh, REC);
    sh.set_hold(HoldMode::of(1));
    assert_eq!(once(&mut sh, REC), normal, "held record, nothing fed: spans unchanged");
    assert_eq!(sh.hold().column(0, 150), None);
    let live = RecordView { stopped: false, gen: 7, ..REC };
    assert_eq!(once(&mut sh, live), normal, "Average of one record = its spans");
    for c in 0..SPAN_COLS {
        assert_eq!(sh.hold().column(0, c).unwrap_or(EMPTY), normal[0][c], "column {c}");
    }
}

/// An FFT view of N = 4096 / 2048 / 1024 (size_shift 1..3) on the 8K take (the loop's K8) is the
/// view of that run: its finished run keeps the view (`LatestFft::view`), the spectrum peaks at
/// view bin CYCLES >> shift (a tone of CYCLES periods in the 8K record, CYCLES = 256 on the bin
/// grid of every shift), at the 8K peak level.
#[test]
fn small_n_view_matches_the_8k_take() {
    const CYCLES: usize = 256;
    let s = setup();
    let lane = |c: usize| -> Vec<i8> {
        (0..65536)
            .map(|k| {
                let v = f64::from(s.ch[c].pos)
                    + 40.0 * libm::sin(2.0 * core::f64::consts::PI * (CYCLES * k) as f64 / 8192.0);
                libm::round(v) as i32 as i8
            })
            .collect()
    };
    let mut level = None;
    for shift in 0u8..=3 {
        let view =
            fft::Fft { on: true, size: fft::Size::from_code(shift).unwrap(), ..fft::Fft::DEFAULT };
        let mut m = model_of(&s, [&lane(0), &lane(1)]);
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(&view);
        let take = fft::view_take(Some(view), [true, true], None).unwrap();
        assert_eq!(take.take, FFT8K, "every N <= 8192 takes K8");
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads { fft: Some(take), ..Default::default() },
            0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        run(&mut sh, &mut m, &s);
        {
            let f = sh.fft();
            let f = f.expect("no FFT result");
            assert!(f.summary.view.is_some(), "shift {shift}: the run carries the view");
            assert_eq!(f.summary.peak_bin as usize, CYCLES >> shift, "shift {shift}: peak bin");
            let l = *level.get_or_insert(f.summary.peak_code);
            assert_eq!(f.summary.peak_code, l, "shift {shift}: same level");
        }
    }
}

/// The FFT is switched off while a run that draws it is under way: its frame is held as the FFT
/// trace it is, so the next run's CH2 (or, after CH1+CH2, CH1 and CH2) does not join it.
#[test]
fn hold_takes_the_lane_owner_from_the_drawn_frame() {
    let s = setup();
    for source in [fft::Source::Ch1, fft::Source::Both { next_ch2: false }] {
        let on = fft::Fft { on: true, size: fft::Size::K8, source, ..fft::Fft::DEFAULT };
        let mut frames = [HoldMode::Normal, HoldMode::Envelope].map(|mode| {
            let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
            sh.set_hold(mode);
            let live = RecordView { stopped: false, ..REC };
            for take in [Some(fft::FftRequest::new(FFT8K, on.window)), None] {
                sh.set_fft_view(&fft::Fft { on: take.is_some(), ..on });
                let mut m = model(&s);
                assert!(
                    sh.start(
                        &mut m,
                        RunRecord { setup: Some(&s), view: live },
                        RunReads { fft: take, ..Default::default() },
                        0,
                        scope_core::readout::Holder::TakeRun
                    )
                    .is_ok()
                );
                sh.poll(&mut m, Some(&s), 0, live, &mut ());
                sh.set_fft_view(&fft::Fft { on: false, ..on });
                while sh.active() {
                    if sh.compute_pending() {
                        sh.compute_step(Some(&s));
                    } else {
                        sh.poll(&mut m, Some(&s), 0, live, &mut ());
                    }
                }
            }
            *sh.spans()
        });
        let [normal, held] = &mut frames;
        assert!(
            normal[0] == held[0] && normal[1] == held[1],
            "{source:?}: the held frame has the FFT trace in it"
        );
    }
}

/// The same record every run: under every Hold mode lane 1 shows what an unheld run draws, whatever
/// owned lane 1 or however the FFT was drawn before (one-channel FFT on / off, level, zoom),
/// running and in STOP; lane 0 keeps its hold.
#[test]
fn hold_never_mixes_the_owners_of_lane_1() {
    let s = setup();
    let on = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let off = fft::Fft { on: false, ..on };
    let raised = fft::Fft { ref_code: on.ref_code + 210, ..on };
    let seq = [
        (off, false),
        (on, true),
        (raised, true),
        (off, true),
        (off, false),
        (on, false),
        (raised, false),
        (raised, true),
        (off, false),
        (on, false),
        (on, true),
        (off, true),
    ];
    for mode in [HoldMode::Average, HoldMode::Envelope, HoldMode::Persist] {
        let new = || TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        let (mut held, mut plain) = (new(), new());
        held.set_hold(mode);
        for (i, (view, stopped)) in seq.into_iter().enumerate() {
            for sh in [&mut held, &mut plain] {
                sh.set_fft_view(&view);
                let rec = RecordView { stopped, ..REC };
                let take = view.on.then_some(fft::FftRequest::new(FFT8K, view.window));
                let mut m = model(&s);
                assert!(
                    sh.start(
                        &mut m,
                        RunRecord { setup: Some(&s), view: rec },
                        RunReads { fft: take, ..Default::default() },
                        0,
                        scope_core::readout::Holder::TakeRun
                    )
                    .is_ok()
                );
                while sh.active() {
                    if sh.compute_pending() {
                        sh.compute_step(Some(&s));
                    } else {
                        sh.poll(&mut m, Some(&s), 0, rec, &mut ());
                    }
                }
            }
            let (h, p) = (held.spans(), plain.spans());
            assert!(h[0] == p[0], "{mode:?} step {i}: lane 0");
            assert!(h[1] == p[1], "{mode:?} step {i}: lane 1 mixes two owners");
        }
    }
}

/// Hold Average over an FFT view: lane 1 takes one step per spectrum, also when it is published
/// after its run's Done (which drew the last trace again).
#[test]
fn average_steps_once_per_spectrum_of_the_fft_view() {
    let s = setup();
    let live = RecordView { stopped: false, gen: 7, ..REC };
    let new = || TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let (mut held, mut plain) = (new(), new());
    held.set_hold(HoldMode::Average);
    let mut want = scope_core::hold::Hold::new();
    want.set_mode(HoldMode::Average);
    for (k, defer) in [(0, true), (1, true), (2, true), (3, false), (0, false)] {
        for sh in [&mut held, &mut plain] {
            sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT });
            let mut m = model(&s);
            overlap_record(&mut m, k);
            let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
            let rec = RunRecord { setup: Some(&s), view: live };
            let reads = RunReads { fft: take, defer, ..Default::default() };
            sh.start(&mut m, rec, reads, 0, Holder::TakeRun).unwrap();
            while sh.active() {
                sh.poll(&mut m, Some(&s), 0, live, &mut ());
            }
            assert_eq!(sh.compute_pending(), defer && k > 0, "record {k}: deferred");
            while sh.compute_pending() {
                sh.compute_step(Some(&s));
            }
        }
        let feed = scope_core::hold::Feed {
            setup: &s,
            gen: 7,
            stopped: false,
            shot_hold: false,
            single: false,
            stepped: false,
            ms: 0,
            lane1: LaneOwner::Fft,
            fft: Some(0),
        };
        want.new_spectrum();
        want.apply(&mut plain.spans().clone(), feed);
        for c in 0..SPAN_COLS {
            assert_eq!(held.hold().column(1, c), want.column(1, c), "record {k} column {c}");
        }
    }
}

/// A CH1+CH2 FFT view takes both lanes and no hold runs over it; leaving CH1+CH2 returns lane 0 to
/// the CH1 time trace and the hold mode feeds again within one finished run.
#[test]
fn leaving_ch1_ch2_returns_lane_0_to_the_time_trace_and_hold_feeds_again() {
    let s = setup();
    let live = RecordView { stopped: false, gen: 7, ..REC };
    let run = |sh: &mut TakeRunner, take: Option<fft::FftRequest>| {
        let mut m = model(&s);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: live },
            RunReads { fft: take, ..Default::default() },
            0,
            Holder::TakeRun,
        )
        .unwrap();
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, live, &mut ());
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        *sh.spans()
    };
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let time_trace = run(&mut sh, None);
    sh.set_hold(HoldMode::of(1));
    sh.set_fft_view(&fft::Fft {
        on: true,
        size: fft::Size::K8,
        source: fft::Source::Both { next_ch2: false },
        ..fft::Fft::DEFAULT
    });
    run(&mut sh, Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)));
    let both = run(
        &mut sh,
        Some(fft::FftRequest::new(
            FftTake { source: scope_core::take::FftSource::Ch2, ..FFT8K },
            fft::Window::Hann,
        )),
    );
    assert!(both[0] != time_trace[0], "premise: lane 0 shows the CH1 spectrum");
    assert_eq!(sh.hold().column(0, 150), None, "no hold fed over the CH1+CH2 view");
    // leave CH1+CH2: FFT off, the next finished run is the plain frame again, and the hold takes it
    sh.set_fft_view(&fft::Fft::DEFAULT);
    let back = run(&mut sh, None);
    assert_eq!(back[0], time_trace[0], "lane 0 = the CH1 time trace within one run");
    assert!(sh.hold().column(0, 150).is_some(), "the hold feeds again");
}

/// The FFT pacing decision of `TakeRunner::start` over all 16 inputs, against the rule in priority
/// order (8K and 16K alike).
#[test]
fn fft_pace_truth_table() {
    for i in 0..16u8 {
        let b = |k: u8| i & (1 << k) != 0;
        let (keepable, loaded_same, defer, may_keep) = (b(0), b(1), b(2), b(3));
        // (keep_next, defer_now, keep_last)
        let want = if !keepable {
            (false, false, false)
        } else if defer && loaded_same {
            // compute overlap: a run over the pending FFT defers its own take too (FftWait) unless
            // the pacer skips
            (true, !may_keep, true)
        } else if may_keep {
            (false, false, true)
        } else if defer {
            (false, true, true)
        } else {
            (false, false, false)
        };
        let got = fft_pace(keepable, loaded_same, defer, may_keep);
        assert_eq!((got.keep_next, got.defer_now, got.keep_last), want, "inputs {i:04b}");
    }
}

/// The record generation of the loop runs of the overlap tests: one generation in RUN (acquire.rs
/// bumps it only at start, select_segment, run_stop, shot_hold, shot_release; FftState::gen must
/// equal it for a result to be kept, so runs of different generations are no keep / defer chain).
/// The runs are told apart by their spectra (`overlap_direct`).
const LOOP_GEN: u32 = 5;

/// The record of overlap run `k` on lane 0: the test record read at every (k + 1)-th pop (another
/// frequency per run, so a spectrum or a Timing from the wrong run's codes does not match).
fn overlap_record(m: &mut Model, k: usize) {
    let base = record(0);
    let v: Vec<i8> = (0..base.len()).map(|n| base[n * (k + 1) % base.len()]).collect();
    m.records = take_of(&setup(), [&v, &record(1)]).records;
}

/// The 8K Hann spectrum of `overlap_record` k, computed directly in an own arena.
fn overlap_direct(k: usize) -> Spectrum {
    let mut m = model(&setup());
    overlap_record(&mut m, k);
    let mut direct = fft_mcu::Run::view(FftSize::K8, fft::Window::Hann, fft_mcu::Fold::default());
    let a = arena();
    direct.load(0, 0, &lane_pops(&m, 0, FftSize::K8.n() as usize), a);
    for step in ComputeStep::ALL {
        direct.compute(0, step, a, &mut { fft_mcu::Lines::EMPTY });
    }
    direct.spectrum()
}

/// One fw pass of the compute overlap (fw pass/take_run.rs order): the pending deferred compute
/// step first when no run is active, when the run's FFT pops wait for it (`pop_waits_for_compute`)
/// or when `spread` says so; else the plan step, and a compute step after a READY wait that did not
/// advance. While the FFT pops wait, `poll` pops nothing and leaves the arena as it is. Returns
/// whether a compute step ran.
fn overlap_pass(
    sh: &mut TakeRunner,
    m: &mut Model,
    s: &Setup,
    rec: RecordView,
    spread: bool,
) -> bool {
    if sh.compute_pending() && (!sh.active() || sh.pop_waits_for_compute() || spread) {
        if sh.pop_waits_for_compute() {
            let (pops, arena) = (m.pops, sh.arena.as_flattened().to_vec());
            assert!(
                !sh.poll(m, Some(s), 0, rec, &mut ()),
                "the FFT pop ran over the pending compute"
            );
            assert!(
                m.pops == pops && sh.arena.as_flattened() == &arena[..],
                "a waiting FFT pop touched the FIFO or the arena"
            );
        }
        sh.compute_step(Some(s));
        return true;
    }
    let advanced = sh.poll(m, Some(s), 0, rec, &mut ());
    if !advanced && sh.compute_pending() && sh.ready_wait() {
        sh.compute_step(Some(s));
        return true;
    }
    false
}

/// Arena safety of the compute overlap, 8K: every loop run carries the deferred take and starts in
/// the pass the run before it ended, with that run's compute still pending. For every compute
/// spread (never outside the wait at the FFT pops .. every `n`-th pass) each run's published
/// spectrum is the direct FFT of its own record, its Timing (replayed from the FFT input codes in
/// the arena) the direct Timing of its own record, and the pending compute is finished before the
/// first FFT pop of the next run (`overlap_pass` checks the wait).
#[test]
fn overlap_fft_pops_wait_for_the_pending_compute() {
    const RUNS: usize = 6;
    // An FFT run measures one lane; CH2 off = the FFT lane (replay) is the due one in every run
    let mut s = setup();
    s.ch[1].on = false;
    let direct: Vec<Spectrum> = (0..RUNS).map(overlap_direct).collect();
    assert!(direct[1] != direct[2] && direct[2] != direct[3], "premise: the runs' spectra differ");
    for every in [0usize, 1, 2, 3, 5, 11] {
        overlap_fft_pops_spread(&s, every, &direct);
    }
}

/// One compute spread `every` of `overlap_fft_pops_wait_for_the_pending_compute`: `RUNS` loop runs
/// of the 8K FFT view, each checked against `direct` (the spectrum of its own record).
fn overlap_fft_pops_spread(s: &Setup, every: usize, direct: &[Spectrum]) {
    const RUNS: usize = 6;
    let acq = s.acq();
    let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
    // the whole record is measured (below the histogram's 65535), whatever the plan counts:
    // Levels and Timing over this many pops of the model must equal the run's
    let n = acq.depth.samples() as usize;
    let (mut sh, _ro) = fresh();
    let (mut waits, mut passes, mut in_run) = (0usize, 0usize, 0usize);
    for k in 0..RUNS {
        let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
        let mut m = model(s);
        overlap_record(&mut m, k);
        // run 0: no result to keep (compute in the plan); run 1: deferred; runs 2..: deferred over
        // a pending one
        let pending = sh.compute_pending();
        assert_eq!(
            pending,
            k >= 2,
            "every {every} run {k}: the run before left its compute pending"
        );
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(s), view: rec },
                RunReads { fft: take, defer: true, ..Default::default() },
                1000 * k as u32,
                Holder::TakeLoop
            ),
            Ok(true),
            "run {k}"
        );
        assert_eq!(
            sh.compute_pending(),
            pending,
            "every {every} run {k}: the start keeps the pending FFT"
        );
        while sh.active() {
            waits += usize::from(sh.pop_waits_for_compute());
            passes += 1;
            in_run += usize::from(overlap_pass(
                &mut sh,
                &mut m,
                s,
                rec,
                every != 0 && passes % every == 0,
            ));
            assert!(passes < 1_000_000, "run does not end");
        }
        assert!(
            matches!(sh.outcome, Outcome::Spans { .. }),
            "every {every} run {k}: {:?}",
            sh.outcome
        );
        // the Timing of this run's own codes
        let pops = &lane_pops(&m, 0, n)[..];
        let mut lv = LevelHistogram::default();
        lv.add(pops);
        let mut t = Timing::of(lv.finish().as_ref().unwrap(), acq.derive().peak_active()).unwrap();
        let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
        t.add(&codes[..]);
        assert_eq!(
            sh.meas(0).timing,
            Some(t.finish()),
            "every {every} run {k}: Timing of the own record"
        );
        // shown at this Done: the run before's result (run 0: its own; run 1: run 0's, kept)
        let shown = k.saturating_sub(1);
        {
            let f = sh.fft();
            let f = f.expect("no FFT result");
            assert_eq!(
                f.summary.gen, LOOP_GEN,
                "every {every} run {k}: the shown result's record generation"
            );
            assert!(
                f.spectrum() == direct[shown],
                "every {every} run {k}: the spectrum of run {shown}"
            );
        }
    }
    // the last run's compute, no run active
    while sh.compute_pending() {
        sh.compute_step(Some(s));
    }
    assert!(
        sh.fft().is_some_and(|f| f.spectrum() == direct[RUNS - 1]),
        "every {every}: the last result"
    );
    assert!(
        if every == 0 {
            waits > 0 && in_run == (RUNS - 2) * FFT_COMPUTE_STEPS as usize
        } else {
            in_run > 0
        },
        "every {every}: {waits} waiting passes, {in_run} compute steps inside runs"
    );
}

/// Compute overlap: an abort (a new start, a host read-out) of a run whose take still waits leaves
/// the pending FFT of the run before it computing (its record is complete); an abort after the
/// run's own FFT pops drops that take.
#[test]
fn overlap_abort_keeps_the_pending_fft() {
    let s = setup();
    let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
    for own_pops in [false, true] {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        for k in 0..3 {
            overlap_record(&mut m, k);
            let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
            assert_eq!(
                sh.start(
                    &mut m,
                    RunRecord { setup: Some(&s), view: rec },
                    RunReads { fft: take, defer: true, ..Default::default() },
                    0,
                    Holder::TakeLoop
                ),
                Ok(true)
            );
            if k == 2 {
                // run 2 over the pending compute of run 1: up to its waiting FFT pop, or past its
                // first FFT pop
                let mut passes = 0;
                while !sh.pop_waits_for_compute() {
                    assert!(
                        sh.poll(&mut m, Some(&s), 0, rec, &mut ()),
                        "run 2 ends before its FFT pops"
                    );
                }
                while own_pops && (sh.pop_waits_for_compute() || passes == 0) {
                    passes += usize::from(!overlap_pass(&mut sh, &mut m, &s, rec, false));
                }
                sh.abort(&mut m);
                assert_eq!(sh.compute_pending(), !own_pops, "own pops {own_pops}");
            }
            while sh.active() {
                overlap_pass(&mut sh, &mut m, &s, rec, false);
            }
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        // the result of run 1 (its compute ended before run 2's pops, or went on after the abort)
        assert!(sh.fft().is_some_and(|f| f.spectrum() == overlap_direct(1)), "own pops {own_pops}");
    }
}

/// The FIFO model with READY one poll late after every CMD_TAKE / CMD_REWINDOW: `late_pass` sets
/// `late` behind each Take step (after its own bus traffic), the next STATUS read (the WaitReady
/// poll) has TAKE_READY clear. On the unit a re-window's READY comes ~2.2 ms after the command
/// (LOOP? log of the unit), so a pass polls it not ready: the READY wait that carries a compute
/// step (app::take_loop::compute_in_wait). `Model` alone is READY at once (no pass waits).
struct LateReady {
    m: Model,
    late: bool,
}

impl Bus for LateReady {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.m.write_raw(reg, value);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.m.read_raw(reg)
    }
    fn read_row(&mut self, row: regs::ReadRow) -> u16 {
        let v = self.m.read_row(row);
        if row == regs::STATUS && core::mem::take(&mut self.late) {
            v & !regs::status::TAKE_READY
        } else {
            v
        }
    }
}

impl Burst for LateReady {
    type Error = <Model as Burst>::Error;
    fn read_while<R>(
        &mut self,
        fifo: regs::Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, Self::Error> {
        self.m.read_while(fifo, buf, during)
    }
}

/// Where a compute step of `late_pass` ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ran {
    /// A pass of its own: no run, the run's FFT pops wait for it, or the spread.
    OwnPass,
    /// Behind a READY wait of the run that did not advance.
    Wait,
}

/// One fw pass (fw pass/take_run.rs order, as `overlap_pass`) on the late-READY bus: (compute step
/// run, where, FFT_NEXT was the active run's own take). A Replay step of a deferred carrier reads
/// the FFT input codes: no compute step has run on them (phase Taking).
fn late_pass(
    sh: &mut TakeRunner,
    io: &mut LateReady,
    s: &Setup,
    rec: RecordView,
    spread: bool,
) -> Option<(u8, Ran, bool)> {
    let step = |sh: &TakeRunner| match sh.res.next_phase {
        NextPhase::Loaded { step } => step as u8,
        NextPhase::Taking => panic!("compute pending while Taking"),
    };
    if sh.compute_pending() && (!sh.active() || sh.pop_waits_for_compute() || spread) {
        let (k, own) = (step(sh), sh.carries_next());
        if sh.pop_waits_for_compute() {
            let (pops, arena) = (io.m.pops, sh.arena.as_flattened().to_vec());
            assert!(
                !sh.poll(io, Some(s), 0, rec, &mut ()),
                "the FFT pop ran over the pending compute"
            );
            assert!(
                io.m.pops == pops && sh.arena.as_flattened() == &arena[..],
                "a waiting FFT pop touched the FIFO or the arena"
            );
        }
        sh.compute_step(Some(s));
        return Some((k, Ran::OwnPass, own));
    }
    if let Some(r) =
        sh.run.as_ref().filter(|r| r.deferred && matches!(r.plan.current(), Step::Replay { .. }))
    {
        assert!(
            r.plan.replays_fft_codes(Lane::Ch1)
                && sh.carries_next()
                && sh.res.next_phase == NextPhase::Taking,
            "a replay of the FFT input codes with the compute started: {:?}",
            sh.res.next_phase
        );
    }
    let take = sh.run.as_ref().is_some_and(|r| matches!(r.plan.current(), Step::Take { .. }));
    let advanced = sh.poll(io, Some(s), 0, rec, &mut ());
    io.late |= take && advanced;
    if !advanced && sh.compute_pending() && sh.ready_wait() {
        let (k, own) = (step(sh), sh.carries_next());
        sh.compute_step(Some(s));
        return Some((k, Ran::Wait, own));
    }
    None
}

/// The setup of the 4-read deferred carrier: CH1 + CH2 on, 8K FFT of CH1 (display, measure 0 of
/// CH2, the FFT read = the levels of CH1, the replay of its codes, measure 1 of CH2).
fn two_lane_setup() -> Setup {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    s
}

/// The direct Timing of `pops` (one lane's whole measure record).
fn direct_timing(pops: &[u16], peak: bool) -> TimingResult {
    let mut lv = LevelHistogram::default();
    lv.add(pops);
    let mut t = Timing::of(lv.finish().as_ref().unwrap(), peak).unwrap();
    let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
    t.add(&codes[..]);
    t.finish()
}

/// Arena safety of the early compute start (the compute starts in the carrier's own measure-1 READY
/// wait), 8K, CH1 + CH2: the replay of the FFT input codes stands right behind the FFT pops and
/// FFT_NEXT is Loaded at its last step, so compute step 0 runs behind the READY wait of CH2's
/// measure read 1, inside the carrier. For every compute spread: no Replay step runs with the
/// compute started (`late_pass`), each run's spectrum is the direct FFT of its own record, both
/// lanes' Timing the direct Timing of their own record (CH1 replayed from the arena before step 0
/// windowed it, CH2 popped while the arena computes), and the carrier's own take never publishes
/// before its Done (the shown result at Done is the run before's: one FFT per finished run).
/// Measure thinning: a run measures one lane, so no measure take follows the FFT pops in the loop
/// (CH1 due: FFT read 0, replay, then only the deferred compute; CH2 due: its two reads before the
/// FFT take): the carrier has no own compute step, and without a spread the pending FFT's steps 0,
/// 1 run in the next run's waits and the other 6 while its FFT pops wait (one step per pass:
/// `OwnPass`). The old two-lane layout (own step in CH2's measure-1 wait, 3 pending steps in the
/// waits) is only the plan-level one (`scope_core::take::Config::meas_age` None).
#[test]
fn overlap_compute_starts_in_the_carriers_measure_1_wait() {
    const RUNS: usize = 6;
    let s = two_lane_setup();
    assert_eq!(s.acq().ch_on, [true, true]);
    let direct: Vec<Spectrum> = (0..RUNS).map(overlap_direct).collect();
    for every in [0usize, 1, 2, 3, 5, 11] {
        overlap_carrier_spread(&s, every, &direct);
    }
}

/// One compute spread `every` of `overlap_compute_starts_in_the_carriers_measure_1_wait`: `RUNS`
/// loop runs of the two-lane setup, each checked against `direct` (the spectrum of its own record).
fn overlap_carrier_spread(s: &Setup, every: usize, direct: &[Spectrum]) {
    const RUNS: usize = 6;
    let acq = s.acq();
    let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
    let n = acq.depth.samples() as usize;
    let (mut sh, _ro) = fresh();
    let mut passes = 0usize;
    for k in 0..RUNS {
        let rec = REC; // one record generation, as every take in RUN
        let mut io = LateReady { m: model(s), late: false };
        overlap_record(&mut io.m, k);
        // run 0: no result to keep (compute in the plan); run 1: deferred; runs 2..: deferred over
        // a pending one
        assert_eq!(
            sh.compute_pending(),
            k >= 2,
            "every {every} run {k}: the run before left its compute pending"
        );
        assert_eq!(
            sh.start(
                &mut io,
                RunRecord { setup: Some(s), view: rec },
                RunReads { fft: take, defer: true, ..Default::default() },
                1000 * k as u32,
                Holder::TakeLoop
            ),
            Ok(true),
            "run {k}"
        );
        // compute steps in this run: (step, where) of its own take / the run before's pending FFT
        let (mut own, mut pending) = (Vec::new(), Vec::new());
        while sh.active() {
            passes += 1;
            if let Some((step, ran, is_own)) =
                late_pass(&mut sh, &mut io, s, rec, every != 0 && passes.is_multiple_of(every))
            {
                assert!(
                    !is_own || step + 1 < FFT_COMPUTE_STEPS,
                    "every {every} run {k}: the own take published before its Done"
                );
                if is_own { own.push((step, ran)) } else { pending.push((step, ran)) }
            }
            assert!(passes < 1_000_000, "run does not end");
        }
        assert!(
            matches!(sh.outcome, Outcome::Spans { .. }),
            "every {every} run {k}: {:?}",
            sh.outcome
        );
        // The lanes take turns (run 0 CH1, run 1 CH2, ...): even runs CH1 (replay), odd runs CH2
        // (FIFO read 1); the other lane carries its published value (run 0: none)
        let (due, other) = (k % 2, 1 - k % 2);
        let what = ["CH1 Timing (replay)", "CH2 Timing (FIFO read 1)"][due];
        assert_eq!(
            sh.meas(due).timing,
            Some(direct_timing(&lane_pops(&io.m, due, n), acq.derive().peak_active())),
            "every {every} run {k}: {what}"
        );
        assert_eq!(
            sh.meas(other).timing.is_some(),
            k >= 1,
            "every {every} run {k}: the other lane carries"
        );
        // shown at this Done: the run before's result (run 0: its own; run 1: run 0's, kept)
        let shown = k.saturating_sub(1);
        {
            let f = sh.fft();
            let f = f.expect("no FFT result");
            assert!(
                f.spectrum() == direct[shown],
                "every {every} run {k}: the spectrum of run {shown}"
            );
        }
        // a thinned deferred carrier has no measure take after its FFT pops: no own compute step
        // unless spread; the pending FFT of the run before (k >= 2) ends inside this run, before
        // its FFT pops
        assert!(every != 0 || own.is_empty(), "every {every} run {k}: own steps {own:?}");
        assert_eq!(
            pending.last().map(|p| p.0),
            (k >= 2).then_some(FFT_COMPUTE_STEPS - 1),
            "every {every} run {k}: pending steps {pending:?}"
        );
        if every == 0 && k >= 2 {
            let waits: Vec<u8> = pending.iter().filter(|p| p.1 == Ran::Wait).map(|p| p.0).collect();
            assert_eq!(
                (waits, pending.len()),
                (vec![0, 1], 8),
                "run {k}: the pending FFT's steps 0, 1 in the waits, the other 6 own passes at the FFT pops: {pending:?}"
            );
        }
    }
    // the last run's compute, no run active
    while sh.compute_pending() {
        sh.compute_step(Some(s));
    }
    assert!(
        sh.fft().is_some_and(|f| f.spectrum() == direct[RUNS - 1]),
        "every {every}: the last result"
    );
}

/// A carrier that fails (the record changed) or is aborted after its take was loaded early (compute
/// steps already run in the arena) leaves no FFT of its own: FFT_NEXT is dropped, nothing of it was
/// published (the shown result stays run 1's), and the next run takes and computes a fresh FFT of
/// its own record.
#[test]
fn overlap_failed_carrier_drops_its_early_loaded_fft() {
    let s = two_lane_setup();
    let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
    for abort in [false, true] {
        let (mut sh, _ro) = fresh();
        for k in 0..4 {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
            let mut io = LateReady { m: model(&s), late: false };
            overlap_record(&mut io.m, k);
            assert_eq!(
                sh.start(
                    &mut io,
                    RunRecord { setup: Some(&s), view: rec },
                    RunReads { fft: take, defer: true, ..Default::default() },
                    1000 * k as u32,
                    Holder::TakeLoop
                ),
                Ok(true)
            );
            // The lanes take turns (run 2: CH1 due = the FFT lane, replay behind the FFT pops, no
            // measure-1 wait): every pass a compute step, up to the first own one
            if k == 2 {
                // up to the first own compute step, then every pass a compute step (spread)
                while !matches!(late_pass(&mut sh, &mut io, &s, rec, true), Some((0, _, true))) {
                    assert!(sh.active(), "abort {abort}: run 2 ended without an own compute step");
                }
                assert!(sh.compute_pending() && sh.carries_next());
                if abort {
                    sh.abort(&mut io);
                    assert!(!sh.active());
                } else {
                    // another record generation: `poll` fails the run ("record changed"), then
                    // Release / Done
                    let other = RecordView { stopped: true, gen: 99, ..REC };
                    while sh.active() {
                        let ran = late_pass(&mut sh, &mut io, &s, other, true);
                        assert!(
                            ran.is_none_or(|(step, _, own)| own && step + 1 < FFT_COMPUTE_STEPS),
                            "abort {abort}: {ran:?}"
                        );
                    }
                    assert_eq!(sh.outcome, Outcome::Failed(Fail::RecordChanged));
                }
                assert!(
                    !sh.compute_pending() && sh.res.fft_next.is_none(),
                    "abort {abort}: the failed carrier's FFT is dropped"
                );
                assert!(
                    sh.fft().is_some_and(|f| f.spectrum() == overlap_direct(1)),
                    "abort {abort}: run 1's result stays"
                );
                continue;
            }
            while sh.active() {
                late_pass(&mut sh, &mut io, &s, rec, false);
            }
            assert!(
                matches!(sh.outcome, Outcome::Spans { .. }),
                "abort {abort} run {k}: {:?}",
                sh.outcome
            );
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        assert!(
            sh.fft().is_some_and(|f| f.spectrum() == overlap_direct(3)),
            "abort {abort}: run 3's own result"
        );
    }
}

/// Arena safety, 16K: a 16K take started over a pending 8K compute (another take: not keepable, so
/// inline, its compute in its plan) drops that FFT at the start, never waits, and its result equals
/// the 16K run of a fresh take-run.
#[test]
fn overlap_16k_run_drops_the_pending_8k() {
    // a 16384-sample record (the 8K take reads its first 8192)
    let s = Setup { depth: Depth::S16K, ..Setup::default() };
    assert!(!s.acq().roll(s.sweep, s.xy) && !s.acq().derive().deep());
    let k16 = Some(fft::FftRequest::new(
        FftTake { size: FftSize::K16, source: scope_core::take::FftSource::Ch1 },
        fft::Window::Hann,
    ));
    let run16 = |sh: &mut TakeRunner, pending: bool| {
        let mut m = model(&s);
        assert_eq!(sh.compute_pending(), pending);
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads { fft: k16, defer: true, ..Default::default() },
                0,
                Holder::TakeLoop
            ),
            Ok(true)
        );
        assert!(!sh.compute_pending(), "the pending 8K FFT is dropped");
        while sh.active() {
            assert!(!sh.pop_waits_for_compute());
            assert!(
                !overlap_pass(sh, &mut m, &s, REC, false),
                "no deferred compute step in a 16K run"
            );
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        sh.fft().expect("no 16K result").spectrum()
    };
    let (mut fresh_sh, _ro) = fresh();
    let want = run16(&mut fresh_sh, false);
    let (mut sh, _ro) = fresh();
    for k in 0..2 {
        let mut m = model(&s);
        overlap_record(&mut m, k);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads {
                fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
                defer: true,
                ..Default::default()
            },
            0,
            Holder::TakeLoop,
        )
        .expect("start");
        while sh.active() {
            overlap_pass(&mut sh, &mut m, &s, REC, false);
        }
    }
    assert!(run16(&mut sh, true) == want, "16K spectrum after a pending 8K compute");
}

/// The inline path of `overlap_16k_deferred_last_read_equals_inline`: the 16K spectrum of each of
/// `runs` records, every one by a fresh take-run with defer off.
fn overlap_16k_inline_spectra(
    s: &Setup,
    take: Option<fft::FftRequest>,
    window: fft::Window,
    runs: usize,
) -> Vec<Spectrum> {
    (0..runs)
        .map(|k| {
            let (mut sh, _ro) = fresh();
            let mut m = model(s);
            overlap_record(&mut m, k);
            let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
            assert_eq!(
                sh.start(
                    &mut m,
                    RunRecord { setup: Some(s), view: rec },
                    RunReads { fft: take, ..Default::default() },
                    0,
                    Holder::TakeLoop
                ),
                Ok(true)
            );
            while sh.active() {
                assert!(
                    !overlap_pass(&mut sh, &mut m, s, rec, false),
                    "{window:?}: no deferred step inline"
                );
            }
            assert!(!sh.compute_pending());
            sh.fft().expect("no inline 16K result").spectrum()
        })
        .collect()
}

/// K16 deferred last-read compute (scope_core::take::Plan::deferred_read): back-to-back loop runs
/// carrying a 16K take, each started in the pass the run before ended. Run 0 computes inline
/// (nothing to keep); runs 1.. compute read 0 in their plan and defer read 1's compute; runs 2..
/// start over the pending read-1 compute of the run before: their CMD_TAKE (first plan step) runs
/// while that compute is pending, their first FFT Pop does not advance while FFT_NEXT is pending
/// (`overlap_pass` checks: nothing popped, arena untouched). The published columns + peak of every
/// run equal the inline path (a fresh take-run, defer off) on its own 16K record, for all three
/// windows.
#[test]
fn overlap_16k_deferred_last_read_equals_inline() {
    const RUNS: usize = 4;
    let s = Setup { depth: Depth::S16K, ..Setup::default() };
    assert!(!s.acq().roll(s.sweep, s.xy) && !s.acq().derive().deep());
    let t16 = FftTake { size: FftSize::K16, source: scope_core::take::FftSource::Ch1 };
    for window in [fft::Window::Hann, fft::Window::Rect, fft::Window::FlatTop] {
        let take = Some(fft::FftRequest::new(t16, window));
        let inline = overlap_16k_inline_spectra(&s, take, window, RUNS);
        assert!(
            inline[1] != inline[2] && inline[2] != inline[3],
            "{window:?} premise: the runs' spectra differ"
        );
        let (mut sh, _ro) = fresh();
        let (mut waits, mut takes_over_pending) = (0usize, 0usize);
        for k in 0..RUNS {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
            let mut m = model(&s);
            overlap_record(&mut m, k);
            let pending = sh.compute_pending();
            assert_eq!(
                pending,
                k >= 2,
                "{window:?} run {k}: the run before left its read-1 compute pending"
            );
            assert_eq!(
                sh.start(
                    &mut m,
                    RunRecord { setup: Some(&s), view: rec },
                    RunReads { fft: take, defer: true, ..Default::default() },
                    0,
                    Holder::TakeLoop
                ),
                Ok(true),
                "run {k}"
            );
            assert_eq!(
                sh.compute_pending(),
                pending,
                "{window:?} run {k}: the start keeps the pending FFT"
            );
            let mut passes = 0usize;
            while sh.active() {
                let step = sh.run.as_ref().map(|r| r.plan.current());
                // CMD_TAKE of this run before the last compute step of the run before
                if passes == 0 {
                    assert!(
                        matches!(step, Some(Step::Take { rewindow: false, .. })),
                        "{window:?} run {k}: {step:?}"
                    );
                    takes_over_pending += usize::from(sh.compute_pending());
                }
                waits += usize::from(sh.pop_waits_for_compute());
                overlap_pass(&mut sh, &mut m, &s, rec, false);
                passes += 1;
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(
                matches!(sh.outcome, Outcome::Spans { .. }),
                "{window:?} run {k}: {:?}",
                sh.outcome
            );
            // run 0: its own result (inline); runs 1..: the run before's (its own read-1 compute is
            // pending)
            let shown = k.saturating_sub(1);
            assert_eq!(sh.compute_pending(), k >= 1, "{window:?} run {k}: read 1 deferred");
            {
                let f = sh.fft();
                let f = f.expect("no FFT result");
                assert_eq!(
                    f.summary.gen, LOOP_GEN,
                    "{window:?} run {k}: the shown result's record generation"
                );
                assert!(
                    f.spectrum() == inline[shown],
                    "{window:?} run {k}: columns + peak of run {shown} = inline"
                );
            }
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        {
            let f = sh.fft();
            let f = f.expect("no last result");
            assert_eq!(f.summary.gen, LOOP_GEN);
            assert!(f.spectrum() == inline[RUNS - 1], "{window:?}: the last result = inline");
            assert_eq!(
                (f.summary.peak_bin, f.summary.peak_code),
                (inline[RUNS - 1].peak_bin, inline[RUNS - 1].peak_code)
            );
        }
        assert_eq!(
            takes_over_pending,
            RUNS - 2,
            "{window:?}: runs 2.. took the record over the pending compute"
        );
        assert!(waits > 0, "{window:?}: the FFT pops waited for the pending compute");
    }
}

/// Unit diagnosis (16K FFT rate run: passes of the tags 10..17 = 2 per run, tag 18 = 0):
/// the b7 fftrate row sends `:FFT:DISPlay` ON, OFF (fft_view_store -> `set_fft_view`, `on` is a
/// restarts key) and then `SHADOW LOOP FFT 16 1 HANN` with the view off. The view restart of
/// `:FFT:DISPlay OFF` must not stay set (no result with a view consumes it): loop runs after it
/// keep / defer as without the view change. Run 0 computes inline (the restart drops nothing to
/// keep), run 1 defers read 1, run 2 starts over that pending compute; 8K alike.
#[test]
fn view_off_restart_does_not_block_the_deferred_take() {
    for (size, depth) in [(FftSize::K16, Depth::S16K), (FftSize::K8, Depth::S8K)] {
        let s = Setup { depth, ..Setup::default() };
        let take = Some(fft::FftRequest::new(
            FftTake { size, source: scope_core::take::FftSource::Ch1 },
            fft::Window::Hann,
        ));
        let (mut sh, _ro) = fresh();
        sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT });
        sh.set_fft_view(&fft::Fft::DEFAULT);
        for k in 0..3usize {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
            let mut m = model(&s);
            overlap_record(&mut m, k);
            assert_eq!(
                sh.compute_pending(),
                k >= 2,
                "{size:?} run {k}: the run before left its compute pending"
            );
            assert_eq!(
                sh.start(
                    &mut m,
                    RunRecord { setup: Some(&s), view: rec },
                    RunReads { fft: take, defer: true, ..Default::default() },
                    0,
                    Holder::TakeLoop
                ),
                Ok(true),
                "{size:?} run {k}"
            );
            assert_eq!(
                sh.run.as_ref().map(|r| r.deferred),
                Some(k >= 1),
                "{size:?} run {k}: deferred take"
            );
            let mut passes = 0usize;
            while sh.active() {
                overlap_pass(&mut sh, &mut m, &s, rec, false);
                passes += 1;
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(
                matches!(sh.outcome, Outcome::Spans { .. }),
                "{size:?} run {k}: {:?}",
                sh.outcome
            );
            assert_eq!(sh.compute_pending(), k >= 1, "{size:?} run {k}: compute deferred");
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        assert_eq!(
            sh.fft().expect("no last result").summary.gen,
            LOOP_GEN,
            "{size:?}: the last run's result published"
        );
        // the view back on restarts the traces again (`on` is a restarts key): the next run is
        // unkeepable
        sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT });
        let rec = RecordView { stopped: true, gen: LOOP_GEN, ..REC };
        let mut m = model(&s);
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: rec },
                RunReads { fft: take, defer: true, ..Default::default() },
                0,
                Holder::TakeLoop
            ),
            Ok(true)
        );
        assert_eq!(
            sh.run.as_ref().map(|r| r.deferred),
            Some(false),
            "{size:?}: the view switch-on run computes inline"
        );
    }
}

/// The sink of a run's decode read, recording what `poll` feeds.
#[derive(Default)]
struct DecodeSpy {
    begun: Vec<(u32, u32)>,
    ones: Vec<u16>,
    pairs: Vec<[u16; 2]>,
    ends: usize,
}

impl DecodeSink for DecodeSpy {
    fn begin(&mut self, take: scope_core::take::DecodeTake, _: u32) {
        self.begun.push((0, take.len));
    }
    fn pops(&mut self, pops: &[u16]) {
        // only the low byte is the code (DecodeSink::pops)
        self.ones.extend(pops.iter().map(|&p| p & 0xFF));
    }
    fn pairs(&mut self, pairs: &[[u16; 2]]) {
        self.pairs.extend_from_slice(pairs);
    }
    fn end(&mut self, skip: u32) {
        assert_eq!(skip, 0);
        self.ends += 1;
    }
}

/// (replaces decode_take `pairs_stay_paired_across_chunk_edges`): a run's two-lane decode read
/// feeds pair k = (A[first + k], B[first + k]) across three Pop step edges (3 x 512 + 200 samples);
/// a one-lane read feeds its lane's samples; one FIFO word holds both channels, so each pops len
/// words; begin / end once per read, Pop steps tagged StepTag::Decode.
#[test]
fn decode_read_pairs_stay_paired_across_step_edges() {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    let (first, len) = (300u32, 3 * u32::from(scope_core::take::TIMING_CHUNK_POPS) + 200);
    let [a, b] = [0, 1].map(|l| record(l).iter().map(|&c| u16::from(c as u8)).collect::<Vec<_>>());
    for lane in [Lane::DecodePairs, Lane::Ch1, Lane::Ch2] {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        let d = scope_core::take::DecodeTake { first, len, lane, live: false };
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads { decode: Some(d), ..Default::default() },
                0,
                Holder::TakeRun
            ),
            Ok(false)
        );
        let mut spy = DecodeSpy::default();
        let (mut passes, mut decode_pops, mut tagged) = (0, 0u32, 0);
        while sh.active() {
            let is_decode = matches!(
                sh.run.as_ref().map(|r| r.plan.current()),
                Some(Step::Pop { purpose: Purpose::Decode, .. })
            );
            assert_eq!(sh.step_tag() == StepTag::Decode, is_decode);
            let before = m.pops;
            sh.poll(&mut m, Some(&s), 0, REC, &mut spy);
            if is_decode {
                decode_pops += m.pops - before;
                tagged += 1;
            }
            passes += 1;
            assert!(passes < 100_000, "run does not end");
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        assert_eq!((spy.begun.as_slice(), spy.ends), (&[(0, len)][..], 1), "{lane:?}");
        assert_eq!(
            tagged,
            len.div_ceil(u32::from(scope_core::take::TIMING_CHUNK_POPS)),
            "{lane:?}"
        );
        let at = |k: usize| first as usize + k;
        if lane == Lane::DecodePairs {
            assert_eq!(decode_pops, len);
            assert!(spy.ones.is_empty());
            assert_eq!(spy.pairs.len(), len as usize);
            for (k, p) in spy.pairs.iter().enumerate() {
                assert_eq!(*p, [a[at(k)], b[at(k)]], "pair {k}");
            }
        } else {
            assert_eq!(decode_pops, len);
            assert!(spy.pairs.is_empty());
            let want: Vec<u16> = (0..len as usize)
                .map(|k| if lane == Lane::Ch1 { a[at(k)] } else { b[at(k)] })
                .collect();
            assert_eq!(spy.ones, want, "{lane:?}");
        }
    }
}

/// A run carrying the FFT take carries no decode read (no Decode step, the sink is never called);
/// the same run without the FFT carries it.
#[test]
fn fft_run_carries_no_decode_read() {
    let s = setup();
    let d = scope_core::take::DecodeTake { first: 0, len: 2000, lane: Lane::Ch1, live: true };
    for (fft, decodes) in
        [(Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)), false), (None, true)]
    {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        let carries = sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads { fft, decode: Some(d), ..Default::default() },
            0,
            Holder::TakeRun,
        );
        assert_eq!(carries, Ok(fft.is_some()));
        let mut spy = DecodeSpy::default();
        let mut passes = 0;
        while sh.active() {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
            } else {
                sh.poll(&mut m, Some(&s), 0, REC, &mut spy);
            }
            passes += 1;
            assert!(passes < 100_000);
        }
        assert_eq!(
            (spy.begun.len(), spy.ends, spy.ones.len()),
            if decodes { (1, 1, 2000) } else { (0, 0, 0) },
            "fft {}",
            fft.is_some()
        );
    }
}

/// Hold uses the take runs' Decode read (no own take path): with the fw's sequence (`want` ->
/// run_take -> start -> poll with the job as sink) run 1 collects the Range, run 2 decodes, run 3
/// carries no Decode step; the list equals the job fed the same window samples directly (= the
/// tag's two-phase list, decode::job test `run_two_equals_two_phase`). UART pattern of
/// decode::patterns at the record's sample rate.
#[test]
fn held_decode_rides_on_the_loop_runs() {
    use scope_core::decode::menu::{BAUDS, DecodeItem};
    use scope_core::decode::{
        self,
        job::{DecodeJob, Phase},
    };
    let mut s = Setup { tb: Tb::Ms1, ..setup() };
    (s.ch[0].on, s.ch[1].on) = (true, false);
    let rate = (s.acq().derive().rate_milli_sps() / 1000) as u32;
    let code =
        (0..BAUDS.len()).rev().find(|&c| rate / BAUDS[c] >= 8).expect("a baud the rate samples")
            as u8;
    let o = DecodeItem::Baud.put(DecodeItem::Decode.put(decode::menu::DEFAULT, 1), code);
    let spb = (rate / BAUDS[code as usize]) as usize;
    let pat = &scope_core::decode::patterns::PATTERNS[0];
    let lane0: Vec<i8> = (0..65536)
        .map(|k| if pat.level(k / spb % pat.nbits as usize) { 50 } else { -50 })
        .collect();
    let feed: Vec<u16> = lane0.iter().map(|&c| u16::from(c as u8)).collect();
    let k = decode::job::want(o, false, Some(&s), &REC, |_| true).expect("held key");
    assert!(!k.live());
    // the reference: the job fed the window's samples directly, two held runs
    let mut direct = DecodeJob::new();
    while let Some(t) = direct.run_take(Some(k), 0, false) {
        direct.run_begin(t, 0);
        direct.feed(&feed[t.first as usize..(t.first + t.len) as usize]);
        direct.run_end(0, 0);
    }
    let want: Vec<_> = direct.entries().0.to_vec();
    assert!(!want.is_empty(), "the window holds UART bytes (rate {rate}, {spb} samples/bit)");
    let mut job = DecodeJob::new();
    for run in 0..3 {
        let (mut sh, _ro) = fresh();
        let mut m = model_of(&s, [&lane0, &record(1)]);
        let d = job.run_take(Some(k), 0, false);
        assert_eq!(d.is_some(), run < 2, "run {run}");
        assert_eq!(
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads { decode: d, ..Default::default() },
                0,
                Holder::TakeLoop
            ),
            Ok(false)
        );
        let mut steps = 0;
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, REC, &mut job);
            steps += 1;
            assert!(steps < 100_000);
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        let phase = [Phase::Range, Phase::Done, Phase::Done][run];
        assert_eq!(job.phase(), phase, "run {run}");
    }
    assert_eq!(job.entries().0, &want[..]);
}

/// A 32K roll of a UART pattern on CH1, for the decode of a record written in part.
struct UartRoll {
    /// The window at the start of the record, panned to its oldest samples: 30000 of the 32768.
    setup: Setup,
    options: scope_core::decode::menu::DecodeOptions,
    lane: Vec<i8>,
}

impl UartRoll {
    fn new() -> UartRoll {
        UartRoll::on(scope_core::acq::ROLL_FROM_TB)
    }

    /// The pattern recorded at the timebase `tb` (a roll at ROLL_FROM_TB or slower, else a deep
    /// record).
    fn on(tb: Tb) -> UartRoll {
        use scope_core::decode::{
            self,
            menu::{BAUDS, DecodeItem},
        };
        let setup = Setup { depth: Depth::K32, tb, ..setup() };
        let oldest = scope_core::window::Window::h_range_ps(&setup.acq()).1;
        let setup = Setup { h_pos_ps: oldest, ..setup };
        let rate = (setup.acq().derive().rate_milli_sps() / 1000) as u32;
        let code = (0..BAUDS.len())
            .rev()
            .find(|&c| rate / BAUDS[c] >= 8)
            .expect("a baud the rate samples");
        let options =
            DecodeItem::Baud.put(DecodeItem::Decode.put(decode::menu::DEFAULT, 1), code as u8);
        let spb = (rate / BAUDS[code]) as usize;
        let pat = &decode::patterns::PATTERNS[0];
        let lane = (0..65536)
            .map(|k| if pat.level(k / spb % pat.nbits as usize) { 50 } else { -50 })
            .collect();
        UartRoll { setup, options, lane }
    }

    fn key(&self, s: &Setup, rec: &RecordView, held: bool) -> scope_core::decode::job::Key {
        scope_core::decode::job::want(self.options, false, Some(s), rec, |_| held).expect("a key")
    }

    /// One take run at `ms` with the decode read `read`; the newest `written` samples of the record
    /// are written.
    fn take_run(
        &self,
        s: &Setup,
        written: u16,
        read: Option<scope_core::take::DecodeTake>,
        ms: u32,
        job: &mut scope_core::decode::job::DecodeJob,
    ) {
        let (mut sh, _ro) = fresh();
        let mut m = model_of(s, [&self.lane, &record(1)]);
        m.live.as_mut().expect("the roll record").length = written;
        let started = sh.start(
            &mut m,
            RunRecord { setup: Some(s), view: REC },
            RunReads { decode: read, ..Default::default() },
            ms,
            Holder::TakeLoop,
        );
        assert_eq!(started, Ok(false));
        let mut steps = 0;
        while sh.active() {
            sh.poll(&mut m, Some(s), ms, REC, job);
            steps += 1;
            assert!(steps < 100_000);
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    }
}

impl UartRoll {
    /// One loop run on the held record of generation `gen` of `s` with `written` samples (a roll:
    /// the newest of the ring; else the first of a cut deep record), as the fw loop starts it: the
    /// FFT take of the size asked, the decode read of `job` and `defer`. Returns what `start`
    /// answered (true = the run carries the FFT take) and whether the run ended with an FFT result.
    fn loop_run(
        &self,
        sh: &mut TakeRunner,
        s: &Setup,
        gen: u32,
        written: u16,
        (size, defer): (FftSize, bool),
        job: &mut scope_core::decode::job::DecodeJob,
    ) -> (bool, bool) {
        let rec = RecordView { gen, ..REC };
        let mut m = model_of(s, [&self.lane, &record(1)]);
        match m.live.as_mut() {
            Some(live) => live.length = written,
            None => m.records[0].length = written,
        }
        let key = self.key(s, &rec, true);
        let take = fft::FftRequest::new(
            FftTake { size, source: scope_core::take::FftSource::Ch1 },
            fft::Window::Hann,
        );
        let started = sh
            .start(
                &mut m,
                RunRecord { setup: Some(s), view: rec },
                RunReads {
                    fft: Some(take),
                    decode: job.run_take(Some(key), 0, false),
                    defer,
                    ..Default::default()
                },
                0,
                Holder::TakeLoop,
            )
            .expect("a held record starts");
        let mut steps = 0;
        while sh.active() || sh.compute_pending() {
            if sh.compute_pending() && !sh.active() {
                sh.compute_step(Some(s));
            } else {
                sh.poll(&mut m, Some(s), 0, rec, job);
            }
            steps += 1;
            assert!(steps < 1_000_000);
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        (started, sh.fft().is_some())
    }
}

/// A held roll stopped after 1000 samples, FFT view and decode on: the FFT take of 8K or 16K finds
/// too few samples in the first runs (the FFT is dropped), then no later run carries it, so the
/// decode gets its reads and ends with the frames of the written part. Also a cut deep record.
#[test]
fn held_record_too_short_for_the_fft_lets_the_decode_read() {
    use scope_core::decode::job::{DecodeJob, Phase};
    let roll = UartRoll::new();
    let newest = scope_core::window::Window::roll_range_ps(&roll.setup.acq()).0;
    for defer in [false, true] {
        let s = Setup { h_pos_ps: newest, ..roll.setup };
        let (mut sh, _ro) = fresh();
        let mut job = DecodeJob::new();
        // (size asked, the run carries the FFT take): 16K, then 8K, both dropped; no take after
        let asks = [
            (FftSize::K16, true),
            (FftSize::K8, true),
            (FftSize::K16, false),
            (FftSize::K8, false),
            (FftSize::K16, false),
            (FftSize::K8, false),
        ];
        for (run, (size, carries)) in asks.into_iter().enumerate() {
            let got = roll.loop_run(&mut sh, &s, REC.gen, 1000, (size, defer), &mut job);
            assert_eq!(got, (carries, false), "defer {defer} run {run}: no FFT result");
        }
        assert_eq!(job.phase(), Phase::Done, "defer {defer}");
        assert!(!job.entries().0.is_empty(), "defer {defer}: the frames of the written part");
    }
    // a cut deep record: the same, its written part below N
    let cut = UartRoll::on(scope_core::acq::ROLL_FROM_TB.faster());
    let s = Setup { h_pos_ps: 0, ..cut.setup };
    assert!(cut.setup.acq().derive().deep() && !cut.setup.acq().roll(s.sweep, s.xy));
    let (mut sh, _ro) = fresh();
    let mut job = DecodeJob::new();
    for (run, carries) in [true, false, false, false].into_iter().enumerate() {
        let got = cut.loop_run(&mut sh, &s, REC.gen, 1000, (FftSize::K8, false), &mut job);
        assert_eq!(got, (carries, false), "cut deep run {run}");
    }
    assert_eq!(job.phase(), Phase::Done, "cut deep");
}

/// The dropped FFT take of a held record binds that record only, and an N the record can hold: a
/// new generation with N samples written gets its spectrum, and an 8K take after a dropped 16K gets
/// its spectrum when 8K are written.
#[test]
fn fft_dropped_for_a_held_record_does_not_bind_another_record() {
    use scope_core::decode::job::DecodeJob;
    let roll = UartRoll::new();
    let newest = scope_core::window::Window::roll_range_ps(&roll.setup.acq()).0;
    let s = Setup { h_pos_ps: newest, ..roll.setup };
    let (mut sh, _ro) = fresh();
    let mut job = DecodeJob::new();
    let run = |sh: &mut TakeRunner, job: &mut DecodeJob, gen, written, size| {
        roll.loop_run(sh, &s, gen, written, (size, false), job)
    };
    // generation 7: 16K dropped (and 8K asked at 1000 samples too), nothing more carried
    assert_eq!(run(&mut sh, &mut job, 7, 1000, FftSize::K16), (true, false));
    assert_eq!(run(&mut sh, &mut job, 7, 1000, FftSize::K16), (false, false));
    // the label's reason follows the dropped take: the held roll record of generation 7 has no
    // spectrum of the view's N (K16 or K8: the skipped N is the smaller one asked, 8K here), a
    // record of another generation is not told
    let view =
        scope_core::fft::Fft { on: true, size: scope_core::fft::Size::K16, ..Default::default() };
    sh.set_fft_view(&view);
    assert!(sh.fft_lacks_record(&s, &REC), "N 16384 at 1000 samples");
    let other = RecordView { gen: REC.gen + 1, ..REC };
    assert!(!sh.fft_lacks_record(&s, &other), "another record");
    let small = scope_core::fft::Fft { size: scope_core::fft::Size::K1, ..view };
    sh.set_fft_view(&small);
    assert!(!sh.fft_lacks_record(&s, &REC), "an N below the skipped one is still tried");
    sh.set_fft_view(&view);
    // generation 8 with N samples: its spectrum
    assert_eq!(run(&mut sh, &mut job, 8, 16384, FftSize::K16), (true, true));
    assert!(!sh.fft_lacks_record(&s, &RecordView { gen: 8, ..REC }), "a spectrum shows");
    // generation 9: 16K dropped at 9000 samples; 8K asked at 9000 samples: its spectrum
    assert_eq!(run(&mut sh, &mut job, 9, 9000, FftSize::K16), (true, false));
    assert_eq!(run(&mut sh, &mut job, 9, 9000, FftSize::K8), (true, true));
    // a 16K ask of the generation is left out again (the 8K result is not its own)
    assert_eq!(run(&mut sh, &mut job, 9, 9000, FftSize::K16), (false, false));
}

/// The event list of a held record whose trigger lies outside the pan range of a centred record: a
/// pan to a later frame reads the same samples again, so every entry keeps its time from the
/// trigger. 99 UART frames at 9600 Bd from the trigger on, 10 ms/div, 50 kSa/s.
#[test]
fn a_pan_of_a_held_record_keeps_the_event_list_times() {
    use scope_core::decode::{
        job::{DecodeJob, Key},
        menu::{BAUDS, DEFAULT, DecodeItem},
        table::time_ps,
    };
    const BAUD: usize = 9600;
    let ps_per_div = Tb::Ms10.ns() as i64 * 1000;
    let started = Setup { tb: Tb::Ms10, h_pos_ps: -870 * ps_per_div / 100, ..setup() };
    let acq = started.acq();
    let d = acq.derive();
    let rate = (d.rate_milli_sps() / 1000) as usize;
    assert_eq!((rate, acq.split != 0), (50_000, true));
    let level = |k: usize| {
        let Some(after) = k.checked_sub(d.trig_sample as usize) else { return true };
        let bit = after * BAUD / rate;
        // start bit, 8 data bits from the least significant on, stop bit
        bit >= 99 * 10 || (((bit / 10 * 37 % 256) << 1) | 0x200) >> (bit % 10) & 1 != 0
    };
    let lane: Vec<i8> = (0..65536).map(|k| if level(k) { 50 } else { -50 }).collect();
    let baud = BAUDS.iter().position(|&b| b as usize == BAUD).expect("a baud of the menu") as u8;
    let options = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), baud);
    let rec = RecordView { split: acq.split_i16(), ..REC };
    // the times of the first list page of the record shown with `s`
    let list = |s: &Setup| -> Vec<i64> {
        let win = scope_core::setup::display_window(s, &rec);
        let key = Key::new(rec.gen, options, win, rate as u32).listing(s.depth);
        let mut m = model_of(&started, [&lane, &record(1)]);
        let (mut sh, _ro) = fresh();
        let mut job = DecodeJob::new();
        while let Some(read) = job.run_take(Some(key), 0, false) {
            let reads = RunReads { decode: Some(read), ..Default::default() };
            let run = RunRecord { setup: Some(s), view: rec };
            assert_eq!(sh.start(&mut m, run, reads, 0, Holder::TakeLoop), Ok(false));
            while sh.active() {
                sh.poll(&mut m, Some(s), 0, rec, &mut job);
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        }
        let page = job.remote_page(Some(0)).expect("the list is done");
        assert_eq!(page.total, 99);
        let time = |start| time_ps(page.offset + start, d.trig_sample, page.rate_milli_sps);
        page.entries.iter().map(|e| time(e.start)).collect()
    };
    let times = list(&started);
    assert_eq!(times[0], 0, "the first frame triggered");
    // frame 65 to the screen centre
    let to = Setup { h_pos_ps: -66_680_000_000, ..started };
    let h_pos_ps = crate::start::pan(&started, &to, true, &rec).expect("a held record pans");
    assert_eq!(h_pos_ps, to.h_pos_ps, "inside the pan range");
    assert_eq!(list(&to), times);
}

/// A held roll that was stopped after 1000 of its 32K samples, decode on: a window before the
/// written part ends the decode with an empty list in one run, and no later run reads for it. The
/// window over the written part (panned there) then decodes that part.
#[test]
fn held_decode_of_an_unwritten_window_ends_empty() {
    use scope_core::decode::job::{DecodeJob, Phase};
    let roll = UartRoll::new();
    let oldest = roll.setup.h_pos_ps;
    let newest = scope_core::window::Window::roll_range_ps(&roll.setup.acq()).0;
    let mut job = DecodeJob::new();
    // (window position, runs with a decode read, the list is empty)
    for (h_pos_ps, reads, empty) in [(oldest, 1, true), (newest, 2, false), (oldest, 1, true)] {
        let s = Setup { h_pos_ps, ..roll.setup };
        let key = roll.key(&s, &REC, true);
        assert!(!key.live());
        let shown = scope_core::setup::display_window(&s, &REC);
        assert_eq!(shown.first() + 30000 <= 32768 - 1000, empty, "{shown:?}");
        for run in 0..4 {
            let read = job.run_take(Some(key), 0, false);
            assert_eq!(read.is_some(), run < reads, "h_pos {h_pos_ps} run {run}");
            roll.take_run(&s, 1000, read, 0, &mut job);
            assert_eq!(job.phase() == Phase::Done, run + 1 >= reads, "h_pos {h_pos_ps} run {run}");
        }
        assert_eq!(job.entries().0.is_empty(), empty, "h_pos {h_pos_ps}");
        let page = job.remote_page(Some(0)).expect("the decode is done");
        assert_eq!((page.entries.is_empty(), page.total == 0), (empty, empty), "h_pos {h_pos_ps}");
    }
}

/// A live key keeps the thresholds of the last record. A new record with nothing written in the
/// window yet ends its decode with an empty list all the same, the entries of the last record go,
/// and the next read waits for its period.
#[test]
fn live_decode_of_an_unwritten_window_ends_empty() {
    use scope_core::decode::job::{DecodeJob, LIVE_PERIOD_MS, Phase};
    let roll = UartRoll::new();
    let s = roll.setup;
    let mut job = DecodeJob::new();
    // (written samples, phase after the run, live decodes done, the shown list is empty)
    let records = [
        (32000, Phase::Range, 0, true),
        (32000, Phase::Done, 1, false),
        (1000, Phase::Done, 2, true),
    ];
    for (gen, (written, phase, done, empty)) in (REC.gen..).zip(records) {
        let ms = gen.wrapping_sub(REC.gen) * LIVE_PERIOD_MS;
        let key = roll.key(&s, &RecordView { gen, ..REC }, false);
        assert!(key.live());
        let read = job.run_take(Some(key), ms, false);
        assert!(read.is_some(), "record {gen}");
        roll.take_run(&s, written, read, ms, &mut job);
        assert_eq!((job.phase(), job.live_stats(ms).0), (phase, done), "record {gen}");
        assert_eq!(job.entries().0.is_empty(), empty, "record {gen}");
        assert_eq!(job.run_take(Some(key), ms + LIVE_PERIOD_MS - 1, false), None, "record {gen}");
    }
}

/// The rows of the written part (TAKE_LEN, TAKE_START, TAKE_REF) hold their value from the grant
/// on, so a run reads them once, at the display take's READY, though it reads the record again for
/// measure and FFT (re-windows of the same claim). A whole record reads none of them.
#[test]
fn part_registers_read_once_per_run() {
    let roll_tb = scope_core::acq::ROLL_FROM_TB;
    let roll = Setup { depth: Depth::K32, tb: roll_tb, ..Setup::default() };
    let cut = Setup { depth: Depth::K32, tb: roll_tb.faster(), ..Setup::default() };
    let whole = setup();
    assert!(roll.acq().roll(roll.sweep, roll.xy), "a roll record");
    assert!(
        cut.acq().derive().deep() && !cut.acq().roll(cut.sweep, cut.xy),
        "a non-roll deep record"
    );
    for (name, s, want) in [("roll", roll, 1), ("cut", cut, 1), ("whole", whole, 0)] {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        let mut m = model(&s);
        let carries = sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads {
                fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
                ..Default::default()
            },
            0,
            scope_core::readout::Holder::TakeRun,
        );
        assert_eq!(carries, Ok(true), "{name}");
        run(&mut sh, &mut m, &s);
        let takes = m
            .log()
            .iter()
            .filter(|&&(k, reg, _)| k == 'w' && reg == regs::addr::CMD_REWINDOW)
            .count();
        assert!(takes >= 1, "{name}: the run re-windows its claim for the later reads ({takes})");
        for row in [regs::addr::TAKE_LEN, regs::addr::TAKE_START, regs::addr::TAKE_REF] {
            assert_eq!(m.reads_of(row), want, "{name}: reads of row {row:#x} in one run");
        }
    }
}

/// The share of finished frames dropped (never uploaded) over back-to-back loop runs, in the fw
/// pass order (fw pass::take_run: up to `steps` plan steps, the span upload, the next run's start),
/// the span port taking a swap every `lcd` passes. Returns (dropped, uploaded).
fn loop_drops(math: bool, steps: usize, lcd: usize) -> (u32, u32) {
    let s = Tb::ALL
        .into_iter()
        .take_while(|&tb| tb < scope_core::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| {
            !s.acq().roll(s.sweep, s.xy)
                && scope_core::setup::display_window(s, &REC).mode == scope_core::window::Mode::Pass
        })
        .expect("a PASS timebase");
    let held = || model(&s);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(u8::from(math)), [1, 1], false);
    let mut port = crate::span_port::SpanPort::bus();
    let mut m = held();
    let (mut dropped, mut uploaded) = (0, 0);
    sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads::default(),
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    for pass in 0..400 {
        for _ in 0..steps {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
            } else if !sh.poll(&mut m, Some(&s), 0, REC, &mut ()) {
                break;
            }
        }
        uploaded += u32::from(sh.upload_spans(&mut port, true).uploaded);
        dropped += sh.take_span_drops();
        if !sh.active() {
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
            m = held();
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: REC },
                RunReads::default(),
                0,
                scope_core::readout::Holder::TakeRun,
            )
            .unwrap();
        }
        if pass % lcd == lcd - 1 {
            port.frame();
        }
    }
    assert_eq!((port.pending_writes, port.overruns), (0, 0));
    (dropped, uploaded)
}

/// A swap that never clears (STATUS [6] stuck at 1): the Math run that waits for the owed frame
/// ends with a failure at the READY deadline counted from its READY, and releases its record; once
/// the swap clears the next run draws again.
#[test]
fn math_run_ends_when_the_swap_never_clears() {
    let s = Tb::ALL
        .into_iter()
        .take_while(|&tb| tb < scope_core::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| {
            !s.acq().roll(s.sweep, s.xy)
                && scope_core::setup::display_window(s, &REC).mode == scope_core::window::Mode::Pass
        })
        .expect("a PASS timebase");
    let held = || model(&s);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(1), [1, 1], false);
    let mut port = crate::span_port::SpanPort::bus();
    // one run in passes of 1 ms from `t0`: up to 8 plan steps, then the span upload; returns (last
    // ms, record releases)
    let one_run = |sh: &mut TakeRunner<'static>,
                   port: &mut fpga_model::RegFile<crate::span_port::SpanPort>,
                   t0: u32| {
        let mut m = held();
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            t0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        let mut ms = t0;
        while sh.active() {
            for _ in 0..8 {
                if !sh.poll(&mut m, Some(&s), ms, REC, &mut ()) {
                    break;
                }
            }
            sh.upload_spans(&mut *port, true);
            ms += 1;
            assert!(ms - t0 < 100_000, "the run does not end");
        }
        (ms - 1, m.log().iter().filter(|a| a.0 == 'w' && a.1 == regs::addr::CMD_RELEASE).count())
    };
    // no LCD frame start: run 1 is uploaded, its swap stays pending; run 2 stays owed
    for _ in 0..2 {
        one_run(&mut sh, &mut port, 0);
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    }
    let deadline = s.acq().ready_deadline_ms();
    let (end, releases) = one_run(&mut sh, &mut port, 1000);
    assert_eq!(sh.outcome, Outcome::Failed(Fail::SpanSwap));
    assert!(
        (deadline..deadline + 5).contains(&(end - 1000)),
        "ended after {} ms, deadline {deadline} ms",
        end - 1000
    );
    assert!(releases >= 1, "the record is released");
    assert_eq!(port.pending_writes, 0);
    port.frame();
    sh.upload_spans(&mut port, true); // the owed frame of run 2
    // the failed run 3 took nothing off the screen: trace and setup shown are those of run 2
    assert!(!sh.spans_owed() && sh.shown_all_valid());
    assert_eq!(sh.shown_setup(), Some(&s));
    assert!(sh.shown_spans()[0].iter().any(|c| *c != scope_core::spans::EMPTY));
    one_run(&mut sh, &mut port, 9000);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
}

/// A Math run (owner of span lane 2) drops no more of the finished frames than the same runs with
/// Math off: its lane-2 read waits until the owed frame is uploaded (`FrameUpload::cur_with_lane2`
/// None) instead of dropping it. Over several pass / LCD-frame ratios.
#[test]
fn math_drop_share_not_above_math_off() {
    for (steps, lcd) in [(1, 3), (2, 4), (3, 7), (4, 16), (6, 24), (8, 40)] {
        let (on, off) = (loop_drops(true, steps, lcd), loop_drops(false, steps, lcd));
        let share = |(d, u): (u32, u32)| f64::from(d) / f64::from(d + u);
        std::eprintln!(
            "steps {steps} lcd {lcd}: Math on {on:?} share {:.3}, Math off {off:?} share {:.3}",
            share(on),
            share(off)
        );
        assert!(on.1 > 0 && off.1 > 0, "frames uploaded");
        assert!(share(on) <= share(off), "Math on drops {on:?} vs Math off {off:?}");
    }
}

/// The clock of `ready_waits_count_per_take_kind`: set by the test between polls (a fake counter
/// that only that test reads).
static READY_CLOCK: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn ready_clock() -> u32 {
    READY_CLOCK.load(core::sync::atomic::Ordering::Relaxed)
}

/// `ready_cycles`: the run's first take (CMD_TAKE) and its re-windows (CMD_REWINDOW) are counted
/// apart. The model's READY is immediate, the clock advances 100 cycles between a take write and
/// its READY poll (+300 for the second poll of the take of a re-window so the kinds differ), the
/// first wait 100.
#[test]
fn ready_waits_count_per_take_kind() {
    use core::sync::atomic::Ordering::Relaxed;
    let s = setup();
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), ready_clock);
    let mut m = model(&s);
    assert_eq!(sh.ready_cycles(), [ReadyKind::default(); 2]);
    READY_CLOCK.store(1000, Relaxed);
    let carries = sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads {
            fft: Some(fft::FftRequest::new(FFT8K, fft::Window::Hann)),
            ..Default::default()
        },
        0,
        scope_core::readout::Holder::TakeRun,
    );
    assert_eq!(carries, Ok(true));
    // a take step (cycles read at the write) is followed by its WaitReady poll: tick before that
    // poll, by the take kind
    let mut takes = [0u32; 2];
    let mut passes = 0;
    while sh.active() {
        let before = sh.ready_cycles();
        if sh.compute_pending() {
            sh.compute_step(Some(&s));
        } else {
            // the poll that writes a take is followed by one that sees READY: the first take waits
            // 100, a re-window 400
            let at = READY_CLOCK.load(Relaxed);
            sh.poll(&mut m, Some(&s), 0, REC, &mut ());
            let after = sh.ready_cycles();
            for k in 0..2 {
                takes[k] += (after[k].n - before[k].n) as u32;
            }
            // the next READY poll sees the clock advanced by this take's kind (known once the take
            // is written)
            let rewin = sh.res.times.start_rewin;
            READY_CLOCK.store(at + if rewin { 400 } else { 100 }, Relaxed);
        }
        passes += 1;
        assert!(passes < 100_000, "run does not end");
    }
    let [first, rewin] = sh.ready_cycles();
    assert_eq!((first.n, first.sum_cyc, first.max_cyc), (1, 100, 100), "{first:?}");
    assert!(
        rewin.n >= 1 && rewin.sum_cyc == 400 * u64::from(rewin.n) && rewin.max_cyc == 400,
        "{rewin:?}"
    );
    assert_eq!(takes, [1, rewin.n]);
    // LOOP CLEAR
    sh.clear_step_times();
    assert_eq!(sh.ready_cycles(), [ReadyKind::default(); 2]);
}

/// `ready_cycles` of a deep record stopped before its trigger: the window is placed again from the
/// end, and the second READY wait of the first take is that re-window's, not another first take.
#[test]
fn ready_of_an_untriggered_record_counts_one_first_take() {
    let s = Setup { depth: Depth::K32, ..Setup::default() };
    let acq = s.acq();
    assert!(
        acq.derive().deep()
            && !acq.roll(s.sweep, s.xy)
            && !acq.derive().regs.single()
            && !acq.derive().peak_active()
    );
    let codes = vec![5i8; 20_000];
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        acq.derive().regs.ring_log2(),
        START,
        [&codes, &codes],
        None,
    );
    let mut m = fpga_model::RegFile::with(fpga_model::Take::held(
        vec![record],
        regs::status::STOPPED | regs::status::DONE_ANY,
    ));
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    assert!(
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun
        )
        .is_ok()
    );
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    let [first, rewin] = sh.ready_cycles();
    assert_eq!(first.n, 1, "{rewin:?}");
    assert!(rewin.n >= 1);
}

/// K16 measure thinning (scope_core::take::Config::meas_age): loop runs with a 16K FFT take measure
/// at most one lane, the one whose published value is >= scope_core::take::MEAS_RENEW_MS old (by
/// poll's ms at the publishing Done), and the published result carries the other lane's last values
/// (same setup); a new setup carries nothing. Pops per run: the FFT lane (CH1, levels shared with
/// FFT read 0) adds its Timing read, CH2 its levels + Timing reads.
#[test]
fn k16_runs_measure_one_due_lane_and_carry_the_other() {
    let s = Setup { depth: Depth::S16K, ..two_lane_setup() };
    let k16 = Some(fft::FftRequest::new(
        FftTake { size: FftSize::K16, source: scope_core::take::FftSource::Ch1 },
        fft::Window::Hann,
    ));
    let (mut sh, _ro) = fresh();
    let mut run_of = |s: &Setup, ms: u32, rec: RecordView| -> (LatestMeas, u32) {
        let mut m = model(s);
        sh.start(
            &mut m,
            RunRecord { setup: Some(s), view: rec },
            RunReads { fft: k16, defer: true, ..Default::default() },
            ms,
            Holder::TakeLoop,
        )
        .expect("start");
        while sh.active() {
            // The run before's deferred read-1 compute runs while this run's FFT pops wait (fw
            // loop)
            if sh.pop_waits_for_compute() {
                sh.compute_step(Some(s));
            } else {
                sh.poll(&mut m, Some(s), ms, rec, &mut ());
            }
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        (*sh.latest_meas(Some(s), rec).expect("published"), m.pops)
    };
    let mut run = |s: &Setup, ms: u32| run_of(s, ms, LIVE);
    let has = |l: &LatestMeas| l.ch.map(|c| c.levels.is_some() && c.timing.is_some());
    let same = |a: &RunMeas, b: &RunMeas| format!("{a:?}") == format!("{b:?}");
    let n = u32::from(FftSize::K16.n());
    // no published value yet: slot 0 (the tie goes to the lower slot), CH2 empty
    let (r1, p1) = run(&s, 0);
    assert_eq!(has(&r1), [true, false]);
    assert_eq!(r1.seq, 1);
    // CH2 has none: due; CH1 carried
    let (r2, p2) = run(&s, 100);
    assert_eq!(has(&r2), [true, true]);
    assert!(same(&r2.ch[0], &r1.ch[0]));
    // nothing due (0: 200 ms, 1: 100 ms old): no measure read, both carried, still a new publish
    let (r3, p3) = run(&s, 200);
    assert!(same(&r3.ch[0], &r2.ch[0]) && same(&r3.ch[1], &r2.ch[1]) && r3.seq == r2.seq);
    // A publish of a measured lane takes a new seq (autoset / self-cal count it), a carry-only
    // keeps it
    assert_eq!((r2.seq, r3.seq), (2, 2));
    assert_eq!(
        (p1 - p3, p2 - p3),
        (n, 2 * n),
        "CH1 Timing only (levels shared), CH2 levels + Timing"
    );
    // 600: CH1 600 ms old, CH2 500: both due, the older first; then CH2 (turns)
    assert_eq!(run(&s, 600).1 - p3, n);
    assert_eq!(run(&s, 650).1 - p3, 2 * n);
    assert_eq!(run(&s, 700).1, p3);
    // a new setup (trigger level): no carried value, slot 0 first
    let s32 = Setup { trig_level_px: s.trig_level_px + 10, ..s };
    let (r4, _) = run(&s32, 800);
    assert_eq!(has(&r4), [true, false]);
    assert!(r4.seq > r3.seq);
    // another record (a second Single, a segment pick) with the same setup: no value of the record
    // before
    let other = RecordView { gen: LIVE.gen + 1, ..LIVE };
    let (r5, _) = run_of(&s32, 850, LIVE);
    assert_eq!(has(&r5), [true, true]);
    let (r6, _) = run_of(&s32, 900, other);
    assert_eq!(has(&r6), [true, false]);
    assert_eq!(has(&run_of(&s32, 910, other).0), [true, true]);
}

/// Measure Source Math over runs with an FFT take: the published value of the Math stream is of the
/// Math choice it was measured with, so the first run after a change measures again; the same
/// choice carries it until it is due. The values of the channels go on over a change.
#[test]
fn a_changed_math_choice_measures_math_again() {
    let s = setup();
    let mut m = tone_model(&s, 100, 50.0);
    let take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };
    let fft = Some(fft::FftRequest::new(take, fft::Window::Hann));
    let mut run_of = |sh: &mut TakeRunner, op: u8, probe: [u16; 2], ms: u32, math: bool| {
        sh.set_math(OpChoice::of(op), probe, math);
        let rec = RunRecord { setup: Some(&s), view: LIVE };
        let reads = RunReads { fft, ..Default::default() };
        sh.start(&mut m, rec, reads, ms, Holder::TakeRun).expect("start");
        while sh.active() {
            sh.poll(&mut m, Some(&s), ms, LIVE, &mut ());
        }
        sh.upload_spans(&mut m, true);
        let l = sh.latest_meas(Some(&s), LIVE).expect("published");
        assert_eq!(l.math_source, math);
        let shown = if math { vec![l.math.run] } else { l.ch.to_vec() };
        (l.seq, shown.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>())
    };
    let new = || TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let mut sh = new();
    run_of(&mut sh, 3, [1, 1], 0, false);
    let channels = run_of(&mut sh, 3, [1, 1], 0, false);
    assert_eq!(run_of(&mut sh, 1, [1, 1], 10, false), channels, "CH1 / CH2: carried");
    // the runs of an FFT take one lane each: CH1, CH2, then Math, which is measured at the third
    let mut sh = new();
    let mut first = (0, vec![]);
    for _ in 0..3 {
        first = run_of(&mut sh, 3, [1, 1], 0, true);
    }
    assert_eq!(first.0, 1, "Math measured once");
    assert_eq!(run_of(&mut sh, 3, [1, 1], 10, true), first, "the same choice: carried, not due");
    for (seq, op, probe, ms) in [(2, 1, [1, 1], 20), (3, 1, [10, 1], 30)] {
        let changed = run_of(&mut sh, op, probe, ms, true);
        let (mut fresh, mut alone) = (new(), (0, vec![]));
        for _ in 0..3 {
            alone = run_of(&mut fresh, op, probe, ms, true);
        }
        assert_eq!(changed, (seq, alone.1), "choice {op} {probe:?}");
    }
}

/// The power values are of a run that measured Math and both channels, and stay until the next such
/// run; with an FFT take, whose runs measure one lane each, until Math ends the turns of a signal
/// that stood still. A clipped product or another Math choice takes them away at once.
#[test]
fn the_power_values_are_of_one_signal() {
    let s = setup();
    let (mut big, mut small) = (tone_model(&s, 100, 50.0), tone_model(&s, 100, 25.0));
    let mut clipped = tone_model(&s, 100, 100.0);
    let take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };
    let fft = Some(fft::FftRequest::new(take, fft::Window::Hann));
    let (mut sh, _ro) = fresh();
    let choice = |sh: &mut TakeRunner, op| sh.set_math(OpChoice::of(op), [1, 1], true);
    choice(&mut sh, 3);
    let run = |sh: &mut TakeRunner, m: &mut Model, ms: u32, fft| -> LatestMeas {
        let rec = RunRecord { setup: Some(&s), view: LIVE };
        let reads = RunReads { fft, ..Default::default() };
        sh.start(&mut *m, rec, reads, ms, Holder::TakeRun).expect("start");
        while sh.active() {
            sh.poll(&mut *m, Some(&s), ms, LIVE, &mut ());
        }
        sh.upload_spans(&mut *m, true);
        *sh.latest_meas(Some(&s), LIVE).expect("published")
    };
    let own = |l: &LatestMeas| l.math.run.levels.map(|m| m.mean_milli(0));
    let mean = |l: &LatestMeas| l.math.power.map(|p| p.mean);
    let first = run(&mut sh, &mut big, 0, None);
    assert!(mean(&first).is_some() && mean(&first) == own(&first));
    let between = run(&mut sh, &mut small, 20, None);
    assert_ne!(own(&between), own(&first), "Math is measured in every run");
    assert_eq!(between.math.power, first.math.power);
    let whole = run(&mut sh, &mut small, 600, None);
    assert_eq!(whole.math.power.map(|p| (p.mean, p.seq)), own(&between).map(|m| (m, whole.seq)));
    let after = run(&mut sh, &mut small, 620, None);
    assert_eq!(after.math.power, whole.math.power, "not measured again");
    let over = run(&mut sh, &mut clipped, 640, None);
    assert_eq!(over.math.power, None, "a clipped product");
    let turns = |sh: &mut TakeRunner, m: &mut Model, ms: u32| {
        [0, 10, 20].map(|at| run(sh, m, ms + at, fft).math.power)
    };
    assert_eq!(turns(&mut sh, &mut big, 1200), [None; 3], "no Math result to compare with");
    let steady = turns(&mut sh, &mut big, 1800);
    assert_eq!((steady[0], steady[1], steady[2].map(|p| p.mean)), (None, None, own(&first)));
    assert_eq!(turns(&mut sh, &mut small, 2400), [steady[2]; 3], "the signal has changed");
    let again = turns(&mut sh, &mut small, 3000);
    assert_eq!((again[0], again[1]), (steady[2], steady[2]));
    assert_eq!(again[2].map(|p| p.mean), own(&whole), "steady again");
    choice(&mut sh, 1);
    assert!(sh.latest_meas(Some(&s), LIVE).unwrap().math.power.is_none(), "another choice");
}

/// Beside an FFT take a clipped channel takes the power values away with its own run, and they come
/// back only from whole results of one signal.
#[test]
fn a_clipped_channel_beside_an_fft_takes_the_power_values_away() {
    let s = setup();
    let (mut whole, mut clipped) = (tone_model(&s, 100, 50.0), tone_model(&s, 100, 150.0));
    let (mut sh, _ro) = fresh();
    let mut run = spaced_runs(&s, &mut sh);
    let mut has = |m: &mut Model, turn: u32| {
        [0, 100, 200].map(|at| run(m, true, turn * 500 + at).math.power.is_some())
    };
    assert_eq!(has(&mut whole, 0), [false; 3]);
    assert_eq!(has(&mut whole, 1), [false, false, true]);
    assert_eq!(has(&mut clipped, 2), [false; 3], "from the run of CH1 on");
    assert_eq!(has(&mut whole, 3), [false; 3], "Math was clipped before");
    assert_eq!(has(&mut whole, 4), [false, false, true]);
}

/// A steady signal beside an FFT take gives new power values once per turn of Math, at any number
/// of runs between: the statistics count each number once.
#[test]
fn a_steady_signal_beside_an_fft_renews_the_power_values_once_per_math_turn() {
    let s = setup();
    let mut m = tone_model(&s, 100, 50.0);
    for step in [40, 100] {
        let (mut sh, _ro) = fresh();
        let mut run = spaced_runs(&s, &mut sh);
        let looks: Vec<_> = (0..5000).step_by(step).map(|ms| run(&mut m, true, ms)).collect();
        let mut seqs: Vec<_> = looks.iter().filter_map(|l| Some(l.math.power?.seq)).collect();
        seqs.dedup();
        let turns: Vec<_> = (2..=looks.last().unwrap().seq).collect();
        assert_eq!(seqs, turns, "every Math turn after the first one");
        assert!(turns.len() >= 7, "{turns:?}");
    }
}

/// The runs of an FFT take (or none) of a Math source, 100 ms apart as the live runs are, so that
/// the lanes fall due one after the other: `run(fft, ms)`.
fn spaced_runs<'a>(
    s: &'a Setup,
    sh: &'a mut TakeRunner<'static>,
) -> impl FnMut(&mut Model, bool, u32) -> LatestMeas + 'a {
    sh.set_math(OpChoice::of(3), [1, 1], true);
    let take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };
    let fft = Some(fft::FftRequest::new(take, fft::Window::Hann));
    move |m, with_fft, ms| {
        let rec = RunRecord { setup: Some(s), view: LIVE };
        let reads = RunReads { fft: with_fft.then_some(fft).flatten(), ..Default::default() };
        sh.start(&mut *m, rec, reads, ms, Holder::TakeRun).expect("start");
        while sh.active() {
            sh.poll(&mut *m, Some(s), ms, LIVE, &mut ());
        }
        sh.upload_spans(&mut *m, true);
        *sh.latest_meas(Some(s), LIVE).expect("published")
    }
}

/// After the run of one channel the next run without an FFT take measures Math alone (the channels
/// are younger than MEAS_RENEW_MS): that is no measurement of all three on one signal.
#[test]
fn a_run_of_math_alone_after_a_channel_run_keeps_the_power_values() {
    let s = setup();
    let mut m = tone_model(&s, 100, 50.0);
    let (mut sh, _ro) = fresh();
    let mut run = spaced_runs(&s, &mut sh);
    let turns = [0, 100, 200, 500, 600, 700].map(|ms| run(&mut m, true, ms));
    let power = turns[5].math.power.expect("the second Math run");
    let channel = run(&mut m, true, 1000);
    assert_eq!(channel.seq, turns[5].seq, "the run of CH1 is no Math measurement");
    let alone = run(&mut m, false, 1010);
    assert_eq!(alone.seq, channel.seq + 1, "Math alone is measured (a new measurement)");
    assert_eq!([channel, alone].map(|l| l.math.power), [Some(power); 2]);
}

/// The FFT goes off for one run between the turns of the channels, and the signal changes there:
/// Math of that run is no proof for the channel measured before it.
#[test]
fn a_run_of_math_alone_between_the_channel_runs_pairs_no_older_channel() {
    let s = setup();
    let (mut big, mut small) = (tone_model(&s, 100, 50.0), tone_model(&s, 100, 25.0));
    let (mut sh, _ro) = fresh();
    let mut run = spaced_runs(&s, &mut sh);
    let old = [0, 100, 200, 500, 600, 700].map(|ms| run(&mut big, true, ms))[5];
    let old = power_shown(&old).expect("the second Math run");
    run(&mut big, true, 1000);
    run(&mut small, false, 1050);
    let looks: Vec<_> =
        (11..30).map(|k| power_shown(&run(&mut small, true, k * 100)).expect("a value")).collect();
    let new = looks[18];
    assert!(3 * new[0] < old[0], "{old:?} {new:?}");
    assert!(looks.iter().all(|&l| l == old || l == new), "{old:?} {looks:?}");
}

/// The AC part of Math decides too: at 90 degrees between the channels the mean of the product is 0
/// at any amplitude, and the variance (here 16 times smaller) shows that the signal changed between
/// two Math runs. The next Math run of the same signal is a pair.
#[test]
fn a_changed_amplitude_at_a_zero_mean_is_no_pair() {
    let s = setup();
    let (mut big, mut small) =
        (tone_model_shifted(&s, 100, 50.0, 0.25), tone_model_shifted(&s, 100, 25.0, 0.25));
    let (mut sh, _ro) = fresh();
    let mut run = spaced_runs(&s, &mut sh);
    let first = [0, 100, 200].map(|ms| run(&mut big, true, ms));
    let math = |l: &LatestMeas| l.math.run.levels.expect("Math measured");
    let before = math(&first[2]).mean_milli(0);
    assert!(before.abs() < 1000, "the mean of the product is {before} milli-codes");
    let steady = [500, 600, 700].map(|ms| run(&mut big, true, ms));
    let old = steady[2].math.power.expect("the same signal in both Math runs");
    let halved = [1000, 1100, 1200].map(|ms| run(&mut small, true, ms));
    assert!(math(&halved[2]).mean_milli(0).abs() < 1000);
    let variance = [&steady[2], &halved[2]].map(|l| math(l).variance());
    assert!(variance[1] < variance[0] / 8, "{variance:?}");
    assert_eq!(halved.map(|l| l.math.power), [Some(old); 3], "the amplitude halved between");
    let steady = [1500, 1600, 1700].map(|ms| run(&mut small, true, ms));
    let new = steady[2].math.power.expect("the same signal in both Math runs");
    assert!(new.rms[0] * 3 < old.rms[0] * 2, "{old:?} {new:?}");
}

/// The apparent power (of 1 VA per division) and the power factor as the readers show them.
fn power_shown(l: &LatestMeas) -> Option<[i64; 2]> {
    use scope_core::chan_math::Unit;
    use scope_core::measure::{Kind, raw};
    let power = l.math.power?;
    let value = |k| power.value(Unit::Product(1_000_000_000), k).map(raw);
    Some([value(Kind::Apparent)?, value(Kind::PowerFactor)?])
}

/// The amplitude of both inputs jumps at any run of the turns beside an FFT take: every look shows
/// the power values before the jump or those after it, never none and never a mix, and the new ones
/// at most 2 s after the jump.
#[test]
fn an_amplitude_jump_beside_an_fft_shows_the_old_or_the_new_power() {
    let s = setup();
    let (mut big, mut small) = (tone_model(&s, 100, 50.0), tone_model(&s, 100, 25.0));
    for (jump, to_small) in (15..20).flat_map(|jump| [(jump, true), (jump, false)]) {
        let (mut sh, _ro) = fresh();
        let mut run = spaced_runs(&s, &mut sh);
        let looks: Vec<_> = (0..40)
            .map(|k| {
                let m = if (k >= jump) == to_small { &mut small } else { &mut big };
                power_shown(&run(m, true, k * 100))
            })
            .collect();
        let (old, new) = (looks[14].expect("the old signal"), looks[39].expect("the new signal"));
        assert!(old[0].max(new[0]) > 3 * old[0].min(new[0]), "{old:?} {new:?}");
        assert!(old[1] >= 950 && new[1] >= 950, "{old:?} {new:?}");
        for (k, look) in looks.iter().enumerate().skip(14) {
            let of = |v: [i64; 2]| *look == Some(v);
            let late = k as u32 >= jump + 20;
            assert!(of(new) || of(old) && !late, "jump at run {jump}, run {k}: {looks:?}");
        }
    }
}

/// A signal that changes at every Math run beside an FFT take never gives a pair: the power values
/// of the last pair are shown for at most 3 Math runs after it (the 4th without a pair takes them
/// away), then none. Standing still again, they show at the second Math run of the new signal.
#[test]
fn a_signal_that_changes_at_every_math_run_beside_an_fft_loses_the_power_values() {
    let s = setup();
    // 100 ms apart a Math run is every 5th look, so the models cycling by 3 per look differ from
    // one Math run to the next (variances 4 : 1.4 : 1 apart, beyond the 1/4 of `agree`)
    let mut cycle = [50.0, 30.0, 15.0].map(|a| tone_model(&s, 100, a));
    let mut still = tone_model(&s, 100, 25.0);
    let (mut sh, _ro) = fresh();
    let mut run = spaced_runs(&s, &mut sh);
    let steady: Vec<_> = (0..15).map(|k| run(&mut cycle[0], true, k * 100)).collect();
    let old = steady[14].math.power.expect("a pair of the steady signal");
    let changing: Vec<_> =
        (15..75).map(|k| run(&mut cycle[k as usize % 3], true, k * 100)).collect();
    let shown: Vec<_> = changing.iter().filter(|l| l.math.power.is_some()).collect();
    assert!(!shown.is_empty() && shown.iter().all(|l| l.math.power == Some(old)), "{shown:?}");
    assert!(shown.iter().all(|l| l.seq - old.seq < 4), "at most 3 Math runs after the pair");
    assert!(shown.iter().any(|l| l.seq - old.seq == 3), "shown up to the 3rd Math run");
    assert!(changing[59].math.power.is_none(), "no new pair for 12 Math runs");
    // standing still: two Math runs (up to 10 looks, 1 s) make the first pair again
    let after: Vec<_> = (75..87).map(|k| run(&mut still, true, k * 100)).collect();
    let new = after[11].math.power.expect("the same signal in two Math runs");
    assert!(new.rms[0] * 3 < old.rms[0] * 2, "{old:?} {new:?}");
}

/// The variance of the Math levels is exact for a plain signal and does not overflow at the largest
/// record (65535 pops, Math codes of 15 bits).
#[test]
fn the_variance_of_levels_does_not_overflow() {
    let levels = |n: u32, sum: i64, sq: u64| scope_core::meas_stream::SignalLevels {
        n,
        min: -1,
        max: 1,
        top: 1,
        base: -1,
        rest: None,
        sum,
        sq,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    // codes +-10 in equal numbers: mean 0, variance 100
    assert_eq!(levels(1000, 0, 100_000).variance(), 100);
    // 10 +- 3: sum 10 n, sq 109 n: variance 9
    assert_eq!(levels(1000, 10_000, 109_000).variance(), 9);
    assert_eq!(levels(0, 0, 0).variance(), 0);
    let n = u64::from(u16::MAX);
    let big = 32767_i64;
    assert_eq!(levels(n as u32, big * n as i64, (big * big) as u64 * n).variance(), 0);
    let alternating = (big * big) as u64 * n;
    assert_eq!(levels(n as u32, 0, alternating).variance(), (big * big) as u32);
}

/// The Math value of the newest run goes with its choice: after `set_math` with another one
/// `latest_math` gives none (the run itself stays: setup, generation, FFT), the same choice keeps
/// it.
#[test]
fn latest_math_is_none_after_another_math_choice() {
    let s = setup();
    let mut m = tone_model(&s, 100, 50.0);
    let (mut sh, _ro) = fresh();
    sh.set_math(OpChoice::of(3), [1, 1], true);
    let rec = RunRecord { setup: Some(&s), view: LIVE };
    sh.start(&mut m, rec, RunReads::default(), 0, Holder::TakeRun).expect("start");
    while sh.active() {
        sh.poll(&mut m, Some(&s), 0, LIVE, &mut ());
    }
    sh.upload_spans(&mut m, true);
    let math_of =
        |sh: &TakeRunner, op| sh.latest_math(Some(&s), LIVE, OpChoice::of(op), [1, 1]).is_some();
    assert!(math_of(&sh, 3), "the run measured Math");
    sh.set_math(OpChoice::of(3), [1, 1], true);
    assert!(math_of(&sh, 3), "the same choice keeps it");
    sh.set_math(OpChoice::of(1), [1, 1], true);
    assert!(!math_of(&sh, 1), "another choice");
    assert!(sh.latest_meas(Some(&s), LIVE).is_some(), "the run stays");
}

/// Runs without FFT-run thinning (no FFT take) measure every lane each run: `LatestMeas::renewed`
/// is true at any age: the seq is +1 per run. A run with an FFT take (8K too: `Plan::thin_slot`)
/// measures one lane: see `k8_runs_measure_one_lane_in_turn`.
#[test]
fn unthinned_runs_publish_renewed() {
    let s = two_lane_setup();
    let (mut sh, _ro) = fresh();
    let mut last = 0;
    for ms in [0, 10] {
        let mut m = model(&s);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: LIVE },
            RunReads { defer: true, ..Default::default() },
            ms,
            Holder::TakeLoop,
        )
        .expect("start");
        while sh.active() {
            sh.poll(&mut m, Some(&s), ms, LIVE, &mut ());
        }
        let l = sh.latest_meas(Some(&s), LIVE).expect("published");
        assert!(
            l.seq == last + 1 && l.ch.iter().all(|c| c.levels.is_some() && c.timing.is_some()),
            "{ms} ms: {l:?}"
        );
        last = l.seq;
    }
}

/// Loop runs with an 8K FFT take measure one lane: run 0 lane 0 (levels from the FFT pops, Timing
/// replayed from the FFT input codes), run 1 (same ms) lane 1 (two own reads), run 2 (same ms) none
/// due: a carry-only publish keeps the seq; 500 ms later lane 0 again.
#[test]
fn k8_runs_measure_one_lane_in_turn() {
    let s = two_lane_setup();
    let k8 = Some(fft::FftRequest::new(
        FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 },
        fft::Window::Hann,
    ));
    let (mut sh, _ro) = fresh();
    for (ms, seq) in [(0, 1), (0, 2), (0, 2), (500, 3)] {
        let mut m = model(&s);
        sh.start(
            &mut m,
            RunRecord { setup: Some(&s), view: LIVE },
            RunReads { fft: k8, defer: true, ..Default::default() },
            ms,
            Holder::TakeLoop,
        )
        .expect("start");
        while sh.active() {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
            } else {
                sh.poll(&mut m, Some(&s), ms, LIVE, &mut ());
            }
        }
        let l = sh.latest_meas(Some(&s), LIVE).expect("published");
        assert_eq!(l.seq, seq, "{ms} ms: {l:?}");
        // the measured lane holds this run's values, the other the published ones (none before its
        // first run)
        let has = [
            l.ch[0].levels.is_some() && l.ch[0].timing.is_some(),
            l.ch[1].levels.is_some() && l.ch[1].timing.is_some(),
        ];
        assert_eq!(has, [true, seq >= 2], "{ms} ms: {l:?}");
    }
}

/// (Unit rows m8lpf + m8deep.) The Math LPF1 display read of a ZIP window through the take-run plan
/// at the unit's settings equals the direct spans::display_math read of the same record (the test
/// lpf_math_lane_ripple_is_the_single_pole_gain calls display_math with the whole read in one call;
/// the plan popped a read longer than scope_core::take::CHUNK_POPS in chunks, the display step
/// takes one Pop of the whole read: every run ended "unexpected step", runs/s 0, the screen kept
/// the last frame). m8lpf: 200 us/div 4K; m8deep: 1 ms/div 64K CH2 off, Math on = both channels,
/// depth coerced (UserSettings::choices); LPF1 Fs/399 (index 4, cutoff 4 << 4).
#[test]
fn lpf_zip_display_read_through_the_plan() {
    let tb = |l: &str| Tb::ALL.into_iter().find(|t| t.label() == l).unwrap();
    let op = scope_core::chan_math::pack(4, 4);
    for (tb, depth) in [
        (tb("200us"), Depth::K4),
        (tb("1.0ms"), scope_core::focus::coerce_depth([true, true], Depth::K64, false)),
    ] {
        let s = Setup { tb, depth, ..Setup::default() };
        let acq = s.acq();
        assert_eq!(acq.ch_on, [true, true]);
        let win = scope_core::setup::display_window(&s, &LIVE);
        let m = scope_core::chan_math::of_setup(op, &s, [1, 1]).unwrap();
        let (read, _) = scope_core::chan_math::display_read(&m, &win, &acq);
        assert!(
            matches!(win.mode, scope_core::window::Mode::Zip(_))
                && read.win_len > scope_core::take::CHUNK_POPS,
            "{win:?} {read:?}"
        );
        let r = Render::default();
        let mut want = [[EMPTY; SPAN_COLS]; 2];
        // the window of the filter's read, with its lead (chan_math::display_read)
        let (mut direct, part) = taken(model(&s), &s, &read);
        let mut l2 = [EMPTY; SPAN_COLS];
        crate::spans::display_math(
            &mut direct,
            &crate::spans::DisplayRead { win: &win, acq: &acq, part },
            (0, read.win_len),
            m,
            crate::spans::MathLanes { channels: &mut want, y: [r.y[0], r.y[1]], math: &mut l2 },
            None,
            &mut Default::default(),
        )
        .unwrap();
        assert!(
            l2.iter().filter(|sp| !sp.is_empty()).count() >= 280,
            "{depth:?}: direct Math lane drawn"
        );
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        let mut md = model(&s);
        sh.set_math(OpChoice::of(op), [1, 1], false);
        sh.start(
            &mut md,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        run(&mut sh, &mut md, &s);
        assert!(
            matches!(sh.outcome, Outcome::Spans { gen: 7, .. }),
            "{depth:?} {win:?} {read:?}: {:?}",
            sh.outcome
        );
        assert_eq!(sh.spans()[0], want[0], "{depth:?}: CH1 lane");
        assert_eq!(sh.spans()[1], want[1], "{depth:?}: CH2 lane");
        assert_eq!(sh.shown_lane2(), &l2, "{depth:?}: Math lane");
    }
}

/// A bus that counts the FIFO pops (single pops and burst words) of the wrapped model.
struct PopCount<'m, B> {
    bus: &'m mut B,
    pops: u32,
}

impl<B: crate::Bus> crate::Bus for PopCount<'_, B> {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.bus.write_raw(reg, value);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.bus.read_raw(reg)
    }
    fn pop(&mut self, row: crate::regs::Fifo) -> u16 {
        self.pops += 1;
        self.bus.pop(row)
    }
}

impl<B: crate::Burst> crate::Burst for PopCount<'_, B> {
    type Error = B::Error;
    fn read_while<R>(
        &mut self,
        fifo: crate::regs::Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, Self::Error> {
        self.pops += buf.len() as u32;
        self.bus.read_while(fifo, buf, during)
    }
}

/// One take-run step of the Math LPF ZIP display read pops at most
/// scope_core::take::TIMING_CHUNK_POPS points of both lanes (the bound of a step; PASS_FIT_US
/// chains them like the Timing steps), also where span and lead are about 48K indices. The m8lpf
/// (200 us/div 4K) and m8deep (1 ms/div 64K) settings of `lpf_zip_display_read_through_the_plan`,
/// which proves that the read equals the direct one.
#[test]
fn lpf_zip_display_step_is_bounded() {
    let tb = |l: &str| Tb::ALL.into_iter().find(|t| t.label() == l).unwrap();
    let op = scope_core::chan_math::pack(4, 4);
    let mut over = std::vec::Vec::new();
    for (tb, depth) in [
        (tb("200us"), Depth::K4),
        (tb("1.0ms"), scope_core::focus::coerce_depth([true, true], Depth::K64, false)),
    ] {
        let s = Setup { tb, depth, ..Setup::default() };
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        let mut md = model(&s);
        sh.set_math(OpChoice::of(op), [1, 1], false);
        sh.start(
            &mut md,
            RunRecord { setup: Some(&s), view: REC },
            RunReads::default(),
            0,
            scope_core::readout::Holder::TakeRun,
        )
        .unwrap();
        let (mut steps, mut max, mut passes) = (0u32, 0u32, 0u32);
        while sh.active() {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
                continue;
            }
            let tag = sh.step_tag();
            let mut bus = PopCount { bus: &mut md, pops: 0 };
            sh.poll(&mut bus, Some(&s), 0, REC, &mut ());
            if tag == StepTag::Pop && bus.pops > 0 {
                (steps, max) = (steps + 1, max.max(bus.pops));
            }
            passes += 1;
            assert!(passes < 100_000, "run does not end");
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{depth:?}: {:?}", sh.outcome);
        // a retagged display step would leave the bound below checking nothing
        assert!(steps > 0 && max > 0, "{depth:?}: no display Pop step was counted");
        if max > 2 * u32::from(scope_core::take::TIMING_CHUNK_POPS) {
            over.push(std::format!(
                "{depth:?}: one display step popped {max} (2 FIFOs), steps {steps}"
            ));
        }
    }
    assert!(over.is_empty(), "{over:?}");
}

/// An INTERP edge-trigger setup (CH1 + CH2, 8K) runs live records of a sine (period 9.7 samples,
/// +-60 codes) whose level crossing lies a random fraction before the trigger sample, on a Sample
/// take-run and an ETS take-run, each run on a fresh model of the same record with measure and a
/// two-lane decode read: per run the whole bus log (writes + pops) is equal, the measure results
/// and the decode feed are equal (they read raw takes, ETS touches only the display spans), the
/// spans equal Sample's until ETS locks and then come from the bins (the lock is reached); a Single
/// run on the locked ETS take-run draws Sample's spans (real-time) and STOP keeps the locked frame
/// and state (freeze).
#[test]
fn ets_run_bus_measure_decode_equal_sample() {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    let live = |gen: u32| RecordView { stopped: false, gen, ..REC };
    let tb = Tb::ALL.into_iter().find(|&tb| {
        let t = Setup { tb, ..s };
        scope_core::setup::display_window(&t, &live(0))
            .interp_source()
            .is_some_and(|(_, r)| r >= scope_core::hold::ETS_MIN_RATIO)
    });
    s.tb = tb.expect("an INTERP timebase");
    let acq = s.acq();
    assert!(!acq.roll(s.sweep, s.xy) && !acq.derive().deep());
    let ti = f64::from(acq.derive().trig_sample);
    let rec = |frac: f64| -> [Vec<i8>; 2] {
        let code = |lane: usize, k: usize| -> i8 {
            let u = k as f64 - (ti - frac);
            ((60.0 - 20.0 * lane as f64) * libm::sin(2.0 * core::f64::consts::PI * u / 9.7)).round()
                as i8
        };
        [0, 1].map(|l| (0..65536).map(|k| code(l, k)).collect())
    };
    let d = scope_core::take::DecodeTake {
        first: 300,
        len: 2 * u32::from(scope_core::take::TIMING_CHUNK_POPS) + 50,
        lane: Lane::DecodePairs,
        live: false,
    };
    let once = |sh: &mut TakeRunner, lanes: [Vec<i8>; 2], s: &Setup, r: RecordView| {
        let mut m = model_of(s, [&lanes[0], &lanes[1]]);
        sh.start(
            &mut m,
            RunRecord { setup: Some(s), view: r },
            RunReads { decode: Some(d), ..Default::default() },
            0,
            Holder::TakeRun,
        )
        .unwrap();
        let mut spy = DecodeSpy::default();
        while sh.active() {
            sh.poll(&mut m, Some(s), 0, r, &mut spy);
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        (*sh.spans(), m.log().to_vec(), spy, [sh.meas(0), sh.meas(1)])
    };
    let (mut sample, mut ets) = (
        TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles),
        TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles),
    );
    ets.set_ets(true);
    let mut x = 0x2545_f491u32;
    let mut locked = 0;
    for i in 0..120u32 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let frac = f64::from(x) / 4_294_967_296.0;
        let (sp_s, log_s, spy_s, meas_s) = once(&mut sample, rec(frac), &s, live(i));
        let (sp_e, log_e, spy_e, meas_e) = once(&mut ets, rec(frac), &s, live(i));
        assert!(log_e == log_s, "run {i}: bus log");
        assert_eq!(
            (&spy_e.begun, &spy_e.ones, &spy_e.pairs, spy_e.ends),
            (&spy_s.begun, &spy_s.ones, &spy_s.pairs, spy_s.ends),
            "run {i}: decode feed"
        );
        assert!(spy_s.pairs.len() == d.len as usize, "run {i}: decode read ran");
        for ch in 0..2 {
            assert_eq!(
                (meas_e[ch].levels, meas_e[ch].timing),
                (meas_s[ch].levels, meas_s[ch].timing),
                "run {i} ch {ch}: measure"
            );
        }
        if ets.hold().ets_state() == scope_core::hold::EtsState::Lock {
            locked += 1;
            assert_ne!(sp_e, sp_s, "run {i}: locked = drawn from the bins");
        } else {
            assert_eq!(sp_e, sp_s, "run {i}: unlocked = Sample's spans");
        }
    }
    assert!(locked > 30, "ETS locked on {locked} of 120 runs: {:?}", ets.hold().ets_report());
    let last = rec(0.25);
    let stop = RecordView { stopped: true, gen: 500, ..REC };
    let (held, ..) = once(&mut ets, last.clone(), &s, stop);
    let (again, ..) = once(&mut ets, last.clone(), &s, stop);
    assert_eq!(
        (held, ets.hold().ets_state()),
        (again, scope_core::hold::EtsState::Lock),
        "STOP freezes"
    );
    assert_ne!(held, once(&mut sample, last.clone(), &s, stop).0, "STOP: not Sample's spans");
    let fed = ets.hold().ets_report().fed;
    let single = Setup { sweep: scope_core::acq::Sweep::Single, ..s };
    let (sp_s, ..) = once(&mut sample, last.clone(), &single, live(600));
    let (sp_e, ..) = once(&mut ets, last.clone(), &single, live(600));
    assert_eq!(sp_e, sp_s, "Single draws real-time");
    assert_eq!(ets.hold().ets_report().fed, fed, "Single feeds nothing");
    once(&mut ets, last, &Setup { xy: true, ..s }, live(599));
    assert_eq!(ets.ets_state(), scope_core::hold::EtsState::Fill, "XY has no ETS read: no lock");
}

/// ETS locked, then frames with the CH1+CH2 FFT view, then the view off with another signal: the
/// bins hold nothing of the time before, so every frame is Sample's until ETS locks again, and it
/// does lock again.
#[test]
fn leaving_the_ch1_ch2_fft_view_draws_no_old_ets_trace() {
    let live = |gen: u32| RecordView { stopped: false, gen, ..REC };
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    s.tb = Tb::ALL
        .into_iter()
        .find(|&tb| {
            scope_core::setup::display_window(&Setup { tb, ..s }, &live(0))
                .interp_source()
                .is_some_and(|(_, r)| r >= scope_core::hold::ETS_MIN_RATIO)
        })
        .expect("an INTERP timebase");
    let ti = f64::from(s.acq().derive().trig_sample);
    let sine = |amplitude: f64, frac: f64| -> [Vec<i8>; 2] {
        [0.0, 20.0].map(|less| {
            (0..65536)
                .map(|k| {
                    ((amplitude - less)
                        * libm::sin(
                            2.0 * core::f64::consts::PI * (f64::from(k) - (ti - frac)) / 9.7,
                        ))
                    .round() as i8
                })
                .collect()
        })
    };
    let once =
        |sh: &mut TakeRunner, lanes: &[Vec<i8>; 2], gen: u32, take: Option<fft::FftRequest>| {
            let mut m = model_of(&s, [&lanes[0], &lanes[1]]);
            sh.start(
                &mut m,
                RunRecord { setup: Some(&s), view: live(gen) },
                RunReads { fft: take, ..Default::default() },
                0,
                Holder::TakeRun,
            )
            .unwrap();
            while sh.active() {
                sh.poll(&mut m, Some(&s), 0, live(gen), &mut DecodeSpy::default());
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
            *sh.spans()
        };
    let mut x = 0x2545_f491u32;
    let mut frac = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        f64::from(x) / 4_294_967_296.0
    };
    let new = || TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let (mut sample, mut ets) = (new(), new());
    ets.set_ets(true);
    let lock = |sh: &mut TakeRunner| sh.hold().ets_state() == scope_core::hold::EtsState::Lock;
    let mut gen = 0;
    while !lock(&mut ets) {
        gen += 1;
        assert!(gen < 200, "no lock: {:?}", ets.hold().ets_report());
        once(&mut ets, &sine(60.0, frac()), gen, None);
    }
    let view = fft::Fft {
        on: true,
        size: fft::Size::K8,
        source: fft::Source::Both { next_ch2: false },
        ..fft::Fft::DEFAULT
    };
    for sh in [&mut sample, &mut ets] {
        sh.set_fft_view(&view);
        for k in 1..=6 {
            let source = if k % 2 == 0 { scope_core::take::FftSource::Ch2 } else { FFT8K.source };
            once(
                sh,
                &sine(60.0, 0.5),
                gen + k,
                Some(fft::FftRequest::new(FftTake { source, ..FFT8K }, fft::Window::Hann)),
            );
        }
        sh.set_fft_view(&fft::Fft { on: false, ..view });
    }
    assert!(!lock(&mut ets), "the view's frames restarted ETS");
    gen += 6;
    let mut unlocked = 0;
    loop {
        gen += 1;
        let lanes = sine(30.0, frac());
        let (plain, shown) =
            (once(&mut sample, &lanes, gen, None), once(&mut ets, &lanes, gen, None));
        if lock(&mut ets) {
            break;
        }
        assert_eq!(shown, plain, "frame {unlocked} after the view");
        unlocked += 1;
        assert!(unlocked < 200, "no lock after the view: {:?}", ets.hold().ets_report());
    }
    assert!(unlocked > 0, "a locked frame at once would be the old bins");
}

/// The bus of a stopped scope with a whole record of the setup `s`, one channel on at the fastest
/// rate: SINGLE with the samples of that channel; on the HDS2202 DUAL, with the channel that is off
/// in the record too.
fn one_channel_model(s: &Setup, lanes: &[Vec<i8>; 2]) -> Model {
    let d = s.acq().derive();
    let single = !crate::tests::is_hds2202();
    assert_eq!(d.regs.single(), single, "one channel at the fastest rate");
    let n = s.acq().depth.samples() as usize;
    let t = d.trig_sample as usize;
    let (format, samples, trigger): (_, [&[i8]; 2], _) = if single {
        let on = &lanes[usize::from(s.ch[1].on)];
        (fpga_model::Fmt::Single, [&on[..n], &[]], (t / 2, (t & 1) as u8))
    } else {
        (fpga_model::Fmt::Dual, [&lanes[0][..n], &lanes[1][..n]], (t, 0))
    };
    let record = fpga_model::Record::new(format, d.regs.ring_log2(), START, samples, Some(trigger));
    let status = regs::status::STOPPED | regs::status::DONE_ANY;
    fpga_model::RegFile::with(fpga_model::Take::held(vec![record], status))
}

/// ETS locked with only the trigger lane on, then a set turns it off and the other lane on (one
/// message or recall): the other lane shows its own record as Sample does, not the bins.
#[test]
fn swapping_the_shown_channel_under_an_ets_lock_draws_the_other_lanes_record() {
    use scope_core::hold::{ETS_MIN_RATIO, EtsState};
    let live = |gen: u32| RecordView { stopped: false, gen, ..REC };
    let with = |s: Setup, on: [bool; 2]| {
        let mut s = s;
        (s.ch[0].on, s.ch[1].on) = (on[0], on[1]);
        s
    };
    let tb = Tb::ALL
        .into_iter()
        .find(|&tb| {
            let one = Setup { tb, ..with(setup(), [true, false]) };
            scope_core::setup::display_window(&one, &live(0))
                .interp_source()
                .is_some_and(|(_, r)| r >= ETS_MIN_RATIO)
        })
        .expect("an INTERP timebase");
    let ch1 = Setup {
        tb,
        trig_source: scope_core::channel::ChannelId::Ch1,
        ..with(setup(), [true, false])
    };
    let ch2 = with(ch1, [false, true]);
    let ti = f64::from(ch1.acq().derive().trig_sample);
    let sine = |frac: f64| -> [Vec<i8>; 2] {
        [60.0, 40.0].map(|amplitude| {
            let at = |k: i32| 2.0 * core::f64::consts::PI * (f64::from(k) - (ti - frac)) / 9.7;
            (0..65536).map(|k| (amplitude * libm::sin(at(k))).round() as i8).collect()
        })
    };
    let once = |sh: &mut TakeRunner, s: &Setup, lanes: &[Vec<i8>; 2], gen: u32| {
        let mut m = one_channel_model(s, lanes);
        let record = RunRecord { setup: Some(s), view: live(gen) };
        sh.start(&mut m, record, RunReads::default(), 0, Holder::TakeRun).unwrap();
        while sh.active() {
            sh.poll(&mut m, Some(s), 0, live(gen), &mut DecodeSpy::default());
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        *sh.spans()
    };
    let new = || TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    let (mut sample, mut ets) = (new(), new());
    ets.set_ets(true);
    let mut gen = 0;
    while ets.hold().ets_state() != EtsState::Lock {
        gen += 1;
        assert!(gen < 200, "no lock: {:?}", ets.hold().ets_report());
        let frac = f64::from(gen) * 0.618_034 % 1.0;
        once(&mut ets, &ch1, &sine(frac), gen);
    }
    let mut wrong = Vec::new();
    for k in 1..=3 {
        let lanes = sine(0.25);
        let plain = once(&mut sample, &ch2, &lanes, gen + k);
        let shown = once(&mut ets, &ch2, &lanes, gen + k);
        if shown != plain {
            wrong.push(k);
        }
    }
    assert_eq!(wrong, [0u32; 0], "frames with only CH2 on that do not show CH2's record");
}

/// One loop run of the FFT take on `rec` (record `k` of `overlap_record`), paced as the fw loop
/// paces it (`may_keep`, `defer`); returns what `start` answered after the run reached Done.
fn old_record_run(
    sh: &mut TakeRunner,
    s: &Setup,
    rec: RecordView,
    k: usize,
) -> Result<bool, &'static str> {
    let mut m = model(s);
    overlap_record(&mut m, k);
    let take = Some(fft::FftRequest::new(FFT8K, fft::Window::Hann));
    let started = sh.start(
        &mut m,
        RunRecord { setup: Some(s), view: rec },
        RunReads { fft: take, may_keep: true, defer: true, ..Default::default() },
        0,
        Holder::TakeLoop,
    );
    let mut passes = 0;
    while sh.active() {
        overlap_pass(sh, &mut m, s, rec, false);
        passes += 1;
        assert!(passes < 1_000_000, "run does not end");
    }
    started
}

/// The first frame published for `rec` shows the spectrum of record `k`: the summary (`SHADOWF?`)
/// carries this record's generation and peak.
fn assert_first_frame_is_record(sh: &TakeRunner, s: &Setup, rec: RecordView, k: usize, what: &str) {
    let want = overlap_direct(k).peak_bin;
    let l = sh.latest_fft(Some(s), rec).unwrap_or_else(|| panic!("{what}: no summary"));
    assert_eq!(
        (l.gen, l.peak_bin),
        (rec.gen, want),
        "{what}: LatestFft of the record shown (gen, peak bin)"
    );
}

/// Two record generations in one run of the loop. The FFT of generation A is done; the record
/// changes (STOP, a segment pick, a screenshot hold bump the generation); the next loop run is
/// paced to keep / defer. The first frame of the new record must carry the new record's spectrum
/// (not the kept old one tagged old).
#[test]
fn new_record_generation_shows_no_old_spectrum() {
    let mut s = setup();
    s.ch[1].on = false;
    let (a, b) =
        (RecordView { stopped: true, gen: 3, ..REC }, RecordView { stopped: true, gen: 4, ..REC });
    assert!(
        overlap_direct(0).peak_bin != overlap_direct(1).peak_bin,
        "premise: the two records peak in different bins"
    );
    let (mut sh, _ro) = fresh();
    old_record_run(&mut sh, &s, a, 0).unwrap();
    assert_first_frame_is_record(&sh, &s, a, 0, "generation A");
    old_record_run(&mut sh, &s, b, 1).unwrap();
    assert_first_frame_is_record(&sh, &s, b, 1, "generation B, first frame");
    // the compute of a later frame of the same generation is kept (no recompute per frame)
    assert_eq!(
        old_record_run(&mut sh, &s, b, 1),
        Ok(false),
        "the same generation keeps its result"
    );
    assert_first_frame_is_record(&sh, &s, b, 1, "generation B, kept frame");
}

/// Single arm -> trigger -> run. The arm bumps the generation (acquire::start), the trigger does
/// not: the run after the trigger keeps nothing of generation A under the new generation.
#[test]
fn single_arm_then_trigger_shows_no_old_spectrum() {
    let mut s = setup();
    s.ch[1].on = false;
    let (a, armed) =
        (RecordView { stopped: true, gen: 3, ..REC }, RecordView { stopped: true, gen: 4, ..REC });
    let (mut sh, _ro) = fresh();
    old_record_run(&mut sh, &s, a, 0).unwrap();
    // armed and triggered: the new record is held under the generation of the arm
    old_record_run(&mut sh, &s, armed, 1).unwrap();
    assert_first_frame_is_record(&sh, &s, armed, 1, "after the trigger");
}

/// Runs of one TakeRunner over a tone of both channels; each gives its published result, whether
/// the Math stream has one, and the points it popped.
fn math_source_runs(
    s: Setup,
    fft: Option<fft::FftRequest>,
) -> impl FnMut(bool, u32) -> (LatestMeas, Option<RunMeas>, u32) {
    let mut m = tone_model(&s, 100, 50.0);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    move |math, ms| {
        sh.set_math(OpChoice::of(3), [1, 1], math);
        let rec = RunRecord { setup: Some(&s), view: LIVE };
        let reads = RunReads { fft, ..Default::default() };
        let popped = m.pops;
        sh.start(&mut m, rec, reads, ms, Holder::TakeRun).expect("start");
        while sh.active() {
            sh.poll(&mut m, Some(&s), ms, LIVE, &mut ());
        }
        sh.upload_spans(&mut m, true);
        let latest = *sh.latest_meas(Some(&s), LIVE).expect("published");
        let of_math = sh.latest_math(Some(&s), LIVE, OpChoice::of(3), [1, 1]).map(|m| m.run);
        (latest, of_math, m.pops - popped)
    }
}

/// The values of a result as text (the types have no `PartialEq`).
fn values_of(m: &RunMeas) -> String {
    format!("{:?} {:?}", m.levels, m.timing)
}

/// Measure Source Math without an FFT take: every run measures the Math stream, and the channels
/// that are on are measured too, from the same record, whenever their values are
/// scope_core::take::MEAS_RENEW_MS old. The first run of a setup has all of them.
#[test]
fn math_source_runs_measure_the_channels_that_are_on_too() {
    let s = setup();
    let (channels, no_math, _) = math_source_runs(s, None)(false, 0);
    assert!(no_math.is_none(), "Source = Channels");
    let mut run = math_source_runs(s, None);
    let (first, math, p_first) = run(true, 0);
    let math = values_of(&math.expect("the Math stream is measured"));
    for c in 0..2 {
        assert!(channels.ch[c].levels.is_some() && channels.ch[c].timing.is_some());
        assert_eq!(values_of(&first.ch[c]), values_of(&channels.ch[c]), "CH{}", c + 1);
        assert_eq!(first.ch[c].run_mean, channels.ch[c].run_mean);
        assert_ne!(values_of(&first.ch[c]), math, "not the Math values");
    }
    let mut seq = first.seq;
    for (ms, channels_due) in [(10, false), (499, false), (500, true), (999, false), (1000, true)] {
        let (l, m, pops) = run(true, ms);
        assert_eq!(values_of(&m.expect("in every run")), math, "{ms} ms");
        assert_eq!(l.seq, seq + 1, "{ms} ms: a new Math measurement");
        seq = l.seq;
        assert_eq!(pops == p_first, channels_due, "{ms} ms: {pops} of {p_first} points");
        assert!(l.ch.iter().all(|c| c.levels.is_some() && c.timing.is_some()), "{ms} ms");
    }
}

/// With one channel off there is no Math stream; the other channel has its values all the same.
#[test]
fn math_source_with_one_channel_off_measures_the_other() {
    for on in 0..2 {
        let mut s = setup();
        s.ch[1 - on].on = false;
        let (l, math, _) = math_source_runs(s, None)(true, 0);
        assert!(l.ch[on].levels.is_some() && l.ch[on].timing.is_some(), "CH{}", on + 1);
        assert!(l.ch[1 - on].levels.is_none() && math.is_none());
    }
}

/// Measure Source Math over runs with an FFT take: one lane per run as always, the channels first,
/// then Math. A run that renews only a channel is no new Math measurement (`LatestMeas::seq` stays,
/// so the statistics do not count it) and the Math values stay those of the Math stream.
#[test]
fn math_source_fft_runs_take_turns_and_count_math_only() {
    let take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };
    let mut run = math_source_runs(setup(), Some(fft::FftRequest::new(take, fft::Window::Hann)));
    let has = |l: &LatestMeas| [0, 1].map(|c| l.ch[c].levels.is_some());
    let (first, _, _) = run(true, 0);
    assert_eq!((has(&first), first.seq), ([true, false], 0));
    let (second, _, _) = run(true, 10);
    assert_eq!((has(&second), second.seq), ([true, true], 0));
    let (third, math, _) = run(true, 20);
    let math = values_of(&math.expect("Math last"));
    assert_eq!((has(&third), third.seq), ([true, true], 1));
    let after = [
        (100, 1),
        (150, 1),
        (500, 1),
        (510, 1),
        (520, 2),
        (600, 2),
        (1000, 2),
        (1010, 2),
        (1020, 3),
    ];
    for (ms, seq) in after {
        let (l, m, _) = run(true, ms);
        assert_eq!((has(&l), l.seq), ([true, true], seq), "{ms} ms");
        assert_eq!(values_of(&m.expect("carried")), math, "{ms} ms");
    }
}
