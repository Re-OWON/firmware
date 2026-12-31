//! The picture of a held record at every time base it can be looked at with (`Acquire::view`), at
//! the start, the middle and the end of the record: the firmware's own take run on the model of the
//! read-out (fpga_model::Take), the layers of the glass (glass::compose) under the drawn screen.
//! Expected values come from the sine in the record and its sample time.
//! `HELD_VIEW_FRAMES=<dir>` writes the pictures of a sine of `SHOWN_PERIOD` samples as PPM files.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::acquire::Acquire;
use fpgamap::glass::compose::{Layers, NO_REFS};
use fpgamap::regs::status;
use fpgamap::take_run::{Arena, Outcome, RunReads, RunRecord, TakeRunBufs, TakeRunner};
use scope_core::acq::{AcqMode, Depth, Sweep};
use scope_core::chan_math::{CUTOFF_SHIFTS, OpChoice, pack};
use scope_core::readout::{Holder, ReadOut};
use scope_core::setup::{Setup, display_window};
use scope_core::spans::{EMPTY, SPAN_COLS, Span};
use scope_core::timebase::Tb;
use scope_core::trig_align::SRC_MAX;
use scope_core::window::{INTERP_MAX, Mode, Window};
use std::f64::consts::TAU;
use ui::fixture::Fixture;
use ui::main_screen::{LiveText, RecordWindow, TextBlocks, live};
use ui::screen::{Overlay, Page, RunMarks, Screen, draw, live_input};
use ui::{Frame, HEIGHT, Image, WIDTH, rgb565_to_888};

type Lanes = [[Span; SPAN_COLS]; 2];
type MathLane = [Span; SPAN_COLS];
type Row = [u16; WIDTH];

/// Samples per period of the written pictures: 50 kHz at 1.25 MSa/s.
const SHOWN_PERIOD: f64 = 25.0;
/// The crossing of the trigger level lies this part of a sample before the trigger sample.
const BEFORE_TRIGGER: f64 = 0.3;
const PX_PER_DIV: f64 = 25.0;
const CENTRE: f64 = 150.0;

struct Kind {
    name: &'static str,
    depth: Depth,
    fmt: Fmt,
}

const KINDS: [Kind; 3] = [
    Kind { name: "32K_DUAL", depth: Depth::K32, fmt: Fmt::Dual },
    Kind { name: "32K_PEAK", depth: Depth::K32, fmt: Fmt::Peak },
    Kind { name: "64K_SINGLE", depth: Depth::K64, fmt: Fmt::Single },
];

/// A finished Single record of `kind` taken at `tb`.
fn setup(kind: &Kind, tb: Tb) -> Setup {
    let mut s = Setup { depth: kind.depth, tb, sweep: Sweep::Single, ..Setup::default() };
    s.ch[0].on = true;
    s.ch[1].on = kind.fmt != Fmt::Single;
    s.mode = if kind.fmt == Fmt::Peak { AcqMode::Peak } else { AcqMode::Sample };
    s
}

/// The whole record of `s`: a sine of `period` samples, rising through 0 at the trigger.
fn sine(kind: &Kind, s: &Setup, period: f64) -> RegFile<Take> {
    sine_about(kind, s, period, 60.0, 0.0)
}

/// `sine` of `height` codes about the code `middle`, rising through it at the trigger.
fn sine_about(kind: &Kind, s: &Setup, period: f64, height: f64, middle: f64) -> RegFile<Take> {
    let d = s.acq().derive();
    let (n, trig) = (s.depth.samples() as usize, d.trig_sample as usize);
    let at = |k: usize| {
        let x = (k as f64 - trig as f64 + BEFORE_TRIGGER) / period;
        (middle + height * (TAU * x).sin()).round() as i8
    };
    let x: Vec<i8> = match kind.fmt {
        Fmt::Peak => (0..n / 2)
            .flat_map(|k| [at(2 * k).min(at(2 * k + 1)), at(2 * k).max(at(2 * k + 1))])
            .collect(),
        _ => (0..n).map(at).collect(),
    };
    let other: &[i8] = if kind.fmt == Fmt::Single { &[] } else { &x };
    let per = kind.fmt.per_elem();
    let record = Record::new(kind.fmt, d.regs.ring_log2(), 100, [&x, other], Some((trig / per, 0)));
    RegFile::with(Take::held(vec![record], status::STOPPED | status::DONE_ANY))
}

