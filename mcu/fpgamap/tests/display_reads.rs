//! The display read of the shown lanes (spans::display_lanes) on the model of the read-out (fpga_model::Take). The
//! expected columns are worked out from docs/47 section 7.3: a FIFO word holds one sample of each channel, in SINGLE two
//! samples of the one channel, with zip the (max, min) pair of a group; the window counts from the trigger sample.
use fpga_model::{Fmt, Record, RegFile, Request, Take};
use fpgamap::acq::{Acq, AcqMode, Depth, Sweep, TIMEBASES};
use fpgamap::readout::{Holder, ReadOut};
use fpgamap::regs::{self, addr, Bus};
use fpgamap::chan_math::{Lane, Math, Op};
use fpgamap::spans::{display_lanes, display_math_at, display_math_piece, Span, EMPTY, SPAN_COLS};
use fpgamap::trig_align::{Align, Edge};
use fpgamap::window::{self, ChanY, Mode, Place, Window};

type Lanes = [[Span; SPAN_COLS]; 2];

/// What a lane holds before a read: a lane that is off keeps it.
const OLD: Span = Span { top: 9, bottom: -9 };

fn deep(depth: Depth, ch_on: [bool; 2]) -> Acq {
    (0..TIMEBASES as u8)
        .map(|tb| Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
        .find(|a| a.deep())
        .expect("a deep record")
}

/// A code that differs between neighbours and between channels (`step` odd), -90 ..= 90: never clamped by ChanY.
fn wave(n: usize, step: usize) -> Vec<i8> {
    (0..n).map(|k| ((k * step + k / 256) % 181) as i32 as i16 - 90).map(|v| v as i8).collect()
}

/// A finished record of a stopped recorder.
const HELD: u16 = regs::status::STOPPED | regs::status::DONE_ANY;

/// `draw_aligned` without a trigger edge.
fn draw(acq: &Acq, roll: bool, take: Take, win: &Window, on: [bool; 2]) -> (Lanes, RegFile<Take>) {
    draw_aligned(acq, roll, take, win, on, &mut Align::default())
}

/// Take, READY, the written part (placed again from the end without a trigger), one read of the lanes `on`.
fn draw_aligned(acq: &Acq, roll: bool, take: Take, win: &Window, on: [bool; 2], align: &mut Align) -> (Lanes, RegFile<Take>) {
    let mut b = RegFile::with(take);
    b.set(regs::ROLL, roll as u16);
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::Shadow).unwrap();
    let mut at = Place::of(acq, roll);
    let taken = window::take_window(win);
    window::write(&mut b, &taken, at);
    window::take(&mut b, &mut claim);
    let part = (0..3)
        .find_map(|_| {
            assert!(window::ready(&mut b));
            fpgamap::take::placed_part(&mut b, acq, roll, &taken, &mut at)
        })
        .expect("a placed window");
    let mut out = [[OLD; SPAN_COLS]; 2];
    display_lanes(&mut b, at.single, on, &mut out, [ChanY::default(); 2], true, win, acq, part, window::take_pops(win), align, None);
    (out, b)
}

/// PASS window of 300 points in the style Vectors: column k holds point k and is joined to point k - 1 before it.
/// `point(k)` = None: no sample, the column stays empty and nothing is joined to it.
fn joined(point: impl Fn(usize) -> Option<i8>) -> [Span; SPAN_COLS] {
    std::array::from_fn(|k| match (point(k), k.checked_sub(1).and_then(&point)) {
        (Some(p), Some(q)) => Span { top: p.max(q), bottom: p.min(q) },
        (Some(p), None) => Span { top: p, bottom: p },
        _ => EMPTY,
    })
}

fn check(what: &str, got: &[Span; SPAN_COLS], want: &[Span; SPAN_COLS]) {
    if let Some(k) = (0..SPAN_COLS).find(|&k| got[k] != want[k]) {
        panic!("{what}: column {k}: {:?} instead of {:?}", got[k], want[k]);
    }
}

fn pass(win_start: i32) -> Window {
    Window { mode: Mode::Pass, win_start, win_len: 300 }
}

