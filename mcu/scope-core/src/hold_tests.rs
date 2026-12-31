//! Host tests of the display hold.

use super::*;
use crate::measure::Kind;
use crate::user::{Setting, UserSettings};

extern crate std;
use std::vec::Vec;

/// The mask counts (tested, failed).
fn counts(h: &Hold) -> (u32, u32) {
    let MaskCounts { tested, failed } = h.mask_counts();
    (tested, failed)
}

/// Deterministic noise (LCG), uniform in -r..=r.
struct Noise(u32);

impl Noise {
    fn next(&mut self, r: i32) -> i32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((self.0 >> 8) % (2 * r as u32 + 1)) as i32 - r
    }
}

fn frame_of(f: impl Fn(usize, usize) -> Span) -> Frame {
    let mut fr = [[EMPTY; SPAN_COLS]; 2];
    for (lane, l) in fr.iter_mut().enumerate() {
        for (c, s) in l.iter_mut().enumerate() {
            *s = f(lane, c);
        }
    }
    fr
}

fn row(y: i32) -> Span {
    Span { top: y as i8, bottom: y as i8 }
}

/// One setup per number (its trigger level).
fn setup_of(level: i32) -> &'static Setup {
    std::boxed::Box::leak(std::boxed::Box::new(Setup { trig_level_px: level, ..Setup::default() }))
}

/// A running record of generation 1 at `ms`.
fn running(ms: u32) -> Feed<'static> {
    Feed {
        setup: setup_of(7),
        gen: 1,
        stopped: false,
        shot_hold: false,
        single: false,
        stepped: false,
        ms,
        lane1: LaneOwner::Ch2,
        fft: None,
    }
}

fn hold(mode: HoldMode) -> std::boxed::Box<Hold> {
    let mut h = std::boxed::Box::new(Hold::new());
    h.set_mode(mode);
    h
}

/// The hold state lies in the buffers of the take run for the whole session: 2400 B of column words
/// and at most 176 B beside them (tags, the kept setup, the ETS state).
#[test]
fn hold_state_is_at_most_2576_bytes() {
    let n = core::mem::size_of::<Hold>();
    assert!(n <= 2400 + 176, "size_of Hold = {n} B");
}

/// Average tracks the f64 recursion avg += (x - avg) / 16 (per column, top and bottom). The i16
/// state in 1/64 row rounds each step (<= 1/128 row), so its distance to the exact recursion stays
/// <= 8/64 row in the worst case (a constant input inside the rounding dead band: e' = 15/16 e + r,
/// |r| <= 1/2 unit); over a noisy input the mean distance is within 1/64 row.
#[test]
fn average_tracks_f64_recursion() {
    let mut h = hold(HoldMode::Average);
    let mut noise = Noise(1);
    let mut exact = [0f64; SPAN_COLS];
    let (mut worst, mut sum, mut n) = (0f64, 0f64, 0u32);
    for rec in 0..400 {
        // records 0..100: a constant step (dead band case), then +-20 rows of noise about row 10
        let xs: Vec<i32> = (0..SPAN_COLS)
            .map(|c| if rec < 100 { (c % 7) as i32 } else { 10 + noise.next(20) })
            .collect();
        let mut fr = frame_of(|lane, c| if lane == 0 { row(xs[c]) } else { EMPTY });
        if rec == 0 {
            // the first record starts the average at its rows: start the exact recursion there too
            for c in 0..SPAN_COLS {
                exact[c] = f64::from(xs[c]);
            }
        } else {
            for c in 0..SPAN_COLS {
                exact[c] += (f64::from(xs[c]) - exact[c]) / 16.0;
            }
        }
        h.apply(&mut fr, running(rec * 10));
        for c in 0..SPAN_COLS {
            let (top, bottom) = avg_word(h.lane0[c]);
            assert!(top >= bottom);
            let e = (f64::from(top) / 64.0 - exact[c]).abs();
            worst = worst.max(e);
            if rec >= 100 {
                sum += e;
                n += 1;
            }
            // the shown row is the rounded state
            assert_eq!(fr[0][c].top, avg_row(top));
        }
    }
    let mean = sum / f64::from(n);
    assert!(worst <= 8.0 / 64.0, "worst {worst:.4} row");
    assert!(mean <= 1.0 / 64.0, "mean over noise {mean:.4} row");
}

/// Average, an FFT trace on lane 1 whose spectrum comes after the Done of its record: lane 1 takes
/// one step per spectrum, as lane 0 per record; a run that shows the trace again adds no step.
#[test]
fn average_takes_one_step_per_spectrum() {
    let mut h = hold(HoldMode::Average);
    let fft = |ms| Feed { lane1: LaneOwner::Fft, fft: Some(9), ..running(ms) };
    let done = |h: &mut Hold, l0: i32, l1: i32, ms| {
        h.apply(&mut frame_of(|lane, _| row([l0, l1][lane])), fft(ms));
    };
    h.new_spectrum();
    done(&mut h, -60, -60, 0);
    for k in 1..=40u32 {
        let y = if k % 3 == 0 { -40 } else { 60 };
        // this run shows the last trace, then its own spectrum is computed and drawn
        let last = if k == 1 {
            -60
        } else if (k - 1) % 3 == 0 {
            -40
        } else {
            60
        };
        done(&mut h, y, last, k);
        h.new_spectrum();
        h.redraw_lane1(&mut [row(y); SPAN_COLS], 9);
        assert_eq!(h.lane1[5], h.lane0[5], "spectrum {k}: {:?}", h.column(1, 5));
    }
    let (kept, lane0) = (h.lane1[5], h.lane0[5]);
    done(&mut h, 99, 99, 41);
    assert_eq!(h.lane1[5], kept, "no spectrum: no step");
    assert_ne!(h.lane0[5], lane0, "lane 0 has a new record");
    h.new_spectrum();
    done(&mut h, 99, 99, 42);
    assert_ne!(h.lane1[5], kept, "the spectrum of a run that was active at its publish");
}

/// Noise at the bottom of the range: a spectrum column in the range in every second spectrum. Its
/// held level is in the range, so the column does not blink; when the signal is gone, Average lets
/// it sink out of the picture and Envelope keeps it.
#[test]
fn a_held_spectrum_column_stays_while_its_level_is_in_the_range() {
    for mode in [HoldMode::Average, HoldMode::Envelope] {
        let mut h = hold(mode);
        let mut shown = |n: u32, drawn: Span| {
            h.new_spectrum();
            let mut fr = frame_of(|lane, _| if lane == 1 { drawn } else { row(0) });
            h.apply(&mut fr, Feed { lane1: LaneOwner::Fft, fft: Some(9), ..running(n) });
            fr[1][5]
        };
        for n in 0..100 {
            let s = shown(n, if n % 2 == 0 { Span { top: -60, bottom: -100 } } else { EMPTY });
            assert!(!s.is_empty() && i32::from(s.bottom) == Y_BOTTOM, "{mode:?} {n}: {s:?}");
        }
        let last = (100..300).map(|n| shown(n, EMPTY)).last();
        assert_eq!(last == Some(EMPTY), mode == HoldMode::Average, "{mode:?}: {last:?}");
    }
}