/// The lanes the first take run of the held record draws.
fn drawn(s: &Setup, engine: &Acquire, b: &mut RegFile<Take>) -> Lanes {
    drawn_after_another(std::slice::from_ref(s), engine, b)[0]
}

/// The lanes of the pictures `views` of one held record, a take run each, in this order.
fn drawn_after_another(views: &[Setup], engine: &Acquire, b: &mut RegFile<Take>) -> Vec<Lanes> {
    drawn_with_math(views, engine, b, None).into_iter().map(|(lanes, _)| lanes).collect()
}

/// `drawn_after_another` with the Math choice `math`, and the Math trace of each picture.
fn drawn_with_math(
    views: &[Setup],
    engine: &Acquire,
    b: &mut RegFile<Take>,
    math: Option<OpChoice>,
) -> Vec<(Lanes, MathLane)> {
    let mut arena = vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4];
    let (mut bufs, readout) = (Box::new(TakeRunBufs::new()), ReadOut::new());
    let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
    let mut run = TakeRunner::new(arena, &mut bufs, &readout, || 0);
    run.set_math(math, [1, 1], false);
    let rec = engine.record();
    let mut lanes = Vec::new();
    for s in views {
        let record = RunRecord { setup: Some(s), view: rec };
        run.start(&mut *b, record, RunReads::default(), 0, Holder::TakeRun).expect("a run");
        for _ in 0..10_000 {
            if !run.active() {
                break;
            }
            run.poll(b, Some(s), 0, rec, &mut ());
        }
        assert!(matches!(run.outcome(), Outcome::Spans { .. }), "the run ends with spans");
        lanes.push((*run.spans(), *run.shown_lane2()));
    }
    lanes
}

