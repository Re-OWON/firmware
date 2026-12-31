//! Measurement of a held record by the MCU: the record streams through in the order of the samples
//! (`add`), without a copy, and every result is a pure function of the record.
//!
//! Read 0, `LevelHistogram`: histogram -> extremes, sums, top, base and thresholds. Read 1,
//! `Timing`: mid crossings with hysteresis (edges, widths) and 10 % / 90 % crossings (rise and fall
//! times). Times are in 1/256 of a step (`SUB`), interpolated between the two samples around the
//! level. Amplitudes are ADC codes relative to the screen centre, 1 code = 1 pixel.

/// 1/256 step units per step.
pub const SUB: i64 = 256;
/// `SUB` for the 32-bit times of `Timing` (a read has at most 65535 samples: k x 256 < 2^24).
const SUB32: i32 = SUB as i32;
/// Read 0: sample codes, level histogram, sums and thresholds (see `levels.rs`).
mod levels;
pub use levels::*;

pub(crate) mod cold;
use cold::PairMid;
/// The parts between the edges, counted per edge.
mod long_highs;
use long_highs::{LongHighs, square};
/// The result of read 1 and what can be told from it.
mod result;
pub use result::{MissedCycles, NoPeriod, TimingResult};
/// The band samples of the line fits.
mod episode;
use episode::{Acc, Episode};
/// Noise without a signal in a small record.
mod white;
use white::WhiteNoise;

/// Band samples of one edge for a least-squares line fit (the last mid crossing alone jitters by
/// noise / slope, +-2..8 steps per period on a 1250-step sine / ramp). The episode starts at the
/// last sample on the far side of the fit band (mid -+ fit) and ends at the first sample beyond its
/// near side (the edge is confirmed earlier at mid +- hyst and held pending until then). An edge of
/// a cycle that turns back inside the fit band has no such episode of its own: `Timing::close`
/// takes its interpolated mid crossing.
#[derive(Clone, Copy, Debug, Default)]
struct Fit {
    k0: i64,
    n: i64,
    sx: i64,
    sy: i64,
    sxx: i64,
    sxy: i64,
}

/// Fewer band samples than this (a sharp edge) -> the interpolated mid crossing.
const FIT_MIN: i64 = 4;

impl Fit {
    /// Time (1/256 steps) where the fitted line crosses `level`, clamped to the episode [k0, k];
    /// None below FIT_MIN samples or with a slope of the wrong sign.
    fn cross(&self, level: i16, rising: bool, k: i64) -> Option<i64> {
        if self.n < FIT_MIN {
            return None;
        }
        let rel = if self.small(level) {
            self.rel_small(level, rising)?
        } else {
            self.rel_wide(level, rising)?
        };
        Some((self.k0 * SUB + rel).clamp(self.k0 * SUB, k * SUB))
    }

    /// The sums are small enough for `rel_small`: 0 <= n < 2^9, 0 <= sx < 2^17,
    /// 0 <= sxx < 2^26, |sy| < 2^18, |sxy| < 2^25, |level| <= 2^8 (a negative n / sx / sxx is huge
    /// as u64). An episode of < 512 steps with 8-bit codes x 2 meets it (sx <= 511 * 512 / 2, sxx
    /// <= 511 * 512 * 1023 / 6); the 10 kHz sine at 1 us per pop has ~10.
    #[inline(always)]
    fn small(&self, level: i16) -> bool {
        let over = (self.n as u64 >> 9)
            | (self.sx as u64 >> 17)
            | (self.sxx as u64 >> 26)
            | (self.sy.unsigned_abs() >> 18)
            | (self.sxy.unsigned_abs() >> 25);
        over == 0 && level.unsigned_abs() <= 256
    }

    /// `rel_wide` in i64, exact under `small`: a <= n sxx < 2^35, |b| <= n |sxy| + sx |sy| < 2^34 +
    /// 2^35, |SUB sx b| < 2^61, |n level - sy| < 2^17 + 2^18, |SUB (n level - sy) a| < 2^62: the
    /// numerator stays below 2^63 (fit_cross_small_equals_wide). One 64-bit divide instead of the
    /// i128 products and divide (library calls on the M4).
    #[inline(always)]
    fn rel_small(&self, level: i16, rising: bool) -> Option<i64> {
        let n = self.n;
        let a = n * self.sxx - self.sx * self.sx;
        let b = n * self.sxy - self.sx * self.sy;
        if a <= 0 || (b > 0) != rising || b == 0 {
            return None;
        }
        Some((SUB * self.sx * b + SUB * (n * i64::from(level) - self.sy) * a) / (n * b))
    }
}