/// Noise of +-3 rows (= codes at 1 V/div) from record to record on a 1-sample-per-column trace: the
/// band the column covers over 16 successive shown records falls >= 3x after 64 records of Average.
#[test]
fn average_noise_band_falls() {
    let band = |mode: HoldMode| -> f64 {
        let mut h = hold(mode);
        let mut noise = Noise(5);
        let (mut hi, mut lo) = ([i8::MIN; SPAN_COLS], [i8::MAX; SPAN_COLS]);
        let mut total = 0f64;
        for rec in 0..64 + 64u32 {
            let mut fr = frame_of(|_, _| EMPTY);
            for s in fr[0].iter_mut() {
                *s = row(noise.next(3));
            }
            h.apply(&mut fr, running(rec * 10));
            if rec < 64 {
                continue;
            }
            for c in 0..SPAN_COLS {
                hi[c] = hi[c].max(fr[0][c].top);
                lo[c] = lo[c].min(fr[0][c].bottom);
            }
            if (rec - 64) % 16 == 15 {
                total += (0..SPAN_COLS)
                    .map(|c| f64::from(i32::from(hi[c]) - i32::from(lo[c]) + 1))
                    .sum::<f64>()
                    / SPAN_COLS as f64;
                (hi, lo) = ([i8::MIN; SPAN_COLS], [i8::MAX; SPAN_COLS]);
            }
        }
        total / 4.0
    };
    let (normal, average) = (band(HoldMode::Normal), band(HoldMode::Average));
    assert!(normal >= 3.0 * average, "band: Normal {normal:.2} rows, Average {average:.2} rows");
}

/// Envelope of a sine whose phase steps by 1/32 period per record covers the amplitude band in
/// every column.
#[test]
fn envelope_fills_amplitude_band() {
    let mut h = hold(HoldMode::Envelope);
    let amp = 60.0;
    let y = |c: usize, rec: u32| {
        (amp * (2.0 * core::f64::consts::PI * (c as f64 / 75.0 + f64::from(rec) / 32.0)).sin())
            .round() as i32
    };
    let mut fr = frame_of(|_, _| EMPTY);
    for rec in 0..32 {
        fr = frame_of(|lane, c| if lane == 0 { row(y(c, rec)) } else { EMPTY });
        h.apply(&mut fr, running(rec * 10));
    }
    for c in 0..SPAN_COLS {
        assert!(fr[0][c].top >= 59 && fr[0][c].bottom <= -59, "column {c}: {:?}", fr[0][c]);
        assert!(fr[1][c].is_empty());
    }
}

/// Persist: a span is shown while younger than 2 s and gone once older than 4 s (model time, a
/// record every 100 ms).
#[test]
fn persist_drops_old_span() {
    for start in [0u32, 50, 1999, 3000, u32::MAX - 2500] {
        let mut h = hold(HoldMode::Persist);
        for k in 0..80u32 {
            let ms = start.wrapping_add(k * 100);
            // record 5 (first span at row 50) only; all others at row 0
            let mut fr = frame_of(
                |lane, _| if lane == 0 { row(if k == 5 { 50 } else { 0 }) } else { EMPTY },
            );
            h.apply(&mut fr, running(ms));
            let age = (k as i32 - 5) * 100;
            let shown = fr[0][0].top == 50;
            if (0..2000).contains(&age) {
                assert!(shown, "start {start}: age {age} ms not shown");
            }
            if age >= 4000 {
                assert!(!shown, "start {start}: age {age} ms still shown");
            }
            assert_eq!(fr[0][0].bottom, 0, "the newer rows stay");
        }
    }
}

/// Reset rules: a mode change, a Setup change and RUN after STOP restart the hold; a held record
/// shows it frozen.
#[test]
fn mode_setup_and_run_after_stop_restart_the_hold_and_stop_freezes_it() {
    let mut h = hold(HoldMode::Envelope);
    let feed_row = |h: &mut Hold, y: i32, f: Feed| {
        let mut fr = frame_of(|lane, _| if lane == 0 { row(y) } else { EMPTY });
        h.apply(&mut fr, f);
        fr[0][0]
    };
    assert_eq!(feed_row(&mut h, 10, running(0)), row(10));
    assert_eq!(feed_row(&mut h, -10, running(10)), Span { top: 10, bottom: -10 });
    // STOP: the held record (new generation) shows the envelope unchanged, whatever its rows
    let stop = Feed { gen: 2, stopped: true, ..running(20) };
    assert_eq!(feed_row(&mut h, 40, stop), Span { top: 10, bottom: -10 });
    assert_eq!(feed_row(&mut h, 40, stop), Span { top: 10, bottom: -10 });
    // RUN after STOP: restarts
    assert_eq!(feed_row(&mut h, 3, Feed { gen: 3, ..running(30) }), row(3));
    assert_eq!(feed_row(&mut h, 5, Feed { gen: 3, ..running(40) }), Span { top: 5, bottom: 3 });
    // Setup change: restarts
    assert_eq!(feed_row(&mut h, 1, Feed { setup: setup_of(8), gen: 4, ..running(50) }), row(1));
    // mode change: restarts; Normal passes the frame unchanged
    h.set_mode(HoldMode::Persist);
    assert_eq!(feed_row(&mut h, 2, Feed { setup: setup_of(8), gen: 4, ..running(60) }), row(2));
    h.set_mode(HoldMode::Normal);
    assert_eq!(feed_row(&mut h, 9, Feed { setup: setup_of(8), gen: 4, ..running(70) }), row(9));
    assert_eq!(h.column(0, 0), None);
    // Single: one feed per generation, the re-runs of the held record show it frozen
    h.set_mode(HoldMode::Envelope);
    let single = |gen, ms| Feed { setup: setup_of(8), gen, single: true, ..running(ms) };
    assert_eq!(feed_row(&mut h, 4, single(5, 80)), row(4));
    assert_eq!(feed_row(&mut h, 20, single(5, 90)), row(4));
    assert_eq!(feed_row(&mut h, 20, single(6, 100)), Span { top: 20, bottom: 4 });
    // a Setup change on a held record (pan): restarts, the frame passes until a running record
    // feeds
    let pan = Feed { setup: setup_of(9), gen: 7, stopped: true, ..running(110) };
    assert_eq!(feed_row(&mut h, 30, pan), row(30));
}