/// DUAL: one pass of 300 words gives both lanes; a lane that is off is not written.
#[test]
fn both_lanes_of_a_dual_record_in_one_pass() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(32768, 3), wave(32768, 7)];
    let record = Record::new(Fmt::Dual, 0, 32700, [&ch[0], &ch[1]], Some((16384, 0)));
    for on in [[true, true], [true, false], [false, true]] {
        // the window begins 200 samples before the trigger, sample 16384 of the record
        let (out, b) = draw(&a, false, Take::held(vec![record.clone()], HELD), &pass(a.trig_sample() - 200), on);
        for l in 0..2 {
            let want = if on[l] { joined(|k| Some(ch[l][16384 - 200 + k])) } else { [OLD; SPAN_COLS] };
            check(&format!("lane {l} of {on:?}"), &out[l], &want);
        }
        assert_eq!((b.reads_of(addr::RECORD_FIFO), b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW)), (300, 1, 0));
    }
}

/// SINGLE: two samples in a word, the low byte first; the trigger sample is one of the two samples of its element. An odd
/// number of points ends on the low byte of its last word. The FIFO holds no lane: the shown one gets the points.
#[test]
fn single_record_in_either_lane() {
    let x = wave(65536, 5);
    for (on, l) in [([true, false], 0), ([false, true], 1)] {
        let a = deep(Depth::K64, on);
        for lane in [0u8, 1] {
            let record = Record::new(Fmt::Single, 0, 777, [&x, &[]], Some((16384, lane)));
            let trigger = 32768 + lane as usize;
            let (out, b) = draw(&a, false, Take::held(vec![record.clone()], HELD), &pass(a.trig_sample() - 101), on);
            check("SINGLE", &out[l], &joined(|k| Some(x[trigger - 101 + k])));
            check("the other lane", &out[1 - l], &[OLD; SPAN_COLS]);
            assert_eq!(b.reads_of(addr::RECORD_FIFO), 150);

            let odd = Window { win_len: 301, ..pass(a.trig_sample() - 101) };
            let (_, mut b) = draw(&a, false, Take::held(vec![record], HELD), &odd, on);
            assert_eq!((b.reads_of(addr::RECORD_FIFO), b.window.words), (151, 151));
            // the same window once more, point by point
            window::rewindow(&mut b);
            assert!(window::ready(&mut b));
            let mut points = Vec::new();
            window::pop_points(&mut b, true, 301, |p| points.push(p));
            assert_eq!(points, (0..301).map(|k| [x[trigger - 101 + k]; 2]).collect::<Vec<_>>());
        }
    }
}

/// ZIP 3, 300 groups: column k is (max, min) of the samples 3 k, 3 k + 1, 3 k + 2 of the window. DUAL gives a word of
/// maxima and a word of minima per group, SINGLE one word per group.
#[test]
fn zip_window_draws_the_extremes_of_each_group() {
    let zip = |a: &Acq| Window { mode: Mode::Zip(3), win_start: a.trig_sample() - 450, win_len: 600 };
    let groups = |x: &[i8]| -> [Span; SPAN_COLS] {
        std::array::from_fn(|k| Span { top: *x[3 * k..][..3].iter().max().unwrap(), bottom: *x[3 * k..][..3].iter().min().unwrap() })
    };
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(32768, 3), wave(32768, 7)];
    let record = Record::new(Fmt::Dual, 0, 5, [&ch[0], &ch[1]], Some((16384, 0)));
    let (out, b) = draw(&a, false, Take::held(vec![record], HELD), &zip(&a), [true, true]);
    for l in 0..2 {
        check("DUAL zip", &out[l], &groups(&ch[l][16384 - 450..]));
    }
    assert_eq!(b.reads_of(addr::RECORD_FIFO), 600);

    let a = deep(Depth::K64, [false, true]);
    let x = wave(65536, 5);
    let record = Record::new(Fmt::Single, 0, 5, [&x, &[]], Some((16384, 1)));
    let (out, b) = draw(&a, false, Take::held(vec![record], HELD), &zip(&a), [false, true]);
    check("SINGLE zip", &out[1], &groups(&x[32769 - 450..]));
    assert_eq!(b.reads_of(addr::RECORD_FIFO), 300);
}

/// The window begins 100 samples before the first sample of the record (the trigger came 50 samples after it): the ring
/// holds nothing there (Record::FILL), those columns stay empty and the first drawn one is not joined to them.
#[test]
fn window_that_begins_before_the_record() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(16434, 3), wave(16434, 7)];
    let record = Record::new(Fmt::Dual, 0, 20000, [&ch[0], &ch[1]], Some((50, 0)));
    let (out, _) = draw(&a, false, Take::held(vec![record], HELD), &pass(a.trig_sample() - 150), [true, true]);
    for l in 0..2 {
        check("head", &out[l], &joined(|k| k.checked_sub(100).map(|s| ch[l][s])));
    }
}