/// One edge direction's state. The falling edge is timed as the rising edge of the negated codes
/// and levels (`toward`, `Thresholds::toward`), so `Timing::sample` writes the edge logic once;
/// index `rising as usize`.
#[derive(Clone, Copy, Debug, Default)]
struct Dir {
    /// Last mid crossing in this direction (1/256 steps).
    mid: Option<i32>,
    /// Last start-level crossing (10 % rising, 90 % falling), cleared when the opposite state is
    /// entered.
    start: Option<i32>,
    /// This edge's fit episode start (Acc snapshot).
    ep: Episode,
    /// Confirmed edge waiting for the end of its fit episode: the mid-crossing fallback time (1/256
    /// steps).
    pend: Option<i32>,
}

/// `v` as seen by one edge direction: rising as is, falling negated.
#[inline(always)]
fn toward(rising: bool, v: i16) -> i16 {
    if rising { v } else { -v }
}

/// The crossings inside the pairs of a PEAK record. A pair that reaches both ends of
/// mid +- hyst / 2 (a crossed pair) holds at least one edge, while its middle m names one state at
/// most.
/// Half of hyst: in a signal of few codes the peak in a pair can stay below hyst. So from one
/// uncrossed pair with a state to the next, the states of m change at least as often as there are
/// crossed pairs, or a part of the signal is missing between the edges.
#[derive(Clone, Copy, Debug, Default)]
struct PairEdges {
    /// The state of the last m beyond mid +- hyst (true = high).
    high: Option<bool>,
    /// Crossed pairs less changes of the state since the last uncrossed pair with a state.
    open: u8,
    lost: bool,
    crossed: u16,
    /// First and last crossed pair (its first step).
    first: i32,
    last: i32,
}