/// The Trend owner takes lane 1's half: the hold leaves lane 1 as drawn, lane 0 is still held;
/// leaving resets.
#[test]
fn trend_owns_lane1_half() {
    let mut h = hold(HoldMode::Envelope);
    h.set_trend_owner(true);
    h.trend_push(2, -5, false);
    let mut fr = frame_of(|_, _| row(7));
    h.apply(&mut fr, running(0));
    let mut fr = frame_of(|_, _| row(-7));
    h.apply(&mut fr, running(10));
    assert_eq!(fr[0][0], Span { top: 7, bottom: -7 });
    assert_eq!(fr[1][0], row(-7));
    assert_eq!(h.trend_points().collect::<Vec<_>>(), [-5]);
    h.set_trend_owner(false);
    assert!(!h.trend_owner() && h.trend_points().count() == 0);
    let mut fr = frame_of(|_, _| row(1));
    h.apply(&mut fr, running(20));
    assert_eq!(fr[1][0], row(1));
}

/// Trend leaving lane 1 in Mask keeps lane 0's band and the counts: the next frame is tested, not
/// adopted. Lane 1 has no band (the ring overwrote its words) until the next running frame takes
/// it: that frame is not tested on lane 1, the frame after it is.
#[test]
fn trend_off_in_mask_keeps_lane0_band() {
    let (on, off) = (row(0), row(60));
    let mut h = mask_from(cols(&[(150, row(0))], on), LaneOwner::Ch2);
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], on), running(10)));
    h.set_trend_owner(true);
    h.set_trend_owner(false);
    assert_eq!(h.mode(), HoldMode::Mask);
    assert_eq!(counts(&h), (1, 0));
    assert_eq!(h.mask_band(0, 150), Some(span(5, -5)));
    assert_eq!(h.mask_band(1, 0), None);
    // the next frame is tested on lane 0 (fails outside the band) and gives lane 1's band
    assert!(test_frame(&mut h, cols(&[(150, row(40))], on), running(20)));
    assert_eq!(counts(&h), (2, 1));
    assert_eq!(h.mask_band(1, 0), Some(span(5, -5)));
    // the frame after it is tested on lane 1 as well
    assert!(test_frame(&mut h, cols(&[(150, row(0))], off), running(30)));
    assert_eq!(counts(&h), (3, 2));
    // a new band (Mask entered again) takes lane 1 as well
    h.set_mode(HoldMode::Normal);
    h.set_mode(HoldMode::Mask);
    let mut fr = cols(&[(150, row(0))], on);
    h.apply(&mut fr, running(40));
    assert_eq!(h.mask_band(1, 0), Some(span(5, -5)));
    assert!(test_frame(&mut h, cols(&[(150, row(0))], off), running(50)));
}

/// Trend entering and leaving during Mask whose band came from CH2: the first frame after the leave
/// takes lane 1's band and is not tested (the frame after it is, see the next test).
#[test]
fn trend_cycle_in_mask_does_not_test_empty_lane1() {
    let (on, off) = (row(0), row(60));
    let mut h = mask_from(cols(&[], on), LaneOwner::Ch2);
    h.set_trend_owner(true);
    h.set_trend_owner(false);
    assert!(!test_frame(&mut h, cols(&[], off), running(10)));
}

/// Trend on, off in Mask: the next running frame gives lane 1's band (the same widening as the
/// first frame, not failing); a frame inside it passes, a frame outside it fails. Lane 0's band and
/// the counts stay.
#[test]
fn trend_off_in_mask_takes_lane1_band_again() {
    let (on, inside, outside) = (row(0), row(3), row(60));
    let mut h = mask_from(cols(&[(150, row(0))], on), LaneOwner::Ch2);
    h.set_trend_owner(true);
    h.set_trend_owner(false);
    assert_eq!(h.mask_band(1, 0), None);
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], on), running(10)));
    assert_eq!(h.mask_band(1, 0), Some(span(5, -5)));
    assert_eq!(h.mask_band(0, 150), Some(span(5, -5)));
    assert_eq!(counts(&h), (1, 0));
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], inside), running(20)));
    assert!(test_frame(&mut h, cols(&[(150, row(0))], outside), running(30)));
    assert_eq!(counts(&h), (3, 1));
}

/// A band taken while the FFT view owns lane 1 is replaced like one from Trend: the first running
/// Ch2 frame gives lane 1's band (lane 0 is tested and counted on it), the next one is tested and
/// asks for the stop.
#[test]
fn fft_band_in_mask_takes_lane1_band_from_ch2() {
    let (on, inside, outside) = (row(0), row(3), row(60));
    let mut h = mask_from(cols(&[(150, row(0))], on), LaneOwner::Fft);
    h.set_on_fail_stop(true);
    // the FFT view still draws lane 1: not tested
    assert!(!test_frame(
        &mut h,
        cols(&[(150, row(0))], outside),
        Feed { lane1: LaneOwner::Fft, ..running(10) }
    ));
    // FFT off: this Ch2 frame gives the band, outside or not
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], on), running(20)));
    assert_eq!(h.mask_band(1, 0), Some(span(5, -5)));
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], inside), running(30)));
    assert!(!h.take_stop());
    assert!(test_frame(&mut h, cols(&[(150, row(0))], outside), running(40)));
    assert_eq!(counts(&h), (4, 1));
    assert!(h.take_stop(), "stop asked");
}

/// A stepped segment of a held record (each step another generation) is shown against the band,
/// never counted and never asks for a stop.
#[test]
fn stepped_frames_in_mask_are_not_counted() {
    let mut h = mask_from(cols(&[(150, row(0))], row(0)), LaneOwner::Ch2);
    h.set_on_fail_stop(true);
    for gen in [5, 6, 5, 6] {
        let feed = Feed { gen, stepped: true, ..running(10) };
        assert!(!test_frame(&mut h, cols(&[(150, row(40))], row(0)), feed));
        assert_eq!(counts(&h), (0, 0));
        assert!(!h.take_stop());
    }
    // a running frame counts again
    assert!(test_frame(&mut h, cols(&[(150, row(40))], row(0)), running(20)));
    assert_eq!(counts(&h), (1, 1));
}

/// Trend leaving Average / Envelope / Persist keeps lane 0's held state; lane 1 starts empty (its
/// own mode's empty word: the next frame is its first).
#[test]
fn trend_off_keeps_lane0_state_and_empties_lane1() {
    for mode in [HoldMode::Average, HoldMode::Envelope, HoldMode::Persist] {
        let mut h = hold(mode);
        let mut fr = frame_of(|_, _| row(20));
        h.apply(&mut fr, running(0));
        let mut fr = frame_of(|_, _| row(-20));
        h.apply(&mut fr, running(10));
        let held0 = h.column(0, 5);
        assert!(held0.is_some());
        h.set_trend_owner(true);
        h.set_trend_owner(false);
        assert_eq!(h.column(0, 5), held0, "{mode:?}: lane 0 kept");
        assert_eq!(h.column(1, 5), None, "{mode:?}: lane 1 empty");
        let mut fr = frame_of(|_, _| row(1));
        h.apply(&mut fr, running(20));
        assert_eq!(fr[1][5], row(1), "{mode:?}: lane 1 starts from the next frame");
        assert_ne!(fr[0][5], row(1), "{mode:?}: lane 0 goes on");
    }
}

