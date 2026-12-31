//! Sub-sample trigger alignment: at the fastest timebases (INTERP windows) the trigger fires on a
//! whole sample, so the drawn trace jitters by up to `ratio` columns from record to record. The MCU
//! finds where the drawn edge crosses the trigger level (`crossing_out`: a line fit through the
//! drawn columns around the bracket of samples at the level) and starts the interpolated trace that
//! many outputs later (`interp::Shift::with_skip`), so the edge lands on the trigger column (150)
//! within half a column. Every lane is drawn with the trigger lane's skip; ETS places a record by
//! `ets_place` instead. Rules: `mcu/scope-core/src/acq/README.md`, section "trig_align".

use crate::acq::{Acq, INNER_BAND, Slope, Trig, TrigKind};
use crate::record_view::RecordView;
use crate::setup::Setup;
use crate::window::{RecordEnd, Window};

mod cold;
use cold::crossing_at;
pub use cold::with_place;

/// Filter samples an interpolated output needs before / after its sample s:
/// x[s - LEAD ..= s + TAIL] (`interp::TAPS` taps).
const LEAD: i32 = crate::interp::TAPS as i32 / 2 - 1;
const TAIL: i32 = crate::interp::TAPS as i32 / 2;

/// Samples the INTERP source take reads beyond the window's own source on each side; the alignment
/// shift range.
pub const SPARE: u16 = 4;

/// The lowest INTERP ratio, outputs per sample, that `Window::of` gives. The display aligns the
/// INTERP windows of up to 150 samples (`SRC_MAX`) to the crossing: the jitter of a whole-sample
/// trigger is up to `ratio` columns.
pub const MIN_RATIO: u16 = 2;

/// Source samples one aligned lane buffers: 150 samples on the screen (one output per column at
/// ratio 2) + the TAPS - 1 filter samples + 2 x SPARE. The view of a held record can hold more, up
/// to one sample per column: it is read without the buffer and not searched for a crossing.
pub const SRC_MAX: usize = 150 + crate::interp::TAPS - 1 + 2 * SPARE as usize;

/// The trigger edge in record codes (one ADC code = one code, `acq::trig_level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub level: i16,
    pub falling: bool,
}

impl Edge {
    /// The crossing that a trigger `t` fires on, with the thresholds the FPGA has: `t.hyst` as
    /// it was written, `top_code` as in `Trig::levels_within`, `mean` = the source's running
    /// mean (AC / relative level: the FPGA threshold is mean + level). Mode Window fires on a
    /// crossing in either direction: the second edge is the other one (`nearest` chooses). The
    /// event of every one of these kinds is the first sample at or past the threshold
    /// (docs/developer/33-trigger.md, section "Types and holdoff"), so it is the trigger sample
    /// or, in SINGLE, the one after it. None for Timeout and Serial, which fire on a time and
    /// on a bit, and for a relative level without a mean. The sum of mean and level is clamped
    /// to the i8 record codes: a level beyond them is crossed by no sample, so the search finds
    /// no edge there, and `Edge::level` stays in the range of `bracket`.
    #[cfg_attr(target_os = "none", optimize(size))] // once per read
    pub fn of(t: &Trig, top_code: i16, mean: Option<i8>) -> [Option<Edge>; 2] {
        let Some(mean) = (if t.relative { mean.map(i16::from) } else { Some(0) }) else {
            return [None; 2];
        };
        let at =
            |level: i16, falling| Some(Edge { level: (level + mean).clamp(-128, 127), falling });
        let falling = t.slope == Slope::Falling;
        let [hi, lo] = t.levels_within(t.source, top_code, mean);
        let (up, down) = (at(hi, false), at(lo, true));
        match t.qual.kind {
            TrigKind::Edge => [at(t.level, falling), None],
            // the way back over the threshold the pulse began at, whatever the condition
            TrigKind::Pulse | TrigKind::Runt => [if falling { up } else { down }, None],
            // the second threshold of the slope
            TrigKind::Slope => [if falling { down } else { up }, None],
            // rising: the signal leaves the band, falling: it reaches the inner band
            TrigKind::Window if falling => [at(lo + INNER_BAND, false), at(hi - INNER_BAND, true)],
            TrigKind::Window => [up, down],
            TrigKind::Timeout | TrigKind::Serial => [None; 2],
        }
    }

