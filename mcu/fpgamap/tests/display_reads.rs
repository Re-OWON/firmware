//! The display read of the shown lanes (spans::display_lanes) on the model of the read-out
//! (fpga_model::Take). The expected columns are worked out from the record contract: a FIFO word
//! holds one sample of each channel, in SINGLE two samples of the one channel, with zip the (max,
//! min) pair of a group; the window counts from the trigger sample.
use fpga_model::{Fmt, Record, RegFile, Request, Take};
use fpgamap::regs::{self, Bus, addr};
use fpgamap::spans::{ChannelLanes, DisplayRead, MathLanes, display_lanes, display_math};
use fpgamap::window;
use scope_core::acq::{Acq, AcqMode, Depth, ROLL_FROM_TB, Sweep};
use scope_core::chan_math::{Lane, Math, Op, display_read};
use scope_core::readout::{Holder, ReadOut};
use scope_core::setup::Partial;
use scope_core::spans::{EMPTY, SPAN_COLS, Span};
use scope_core::timebase::Tb;
use scope_core::trig_align::{Align, Edge};
use scope_core::window::{ChanY, Mode, Place, Window};

type Lanes = [[Span; SPAN_COLS]; 2];

/// What a lane holds before a read: a lane that is off keeps it.
const OLD: Span = Span { top: 9, bottom: -9 };

fn deep(depth: Depth, ch_on: [bool; 2]) -> Acq {
    Tb::ALL
        .into_iter()
        .map(|tb| Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
        .find(|a| a.derive().deep())
        .expect("a deep record")
}

/// A code that differs between neighbours and between channels (`step` odd), -90 ..= 90: never
/// clamped by ChanY.
fn wave(n: usize, step: usize) -> Vec<i8> {
    (0..n).map(|k| ((k * step + k / 256) % 181) as i32 as i16 - 90).map(|v| v as i8).collect()
}

/// A finished record of a stopped recorder.
const HELD: u16 = regs::status::STOPPED | regs::status::DONE_ANY;

/// `draw_aligned` without a trigger edge.
fn draw(acq: &Acq, roll: bool, take: Take, win: &Window, on: [bool; 2]) -> (Lanes, RegFile<Take>) {
    draw_aligned(acq, roll, take, win, on, &mut Align::default())
}

/// `draw_style` in the style Vectors.
fn draw_aligned(
    acq: &Acq,
    roll: bool,
    take: Take,
    win: &Window,
    on: [bool; 2],
    align: &mut Align,
) -> (Lanes, RegFile<Take>) {
    draw_style(acq, roll, take, win, on, true, align)
}

/// Take of the window of `win`, READY, the written part (placed again from the end without a
/// trigger).
fn taken(acq: &Acq, roll: bool, take: Take, win: &Window) -> (RegFile<Take>, Place, Partial) {
    let live = take.live.clone();
    let mut b = RegFile::with(take);
    b.set(regs::ROLL, u16::from(roll));
    if roll {
        // ROLL acts at a record start, which drops the record in flight: the filling record comes
        // after the arm
        b.strobe(regs::CMD_ARM);
        b.live = live;
    }
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::TakeRun).unwrap();
    let mut at = Place::of(acq, roll);
    let source = scope_core::window::take_window(win);
    window::write(&mut b, &source, at);
    window::take(&mut b, &mut claim);
    let part = (0..3)
        .find_map(|_| {
            assert!(window::ready(&mut b, &claim));
            fpgamap::take::placed_part(&mut b, acq, roll, &source, &mut at, &mut claim)
        })
        .expect("a placed window");
    (b, at, part)
}

/// `taken`, then one read of the lanes `on` in the style
/// Vectors or Join (vectors off).
fn draw_style(
    acq: &Acq,
    roll: bool,
    take: Take,
    win: &Window,
    on: [bool; 2],
    vectors: bool,
    align: &mut Align,
) -> (Lanes, RegFile<Take>) {
    let (mut b, at, part) = taken(acq, roll, take, win);
    let mut out = [[OLD; SPAN_COLS]; 2];
    display_lanes(
        &mut b,
        &DisplayRead { win, acq, part, vectors },
        at.single(),
        scope_core::window::take_pops(win),
        ChannelLanes { on, out: &mut out, y: [ChanY::default(); 2] },
        align,
        None,
    );
    (out, b)
}

/// PASS window of 300 points in the style Vectors: column k holds point k and is joined to point
/// k - 1 before it. `point(k)` = None: no sample, the column stays empty and nothing is joined to
/// it.
fn joined(point: impl Fn(usize) -> Option<i8>) -> [Span; SPAN_COLS] {
    std::array::from_fn(|k| match (point(k), k.checked_sub(1).and_then(&point)) {
        (Some(p), Some(q)) => Span { top: p.max(q), bottom: p.min(q) },
        (Some(p), None) => Span { top: p, bottom: p },
        _ => EMPTY,
    })
}

/// The same window in the style Join: column k is joined to the first point of the next column, not
/// to the one before.
fn joined_to_next(point: impl Fn(usize) -> Option<i8>) -> [Span; SPAN_COLS] {
    std::array::from_fn(|k| {
        match (point(k), Some(k + 1).filter(|&n| n < SPAN_COLS).and_then(&point)) {
            (Some(p), Some(q)) => Span { top: p.max(q), bottom: p.min(q) },
            (Some(p), None) => Span { top: p, bottom: p },
            _ => EMPTY,
        }
    })
}

/// The column of one ZIP group.
fn extremes(group: &[i8]) -> Span {
    Span { top: *group.iter().max().unwrap(), bottom: *group.iter().min().unwrap() }
}

fn check(what: &str, got: &[Span; SPAN_COLS], want: &[Span; SPAN_COLS]) {
    if let Some(k) = (0..SPAN_COLS).find(|&k| got[k] != want[k]) {
        panic!("{what}: column {k}: {:?} instead of {:?}", got[k], want[k]);
    }
}

fn pass(win_start: i32) -> Window {
    Window::new(Mode::Pass, win_start, 300)
}

/// DUAL: one pass of 300 words gives both lanes; a lane that is off is not written.
#[test]
fn both_lanes_of_a_dual_record_in_one_pass() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(32768, 3), wave(32768, 7)];
    let record = Record::new(Fmt::Dual, 0, 32700, [&ch[0], &ch[1]], Some((16384, 0)));
    for on in [[true, true], [true, false], [false, true]] {
        // the window begins 200 samples before the trigger, sample 16384 of the record
        let (out, b) = draw(
            &a,
            false,
            Take::held(vec![record.clone()], HELD),
            &pass(a.derive().trig_sample - 200),
            on,
        );
        for l in 0..2 {
            let want =
                if on[l] { joined(|k| Some(ch[l][16384 - 200 + k])) } else { [OLD; SPAN_COLS] };
            check(&format!("lane {l} of {on:?}"), &out[l], &want);
        }
        assert_eq!(
            (
                b.reads_of(addr::RECORD_FIFO),
                b.writes_to(addr::CMD_TAKE),
                b.writes_to(addr::CMD_REWINDOW)
            ),
            (300, 1, 0)
        );
    }
}

