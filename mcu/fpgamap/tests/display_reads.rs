//! The display read of the shown lanes (spans::display_lanes) on the model of the read-out (fpga_model::Take). The
//! expected columns are worked out from docs/47 section 7.3: a FIFO word holds one sample of each channel, in SINGLE two
//! samples of the one channel, with zip the (max, min) pair of a group; the window counts from the trigger sample.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::acq::{Acq, AcqMode, Depth, TIMEBASES};
use fpgamap::readout::{Holder, ReadOut};
use fpgamap::regs::{self, addr, Bus};
use fpgamap::spans::{display_lanes, Span, EMPTY, SPAN_COLS};
use fpgamap::trig_align::Align;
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

/// Take, READY, the written part (placed again from the end without a trigger), one read of the lanes `on`.
fn draw(acq: &Acq, roll: bool, take: Take, win: &Window, on: [bool; 2]) -> (Lanes, RegFile<Take>) {
    let mut b = RegFile::with(take);
    b.set(regs::ROLL, roll as u16);
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::Shadow).unwrap();
    let mut at = Place::of(acq, roll);
    window::write(&mut b, win, at);
    window::take(&mut b, &mut claim);
    let part = (0..3)
        .find_map(|_| {
            assert!(window::ready(&mut b));
            fpgamap::take::placed_part(&mut b, acq, roll, win, &mut at)
        })
        .expect("a placed window");
    let mut out = [[OLD; SPAN_COLS]; 2];
    let mut align = Align { edge: None, lane: 0, skip: None };
    display_lanes(&mut b, at.single, on, &mut out, [ChanY::default(); 2], true, win, acq, part, window::take_pops(win), &mut align, None);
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
    let done = regs::status::STOPPED | regs::status::DONE_ANY;
    for on in [[true, true], [true, false], [false, true]] {
        // the window begins 200 samples before the trigger, sample 16384 of the record
        let (out, b) = draw(&a, false, Take::held(vec![record.clone()], done), &pass(a.trig_sample() - 200), on);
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
    let done = regs::status::STOPPED | regs::status::DONE_ANY;
    for (on, l) in [([true, false], 0), ([false, true], 1)] {
        let a = deep(Depth::K64, on);
        for lane in [0u8, 1] {
            let record = Record::new(Fmt::Single, 0, 777, [&x, &[]], Some((16384, lane)));
            let trigger = 32768 + lane as usize;
            let (out, b) = draw(&a, false, Take::held(vec![record.clone()], done), &pass(a.trig_sample() - 101), on);
            check("SINGLE", &out[l], &joined(|k| Some(x[trigger - 101 + k])));
            check("the other lane", &out[1 - l], &[OLD; SPAN_COLS]);
            assert_eq!(b.reads_of(addr::RECORD_FIFO), 150);

            let odd = Window { win_len: 301, ..pass(a.trig_sample() - 101) };
            let (_, mut b) = draw(&a, false, Take::held(vec![record], done), &odd, on);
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
    let done = regs::status::STOPPED | regs::status::DONE_ANY;
    let a = deep(Depth::K32, [true, true]);
    let ch = [wave(32768, 3), wave(32768, 7)];
    let record = Record::new(Fmt::Dual, 0, 5, [&ch[0], &ch[1]], Some((16384, 0)));
    let (out, b) = draw(&a, false, Take::held(vec![record], done), &zip(&a), [true, true]);
    for l in 0..2 {
        check("DUAL zip", &out[l], &groups(&ch[l][16384 - 450..]));
    }
    assert_eq!(b.reads_of(addr::RECORD_FIFO), 600);

    let a = deep(Depth::K64, [false, true]);
    let x = wave(65536, 5);
    let record = Record::new(Fmt::Single, 0, 5, [&x, &[]], Some((16384, 1)));
    let (out, b) = draw(&a, false, Take::held(vec![record], done), &zip(&a), [false, true]);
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
    let done = regs::status::STOPPED | regs::status::DONE_ANY;
    let (out, _) = draw(&a, false, Take::held(vec![record], done), &pass(a.trig_sample() - 150), [true, true]);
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
    let done = regs::status::STOPPED | regs::status::DONE_ANY;
    for first in [16234usize, 12668] {
        let (out, b) = draw(&a, false, Take::held(vec![record.clone()], done), &pass(first as i32), [true, true]);
        for l in 0..2 {
            check(&format!("from {first}, lane {l}"), &out[l], &joined(|k| (first + k).checked_sub(12768).map(|s| ch[l][s])));
        }
        assert_eq!((b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_REWINDOW), b.reads_of(addr::RECORD_FIFO)), (1, 1, 300));
    }
}