    /// `of` the trigger of `setup` for its record `rec`: the hysteresis and the rail are those of
    /// the record. None where the source channel is off: the crossing is on no lane of the read.
    #[cfg_attr(target_os = "none", optimize(size))] // once per read
    pub fn of_record(setup: &Setup, rec: &RecordView, mean: Option<i8>) -> [Option<Edge>; 2] {
        let source = setup.trig_source.index();
        if !setup.ch[source].on {
            return [None; 2];
        }
        let mut trig = setup.trig();
        trig.hyst[source] = rec.hyst;
        Edge::of(&trig, rec.rail.code(), mean)
    }

    /// `self` or `other`, whichever the take `x` crosses nearer its sample `trig`.
    pub fn nearest(self, other: Option<Edge>, x: &[i8], trig: i32) -> Edge {
        let distance = |e: Edge| bracket(x, trig, e).map_or(i32::MAX, |m| (m - trig).abs());
        match other {
            Some(other) if distance(other) < distance(self) => other,
            _ => self,
        }
    }
}

/// Alignment state of one display read: `edge` = Some on the trigger lane's read (it finds the
/// crossing and stores `skip`), None on the other lanes (they use the stored `skip`, else the
/// nominal start).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Align {
    pub edge: Option<Edge>,
    /// Mode Window: the edge in the other direction (`Edge::of`).
    pub other: Option<Edge>,
    /// The trigger lane (0 = CH1, 1 = CH2): the byte of the FIFO word `edge` is on. In SINGLE both
    /// places hold the one channel.
    pub lane: u8,
    pub skip: Option<u16>,
    /// Some = the read is a picture of a held record.
    pub held: Option<HeldTrace>,
}

/// The distance of the level crossing from the trigger sample, in 1/4096 sample: a distance in
/// outputs comes back exactly at its own ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crossing(i16);

/// The place of the trace of a held record in its INTERP pictures (`HeldTrace::skip`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldTrace {
    /// Of the first INTERP picture of the record, 0 if that one does not show the trigger. Every
    /// later picture takes it: looked for in each picture, the trace would jump where the trigger
    /// leaves the screen. None = this is the first picture, which stores it here.
    pub crossing: Option<Crossing>,
    /// The horizontal position is the last one at this end of the record (`Window::pan_end`).
    pub end: Option<RecordEnd>,
}

/// Position (outputs, relative to index `trig`, rounded to the nearest output) where the drawn edge
/// crosses the level of `e`: the edge through the bracket nearest `trig` (x[m - 1] < level <= x[m],
/// falling: mirrored, m within -SPARE + 1 ..= +SPARE of `trig`), measured as the eye sees it: the
/// least-squares line through the drawn columns' mid points within a band around the level (1/4 of
/// the take's extent, at most half the distance to the nearer extreme: a level near a peak keeps
/// the curved part out of the line), its crossing of the level. The column of output o draws the
/// span of the points o - 1 and o (`spans::Style::Vectors`), mid point (y(o - 1) + y(o)) / 2.
/// - The drawn curve: output k (0..ratio) after sample s draws `interp::point` of
///   x[s - LEAD ..= s + TAIL] at phase floor(16 k / ratio), so above ratio 16 it is a staircase
///   (2.5 outputs per phase at ratio 40, the 5 ns/div window).
/// - Why a line fit, not one output: one code of the record is up to ratio / (codes per sample)
///   outputs (a 20 ns edge at 5 ns/div: 36 codes per sample at ratio 40 = 1.1 columns per code) and
///   the staircase steps by ratio / 16 outputs, so the first output at or beyond the level
///   would move by up to 2.5 columns with the edge's phase against the samples; the fit averages
///   the steps and the code rounding.
/// - The fit's columns: contiguous from the bracket (the two columns around the one whose span
///   joins the last output below the level to the first at or above it, always both), each side
///   until the first column outside the band, turning back (the slope's end: a peak inside the band
///   would flatten the line) or one sample (`ratio` outputs) from the bracket; the crossing is kept
///   within them. Cost: <= 2 x ratio + 2 columns x 2 points x 8 taps per trigger-lane read.
#[cfg(test)]
pub fn crossing_out(x: &[i8], trig: i32, e: Edge, ratio: u16) -> Option<i32> {
    Some(crossing_at(x, trig, bracket(x, trig, e)?, e, ratio))
}

/// Drawn value of output `o` of the interpolated take `x` (falling: mirrored; o = 0 is sample m -
/// 1, o = ratio sample m); None outside the take's full 8-tap windows. Never inlined: the fit calls
/// it from three places (flash).
#[inline(never)]
fn drawn_point(x: &[i8], falling: bool, m: i32, ratio: u16, o: i32) -> Option<i32> {
    use crate::interp::{TAPS, phase, point};
    let r = i32::from(ratio);
    let s = m - 1 + o.div_euclid(r);
    if s < LEAD || s + TAIL >= x.len() as i32 {
        return None;
    }
    let mut w: [i8; TAPS] = x[(s - LEAD) as usize..(s + TAIL + 1) as usize].try_into().ok()?;
    if falling {
        w = w.map(i8::saturating_neg);
    }
    Some(i32::from(point(&w, phase(o.rem_euclid(r) as u16, ratio))))
}