/// SINGLE: two samples in a word, the low byte first; the trigger sample is one of the two samples
/// of its element. An odd number of points ends on the low byte of its last word. The FIFO holds no
/// lane: the shown one gets the points.
#[test]
fn single_record_in_either_lane() {
    let x = wave(65536, 5);
    for (on, l) in [([true, false], 0), ([false, true], 1)] {
        let a = deep(Depth::K64, on);
        for lane in [0u8, 1] {
            let record = Record::new(Fmt::Single, 0, 777, [&x, &[]], Some((16384, lane)));
            let trigger = 32768 + lane as usize;
            let (out, b) = draw(
                &a,
                false,
                Take::held(vec![record.clone()], HELD),
                &pass(a.derive().trig_sample - 101),
                on,
            );
            check("SINGLE", &out[l], &joined(|k| Some(x[trigger - 101 + k])));
            check("the other lane", &out[1 - l], &[OLD; SPAN_COLS]);
            assert_eq!(b.reads_of(addr::RECORD_FIFO), 150);

            let odd = Window::new(Mode::Pass, a.derive().trig_sample - 101, 301);
            let (_, mut b) = draw(&a, false, Take::held(vec![record], HELD), &odd, on);
            assert_eq!((b.reads_of(addr::RECORD_FIFO), b.window.words), (151, 151));
            // the same window once more, point by point
            let readout = ReadOut::new();
            let mut claim = readout.claim(Holder::TakeRun).unwrap();
            window::rewindow(&mut b, &mut claim);
            assert!(window::ready(&mut b, &claim));
            let mut points = Vec::new();
            window::pop_points(&mut b, true, 301, |p| points.push(p));
            assert_eq!(points, (0..301).map(|k| [x[trigger - 101 + k]; 2]).collect::<Vec<_>>());
        }
    }
}

/// ZIP 3, 300 groups: column k is (max, min) of the samples 3 k, 3 k + 1, 3 k + 2 of the window.
/// DUAL gives a word of maxima and a word of minima per group, SINGLE one word per group.
#[test]
fn zip_window_draws_the_extremes_of_each_group() {
    let zip = |a: &Acq| Window::new(Mode::Zip(3), a.derive().trig_sample - 450, 600);
    let groups = |x: &[i8]| -> [Span; SPAN_COLS] {
        std::array::from_fn(|k| Span {
            top: *x[3 * k..][..3].iter().max().unwrap(),
            bottom: *x[3 * k..][..3].iter().min().unwrap(),
        })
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

/// The window begins 100 samples before the first sample of the record (the trigger came 50 samples
/// after it): the ring holds nothing there (Record::FILL), those columns stay empty and the first
/// drawn one is not joined to them.
#[test]
fn window_that_begins_before_the_record() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(16434, 3), wave(16434, 7)];
    let record = Record::new(Fmt::Dual, 0, 20000, [&ch[0], &ch[1]], Some((50, 0)));
    let (out, _) = draw(
        &a,
        false,
        Take::held(vec![record], HELD),
        &pass(a.derive().trig_sample - 150),
        [true, true],
    );
    for l in 0..2 {
        check("head", &out[l], &joined(|k| k.checked_sub(100).map(|s| ch[l][s])));
    }
}

/// Stopped before the trigger, 20000 of 32768 samples: the record ends where the whole one would
/// have ended, so its samples are 12768 .. 32768. The window is placed a second time, from the end.
/// One window lies in the written part, one begins 100 samples before it.
#[test]
fn record_stopped_before_its_trigger() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(20000, 3), wave(20000, 7)];
    let record = Record::new(Fmt::Dual, 0, 30000, [&ch[0], &ch[1]], None);
    for first in [16234usize, 12668] {
        let (out, b) = draw(
            &a,
            false,
            Take::held(vec![record.clone()], HELD),
            &pass(first as i32),
            [true, true],
        );
        for l in 0..2 {
            check(
                &format!("from {first}, lane {l}"),
                &out[l],
                &joined(|k| (first + k).checked_sub(12768).map(|s| ch[l][s])),
            );
        }
        assert_eq!(
            (
                b.writes_to(addr::CMD_TAKE),
                b.writes_to(addr::CMD_REWINDOW),
                b.reads_of(addr::RECORD_FIFO)
            ),
            (1, 1, 300)
        );
    }
}

/// A running roll record holds 200 samples of its ring: a LIVE take, no trigger, the window counts
/// from the newest sample. The first 100 columns of the last 300 samples lie before the record, the
/// others show samples 0 .. 200.
#[test]
fn filling_roll_record_grows_from_the_right() {
    for (depth, on) in
        [(Depth::K8, [true, true]), (Depth::K64, [true, false]), (Depth::K64, [false, true])]
    {
        let a = Tb::ALL
            .into_iter()
            .map(|tb| Acq {
                tb,
                depth,
                ch_on: on,
                mode: AcqMode::Sample,
                split: 0,
                seg_choice: 0,
                lp: 0,
            })
            .find(|a| a.roll(Sweep::Auto, false))
            .expect("a roll setting");
        let single = a.derive().regs.single();
        assert_eq!(single, depth == Depth::K64);
        let n = a.depth.samples() as i32;
        let ch = [wave(200, 3), wave(200, 7)];
        let format = if single { Fmt::Single } else { Fmt::Dual };
        let of = |l: usize| if single { &ch[0] } else { &ch[l] };
        let samples: [&[i8]; 2] = [&ch[0], if single { &[] } else { &ch[1] }];
        let record = Record::new(format, a.derive().regs.ring_log2(), 40, samples, None);
        // the take reads the record in flight, not the finished one
        let mut take = Take::running();
        take.live = Some(record);
        let (out, b) = draw(&a, true, take, &pass(n - 300), on);
        for l in 0..2 {
            let want = if on[l] {
                joined(|k| k.checked_sub(100).map(|s| of(l)[s]))
            } else {
                [OLD; SPAN_COLS]
            };
            check(&format!("roll {on:?}, lane {l}"), &out[l], &want);
        }
        assert_eq!(b.kind, Request::Live);
        assert_eq!(
            (b.window.offset, b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW)),
            (-300, 1, 0)
        );
    }
}

/// The ZIP window of a running roll record (`Window::roll`: the last 300 groups) in every format,
/// the record filled with one group, half of the window and one element more, the whole window, the
/// whole record. A column shows the extremes of its group, or nothing when a sample of the group
/// lies before the record.
#[test]
fn filling_roll_record_in_a_zip_window() {
    for (depth, on, mode, format) in [
        (Depth::K4, [true, true], AcqMode::Sample, Fmt::Dual),
        (Depth::K32, [true, true], AcqMode::Sample, Fmt::Dual),
        (Depth::K64, [true, false], AcqMode::Sample, Fmt::Single),
        (Depth::K4, [true, true], AcqMode::Peak, Fmt::Peak),
        (Depth::K32, [true, true], AcqMode::Peak, Fmt::Peak),
    ] {
        let a = Acq { tb: ROLL_FROM_TB, depth, ch_on: on, mode, split: 0, seg_choice: 0, lp: 0 };
        assert!(a.roll(Sweep::Auto, false));
        let win = Window::roll(&a);
        let Mode::Zip(zip) = win.mode else { panic!("{win:?}") };
        let (zip, n) = (zip as usize, a.depth.samples() as usize);
        assert_eq!(win.win_len, 600);
        // samples of one element
        let dom = if format == Fmt::Dual { 1 } else { 2 };
        for filled in [zip.next_multiple_of(dom), 150 * zip + dom, 300 * zip, n] {
            let ch = [wave(filled, 3), wave(filled, 7)];
            let samples: [&[i8]; 2] = [&ch[0], if format == Fmt::Single { &[] } else { &ch[1] }];
            let mut take = Take::running();
            take.live = Some(Record::new(format, a.derive().regs.ring_log2(), 40, samples, None));
            let (out, b) = draw(&a, true, take, &win, on);
            for l in 0..2 {
                // the window and the record end together: group k begins 300 zip - k zip samples
                // before the end
                let want: [Span; SPAN_COLS] =
                    std::array::from_fn(|k| match filled.checked_sub((300 - k) * zip) {
                        _ if !on[l] => OLD,
                        Some(first) => extremes(&ch[l][first..][..zip]),
                        None => EMPTY,
                    });
                check(&format!("{format:?} {depth:?}, {filled} samples, lane {l}"), &out[l], &want);
            }
            assert_eq!(
                b.reads_of(addr::RECORD_FIFO),
                if format == Fmt::Single { 300 } else { 600 }
            );
        }
    }
}