/// Stopped before the trigger, 20000 of 32768 samples: the record ends where the whole one would have ended, so its
/// samples are 12768 .. 32768. The window is placed a second time, from the end. One window lies in the written part, one
/// begins 100 samples before it.
#[test]
fn record_stopped_before_its_trigger() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(20000, 3), wave(20000, 7)];
    let record = Record::new(Fmt::Dual, 0, 30000, [&ch[0], &ch[1]], None);
    for first in [16234usize, 12668] {
        let (out, b) = draw(&a, false, Take::held(vec![record.clone()], HELD), &pass(first as i32), [true, true]);
        for l in 0..2 {
            check(&format!("from {first}, lane {l}"), &out[l], &joined(|k| (first + k).checked_sub(12768).map(|s| ch[l][s])));
        }
        assert_eq!((b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW), b.reads_of(addr::RECORD_FIFO)), (1, 1, 300));
    }
}

/// A running roll record holds 200 samples of its ring: a LIVE take, no trigger, the window counts from the newest
/// sample. The first 100 columns of the last 300 samples lie before the record, the others show samples 0 .. 200.
#[test]
fn filling_roll_record_grows_from_the_right() {
    for (depth, on) in [(Depth::K8, [true, true]), (Depth::K64, [true, false]), (Depth::K64, [false, true])] {
        let a = (0..TIMEBASES as u8)
            .map(|tb| Acq { tb, depth, ch_on: on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
            .find(|a| a.roll(Sweep::Auto, false))
            .expect("a roll setting");
        let single = a.regs().single();
        assert_eq!(single, depth == Depth::K64);
        let n = a.depth.samples() as i32;
        let ch = [wave(200, 3), wave(200, 7)];
        let format = if single { Fmt::Single } else { Fmt::Dual };
        let of = |l: usize| if single { &ch[0] } else { &ch[l] };
        let samples: [&[i8]; 2] = [&ch[0], if single { &[] } else { &ch[1] }];
        let record = Record::new(format, a.regs().ring_log2(), 40, samples, None);
        // the take reads the record in flight, not the finished one
        let mut take = Take::running();
        take.live = Some(record);
        let (out, b) = draw(&a, true, take, &pass(n - 300), on);
        for l in 0..2 {
            let want = if on[l] { joined(|k| k.checked_sub(100).map(|s| of(l)[s])) } else { [OLD; SPAN_COLS] };
            check(&format!("roll {on:?}, lane {l}"), &out[l], &want);
        }
        assert_eq!(b.kind, Request::Live);
        assert_eq!((b.window.offset, b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW)), (-300, 1, 0));
    }
}

/// An edge that rises by `slope` codes per sample and crosses code 0 half a sample before the trigger sample, held at
/// +-100 far from it.
fn edge_at(trigger: usize, n: usize, slope: i32) -> Vec<i8> {
    (0..n as i32).map(|k| ((k - trigger as i32) * slope + slope / 2).clamp(-100, 100) as i8).collect()
}

/// The middle of the drawn column (the trace itself; a column is joined to the one before it).
fn middle(s: &Span) -> f64 {
    (s.top as f64 + s.bottom as f64) / 2.0
}

/// The columns 100 ..= 200 follow the line of `slope` codes per column through code 0 at column `cross`, to 1.5 codes: the
/// rounding of a point, half a column of the joined trace and half an output of the skip.
fn check_line(what: &str, lane: &[Span; SPAN_COLS], cross: f64, slope: f64) {
    for k in 100..=200 {
        let (got, want) = (middle(&lane[k]), (k as f64 - cross) * slope);
        assert!((got - want).abs() <= 1.5, "{what}: column {k}: {got} instead of {want}");
    }
}

/// The fastest settings of a depth draw an INTERP window; `ratio` columns are one sample.
fn interp(ch_on: [bool; 2]) -> (Acq, Window, usize) {
    (0..TIMEBASES as u8)
        .map(|tb| Acq { tb, depth: Depth::K8, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
        .find_map(|a| {
            let win = Window::of(&a);
            let (_, ratio) = win.interp_source()?;
            (4..=10).contains(&ratio).then_some((a, win, ratio as usize))
        })
        .expect("an INTERP window")
}

/// INTERP, DUAL: the source points of both lanes come in one pass. With the trigger edge the crossing of the level is
/// drawn at the centre column 150 and the other lane takes the same shift; without it the trigger SAMPLE is at column 150
/// and the crossing half a sample (ratio / 2 columns) before it.
#[test]
fn interpolated_window_aligns_both_lanes_to_the_trigger_edge() {
    let (a, win, ratio) = interp([true, true]);
    let n = a.depth.samples() as usize;
    let t = a.trig_sample() as usize;
    for trigger_lane in [0u8, 1] {
        let mut ch = [edge_at(t, n, 4), edge_at(t, n, 4)];
        // the other lane: falling and half as steep, code 0 at the same time
        ch[1 - trigger_lane as usize] = (0..n as i32).map(|k| ((t as i32 - k) * 2 - 1).clamp(-100, 100) as i8).collect();
        let slopes = if trigger_lane == 0 { [4.0, -2.0] } else { [-2.0, 4.0] };
        let record = Record::new(Fmt::Dual, a.regs().ring_log2(), 99, [&ch[0], &ch[1]], Some((t, 0)));
        for edge in [Some(Edge { level: 0, falling: false }), None] {
            let mut align = Align { edge, lane: trigger_lane, skip: None };
            let (out, b) = draw_aligned(&a, false, Take::held(vec![record.clone()], HELD), &win, [true, true], &mut align);
            let cross = if edge.is_some() { 150.0 } else { 150.0 - ratio as f64 / 2.0 };
            for l in 0..2 {
                check_line(&format!("ratio {ratio}, edge {edge:?} on {trigger_lane}, lane {l}"), &out[l], cross, slopes[l] / ratio as f64);
            }
            // the points of the window, 7 for the filter and 4 spare on each side
            assert_eq!(b.reads_of(addr::RECORD_FIFO), 300usize.div_ceil(ratio) + 7 + 8);
            assert_eq!(align.skip.is_some(), edge.is_some());
        }
    }
}

/// INTERP, SINGLE: the trigger sample is the first or the second sample of its element; the crossing stays at column 150.
#[test]
fn interpolated_single_window_keeps_the_edge_in_the_centre() {
    for (on, l) in [([true, false], 0u8), ([false, true], 1)] {
        let (a, win, ratio) = interp(on);
        let (n, t) = (a.depth.samples() as usize, a.trig_sample() as usize);
        for second in [0u8, 1] {
            // the element holds samples t and t + 1: with `second` the record begins one sample earlier
            let x = edge_at(t + second as usize, n, 4);
            let record = Record::new(Fmt::Single, a.regs().ring_log2(), 98, [&x, &[]], Some((t / 2, second)));
            let mut align = Align { edge: Some(Edge { level: 0, falling: false }), lane: l, skip: None };
            let (out, _) = draw_aligned(&a, false, Take::held(vec![record], HELD), &win, on, &mut align);
            check_line(&format!("SINGLE {on:?}, sample {second}"), &out[l as usize], 150.0, 4.0 / ratio as f64);
            check("the other lane", &out[1 - l as usize], &[OLD; SPAN_COLS]);
        }
    }
}

/// CH1 + CH2 of equal scale and position 0: the Math trace is the sum of the codes.
fn sum() -> Math {
    Math::new(Op::Add, Lane { pos: 0, vdiv_uv: 100_000 }, Lane { pos: 0, vdiv_uv: 100_000 })
}

/// Take, READY and the Math read of `win` in pieces of `piece` points (0 = one call); (CH1, CH2, Math).
fn draw_math(a: &Acq, take: Take, win: &Window, math: Math, piece: u16, align: &mut Align) -> ([[Span; SPAN_COLS]; 3], RegFile<Take>) {
    let mut b = RegFile::with(take);
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::Shadow).unwrap();
    let mut at = Place::of(a, false);
    let taken = window::take_window(win);
    window::write(&mut b, &taken, at);
    window::take(&mut b, &mut claim);
    assert!(window::ready(&mut b));
    let part = fpgamap::take::placed_part(&mut b, a, false, &taken, &mut at).expect("a record with its trigger");
    let (mut out, mut lane2) = ([[OLD; SPAN_COLS]; 2], [OLD; SPAN_COLS]);
    let y = ChanY::default();
    let count = window::take_pops(win);
    // display_math_piece: lane 0 = CH1, out[1] = CH2 (with its ChanY), the last lane = Math
    if piece == 0 {
        display_math_at(&mut b, &mut out, (y, &mut lane2), y, math, true, win, a, part, count, align).unwrap();
    } else {
        let mut resume = None;
        let mut first = 0;
        while first < count {
            let k = piece.min(count - first);
            display_math_piece(&mut b, &mut out, (y, &mut lane2), y, math, true, win, a, part, (first, k), Some(&mut resume), align).unwrap();
            first += k;
        }
        assert!(resume.is_none(), "the last piece finishes the lanes");
    }
    ([out[0], out[1], lane2], b)
}

/// Math CH1 + CH2 over a PASS window: one word holds the pair of codes that is added. In one call and in pieces.
#[test]
fn math_adds_the_two_samples_of_a_word() {
    let a = deep(Depth::K32, [true, true]);
    // |a + b| <= 90: no clipping at the edge of the screen
    let half = |step| wave(32768, step).iter().map(|v| v / 2).collect::<Vec<i8>>();
    let ch = [half(3), half(7)];
    let record = Record::new(Fmt::Dual, 0, 777, [&ch[0], &ch[1]], Some((16384, 0)));
    let first = 16384 - 200;
    for piece in [0, 300, 128, 58] {
        let mut align = Align::default();
        let (out, b) = draw_math(&a, Take::held(vec![record.clone()], HELD), &pass(a.trig_sample() - 200), sum(), piece, &mut align);
        check("CH1", &out[0], &joined(|k| Some(ch[0][first + k])));
        check("CH2", &out[1], &joined(|k| Some(ch[1][first + k])));
        check("CH1 + CH2", &out[2], &joined(|k| Some(ch[0][first + k] + ch[1][first + k])));
        assert_eq!(b.burst_pops, 300, "pieces of {piece}");
    }
}

/// Math over ZIP groups: a word of maxima, then a word of minima. The sum lies within max + max and min + min.
#[test]
fn math_of_a_zip_window_spans_the_sums_of_the_extremes() {
    let a = deep(Depth::K32, [true, true]);
    let half = |step| wave(32768, step).iter().map(|v| v / 2).collect::<Vec<i8>>();
    let ch = [half(3), half(7)];
    let record = Record::new(Fmt::Dual, 0, 777, [&ch[0], &ch[1]], Some((16384, 0)));
    let win = Window { mode: Mode::Zip(3), win_start: a.trig_sample() - 450, win_len: 600 };
    let group = |l: usize, k: usize| {
        let g = &ch[l][16384 - 450 + 3 * k..][..3];
        (*g.iter().max().unwrap(), *g.iter().min().unwrap())
    };
    for piece in [0, 128] {
        let mut align = Align::default();
        let (out, _) = draw_math(&a, Take::held(vec![record.clone()], HELD), &win, sum(), piece, &mut align);
        let lane = |l: usize| std::array::from_fn(|k| Span { top: group(l, k).0, bottom: group(l, k).1 });
        check("CH1", &out[0], &lane(0));
        check("CH2", &out[1], &lane(1));
        let math = std::array::from_fn(|k| Span { top: group(0, k).0 + group(1, k).0, bottom: group(0, k).1 + group(1, k).1 });
        check("CH1 + CH2", &out[2], &math);
    }
}

/// Math over an INTERP window: all three traces are shifted by the crossing of the trigger lane.
#[test]
fn math_of_an_interpolated_window_is_aligned_with_its_lanes() {
    let (a, win, ratio) = interp([true, true]);
    let (n, t) = (a.depth.samples() as usize, a.trig_sample() as usize);
    let ch = [edge_at(t, n, 4), edge_at(t, n, 2)];
    let record = Record::new(Fmt::Dual, a.regs().ring_log2(), 99, [&ch[0], &ch[1]], Some((t, 0)));
    let mut align = Align { edge: Some(Edge { level: 0, falling: false }), lane: 0, skip: None };
    let (out, _) = draw_math(&a, Take::held(vec![record], HELD), &win, sum(), 0, &mut align);
    for (l, slope) in [4.0, 2.0, 6.0].into_iter().enumerate() {
        // the sum stays on the screen for 16 samples on each side of the crossing
        let cols = 150 - 50.min(12 * ratio)..=150 + 50.min(12 * ratio);
        for k in cols {
            let (got, want) = (middle(&out[l][k]), (k as f64 - 150.0) * slope / ratio as f64);
            assert!((got - want).abs() <= 2.0, "trace {l}: column {k}: {got} instead of {want}");
        }
    }
}
