//! What a `Key` reads: the window with its pre-roll, or for the event list the written part of the
//! whole record; and which keys are the same job.
use super::key::LIVE_PREROLL;
use super::*;
use crate::acq::Depth;
use crate::decode::menu::{BAUDS, DEFAULT, DecodeItem};
use crate::take::{Config, Lane, Plan};
use crate::timebase::Tb;

const RATE: u32 = 1_000_000;

fn window_keys() -> Vec<Key> {
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let mut out = Vec::new();
    for mode in [Mode::Pass, Mode::Zip(2), Mode::Zip(32), Mode::Interp(5)] {
        for win_start in [0, 1, 999, 20_000, 65_535] {
            for win_len in [0, 300, 4096] {
                out.push(Key::new(5, on, Window::new(mode, win_start, win_len), RATE));
            }
        }
    }
    out
}

/// Ends of a written part at and around the record's ends, past them and inside.
fn parts(n: u32) -> Vec<(u32, u32)> {
    let at = [0, 1, 2, 20, 3000, n / 2, n - 2, n - 1, n, n + 1, u32::MAX];
    at.into_iter().flat_map(|lo| at.into_iter().map(move |hi| (lo, hi))).collect()
}

/// (first, length) the event list reads of the part `written` of `n` samples. The unwritten tail is
/// held in 16 bits, so a 64K record without a written sample at 0 reads one.
fn list_read(n: u32, written: (u32, u32)) -> (u32, u32) {
    let hi = written.1.min(n);
    let lo = written.0.min(hi);
    (lo, if n - hi == 65_536 { 1 } else { hi - lo })
}

#[test]
fn a_window_key_reads_the_window_and_its_preroll() {
    for held in window_keys() {
        let Reads::Window(win) = held.reads else { panic!("a window key") };
        for live in [false, true] {
            let k = held.with_live(live);
            let start = win.first() as u32;
            let pre = start.min(if live { LIVE_PREROLL } else { 65_535 });
            let span = win.span();
            let len = if span == 0 { 0 } else { pre + span };
            let want = DecodeTake { first: start - pre, len, lane: Lane::channel(false), live };
            assert_eq!(k.take(), want, "{k:?}");
            assert_eq!((k.origin(), k.preroll()), (start, pre), "{k:?}");
            assert_eq!(k.starts_inside(0), start > pre, "{k:?}");
        }
    }
}

#[test]
fn a_list_key_reads_the_written_part() {
    for from in window_keys().into_iter().step_by(7) {
        for depth in Depth::ALL {
            let n = depth.samples();
            for written in parts(n) {
                let k = from.listing_part(depth, written);
                let (first, len) = list_read(n, written);
                assert_eq!(k.len(), len, "{depth:?} {written:?}");
                assert_eq!((k.preroll(), k.starts_inside(0), k.live()), (0, false, false));
                // an empty part is not read
                if len > 0 {
                    let lane = Lane::channel(false);
                    assert_eq!(k.take(), DecodeTake { first, len, lane, live: false });
                    assert_eq!(k.origin(), first, "{depth:?} {written:?}");
                }
            }
            assert_eq!(from.listing(depth), from.listing_part(depth, (0, n)));
        }
        let live = from.with_live(true);
        assert_eq!(live.listing_part(Depth::K8, (5, 90)), live, "RUN: the window's decode");
    }
}

/// The job restarts when the read changes, and only then: the window a list key was made from does
/// not matter.
#[test]
fn list_keys_are_equal_for_the_same_read() {
    let from = window_keys();
    let all: Vec<_> = Depth::ALL
        .into_iter()
        .flat_map(|d| parts(d.samples()).into_iter().map(move |w| (d, w)))
        .filter(|&(d, w)| list_read(d.samples(), w).1 > 0)
        .collect();
    for &(d, w) in &all {
        let k = from[0].listing_part(d, w);
        assert_eq!(k, from[from.len() - 1].listing_part(d, w));
        assert!(!from.contains(&k), "a list key is no window key");
        for &(e, v) in &all {
            let same = (d, list_read(d.samples(), w)) == (e, list_read(e.samples(), v));
            assert_eq!(k == from[0].listing_part(e, v), same, "{d:?} {w:?} / {e:?} {v:?}");
        }
    }
}