/// Trend leaving on a STOP-held record: lane 0 shows its held state, lane 1 shows the held record's
/// trace.
#[test]
fn trend_off_on_held_record_shows_lane1_trace() {
    for mode in [HoldMode::Average, HoldMode::Envelope, HoldMode::Persist] {
        let mut h = hold(mode);
        h.set_trend_owner(true);
        let mut fr = frame_of(|_, _| row(20));
        h.apply(&mut fr, Feed { lane1: LaneOwner::Trend, ..running(0) });
        h.set_trend_owner(false);
        let held = Feed { stopped: true, ..running(10) };
        let mut fr = frame_of(|l, _| row(if l == 0 { -20 } else { 33 }));
        h.apply(&mut fr, held);
        assert_eq!(fr[1][5], row(33), "{mode:?}: lane 1 trace of the held record");
        assert_eq!(fr[0][5], row(20), "{mode:?}: lane 0 held state");
        let mut fr = frame_of(|_, _| row(-5));
        h.apply(&mut fr, running(20));
        assert_eq!(fr[1][5], row(-5), "{mode:?}: lane 1 fed by the first running record");
    }
}

fn trend_hold(range: (i32, i32)) -> Hold {
    let mut h = Hold::new();
    h.set_trend_owner(true);
    h.set_trend_range(Some(range));
    h
}

fn trend_lane(h: &Hold) -> [Span; SPAN_COLS] {
    let mut lane = [row(0); SPAN_COLS];
    h.draw_trend(&mut lane);
    lane
}

/// A ramp of 300 values gives monotonic span rows across the columns, from the low to the high
/// trace row.
#[test]
fn trend_ramp_is_monotonic() {
    let mut h = trend_hold((0, 299));
    for v in 0..300 {
        h.trend_push(0, v, v == 0);
    }
    let lane = trend_lane(&h);
    assert_eq!(lane[0], row(TREND_ROW_LOW));
    assert_eq!(lane[299].top, TREND_ROW_HIGH as i8);
    for c in 1..SPAN_COLS {
        assert!(lane[c].top >= lane[c - 1].top && lane[c].bottom >= lane[c - 1].bottom, "col {c}");
    }
}

/// A Bode point without a reading is an empty place in the plot: no line down to its bottom row
/// (that reads as -60 dB) and none across to the next point, also as the first or the last point.
/// A measurement that saturates at the same number is a value: drawn at the bottom.
#[test]
fn a_bode_gap_is_empty_and_no_line_crosses_it() {
    use crate::bode::{PLOT_MDB, TREND_KIND, ring_word};
    let gain = |mdb| Some(crate::tone::Gain::Measured(mdb));
    let points = [None, gain(0), gain(-20_000), None, None, gain(-20_000), None];
    let mut h = trend_hold(PLOT_MDB);
    for (i, v) in points.into_iter().enumerate() {
        for c in 0..6 {
            h.trend_push(TREND_KIND, ring_word(v), i == 0 && c == 0);
        }
    }
    let lane = trend_lane(&h);
    let mut want = [EMPTY; SPAN_COLS];
    let at = |point: usize| 6 * point;
    want[at(1)..at(2)].fill(row(50)); // 10 dB a division of 25 rows, 0 dB on a grid line
    want[at(2)..at(3)].fill(row(0));
    want[at(2)] = Span { top: 50, bottom: 0 }; // two points side by side are joined
    want[at(5)..at(6)].fill(row(0));
    assert_eq!(lane, want);
    let mut h = trend_hold((i32::MIN, 0));
    h.trend_push(Kind::Mean.index() as u8, ring_word(None), true);
    assert_eq!(trend_lane(&h)[SPAN_COLS - 1], row(TREND_ROW_LOW));
}

/// A Bode point stays at its place from the moment it is drawn to the last point: the left edge is
/// Start and the right edge Stop also while the sweep runs and after an early stop. A plot that
/// moves with each point shows a wrong frequency at every column until its end.
#[test]
fn a_bode_point_keeps_its_column_from_the_first_point_to_the_last() {
    use crate::bode::{PLOT_MDB, TREND_KIND, ring_word};
    let mut h = trend_hold(PLOT_MDB);
    h.trend_push(TREND_KIND, ring_word(None), true); // a sweep before: the ring starts elsewhere
    let mut before = [EMPTY; SPAN_COLS];
    for point in 0..50 {
        for c in 0..6 {
            let gain = crate::tone::Gain::Measured(-1000 * point);
            h.trend_push(TREND_KIND, ring_word(Some(gain)), point == 0 && c == 0);
        }
        let lane = trend_lane(&h);
        let (old, new) = (6 * point as usize, 6 * (point as usize + 1));
        assert_eq!(lane[..old], before[..old], "point {point} moved the points before it");
        assert!(lane[old..new].iter().all(|s| *s != EMPTY), "point {point} is not in its columns");
        assert!(lane[new..].iter().all(|s| *s == EMPTY), "after point {point}");
        before = lane;
    }
}

/// A Bode point below the floor fills its columns from its bound down to the bottom row, joined to
/// neither neighbour; a line down to the bound would read as a measured gain. A bound above or
/// below the plot's range starts at its edge.
#[test]
fn a_bode_point_at_most_is_a_block_below_its_bound_and_no_line_reaches_it() {
    use crate::bode::{PLOT_MDB, TREND_KIND, ring_word};
    use crate::tone::Gain::{AtMost, Measured};
    let points = [Measured(0), AtMost(-20_000), AtMost(-24_000), Measured(-20_000)];
    let points = points.map(Some).into_iter();
    let points =
        points.chain([None, Some(Measured(0)), Some(AtMost(20_000)), Some(AtMost(-60_000))]);
    let mut h = trend_hold(PLOT_MDB);
    for (i, v) in points.enumerate() {
        for c in 0..6 {
            h.trend_push(TREND_KIND, ring_word(v), i == 0 && c == 0);
        }
    }
    let lane = trend_lane(&h);
    let (low, high) = (TREND_ROW_LOW as i8, TREND_ROW_HIGH as i8);
    let block = |top| Span { top, bottom: low };
    let want = [row(50), block(0), block(-10), row(0), EMPTY, row(50), block(high), block(low)];
    assert!(lane[6 * want.len()..].iter().all(|&s| s == EMPTY));
    for (k, (got, want)) in lane.chunks(6).zip(want).enumerate() {
        assert_eq!(got, [want; 6], "point {k}");
    }
}