impl PairEdges {
    /// The pair (`lo`, `hi`) with the middle `m` at step `k` (levels and codes x 2).
    #[inline(always)]
    fn add(&mut self, lv: PairMid, k: i32, [lo, m, hi]: [i16; 3]) {
        let (below, above) = (lv.mid - lv.hyst, lv.mid + lv.hyst);
        let crossed = lo <= lv.mid - lv.hyst / 2 && hi >= lv.mid + lv.hyst / 2;
        let state = if m >= above {
            Some(true)
        } else if m <= below {
            Some(false)
        } else {
            None
        };
        if crossed {
            if self.crossed == 0 {
                self.first = k;
            }
            self.last = k;
            self.crossed += 1;
            self.open += 1;
        }
        if state.is_some() && state != self.high {
            // the first state of the record: the edge before it has no counterpart
            self.open = if self.high.is_some() { self.open.saturating_sub(1) } else { 0 };
            self.high = state;
        }
        if self.open >= 2 {
            self.lost = true;
            self.open = 1;
        }
        if !crossed && state.is_some() {
            self.lost |= self.open > 0;
            self.open = 0;
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    lv: Thresholds,
    k: i32,
    prev: i16,
    /// None until the first sample; true = high (above mid + hyst seen last), false = low.
    high: Option<bool>,
    last_edge: Option<i32>,
    /// In-band sums of both edges' fits (Acc); per-direction crossings, episode start and pending
    /// edge (Dir).
    acc: Acc,
    dirs: [Dir; 2],
    r: TimingResult,
    /// PEAK record (AcqDerived::peak_active): every (min, max) pair is timed as (m, m), m = its
    /// middle in the scale `pair_mid`, which `lv` has too.
    /// `pair_min` = the pair's first code when a chunk ended inside a pair (`add_pairs`).
    pairs: bool,
    pair_mid: PairMid,
    pair_min: Option<i16>,
    pair_edges: PairEdges,
    long_highs: LongHighs,
    /// Sum of the squares of the times between the rising edges, all of them.
    squares: u64,
    /// `zone_thresholds(lv)`: the zone fast path of `add_samples`.
    th: [i16; 7],
    /// For a record of a few codes: is it noise alone? (`Timing::of`)
    white: Option<WhiteNoise>,
}

/// Codes per `add_pairs` stage (stack, u8 codes; Timing::add of a PEAK record).
const PAIR_STAGE: usize = 64;

/// The zone thresholds of `lv`, ascending (equal ones stay): the 10 / 90 % levels, mid, mid +-
/// hyst, mid +- fit. Every level `Timing::sample` compares a sample with is one of them
/// (`zone_bounds`).
fn zone_thresholds(lv: &Thresholds) -> [i16; 7] {
    let mut th = [
        lv.lo10,
        lv.mid - lv.fit,
        lv.mid - lv.hyst,
        lv.mid,
        lv.mid + lv.hyst,
        lv.mid + lv.fit,
        lv.hi90,
    ];
    // insertion sort (in order already unless the amplitude is a few codes: hyst / fit have a
    // floor)
    for i in 1..th.len() {
        let (t, mut j) = (th[i], i);
        while j > 0 && th[j - 1] > t {
            th[j] = th[j - 1];
            j -= 1;
        }
        th[j] = t;
    }
    th
}

/// Inclusive value range of the zone of `a` among the ascending thresholds `th`: (a, a) when `a`
/// equals one, else the open interval between the nearest threshold below and above (Timing::add
/// zone fast path). One scan up to the first threshold >= a (sorted thresholds need no second scan;
/// zone_bounds_equals_reference).
#[inline(always)]
fn zone_bounds(th: &[i16; 7], a: i16) -> (i16, i16) {
    // thresholds below a, counted without a branch (7 x load, compare, conditional add: no loop at
    // opt-level "s")
    let below = |t: i16| usize::from(t < a);
    let i = below(th[0])
        + below(th[1])
        + below(th[2])
        + below(th[3])
        + below(th[4])
        + below(th[5])
        + below(th[6]);
    if i < th.len() && th[i] == a {
        return (a, a);
    }
    (if i > 0 { th[i - 1] + 1 } else { i16::MIN }, if i < th.len() { th[i] - 1 } else { i16::MAX })
}

/// Samples at the start of `rest` inside the zone lo ..= lo + span (`add_samples` far-zone run: no
/// fit sums). A function of its own: inlined into `add_samples` the scan keeps its pointer on the
/// stack.
#[inline(never)]
fn run_len(rest: &[u8], lo: i32, span: u32) -> usize {
    rest.iter().position(|&p| (i32::from(v2(p as i8)) - lo) as u32 > span).unwrap_or(rest.len())
}

impl Timing {
    pub fn new(lv: Thresholds) -> Timing {
        Timing {
            lv,
            k: 0,
            prev: 0,
            high: None,
            last_edge: None,
            acc: Acc::default(),
            dirs: [Dir::default(), Dir::default()],
            r: TimingResult::default(),
            pairs: false,
            pair_mid: PairMid { offset: 0, shift: 1, mid: lv.mid, hyst: lv.hyst },
            pair_min: None,
            pair_edges: PairEdges::default(),
            long_highs: LongHighs { shortest: [i32::MAX; 2], ..LongHighs::default() },
            squares: 0,
            th: zone_thresholds(&lv),
            white: None,
        }
    }

    /// `new` for a record that may be one of pairs, their middles in whole codes (`Timing::of`).
    #[cfg(test)]
    fn with_pairs(lv: Thresholds, pairs: bool) -> Timing {
        Timing { pairs, ..Timing::new(lv) }
    }

    /// Crossing of `level` between samples k-1 (a) and k (b), 1/256 steps.
    fn cross(&self, a: i16, b: i16, level: i16) -> i32 {
        (self.k - 1) * SUB32 + i32::from(level - a) * SUB32 / i32::from(b - a)
    }

    pub fn add(&mut self, pops: &[u8]) {
        if let Some(white) = &mut self.white {
            white.add(pops);
        }
        if self.pairs {
            self.add_pairs(pops);
        } else {
            self.add_samples(pops);
        }
    }

    /// PEAK: the pairs of `pops` as (m, m) through `add_samples` (u8 codes, the fw's one instance),
    /// PAIR_STAGE codes at a time; an odd end keeps its min for the next call.
    // Hot like add_samples (fw/memory.x: no cold pattern): the per-pop loop of every PEAK Timing
    // measure, too slow from slow flash. Own frame: the stage stays off add's caller. The pair loop
    // holds no state across pops (a pair left open by the call before is closed first, an odd last
    // pop kept after): 2 loads, the mid, 2 stores per pair. `add_samples` is chunk-invariant
    // (chunk_invariant), so the stage cuts are free.
    #[inline(never)]
    // hot per-sample path, instantiated in fw (fw crate at "z")
    #[cfg_attr(target_os = "none", optimize(speed))]
    #[expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "each chunk is one lo / hi pair, read by index; the odd last pop it leaves out is kept after the loop"
    )]
    fn add_pairs(&mut self, pops: &[u8]) {
        let scale = self.pair_mid;
        let PairMid { offset, shift, .. } = scale;
        let mut pops = pops;
        if let Some(lo) = self.pair_min {
            let Some((&p, rest)) = pops.split_first() else { return };
            self.pair_min = None;
            self.add_pairs(&[lo as i8 as u8, p]);
            pops = rest;
        }
        let mut stage = [0u8; PAIR_STAGE];
        for chunk in pops.chunks(PAIR_STAGE) {
            let mut k = self.k;
            for (d, pair) in stage.as_chunks_mut::<2>().0.iter_mut().zip(chunk.chunks_exact(2)) {
                let (lo, hi) = (i16::from(pair[0] as i8), i16::from(pair[1] as i8));
                let m2 = lo + hi;
                self.pair_edges.add(scale, k, [2 * lo, m2, 2 * hi]);
                k += 2;
                *d = [((m2 - offset) >> shift) as i8 as u8; 2];
            }
            self.add_samples(&stage[..chunk.len() & !1]);
            if chunk.len() & 1 == 1 {
                self.pair_min = Some(i16::from(chunk[chunk.len() - 1] as i8));
            }
        }
    }