/// Stopped 40 elements after the trigger: the record holds its trigger, the window reaches past its
/// end, where the ring holds nothing of it. Those columns stay empty; a ZIP group with one sample
/// past the end is not drawn at all. Every format, both styles, windows from an even and an odd
/// sample. A SINGLE trigger is one of two samples and the FPGA does not tell which, so its last
/// sample is never drawn.
#[test]
fn record_stopped_shortly_after_its_trigger() {
    const POST: usize = 40;
    let peak = Tb::ALL
        .into_iter()
        .map(|tb| Acq {
            tb,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        })
        .find(|a| a.derive().deep() && a.derive().peak_active())
        .expect("a deep PEAK record");
    for (a, format, lane) in [
        (deep(Depth::K32, [true, true]), Fmt::Dual, 0),
        (peak, Fmt::Peak, 0),
        (deep(Depth::K64, [true, false]), Fmt::Single, 0),
        (deep(Depth::K64, [true, false]), Fmt::Single, 1),
    ] {
        let (dom, single) = (if format == Fmt::Dual { 1 } else { 2 }, format == Fmt::Single);
        // the first half of a K32 PEAK record is 8192 elements
        let pre = a.derive().trig_sample as usize / dom;
        let ch = [wave((pre + 1 + POST) * dom, 3), wave((pre + 1 + POST) * dom, 7)];
        let samples: [&[i8]; 2] = [&ch[0], if single { &[] } else { &ch[1] }];
        let record =
            Record::new(format, 0, 30000 % Record::capacity(format, 0), samples, Some((pre, lane)));
        let trigger = pre * dom + lane as usize;
        // samples from the trigger sample on that are certain
        let after = (1 + POST) * dom - usize::from(single);
        for vectors in [true, false] {
            for before in [200, 201] {
                let what = |l| {
                    format!(
                        "{format:?} lane bit {lane}, vectors {vectors}, from -{before}: lane {l}"
                    )
                };
                let drawn = |win: &Window| {
                    draw_style(
                        &a,
                        false,
                        Take::held(vec![record.clone()], HELD),
                        win,
                        a.ch_on,
                        vectors,
                        &mut Align::default(),
                    )
                };
                let shown = |l: usize| a.ch_on[l];
                // PASS: column k = point k
                let (out, b) = drawn(&pass(a.derive().trig_sample - before as i32));
                for l in (0..2).filter(|&l| shown(l)) {
                    let point =
                        |k: usize| (k < before + after).then(|| ch[l][trigger - before + k]);
                    check(
                        &what(l),
                        &out[l],
                        &if vectors { joined(point) } else { joined_to_next(point) },
                    );
                }
                assert_eq!((b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW)), (1, 0));
                // ZIP 3: column k = the samples 3 k .. 3 k + 3, the same in both styles
                let (out, _) =
                    drawn(&Window::new(Mode::Zip(3), a.derive().trig_sample - before as i32, 600));
                for l in (0..2).filter(|&l| shown(l)) {
                    let want = std::array::from_fn(|k| match 3 * k + 3 <= before + after {
                        true => extremes(&ch[l][trigger - before + 3 * k..][..3]),
                        false => EMPTY,
                    });
                    check(&what(l), &out[l], &want);
                }
            }
        }
    }
}

/// An edge that rises by `slope` codes per sample and crosses code 0 half a sample before the
/// trigger sample, held at
/// +-100 far from it.
fn edge_at(trigger: usize, n: usize, slope: i32) -> Vec<i8> {
    (0..n as i32)
        .map(|k| ((k - trigger as i32) * slope + slope / 2).clamp(-100, 100) as i8)
        .collect()
}

/// The middle of the drawn column (the trace itself; a column is joined to the one before it).
fn middle(s: &Span) -> f64 {
    (f64::from(s.top) + f64::from(s.bottom)) / 2.0
}

/// The columns 100 ..= 200 follow the line of `slope` codes per column through code 0 at column
/// `cross`, to 1.5 codes: the rounding of a point, half a column of the joined trace and half an
/// output of the skip.
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn check_line(what: &str, lane: &[Span; SPAN_COLS], cross: f64, slope: f64) {
    for k in 100..=200 {
        let (got, want) = (middle(&lane[k]), (k as f64 - cross) * slope);
        assert!((got - want).abs() <= 1.5, "{what}: column {k}: {got} instead of {want}");
    }
}

/// The line through the middles of the columns 100 ..= 200 (least squares): the column where it
/// crosses code 0 and its codes per column. The rounding of the points averages out, so this sees
/// a shift of the whole trace by one column, which the tolerance of `check_line` (1.5 codes =
/// several columns on a slope of 0.4) does not.
fn fitted_line(lane: &[Span; SPAN_COLS]) -> (f64, f64) {
    let (n, xs): (f64, Vec<f64>) = (101.0, (100..=200).map(f64::from).collect());
    let ys: Vec<f64> = (100..=200).map(|k| middle(&lane[k])).collect();
    let (mx, my) = (xs.iter().sum::<f64>() / n, ys.iter().sum::<f64>() / n);
    let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
    let sxx: f64 = xs.iter().map(|x| (x - mx) * (x - mx)).sum();
    let slope = sxy / sxx;
    (mx - my / slope, slope)
}

/// The fastest settings of a depth draw an INTERP window; `ratio` columns are one sample.
fn interp(ch_on: [bool; 2]) -> (Acq, Window, usize) {
    Tb::ALL
        .into_iter()
        .map(|tb| Acq {
            tb,
            depth: Depth::K8,
            ch_on,
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        })
        .find_map(|a| {
            let win = Window::of(&a);
            let (_, ratio) = win.interp_source()?;
            (4..=10).contains(&ratio).then_some((a, win, ratio as usize))
        })
        .expect("an INTERP window")
}