/// A roll record that just started: no read, and the job says so (done, no page). A 64K record
/// without a written sample (the unwritten tail of 65536 does not fit its 16 bits) reads one
/// sample, which lists nothing: the job ends done, without entries or page.
#[test]
fn a_list_of_an_empty_part_ends_without_a_read() {
    for depth in Depth::ALL {
        let n = depth.samples();
        for at in [0, 1, n / 2, n - 1, n] {
            let k = window_keys()[4].listing_part(depth, (at, at));
            let mut j = DecodeJob::new();
            let take = j.run_take(Some(k), 0, false);
            if (depth, at) == (Depth::K64, 0) {
                let take = take.expect("the one-sample read");
                assert_eq!((take.first, take.len), (0, 1));
                j.run_begin(take, 0);
                j.feed(&[0]);
                j.run_end(0, 0);
                assert_eq!(j.run_take(Some(k), 0, false), None, "one read only");
                assert_eq!((j.entries().0.len(), j.page().is_none()), (0, true));
                assert_eq!((j.phase(), j.page(), j.stats().span), (Phase::Done, None, 1));
                continue;
            }
            assert_eq!(take, None, "{depth:?} at {at}");
            assert_eq!((j.phase(), j.page(), j.stats().span), (Phase::Done, None, 0));
        }
    }
}

/// The setup of a run at 50 us/div with `depth`, CH1 on, decode input CH1.
fn running(depth: Depth) -> Setup {
    let mut s = Setup { tb: Tb::Us50, depth, ..Setup::default() };
    s.ch[0].on = true;
    s
}

/// The record samples [first, end) the take plan reads for the live key `k`.
fn planned(k: Key, s: &Setup) -> (u32, u32) {
    let config = Config {
        display: setup::display_window(s, &RecordView::RUNNING),
        depth: s.depth.samples(),
        ch_on: [true, false],
        measure: false,
        measure_math: false,
        fft: None,
        defer_compute: false,
        arena_busy: false,
        decode: Some(k.take()),
        meas_age: None,
    };
    let plan = Plan::new(config).expect("a plan");
    let first = k.first() + plan.decode_skip();
    (first, first + plan.decode_len())
}

/// While the scope runs, the frames at the trigger are listed under their place in the trace, also
/// at the lengths whose window is longer than a read: a user sees an empty bus row otherwise.
#[test]
fn a_running_record_lists_the_frames_at_the_trigger() {
    // a frame is shorter than `TRIGGER_LEAD` at every rate below
    let baud = BAUDS.iter().position(|&b| b == 460_800).expect("a rate of the menu");
    let on = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), baud as _);
    for (depth, read) in [
        (Depth::K8, (0, 7750)),
        (Depth::S16K, (3750, 11_942)),
        (Depth::K32, (13_312, 21_504)),
        (Depth::K64, (29_696, 37_888)),
    ] {
        let s = running(depth);
        let k = want(on, false, Some(&s), &RecordView::RUNNING, |_| false).expect("a live key");
        assert_eq!(planned(k, &s), read, "{depth:?}");
        // one byte ends before the trigger sample, the next starts at it
        let (trigger, bit) = (depth.samples() / 2, k.sample_rate() / 460_800);
        let sent = [(trigger - 12 * bit, b'A'), (trigger, b'B')];
        let level = |i: u32| {
            sent.iter().all(|&(at, byte)| match i.checked_sub(at).map(|n| n / bit) {
                Some(0) => false,
                Some(n @ 1..=8) => byte >> (n - 1) & 1 == 1,
                _ => true,
            })
        };
        let rec: Vec<u16> = (0..depth.samples())
            .map(|i| i16::from(if level(i) { 50i8 } else { -50 }) as u16)
            .collect();
        let mut j = DecodeJob::new();
        for ms in [0, LIVE_PERIOD_MS] {
            let take = j.run_take(Some(k), ms, false).expect("a live read");
            j.run_begin(take, 0);
            j.feed(&rec[read.0 as usize..read.1 as usize]);
            j.run_end(ms, 0);
        }
        let got: Vec<_> = j.entries().0.iter().map(|e| (e.start, e.byte())).collect();
        assert_eq!(got, sent.map(|(at, byte)| (at - k.origin(), byte)), "{depth:?}");
    }
}

/// A read around the trigger stays inside the window; without the trigger in the window it lies at
/// the window's start, and a held key reads the whole window.
#[test]
fn the_read_around_the_trigger_stays_in_the_window() {
    let s = running(Depth::K32);
    let window = Window::new(Mode::Pass, 1384, 30_000);
    let held = Key::new(5, DecodeItem::Decode.put(DEFAULT, 1), window, RATE);
    let live = held.with_live(true);
    let from_start = (360, 8552);
    for (trigger, read) in [
        (-1, from_start),
        (1383, from_start),
        (1384, from_start),
        (1384 + 2048, from_start),
        (1384 + 2049, (361, 8553)),
        (31_383, (23_192, 31_384)),
        (31_384, from_start),
    ] {
        assert_eq!(planned(live.around(trigger), &s), read, "trigger {trigger}");
        assert_eq!(held.around(trigger), held);
    }
}