/// The points come out oldest first at every fill and past every wrap of the ring; a restart and a
/// change of the type drop the older ones wherever the ring stands.
#[test]
fn trend_ring_gives_the_newest_300_points_oldest_first() {
    let mut h = trend_hold((0, 1000));
    let mut want: Vec<i32> = Vec::new();
    for i in 0..1000 {
        let (kind, restart) = (u8::from(i >= 850), i == 0 || i == 437);
        if restart || i == 850 {
            want.clear();
        }
        want.push(i);
        h.trend_push(kind, i, restart);
        let shown = &want[want.len().saturating_sub(SPAN_COLS)..];
        assert!(h.trend_points().eq(shown.iter().copied()), "point {i}");
        let lane = trend_lane(&h);
        assert!(lane[..SPAN_COLS - shown.len()].iter().all(|&s| s == EMPTY), "point {i}");
        assert!(lane[SPAN_COLS - shown.len()..].iter().all(|&s| s != EMPTY), "point {i}");
    }
}

/// A value step gives one step column (the tall span joining the two levels); the others are one
/// row.
#[test]
fn trend_step_is_one_step_column() {
    let mut h = trend_hold((0, 100));
    for i in 0..300 {
        h.trend_push(0, if i < 200 { 0 } else { 100 }, i == 0);
    }
    let lane = trend_lane(&h);
    let tall: Vec<usize> = (0..SPAN_COLS).filter(|&c| lane[c].top != lane[c].bottom).collect();
    assert_eq!(tall, [200]);
    assert_eq!(lane[200], Span { top: TREND_ROW_HIGH as i8, bottom: TREND_ROW_LOW as i8 });
    assert_eq!(lane[199], row(TREND_ROW_LOW));
    assert_eq!(lane[201], row(TREND_ROW_HIGH));
}

/// After 150 points the statistics min/max widen, so all 300 columns are redrawn on the new scale
/// (from the raw ring); a ring not yet full draws only its points.
#[test]
fn trend_widen_redraws_all_columns() {
    let mut h = trend_hold((0, 100));
    for _ in 0..150 {
        h.trend_push(0, 100, false);
    }
    let before = trend_lane(&h);
    assert_eq!(before[149], EMPTY);
    assert_eq!(before[150], row(TREND_ROW_HIGH));
    h.set_trend_range(Some((0, 200))); // the maximum widened to 200
    let mid = trend_lane(&h);
    assert!(
        (150..300).all(|c| mid[c] == row(0)),
        "100 of 0..200 = the middle row, all 150 columns redrawn"
    );
    for _ in 0..150 {
        h.trend_push(0, 200, false);
    }
    let after = trend_lane(&h);
    assert!((0..150).all(|c| after[c] == row(0)), "the first 150 points on the new scale");
    assert_eq!(after[150], Span { top: TREND_ROW_HIGH as i8, bottom: 0 });
    assert!((151..300).all(|c| after[c] == row(TREND_ROW_HIGH)));
}

/// A push of another type, or one with the caller's `restart`, restarts the ring; no range draws
/// nothing.
#[test]
fn a_push_of_another_type_or_with_restart_restarts_the_trend_ring() {
    let mut h = trend_hold((0, 10));
    h.trend_push(0, 3, true);
    h.trend_push(0, 4, false);
    h.trend_push(5, 9, false);
    assert_eq!(h.trend_points().collect::<Vec<_>>(), [9]);
    h.trend_push(5, 1, true);
    assert_eq!(h.trend_points().collect::<Vec<_>>(), [1]);
    h.set_trend_range(None);
    assert!(trend_lane(&h).iter().all(|s| s.is_empty()));
}

/// A change of any one Setup field (another timebase, another horizontal position, ...) is a Setup
/// change, adopted once; going back to the setup before is one too.
#[test]
fn a_changed_setup_field_is_adopted_once() {
    use crate::acq::{AcqMode, Depth, Slope, Sweep, TrigKind};
    use crate::channel::ChannelId;
    use crate::setup::SegLp;
    use crate::user::{Probe, ProbeRatio};
    let s = Setup::default();
    // Destructured, so a new field does not compile until it has its row below.
    let Setup {
        ch,
        bw_limit,
        tb,
        depth,
        trig_source,
        slope,
        sweep,
        trig_level_px,
        h_pos_ps,
        trig_ac,
        trig_qual,
        trig_decode,
        trig_other_probe,
        xy,
        mode,
        seg_lp,
    } = s;
    // another value of the field's type than the default's
    fn other<T: PartialEq>(now: T, a: T, b: T) -> T {
        if now == a { b } else { a }
    }
    let mut ch_pos = ch;
    ch_pos[1].pos += 1;
    let tenfold = ProbeRatio::of(Probe::X10, Probe::X1);
    let mut qual = trig_qual;
    qual.kind = other(qual.kind, TrigKind::Edge, TrigKind::Pulse);
    let changes = [
        Setup { ch: ch_pos, ..s },
        Setup { bw_limit: [bw_limit[0], !bw_limit[1]], ..s },
        Setup { tb: tb.slower(1), ..s },
        Setup { depth: other(depth, Depth::K4, Depth::K8), ..s },
        Setup { trig_source: other(trig_source, ChannelId::Ch1, ChannelId::Ch2), ..s },
        Setup { slope: other(slope, Slope::Rising, Slope::Falling), ..s },
        Setup { sweep: other(sweep, Sweep::Auto, Sweep::Normal), ..s },
        Setup { trig_level_px: trig_level_px + 1, ..s },
        Setup { h_pos_ps: h_pos_ps + 1, ..s },
        Setup { trig_ac: !trig_ac, ..s },
        Setup { trig_qual: qual, ..s },
        Setup { trig_decode: crate::decode::menu::PackedOptions(trig_decode.0 ^ 1), ..s },
        Setup { trig_other_probe: other(trig_other_probe, ProbeRatio::ONE, tenfold), ..s },
        Setup { xy: !xy, ..s },
        Setup { mode: other(mode, AcqMode::Sample, AcqMode::Peak), ..s },
        Setup { seg_lp: other(seg_lp, SegLp::OFF, SegLp::of_segments(1)), ..s },
    ];
    let mut h = Hold::new();
    assert!(h.adopt(&s), "the first setup");
    assert!(!h.adopt(&s));
    for changed in changes {
        assert!(h.adopt(&changed), "not adopted: {changed:?}");
        assert!(!h.adopt(&changed), "adopted twice: {changed:?}");
        assert!(h.adopt(&s) && !h.adopt(&s), "the setup before, after {changed:?}");
    }
}

/// Trend ring units: frequency mHz -> Hz, time ps -> ns (rounded), levels uV as is; saturates at
/// the i32 range.
#[test]
fn trend_scaled_rounds_to_hz_and_ns_and_saturates() {
    assert_eq!(trend_scaled(Kind::Freq, 1_000_000_000_000, None), 1_000_000_000); // 1 GHz
    assert_eq!(trend_scaled(Kind::Period, 1_500, None), 2); // 1.5 ns
    // Delay rounds like the unsigned times, half away from zero
    for (raw, ns) in [(1_999, 2), (-1_999, -2), (1_500, 2), (-1_500, -2), (499, 0), (-499, 0)] {
        assert_eq!(trend_scaled(Kind::Delay, raw, None), ns, "{raw}");
    }
    assert_eq!(trend_scaled(Kind::Mean, -2_500_000, None), -2_500_000); // -2.5 V
    assert_eq!(trend_scaled(Kind::Amp, i64::MAX, None), i32::MAX);
    assert_eq!(trend_scaled(Kind::PosWidth, 5_000_000_000_000_000, None), i32::MAX);
}