    // hot per-sample path, instantiated in fw (fw crate at "z")
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn add_samples(&mut self, pops: &[u8]) {
        // Zone fast path: a sample in the same zone as the previous one (`zone_bounds`:
        // strictly between the same two thresholds, or equal to the same one) meeting no pending
        // close changes no crossing, close or hysteresis state in `sample`; it only advances k /
        // prev, resets a fit episode (n == 0 after the first, so only k0 moves) or pushes both fits
        // inside the band. Bit-exact vs `sample` alone (zone_skip_equals_sample, golden hash).
        // Pending edges: every close threshold (mid +- fit, mid +- hyst) is in `th`, so a same-zone
        // sample meets a close condition iff `a` does; the run is taken when `a` meets none of a
        // pending edge's.
        let (lv, th) = (self.lv, self.th);
        let mut i = 0;
        while i < pops.len() {
            let a = self.prev;
            if self.k > 0 && !self.pending_ends::<true>(lv, a) && !self.pending_ends::<false>(lv, a)
            {
                let (lo, hi) = zone_bounds(&th, a);
                let (far_up, far_down) = (Self::far::<true>(lv, a), Self::far::<false>(lv, a));
                let push = !far_up && !far_down;
                // the run of samples in a's zone, as two specialised loops (one loop with both
                // pushes inlined spills its state to the stack, even without a push) out of the
                // zone as one unsigned compare, (v - lo) as u32 > hi - lo (a v below lo wraps to a
                // huge value; hi - lo <= 65535): per sample a load, a subtract, a compare (two
                // signed compares against i16 bounds take more)
                let rest = &pops[i..];
                let (lo32, span) = (i32::from(lo), (i32::from(hi) - i32::from(lo)) as u32);
                let out = |p: u8| (i32::from(v2(p as i8)) - lo32) as u32 > span;
                let m = if push {
                    // inside the band both fits get the same samples: run-local sums, added once
                    // (Acc::push_run);
                    // |v| <= 256 and m < 2^16 (`LevelHistogram::MAX_N` = u16::MAX) keep sv in i32;
                    // j * v = i32 x i32 -> i64 (SMLAL)
                    let (mut m, mut sv, mut sjv) = (0i32, 0i32, 0i64);
                    for &p in rest {
                        let v = i32::from(v2(p as i8));
                        if out(p) {
                            break;
                        }
                        sv += v;
                        sjv += i64::from(m) * i64::from(v);
                        m += 1;
                    }
                    if m > 0 {
                        self.acc.push_run(self.k, m, sv, sjv);
                    }
                    m as usize
                } else {
                    run_len(rest, lo32, span)
                };
                if m > 0 {
                    let k = self.k + m as i32;
                    if far_up {
                        self.dirs[1].ep.reset(k - 1, &self.acc);
                    }
                    if far_down {
                        self.dirs[0].ep.reset(k - 1, &self.acc);
                    }
                    self.k = k;
                    self.prev = v2(rest[m - 1] as i8);
                    i += m;
                }
                if i == pops.len() {
                    break;
                }
            }
            self.sample(lv, v2(pops[i] as i8));
            i += 1;
        }
    }

