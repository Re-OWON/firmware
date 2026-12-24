//! Host tests of the shadow step machine on a FIFO model (Bus + Burst): one full run (display spans,
//! measure, 8K FFT) equals the direct results (spans::display_lanes on the record, meas_stream Levels / Timing over the
//! whole measure record in one call, fft_mcu::Run loaded with the whole FFT read), and a failed burst ends the run.
//! Every test has its own arena, ShadowBufs and read-out arbiter (no shared state, no lock).

use super::*;
use crate::acq::Depth;
use crate::spans::EMPTY;
use std::boxed::Box;
use std::vec::Vec;

/// The samples of a channel: a sine of period 97, +-60 codes, plus a deterministic +-5 jitter, so that neighbours and
/// channels differ.
fn record(lane: usize) -> Vec<i8> {
    let code = |k: usize| -> i8 {
        let ph = 2.0 * core::f64::consts::PI * k as f64 / 97.0 + lane as f64;
        ((60.0 * libm::sin(ph)) as i32 + ((k * 7919 + lane * 13) % 11) as i32 - 5) as i8
    };
    (0..65536).map(code).collect()
}

/// The bus of a stopped scope: the model of the read-out (fpga_model::Take, docs/47 section 7) holds one record.
type Model = fpga_model::RegFile<fpga_model::Take>;

/// Ring position of the first sample of a record.
const START: usize = 1000;

/// A whole DUAL record of the setup `s`: sample k of the record = `ch[..][k]`, the trigger at its place. A roll record has
/// no trigger and is the one in flight.
fn take_of(s: &Setup, ch: [&[i8]; 2]) -> fpga_model::Take {
    let acq = s.acq();
    let (n, regs) = (acq.depth.samples() as usize, acq.regs());
    assert!(!regs.single() && !acq.peak_active(), "a DUAL record");
    let roll = acq.roll(s.sweep, s.xy);
    let trigger = (!roll).then_some((acq.trig_sample() as usize, 0));
    let record = fpga_model::Record::new(fpga_model::Fmt::Dual, regs.ring_log2(), START, [&ch[0][..n], &ch[1][..n]], trigger);
    let mut take = fpga_model::Take::held(vec![record.clone()], regs::status::STOPPED | regs::status::DONE_ANY);
    take.live = roll.then_some(record);
    take
}

fn model_of(s: &Setup, ch: [&[i8]; 2]) -> Model {
    let take = take_of(s, ch);
    let (live, roll) = (take.live.clone(), s.acq().roll(s.sweep, s.xy));
    let mut m = fpga_model::RegFile::with(take);
    regs::Bus::set(&mut m, crate::regs::ROLL, roll as u16);
    if roll {
        // ROLL acts at a record start, which drops the record in flight: the filling record comes after the arm
        regs::Bus::strobe(&mut m, crate::regs::CMD_ARM);
        m.live = live;
    }
    m
}

fn model(s: &Setup) -> Model {
    model_of(s, [&record(0), &record(1)])
}

/// The first `n` samples of a channel of the model's record as pops of one lane (the code in the low byte), read
/// from the ring's bytes (docs/47 section 2.1, DUAL).
fn lane_pops(m: &Model, ch: usize, n: usize) -> Vec<u16> {
    let bytes = &m.records[0].bytes;
    (0..n).map(|k| bytes[(2 * (START + k) + ch) % bytes.len()] as u16).collect()
}

/// A model whose first burst fails.
fn failing_model(s: &Setup) -> Model {
    let mut m = model(s);
    m.fail_after = Some(0);
    m
}

/// The bus with the window `win` of the record taken and ready, and the written part.
fn taken(mut m: Model, s: &Setup, win: &Window) -> (Model, crate::take::Partial) {
    let (acq, roll) = (s.acq(), s.acq().roll(s.sweep, s.xy));
    crate::window::write(&mut m, &crate::window::take_window(win), s.place());
    regs::Bus::strobe(&mut m, crate::regs::CMD_TAKE);
    assert!(crate::window::ready(&mut m));
    let part = crate::take::read_part(&mut m, &acq, roll);
    (m, part)
}

/// Both lanes of the display window of `s`, read directly (spans::display_lanes; its columns: tests/display_reads.rs).
fn direct_lanes(m: Model, s: &Setup) -> [[Span; SPAN_COLS]; 2] {
    let win = crate::start::display_window(s, &REC);
    let (mut m, part) = taken(m, s, &win);
    let (mut out, r) = ([[EMPTY; SPAN_COLS]; 2], Render::default());
    let count = crate::window::take_pops(&win);
    crate::spans::display_lanes(&mut m, false, [true; 2], &mut out, r.y, r.vectors, &win, &s.acq(), part, count, &mut Default::default(), None);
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
    assert!(!acq.roll(s.sweep, s.xy) && !acq.deep());
    s
}

const REC: RecordView = RecordView { stopped: true, gen: 7, gain: [1024; 2] };
const FFT8K: FftTake = FftTake { size: FftSize::K8, source: take::FftSource::Ch1 };

fn arena() -> &'static mut Arena {
    Box::leak(Box::new([[0; 2]; ARENA_POINTS]))
}

/// A fresh ShadowBufs that lives for the test.
fn bufs() -> &'static mut ShadowBufs {
    Box::leak(Box::new(ShadowBufs::new()))
}

/// The sizes behind the ShadowBufs note (the fw's Shadow is a main-loop local, its buffers are not).
#[test]
fn shadow_sizes() {
    let (sh, bu) = (core::mem::size_of::<Shadow>(), core::mem::size_of::<ShadowBufs>());
    std::println!("size_of Shadow = {sh} B, ShadowBufs = {bu} B, Plan = {} B", core::mem::size_of::<take::Plan>());
    assert!(bu > 4096 && sh < bu, "Shadow {sh} B, ShadowBufs {bu} B");
}

/// `ShadowBufs::init` (the fw's in-place boot write into its .bss static) gives the values of `new()`, from a 0xAA-filled
/// slot (stale .bss). The exhaustive destructuring stops compiling when a field is added, so `init` cannot silently miss
/// one (item 7 (b)); `hold` is Hold::new() by construction (no Debug / PartialEq), FrameUpload's own
/// fields: spans.rs `init_matches_new`.
#[test]
fn bufs_init_matches_new() {
    let mut slot: Box<core::mem::MaybeUninit<ShadowBufs>> = Box::new(core::mem::MaybeUninit::uninit());
    // SAFETY: a byte fill of the slot's own memory; init then writes every field.
    unsafe { core::ptr::write_bytes(slot.as_mut_ptr().cast::<u8>(), 0xAA, 1) };
    let b = Box::new(ShadowBufs::new());
    let ShadowBufs { frame, meas, view_trace, latest_fft, hold: _ } = ShadowBufs::init(&mut slot);
    assert!(latest_fft.is_none() && b.latest_fft.is_none());
    assert!(meas.iter().all(|m| matches!(m, MeasState::Idle)));
    assert!(view_trace.iter().all(|t| !t.is_valid() && t.peak().is_none()));
    assert!(frame.cur() == b.frame.cur() && frame.shown() == b.frame.shown());
}

/// The SHADOW? compare extents live in the arena after the REF words. Arena free: compare_bufs lends both
/// (disjoint: a REF word write leaves the extents), SHADOWC? (`seen`) answers them for that generation only. Arena
/// owned (a run with an FFT take): neither is lent, `seen` answers None ('-'); `start` drops a kept compare.
#[test]
fn compare_extents_in_arena() {
    let s = setup();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m = model(&s);
    // free arena (no run yet): both lent; the extents are that generation's
    let mark = Span { top: 9, bottom: -9 };
    {
        let (_, seen, words, _) = sh.compare_bufs(7);
        let (seen, words) = (seen.expect("free arena lends the extents"), words.expect("free arena lends the words"));
        *seen = [[mark; SPAN_COLS]; 2];
        *words = [[0xFFFF; refwave::COLS]; refwave::SLOTS];
    }
    assert_eq!(sh.seen(7), Some(&[[mark; SPAN_COLS]; 2]), "REF words leave the extents");
    assert_eq!(sh.seen(8), None, "another generation");
    // the REF words alone (ref_arena) leave them too
    *sh.ref_arena().unwrap() = [[0x1234; refwave::COLS]; refwave::SLOTS];
    assert_eq!(sh.seen(7), Some(&[[mark; SPAN_COLS]; 2]));
    // owned arena: a run with an FFT take (Owner::Run); start drops the compare
    let carries = sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, Holder::Shadow, None);
    assert_eq!(carries, Ok(true));
    assert!(sh.active());
    assert_eq!(sh.seen(7), None, "start drops the compare");
    {
        let (_, seen, words, _) = sh.compare_bufs(7);
        assert!(seen.is_none());
        assert_eq!(words.err(), Some("shadow run"));
    }
    assert_eq!(sh.seen(7), None, "owned arena: '-'");
    // the run fills the arena; once it is free again a new compare lends the extents afresh
    run(&mut sh, &mut m, &s);
    assert_eq!(sh.seen(7), None);
    let (_, seen, words, _) = sh.compare_bufs(7);
    assert!(seen.is_some() && words.is_ok());
    assert!(sh.seen(7).is_some());
}

/// Runs the started plan to its end (main.rs order: a pending deferred compute step, else the plan step).
fn run(sh: &mut Shadow, m: &mut Model, s: &Setup) -> usize {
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
fn full_run_equals_direct() {
    let s = setup();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m = model(&s);
    let carries = sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, crate::readout::Holder::Shadow, None);
    assert_eq!(carries, Ok(true));
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
    // measure and FFT popped by bursts, the display by register reads
    assert!(m.burst_pops >= FftSize::K8.n() as usize && (m.pops as usize - m.burst_pops) > 0, "{} {}", m.burst_pops, (m.pops as usize - m.burst_pops));

    // spans: the same window read directly
    let win = crate::start::display_window(&s, &REC);
    let acq = s.acq();
    let direct = direct_lanes(model(&s), &s);
    for ch in 0..2 {
        assert!(direct[ch].iter().any(|sp| !sp.is_empty()), "lane {ch}: empty direct spans");
        assert_eq!(sh.spans()[ch], direct[ch], "spans lane {ch}");
    }

    // The 8K run measured the due lane 0 only; the next run (same ms, lane 0 now fresh) measures lane 1
    // and carries lane 0's values: both lanes' results stand
    assert!(sh.meas(0).levels.is_some() && sh.meas(1).levels.is_none() && sh.meas(1).timing.is_none());
    let mut m = model(&s);
    assert_eq!(sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, crate::readout::Holder::Shadow, None),
               Ok(true));
    run(&mut sh, &mut m, &s);

    // measure: Levels over the lane's measure record, Timing over its codes, each in one call
    let n = {
        let cfg = take::Config { display: win, depth: acq.depth.samples(), ch_on: acq.ch_on, measure: true, measure_math: false, fft: Some(FFT8K),
                                 defer_compute: false, arena_busy: false, decode: None, meas_age: None };
        Plan::new(cfg).unwrap().measure_pops() as usize
    };
    for ch in 0..2 {
        let pops = &lane_pops(&m, ch, n)[..];
        let mut lv = Levels::default();
        lv.add(pops);
        let levels = lv.finish();
        let mut t = Timing::with_pairs(Levels2::of(levels.as_ref().unwrap()).unwrap(), acq.peak_active());
        let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
        t.add(&codes[..]);
        let got = sh.meas(ch);
        assert_eq!(got.levels, levels, "levels lane {ch}");
        assert_eq!(got.timing, Some(t.finish()), "timing lane {ch}");
        assert!(got.timing.unwrap().period().is_some(), "lane {ch}: no period in the test signal");
    }

    // 8K FFT: one read of 8192 pops of CH1 loaded at once, then every compute step
    let mut direct = fft_mcu::Run::view(FftSize::K8, fft::Window::Hann, fft_mcu::Fold::default(), true);
    let a = arena();
    direct.load(0, 0, &lane_pops(&m, 0, FftSize::K8.n() as usize), a);
    for step in 0..FFT_COMPUTE_STEPS {
        direct.compute(0, step, a);
    }
    sh.fft_with(|f| {
        let f = f.expect("no FFT result");
        assert_eq!((f.gen, f.kept, f.take), (7, false, FFT8K));
        assert_eq!(f.spectrum, direct.spectrum(), "8K spectrum");
    });
}