/// The sample bracket of `crossing_out`: m with x[m - 1] < level <= x[m] (falling: mirrored)
/// nearest `trig`, within trig - SPARE + 1 ..= trig + SPARE (-3..=+4 samples of it) and the take's
/// full windows.
pub fn bracket(x: &[i8], trig: i32, e: Edge) -> Option<i32> {
    let sg = |v: i8| if e.falling { v.saturating_neg() } else { v };
    let l = i32::from(if e.falling { -e.level } else { e.level });
    let (lo, hi) = (
        (trig - i32::from(SPARE) + 1).max(LEAD + 1),
        (trig + i32::from(SPARE)).min(x.len() as i32 - TAIL),
    );
    let at = |m: i32| {
        lo <= m
            && m <= hi
            && i32::from(sg(x[m as usize - 1])) < l
            && i32::from(sg(x[m as usize])) >= l
    };
    // outward from `trig`, the lower index first at equal distance (the nearest, ties to the lower
    // index: a min-by-distance over the ascending range); a plain loop, not an iterator chain (it
    // takes less flash)
    for d in 0..=i32::from(SPARE) {
        for m in [trig - d, trig + d] {
            if at(m) {
                return Some(m);
            }
        }
    }
    None
}

/// One buffered source take `x` of the INTERP window `win` of record `acq`, aligned for `edge` at
/// `ratio` columns per sample.
#[derive(Clone, Copy)]
pub struct Take<'a> {
    pub x: &'a [i8],
    pub win: &'a Window,
    pub acq: &'a Acq,
    pub ratio: u16,
    pub edge: Edge,
}

/// `skip_of` with the record's phase quality for ETS (hold_ets.rs): `ok` = a crossing found, the
/// skip not clamped to the spare samples' range and the bracket's step >= hold::ETS_MIN_STEP codes.
pub fn phase_of(t: &Take) -> crate::hold::EtsPhase {
    let Take { x, win, acq, ratio, edge } = *t;
    let trig = trig_index(win, acq);
    let m = bracket(x, trig, edge);
    let pos = m.map(|m| crossing_at(x, trig, m, edge, ratio));
    // `skip(pos, win, ratio)` with its unclamped value kept for `ok`
    let raw = i32::from(nominal_skip(win, ratio)) + pos.unwrap_or(0);
    let max = 2 * i32::from(SPARE) * i32::from(ratio);
    let step_ok = m.is_some_and(|m| {
        (i16::from(x[m as usize]) - i16::from(x[m as usize - 1])).abs() >= crate::hold::ETS_MIN_STEP
    });
    let ok = pos.is_some() && (0..=max).contains(&raw) && step_ok;
    let skip = raw.clamp(0, max) as u16;
    crate::hold::EtsPhase { skip, place: skip, ok }
}

/// The stored code `code` of the FPGA gain stage (stored = floor(n x gain / 1024 + 1/2), 1024 =
/// 1.0, gain the signed 12 bit row) as the mean of the ADC codes n it can stand for, in 1/64 code:
/// the mean of n x gain / 1024 over the n in -128..=127 with floor(n x gain / 1024 + 1/2) == code,
/// rounded half up. The second rounding of the stored code (ETS averages stored codes, hold_ets.rs
/// `ets_feed`) is the error this removes. `code << 6` where no such mean exists or is wanted: gain
/// 1024 (identity, also the switch for an acquisition low-pass / high resolution, where the codes
/// are not of this form), gain 0, no such n, and the saturated codes -128 / 127. Pure, two or three
/// divides, no table. The n x gain are exact in i32 (|n x gain| < 2^18).
pub fn code64(code: i8, gain: i16) -> i16 {
    let plain = i16::from(code) << 6;
    if gain == 1024 || gain == 0 || code == -128 || code == 127 {
        return plain;
    }
    // stored == code <=> 1024 code - 512 <= n x gain < 1024 code + 512
    let (lo, hi, g) = (1024 * i32::from(code) - 512, 1024 * i32::from(code) + 512, i32::from(gain));
    let up = |a: i32, b: i32| -(-a).div_euclid(b); // ceil(a / b), b > 0
    let (n0, n1) = if g > 0 {
        (up(lo, g), up(hi, g) - 1)
    } else {
        // n x |g| in (-hi, -lo]
        (up(1 - hi, -g), (-lo).div_euclid(-g))
    };
    let (n0, n1) = (n0.max(-128), n1.min(127));
    if n0 > n1 {
        return plain;
    }
    // mean n = (n0 + n1) / 2: mean of n x gain / 1024 x 64 = (n0 + n1) x gain / 32
    (((n0 + n1) * g + 16).div_euclid(32)) as i16
}