    /// One sample through the full edge / fit logic, per direction (`Thresholds::toward`, index
    /// `rising as usize`). Each step runs the rising direction first, then the falling one
    /// (golden_hash_levels_timing holds this order). The direction is a const generic (`R`) of the
    /// per-direction helpers, so each one compiles straight-line with its direction folded; a
    /// runtime `for rising in [true, false]` stays a loop at opt-level "s" with the per-direction
    /// levels and state indexed through the stack, which costs loads in every sample.
    #[inline(always)]
    fn sample(&mut self, lv: Thresholds, v: i16) {
        // a pending edge is timed when its fit episode ends: beyond the fit band, or the opposite
        // edge confirmed
        if self.pending_ends::<true>(lv, v) {
            self.close(true, v);
        }
        if self.pending_ends::<false>(lv, v) {
            self.close(false, v);
        }
        // band episodes of the line fit (Fit): restart on the far side, collect inside the band
        // (both fits push the same in-band samples: one Acc push)
        let far_up = self.reset_if_far::<true>(lv, v);
        let far_down = self.reset_if_far::<false>(lv, v);
        if !far_up && !far_down {
            self.acc.push(self.k, v);
        }
        // the state v is in beyond mid +- hyst (high = rising), the rising side first as an if /
        // else if
        if self.k == 0 {
            self.high = if Self::beyond::<true>(lv, v) {
                Some(true)
            } else if Self::beyond::<false>(lv, v) {
                Some(false)
            } else {
                None
            };
        } else {
            let a = self.prev;
            self.crossings::<true>(lv, a, v);
            self.crossings::<false>(lv, a, v);
            // hysteresis confirm of the state v enters; from the opposite state that edge pends
            // (fallback: its mid crossing)
            if Self::beyond::<true>(lv, v) && self.high != Some(true) {
                self.confirm::<true>();
            } else if Self::beyond::<false>(lv, v) && self.high != Some(false) {
                self.confirm::<false>();
            }
        }
        self.prev = v;
        self.k += 1;
    }

    /// Direction `R`'s edge pends and `v` ends its fit episode (`Thresholds::ends_fit` in that
    /// direction's frame).
    #[inline(always)]
    fn pending_ends<const R: bool>(&self, lv: Thresholds, v: i16) -> bool {
        self.dirs[usize::from(R)].pend.is_some() && lv.toward(R).ends_fit(toward(R, v))
    }

    /// `v` is on the far side of direction `R`'s fit band (`Thresholds::far`).
    #[inline(always)]
    fn far<const R: bool>(lv: Thresholds, v: i16) -> bool {
        lv.toward(R).far(toward(R, v))
    }

    /// Restarts direction `R`'s fit episode when `v` is on its far side; true = it was.
    #[inline(always)]
    fn reset_if_far<const R: bool>(&mut self, lv: Thresholds, v: i16) -> bool {
        let far = Self::far::<R>(lv, v);
        if far {
            self.dirs[usize::from(R)].ep.reset(self.k, &self.acc);
        }
        far
    }

    /// `v` is beyond mid + hyst in direction `R`'s frame (high for rising, low for falling).
    #[inline(always)]
    fn beyond<const R: bool>(lv: Thresholds, v: i16) -> bool {
        toward(R, v) >= lv.toward(R).mid + lv.hyst
    }