/// INTERP, DUAL: the source points of both lanes come in one pass. With the trigger edge the
/// crossing of the level is drawn at the centre column 150 and the other lane takes the same shift;
/// without it the trigger SAMPLE is at column 150 and the crossing half a sample (ratio / 2
/// columns) before it.
#[test]
fn interpolated_window_aligns_both_lanes_to_the_trigger_edge() {
    let (a, win, ratio) = interp([true, true]);
    let n = a.depth.samples() as usize;
    let t = a.derive().trig_sample as usize;
    for trigger_lane in [0u8, 1] {
        let mut ch = [edge_at(t, n, 4), edge_at(t, n, 4)];
        // the other lane: falling and half as steep, code 0 at the same time
        ch[1 - trigger_lane as usize] =
            (0..n as i32).map(|k| ((t as i32 - k) * 2 - 1).clamp(-100, 100) as i8).collect();
        let slopes = if trigger_lane == 0 { [4.0, -2.0] } else { [-2.0, 4.0] };
        let record =
            Record::new(Fmt::Dual, a.derive().regs.ring_log2(), 99, [&ch[0], &ch[1]], Some((t, 0)));
        for edge in [Some(Edge { level: 0, falling: false }), None] {
            let mut align = Align { edge, lane: trigger_lane, skip: None };
            let (out, b) = draw_aligned(
                &a,
                false,
                Take::held(vec![record.clone()], HELD),
                &win,
                [true, true],
                &mut align,
            );
            let cross = if edge.is_some() { 150.0 } else { 150.0 - ratio as f64 / 2.0 };
            for l in 0..2 {
                // the whole trace is on its column: with the edge within half a column of 150;
                // without it the nominal skip draws the crossing up to a column after the model's
                let (at, slope) = fitted_line(&out[l]);
                let late = at - cross;
                let ok =
                    if edge.is_some() { late.abs() <= 0.5 } else { (0.25..=1.25).contains(&late) };
                assert!(
                    ok,
                    "{ratio} {edge:?} {trigger_lane} lane {l}: crossing {at}, model {cross}"
                );
                let want = slopes[l] / ratio as f64;
                assert!(
                    (slope - want).abs() <= 0.1 * want.abs(),
                    "lane {l}: {slope} codes per column, model {want}"
                );
                check_line(
                    &format!("ratio {ratio}, edge {edge:?} on {trigger_lane}, lane {l}"),
                    &out[l],
                    cross,
                    slopes[l] / ratio as f64,
                );
            }
            // the points of the window, 7 for the filter and 4 spare on each side
            assert_eq!(b.reads_of(addr::RECORD_FIFO), 300usize.div_ceil(ratio) + 7 + 8);
            assert_eq!(align.skip.is_some(), edge.is_some());
        }
    }
}

/// INTERP, SINGLE: the trigger sample is the first or the second sample of its element; the
/// crossing stays at column 150.
#[test]
fn interpolated_single_window_keeps_the_edge_in_the_centre() {
    for (on, l) in [([true, false], 0u8), ([false, true], 1)] {
        let (a, win, ratio) = interp(on);
        let (n, t) = (a.depth.samples() as usize, a.derive().trig_sample as usize);
        for second in [0u8, 1] {
            // the element holds samples t and t + 1: with `second` the record begins one sample
            // earlier
            let x = edge_at(t + second as usize, n, 4);
            let record = Record::new(
                Fmt::Single,
                a.derive().regs.ring_log2(),
                98,
                [&x, &[]],
                Some((t / 2, second)),
            );
            let mut align =
                Align { edge: Some(Edge { level: 0, falling: false }), lane: l, skip: None };
            let (out, _) =
                draw_aligned(&a, false, Take::held(vec![record], HELD), &win, on, &mut align);
            check_line(
                &format!("SINGLE {on:?}, sample {second}"),
                &out[l as usize],
                150.0,
                4.0 / ratio as f64,
            );
            check("the other lane", &out[1 - l as usize], &[OLD; SPAN_COLS]);
        }
    }
}

/// CH1 + CH2 of equal scale and position 0: the Math trace is the sum of the codes.
fn sum() -> Math {
    Math::new(Op::Add, Lane { pos: 0, vdiv_uv: 100_000 }, Lane { pos: 0, vdiv_uv: 100_000 })
}

/// Take, READY and the Math read of `win` in pieces of `piece` points (0 = one call); (CH1, CH2,
/// Math).
fn draw_math(
    a: &Acq,
    take: Take,
    win: &Window,
    math: Math,
    piece: u16,
    align: &mut Align,
) -> ([[Span; SPAN_COLS]; 3], RegFile<Take>) {
    let mut b = RegFile::with(take);
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::TakeRun).unwrap();
    let mut at = Place::of(a, false);
    // the filter reads some samples before the window, and every sample of a ZIP group
    let (taken, _) = display_read(&math, win, a);
    window::write(&mut b, &taken, at);
    window::take(&mut b, &mut claim);
    let part = (0..2)
        .find_map(|_| {
            assert!(window::ready(&mut b, &claim));
            fpgamap::take::placed_part(&mut b, a, false, &taken, &mut at, &mut claim)
        })
        .expect("a placed window");
    let (mut out, mut lane2) = ([[OLD; SPAN_COLS]; 2], [OLD; SPAN_COLS]);
    let y = ChanY::default();
    let count = taken.win_len;
    // display_math: lane 0 = CH1, out[1] = CH2 (with its ChanY), the last lane = Math
    if piece == 0 {
        display_math(
            &mut b,
            &DisplayRead { win, acq: a, part, vectors: true },
            (0, count),
            math,
            MathLanes { channels: &mut out, y: [y, y], math: &mut lane2 },
            None,
            align,
        )
        .unwrap();
    } else {
        let mut resume = None;
        let mut first = 0;
        while first < count {
            let k = piece.min(count - first);
            display_math(
                &mut b,
                &DisplayRead { win, acq: a, part, vectors: true },
                (first, k),
                math,
                MathLanes { channels: &mut out, y: [y, y], math: &mut lane2 },
                Some(&mut resume),
                align,
            )
            .unwrap();
            first += k;
        }
        assert!(resume.is_none(), "the last piece finishes the lanes");
    }
    ([out[0], out[1], lane2], b)
}

/// Math CH1 + CH2 over a PASS window: one word holds the pair of codes that is added. In one call
/// and in pieces.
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
        let (out, b) = draw_math(
            &a,
            Take::held(vec![record.clone()], HELD),
            &pass(a.derive().trig_sample - 200),
            sum(),
            piece,
            &mut align,
        );
        check("CH1", &out[0], &joined(|k| Some(ch[0][first + k])));
        check("CH2", &out[1], &joined(|k| Some(ch[1][first + k])));
        check("CH1 + CH2", &out[2], &joined(|k| Some(ch[0][first + k] + ch[1][first + k])));
        assert_eq!(b.burst_pops, 300, "pieces of {piece}");
    }
}

/// Math over ZIP groups: a word of maxima, then a word of minima. The sum lies within max + max and
/// min + min.
#[test]
fn math_of_a_zip_window_spans_the_sums_of_the_extremes() {
    let a = deep(Depth::K32, [true, true]);
    let half = |step| wave(32768, step).iter().map(|v| v / 2).collect::<Vec<i8>>();
    let ch = [half(3), half(7)];
    let record = Record::new(Fmt::Dual, 0, 777, [&ch[0], &ch[1]], Some((16384, 0)));
    let win = Window::new(Mode::Zip(3), a.derive().trig_sample - 450, 600);
    let group = |l: usize, k: usize| {
        let g = &ch[l][16384 - 450 + 3 * k..][..3];
        (*g.iter().max().unwrap(), *g.iter().min().unwrap())
    };
    for piece in [0, 128] {
        let mut align = Align::default();
        let (out, _) =
            draw_math(&a, Take::held(vec![record.clone()], HELD), &win, sum(), piece, &mut align);
        let lane =
            |l: usize| std::array::from_fn(|k| Span { top: group(l, k).0, bottom: group(l, k).1 });
        check("CH1", &out[0], &lane(0));
        check("CH2", &out[1], &lane(1));
        let math = std::array::from_fn(|k| Span {
            top: group(0, k).0 + group(1, k).0,
            bottom: group(0, k).1 + group(1, k).1,
        });
        check("CH1 + CH2", &out[2], &math);
    }
}