// ---- Mask ----

type Cols = Vec<(usize, Span)>;

/// Lane 0 drawn at the given (column, span)s, everything else undrawn; lane 1 = `l1` in every
/// column.
fn cols(drawn: &[(usize, Span)], l1: Span) -> Frame {
    frame_of(|lane, c| match lane {
        0 => drawn.iter().find(|(dc, _)| *dc == c).map_or(EMPTY, |(_, s)| *s),
        _ => l1,
    })
}

fn span(top: i32, bottom: i32) -> Span {
    Span { top: top as i8, bottom: bottom as i8 }
}

/// Mask with its band taken from `src` (entered from Normal: the first frame after entry, not
/// counted).
fn mask_from(src: Frame, lane1: LaneOwner) -> std::boxed::Box<Hold> {
    let mut h = hold(HoldMode::Mask);
    let mut fr = src;
    h.apply(&mut fr, Feed { lane1, ..running(0) });
    assert_eq!(fr, src, "Mask shows the frame unchanged");
    assert_eq!(counts(&h), (0, 0), "the band's source frame is not counted");
    h
}

/// Feeds one frame; returns whether it was counted as failed.
fn test_frame(h: &mut Hold, fr: Frame, feed: Feed) -> bool {
    let (_, failed) = counts(h);
    let mut f = fr;
    h.apply(&mut f, feed);
    assert_eq!(f, fr, "Mask shows the frame unchanged");
    counts(h).1 != failed
}

/// The band = the source widened by 2 columns and 5 rows each way, clamped at the screen edges
/// (columns 0 / 299, rows Y_TOP / Y_BOTTOM); columns out of reach of any drawn source column have
/// no band.
#[test]
fn mask_widening_at_screen_edges() {
    let src = cols(&[(0, row(Y_TOP)), (150, span(10, 0)), (SPAN_COLS - 1, row(Y_BOTTOM))], EMPTY);
    let h = mask_from(src, LaneOwner::Ch2);
    for c in 0..=2 {
        assert_eq!(h.mask_band(0, c), Some(span(Y_TOP, Y_TOP - 5)), "col {c}");
    }
    assert_eq!(h.mask_band(0, 3), None);
    for c in 148..=152 {
        assert_eq!(h.mask_band(0, c), Some(span(15, -5)), "col {c}");
    }
    assert_eq!((h.mask_band(0, 147), h.mask_band(0, 153)), (None, None));
    for c in SPAN_COLS - 3..SPAN_COLS {
        assert_eq!(h.mask_band(0, c), Some(span(Y_BOTTOM + 5, Y_BOTTOM)), "col {c}");
    }
    assert_eq!(h.mask_band(0, SPAN_COLS - 4), None);
    // the union over the window: two neighbours of different rows
    let h = mask_from(cols(&[(100, row(20)), (103, row(-20))], EMPTY), LaneOwner::Ch2);
    assert_eq!(h.mask_band(0, 101), Some(span(25, -25)));
    assert_eq!(h.mask_band(0, 98), Some(span(25, 15)));
    assert_eq!(h.mask_band(0, 105), Some(span(-15, -25)));
    assert_eq!(h.column(0, 100), None, "Mask draws no held column");
}

/// Pass inside the band (also at its edges); one row above / below or one column beside it fails.
#[test]
fn mask_pass_fail_by_one_row_and_column() {
    let ramp: Cols = (0..SPAN_COLS).map(|c| (c, row(c as i32 % 40 - 20))).collect();
    let mut h = mask_from(cols(&ramp, EMPTY), LaneOwner::Ch2);
    assert!(!test_frame(&mut h, cols(&ramp, EMPTY), running(10)), "the source frame passes");
    let shifted = |dy: i32| {
        cols(&ramp.iter().map(|&(c, s)| (c, row(i32::from(s.top) + dy))).collect::<Cols>(), EMPTY)
    };
    assert!(!test_frame(&mut h, shifted(5), running(20)), "5 rows up passes");
    assert!(!test_frame(&mut h, shifted(-5), running(30)), "5 rows down passes");
    assert!(test_frame(&mut h, shifted(6), running(40)), "one row above fails");
    assert!(test_frame(&mut h, shifted(-6), running(50)), "one row below fails");
    assert_eq!(counts(&h), (5, 2));
    // one column: a single drawn source column at 150 (row 0) bands columns 148..=152
    let mut h = mask_from(cols(&[(150, row(0))], EMPTY), LaneOwner::Ch2);
    assert!(!test_frame(
        &mut h,
        cols(&[(148, span(5, -5)), (152, span(5, -5))], EMPTY),
        running(10)
    ));
    assert!(
        test_frame(&mut h, cols(&[(153, row(0))], EMPTY), running(20)),
        "one column right fails"
    );
    assert!(
        test_frame(&mut h, cols(&[(147, row(0))], EMPTY), running(30)),
        "one column left fails"
    );
    assert!(
        test_frame(&mut h, cols(&[(150, span(6, 0))], EMPTY), running(40)),
        "one row over the top fails"
    );
    assert_eq!(counts(&h), (4, 3));
}

/// Undrawn columns of the tested frame are ignored: an empty frame passes, a partial trace inside
/// the band passes.
#[test]
fn mask_empty_columns_ignored() {
    let line: Cols = (0..SPAN_COLS).map(|c| (c, row(0))).collect();
    let mut h = mask_from(cols(&line, EMPTY), LaneOwner::Ch2);
    assert!(!test_frame(&mut h, cols(&[], EMPTY), running(10)));
    assert!(!test_frame(&mut h, cols(&[(7, row(3)), (200, row(-5))], EMPTY), running(20)));
    assert_eq!(counts(&h), (2, 0));
}

/// A held record (STOP-held, the re-runs of a Single record) is never counted, whatever it shows;
/// RUN after STOP keeps the band and the counts; a new Single record counts.
#[test]
fn mask_held_record_not_counted() {
    let mut h = mask_from(cols(&[(150, row(0))], EMPTY), LaneOwner::Ch2);
    let bad = cols(&[(10, row(50))], EMPTY);
    assert!(test_frame(&mut h, bad, Feed { gen: 2, ..running(10) }));
    assert_eq!(counts(&h), (1, 1));
    let stop = Feed { gen: 3, stopped: true, ..running(20) };
    test_frame(&mut h, bad, stop);
    test_frame(&mut h, bad, stop);
    assert_eq!(counts(&h), (1, 1), "STOP-held");
    // RUN after STOP: the band stays
    assert!(!test_frame(&mut h, cols(&[(150, row(5))], EMPTY), Feed { gen: 4, ..running(30) }));
    assert_eq!(counts(&h), (2, 1));
    assert_eq!(h.mask_band(0, 150), Some(span(5, -5)));
    let single = |gen, ms| Feed { gen, single: true, ..running(ms) };
    assert!(test_frame(&mut h, bad, single(5, 40)));
    test_frame(&mut h, bad, single(5, 50));
    assert_eq!(counts(&h), (3, 2), "a Single record counts once");
    assert!(!test_frame(&mut h, cols(&[], EMPTY), single(6, 60)));
    assert_eq!(counts(&h), (4, 2));
}