/// `SHADOWF?` without a page answers from the newest finished FFT run while the next loop run is
/// Running (the run-bound FFT result / pages are gone then); a changed record or setup, and a finished run without an
/// FFT take, end it.
#[test]
fn latest_fft_summary_survives_a_running_loop_run() {
    let s = setup();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m = model(&s);
    let start = |sh: &mut Shadow, m: &mut Model, fft| sh.start(m, Some(&s), true, 0, fft, false, false, REC, crate::readout::Holder::Shadow, None);
    assert_eq!(start(&mut sh, &mut m, Some((FFT8K, fft::Window::Hann, false))), Ok(true));
    assert!(sh.latest_fft(Some(&s), REC).is_none(), "no summary before the first Done");
    run(&mut sh, &mut m, &s);
    let done = sh.latest_fft(Some(&s), REC).expect("summary after Done");
    assert_eq!((done.gen, done.kept, done.take, done.window), (7, false, FFT8K, fft::Window::Hann));
    sh.fft_with(|f| assert_eq!((done.peak_bin, done.peak_code), (f.unwrap().spectrum.peak_bin, f.unwrap().spectrum.peak_code)));

    // the next loop run is Running: the page source is gone, the summary stays
    let mut m = model(&s);
    assert_eq!(start(&mut sh, &mut m, Some((FFT8K, fft::Window::Hann, false))), Ok(true));
    assert_eq!(sh.outcome, Outcome::Running);
    assert!(sh.current(Some(&s), REC).is_none(), "the run-bound result is gone while Running");
    sh.fft_with(|f| assert!(f.is_none(), "pages stay run-bound"));
    let running = sh.latest_fft(Some(&s), REC).expect("summary while a run is Running");
    assert_eq!((running.gen, running.peak_bin, running.peak_code), (done.gen, done.peak_bin, done.peak_code));

    // another record generation or setup: no summary
    assert!(sh.latest_fft(Some(&s), RecordView { stopped: true, gen: 8, gain: [1024; 2] }).is_none());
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
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m = failing_model(&s);
    assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None), Ok(false));
    run(&mut sh, &mut m, &s);
    assert_eq!(sh.outcome, Outcome::Failed("measure DMA pop error"));
    assert_eq!(m.burst_pops, 0);
}

use crate::readout::{Holder, ReadOut};

fn fresh() -> (Shadow<'static>, &'static ReadOut) {
    let ro = crate::readout::leaked();
    (Shadow::new(arena(), bufs(), ro, no_cycles), ro)
}

/// A run that reaches Done releases its claim.
#[test]
fn done_releases_the_shadow_claim() {
    let s = setup();
    let (mut sh, ro) = fresh();
    let mut m = model(&s);
    assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, Holder::Shadow, None), Ok(false));
    assert!(ro.is_held(Holder::Shadow), "the run holds from start");
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    assert!(!ro.is_held(Holder::Shadow));
    assert!(!ro.is_held(Holder::ShadowLoop));
}

/// Abort mid-run and a failed poll (burst error, changed record) end with no claim held.
#[test]
fn abort_and_failed_poll_release_the_claims() {
    let s = setup();
    for who in [Holder::Shadow, Holder::ShadowLoop] {
        // abort after some polls
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, who, None), Ok(false));
        for _ in 0..3 {
            sh.poll(&mut m, Some(&s), 0, REC, &mut ());
        }
        assert!(sh.active() && ro.is_held(who), "mid-run");
        sh.abort(&mut m);
        assert!(!sh.active());
        assert!(!ro.is_held(Holder::Shadow) && !ro.is_held(Holder::ShadowLoop), "abort {who:?}");
        // a failed poll: the burst error
        let (mut sh, ro) = fresh();
        let mut m = failing_model(&s);
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, who, None), Ok(false));
        run(&mut sh, &mut m, &s);
        assert_eq!(sh.outcome, Outcome::Failed("measure DMA pop error"));
        assert!(!ro.is_held(Holder::Shadow) && !ro.is_held(Holder::ShadowLoop), "burst error {who:?}");
        // a failed poll: the record changed under the run
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, who, None), Ok(false));
        let other = RecordView { stopped: true, gen: REC.gen + 1, gain: [1024; 2] };
        let mut passes = 0;
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, other, &mut ());
            passes += 1;
            assert!(passes < 100_000, "run does not end");
        }
        assert!(matches!(sh.outcome, Outcome::Failed(_)), "{:?}", sh.outcome);
        assert!(!ro.is_held(Holder::Shadow) && !ro.is_held(Holder::ShadowLoop), "record changed {who:?}");
    }
}

/// A Screen or Csv claim makes `start` refuse (the table: Shadow refuses both) and no CMD_TAKE is written.
#[test]
fn start_is_busy_while_screen_or_csv_holds() {
    let s = setup();
    for holder in [Holder::Screen, Holder::Csv] {
        let (mut sh, ro) = fresh();
        let mut m = model(&s);
        let _held = ro.claim(holder).unwrap();
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, Holder::Shadow, None), Err("read-out busy"), "{holder:?}");
        assert_eq!(m.writes_to(crate::regs::addr::CMD_TAKE), 0, "no CMD_TAKE under {holder:?}");
        assert!(!sh.active() && !ro.is_held(Holder::Shadow));
    }
}

/// The drawn composite lane 1 follows a trace-restarting FFT view change (Zoom / Mode /
/// Window) within a few loop runs, whatever the press hits: between runs, a run carrying a fresh take, a kept run with
/// a deferred FFT pending. Loop emulation of fw pass/shadow.rs: FFT pacing (may_keep on 2 of 3 runs), deferred compute
/// on, a compute step before each plan step while one is pending, the span upload after the run's Done.
#[test]
fn fft_view_change_reaches_the_drawn_lane() {
    use crate::fft_view;
    let s = setup();
    let cfg0 = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let cfg1 = fft::Fft { zoom: 1, ..cfg0 };
    // the expected drawing of a config: the whole record's spectrum, one Normal trace update
    let want = |cfg: &fft::Fft| {
        let mut r = fft_mcu::Run::view(FftSize::K8, cfg.window, fft_mcu::Fold { start: 0, zoom: cfg.zoom }, true);
        let a = arena();
        r.load(0, 0, &lane_pops(&model(&s), 0, FftSize::K8.n() as usize), a);
        for step in 0..FFT_COMPUTE_STEPS {
            r.compute(0, step, a);
        }
        let mut t = fft_view::Trace::new();
        t.update(r.cols(), cfg.mode, cfg.avg_k);
        let mut out = [EMPTY; SPAN_COLS];
        fft_view::view_spans(&t, cfg, &mut out);
        out
    };
    let (want0, want1) = (want(&cfg0), want(&cfg1));
    assert!(want0 != want1, "premise: zoom x2 changes the drawing");
    // press_at: the plan step (counted over the whole loop, from run 1) at which the view changes; every step of runs
    // 1..6 is tried, then RUNS_AFTER runs (2 pacer periods) must show the new view
    const RUNS_AFTER: usize = 6;
    for press_at in 0usize.. {
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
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
            sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), may_keep, true, REC, Holder::Shadow, None)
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
        assert!(shown == want1, "press_at {press_at} (of {steps} steps): drawn lane 1 {} the zoom x1 trace",
                if shown == want0 { "still =" } else { "!= (and not the zoom x2)" });
    }
}

/// The Math trace on lane 1 from the FIFO model. The same sine on both
/// lanes (+-40 codes, no jitter: A+B stays inside the screen rows) gives A-B = the zero row in all 300 columns and
/// A+B = 2x the CH1 span +- 1 row; CH1's lane equals the direct read of the lane (the paired read leaves it as is).
/// A PASS display window (every sample one point) is the base case; a ZIP window's (max, min) pairs combine as
/// interval bounds, so there A-B of the same sine = the band [min - max, max - min] about the zero
/// row (`math_trace_zip_bounds`).
#[test]
fn math_trace_on_lane_2() {
    let s = (0..crate::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| !s.acq().roll(s.sweep, s.xy) && crate::start::display_window(s, &REC).mode == crate::window::Mode::Pass)
        .expect("a PASS timebase");
    let (sub, add, ch1) = math_lanes(&s);
    for (x, sp) in sub.iter().enumerate() {
        assert_eq!(*sp, Span { top: 0, bottom: 0 }, "A-B column {x}: the zero row");
    }
    for (x, (m, c)) in add.iter().zip(&ch1).enumerate() {
        assert!((m.top as i32 - 2 * c.top as i32).abs() <= 1 && (m.bottom as i32 - 2 * c.bottom as i32).abs() <= 1,
                "A+B column {x}: {m:?} vs 2 x {c:?}");
    }
}

/// In a ZIP window (the default 8K setup): A+B = 2x the CH1 span exactly (min+min.. max+max), A-B = the interval
/// bound of the pair: symmetric about the zero row, as tall as the CH1 column's zip spread (min - max .. max - min).
#[test]
fn math_trace_zip_bounds() {
    let s = setup();
    assert!(matches!(crate::start::display_window(&s, &REC).mode, crate::window::Mode::Zip(_)));
    let (sub, add, ch1) = math_lanes(&s);
    for (x, ((d, m), c)) in sub.iter().zip(&add).zip(&ch1).enumerate() {
        assert!((m.top as i32 - 2 * c.top as i32).abs() <= 1 && (m.bottom as i32 - 2 * c.bottom as i32).abs() <= 1,
                "A+B column {x}: {m:?} vs 2 x {c:?}");
        assert!(d.top >= 0 && d.top as i32 == -(d.bottom as i32) && d.top as i32 <= c.top as i32 - c.bottom as i32,
                "A-B column {x}: {d:?} (CH1 {c:?})");
    }
}

/// The owner of span lane 1 (chan_math::LaneOwner): the FFT view when on, else Math when set, else CH2.
fn lane1_owner(sh: &Shadow) -> crate::chan_math::LaneOwner {
    let fft_on = sh.res.fft_view.is_some_and(|f| f.on);
    match crate::chan_math::LaneOwner::of(fft_on, sh.res.math.op) {
        crate::chan_math::LaneOwner::Ch2 if sh.bufs.hold.trend_owner() => crate::chan_math::LaneOwner::Trend,
        owner => owner,
    }
}

/// The (A-B, A+B, CH1) lanes of runs of `s` on the same sine in both channels; asserts the CH1 lane of both math runs
/// = the direct read of the lane, all columns drawn, and the owner enum (Math while set, CH2 after Off).
fn math_lanes(s: &Setup) -> ([Span; SPAN_COLS], [Span; SPAN_COLS], [Span; SPAN_COLS]) {
    let sine: Vec<i8> = (0..65536).map(|k| (40.0 * libm::sin(2.0 * core::f64::consts::PI * k as f64 / 97.0)) as i32 as i8).collect();
    let s = *s;
    let held = || model_of(&s, [&sine, &sine]);
    let acq = s.acq();
    assert_eq!(acq.ch_on, [true, true], "both lanes on (chan_math::ch_on_with_math)");
    let ch1 = direct_lanes(held(), &s)[0];
    assert!(ch1.iter().all(|sp| !sp.is_empty()), "CH1 drawn in all columns");
    let lanes = |op: u8| {
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        let mut m = held();
        sh.set_math(op, [1, 1], false);
        assert_eq!(lane1_owner(&sh), crate::chan_math::LaneOwner::Math);
        sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
        run(&mut sh, &mut m, &s);
        assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
        [sh.spans()[0], *sh.shown_lane2()]
    };
    let sub = lanes(2);
    assert_eq!(sub[0], ch1, "A-B run: CH1 lane");
    let add = lanes(1);
    assert_eq!(add[0], ch1, "A+B run: CH1 lane");
    assert!(add[1].iter().all(|sp| !sp.is_empty()) && add[1].iter().any(|sp| sp.top > 50), "A+B drawn, 2x tall");
    // Math off: lane 1 = CH2 again (the owner enum's default)
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    sh.set_math(0, [1, 1], false);
    assert_eq!(lane1_owner(&sh), crate::chan_math::LaneOwner::Ch2);
    (sub[1], add[1], ch1)
}