/// Math of a record stopped 40 samples after its trigger: the three traces end at the same column,
/// PASS and ZIP, in one call and in pieces. The low-pass filter of a constant gives the constant,
/// although it reads a ZIP window sample by sample.
#[test]
fn math_ends_where_a_stopped_record_ends() {
    let a = deep(Depth::K32, [true, true]);
    let n = 16384 + 1 + 40;
    let half = |step| wave(n, step).iter().map(|v| v / 2).collect::<Vec<i8>>();
    let filter =
        Math::new(Op::Lpf1, Lane { pos: 0, vdiv_uv: 100_000 }, Lane { pos: 0, vdiv_uv: 100_000 });
    let first = 16384 - 200;
    let windows = [
        pass(a.derive().trig_sample - 200),
        Window::new(Mode::Zip(3), a.derive().trig_sample - 200, 600),
    ];
    for (ch, math) in [([half(3), half(7)], sum()), ([vec![40; n], half(7)], filter)] {
        let record = Record::new(Fmt::Dual, 0, 30000, [&ch[0], &ch[1]], Some((16384, 0)));
        let result: Vec<i8> = if math.op() == Op::Add {
            (0..n).map(|k| ch[0][k] + ch[1][k]).collect()
        } else {
            ch[0].clone()
        };
        for (win, piece) in windows.iter().flat_map(|w| [(w, 0), (w, 128)]) {
            let (out, _) = draw_math(
                &a,
                Take::held(vec![record.clone()], HELD),
                win,
                math,
                piece,
                &mut Align::default(),
            );
            let group = |x: &[i8], k: usize| {
                (first + 3 * k + 3 <= n).then(|| extremes(&x[first + 3 * k..][..3]))
            };
            let trace = |x: &[i8]| match win.mode {
                Mode::Pass => joined(|k| x.get(first + k).copied()),
                _ => std::array::from_fn(|k| group(x, k).unwrap_or(EMPTY)),
            };
            let what = |name| format!("{name}, {:?} {:?}, pieces of {piece}", math.op(), win.mode);
            check(&what("CH1"), &out[0], &trace(&ch[0]));
            check(&what("CH2"), &out[1], &trace(&ch[1]));
            // Math of a ZIP group: the sums of the extremes, not the extremes of the sums
            let zip_sum = std::array::from_fn(|k| match (group(&ch[0], k), group(&ch[1], k)) {
                (Some(p), Some(q)) => Span { top: p.top + q.top, bottom: p.bottom + q.bottom },
                _ => EMPTY,
            });
            let both = math.op() == Op::Add && win.mode != Mode::Pass;
            check(&what("Math"), &out[2], &if both { zip_sum } else { trace(&result) });
        }
    }
}

/// The window begins 100 samples before the first sample of the record, or shortly after it. The
/// filter starts at that sample, not at what an earlier record left before it in the ring: the
/// low-pass of a constant is the constant from the first drawn column on.
#[test]
fn filter_starts_at_the_first_sample_of_the_record() {
    let a = deep(Depth::K32, [true, true]);
    let ch = [vec![-40i8; 16434], wave(16434, 7)];
    let record = Record::new(Fmt::Dual, 0, 20000, [&ch[0], &ch[1]], Some((50, 0)));
    let lane = Lane { pos: 0, vdiv_uv: 100_000 };
    for cutoff in [0, 4] {
        let filter = Math::new(Op::Lpf1, lane, lane).with_cutoff(cutoff);
        // ZIP is read sample by sample for the filter: column 33 = samples 99 .. 102 of the window,
        // two of them written from 10 samples after the first one: the samples that are only
        // filtered begin before the record
        for (mode, win_len, before, empty) in
            [(Mode::Pass, 300, 150, 100), (Mode::Zip(3), 600, 150, 33), (Mode::Pass, 300, 40, 0)]
        {
            let win = Window::new(mode, a.derive().trig_sample - before, win_len);
            for piece in [0, 128, 58] {
                let (out, _) = draw_math(
                    &a,
                    Take::held(vec![record.clone()], HELD),
                    &win,
                    filter,
                    piece,
                    &mut Align::default(),
                );
                let want = std::array::from_fn(|k| {
                    if k < empty { EMPTY } else { Span { top: -40, bottom: -40 } }
                });
                check(
                    &format!("CH1, {mode:?} -{before}, cutoff {cutoff}, pieces of {piece}"),
                    &out[0],
                    &want,
                );
                check(
                    &format!("LPF, {mode:?} -{before}, cutoff {cutoff}, pieces of {piece}"),
                    &out[2],
                    &want,
                );
            }
        }
    }
}

/// Math over an INTERP window: all three traces are shifted by the crossing of the trigger lane.
#[test]
fn math_of_an_interpolated_window_is_aligned_with_its_lanes() {
    let (a, win, ratio) = interp([true, true]);
    let (n, t) = (a.depth.samples() as usize, a.derive().trig_sample as usize);
    let ch = [edge_at(t, n, 4), edge_at(t, n, 2)];
    let record =
        Record::new(Fmt::Dual, a.derive().regs.ring_log2(), 99, [&ch[0], &ch[1]], Some((t, 0)));
    let mut align = Align { edge: Some(Edge { level: 0, falling: false }), lane: 0, skip: None };
    let (out, _) = draw_math(&a, Take::held(vec![record], HELD), &win, sum(), 0, &mut align);
    for (l, slope0) in [4.0, 2.0, 6.0].into_iter().enumerate() {
        // the sum stays on the screen for 16 samples on each side of the crossing
        let cols = 150 - 50.min(12 * ratio)..=150 + 50.min(12 * ratio);
        for k in cols {
            let (got, want) = (middle(&out[l][k]), (k as f64 - 150.0) * slope0 / ratio as f64);
            assert!((got - want).abs() <= 2.0, "trace {l}: column {k}: {got} instead of {want}");
        }
        // and the whole trace on its column: the crossing within half a column of 150
        let (at, slope) = fitted_line(&out[l]);
        let want = slope0 / ratio as f64;
        assert!((at - 150.0).abs() <= 0.5, "trace {l}: crossing at column {at}");
        assert!(
            (slope - want).abs() <= 0.1 * want,
            "trace {l}: {slope} codes per column, model {want}"
        );
    }
}

/// Fast time base: 8 samples make one drawn point (3 before it, 4 after it), and the read takes 4
/// more on each side. The window lies over the first or the last sample of the record: a stopped
/// one (its missing samples hold an old record, here Record::FILL) or a whole one with the window
/// at the end of the pan range (the ring holds its other end there, or FILL). The record is
/// constant near the window, so every drawn column shows that constant and nothing else.
struct Border {
    what: &'static str,
    acq: Acq,
    win: Window,
    record: Record,
    /// The constant codes of the channels near the window, and the written samples.
    codes: [i8; 2],
    written: std::ops::Range<i32>,
}