    /// Direction `R`'s mid / start / end level crossings of the step prev `a` -> `x` (a < x in that
    /// frame holds for one direction at most).
    #[inline(always)]
    fn crossings<const R: bool>(&mut self, lv: Thresholds, a: i16, x: i16) {
        let (i, l, a, x) = (usize::from(R), lv.toward(R), toward(R, a), toward(R, x));
        if a < x {
            if a < l.mid && x >= l.mid {
                self.dirs[i].mid = Some(self.cross(a, x, l.mid));
            }
            if a < l.lo10 && x >= l.lo10 {
                self.dirs[i].start = Some(self.cross(a, x, l.lo10));
            }
            if a < l.hi90 && x >= l.hi90 {
                // the last start-level crossing (cleared when the opposite state is entered)
                if let Some(t0) = self.dirs[i].start.take() {
                    let t1 = self.cross(a, x, l.hi90);
                    let sums = if R { &mut self.r.rise } else { &mut self.r.fall };
                    sums.push(i64::from(t1 - t0));
                }
            }
        }
    }

    /// Hysteresis confirm of direction `R`'s state: from the opposite state its edge pends
    /// (fallback: its mid crossing).
    #[inline(always)]
    fn confirm<const R: bool>(&mut self) {
        let i = usize::from(R);
        if let (Some(t), Some(_)) = (self.dirs[i].mid, self.high) {
            self.dirs[i].pend = Some(t);
        }
        self.high = Some(R);
        self.dirs[1 - i].start = None;
    }

    /// Times the pending edge that ends at the sample `v` and records it: from its fit episode, or
    /// at its last mid crossing when that episode also holds samples of another edge. It does when
    /// the opposite edge ends it (the signal turned back inside the fit band), and when it began
    /// before the edge recorded last (no far-side sample since). So no edge is recorded before the
    /// one it follows, and no width is negative.
    fn close(&mut self, rising: bool, v: i16) {
        let d = &mut self.dirs[usize::from(rising)];
        let (pend, ep) = (d.pend.take(), d.ep);
        let fit = ep.fit(&self.acc);
        if let Some(t) = pend {
            let own = !self.lv.toward(rising).opposite(toward(rising, v))
                && self.last_edge.is_none_or(|t0| ep.k0 * SUB32 >= t0);
            let line = if own { fit.cross(self.lv.mid, rising, i64::from(self.k)) } else { None };
            // the line's crossing lies in [k0, k] x SUB (clamped): it fits i32
            self.edge(rising, line.map_or(t, |t| t as i32));
        }
    }

    fn edge(&mut self, rising: bool, t: i32) {
        if let Some(t0) = self.last_edge {
            debug_assert!(t >= t0, "an edge before the one it follows (see close)");
            let width = t - t0;
            self.long_highs.follow(width);
            if rising {
                self.r.low.push(i64::from(width));
                self.long_highs.shortest[0] = self.long_highs.shortest[0].min(width);
            } else {
                self.long_highs.add(t0, width, self.r.high.sum as i32);
                self.r.high.push(i64::from(width));
            }
        }
        if rising {
            if self.r.rising == 0 {
                self.r.first_rise = i64::from(t);
            } else {
                self.squares += square(t - self.r.last_rise as i32);
            }
            self.r.last_rise = i64::from(t);
            self.r.rising += 1;
        }
        self.last_edge = Some(t);
    }

    /// Result so far; an edge still pending at the record end is timed from its partial fit
    /// episode. Noise alone has no edges.
    pub fn finish(mut self) -> TimingResult {
        if self.white.is_some_and(|white| white.is_all()) {
            return TimingResult::default();
        }
        // at most one edge is pending (an opposite confirm closes the other first)
        self.close(true, self.prev);
        self.close(false, self.prev);
        // judged by the widths of all parts, those of noise too
        self.r.no_period = self.pair_edges.missed(&self.r, self.k).map(NoPeriod::Missed);
        let ends = [self.last_edge.unwrap_or(0), self.k];
        self.long_highs.judge_edges(self.lv, self.pair_mid, self.squares, ends, &mut self.r);
        self.r
    }
}

#[cfg(test)]
mod tests;