/// Lane 1 is tested while Ch2 or Math owns it (the owner the band was taken from); not for the FFT
/// view nor while Trend owns lane 1 (its half is the ring: no band).
#[test]
fn mask_tests_lane1_only_for_the_owner_of_its_band() {
    let (on, off) = (row(0), row(60));
    // Ch2: lane 1 tested
    let mut h = mask_from(cols(&[], on), LaneOwner::Ch2);
    assert_eq!(h.mask_band(1, 0), Some(span(5, -5)));
    assert!(!test_frame(&mut h, cols(&[], on), running(10)));
    assert!(test_frame(&mut h, cols(&[], off), running(20)));
    // the FFT view owns lane 1: not tested; Math over a band taken from CH2: not tested
    assert!(!test_frame(&mut h, cols(&[], off), Feed { lane1: LaneOwner::Fft, ..running(30) }));
    assert!(!test_frame(&mut h, cols(&[], off), Feed { lane1: LaneOwner::Math, ..running(40) }));
    // Math: tested against its own band
    let mut h = mask_from(cols(&[], on), LaneOwner::Math);
    assert!(test_frame(&mut h, cols(&[], off), Feed { lane1: LaneOwner::Math, ..running(10) }));
    // Trend owns lane 1: no band for lane 1, lane 1 never tested; lane 0 still is
    let mut h = std::boxed::Box::new(Hold::new());
    h.set_trend_owner(true);
    h.trend_push(0, 1234, true);
    h.set_mode(HoldMode::Mask);
    let mut fr = cols(&[(150, row(0))], on);
    h.apply(&mut fr, Feed { lane1: LaneOwner::Trend, ..running(0) });
    assert_eq!(h.mask_band(1, 150), None);
    assert_eq!(h.trend_points().collect::<Vec<_>>(), [1234], "the ring is untouched");
    assert!(!test_frame(
        &mut h,
        cols(&[(150, row(0))], off),
        Feed { lane1: LaneOwner::Trend, ..running(10) }
    ));
    assert!(test_frame(
        &mut h,
        cols(&[(150, row(9))], on),
        Feed { lane1: LaneOwner::Trend, ..running(20) }
    ));
    assert_eq!(counts(&h), (2, 1));
}

/// A Setup change leaves Mask: mode Normal, "Mask off" taken once; Mask is not re-entered before it
/// is taken.
#[test]
fn mask_setup_change_leaves_mask() {
    let mut h = mask_from(cols(&[(150, row(0))], EMPTY), LaneOwner::Ch2);
    assert!(!test_frame(&mut h, cols(&[(150, row(0))], EMPTY), running(10)));
    let mut fr = cols(&[(10, row(50))], EMPTY);
    h.apply(&mut fr, Feed { setup: setup_of(8), ..running(20) });
    assert_eq!(h.mode(), HoldMode::Normal);
    assert_eq!(counts(&h), (1, 0), "the frame of the new setup is not tested");
    assert_eq!(h.mask_band(0, 150), None);
    h.set_mode(HoldMode::Mask); // the menu still says Mask
    assert_eq!(h.mode(), HoldMode::Normal);
    assert!(h.take_mask_off());
    assert!(!h.take_mask_off());
    h.set_mode(HoldMode::Mask);
    assert_eq!(h.mode(), HoldMode::Mask);
    assert_eq!(counts(&h), (0, 0));
}

/// A Bode sweep changes nothing of a Mask test: its records, with an equal Setup or another one,
/// are not counted, do not stop and do not leave Mask; the band and the counts go on with the
/// user's next record.
#[test]
fn mask_is_paused_on_the_records_of_a_sweep() {
    let (good, bad) = (|| cols(&[(150, row(0))], EMPTY), || cols(&[(150, row(50))], EMPTY));
    let mut h = mask_from(good(), LaneOwner::Ch2);
    h.set_on_fail_stop(true);
    for ms in 1..5 {
        assert!(!test_frame(&mut h, good(), running(ms)));
    }
    assert!(test_frame(&mut h, bad(), running(5)) && h.take_stop());
    let band = h.mask_band(0, 150);
    assert!(band.is_some() && counts(&h) == (5, 1));
    h.set_mask_paused(true);
    for level in [7, 8] {
        h.apply(&mut bad(), Feed { setup: setup_of(level), ..running(10) });
        assert_eq!((h.mode(), counts(&h)), (HoldMode::Mask, (5, 1)), "level {level}");
        assert!(!h.take_stop() && !h.take_mask_off(), "level {level}");
        assert!(!h.mask_runs() && h.mask_ref_lane().is_none(), "the band is not drawn");
    }
    h.set_mask_paused(false);
    assert_eq!(h.mask_band(0, 150), band);
    assert!(!test_frame(&mut h, good(), running(20)), "tested against the same band");
    assert_eq!(counts(&h), (6, 1));
}

/// Entering Mask from a fed Envelope takes the envelope union per column (widened); its setup key
/// is kept.
#[test]
fn mask_from_envelope_union() {
    let mut h = hold(HoldMode::Envelope);
    for (y, ms) in [(10, 0), (-10, 10)] {
        let mut fr = cols(&[(100, row(y))], row(y));
        h.apply(&mut fr, running(ms));
    }
    h.set_mode(HoldMode::Mask);
    assert_eq!(h.mask_band(0, 102), Some(span(15, -15)));
    assert_eq!(h.mask_band(1, 0), Some(span(15, -15)));
    assert_eq!(counts(&h), (0, 0));
    assert!(
        !test_frame(&mut h, cols(&[(102, span(15, -15))], row(-15)), running(20)),
        "the next frame is tested"
    );
    assert!(test_frame(&mut h, cols(&[(102, row(16))], EMPTY), running(30)));
    assert_eq!(counts(&h), (2, 1));
    // the envelope's setup: a frame of another setup leaves Mask
    let mut fr = cols(&[], EMPTY);
    h.apply(&mut fr, Feed { setup: setup_of(8), ..running(40) });
    assert_eq!(h.mode(), HoldMode::Normal);
}