fn borders(ch_on: [bool; 2]) -> Vec<Border> {
    let single = ch_on != [true; 2];
    let format = if single { Fmt::Single } else { Fmt::Dual };
    let dom = 1 + i32::from(single);
    let fast = |depth| {
        Tb::ALL
            .into_iter()
            .map(|tb| Acq {
                tb,
                depth,
                ch_on,
                mode: AcqMode::Sample,
                split: 0,
                seg_choice: 0,
                lp: 0,
            })
            .find(|a| matches!(Window::of(a).interp_source(), Some((_, 4..=20))))
            .expect("an INTERP window")
    };
    let deep = fast(if single { Depth::K64 } else { Depth::K32 });
    assert!(deep.derive().deep());
    let codes = [-40, 20];
    let make = |start, len: i32, trigger: Option<i32>| {
        let ch = codes.map(|v| vec![v; len as usize]);
        let start = start % Record::capacity(format, deep.derive().regs.ring_log2());
        Record::new(
            format,
            deep.derive().regs.ring_log2(),
            start,
            [&ch[0], if single { &[] } else { &ch[1] }],
            trigger.map(|t| ((t / dom) as usize, 0)),
        )
    };
    let (t, n) = (deep.derive().trig_sample, deep.depth.samples() as i32);
    let mid = Window::of(&deep);
    let span = mid.span() as i32;
    let at = |win_start| Window::new(mid.mode, win_start, mid.win_len);
    let mut out = Vec::new();
    // stopped 4 elements after the trigger element; a SINGLE record does not count its last sample
    let end = t + 5 * dom;
    let post = make(30000, end, Some(t));
    for (what, first) in [
        ("end in the window", mid.first()),
        ("window ends at the end", end - span - dom),
        ("1 sample over the end", end - span + 1 - dom),
    ] {
        out.push(Border {
            what,
            acq: deep,
            win: at(first),
            record: post.clone(),
            codes,
            written: 0..end - i32::from(single),
        });
    }
    // stopped before its trigger, 20000 samples: they are the last ones of the record
    let begin = n - 20000;
    let pre = make(30000, 20000, None);
    for (what, first) in [
        ("start in the window", begin - 4),
        ("window starts at the start", begin),
        ("window starts 2 samples after the start", begin + 2),
    ] {
        out.push(Border {
            what,
            acq: deep,
            win: at(first),
            record: pre.clone(),
            codes,
            written: begin..n,
        });
    }
    // a whole record, its two halves differ
    let whole = fast(Depth::K8);
    let n = whole.depth.samples() as i32;
    let halves = codes
        .map(|v| (0..n + dom).map(|k| if k < n / 2 { v } else { v / 2 + 50 }).collect::<Vec<i8>>());
    let record = Record::new(
        format,
        whole.derive().regs.ring_log2(),
        99,
        [&halves[0][..n as usize], if single { &[] } else { &halves[1][..n as usize] }],
        Some(((whole.derive().trig_sample / dom) as usize, 0)),
    );
    let (lo, hi) = Window::pan_range_ps(&whole);
    for (what, h_pos, codes) in
        [("whole, start", hi, codes), ("whole, end", lo, codes.map(|v| v / 2 + 50))]
    {
        out.push(Border {
            what,
            acq: whole,
            win: Window::at(&whole, h_pos),
            record: record.clone(),
            codes,
            written: 0..n,
        });
    }
    out
}

impl Border {
    /// The columns between two samples of the record, without a trigger edge (`between_samples`):
    /// the trigger sample of the centred window is at column 150, a panned one shows the same place
    /// of its window there.
    fn columns(&self) -> (usize, usize) {
        let trigger =
            self.win.first() + self.acq.derive().trig_sample - Window::of(&self.acq).first();
        between_samples(&self.win, trigger, None, &self.written)
    }
}

/// The columns between two samples of the record show `code`, all others are empty.
fn check_border(b: &Border, trace: &str, lane: &[Span; SPAN_COLS], code: i8) {
    let (from, to) = b.columns();
    for (k, s) in lane.iter().enumerate() {
        let want = if (from..to).contains(&k) { Span { top: code, bottom: code } } else { EMPTY };
        assert_eq!(
            *s, want,
            "{}, {:?}, {trace}: column {k}, {from} .. {to} are in the record {:?}",
            b.what, b.win, b.written
        );
    }
}