/// Half the taps of `ets_place`'s windowed sinc (16 taps).
const ETS_TAPS: i32 = 8;

/// The ETS placement skip of one record (hold_ets.rs): the level crossing between the bracket
/// samples x[m - 1], x[m] by a 16-tap windowed-sinc interpolation of the source samples (window
/// (1 - (d / 8)^2)^2), placed as the drawn skip places a crossing (`nominal_skip` puts the trigger
/// sample at column 150, + 1 column (a column reaches back to the output before it), minus the
/// crossing's distance before the trigger sample in outputs). The drawn skip's crossing
/// (`crossing_out`, a line fit of the drawn outputs) moves with the phase by the interpolation
/// error: +-2 columns at 0.4 cycle per sample (ratio 40), which smears the ETS bins by +-7 codes of
/// a full-scale 50 MHz sine at 125 MSa/s; this one moves by <= 0.25 column there (host test). None
/// = outside the spare samples' range. The sign of the interpolated (x - level) at t in (0, 1)
/// after x[m - 1] is that of sum_k (-1)^k y[m - 1 + k] w(t - k) / (t - k) (the common factor sin(pi
/// t) / pi > 0 dropped): bisection, 12 steps. Always inlined into its one fw caller `with_place`
/// (cold zone symbol).
#[inline(always)]
pub fn ets_place(t: &Take, trig: i32, m: i32, gain: i16) -> Option<u16> {
    let Take { x, win, ratio, edge: e, .. } = *t;
    let l = if e.falling { f32::from(-e.level) } else { f32::from(e.level) };
    // the 16 taps in code, once (`code64` / 64: the mean of the ADC codes the stored code stands
    // for), NAN = no sample
    let mut taps = [f32::NAN; 2 * ETS_TAPS as usize];
    for (i, tap) in taps.iter_mut().enumerate() {
        let Some(&v) = usize::try_from(m - ETS_TAPS + i as i32).ok().and_then(|j| x.get(j)) else {
            continue;
        };
        let c = f32::from(code64(v, gain)) / 64.0;
        *tap = if e.falling { -c } else { c };
    }
    let g = |t: f32| {
        let mut sum = 0.0f32;
        for k in (1 - ETS_TAPS)..ETS_TAPS + 1 {
            let sv = taps[(k + ETS_TAPS - 1) as usize];
            if sv.is_nan() {
                continue;
            }
            let d = t - k as f32;
            let w = 1.0 - d * d / (ETS_TAPS * ETS_TAPS) as f32;
            let y = (sv - l) * w * w / d;
            sum += if k & 1 == 0 { y } else { -y };
        }
        sum
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..12 {
        let t = 0.5 * (lo + hi);
        if g(t) < 0.0 { lo = t } else { hi = t }
    }
    let before = trig as f32 - (m - 1) as f32 - 0.5 * (lo + hi);
    let v = f32::from(nominal_skip(win, ratio) + 1) - before * f32::from(ratio);
    (v > -0.5 && v < f32::from(2 * SPARE * ratio) + 0.5).then_some((v + 0.5) as u16)
}

/// Leading interpolated outputs to drop: the nominal start (`nominal_skip`) + the crossing's offset
/// in outputs (`crossing_out`), within [0, 2 x SPARE x ratio] (the outputs the spare samples give).
#[cfg(test)]
pub fn skip(pos: Option<i32>, win: &Window, ratio: u16) -> u16 {
    (i32::from(nominal_skip(win, ratio)) + pos.unwrap_or(0))
        .clamp(0, 2 * i32::from(SPARE) * i32::from(ratio)) as u16
}

/// The nominal skip (no crossing found): the window starts SPARE x ratio outputs into the source
/// (the first window sample `win_start`) + the lead `half_span x ratio - win_len / 2` (< ratio)
/// that puts the trigger sample at column 150 (`Window::half_span` rounds the first half's samples
/// up, so the trigger sample alone would sit up to a sample right of it).
#[inline(never)] // one copy
pub fn nominal_skip(win: &Window, ratio: u16) -> u16 {
    let r = u32::from(ratio);
    (u32::from(SPARE) * r + win.half_span() * r - u32::from(win.win_len) / 2) as u16
}

/// Index of the trigger sample (`AcqDerived::trig_sample`) in the INTERP source take of `win` (may
/// lie outside it).
pub fn trig_index(win: &Window, acq: &Acq) -> i32 {
    acq.derive().trig_sample - (win.first() - LEAD - i32::from(SPARE))
}

/// The skip of one buffered source take `x` of `win` (`count` = its pops): aligned for `edge` when
/// the bracket search finds a crossing, else nominal (the caller passes aligned windows only).
#[cfg(test)]
pub fn skip_of(x: &[i8], win: &Window, acq: &Acq, ratio: u16, edge: Edge) -> u16 {
    skip(crossing_out(x, trig_index(win, acq), edge, ratio), win, ratio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timebase::Tb;
    extern crate std;
    use std::vec::Vec;

    /// `code64` equals a brute-force table (the mean of n x gain / 1024 over the n the gain stage
    /// maps to the code, the stored-code rule) for all 256 codes x every gain row fe.rs writes
    /// (`gain & 0xFFF`, signed 12 bit: -2048..2047).
    #[test]
    fn code64_equals_the_brute_force_table_for_every_gain_row() {
        let (mut mapped, mut shifted) = (0u32, 0u32);
        for row in 0..0x1000u16 {
            let gain = ((row << 4) as i16) >> 4;
            let (mut sum, mut cnt) = ([0i64; 256], [0i64; 256]);
            for n in -128i32..=127 {
                // floor(n x gain / 1024 + 1/2) of the 10 bit `scaled`, the stored code only where
                // it is not saturated
                let c = (n * i32::from(gain) + 512).div_euclid(1024);
                if (-128..=127).contains(&c) {
                    sum[(c + 128) as usize] += i64::from(n) * i64::from(gain);
                    cnt[(c + 128) as usize] += 1;
                }
            }
            for code in -128i32..=127 {
                let (s, k) = (sum[(code + 128) as usize], cnt[(code + 128) as usize]);
                let plain = (code as i16) << 6;
                // mean of n x gain / 1024 in 1/64 code, rounded half up: floor(s / (16 k) + 1/2)
                let want = if gain == 1024 || gain == 0 || k == 0 || code == -128 || code == 127 {
                    plain
                } else {
                    (2 * s + 16 * k).div_euclid(32 * k) as i16
                };
                let got = code64(code as i8, gain);
                assert_eq!(got, want, "gain {gain} code {code}");
                mapped += u32::from(k > 0);
                shifted += u32::from(got != plain);
            }
        }
        assert!(
            mapped > 500_000 && shifted > 200_000,
            "the table is not trivial: {mapped} mapped, {shifted} moved"
        );
    }

    /// Gain 1024 (identity), gain 0 and the saturated end codes keep the stored code; every gain
    /// row moves any other code by half a code at most (32/64): each n x gain / 1024 of the mean
    /// lies in [code - 1/2, code + 1/2), so the mean does, and its rounding to 1/64 stays inside.
    /// A calibrated gain reaches a move of at least 1/4 code, so the bound is not met trivially.
    #[test]
    fn code64_keeps_identity_and_end_codes_and_moves_the_others_by_half_a_code_at_most() {
        for c in [-128i8, -1, 0, 5, 126, 127] {
            assert_eq!([code64(c, 1024), code64(c, 0)], [i16::from(c) << 6; 2]);
        }
        assert_eq!([code64(-128, 963), code64(127, 963), code64(127, -963)], [-8192, 8128, 8128]);
        let mut most = 0;
        for g in -2048i16..=2047 {
            for c in -127i8..=126 {
                let d = (code64(c, g) - (i16::from(c) << 6)).abs();
                assert!(d <= 32, "gain {g} code {c}: {d}/64");
                if [963, 955, -963].contains(&g) {
                    most = most.max(d);
                }
            }
        }
        assert!(most >= 16, "the calibrated gains move a code by {most}/64 at most");
    }

    /// 20 MHz sine at 250 MSa/s (12.5 samples per period), amplitude 60 codes, rounded to codes;
    /// phase `ph` samples.
    fn sine(n: usize, ph: f64) -> Vec<i8> {
        (0..n)
            .map(|k| {
                (60.0 * (2.0 * core::f64::consts::PI * (k as f64 - ph) / 12.5).sin()).round() as i8
            })
            .collect()
    }

    /// True rising crossing of `level` of `sine(_, ph)` nearest `near` (samples).
    fn true_crossing(ph: f64, level: f64, near: f64) -> f64 {
        let base = (level / 60.0).asin() * 12.5 / (2.0 * core::f64::consts::PI) + ph;
        base + ((near - base) / 12.5).round() * 12.5
    }

    /// Trigger sample of a record: the FPGA fires on the clock (two samples) holding the first
    /// sample at or above the level; `late` = the trigger sample is the clock's second sample
    /// (worst case for the alignment).
    fn trig_sample(x: &[i8], level: i16, from: usize, late: bool) -> usize {
        let m = (from..x.len()).find(|&m| x[m - 1] < level as i8 && x[m] >= level as i8).unwrap();
        if late { m | 1 } else { m }
    }

    /// The crossing estimate: within one output + 0.1 sample of one output after the true crossing
    /// (a column reaches back to the output before it) for every phase, level, slope and ratio.
    #[test]
    fn crossing_within_an_output() {
        let mut worst = 0f64;
        for ratio in [3u16, 10, 40] {
            for step in 0..200 {
                let ph = f64::from(step) * 12.5 / 200.0;
                for level in [-40i16, -15, 0, 20, 45] {
                    for late in [false, true] {
                        let x = sine(80, ph);
                        let t = trig_sample(&x, level, 30, late);
                        let p = crossing_out(&x, t as i32, Edge { level, falling: false }, ratio)
                            .expect("crossing");
                        let got = t as f64 + f64::from(p - 1) / f64::from(ratio);
                        let err = (got - true_crossing(ph, f64::from(level), t as f64)).abs();
                        worst = worst.max(err - 1.0 / f64::from(ratio));
                        // falling: the mirrored record
                        let xf: Vec<i8> =
                            x.iter().map(|&v| (-i16::from(v)).clamp(-128, 127) as i8).collect();
                        let pf = crossing_out(
                            &xf,
                            t as i32,
                            Edge { level: -level, falling: true },
                            ratio,
                        )
                        .expect("falling crossing");
                        assert_eq!(pf, p, "ph {ph} level {level}");
                    }
                }
            }
        }
        assert!(worst <= 0.1, "worst {worst}");
    }

    /// No crossing of the slope within +-SPARE samples (AUTO free run, a panned trigger) = None,
    /// the nominal skip.
    #[test]
    fn no_crossing_keeps_the_nominal_start() {
        let flat = [10i8; 40];
        assert_eq!(crossing_out(&flat, 20, Edge { level: 0, falling: false }, 20), None);
        let win = Window::new(crate::window::Mode::Interp(20), 0, 300);
        assert_eq!(skip(None, &win, 20), nominal_skip(&win, 20));
        assert_eq!(
            nominal_skip(&win, 20),
            SPARE * 20 + 10,
            "300 outputs = 15 samples, half_span 8: lead 160 - 150 = 10"
        );
        let x = sine(80, 0.0);
        assert_eq!(
            crossing_out(&x, 500, Edge { level: 0, falling: false }, 3),
            None,
            "trigger outside the take"
        );
        let win3 = Window::new(crate::window::Mode::Interp(3), win.first(), win.win_len);
        assert_eq!(skip(Some(-100), &win3, 3), 0);
        assert_eq!(skip(Some(100), &win3, 3), 2 * SPARE * 3);
    }

    /// Placement: `with_place` on a 50 MHz sine at 125 MSa/s (0.4 cycle per sample, +-60 codes,
    /// ratio 40) places the crossing within 0.75 column (0.25 interpolation + 0.5 rounding) of the
    /// exact placement nominal_skip + 1 - frac x ratio at 100 phases, rising and falling; the drawn
    /// skip (`phase_of`) is off by more (the reason for the placement); a non-ok phase stays
    /// non-ok.
    #[test]
    fn with_place_puts_the_sine_crossing_within_a_column() {
        use crate::acq::{Acq, AcqMode, Depth};
        let acq = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        assert_eq!(ratio, 40);
        let ti = f64::from(trig_index(&win, &acq));
        let n = src.win_len as usize;
        let (mut worst, mut worst_drawn) = (0.0f64, 0.0f64);
        for falling in [false, true] {
            let e = Edge { level: 0, falling };
            for i in 0..100 {
                let frac = (f64::from(i) + 0.5) / 100.0;
                let sg = if falling { -1.0 } else { 1.0 };
                let x: Vec<i8> = (0..n)
                    .map(|k| {
                        (sg * 60.0
                            * (2.0 * core::f64::consts::PI * 0.4 * (k as f64 - (ti - frac))).sin())
                        .round() as i8
                    })
                    .collect();
                let p = phase_of(&Take { x: &x, win: &win, acq: &acq, ratio, edge: e });
                assert!(p.ok, "frac {frac}");
                let q = with_place(p, &Take { x: &x, win: &win, acq: &acq, ratio, edge: e }, 1024);
                assert!(q.ok && q.skip == p.skip);
                let exact = f64::from(nominal_skip(&win, ratio) + 1) - frac * f64::from(ratio);
                worst = worst.max((f64::from(q.place) - exact).abs());
                worst_drawn = worst_drawn.max((f64::from(p.skip) - exact).abs());
            }
        }
        assert!(worst <= 0.75, "placement error {worst:.2} columns");
        assert!(worst_drawn > 1.0, "error of the drawn skip {worst_drawn:.2} columns");
        let bad = crate::hold::EtsPhase { skip: 5, place: 5, ok: false };
        assert_eq!(
            with_place(
                bad,
                &Take {
                    x: &[0; 8],
                    win: &win,
                    acq: &acq,
                    ratio,
                    edge: Edge { level: 0, falling: false },
                },
                1024
            ),
            bad
        );
    }

    /// ETS residue histogram: the residue process of an ideal asynchronous sine (27.07 MHz = 125
    /// MHz / (4 + 1/phi) at 125 MSa/s, ratio 40, +-25 codes) through `phase_of` + `with_place`,
    /// 20000 uniform sub-sample phases, Gaussian ADC noise 0 / 0.45 code. The 20 histogram entries
    /// are not equal, because the edge is quantised to codes: at +-25 codes every entry holds 0.5
    /// .. 1.5 of the mean, at +-100 codes 0.85 .. 1.15, so none is near the 4x share at which the
    /// lock rule (`ets_locked`) refuses.
    #[test]
    fn an_asynchronous_sine_spreads_its_residues_over_every_entry() {
        use crate::acq::{Acq, AcqMode, Depth};
        let acq = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        assert_eq!(ratio, 40);
        let (ti, n) = (f64::from(trig_index(&win, &acq)), src.win_len as usize);
        let cyc = 1.0 / (4.0 + 2.0 / (1.0 + 5f64.sqrt()));
        let mut seed = 0x5eed_u64;
        let mut gauss = || {
            let mut u = || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((seed >> 11) as f64 + 0.5) / (1u64 << 53) as f64
            };
            let (a, b) = (u(), u());
            (-2.0 * a.ln()).sqrt() * (2.0 * core::f64::consts::PI * b).cos()
        };
        let e = Edge { level: 0, falling: false };
        for (amp, sig, lo, hi) in
            [(25.0f64, 0.0f64, 0.5, 1.5), (25.0, 0.45, 0.5, 1.5), (100.0, 0.45, 0.85, 1.15)]
        {
            let (np, mut h) = (20000usize, [0u32; 20]);
            for i in 0..np {
                let frac = (i as f64 + 0.5) / np as f64;
                let x: Vec<i8> = (0..n)
                    .map(|k| {
                        (sig * gauss()
                            + amp
                                * (2.0 * core::f64::consts::PI * cyc * (k as f64 - (ti - frac)))
                                    .sin())
                        .round() as i8
                    })
                    .collect();
                let take = Take { x: &x, win: &win, acq: &acq, ratio, edge: e };
                let q = with_place(phase_of(&take), &take, 1024);
                assert!(q.ok, "amp {amp} frac {frac}");
                h[(q.place % ratio) as usize * 20 / ratio as usize] += 1;
            }
            let mean = np as f64 / 20.0;
            let (mn, mx) = (
                f64::from(*h.iter().min().unwrap()) / mean,
                f64::from(*h.iter().max().unwrap()) / mean,
            );
            assert!(mn >= lo && mx <= hi, "amp {amp} noise {sig}: {mn:.2} .. {mx:.2}, {h:?}");
        }
    }

    /// Phase side (`phase_of`): a record has a phase only with a crossing found, the skip unclamped
    /// and a bracket step >= 8 codes; the skip is `skip_of`'s in every case.
    #[test]
    fn phase_of_needs_a_crossing_an_unclamped_skip_and_a_step() {
        use crate::acq::{Acq, AcqMode, Depth};
        let acq = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        let ti = trig_index(&win, &acq);
        let n = src.win_len as usize;
        let e = Edge { level: 0, falling: false };
        // ramp of `slope` codes per sample crossing 0 at ti - frac
        let rec = |slope: f64, at: f64| -> Vec<i8> {
            (0..n).map(|k| (slope * (k as f64 - at)).round().clamp(-100.0, 100.0) as i8).collect()
        };
        let good = rec(30.0, f64::from(ti) - 0.4);
        let p = phase_of(&Take { x: &good, win: &win, acq: &acq, ratio, edge: e });
        assert!(p.ok, "steep crossing near the trigger");
        assert_eq!(p.skip, skip_of(&good, &win, &acq, ratio, e));
        // no crossing (flat record)
        let flat = std::vec![10i8; n];
        assert!(
            !phase_of(&Take { x: &flat, win: &win, acq: &acq, ratio, edge: e }).ok,
            "no crossing"
        );
        // shallow slope: bracket step < 8 codes
        let shallow = rec(5.0, f64::from(ti) - 0.4);
        assert!(crossing_out(&shallow, ti, e, ratio).is_some());
        assert!(
            !phase_of(&Take { x: &shallow, win: &win, acq: &acq, ratio, edge: e }).ok,
            "bracket step 5 codes"
        );
        // a crossing at the far end of the spare range: the skip clamps
        let late = rec(30.0, f64::from(ti) + f64::from(SPARE) - 0.05);
        let pos = crossing_out(&late, ti, e, ratio).expect("crossing within +-SPARE");
        assert!(
            i32::from(nominal_skip(&win, ratio)) + pos > 2 * i32::from(SPARE) * i32::from(ratio),
            "clamped case: pos {pos}"
        );
        assert!(
            !phase_of(&Take { x: &late, win: &win, acq: &acq, ratio, edge: e }).ok,
            "clamped skip"
        );
    }

    /// `bracket` returns the crossing nearest `trig` within the range, ties to the lower index, on
    /// random records, levels, edges and trigger positions, short records included.
    #[test]
    fn bracket_returns_the_crossing_nearest_the_trigger() {
        let nearest = |x: &[i8], trig: i32, e: Edge| -> Option<i32> {
            let sg = |v: i8| if e.falling { v.saturating_neg() } else { v };
            let l = i32::from(if e.falling { -e.level } else { e.level });
            ((trig - i32::from(SPARE) + 1).max(4)
                ..=(trig + i32::from(SPARE)).min(x.len() as i32 - 4))
                .filter(|&m| {
                    i32::from(sg(x[m as usize - 1])) < l && i32::from(sg(x[m as usize])) >= l
                })
                .min_by_key(|&m| (m - trig).abs())
        };
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut found = 0;
        for _ in 0..20000 {
            let n = (rnd() % 24) as usize;
            let x: Vec<i8> = (0..n).map(|_| (rnd() % 9) as i8 - 4).collect();
            let e = Edge { level: (rnd() % 5) as i16 - 2, falling: rnd() & 1 == 1 };
            let trig = (rnd() % 30) as i32 - 3;
            let want = nearest(&x, trig, e);
            found += u32::from(want.is_some());
            assert_eq!(bracket(&x, trig, e), want, "x {x:?} trig {trig} {e:?}");
        }
        assert!(found > 3000, "{found}");
    }

    /// The edge of a trigger setting; relative = mean + level, for a kind without a crossing and a
    /// relative level without a mean none. The thresholds of the other kinds are proved by the
    /// drawn trace (`fpgamap/src/spans.rs`).
    #[test]
    fn edge_of_the_trigger_setting() {
        use crate::acq::{Sweep, TrigQual};
        let t = Trig {
            source: crate::channel::ChannelId::Ch1,
            slope: Slope::Falling,
            sweep: Sweep::Normal,
            relative: false,
            level: 10,
            other_level: 10,
            hyst: [crate::acq::Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: crate::decode::menu::PackedOptions::ZERO,
        };
        let edge = |level, falling| [Some(Edge { level, falling }), None];
        assert_eq!(Edge::of(&t, 127, None), edge(10, true));
        let rel = Trig { relative: true, slope: Slope::Rising, ..t };
        assert_eq!(Edge::of(&rel, 127, Some(-5)), edge(5, false));
        assert_eq!(Edge::of(&rel, 127, None), [None; 2]);
        let kind = |kind| Trig { qual: TrigQual { kind, ..TrigQual::EDGE }, ..rel };
        // back over the lower threshold: 12 codes of hysteresis below mean + level
        assert_eq!(Edge::of(&kind(TrigKind::Pulse), 127, Some(-5)), edge(-7, true));
        for k in [TrigKind::Timeout, TrigKind::Serial] {
            assert_eq!(Edge::of(&kind(k), 127, Some(-5)), [None; 2], "{k:?}");
        }
    }
}