/// The sine through the middles of the drawn columns, period near `period` columns: its period and
/// its phase (radians) at the centre column.
fn fitted(lane: &[Span; SPAN_COLS], period: f64) -> (f64, f64) {
    let points: Vec<(f64, f64)> = lane
        .iter()
        .enumerate()
        .filter(|(_, s)| **s != EMPTY)
        .map(|(c, s)| (c as f64 - CENTRE, f64::from(i32::from(s.top) + i32::from(s.bottom)) / 2.0))
        .collect();
    // least squares of a sin + b cos: the part of the energy it explains, and its phase
    let fit = |p: f64| {
        let [mut ss, mut cc, mut sc, mut ys, mut yc] = [0.0f64; 5];
        for &(u, y) in &points {
            let (s, c) = (TAU * u / p).sin_cos();
            (ss, cc, sc) = (ss + s * s, cc + c * c, sc + s * c);
            (ys, yc) = (ys + y * s, yc + y * c);
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
        (a * ys + b * yc, b.atan2(a))
    };
    let best = |around: f64, step: f64| {
        (-40..=40)
            .map(|k| around * (1.0 + step * f64::from(k)))
            .max_by(|&p, &q| fit(p).0.total_cmp(&fit(q).0))
            .unwrap()
    };
    let p = best(best(period, 0.005), 0.000_25);
    (p, fit(p).1)
}

/// The record bar and the H box of the screen, against the sample numbers of the view.
fn check_chrome(s: &Setup, engine: &Acquire, tb: Tb, what: &str) {
    let menu = ui::menu::Menu::default();
    let user = ui::menu::UserSettings::default();
    let rec = engine.record();
    let fx = Fixture { shown: *s, ..Fixture::default() };
    let power = fx.screen(Page::Scope, &menu, &user, Overlay::None).power;
    let marks = RunMarks { started: true, held: true, triggered: true };
    let mut inp =
        live_input(&menu, &user, (s, rec.split, rec.picture_tb(s.tb)), marks, power, [0; 2]);
    assert_eq!((inp.tb_label, inp.tb_ps), (tb.label(), tb.ns() * 1000), "{what}: H box");
    let (mut text, n) = (LiveText::default(), s.depth.samples());
    let bar = live(&inp, &mut text, TextBlocks::ALL).window;
    inp.record = RecordWindow { first: 0, shown: n, ..inp.record };
    let whole = live(&inp, &mut text, TextBlocks::ALL).window;
    let sample = s.acq().derive().sample_ps() as f64;
    let middle = f64::from(n) / 2.0 - s.h_pos_ps as f64 / sample;
    let half = 6.0 * tb.ns() as f64 * 1000.0 / sample;
    for (got, at) in [(bar.0, middle - half), (bar.1, middle + half)] {
        let want = f64::from(whole.0) + f64::from(whole.1 - whole.0) * at / f64::from(n);
        assert!((f64::from(got) - want).abs() <= 1.0, "{what}: record bar {got}, want {want:.1}");
    }
}

/// The picture on the glass, row by row: the traces `spans` and `lane2` under the drawn screen.
fn glass(s: &Setup, engine: &Acquire, spans: &Lanes, lane2: Option<&MathLane>) -> Vec<Row> {
    let (menu, user) = (ui::menu::Menu::default(), ui::menu::UserSettings::default());
    let fx = Fixture { shown: *s, ..Fixture::default() };
    let rec = engine.record();
    let screen = Screen {
        split: rec.split,
        tb: rec.picture_tb(s.tb),
        ..fx.screen(Page::Scope, &menu, &user, Overlay::None)
    };
    let mut overlay = Box::new(Image::new());
    overlay.render(&mut Frame::new(), &mut |f: &mut Frame| draw(f, &screen, true));
    let layers = Layers { spans, refs: NO_REFS, lane2 };
    let mut rows = vec![[0u16; WIDTH]; HEIGHT];
    for (y, row) in rows.iter_mut().enumerate() {
        layers.row(y, |x| overlay.get(x, y).value(), row);
    }
    rows
}

/// The picture `rows` (`glass`) as a PPM file.
fn write_picture(path: &std::path::Path, rows: &[Row]) {
    let mut out = format!("P6 {WIDTH} {HEIGHT} 255\n").into_bytes();
    out.extend(rows.iter().flatten().flat_map(|&p| rgb565_to_888(p)));
    std::fs::write(path, out).unwrap();
}

/// Every view of a held record shows the signal at its true place and scale. The fault it catches:
/// a time per division in Stop whose picture has a wrong period, a gap or a shifted trace.
#[test]
fn every_view_of_a_held_record_draws_the_sine_of_its_rate() {
    let dir = std::env::var_os("HELD_VIEW_FRAMES").map(std::path::PathBuf::from);
    let mut faults = Vec::new();
    for kind in &KINDS {
        for own in Tb::ALL.into_iter().filter(|t| [1, 2, 5].contains(&(t.ns() / 1_000_000))) {
            let taken = setup(kind, own);
            let d = taken.acq().derive();
            assert_eq!(d.peak_active(), kind.fmt == Fmt::Peak);
            assert_eq!(d.regs.single(), kind.fmt == Fmt::Single);
            let sample = d.sample_ps() as f64;
            let mut engine = Acquire::new();
            for &tb in Tb::ALL.iter().rev().filter(|&&t| t <= own) {
                // samples per column
                let per_col = tb.ns() as f64 * 1000.0 / PX_PER_DIV / sample;
                let period = (40.7 * per_col).max(8.3);
                let mut b = sine(kind, &taken, period);
                let shows = per_col * f64::from(INTERP_MAX) >= 1.0
                    && (kind.fmt != Fmt::Peak || per_col >= 2.0);
                assert_eq!(engine.view(&mut b, &taken, tb), shows, "{} {own:?} {tb:?}", kind.name);
                if !shows {
                    continue;
                }
                for (place, far) in [("start", i64::MAX / 4), ("middle", 0), ("end", -i64::MAX / 4)]
                {
                    let mut s = taken;
                    s.h_pos_ps = far;
                    s.h_pos_ps = engine.pan(&mut b, &taken, &s).expect("a held record pans");
                    let win: Window = display_window(&s, &engine.record());
                    let what = format!(
                        "{} {} at {} {place}: {:?} len {} first {}",
                        kind.name,
                        own.label(),
                        tb.label(),
                        win.mode,
                        win.win_len,
                        win.first()
                    );
                    let lanes = drawn(&s, &engine, &mut b);
                    let shift = s.h_pos_ps as f64 / sample;
                    let sample_at =
                        |c: usize| f64::from(d.trig_sample) - shift + (c as f64 - CENTRE) * per_col;
                    // A SINGLE record as large as its ring has no last sample; the points of an
                    // INTERP window end on the last sample, a group or a sample after it.
                    let full_ring = u32::from(kind.fmt == Fmt::Single);
                    let interp = matches!(win.mode, Mode::Interp(_));
                    let end = f64::from(s.depth.samples() - full_ring - u32::from(interp));
                    let empty = |inside: bool| {
                        (0..SPAN_COLS)
                            .filter(|&c| {
                                let whole = sample_at(c) >= 0.0 && sample_at(c + 1) <= end + 1e-6;
                                lanes[0][c] == EMPTY && whole == inside
                            })
                            .collect::<Vec<_>>()
                    };
                    let (gaps, beyond) = (empty(true), empty(false));
                    let want = period / per_col;
                    let (got, phase) = fitted(&lanes[0], want);
                    // with the trigger on the screen an INTERP window puts the crossing itself on
                    // the centre column, every other window the trigger sample
                    let aligned = interp && place == "middle";
                    let crossing = if aligned { 0.0 } else { BEFORE_TRIGGER };
                    let true_phase = TAU * (crossing - shift) / period;
                    let off = (true_phase - phase + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0;
                    let off = off / TAU * want;
                    println!(
                        "{what}: period {got:.2} want {want:.2} columns, {off:+.2} columns right, \
                         empty inside {gaps:?} beyond {beyond:?}"
                    );
                    // the first point on the first sample, the last point on the last one
                    let points_after = f64::from(win.win_len - 1) / f64::from(win.ratios().1);
                    let stops_right = match place {
                        _ if !interp => true,
                        "start" => beyond.is_empty() && sample_at(0).abs() < 0.01,
                        "end" => {
                            let last = f64::from(s.depth.samples() - 1 - full_ring);
                            let at = sample_at(0) + points_after;
                            beyond.is_empty() && (at - last).abs() < 0.01
                        }
                        _ => true,
                    };
                    let true_place = (got / want - 1.0).abs() <= 0.01 && off.abs() <= 1.5;
                    if !true_place || !gaps.is_empty() || !stops_right {
                        faults.push(what.clone());
                    }
                    check_chrome(&s, &engine, tb, &what);
                    if let Some(dir) = dir.as_ref().filter(|_| own.ns() == 2_000_000) {
                        let mut b = sine(kind, &taken, SHOWN_PERIOD);
                        let lanes = drawn(&s, &engine, &mut b);
                        let step = own.index() - tb.index();
                        let name = format!("{}_{step:02}_{}ns_{place}.ppm", kind.name, tb.ns());
                        write_picture(&dir.join(name), &glass(&s, &engine, &lanes, None));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{} wrong frames:\n{}", faults.len(), faults.join("\n"));
}

/// One Left / Right step moves every column of a zoomed held record by one sample, also where the
/// trigger leaves or enters the screen, whether the first picture shows the trigger or not. The
/// fault it catches: the trace jumps against the time axis while the user moves along it.
#[test]
fn a_step_moves_every_column_of_a_zoomed_held_record_alike() {
    let kind = &KINDS[0];
    let taken = setup(kind, Tb::Ms2);
    let sample = taken.acq().derive().sample_ps() as i64;
    for (tb, ratio) in [(Tb::Us2, 10), (Tb::Us1, 20)] {
        let mut b = sine(kind, &taken, 8.3);
        let mut engine = Acquire::new();
        assert!(engine.view(&mut b, &taken, tb));
        let win = display_window(&taken, &engine.record());
        assert_eq!((win.mode, win.win_len), (Mode::Interp(ratio), 300));
        let far = i64::from(win.half_span()) + 6;
        for (from, to) in [(0, far), (0, -far), (far, -far), (-far, far)] {
            let way = (to - from).signum();
            let views: Vec<Setup> = (0..=(to - from).abs())
                .map(|k| Setup { h_pos_ps: (from + k * way) * sample, ..taken })
                .collect();
            let lanes = drawn_after_another(&views, &engine, &mut b);
            let step = usize::from(ratio);
            for (k, two) in lanes.windows(2).enumerate() {
                let (left, right) = if way > 0 { (&two[0], &two[1]) } else { (&two[1], &two[0]) };
                // column 0 has no point before it to join to
                assert_eq!(
                    left[0][1..SPAN_COLS - step],
                    right[0][1 + step..],
                    "{} from {from} to {to}, step {k}",
                    tb.label()
                );
            }
        }
    }
}

/// Math on a held record zoomed until the screen holds fewer samples than columns: the Math trace
/// fills the screen from the first to the last position in the record and lies at its true place,
/// and both channels are drawn as without Math. The fault it catches: the scope restarts, or the
/// trace has a gap or lies beside its channels, when a user zooms into a stopped record with Math
/// on.
#[test]
fn math_of_a_zoomed_held_record_fills_the_screen_at_its_true_place() {
    let dir = std::env::var_os("HELD_VIEW_FRAMES").map(std::path::PathBuf::from);
    const POS: i32 = 60; // the channels lie above the Math trace and hide none of it
    // the record, its time base, the one it is looked at with, the samples the picture is made of
    for (depth, own, tb, source) in [
        (Depth::K8, Tb::Ms5, Tb::Us200, 255),
        (Depth::K8, Tb::Us500, Tb::Us20, 255),
        (Depth::K32, Tb::Ms2, Tb::Us2, 45),
    ] {
        let kind = Kind { name: depth.name(), depth, fmt: Fmt::Dual };
        let mut taken = setup(&kind, own);
        taken.ch[0].pos = POS;
        taken.ch[1].pos = POS;
        taken.trig_level_px = 0;
        let d = taken.acq().derive();
        let sample = d.sample_ps() as f64;
        let per_col = tb.ns() as f64 * 1000.0 / PX_PER_DIV / sample;
        let period = (40.7 * per_col).max(8.3);
        let want = period / per_col;
        let mut engine = Acquire::new();
        let mut b = sine_about(&kind, &taken, period, 20.0, f64::from(POS));
        assert!(engine.view(&mut b, &taken, tb), "{own:?} at {tb:?}");
        for (place, far) in [("first", i64::MAX / 4), ("middle", 0), ("last", -i64::MAX / 4)] {
            let mut s = taken;
            s.h_pos_ps = far;
            s.h_pos_ps = engine.pan(&mut b, &taken, &s).expect("a held record pans");
            let win = display_window(&s, &engine.record());
            let (read, ratio) = win.interp_source().expect("an INTERP view");
            assert_eq!(read.win_len, source, "{own:?} at {tb:?}");
            let plain = drawn(&s, &engine, &mut b);
            for (name, op) in [("A+B", pack(1, 0)), ("LPF1", pack(4, 0))] {
                let what =
                    format!("{} {} at {} {place} {name}", kind.name, own.label(), tb.label());
                let views = std::slice::from_ref(&s);
                let (lanes, math) = drawn_with_math(views, &engine, &mut b, OpChoice::of(op))[0];
                assert!(lanes == plain, "{what}: the channels differ from those without Math");
                // the columns of the glass that show the Math trace
                let with = glass(&s, &engine, &lanes, Some(&math));
                let without = glass(&s, &engine, &lanes, None);
                let shown =
                    (0..WIDTH).filter(|&x| (0..HEIGHT).any(|y| with[y][x] != without[y][x]));
                assert_eq!(shown.count(), SPAN_COLS, "{what}: columns with a Math trace");
                // the single-pole filter y += (x - y) / 2^k turns the sine by this angle
                let (w, keep) = (TAU / period, 1.0 - 0.5f64.powi(i32::from(CUTOFF_SHIFTS[0])));
                let lag = (keep * w.sin()).atan2(1.0 - keep * w.cos());
                let lag = if name == "LPF1" { lag } else { 0.0 };
                let (got, phase) = fitted(&math, want);
                let shift = s.h_pos_ps as f64 / sample;
                // `aligned` as in every_view_of_a_held_record_draws_the_sine_of_its_rate
                let aligned = place == "middle" && usize::from(read.win_len) <= SRC_MAX;
                let crossing = if aligned { 0.0 } else { BEFORE_TRIGGER };
                let off = TAU * (crossing - shift) / period - lag - phase;
                let off = ((off + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0) / TAU * want;
                println!(
                    "{what}: ratio {ratio}, period {got:.2} want {want:.2}, {off:+.2} columns"
                );
                // the filter starts on the first sample of the record: its lag builds up there
                let fits = if place == "first" && lag > 0.0 { 0.02 } else { 0.01 };
                assert!((got / want - 1.0).abs() <= fits && off.abs() <= 1.5, "{what}: {off:+.2}");
                if let Some(dir) = &dir {
                    write_picture(&dir.join(what.replace(' ', "_") + ".ppm"), &with);
                }
            }
        }
    }
}