/// On fail = Stop asks for the RUN/STOP stop at the first failing frame (once), and tests nothing
/// more until it is taken; On fail = Count never asks.
#[test]
fn mask_on_fail_stop_asks_once_at_the_first_failing_frame() {
    let ramp: Cols = (0..SPAN_COLS).map(|c| (c, row(c as i32 % 40 - 20))).collect();
    let shifted = |dy: i32| {
        cols(&ramp.iter().map(|&(c, s)| (c, row(i32::from(s.top) + dy))).collect::<Cols>(), EMPTY)
    };
    let mut h = mask_from(cols(&ramp, EMPTY), LaneOwner::Ch2);
    assert!(h.mask_ref_lane().is_some(), "the band is there after the first frame");
    assert!(test_frame(&mut h, shifted(6), running(10)));
    assert!(!h.take_stop(), "Count: no stop");
    h.set_on_fail_stop(true);
    assert!(!test_frame(&mut h, shifted(0), running(20)), "a passing frame asks nothing");
    assert!(!h.take_stop());
    assert!(test_frame(&mut h, shifted(6), running(30)), "the first failing frame");
    assert!(!test_frame(&mut h, shifted(-6), running(40)), "the frame after it is not tested");
    assert_eq!(counts(&h), (3, 2));
    assert!(h.take_stop(), "stop asked");
    assert!(!h.take_stop(), "once");
    assert!(
        test_frame(&mut h, shifted(6), running(50)),
        "tested again after the stop is taken (RUN)"
    );
    assert_eq!(counts(&h), (4, 3));
}

/// The widened band of one recorded frame equals the independent Python oracle in every column (a
/// script written from the spec clause; source = a recorded WAVE1.CSV file, lane 0).
#[test]
fn mask_band_equals_oracle() {
    let parse = |t: &str| -> Vec<Option<Span>> {
        t.lines()
            .map(|l| {
                let mut it = l.split(' ').map(|v| v.parse::<i8>().unwrap());
                (l != "-").then(|| Span { top: it.next().unwrap(), bottom: it.next().unwrap() })
            })
            .collect()
    };
    let src = parse(include_str!("../../testdata/mask_frame_spans.txt"));
    let want = parse(include_str!("../../testdata/mask_band.txt"));
    assert_eq!((src.len(), want.len()), (SPAN_COLS, SPAN_COLS));
    let h = mask_from(
        frame_of(|lane, c| if lane == 0 { src[c].unwrap_or(EMPTY) } else { EMPTY }),
        LaneOwner::Ch2,
    );
    let bad: Vec<usize> = (0..SPAN_COLS).filter(|&c| h.mask_band(0, c) != want[c]).collect();
    assert!(
        bad.is_empty(),
        "{} of {} columns differ, first {:?}",
        bad.len(),
        SPAN_COLS,
        &bad[..bad.len().min(5)]
    );
    assert!((0..SPAN_COLS).all(|c| h.mask_band(1, c).is_none()), "undrawn lane 1 has no band");
}

/// `Hold::init` (in place, fpgamap TakeRunBufs::init) writes the state `Hold::new` builds: on a
/// slot filled with 0xA5.
#[test]
fn init_matches_new() {
    let mut slot = core::mem::MaybeUninit::<Hold>::uninit();
    // SAFETY: the slot is valid and aligned; `init` writes every field, so `assume_init_ref` is
    // sound.
    let a = unsafe {
        slot.as_mut_ptr().cast::<u8>().write_bytes(0xA5, core::mem::size_of::<Hold>());
        Hold::init(slot.as_mut_ptr());
        slot.assume_init_ref()
    };
    let b = Hold::new();
    assert!(a.lane0 == b.lane0 && a.lane1 == b.lane1);
    assert_eq!(std::format!("{:?}", a.tags), std::format!("{:?}", b.tags));
    assert_eq!(std::format!("{:?}", a.ets), std::format!("{:?}", b.ets));
}

/// A product counts in the milli-codes of the Math unit: 3 kW at 100 V x 10 A per division does not
/// saturate, 1 uW at 10 mV x 10 mA per division is not 0.
#[test]
fn trend_of_a_product_counts_in_milli_codes() {
    use crate::chan_math::Unit;
    let scaled = |raw, per_div| trend_scaled(Kind::Mean, raw, Some(Unit::Product(per_div)));
    assert_eq!(scaled(3_000_000_000_000, 1_000_000_000_000), 75_000);
    assert_eq!(scaled(1_000, 100_000), 250);
    assert_eq!(trend_scaled(Kind::Period, 5_000, Some(Unit::Product(100_000))), 5, "times stay");
}

/// The hold of a run that starts with the settings `u` (as the fw starts every run).
fn run_with(h: &mut Hold, u: &UserSettings) {
    if u.trend_excludes_mask() {
        h.trend_ends_mask();
    }
    h.set_mode(HoldMode::of(u.hold()));
    h.set_trend_owner(u.trend());
}

/// Both channels on, Trend on, then Mask: a fault on channel 2 alone is counted. The fault: the
/// readout says 0 failed beside a bad channel 2, which Trend had taken out of the test.
#[test]
fn mask_chosen_with_trend_on_tests_channel_2() {
    for from in [HoldMode::Normal, HoldMode::Envelope] {
        let mut u = UserSettings::new();
        u.set_trend(true);
        u.set_hold(from as u8);
        let mut h = hold(HoldMode::Normal);
        let good = cols(&[(150, row(0))], row(0));
        let lane1 = |u: &UserSettings| if u.trend() { LaneOwner::Trend } else { LaneOwner::Ch2 };
        run_with(&mut h, &u);
        h.apply(&mut { good }, Feed { lane1: lane1(&u), ..running(0) });
        u.set_hold(HoldMode::Mask as u8);
        run_with(&mut h, &u);
        for ms in [10, 20] {
            assert!(!test_frame(&mut h, good, Feed { lane1: lane1(&u), ..running(ms) }));
        }
        let mut bad = good;
        bad[1] = [row(40); SPAN_COLS];
        let failed = test_frame(&mut h, bad, Feed { lane1: lane1(&u), ..running(30) });
        assert!(failed, "from {from:?}: channel 2 left its band");
        assert!(!u.trend(), "the older choice went off");
    }
}

/// Channel 2 switched on (a key, a remote command, a recall) during Mask with Trend: Mask ends with
/// its note. The user's own step from Mask to Normal gives none.
#[test]
fn channel_2_on_beside_trend_ends_mask_with_its_note() {
    for ch2_on in [true, false] {
        let mut u = UserSettings::new();
        u.set(Setting::Ch2Switch, 1);
        u.set_trend(true);
        u.set_hold(HoldMode::Mask as u8);
        assert!(u.trend() && u.hold() == HoldMode::Mask as u8, "channel 2 off: both stay");
        let mut h = hold(HoldMode::Normal);
        run_with(&mut h, &u);
        run_with(&mut h, &u);
        assert!(h.mask_runs() && !h.take_mask_off());
        if ch2_on {
            u.set(Setting::Ch2Switch, 0);
        } else {
            u.set_hold(0);
        }
        assert_eq!((u.trend(), u.hold()), (true, 0));
        run_with(&mut h, &u);
        assert_eq!((h.mode(), h.take_mask_off()), (HoldMode::Normal, ch2_on));
    }
}