/// The A+B run draws CH1 on lane 0, CH2 on lane 1 (= its direct read) and the Math trace on lane 2; the
/// upload writes all three lanes (S 3 = the Math trace).
#[test]
fn math_on_lane_2_keeps_ch2() {
    let s = (0..crate::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| !s.acq().roll(s.sweep, s.xy) && crate::start::display_window(s, &REC).mode == crate::window::Mode::Pass)
        .expect("a PASS timebase");
    let (_, add, ch1) = math_lanes(&s);
    let sine: Vec<i8> = (0..65536).map(|k| (40.0 * libm::sin(2.0 * core::f64::consts::PI * k as f64 / 97.0)) as i32 as i8).collect();
    let held = || model_of(&s, [&sine, &sine]);
    let ch2 = direct_lanes(held(), &s)[1];
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m = held();
    sh.set_math(1, [1, 1], false);
    sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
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

/// Trend draws on lane 2 (hold::Hold::draw_trend of the ring), lane 1 keeps CH2 (the run's own read).
#[test]
fn trend_on_lane_2_keeps_ch2() {
    let s = setup();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    sh.hold().set_trend_owner(true);
    for k in 0..40 {
        sh.hold().trend_push(0, k * 10, false);
    }
    sh.hold().set_trend_range(Some((0, 400)));
    let mut want = [EMPTY; SPAN_COLS];
    sh.hold().draw_trend(&mut want);
    assert_eq!(want.iter().filter(|s| !s.is_empty()).count(), 40);
    let mut m = model(&s);
    sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    let mut port = crate::span_port::SpanPort::bus();
    assert!(sh.bufs.frame.pass(&mut port, true).uploaded);
    assert_eq!(sh.shown_lane2(), &want, "Trend on lane 2");
    let drawn = |lane: &[Span; SPAN_COLS]| lane.iter().filter(|s| !s.is_empty()).count() >= 280;
    assert!(sh.spans()[1] != want && drawn(&sh.spans()[1]), "lane 1 = CH2 drawn");
    assert!(drawn(&sh.spans()[0]), "lane 0 = CH1 drawn");
}

/// AxB of a bin-centred tone f (8K record, `CYCLES` periods) of amplitude A on both
/// lanes (around each channel's ground `pos`) = A^2 / 2 x (1 - cos 2 f): the Math FFT source (8K, paired chunks per
/// read through fft_mcu::Run::load) peaks at bin 2f, and the Math measure source (Levels / Timing, the slot of
/// `Lane::Math`, slot 0) measures the period of 2f within 1 step and the mean A^2 / 2 (math units: A = 2 div ->
/// 2 div = 50 codes) within 1 code.
#[test]
fn math_source_fft_and_measure() {
    const CYCLES: usize = 100;
    const A: f64 = 50.0; // codes = 2 div
    let s = setup();
    let acq = s.acq();
    assert_eq!(acq.ch_on, [true, true]);
    let n = FftSize::K8.n() as usize;
    let lane = |c: usize| -> Vec<i8> {
        (0..65536)
            .map(|k| {
                let v = s.ch[c].pos as f64 + A * libm::sin(2.0 * core::f64::consts::PI * (CYCLES * k) as f64 / n as f64);
                libm::round(v) as i32 as i8
            })
            .collect()
    };
    let held = || model_of(&s, [&lane(0), &lane(1)]);
    let mut m = held();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    sh.set_math(3, [1, 1], true); // AxB, Measure Source Math
    let math_take = FftTake { size: FftSize::K8, source: take::FftSource::Math };
    let started = sh.start(&mut m, Some(&s), true, 0, Some((math_take, fft::Window::Hann, false)), false, false, REC,
                           crate::readout::Holder::Shadow, None);
    assert_eq!(started, Ok(true));
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{:?}", sh.outcome);
    sh.fft_with(|f| {
        let f = f.expect("no FFT result");
        assert_eq!(f.take, math_take);
        assert_eq!(f.spectrum.peak_bin as usize, 2 * CYCLES, "FFT peak bin");
    });
    let got = sh.meas(Lane::Math.slot());
    let levels = got.levels.expect("Math levels");
    let mean_codes = levels.mean_milli(0) as f64 / 1000.0;
    assert!((mean_codes - A * A / 50.0).abs() <= 1.0, "mean {mean_codes} codes vs A^2 / 2 = {}", A * A / 50.0);
    let period_steps = got.timing.and_then(|t| t.period()).expect("Math period") as f64 / 256.0;
    let want = n as f64 / (2 * CYCLES) as f64;
    assert!((period_steps - want).abs() <= 1.0, "period {period_steps} steps vs {want} (2f)");
    // the CH1 FFT / measure of the same record: the tone at bin f, mean = its ground (lane 0's FIFO, not the Math stream)
    let mut sh1 = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let mut m1 = held();
    sh1.set_math(3, [1, 1], false);
    sh1.start(&mut m1, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, crate::readout::Holder::Shadow, None)
        .unwrap();
    run(&mut sh1, &mut m1, &s);
    sh1.fft_with(|f| assert_eq!(f.expect("CH1 FFT").spectrum.peak_bin as usize, CYCLES, "CH1 FFT peak bin"));
    let ch1 = sh1.meas(0).levels.expect("CH1 levels");
    assert!((ch1.mean_milli(s.ch[0].pos) as f64 / 1000.0).abs() <= 1.0, "CH1 mean = its ground");
}

/// The Hold mode reaches the finished frame (`hold_frame` before `finished`): a running record feeds it (the
/// held view of one record = its spans), a STOP-held record with nothing fed passes the spans unchanged.
#[test]
fn hold_mode_reaches_the_finished_frame() {
    let s = setup();
    let once = |sh: &mut Shadow, rec: RecordView| {
        let mut m = model(&s);
        sh.start(&mut m, Some(&s), true, 0, None, false, false, rec, crate::readout::Holder::Shadow, None).unwrap();
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, rec, &mut ());
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        *sh.spans()
    };
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let normal = once(&mut sh, REC);
    sh.set_hold(1);
    assert_eq!(once(&mut sh, REC), normal, "held record, nothing fed: spans unchanged");
    assert_eq!(sh.hold().column(0, 150), None);
    let live = RecordView { stopped: false, gen: 7, gain: [1024; 2] };
    assert_eq!(once(&mut sh, live), normal, "Average of one record = its spans");
    for c in 0..SPAN_COLS {
        assert_eq!(sh.hold().column(0, c).unwrap_or(EMPTY), normal[0][c], "column {c}");
    }
}

/// An FFT view of N = 4096 / 2048 / 1024 (size_shift 1..3) on the 8K take (the loop's K8) is the view
/// of that run: its finished run keeps the view (`LatestFft::view`), the spectrum peaks at view bin CYCLES >> shift (a
/// tone of CYCLES periods in the 8K record, CYCLES = 256 on the bin grid of every shift), at the 8K peak level.
#[test]
fn small_n_view_matches_the_8k_take() {
    const CYCLES: usize = 256;
    let s = setup();
    let lane = |c: usize| -> Vec<i8> {
        (0..65536)
            .map(|k| {
                let v = s.ch[c].pos as f64 + 40.0 * libm::sin(2.0 * core::f64::consts::PI * (CYCLES * k) as f64 / 8192.0);
                libm::round(v) as i32 as i8
            })
            .collect()
    };
    let mut level = None;
    for shift in 0u8..=3 {
        let view = fft::Fft { on: true, size: fft::Size::from_code(shift).unwrap(), ..fft::Fft::DEFAULT };
        let mut m = model_of(&s, [&lane(0), &lane(1)]);
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        sh.set_fft_view(&view);
        let take = fft::view_take(Some(view), [true, true]).unwrap();
        assert_eq!(take.0, FFT8K, "every N <= 8192 takes K8");
        sh.start(&mut m, Some(&s), true, 0, Some(take), false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
        run(&mut sh, &mut m, &s);
        sh.fft_with(|f| {
            let f = f.expect("no FFT result");
            assert!(f.view.is_some(), "shift {shift}: the run carries the view");
            assert_eq!(f.spectrum.peak_bin as usize, CYCLES >> shift, "shift {shift}: peak bin");
            let l = *level.get_or_insert(f.spectrum.peak_code);
            assert_eq!(f.spectrum.peak_code, l, "shift {shift}: same level");
        });
    }
}

/// The FFT is switched off while a run that draws it is under way: its frame is held as the FFT trace it is, so the next
/// run's CH2 (or, after CH1+CH2, CH1 and CH2) does not join it.
#[test]
fn hold_takes_the_lane_owner_from_the_drawn_frame() {
    let s = setup();
    for source in [fft::Source::Ch1, fft::Source::Both { next_ch2: false }] {
        let on = fft::Fft { on: true, size: fft::Size::K8, source, ..fft::Fft::DEFAULT };
        let mut frames = [HoldMode::Normal, HoldMode::Envelope].map(|mode| {
            let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
            sh.set_hold(mode as u8);
            let live = RecordView { stopped: false, ..REC };
            for take in [Some((FFT8K, on.window, false)), None] {
                sh.set_fft_view(&fft::Fft { on: take.is_some(), ..on });
                let mut m = model(&s);
                assert!(sh.start(&mut m, Some(&s), true, 0, take, false, false, live, crate::readout::Holder::Shadow, None).is_ok());
                sh.poll(&mut m, Some(&s), 0, live, &mut ());
                sh.set_fft_view(&fft::Fft { on: false, ..on });
                while sh.active() {
                    if sh.compute_pending() { sh.compute_step(Some(&s)); } else { sh.poll(&mut m, Some(&s), 0, live, &mut ()); }
                }
            }
            *sh.spans()
        });
        let [normal, held] = &mut frames;
        assert!(normal[0] == held[0] && normal[1] == held[1], "{source:?}: the held frame has the FFT trace in it");
    }
}

/// The same record every run: under every Hold mode lane 1 shows what an unheld run draws, whatever owned lane 1 or
/// however the FFT was drawn before (one-channel FFT on / off, level, zoom), running and in STOP; lane 0 keeps its hold.
#[test]
fn hold_never_mixes_the_owners_of_lane_1() {
    let s = setup();
    let on = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let off = fft::Fft { on: false, ..on };
    let raised = fft::Fft { ref_code: on.ref_code + 210, ..on };
    let seq = [(off, false), (on, true), (raised, true), (off, true), (off, false), (on, false), (raised, false), (raised, true),
               (off, false), (on, false), (on, true), (off, true)];
    for mode in [HoldMode::Average, HoldMode::Envelope, HoldMode::Persist] {
        let new = || Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        let (mut held, mut plain) = (new(), new());
        held.set_hold(mode as u8);
        for (i, (view, stopped)) in seq.into_iter().enumerate() {
            for sh in [&mut held, &mut plain] {
                sh.set_fft_view(&view);
                let rec = RecordView { stopped, ..REC };
                let take = view.on.then_some((FFT8K, view.window, false));
                let mut m = model(&s);
                assert!(sh.start(&mut m, Some(&s), true, 0, take, false, false, rec, crate::readout::Holder::Shadow, None).is_ok());
                while sh.active() {
                    if sh.compute_pending() { sh.compute_step(Some(&s)); } else { sh.poll(&mut m, Some(&s), 0, rec, &mut ()); }
                }
            }
            let (h, p) = (held.spans(), plain.spans());
            assert!(h[0] == p[0], "{mode:?} step {i}: lane 0");
            assert!(h[1] == p[1], "{mode:?} step {i}: lane 1 mixes two owners");
        }
    }
}

/// A CH1+CH2 FFT view takes both lanes and no hold runs over it; leaving CH1+CH2 returns lane 0 to the CH1 time trace
/// and the hold mode feeds again within one finished run.
#[test]
fn leaving_ch1_ch2_returns_lane_0_to_the_time_trace_and_hold_feeds_again() {
    let s = setup();
    let live = RecordView { stopped: false, gen: 7, gain: [1024; 2] };
    let run = |sh: &mut Shadow, take: Option<(FftTake, fft::Window, bool)>| {
        let mut m = model(&s);
        sh.start(&mut m, Some(&s), true, 0, take, false, false, live, Holder::Shadow, None).unwrap();
        while sh.active() {
            sh.poll(&mut m, Some(&s), 0, live, &mut ());
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        *sh.spans()
    };
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let time_trace = run(&mut sh, None);
    sh.set_hold(1);
    sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, source: fft::Source::Both { next_ch2: false }, ..fft::Fft::DEFAULT });
    run(&mut sh, Some((FFT8K, fft::Window::Hann, false)));
    let both = run(&mut sh, Some((FftTake { source: take::FftSource::Ch2, ..FFT8K }, fft::Window::Hann, false)));
    assert!(both[0] != time_trace[0], "premise: lane 0 shows the CH1 spectrum");
    assert_eq!(sh.hold().column(0, 150), None, "no hold fed over the CH1+CH2 view");
    // leave CH1+CH2: FFT off, the next finished run is the plain frame again, and the hold takes it
    sh.set_fft_view(&fft::Fft::DEFAULT);
    let back = run(&mut sh, None);
    assert_eq!(back[0], time_trace[0], "lane 0 = the CH1 time trace within one run");
    assert!(sh.hold().column(0, 150).is_some(), "the hold feeds again");
}