/// All failures of the borders in one message.
fn every_border(ch_on: [bool; 2], test: impl Fn(&Border)) {
    let mut bad = Vec::new();
    for b in borders(ch_on) {
        if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&b))) {
            bad.push(e.downcast_ref::<String>().cloned().unwrap_or_default());
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

const RISING: Option<Edge> = Some(Edge { level: 0, falling: false });

/// CH1 and CH2 of a DUAL record.
#[test]
fn interpolated_lanes_use_only_samples_of_the_record() {
    every_border([true, true], |b| {
        for l in 0..2 {
            for edge in [None, RISING] {
                let mut align = Align { edge, lane: 0, skip: None };
                let (out, _) = draw_aligned(
                    &b.acq,
                    false,
                    Take::held(vec![b.record.clone()], HELD),
                    &b.win,
                    [true, true],
                    &mut align,
                );
                check_border(b, ["CH1", "CH2"][l], &out[l], b.codes[l]);
            }
        }
    });
}

/// The one channel of a SINGLE record.
#[test]
fn interpolated_single_lane_uses_only_samples_of_the_record() {
    for (l, on) in [[true, false], [false, true]].into_iter().enumerate() {
        every_border(on, |b| {
            let (out, _) =
                draw(&b.acq, false, Take::held(vec![b.record.clone()], HELD), &b.win, on);
            check_border(b, "SINGLE", &out[l], b.codes[0]);
        });
    }
}

/// The three traces of a border.
fn math_border(b: &Border, math: Math) {
    for edge in [None, RISING] {
        let mut align = Align { edge, lane: 0, skip: None };
        let (out, _) = draw_math(
            &b.acq,
            Take::held(vec![b.record.clone()], HELD),
            &b.win,
            math,
            0,
            &mut align,
        );
        let sum = b.codes[0] + b.codes[1];
        for (l, code) in
            [b.codes[0], b.codes[1], if math.op() == Op::Add { sum } else { b.codes[0] }]
                .into_iter()
                .enumerate()
        {
            check_border(b, ["CH1", "CH2", "Math"][l], &out[l], code);
        }
    }
}

/// CH1 + CH2.
#[test]
fn interpolated_math_uses_only_samples_of_the_record() {
    every_border([true, true], |b| math_border(b, sum()));
}

/// The low-pass filter over an INTERP window starts at the first sample of the record.
#[test]
fn interpolated_filter_uses_only_samples_of_the_record() {
    let lane = Lane { pos: 0, vdiv_uv: 100_000 };
    for cutoff in [0, 4] {
        every_border([true, true], |b| {
            math_border(b, Math::new(Op::Lpf1, lane, lane).with_cutoff(cutoff));
        });
    }
}

/// The screen read-out (SCPI) of a border: 600 points, two per column, those without a sample of
/// the record left out.
#[test]
fn screen_readout_uses_only_samples_of_the_record() {
    for on in [[true, true], [true, false], [false, true]] {
        every_border(on, |b| {
            for ch in 0..2 {
                let (mut bus, at, part) =
                    taken(&b.acq, false, Take::held(vec![b.record.clone()], HELD), &b.win);
                let (skip, tail) = match part {
                    Partial::Cut { samples, .. } => {
                        b.win.screen_cut(samples, scope_core::window::SCREEN_POINTS)
                    }
                    _ => (0, 0),
                };
                let mut got = Vec::new();
                window::screen_points_cut(
                    &mut bus,
                    scope_core::channel::ChannelId::BOTH[ch],
                    at.single(),
                    &b.win,
                    part.samples(&b.acq),
                    window::ScreenCut { points: scope_core::window::SCREEN_POINTS, skip, tail },
                    |c| got.push(c),
                );
                let code = if at.single() { b.codes[0] } else { b.codes[ch] };
                assert_eq!(got.len(), scope_core::window::SCREEN_POINTS - skip - tail);
                // two points per column; a whole record always gives its 600 points
                if matches!(part, Partial::Cut { .. }) {
                    let (from, to) = b.columns();
                    assert_eq!(
                        (skip, scope_core::window::SCREEN_POINTS - tail),
                        (2 * from, 2 * to),
                        "{on:?}, {}",
                        b.what
                    );
                }
                let bad: Vec<_> = got
                    .iter()
                    .enumerate()
                    .filter(|&(_, c)| *c != code)
                    .map(|(k, c)| (skip + k, *c))
                    .collect();
                assert!(
                    bad.is_empty(),
                    "{on:?}, CH{}, {}: {} points not {code}: {:?} ..",
                    ch + 1,
                    b.what,
                    bad.len(),
                    &bad[..bad.len().min(4)]
                );
            }
        });
    }
}

/// The columns of a lane that show anything, as (first, one after the last); no gap between them.
fn drawn(what: &str, lane: &[Span; SPAN_COLS]) -> (usize, usize) {
    let from = lane.iter().position(|s| *s != EMPTY).unwrap_or(0);
    let to = lane.iter().rposition(|s| *s != EMPTY).map_or(0, |k| k + 1);
    assert!(lane[from..to].iter().all(|s| *s != EMPTY), "{what}: a gap in {from} .. {to}");
    (from, to)
}

/// The columns whose point lies between two samples of the record [lo, hi), or on one: column k
/// lies (k + skip) / ratio samples after the first sample drawn without a skip, 4 before the window
/// (the spare samples). Without an edge the trigger sample, which the window counts from, is at
/// column 150.
fn between_samples(
    win: &Window,
    trigger: i32,
    skip: Option<u16>,
    record: &std::ops::Range<i32>,
) -> (usize, usize) {
    let ratio = i32::from(win.interp_source().unwrap().1);
    let trigger_out = (trigger - (win.first() - 4)) * ratio;
    let first = match skip {
        Some(s) => i32::from(s),
        None => trigger_out - 150,
    };
    let inside = |k: &usize| {
        let out = *k as i32 + first - 4 * ratio + win.first() * ratio;
        out >= record.start * ratio && out <= (record.end - 1) * ratio
    };
    let all: Vec<usize> = (0..SPAN_COLS).filter(inside).collect();
    all.first().map_or((0, 0), |&f| (f, all[all.len() - 1] + 1))
}

/// The trigger alignment gives a skip exactly when an edge was asked for.
fn skip_iff_edge(what: &str, align: &Align, edge: bool) {
    assert_eq!(align.skip.is_some(), edge, "{what}: skip {:?}", align.skip);
}

/// Which columns are empty at the border of a record, with the shift of the trigger alignment: the
/// edge crosses the level up to 1.5 samples before its trigger sample or 1 after it, the record
/// ends `after` samples after the trigger. Lanes in both styles and Math.
#[test]
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn columns_between_samples_of_the_record_are_drawn_and_no_others() {
    let mut bad = Vec::new();
    let mut shifts = std::collections::BTreeSet::new();
    let deep = Tb::ALL
        .into_iter()
        .map(|tb| Acq {
            tb,
            depth: Depth::K32,
            ch_on: [true; 2],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        })
        .filter(|a| matches!(Window::of(a).interp_source(), Some((_, 2..))));
    for a in deep {
        assert!(a.derive().deep());
        let (t, win) = (a.derive().trig_sample, Window::of(&a));
        let ratio = win.interp_source().unwrap().1;
        for half_samples in [-3, -1, 0, 1, 2] {
            for after in [2, 3, 5] {
                // 20 codes per sample, code 0 at half_samples / 2 from the trigger sample; the lane
                // runs on to the end
                let code = |k: i32| ((k - t) * 20 - half_samples * 10).clamp(-100, 100) as i8;
                let ch: Vec<i8> = (0..t + after).map(code).collect();
                let record = Record::new(
                    Fmt::Dual,
                    a.derive().regs.ring_log2(),
                    30000,
                    [&ch, &ch],
                    Some((t as usize, 0)),
                );
                for edge in [None, RISING] {
                    for (style, vectors) in [("vectors", true), ("join", false)] {
                        let what = format!(
                            "ratio {ratio}, crossing {half_samples}/2, end {after}, edge {}, {style}",
                            edge.is_some()
                        );
                        let mut align = Align { edge, lane: 0, skip: None };
                        let (out, _) = draw_style(
                            &a,
                            false,
                            Take::held(vec![record.clone()], HELD),
                            &win,
                            [true; 2],
                            vectors,
                            &mut align,
                        );
                        skip_iff_edge(&what, &align, edge.is_some());
                        let want = between_samples(&win, t, align.skip, &(0..t + after));
                        if let Some(s) = align.skip {
                            shifts.insert(i32::from(s) - 4 * i32::from(ratio));
                        }
                        for l in 0..2 {
                            let got = drawn(&what, &out[l]);
                            if got != want {
                                bad.push(format!(
                                    "{what}, lane {l}: columns {got:?} instead of {want:?}"
                                ));
                            }
                        }
                    }
                    let what = format!(
                        "ratio {ratio}, crossing {half_samples}/2, end {after}, edge {}, math",
                        edge.is_some()
                    );
                    let mut align = Align { edge, lane: 0, skip: None };
                    let (out, _) = draw_math(
                        &a,
                        Take::held(vec![record.clone()], HELD),
                        &win,
                        sum(),
                        0,
                        &mut align,
                    );
                    skip_iff_edge(&what, &align, edge.is_some());
                    let want = between_samples(&win, t, align.skip, &(0..t + after));
                    for (l, lane) in out.iter().enumerate() {
                        let got = drawn(&what, lane);
                        if got != want {
                            bad.push(format!(
                                "{what}, lane {l}: columns {got:?} instead of {want:?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(shifts.len() > 10, "{shifts:?}");
    assert!(bad.is_empty(), "{} faults\n{}", bad.len(), bad.join("\n"));
}

/// The next eighth of a sample moves the crossing by ratio / 8 columns (to the rounding and a
/// column of the skip): the place of the case before (`prev`, None after a case not placed) and
/// the one now.
fn place_moves_by_an_eighth(prev: &mut Option<i32>, place: i32, ratio: u16, what: &str) {
    if let Some(before) = prev.replace(place) {
        let step = (place - before).rem_euclid(i32::from(ratio));
        // not 0: at ratio 10 and 20 the tolerance alone (1, 2) lets a place that stands still pass
        let moved = step != 0 && (step - i32::from(ratio) / 8).abs() <= i32::from(ratio) / 16 + 1;
        assert!(moved, "{what}: the place moved by {step} columns for one eighth of a sample");
    }
}

/// The phase the display places the ETS source `x` with, a rising edge at level 0.
fn ets_border_phase(x: &[i8], (a, win): (&Acq, &Window), ratio: u16) -> scope_core::hold::EtsPhase {
    let edge = Edge { level: 0, falling: false };
    let take = scope_core::trig_align::Take { x, win, acq: a, ratio, edge, vectors: true };
    scope_core::trig_align::with_place(scope_core::trig_align::phase_of(&take), &take, 1024)
}

/// One ETS feed of `ets_bins_at_the_border`: the display read of the record in `b` with an ETS
/// hold, then its report.
fn ets_border_feed(
    b: &mut RegFile<Take>,
    at: Place,
    part: Partial,
    (a, win): (&Acq, &Window),
    run: scope_core::hold::EtsRun,
) -> scope_core::hold::EtsReport {
    let mut hold = scope_core::hold::Hold::new();
    hold.set_ets(true);
    let mut out = [[OLD; SPAN_COLS]; 2];
    let mut align = Align { edge: RISING, lane: 0, skip: None };
    display_lanes(
        b,
        &DisplayRead { win, acq: a, part, vectors: true },
        at.single(),
        scope_core::window::take_pops(win),
        ChannelLanes { on: [true; 2], out: &mut out, y: [ChanY::default(); 2] },
        &mut align,
        Some((&mut hold, run)),
    );
    hold.ets_report()
}

/// The bins a sample of the record lands in (hold_ets.rs: sample s of the source, `first` its
/// window start, at column (s - 3) * ratio - place, bin = column / width): `samples` is the range
/// of the record, `first` the source start.
fn ets_border_bins(
    src_len: u16,
    ratio: u16,
    place: u16,
    (first, samples): (i32, std::ops::Range<i32>),
    width: usize,
) -> std::collections::BTreeSet<usize> {
    let mut want = std::collections::BTreeSet::new();
    for s in 0..i32::from(src_len) {
        let c = (s - 3) * i32::from(ratio) - i32::from(place);
        if (0..SPAN_COLS as i32).contains(&c) && samples.contains(&(first + s)) {
            want.insert(c as usize / width);
        }
    }
    want
}

/// ETS with the window over a border of the record: the bins take samples of the record only (a
/// sample of the source outside the record is a held copy of the first / last one,
/// `window::pop_source`, and must not fill a bin), so the filled bins are exactly those a sample of
/// the record lands in (hold_ets.rs: sample s of the source at column (s - 3) * ratio - place, bin
/// = column / width), and a record that covers a part of the screen never locks. Records that end
/// `after` samples after the trigger and / or begin `before` samples before it, many phases of the
/// edge.
fn ets_bins_at_the_border(cases_of_record: &[(i32, i32)]) {
    use scope_core::hold::{EtsRun, EtsState};
    let setup = &scope_core::setup::Setup::default();
    let run = EtsRun { setup, stopped: false, eligible: true, gain: [1024; 2] };
    let (mut bad, mut cases, mut partial_bins) = (Vec::new(), 0, 0);
    let deep = Tb::ALL.into_iter()
        .map(|tb| Acq { tb, depth: Depth::K32, ch_on: [true; 2], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
        .filter(|a| a.derive().deep())
        .filter(|a| {
            let win = Window::of(a);
            matches!(win.interp_source(), Some((src, r)) if r >= scope_core::hold::ETS_MIN_RATIO && src.win_len as usize <= scope_core::trig_align::SRC_MAX)
                && u32::from(win.win_len) == scope_core::window::COLS
        });
    for a in deep {
        let (t, win) = (a.derive().trig_sample, Window::of(&a));
        let (src, ratio) = win.interp_source().unwrap();
        let width = if ratio > scope_core::hold::ETS_WIDE_RATIO { 2 } else { 1 };
        // (samples before the trigger, after it)
        for &(before, after) in cases_of_record {
            // the place of the last case, if it was placed
            let mut prev: Option<i32> = None;
            for eighth in -12..=8i32 {
                // 20 codes per sample, the level crossing `eighth` / 8 samples after the trigger
                // sample
                let code = |k: i32| {
                    (((k - t) * 20) as f32 - eighth as f32 * 2.5).round().clamp(-100.0, 100.0) as i8
                };
                let ch: Vec<i8> = (t - before..t + after).map(code).collect();
                let record = Record::new(
                    Fmt::Dual,
                    a.derive().regs.ring_log2(),
                    30000,
                    [&ch, &ch],
                    Some((before as usize, 0)),
                );
                let what = format!(
                    "ratio {ratio}, record {before} before / {after} after the trigger, crossing {eighth}/8"
                );
                let (mut b, at, part) = taken(&a, false, Take::held(vec![record], HELD), &win);
                let scope_core::window::Samples { lo, hi } = part.samples(&a);
                assert_eq!(
                    (lo as i32, hi as i32),
                    (t - before, t + after),
                    "{what}: the samples of the record"
                );
                // the source as the record gives it, then the phase the display places it with
                let first = scope_core::window::take_window(&win).first();
                let x: Vec<i8> = (0..i32::from(src.win_len))
                    .map(|k| code((first + k).clamp(t - before, t + after - 1)))
                    .collect();
                let phase = ets_border_phase(&x, (&a, &win), ratio);
                let report = ets_border_feed(&mut b, at, part, (&a, &win), run);
                if !phase.ok {
                    assert_eq!(report.fed, 0, "{what}: not fed");
                    prev = None;
                    continue;
                }
                place_moves_by_an_eighth(&mut prev, i32::from(phase.place), ratio, &what);
                cases += 1;
                assert_eq!(report.fed, 1, "{what}: fed once");
                let want = ets_border_bins(
                    src.win_len,
                    ratio,
                    phase.place,
                    (first, lo as i32..hi as i32),
                    width,
                );
                partial_bins += u32::from(want.len() < SPAN_COLS / width);
                if report.filled as usize != want.len() {
                    bad.push(format!(
                        "{what}: {} bins filled instead of {} (place {})",
                        report.filled,
                        want.len(),
                        phase.place
                    ));
                }
                assert_ne!(report.state, EtsState::Lock, "{what}: one record");
            }
        }
    }
    assert!(
        cases > 100 && partial_bins > 100,
        "{cases} cases, {partial_bins} with a part of the bins"
    );
    assert!(
        bad.is_empty(),
        "{} faults\n{}",
        bad.len(),
        bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The record ends a few samples after the trigger (a SINGLE / deep record stopped early):
/// `ets_bins_at_the_border`.
#[test]
fn ets_bins_at_the_end_of_the_record_take_samples_of_the_record_only() {
    ets_bins_at_the_border(&[(1000, 2), (1000, 5), (1000, 12), (1000, 40)]);
}

/// The record begins a few samples before the trigger, or both borders: the first pops are held
/// copies of its first sample; `ets_read` gets the start index (`window::record_pops`) and
/// `ets_feed` skips those pops (the column keeps the index of the whole take). A deep record has
/// all its pre-trigger samples before the trigger fires: no display reaches this.
#[test]
fn ets_bins_at_the_start_of_the_record_take_samples_of_the_record_only() {
    ets_bins_at_the_border(&[(1, 1000), (4, 1000), (10, 1000), (3, 3), (6, 9)]);
}