/// The FFT pacing decision of `Shadow::start` over all 16 inputs, against the rule in priority order (8K and 16K
/// alike).
#[test]
fn fft_pace_truth_table() {
    for i in 0..16u8 {
        let b = |k: u8| i & (1 << k) != 0;
        let (keepable, loaded_same, defer, may_keep) = (b(0), b(1), b(2), b(3));
        // (keep_next, defer_now, keep_last)
        let want = if !keepable {
            (false, false, false)
        } else if defer && loaded_same {
            // compute overlap: a run over the pending FFT defers its own take too (FftWait) unless the pacer skips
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

/// The record generation of the loop runs of the overlap tests: one generation in RUN (acquire.rs bumps it only at start, select_segment,
/// run_stop, shot_hold, shot_release; FftState::gen must equal it for a result to be kept, so runs of different
/// generations are no keep / defer chain). The runs are told apart by their spectra (`overlap_direct`).
const LOOP_GEN: u32 = 5;

/// The record of overlap run `k` on lane 0: the test record read at every (k + 1)-th pop (another frequency per run,
/// so a spectrum or a Timing from the wrong run's codes does not match).
fn overlap_record(m: &mut Model, k: usize) {
    let base = record(0);
    let v: Vec<i8> = (0..base.len()).map(|n| base[n * (k + 1) % base.len()]).collect();
    m.records = take_of(&setup(), [&v, &record(1)]).records;
}

/// The 8K Hann spectrum of `overlap_record` k, computed directly in an own arena.
fn overlap_direct(k: usize) -> Spectrum {
    let mut m = model(&setup());
    overlap_record(&mut m, k);
    let mut direct = fft_mcu::Run::view(FftSize::K8, fft::Window::Hann, fft_mcu::Fold::default(), true);
    let a = arena();
    direct.load(0, 0, &lane_pops(&m, 0, FftSize::K8.n() as usize), a);
    for step in 0..FFT_COMPUTE_STEPS {
        direct.compute(0, step, a);
    }
    direct.spectrum()
}

/// One fw pass of the compute overlap (fw pass/shadow.rs order): the pending deferred compute step first when no run
/// is active, when the run's FFT pops wait for it (`fft_pop_waits`) or when `spread` says so; else the plan step,
/// and a compute step after a READY wait that did not advance. While the FFT pops wait, `poll` pops nothing and
/// leaves the arena as it is. Returns whether a compute step ran.
fn overlap_pass(sh: &mut Shadow, m: &mut Model, s: &Setup, rec: RecordView, spread: bool) -> bool {
    if sh.compute_pending() && (!sh.active() || sh.fft_pop_waits() || spread) {
        if sh.fft_pop_waits() {
            let (pops, arena) = (m.pops, sh.arena.as_flattened().to_vec());
            assert!(!sh.poll(m, Some(s), 0, rec, &mut ()), "the FFT pop ran over the pending compute");
            assert!(m.pops == pops && sh.arena.as_flattened() == &arena[..], "a waiting FFT pop touched the FIFO or the arena");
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

/// Arena safety of the compute overlap, 8K: every loop run carries the deferred take and starts
/// in the pass the run before it ended, with that run's compute still pending. For every compute spread (never
/// outside the wait at the FFT pops .. every `n`-th pass) each run's published spectrum is the direct FFT of its own
/// record, its Timing (replayed from the FFT input codes in the arena) the direct Timing of its own record, and
/// the pending compute is finished before the first FFT pop of the next run (`overlap_pass` checks the wait).
#[test]
fn overlap_fft_pops_wait_for_the_pending_compute() {
    const RUNS: usize = 6;
    // An FFT run measures one lane; CH2 off = the FFT lane (replay) is the due one in every run
    let mut s = setup();
    s.ch[1].on = false;
    let acq = s.acq();
    let take = Some((FFT8K, fft::Window::Hann, false));
    let direct: Vec<Spectrum> = (0..RUNS).map(overlap_direct).collect();
    assert!(direct[1] != direct[2] && direct[2] != direct[3], "premise: the runs' spectra differ");
    let n = {
        let cfg = take::Config { display: crate::start::display_window(&s, &REC), depth: acq.depth.samples(), ch_on: acq.ch_on, measure: true,
                                 measure_math: false, fft: Some(FFT8K), defer_compute: true, arena_busy: false, decode: None, meas_age: None };
        Plan::new(cfg).unwrap().measure_pops() as usize
    };
    for every in [0usize, 1, 2, 3, 5, 11] {
        let (mut sh, _ro) = fresh();
        let (mut waits, mut passes, mut in_run) = (0usize, 0usize, 0usize);
        for k in 0..RUNS {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            let mut m = model(&s);
            overlap_record(&mut m, k);
            // run 0: no result to keep (compute in the plan); run 1: deferred; runs 2..: deferred over a pending one
            let pending = sh.compute_pending();
            assert_eq!(pending, k >= 2, "every {every} run {k}: the run before left its compute pending");
            assert_eq!(sh.start(&mut m, Some(&s), true, 1000 * k as u32, take, false, true, rec, Holder::ShadowLoop, None), Ok(true), "run {k}");
            assert_eq!(sh.compute_pending(), pending, "every {every} run {k}: the start keeps the pending FFT");
            while sh.active() {
                waits += sh.fft_pop_waits() as usize;
                passes += 1;
                in_run += overlap_pass(&mut sh, &mut m, &s, rec, every != 0 && passes % every == 0) as usize;
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "every {every} run {k}: {:?}", sh.outcome);
            // the Timing of this run's own codes
            let pops = &lane_pops(&m, 0, n)[..];
            let mut lv = Levels::default();
            lv.add(pops);
            let mut t = Timing::with_pairs(Levels2::of(lv.finish().as_ref().unwrap()).unwrap(), acq.peak_active());
            let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
            t.add(&codes[..]);
            assert_eq!(sh.meas(0).timing, Some(t.finish()), "every {every} run {k}: Timing of the own record");
            // shown at this Done: the run before's result (run 0: its own; run 1: run 0's, kept)
            let shown = k.saturating_sub(1);
            sh.fft_with(|f| {
                let f = f.expect("no FFT result");
                assert_eq!(f.gen, LOOP_GEN, "every {every} run {k}: the shown result's record generation");
                assert!(f.spectrum == direct[shown], "every {every} run {k}: the spectrum of run {shown}");
            });
        }
        // the last run's compute, no run active
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        sh.fft_with(|f| assert!(f.is_some_and(|f| f.spectrum == direct[RUNS - 1]), "every {every}: the last result"));
        assert!(if every == 0 { waits > 0 && in_run == (RUNS - 2) * FFT_COMPUTE_STEPS as usize } else { in_run > 0 },
                "every {every}: {waits} waiting passes, {in_run} compute steps inside runs");
    }
}

/// Compute overlap: an abort (a new start, a host read-out) of a run whose take still waits leaves the pending FFT
/// of the run before it computing (its record is complete); an abort after the run's own FFT pops drops that take.
#[test]
fn overlap_abort_keeps_the_pending_fft() {
    let s = setup();
    let take = Some((FFT8K, fft::Window::Hann, false));
    for own_pops in [false, true] {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        for k in 0..3 {
            overlap_record(&mut m, k);
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            assert_eq!(sh.start(&mut m, Some(&s), true, 0, take, false, true, rec, Holder::ShadowLoop, None), Ok(true));
            if k == 2 {
                // run 2 over the pending compute of run 1: up to its waiting FFT pop, or past its first FFT pop
                let mut passes = 0;
                while !sh.fft_pop_waits() {
                    assert!(sh.poll(&mut m, Some(&s), 0, rec, &mut ()), "run 2 ends before its FFT pops");
                }
                while own_pops && (sh.fft_pop_waits() || passes == 0) {
                    passes += !overlap_pass(&mut sh, &mut m, &s, rec, false) as usize;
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
        sh.fft_with(|f| assert!(f.is_some_and(|f| f.spectrum == overlap_direct(1)), "own pops {own_pops}"));
    }
}

/// The FIFO model with READY one poll late after every CMD_TAKE / CMD_REWINDOW: `late_pass` sets `late` behind each
/// Take step (after its own bus traffic), the next STATUS read (the WaitReady poll) has TAKE_READY clear. On the unit a re-window's READY comes ~2.2 ms after the command (LOOP? log of the unit),
/// so a pass polls it not ready: the READY wait that carries a compute step
/// (app::shadow_loop::compute_in_wait). `Model` alone is READY at once (no pass waits).
struct LateReady {
    m: Model,
    late: bool,
}

impl Bus for LateReady {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.m.write_raw(reg, value)
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.m.read_raw(reg)
    }
    fn read_row(&mut self, row: regs::ReadRow) -> u16 {
        let v = self.m.read_row(row);
        if row == regs::STATUS && core::mem::take(&mut self.late) { v & !regs::status::TAKE_READY } else { v }
    }
}

impl Burst for LateReady {
    type Error = <Model as Burst>::Error;
    fn read_while<R>(&mut self, fifo: regs::Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, Self::Error> {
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

/// One fw pass (fw pass/shadow.rs order, as `overlap_pass`) on the late-READY bus: (compute step run, where, FFT_NEXT
/// was the active run's own take). A Replay step of a deferred carrier reads the FFT input codes: no compute step
/// has run on them (phase Taking).
fn late_pass(sh: &mut Shadow, io: &mut LateReady, s: &Setup, rec: RecordView, spread: bool) -> Option<(u8, Ran, bool)> {
    let step = |sh: &Shadow| match sh.res.next_phase {
        NextPhase::Loaded { step } => step,
        NextPhase::Taking => panic!("compute pending while Taking"),
    };
    if sh.compute_pending() && (!sh.active() || sh.fft_pop_waits() || spread) {
        let (k, own) = (step(sh), sh.carries_next());
        if sh.fft_pop_waits() {
            let (pops, arena) = (io.m.pops, sh.arena.as_flattened().to_vec());
            assert!(!sh.poll(io, Some(s), 0, rec, &mut ()), "the FFT pop ran over the pending compute");
            assert!(io.m.pops == pops && sh.arena.as_flattened() == &arena[..], "a waiting FFT pop touched the FIFO or the arena");
        }
        sh.compute_step(Some(s));
        return Some((k, Ran::OwnPass, own));
    }
    if let Some(r) = sh.run.as_ref().filter(|r| r.deferred && matches!(r.plan.current(), Step::Replay { .. })) {
        assert!(r.plan.replays_fft_codes(Lane::Ch1) && sh.carries_next() && sh.res.next_phase == NextPhase::Taking,
                "a replay of the FFT input codes with the compute started: {:?}", sh.res.next_phase);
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

/// The setup of the 4-read deferred carrier: CH1 + CH2 on, 8K FFT of CH1 (display, measure 0 of CH2, the FFT read =
/// the levels of CH1, the replay of its codes, measure 1 of CH2).
fn two_lane_setup() -> Setup {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    s
}

/// The direct Timing of `pops` (one lane's whole measure record).
fn direct_timing(pops: &[u16], peak: bool) -> TimingResult {
    let mut lv = Levels::default();
    lv.add(pops);
    let mut t = Timing::with_pairs(Levels2::of(lv.finish().as_ref().unwrap()).unwrap(), peak);
    let codes: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
    t.add(&codes[..]);
    t.finish()
}

/// Arena safety of the early compute start (the compute starts in the carrier's own measure-1 READY wait), 8K,
/// CH1 + CH2: the replay of the FFT input codes stands right behind the FFT pops and FFT_NEXT is Loaded at its last
/// step, so compute step 0 runs behind the READY wait of CH2's measure read 1, inside the carrier. For every compute
/// spread: no Replay step runs with the compute started (`late_pass`), each run's spectrum is the direct FFT of its
/// own record, both lanes' Timing the direct Timing of their own record (CH1 replayed from the arena before step 0
/// windowed it, CH2 popped while the arena computes), and the carrier's own take never publishes before its Done
/// (the shown result at Done is the run before's: one FFT per finished run).
/// Measure thinning: a run measures one lane, so no measure take follows the FFT pops in the loop
/// (CH1 due: FFT read 0, replay, then only the deferred compute; CH2 due: its two reads before the FFT take): the
/// carrier has no own compute step, and without a spread the pending FFT's steps 0, 1 run in the next run's waits and
/// the other 6 while its FFT pops wait (one step per pass: `OwnPass`). The old two-lane layout (own step in CH2's
/// measure-1 wait, 3 pending steps in the waits) is only the plan-level one (`take::Config::meas_age` None).
#[test]
fn overlap_compute_starts_in_the_carriers_measure_1_wait() {
    const RUNS: usize = 6;
    let s = two_lane_setup();
    let acq = s.acq();
    assert_eq!(acq.ch_on, [true, true]);
    let take = Some((FFT8K, fft::Window::Hann, false));
    let direct: Vec<Spectrum> = (0..RUNS).map(overlap_direct).collect();
    let n = acq.depth.samples() as usize;
    for every in [0usize, 1, 2, 3, 5, 11] {
        let (mut sh, _ro) = fresh();
        let mut passes = 0usize;
        for k in 0..RUNS {
            let rec = REC; // one record generation, as every take in RUN
            let mut io = LateReady { m: model(&s), late: false };
            overlap_record(&mut io.m, k);
            // run 0: no result to keep (compute in the plan); run 1: deferred; runs 2..: deferred over a pending one
            assert_eq!(sh.compute_pending(), k >= 2, "every {every} run {k}: the run before left its compute pending");
            assert_eq!(sh.start(&mut io, Some(&s), true, 1000 * k as u32, take, false, true, rec, Holder::ShadowLoop, None), Ok(true), "run {k}");
            // compute steps inside this run: (step, where) of its own take / of the pending FFT of the run before
            let (mut own, mut pending) = (Vec::new(), Vec::new());
            while sh.active() {
                passes += 1;
                if let Some((step, ran, is_own)) = late_pass(&mut sh, &mut io, &s, rec, every != 0 && passes % every == 0) {
                    assert!(!is_own || step + 1 < FFT_COMPUTE_STEPS, "every {every} run {k}: the own take published before its Done");
                    if is_own { own.push((step, ran)) } else { pending.push((step, ran)) }
                }
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "every {every} run {k}: {:?}", sh.outcome);
            // The lanes take turns (run 0 CH1, run 1 CH2, ...): even runs CH1 (replay), odd runs CH2
            // (FIFO read 1); the other lane carries its published value (run 0: none)
            let (due, other) = (k % 2, 1 - k % 2);
            let what = ["CH1 Timing (replay)", "CH2 Timing (FIFO read 1)"][due];
            assert_eq!(sh.meas(due).timing, Some(direct_timing(&lane_pops(&io.m, due, n), acq.peak_active())), "every {every} run {k}: {what}");
            assert_eq!(sh.meas(other).timing.is_some(), k >= 1, "every {every} run {k}: the other lane carries");
            // shown at this Done: the run before's result (run 0: its own; run 1: run 0's, kept)
            let shown = k.saturating_sub(1);
            sh.fft_with(|f| {
                let f = f.expect("no FFT result");
                assert!(f.spectrum == direct[shown], "every {every} run {k}: the spectrum of run {shown}");
            });
            // a thinned deferred carrier has no measure take after its FFT pops: no own compute step unless spread; the pending FFT of
            // the run before (k >= 2) ends inside this run, before its FFT pops
            assert!(every != 0 || own.is_empty(), "every {every} run {k}: own steps {own:?}");
            assert_eq!(pending.last().map(|p| p.0), (k >= 2).then_some(FFT_COMPUTE_STEPS - 1), "every {every} run {k}: pending steps {pending:?}");
            if every == 0 && k >= 2 {
                let waits: Vec<u8> = pending.iter().filter(|p| p.1 == Ran::Wait).map(|p| p.0).collect();
                assert_eq!((waits, pending.len()), (vec![0, 1], 8), "run {k}: the pending FFT's steps 0, 1 in the waits, the other 6 own passes at the FFT pops: {pending:?}");
            }
        }
        // the last run's compute, no run active
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        sh.fft_with(|f| assert!(f.is_some_and(|f| f.spectrum == direct[RUNS - 1]), "every {every}: the last result"));
    }
}

/// Part D: a carrier that fails (the record changed) or is aborted after its take was loaded early (compute steps
/// already run in the arena) leaves no FFT of its own: FFT_NEXT is dropped, nothing of it was published (the shown
/// result stays run 1's), and the next run takes and computes a fresh FFT of its own record.
#[test]
fn overlap_failed_carrier_drops_its_early_loaded_fft() {
    let s = two_lane_setup();
    let take = Some((FFT8K, fft::Window::Hann, false));
    for abort in [false, true] {
        let (mut sh, _ro) = fresh();
        for k in 0..4 {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            let mut io = LateReady { m: model(&s), late: false };
            overlap_record(&mut io.m, k);
            assert_eq!(sh.start(&mut io, Some(&s), true, 1000 * k as u32, take, false, true, rec, Holder::ShadowLoop, None), Ok(true));
            // The lanes take turns (run 2: CH1 due = the FFT lane, replay behind the FFT pops, no measure-1
            // wait): every pass a compute step, up to the first own one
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
                    // another record generation: `poll` fails the run ("record changed"), then Release / Done
                    let other = RecordView { stopped: true, gen: 99, gain: [1024; 2] };
                    while sh.active() {
                        let ran = late_pass(&mut sh, &mut io, &s, other, true);
                        assert!(ran.is_none_or(|(step, _, own)| own && step + 1 < FFT_COMPUTE_STEPS), "abort {abort}: {ran:?}");
                    }
                    assert_eq!(sh.outcome, Outcome::Failed("record changed"));
                }
                assert!(!sh.compute_pending() && sh.res.fft_next.is_none(), "abort {abort}: the failed carrier's FFT is dropped");
                sh.fft_with(|f| assert!(f.is_some_and(|f| f.spectrum == overlap_direct(1)), "abort {abort}: run 1's result stays"));
                continue;
            }
            while sh.active() {
                late_pass(&mut sh, &mut io, &s, rec, false);
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "abort {abort} run {k}: {:?}", sh.outcome);
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        sh.fft_with(|f| assert!(f.is_some_and(|f| f.spectrum == overlap_direct(3)), "abort {abort}: run 3's own result"));
    }
}

/// Arena safety, 16K: a 16K take started over a pending 8K compute (another take: not keepable, so inline, its compute
/// in its plan) drops that FFT at the start, never waits, and its result equals the 16K run of a fresh shadow.
#[test]
fn overlap_16k_run_drops_the_pending_8k() {
    // a 16384-sample record (the 8K take reads its first 8192)
    let s = Setup { depth: Depth::S16K, ..Setup::default() };
    assert!(!s.acq().roll(s.sweep, s.xy) && !s.acq().deep());
    let k16 = Some((FftTake { size: FftSize::K16, source: take::FftSource::Ch1 }, fft::Window::Hann, false));
    let run16 = |sh: &mut Shadow, pending: bool| {
        let mut m = model(&s);
        assert_eq!(sh.compute_pending(), pending);
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, k16, false, true, REC, Holder::ShadowLoop, None), Ok(true));
        assert!(!sh.compute_pending(), "the pending 8K FFT is dropped");
        while sh.active() {
            assert!(!sh.fft_pop_waits());
            assert!(!overlap_pass(sh, &mut m, &s, REC, false), "no deferred compute step in a 16K run");
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        sh.fft_with(|f| f.expect("no 16K result").spectrum)
    };
    let (mut fresh_sh, _ro) = fresh();
    let want = run16(&mut fresh_sh, false);
    let (mut sh, _ro) = fresh();
    for k in 0..2 {
        let mut m = model(&s);
        overlap_record(&mut m, k);
        sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, true, REC, Holder::ShadowLoop, None).expect("start");
        while sh.active() {
            overlap_pass(&mut sh, &mut m, &s, REC, false);
        }
    }
    assert!(run16(&mut sh, true) == want, "16K spectrum after a pending 8K compute");
}

/// K16 deferred last-read compute (take::Plan::deferred_read): back-to-back loop runs carrying a 16K
/// take, each started in the pass the run before ended. Run 0 computes inline (nothing to keep); runs 1.. compute
/// read 0 in their plan and defer read 1's compute; runs 2.. start over the pending read-1 compute of the run before:
/// their CMD_TAKE (first plan step) runs while that compute is pending, their first FFT Pop does not advance while
/// FFT_NEXT is pending (`overlap_pass` checks: nothing popped, arena untouched). The published columns + peak of every
/// run equal the inline path (a fresh shadow, defer off) on its own 16K record, for all three windows.
#[test]
fn overlap_16k_deferred_last_read_equals_inline() {
    const RUNS: usize = 4;
    let s = Setup { depth: Depth::S16K, ..Setup::default() };
    assert!(!s.acq().roll(s.sweep, s.xy) && !s.acq().deep());
    let t16 = FftTake { size: FftSize::K16, source: take::FftSource::Ch1 };
    for window in [fft::Window::Hann, fft::Window::Rect, fft::Window::FlatTop] {
        let take = Some((t16, window, false));
        // the inline path: a fresh shadow, defer off, one run on record k
        let inline: Vec<Spectrum> = (0..RUNS).map(|k| {
            let (mut sh, _ro) = fresh();
            let mut m = model(&s);
            overlap_record(&mut m, k);
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            assert_eq!(sh.start(&mut m, Some(&s), true, 0, take, false, false, rec, Holder::ShadowLoop, None), Ok(true));
            while sh.active() {
                assert!(!overlap_pass(&mut sh, &mut m, &s, rec, false), "{window:?}: no deferred step inline");
            }
            assert!(!sh.compute_pending());
            sh.fft_with(|f| f.expect("no inline 16K result").spectrum)
        }).collect();
        assert!(inline[1] != inline[2] && inline[2] != inline[3], "{window:?} premise: the runs' spectra differ");
        let (mut sh, _ro) = fresh();
        let (mut waits, mut takes_over_pending) = (0usize, 0usize);
        for k in 0..RUNS {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            let mut m = model(&s);
            overlap_record(&mut m, k);
            let pending = sh.compute_pending();
            assert_eq!(pending, k >= 2, "{window:?} run {k}: the run before left its read-1 compute pending");
            assert_eq!(sh.start(&mut m, Some(&s), true, 0, take, false, true, rec, Holder::ShadowLoop, None), Ok(true), "run {k}");
            assert_eq!(sh.compute_pending(), pending, "{window:?} run {k}: the start keeps the pending FFT");
            let mut passes = 0usize;
            while sh.active() {
                let step = sh.run.as_ref().map(|r| r.plan.current());
                // CMD_TAKE of this run before the last compute step of the run before
                if passes == 0 {
                    assert!(matches!(step, Some(Step::Take { rewindow: false, .. })), "{window:?} run {k}: {step:?}");
                    takes_over_pending += sh.compute_pending() as usize;
                }
                waits += sh.fft_pop_waits() as usize;
                overlap_pass(&mut sh, &mut m, &s, rec, false);
                passes += 1;
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{window:?} run {k}: {:?}", sh.outcome);
            // run 0: its own result (inline); runs 1..: the run before's (its own read-1 compute is pending)
            let shown = k.saturating_sub(1);
            assert_eq!(sh.compute_pending(), k >= 1, "{window:?} run {k}: read 1 deferred");
            sh.fft_with(|f| {
                let f = f.expect("no FFT result");
                assert_eq!(f.gen, LOOP_GEN, "{window:?} run {k}: the shown result's record generation");
                assert!(f.spectrum == inline[shown], "{window:?} run {k}: columns + peak of run {shown} = inline");
            });
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        sh.fft_with(|f| {
            let f = f.expect("no last result");
            assert_eq!(f.gen, LOOP_GEN);
            assert!(f.spectrum == inline[RUNS - 1], "{window:?}: the last result = inline");
            assert_eq!((f.spectrum.peak_bin, f.spectrum.peak_code), (inline[RUNS - 1].peak_bin, inline[RUNS - 1].peak_code));
        });
        assert_eq!(takes_over_pending, RUNS - 2, "{window:?}: runs 2.. took the record over the pending compute");
        assert!(waits > 0, "{window:?}: the FFT pops waited for the pending compute");
    }
}

/// Unit diagnosis (16K FFT rate run: LOOP NS tags 10..17 = 2 per run, tag 18 = 0):
/// the b7 fftrate row sends `FFT 1`, `FFT 0` (console fft_view_store -> `set_fft_view`, `on` is a restarts key) and
/// then `SHADOW LOOP FFT 16 1 HANN` with the view off. The view restart of `FFT 0` must not stay set (no result
/// with a view consumes it): loop runs after it keep / defer as without the view change. Run 0 computes inline
/// (the restart drops nothing to keep), run 1 defers read 1, run 2 starts over that pending compute; 8K alike.
#[test]
fn view_off_restart_does_not_block_the_deferred_take() {
    for (size, depth) in [(FftSize::K16, Depth::S16K), (FftSize::K8, Depth::S8K)] {
        let s = Setup { depth, ..Setup::default() };
        let take = Some((FftTake { size, source: take::FftSource::Ch1 }, fft::Window::Hann, false));
        let (mut sh, _ro) = fresh();
        sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT });
        sh.set_fft_view(&fft::Fft::DEFAULT);
        for k in 0..3usize {
            let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
            let mut m = model(&s);
            overlap_record(&mut m, k);
            assert_eq!(sh.compute_pending(), k >= 2, "{size:?} run {k}: the run before left its compute pending");
            assert_eq!(sh.start(&mut m, Some(&s), true, 0, take, false, true, rec, Holder::ShadowLoop, None), Ok(true), "{size:?} run {k}");
            assert_eq!(sh.run.as_ref().map(|r| r.deferred), Some(k >= 1), "{size:?} run {k}: deferred take");
            let mut passes = 0usize;
            while sh.active() {
                overlap_pass(&mut sh, &mut m, &s, rec, false);
                passes += 1;
                assert!(passes < 1_000_000, "run does not end");
            }
            assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{size:?} run {k}: {:?}", sh.outcome);
            assert_eq!(sh.compute_pending(), k >= 1, "{size:?} run {k}: compute deferred");
        }
        while sh.compute_pending() {
            sh.compute_step(Some(&s));
        }
        sh.fft_with(|f| assert_eq!(f.expect("no last result").gen, LOOP_GEN, "{size:?}: the last run's result published"));
        // the view back on restarts the traces again (`on` is a restarts key): the next run is unkeepable
        sh.set_fft_view(&fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT });
        let rec = RecordView { stopped: true, gen: LOOP_GEN, gain: [1024; 2] };
        let mut m = model(&s);
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, take, false, true, rec, Holder::ShadowLoop, None), Ok(true));
        assert_eq!(sh.run.as_ref().map(|r| r.deferred), Some(false), "{size:?}: the view switch-on run computes inline");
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
    fn begin(&mut self, _: u32, take: take::DecodeTake, _: u32) {
        self.begun.push((0, take.len));
    }
    fn pops(&mut self, pops: &[u16]) {
        self.ones.extend(pops.iter().map(|&p| p & 0xFF)); // only the low byte is the code (DecodeSink::pops)
    }
    fn pairs(&mut self, pairs: &[[u16; 2]]) {
        self.pairs.extend_from_slice(pairs);
    }
    fn end(&mut self, _: u32, skip: u32) {
        assert_eq!(skip, 0);
        self.ends += 1;
    }
}

///  (replaces decode_take `pairs_stay_paired_across_chunk_edges`): a run's two-lane decode read feeds
/// pair k = (A[first + k], B[first + k]) across three Pop step edges (3 x 512 + 200 samples); a one-lane read feeds its
/// lane's samples; one FIFO word holds both channels, so each pops len words; begin / end once per read, Pop steps tagged DECODE_TAG.
#[test]
fn decode_read_pairs_stay_paired_across_step_edges() {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    let (first, len) = (300u32, 3 * take::TIMING_CHUNK_POPS as u32 + 200);
    let [a, b] = [0, 1].map(|l| record(l).iter().map(|&c| c as u8 as u16).collect::<Vec<_>>());
    for lane in [Lane::DecodePairs, Lane::Ch1, Lane::Ch2] {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        let d = take::DecodeTake { first, len, lane, live: false };
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, Holder::Shadow, Some(d)), Ok(false));
        let mut spy = DecodeSpy::default();
        let (mut passes, mut decode_pops, mut tagged) = (0, 0u32, 0);
        while sh.active() {
            let is_decode = matches!(sh.run.as_ref().map(|r| r.plan.current()), Some(Step::Pop { purpose: Purpose::Decode, .. }));
            assert_eq!(sh.step_tag() == DECODE_TAG, is_decode);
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
        assert_eq!(tagged, len.div_ceil(take::TIMING_CHUNK_POPS as u32), "{lane:?}");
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
            let want: Vec<u16> = (0..len as usize).map(|k| if lane == Lane::Ch1 { a[at(k)] } else { b[at(k)] }).collect();
            assert_eq!(spy.ones, want, "{lane:?}");
        }
    }
}

/// A run carrying the FFT take carries no decode read (no Decode step, the sink is never called); the
/// same run without the FFT carries it.
#[test]
fn fft_run_carries_no_decode_read() {
    let s = setup();
    let d = take::DecodeTake { first: 0, len: 2000, lane: Lane::Ch1, live: true };
    for (fft, decodes) in [(Some((FFT8K, fft::Window::Hann, false)), false), (None, true)] {
        let (mut sh, _ro) = fresh();
        let mut m = model(&s);
        let carries = sh.start(&mut m, Some(&s), true, 0, fft, false, false, REC, Holder::Shadow, Some(d));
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
        assert_eq!((spy.begun.len(), spy.ends, spy.ones.len()), if decodes { (1, 1, 2000) } else { (0, 0, 0) }, "fft {}", fft.is_some());
    }
}

/// Hold uses the shadow runs' Decode read (no own take path): with the fw's sequence (`want` -> run_take
/// -> start -> poll with the job as sink) run 1 collects the Range, run 2 decodes, run 3 carries no Decode
/// step; the list equals the job fed the same window samples directly (= the tag's two-phase list, decode_job test
/// `run_two_equals_two_phase`). UART pattern of decode_patterns at the record's sample rate.
#[test]
fn held_decode_rides_on_the_loop_runs() {
    use crate::decode_job::{self, DecodeJob, Phase};
    use crate::decode_menu::{self, DecodeItem, BAUDS};
    let mut s = Setup { tb: 16, ..setup() };
    (s.ch[0].on, s.ch[1].on) = (true, false);
    let rate = (s.acq().rate_milli_sps() / 1000) as u32;
    let code = (0..BAUDS.len()).rev().find(|&c| rate / BAUDS[c] >= 8).expect("a baud the rate samples") as u8;
    let o = DecodeItem::Baud.put(DecodeItem::OnOff.put(decode_menu::DEFAULT, 1), code);
    let spb = (rate / BAUDS[code as usize]) as usize;
    let pat = &scope_core::decode_patterns::PATTERNS[0];
    let lane0: Vec<i8> = (0..65536).map(|k| if pat.level(k / spb % pat.nbits as usize) { 50 } else { -50 }).collect();
    let feed: Vec<u16> = lane0.iter().map(|&c| c as u8 as u16).collect();
    let k = decode_job::want(o, false, Some(&s), &REC, |_| true).expect("held key");
    assert!(!k.live);
    // the reference: the job fed the window's samples directly, two held runs
    let mut direct = DecodeJob::new();
    while let Some(t) = direct.run_take(Some(k), 0) {
        direct.run_begin(0, t, 0);
        direct.feed(&feed[t.first as usize..(t.first + t.len) as usize]);
        direct.run_end(0, 0);
    }
    let want: Vec<_> = direct.entries().0.to_vec();
    assert!(!want.is_empty(), "the window holds UART bytes (rate {rate}, {spb} samples/bit)");
    let mut job = DecodeJob::new();
    for run in 0..3 {
        let (mut sh, _ro) = fresh();
        let mut m = model_of(&s, [&lane0, &record(1)]);
        let d = job.run_take(Some(k), 0);
        assert_eq!(d.is_some(), run < 2, "run {run}");
        assert_eq!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, Holder::ShadowLoop, d), Ok(false));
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

/// The rows of the written part (TAKE_LEN, TAKE_START, TAKE_REF) hold their value from the grant on, so a run reads them
/// once, at the display take's READY, though it reads the record again for measure and FFT (re-windows of the same
/// claim). A whole record reads none of them.
#[test]
fn part_registers_read_once_per_run() {
    let roll_tb = crate::acq::ROLL_FROM_TB;
    let roll = Setup { depth: Depth::K32, tb: roll_tb, ..Setup::default() };
    let cut = Setup { depth: Depth::K32, tb: roll_tb - 1, ..Setup::default() };
    let whole = setup();
    assert!(roll.acq().roll(roll.sweep, roll.xy), "a roll record");
    assert!(cut.acq().deep() && !cut.acq().roll(cut.sweep, cut.xy), "a non-roll deep record");
    for (name, s, want) in [
        ("roll", roll, 1),
        ("cut", cut, 1),
        ("whole", whole, 0),
    ] {
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        let mut m = model(&s);
        let carries = sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, crate::readout::Holder::Shadow, None);
        assert_eq!(carries, Ok(true), "{name}");
        run(&mut sh, &mut m, &s);
        let takes = m.log().iter().filter(|&&(k, reg, _)| k == 'w' && reg == regs::addr::CMD_REWINDOW).count();
        assert!(takes >= 1, "{name}: the run re-windows its claim for the later reads ({takes})");
        for row in [regs::addr::TAKE_LEN, regs::addr::TAKE_START, regs::addr::TAKE_REF] {
            assert_eq!(m.reads_of(row), want, "{name}: reads of row {row:#x} in one run");
        }
    }
}

/// The share of finished frames dropped (never uploaded) over
/// back-to-back loop runs, in the fw pass order (fw pass::shadow: up to `steps` plan steps, the span upload, the next
/// run's start), the span port taking a swap every `lcd` passes. Returns (dropped, uploaded).
fn loop_drops(math: bool, steps: usize, lcd: usize) -> (u32, u32) {
    let s = (0..crate::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| !s.acq().roll(s.sweep, s.xy) && crate::start::display_window(s, &REC).mode == crate::window::Mode::Pass)
        .expect("a PASS timebase");
    let held = || model(&s);
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    sh.set_math(u8::from(math), [1, 1], false);
    let mut port = crate::span_port::SpanPort::bus();
    let mut m = held();
    let (mut dropped, mut uploaded) = (0, 0);
    sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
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
            sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
        }
        if pass % lcd == lcd - 1 {
            port.frame();
        }
    }
    assert_eq!((port.pending_writes, port.overruns), (0, 0));
    (dropped, uploaded)
}

/// A swap that never clears (STATUS [6] stuck at 1): the Math run that waits for the owed frame ends with a failure at
/// the READY deadline counted from its READY, and releases its record; once the swap clears the next run draws again.
#[test]
fn math_run_ends_when_the_swap_never_clears() {
    let s = (0..crate::acq::ROLL_FROM_TB)
        .map(|tb| Setup { tb, ..setup() })
        .find(|s| !s.acq().roll(s.sweep, s.xy) && crate::start::display_window(s, &REC).mode == crate::window::Mode::Pass)
        .expect("a PASS timebase");
    let held = || model(&s);
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    sh.set_math(1, [1, 1], false);
    let mut port = crate::span_port::SpanPort::bus();
    // one run in passes of 1 ms from `t0`: up to 8 plan steps, then the span upload; returns (last ms, record releases)
    let one_run = |sh: &mut Shadow<'static>, port: &mut fpga_model::RegFile<crate::span_port::SpanPort>, t0: u32| {
        let mut m = held();
        sh.start(&mut m, Some(&s), true, t0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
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
    assert_eq!(sh.outcome, Outcome::Failed("span swap timeout"));
    assert!((deadline..deadline + 5).contains(&(end - 1000)), "ended after {} ms, deadline {deadline} ms", end - 1000);
    assert!(releases >= 1, "the record is released");
    assert_eq!(port.pending_writes, 0);
    port.frame();
    sh.upload_spans(&mut port, true); // the owed frame of run 2
    one_run(&mut sh, &mut port, 9000);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
}

/// A Math run (owner of span lane 2) drops no more of the finished frames than the same
/// runs with Math off: its lane-2 read waits until the owed frame is uploaded (`FrameUpload::cur_with_lane2` None)
/// instead of dropping it. Over several pass / LCD-frame ratios.
#[test]
fn math_drop_share_not_above_math_off() {
    for (steps, lcd) in [(1, 3), (2, 4), (3, 7), (4, 16), (6, 24), (8, 40)] {
        let (on, off) = (loop_drops(true, steps, lcd), loop_drops(false, steps, lcd));
        let share = |(d, u): (u32, u32)| f64::from(d) / f64::from(d + u);
        std::eprintln!("steps {steps} lcd {lcd}: Math on {on:?} share {:.3}, Math off {off:?} share {:.3}", share(on), share(off));
        assert!(on.1 > 0 && off.1 > 0, "frames uploaded");
        assert!(share(on) <= share(off), "Math on drops {on:?} vs Math off {off:?}");
    }
}

/// The clock of `ready_waits_count_per_take_kind`: set by the test between polls (a fake counter that only that test reads).
static READY_CLOCK: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn ready_clock() -> u32 {
    READY_CLOCK.load(core::sync::atomic::Ordering::Relaxed)
}

/// LOOP READY?: the run's first take (CMD_TAKE) and its re-windows (CMD_REWINDOW) are counted apart. The model's READY
/// is immediate, the clock advances 100 cycles between a take write and its READY poll (+300 for the second poll of
/// the take of a re-window so the kinds differ), the first wait 100.
#[test]
fn ready_waits_count_per_take_kind() {
    use core::sync::atomic::Ordering::Relaxed;
    let s = setup();
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), ready_clock);
    let mut m = model(&s);
    assert_eq!(sh.ready_cycles(false), [ReadyKind::default(); 2]);
    READY_CLOCK.store(1000, Relaxed);
    let carries = sh.start(&mut m, Some(&s), true, 0, Some((FFT8K, fft::Window::Hann, false)), false, false, REC, crate::readout::Holder::Shadow, None);
    assert_eq!(carries, Ok(true));
    // a take step (cycles read at the write) is followed by its WaitReady poll: tick before that poll, by the take kind
    let mut takes = [0u32; 2];
    let mut passes = 0;
    while sh.active() {
        let before = sh.ready_cycles(false);
        if sh.compute_pending() {
            sh.compute_step(Some(&s));
        } else {
            // the poll that writes a take is followed by one that sees READY: the first take waits 100, a re-window 400
            let at = READY_CLOCK.load(Relaxed);
            sh.poll(&mut m, Some(&s), 0, REC, &mut ());
            let after = sh.ready_cycles(false);
            for k in 0..2 {
                takes[k] += (after[k].n - before[k].n) as u32;
            }
            // the next READY poll sees the clock advanced by this take's kind (known once the take is written)
            let rewin = sh.res.ready.start_rewin;
            READY_CLOCK.store(at + if rewin { 400 } else { 100 }, Relaxed);
        }
        passes += 1;
        assert!(passes < 100_000, "run does not end");
    }
    let [first, rewin] = sh.ready_cycles(false);
    assert_eq!((first.n, first.sum_cyc, first.max_cyc), (1, 100, 100), "{first:?}");
    assert!(rewin.n >= 1 && rewin.sum_cyc == 400 * u64::from(rewin.n) && rewin.max_cyc == 400, "{rewin:?}");
    assert_eq!(takes, [1, rewin.n]);
    // LOOP CLEAR
    assert_eq!(sh.ready_cycles(true), [first, rewin]);
    assert_eq!(sh.ready_cycles(false), [ReadyKind::default(); 2]);
}

/// LOOP READY? of a deep record stopped before its trigger: the window is placed again from the end, and the second READY
/// wait of the first take is that re-window's, not another first take.
#[test]
fn ready_of_an_untriggered_record_counts_one_first_take() {
    let s = Setup { depth: Depth::K32, ..Setup::default() };
    let acq = s.acq();
    assert!(acq.deep() && !acq.roll(s.sweep, s.xy) && !acq.regs().single() && !acq.peak_active());
    let codes = vec![5i8; 20_000];
    let record = fpga_model::Record::new(fpga_model::Fmt::Dual, acq.regs().ring_log2(), START, [&codes, &codes], None);
    let mut m = fpga_model::RegFile::with(fpga_model::Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
    let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    assert!(sh.start(&mut m, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).is_ok());
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
    let [first, rewin] = sh.ready_cycles(false);
    assert_eq!(first.n, 1, "{rewin:?}");
    assert!(rewin.n >= 1);
}

/// K16 measure thinning (take::Config::meas_age): loop runs with a 16K FFT take measure at most one
/// lane, the one whose published value is >= take::MEAS_RENEW_MS old (by poll's ms at the publishing Done), and the
/// published result carries the other lane's last values (same setup); a new setup carries nothing. Pops per run: the
/// FFT lane (CH1, levels shared with FFT read 0) adds its Timing read, CH2 its levels + Timing reads.
#[test]
fn k16_runs_measure_one_due_lane_and_carry_the_other() {
    let s = Setup { depth: Depth::S16K, ..two_lane_setup() };
    let k16 = Some((FftTake { size: FftSize::K16, source: take::FftSource::Ch1 }, fft::Window::Hann, false));
    let (mut sh, _ro) = fresh();
    let mut run_of = |s: &Setup, ms: u32, rec: RecordView| -> (LatestMeas, u32) {
        let mut m = model(&s);
        sh.start(&mut m, Some(s), true, ms, k16, false, true, rec, Holder::ShadowLoop, None).expect("start");
        while sh.active() {
            // The run before's deferred read-1 compute runs while this run's FFT pops wait (fw loop)
            if sh.fft_pop_waits() {
                sh.compute_step(Some(s));
            } else {
                sh.poll(&mut m, Some(s), ms, rec, &mut ());
            }
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        (sh.latest_meas(Some(s), rec).expect("published"), m.pops)
    };
    let mut run = |s: &Setup, ms: u32| run_of(s, ms, REC);
    let has = |l: &LatestMeas| l.ch.map(|c| c.levels.is_some() && c.timing.is_some());
    let same = |a: &MeasShadow, b: &MeasShadow| format!("{a:?}") == format!("{b:?}");
    let n = FftSize::K16.n() as u32;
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
    // A publish of a measured lane takes a new seq (autoset / self-cal count it), a carry-only keeps it
    assert_eq!((r2.seq, r3.seq), (2, 2));
    assert_eq!((p1 - p3, p2 - p3), (n, 2 * n), "CH1 Timing only (levels shared), CH2 levels + Timing");
    // 600: CH1 600 ms old, CH2 500: both due, the older first; then CH2 (turns)
    assert_eq!(run(&s, 600).1 - p3, n);
    assert_eq!(run(&s, 650).1 - p3, 2 * n);
    assert_eq!(run(&s, 700).1, p3);
    // a new setup (trigger level): no carried value, slot 0 first
    let s32 = Setup { trig_level_px: s.trig_level_px + 10, ..s };
    let (r4, _) = run(&s32, 800);
    assert_eq!(has(&r4), [true, false]);
    assert!(r4.seq > r3.seq);
    // another record (a second Single, a segment pick) with the same setup: no value of the record before
    let other = RecordView { gen: REC.gen + 1, ..REC };
    let (r5, _) = run_of(&s32, 850, REC);
    assert_eq!(has(&r5), [true, true]);
    let (r6, _) = run_of(&s32, 900, other);
    assert_eq!(has(&r6), [true, false]);
    assert_eq!(has(&run_of(&s32, 910, other).0), [true, true]);
}

/// Runs without FFT-run thinning (no FFT take) measure every lane each run: `LatestMeas::renewed`
/// is true at any age: the seq is +1 per run. A run with an FFT take (8K too: `Plan::thin_slot`) measures
/// one lane: see `k8_runs_measure_one_lane_in_turn`.
#[test]
fn unthinned_runs_publish_renewed() {
    let s = two_lane_setup();
    let (mut sh, _ro) = fresh();
    let mut last = 0;
    for ms in [0, 10] {
        let mut m = model(&s);
        sh.start(&mut m, Some(&s), true, ms, None, false, true, REC, Holder::ShadowLoop, None).expect("start");
        while sh.active() {
            sh.poll(&mut m, Some(&s), ms, REC, &mut ());
        }
        let l = sh.latest_meas(Some(&s), REC).expect("published");
        assert!(l.seq == last + 1 && l.ch.iter().all(|c| c.levels.is_some() && c.timing.is_some()), "{ms} ms: {l:?}");
        last = l.seq;
    }
}

/// Loop runs with an 8K FFT take measure one lane: run 0 lane 0 (levels from the FFT pops, Timing
/// replayed from the FFT input codes), run 1 (same ms) lane 1 (two own reads), run 2 (same ms) none due: a carry-only
/// publish keeps the seq; 500 ms later lane 0 again.
#[test]
fn k8_runs_measure_one_lane_in_turn() {
    let s = two_lane_setup();
    let k8 = Some((FftTake { size: FftSize::K8, source: take::FftSource::Ch1 }, fft::Window::Hann, false));
    let (mut sh, _ro) = fresh();
    for (ms, seq) in [(0, 1), (0, 2), (0, 2), (500, 3)] {
        let mut m = model(&s);
        sh.start(&mut m, Some(&s), true, ms, k8, false, true, REC, Holder::ShadowLoop, None).expect("start");
        while sh.active() {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
            } else {
                sh.poll(&mut m, Some(&s), ms, REC, &mut ());
            }
        }
        let l = sh.latest_meas(Some(&s), REC).expect("published");
        assert_eq!(l.seq, seq, "{ms} ms: {l:?}");
        // the measured lane holds this run's values, the other the published ones (none before its first run)
        let has = [l.ch[0].levels.is_some() && l.ch[0].timing.is_some(), l.ch[1].levels.is_some() && l.ch[1].timing.is_some()];
        assert_eq!(has, [true, seq >= 2], "{ms} ms: {l:?}");
    }
}

/// (Unit rows m8lpf + m8deep.) The Math LPF1 display read of a ZIP window through the shadow
/// plan at the unit's settings equals the direct spans::display_math read of the same record (the test
/// lpf_math_lane_ripple_is_the_single_pole_gain calls display_math with the whole read in one call; the plan popped a
/// read longer than take::CHUNK_POPS in chunks, the display step takes one Pop of the whole read: every run ended
/// "unexpected step", runs/s 0, the screen kept the last frame). m8lpf: 200 us/div 4K; m8deep: 1 ms/div 64K CH2 off,
/// Math on = both channels, depth coerced (UserSettings::choices); LPF1 Fs/399 (index 4, cutoff 4
/// << 4).
#[test]
fn lpf_zip_display_read_through_the_plan() {
    use crate::acq::TB_LABEL;
    let tb = |l: &str| TB_LABEL.iter().position(|t| *t == l).unwrap() as u8;
    let op = crate::chan_math::pack(4, 4);
    for (tb, depth) in [(tb("200us"), Depth::K4), (tb("1.0ms"), scope_core::focus::coerce_depth([true, true], Depth::K64, false))] {
        let s = Setup { tb, depth, ..Setup::default() };
        let acq = s.acq();
        assert_eq!(acq.ch_on, [true, true]);
        let win = crate::start::display_window(&s, &REC);
        let m = crate::chan_math::of_setup(op, &s, [1, 1]).unwrap();
        let (read, _) = crate::chan_math::display_read(&m, &win, &acq);
        assert!(matches!(win.mode, crate::window::Mode::Zip(_)) && read.win_len > take::CHUNK_POPS, "{win:?} {read:?}");
        let r = Render::default();
        let mut want = [[EMPTY; SPAN_COLS]; 2];
        // the window of the filter's read, with its lead (chan_math::display_read)
        let (mut direct, part) = taken(model(&s), &s, &read);
        let mut l2 = [EMPTY; SPAN_COLS];
        crate::spans::display_math(&mut direct, &mut want, (r.y[1], &mut l2), r.y[0], m, r.vectors, &win, &acq, part, read.win_len).unwrap();
        assert!(l2.iter().filter(|sp| !sp.is_empty()).count() >= 280, "{depth:?}: direct Math lane drawn");
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        let mut md = model(&s);
        sh.set_math(op, [1, 1], false);
        sh.start(&mut md, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
        run(&mut sh, &mut md, &s);
        assert!(matches!(sh.outcome, Outcome::Spans { gen: 7, .. }), "{depth:?} {win:?} {read:?}: {:?}", sh.outcome);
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
        self.bus.write_raw(reg, value)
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
    fn read_while<R>(&mut self, fifo: crate::regs::Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, Self::Error> {
        self.pops += buf.len() as u32;
        self.bus.read_while(fifo, buf, during)
    }
}

/// (Unit case m8deep: LPF1 at 1 ms/div 64K LOOP? max 102421 us, tag 4 maxsh 100875 us): one shadow
/// step of the Math LPF ZIP display read pops at most take::TIMING_CHUNK_POPS points of both lanes (the
/// loop-p99 step bound, ~2.1 us per index on the unit: <= ~1.1 ms, PASS_FIT_US chains them like the Timing steps);
/// the read was one Pop of the whole span + lead (m8deep ~48K indices in one step). The m8lpf (200 us/div 4K) and
/// m8deep settings of `lpf_zip_display_read_through_the_plan`; its equality to the direct read stays that test's.
#[test]
fn lpf_zip_display_step_is_bounded() {
    use crate::acq::TB_LABEL;
    let tb = |l: &str| TB_LABEL.iter().position(|t| *t == l).unwrap() as u8;
    let op = crate::chan_math::pack(4, 4);
    let mut over = std::vec::Vec::new();
    for (tb, depth) in [(tb("200us"), Depth::K4), (tb("1.0ms"), scope_core::focus::coerce_depth([true, true], Depth::K64, false))] {
        let s = Setup { tb, depth, ..Setup::default() };
        let mut sh = Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
        let mut md = model(&s);
        sh.set_math(op, [1, 1], false);
        sh.start(&mut md, Some(&s), true, 0, None, false, false, REC, crate::readout::Holder::Shadow, None).unwrap();
        let (mut steps, mut max, mut total, mut passes) = (0u32, 0u32, 0u32, 0u32);
        while sh.active() {
            if sh.compute_pending() {
                sh.compute_step(Some(&s));
                continue;
            }
            let tag = sh.step_tag();
            let mut bus = PopCount { bus: &mut md, pops: 0 };
            sh.poll(&mut bus, Some(&s), 0, REC, &mut ());
            if tag == 4 && bus.pops > 0 {
                (steps, max, total) = (steps + 1, max.max(bus.pops), total + bus.pops);
            }
            passes += 1;
            assert!(passes < 100_000, "run does not end");
        }
        std::println!("{depth:?}: display steps {steps}, pops {total}, max pops per step {max}");
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{depth:?}: {:?}", sh.outcome);
        if max > 2 * take::TIMING_CHUNK_POPS as u32 {
            over.push(std::format!("{depth:?}: one display step popped {max} (2 FIFOs), steps {steps}"));
        }
    }
    assert!(over.is_empty(), "{over:?}");
}

/// An INTERP edge-trigger setup (CH1 + CH2, 8K) runs live records of
/// a sine (period 9.7 samples, +-60 codes) whose level crossing lies a random fraction before the trigger sample, on a
/// Sample shadow and an ETS shadow, each run on a fresh model of the same record with measure and a two-lane decode
/// read: per run the whole bus log (writes + pops) is equal, the measure results and the decode feed are equal
/// (they read raw takes, ETS touches only the display spans), the spans equal Sample's until ETS locks and then
/// come from the bins (the lock is reached); a Single run on the locked ETS shadow draws Sample's spans (real-time)
/// and STOP keeps the locked frame and state (freeze).
#[test]
fn ets_run_bus_measure_decode_equal_sample() {
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    let live = |gen: u32| RecordView { stopped: false, gen, gain: [1024; 2] };
    let tb = (0..crate::acq::TIMEBASES as u8).find(|&tb| {
        let t = Setup { tb, ..s };
        crate::start::display_window(&t, &live(0)).interp_source().is_some_and(|(_, r)| r >= crate::hold::ETS_MIN_RATIO)
    });
    s.tb = tb.expect("an INTERP timebase");
    let acq = s.acq();
    assert!(!acq.roll(s.sweep, s.xy) && !acq.deep());
    let ti = acq.trig_sample() as f64;
    let rec = |frac: f64| -> [Vec<i8>; 2] {
        let code = |lane: usize, k: usize| -> i8 {
            let u = k as f64 - (ti - frac);
            ((60.0 - 20.0 * lane as f64) * libm::sin(2.0 * core::f64::consts::PI * u / 9.7)).round() as i8
        };
        [0, 1].map(|l| (0..65536).map(|k| code(l, k)).collect())
    };
    let d = take::DecodeTake { first: 300, len: 2 * take::TIMING_CHUNK_POPS as u32 + 50, lane: Lane::DecodePairs, live: false };
    let once = |sh: &mut Shadow, lanes: [Vec<i8>; 2], s: &Setup, r: RecordView| {
        let mut m = model_of(s, [&lanes[0], &lanes[1]]);
        sh.start(&mut m, Some(s), true, 0, None, false, false, r, Holder::Shadow, Some(d)).unwrap();
        let mut spy = DecodeSpy::default();
        while sh.active() {
            sh.poll(&mut m, Some(s), 0, r, &mut spy);
        }
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        (*sh.spans(), m.log().to_vec(), spy, [sh.meas(0), sh.meas(1)])
    };
    let (mut sample, mut ets) = (Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles), Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles));
    ets.set_ets(true);
    let mut x = 0x2545_f491u32;
    let mut locked = 0;
    for i in 0..120u32 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let frac = x as f64 / 4_294_967_296.0;
        let (sp_s, log_s, spy_s, meas_s) = once(&mut sample, rec(frac), &s, live(i));
        let (sp_e, log_e, spy_e, meas_e) = once(&mut ets, rec(frac), &s, live(i));
        assert!(log_e == log_s, "run {i}: bus log");
        assert_eq!((&spy_e.begun, &spy_e.ones, &spy_e.pairs, spy_e.ends), (&spy_s.begun, &spy_s.ones, &spy_s.pairs, spy_s.ends), "run {i}: decode feed");
        assert!(spy_s.pairs.len() == d.len as usize, "run {i}: decode read ran");
        for ch in 0..2 {
            assert_eq!((meas_e[ch].levels, meas_e[ch].timing), (meas_s[ch].levels, meas_s[ch].timing), "run {i} ch {ch}: measure");
        }
        if ets.hold().ets_state() == crate::hold::EtsState::Lock {
            locked += 1;
            assert_ne!(sp_e, sp_s, "run {i}: locked = drawn from the bins");
        } else {
            assert_eq!(sp_e, sp_s, "run {i}: unlocked = Sample's spans");
        }
    }
    assert!(locked > 30, "ETS locked on {locked} of 120 runs: {:?}", ets.hold().ets_report());
    // STOP: the locked frame and state stay (the held record is the last live one)
    let last = rec(0.25);
    let (held, ..) = once(&mut ets, last.clone(), &s, RecordView { stopped: true, gen: 500, gain: [1024; 2] });
    let (again, ..) = once(&mut ets, last.clone(), &s, RecordView { stopped: true, gen: 500, gain: [1024; 2] });
    assert_eq!((held, ets.hold().ets_state()), (again, crate::hold::EtsState::Lock), "STOP freezes");
    let fed = ets.hold().ets_report().fed;
    // Single: real-time = Sample's spans, the bins not fed
    let single = Setup { sweep: crate::acq::Sweep::Single, ..s };
    let (sp_s, ..) = once(&mut sample, last.clone(), &single, live(600));
    let (sp_e, ..) = once(&mut ets, last, &single, live(600));
    assert_eq!(sp_e, sp_s, "Single draws real-time");
    assert_eq!(ets.hold().ets_report().fed, fed, "Single feeds nothing");
}

/// ETS locked, then frames with the CH1+CH2 FFT view, then the view off with another signal: the bins hold nothing of
/// the time before, so every frame is Sample's until ETS locks again, and it does lock again.
#[test]
fn leaving_the_ch1_ch2_fft_view_draws_no_old_ets_trace() {
    let live = |gen: u32| RecordView { stopped: false, gen, gain: [1024; 2] };
    let mut s = setup();
    (s.ch[0].on, s.ch[1].on) = (true, true);
    s.tb = (0..crate::acq::TIMEBASES as u8)
        .find(|&tb| crate::start::display_window(&Setup { tb, ..s }, &live(0)).interp_source().is_some_and(|(_, r)| r >= crate::hold::ETS_MIN_RATIO))
        .expect("an INTERP timebase");
    let ti = s.acq().trig_sample() as f64;
    let sine = |amplitude: f64, frac: f64| -> [Vec<i8>; 2] {
        [0.0, 20.0].map(|less| (0..65536).map(|k| ((amplitude - less) * libm::sin(2.0 * core::f64::consts::PI * (k as f64 - (ti - frac)) / 9.7)).round() as i8).collect())
    };
    let once = |sh: &mut Shadow, lanes: &[Vec<i8>; 2], gen: u32, take: Option<(FftTake, fft::Window, bool)>| {
        let mut m = model_of(&s, [&lanes[0], &lanes[1]]);
        sh.start(&mut m, Some(&s), true, 0, take, false, false, live(gen), Holder::Shadow, None).unwrap();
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
        x as f64 / 4_294_967_296.0
    };
    let new = || Shadow::new(arena(), bufs(), crate::readout::leaked(), no_cycles);
    let (mut sample, mut ets) = (new(), new());
    ets.set_ets(true);
    let lock = |sh: &mut Shadow| sh.hold().ets_state() == crate::hold::EtsState::Lock;
    let mut gen = 0;
    while !lock(&mut ets) {
        gen += 1;
        assert!(gen < 200, "no lock: {:?}", ets.hold().ets_report());
        once(&mut ets, &sine(60.0, frac()), gen, None);
    }
    let view = fft::Fft { on: true, size: fft::Size::K8, source: fft::Source::Both { next_ch2: false }, ..fft::Fft::DEFAULT };
    for sh in [&mut sample, &mut ets] {
        sh.set_fft_view(&view);
        for k in 1..=6 {
            let source = if k % 2 == 0 { take::FftSource::Ch2 } else { FFT8K.source };
            once(sh, &sine(60.0, 0.5), gen + k, Some((FftTake { source, ..FFT8K }, fft::Window::Hann, false)));
        }
        sh.set_fft_view(&fft::Fft { on: false, ..view });
    }
    assert!(!lock(&mut ets), "the view's frames restarted ETS");
    gen += 6;
    let mut unlocked = 0;
    loop {
        gen += 1;
        let lanes = sine(30.0, frac());
        let (plain, shown) = (once(&mut sample, &lanes, gen, None), once(&mut ets, &lanes, gen, None));
        if lock(&mut ets) {
            break;
        }
        assert_eq!(shown, plain, "frame {unlocked} after the view");
        unlocked += 1;
        assert!(unlocked < 200, "no lock after the view: {:?}", ets.hold().ets_report());
    }
    assert!(unlocked > 0, "a locked frame at once would be the old bins");
}

/// FFT-OLD-RECORD: one loop run of the FFT take on `rec` (record `k` of `overlap_record`), paced as the fw loop paces it
/// (`may_keep`, `defer`); returns what `start` answered after the run reached Done.
fn old_record_run(sh: &mut Shadow, s: &Setup, rec: RecordView, k: usize, held: bool) -> Result<bool, &'static str> {
    let mut m = model(s);
    overlap_record(&mut m, k);
    let take = Some((FFT8K, fft::Window::Hann, false));
    let started = sh.start(&mut m, Some(s), held, 0, take, true, true, rec, Holder::ShadowLoop, None);
    let mut passes = 0;
    while sh.active() {
        overlap_pass(sh, &mut m, s, rec, false);
        passes += 1;
        assert!(passes < 1_000_000, "run does not end");
    }
    started
}

/// The first frame published for `rec` shows the spectrum of record `k`: the summary (`SHADOWF?`) carries this record's
/// generation and peak, and the label's peak is the same one.
fn assert_first_frame_is_record(sh: &Shadow, s: &Setup, rec: RecordView, k: usize, what: &str) {
    let want = overlap_direct(k).peak_bin;
    let l = sh.latest_fft(Some(s), rec).unwrap_or_else(|| panic!("{what}: no summary"));
    assert_eq!((l.gen, l.peak_bin), (rec.gen, want), "{what}: LatestFft of the record shown (gen, peak bin)");
    assert_eq!(sh.fft_peak().map(|p| p.0.0), Some(want), "{what}: the label's peak is the new record's");
}

/// FFT-OLD-RECORD (D6, 1): two record generations in one run of the loop. The FFT of generation A is done; the record
/// changes (STOP, a segment pick, a screenshot hold bump the generation); the next loop run is paced to keep / defer.
/// The first frame of the new record must carry the new record's spectrum (not the kept old one tagged old).
#[test]
fn new_record_generation_shows_no_old_spectrum() {
    let mut s = setup();
    s.ch[1].on = false;
    let (a, b) = (RecordView { stopped: true, gen: 3, gain: [1024; 2] }, RecordView { stopped: true, gen: 4, gain: [1024; 2] });
    assert!(overlap_direct(0).peak_bin != overlap_direct(1).peak_bin, "premise: the two records peak in different bins");
    let (mut sh, _ro) = fresh();
    old_record_run(&mut sh, &s, a, 0, true).unwrap();
    assert_first_frame_is_record(&sh, &s, a, 0, "generation A");
    old_record_run(&mut sh, &s, b, 1, true).unwrap();
    assert_first_frame_is_record(&sh, &s, b, 1, "generation B, first frame");
    // the compute of a later frame of the same generation is kept as before (no recompute per frame)
    assert_eq!(old_record_run(&mut sh, &s, b, 1, true), Ok(false), "the same generation keeps its result");
    assert_first_frame_is_record(&sh, &s, b, 1, "generation B, kept frame");
}

/// FFT-OLD-RECORD (D6, 2): Single arm -> a loop run before the trigger -> trigger -> run. The arm bumps the generation
/// (acquire::start), the trigger does not: the run before the trigger finds no held record (refused), and must leave
/// nothing of generation A that the run after the trigger would keep under the new generation.
#[test]
fn single_arm_then_trigger_shows_no_old_spectrum() {
    let mut s = setup();
    s.ch[1].on = false;
    let (a, armed) = (RecordView { stopped: true, gen: 3, gain: [1024; 2] }, RecordView { stopped: true, gen: 4, gain: [1024; 2] });
    let (mut sh, _ro) = fresh();
    old_record_run(&mut sh, &s, a, 0, true).unwrap();
    // armed, not triggered: the loop run is refused (held false), as is the one after it
    assert_eq!(old_record_run(&mut sh, &s, armed, 0, false), Err("record not held (STOP or a finished Single first)"));
    // triggered: the new record is held under the generation of the arm
    old_record_run(&mut sh, &s, armed, 1, true).unwrap();
    assert_first_frame_is_record(&sh, &s, armed, 1, "after the trigger");
}
