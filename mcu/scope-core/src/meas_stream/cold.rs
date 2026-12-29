//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::levels::MIN_HYST;
use super::*;

impl Fit {
    /// The crossing relative to k0 (1/256 steps) of the least-squares line through the episode's
    /// samples, in i128 (n < 2^16, `LevelHistogram::MAX_N`: a < 2^60 and the quotient below stays
    /// inside i64 for any b >= 1, level within 2^9 of the mean); None with a slope of the wrong
    /// sign. A function of its own: the long episodes only (slow slopes), off `close`'s straight
    /// line.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline(never)]
    pub(super) fn rel_wide(&self, level: i16, rising: bool) -> Option<i64> {
        let n = i128::from(self.n);
        let a = n * i128::from(self.sxx) - i128::from(self.sx) * i128::from(self.sx);
        let b = n * i128::from(self.sxy) - i128::from(self.sx) * i128::from(self.sy);
        if a <= 0 || (b > 0) != rising || b == 0 {
            return None;
        }
        let s = i128::from(SUB);
        let rel =
            s * i128::from(self.sx) * b + s * (n * i128::from(level) - i128::from(self.sy)) * a;
        // the divisor's sign goes to the dividend: rounded toward 0 either way
        let rel = if b < 0 { -rel } else { rel };
        Some(crate::num::div_i128(rel, n * b.abs()) as i64)
    }
}

/// Noise reaches this hyst (codes x 2) at most: above it every edge is one of the signal. Not
/// derived: 8 codes are the hyst of an amplitude of 160 codes, and the signals the rules below were
/// fitted on have noise of at most 8 codes.
pub(crate) const NOISE_HYST: i16 = 16;
/// The longest high part (1/256 steps) from which on short ones are noise: in a faster signal a
/// long part is one with missed edges, and the short ones are right.
const NOISE_LONGEST: i32 = 12 * SUB32;

/// Times between edges with a relative variance above 1 / 15 (a deviation of 26 % of their mean)
/// are those of noise, or of cycles that noise hides. Derived: a square of 2.3 steps per period,
/// whose edges are 2 or 3 steps apart, must pass (1 / 25). Fitted: 15 itself, on generated sines
/// and squares of 4 to 60 codes amplitude with noise of 1 to 8 codes. With 14 right periods of PEAK
/// records are hidden, with 16 wrong widths are shown.
const EVEN_VARIANCE: u64 = 15;
/// The same for a record with half codes (`Timing::of`), 1 / 36 (a deviation of 17 %). Derived:
/// only that it is stricter, as without the rounding of the middles the edges are more even.
/// Fitted: 36, on the same signals as PEAK records: 26 to 40 show none of their periods wrong, but
/// with 30 and 33 a sine of 100 steps as small as its noise shows a wrong period.
const EVEN_VARIANCE_HALF_CODES: u64 = 36;

/// Widths are alike when their mean is at most 20 / 19 of the shortest one: noise makes short parts
/// at the edges, and a part that holds missed cycles raises the mean. A larger ratio lets widths
/// with missed cycles in them pass. Chosen, not derived: of 20 / 19, 17 / 16, 24 / 23 and 32 / 31
/// on generated records (192 per row; the 38 noise rows of sines and squares, and the sines of 4 to
/// 60 codes with a modulated amplitude or frequency), 20 / 19 is the largest ratio with no wrong
/// width in a noise row and at most 1 wrong in 192 records of any other row; 17 / 16 shows 2 in a
/// row, 24 / 23 and 32 / 31 give back no more right ones. Just above the ratio a right width is
/// hidden: the user sees '-'. The ratio bounds the error, it does not exclude every missed cycle:
/// of many right parts and one long one that holds missed cycles (a sine whose amplitude falls
/// below the hysteresis once), the mean shown is up to 5 % too long. The products stay below 2^24 x
/// 20: they fit i32.
fn alike(widths: Sums, shortest: i32) -> bool {
    widths.sum as i32 * 19 <= shortest * widths.count as i32 * 20
}

/// The mean of the widths in percent of the shortest one. The products stay below 2^24 x 100.
fn stretch(widths: Sums, shortest: i32) -> i32 {
    widths.sum as i32 * 100 / (shortest * widths.count as i32).max(1)
}

/// The mean widths differ by at most 1 / 32 of their sum: each is within 1.6 % of the period from
/// its half. The products stay below 2^24 x 2^16 x 32: they fit i64.
fn equal(high: Sums, low: Sums) -> bool {
    let (h, l) = (high.sum * i64::from(low.count), low.sum * i64::from(high.count));
    (h - l).abs() * 32 <= h + l
}

/// One kind of width alone holds missed cycles when its `stretch` is above that of the other kind
/// by more than this, which moves a duty of 50 % by 2.2 % or more, and the other one is at most
/// `CLEAN_STRETCH`: above it noise makes the short parts, and it adds to both kinds. Fitted, both:
/// on sines of 4 to 60 codes with a modulated amplitude; with 120 in place of 115 three times as
/// many right duties are hidden.
const MISSED_STRETCH: u32 = 11;
const CLEAN_STRETCH: i32 = 115;

impl Thresholds {
    /// Turns the times from `lo10` to `hi90` into those from 10 % to 90 % of the amplitude: at 8
    /// codes the levels are 7 codes apart, not 6.4. Near these levels the time between two of them
    /// grows with their distance to the power 1 on a straight edge, 1.4 on a sine and 2 on the
    /// charging curve of a capacitor. This takes 3/2, to the first order: time x (3 q - 1) / 2, q =
    /// 80 % of the amplitude / distance.
    #[inline(always)]
    fn scale_swings(self, r: &mut TimingResult) {
        // > 0: a tenth of the amplitude or less is cut on each side
        let distance = i32::from(self.hi90 - self.lo10);
        // the numerator is at most 8 x 510
        let factor = (12 * i32::from(self.amp) - 5 * distance) * 0x1_0000 / (10 * distance);
        let scaled = |sum: i64| (i64::from(sum as i32) * i64::from(factor)) >> 16;
        r.rise.sum = scaled(r.rise.sum);
        r.fall.sum = scaled(r.fall.sum);
    }
}

/// The shortest cycle (1/256 steps) of a record whose uneven times may come from its frequency.
/// Derived: with less than two samples per cycle the samples of a sine show a lower frequency; when
/// the frequency varies, their parts still change smoothly, down to a cycle of two steps and up
/// again. 1/16 step: the error of the edges (with 1/32 some of them pass). Not seen: a mean cycle
/// of exactly two or three steps whose shortest cycles the samples miss each time.
const SHORTEST_CYCLE: i32 = 2 * SUB32 + SUB32 / 16;

impl LongHighs {
    /// The parts are uneven because the frequency varies: none jumps (`follow`), high and low ones
    /// are equal on average, and the samples resolve the shortest cycle. Every edge of `r` counts
    /// then, however short its part is: mean period and widths are right.
    fn varies(&self, r: &TimingResult) -> bool {
        self.jumps <= 1
            && self.shortest[1] > SHORTEST_CYCLE - self.shortest[0]
            && equal(r.high, r.low)
    }

    /// Counts the rising edges of the long high parts only, when `r` holds edges made by noise:
    /// there are short high parts, and they do not swing from 10 % to 90 % as those of a pulse
    /// train do (one swing more than long parts is the high part the record ends in).
    /// The widths are then the high and the low time per period between the first and the last of
    /// these edges: at a slow edge noise makes as much high time as low time. A long part longer
    /// than that period holds missed edges; the widths stay those of all parts.
    /// `lv` = the levels `r` was timed with: its rise and fall times are scaled first.
    /// Then judges the times between the edges that count, `squares` = the sum of the squares of
    /// those between all edges: `NoPeriod::Uneven`, and drops the widths that alone hold missed
    /// cycles. The times of a frequency that varies are kept as they are (`varies`): its short high
    /// parts are cycles, not noise.
    // Use: once per record.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn judge_edges(
        &self,
        lv: Thresholds,
        scale: PairMid,
        mut squares: u64,
        r: &mut TimingResult,
    ) {
        lv.scale_swings(r);
        if scale.hyst >= NOISE_HYST || self.varies(r) {
            return;
        }
        if self.longest >= NOISE_LONGEST
            && self.count >= 2
            && r.high.count > self.count
            && r.rise.count <= self.count + 1
        {
            squares = self.squares;
            r.rising = self.count;
            r.first_rise = i64::from(self.first);
            r.last_rise = i64::from(self.last);
            let (span, count) = (self.last - self.first, self.count - 1);
            if i64::from(self.longest) * i64::from(count) <= i64::from(span) {
                let high = self.high_to_last - self.high_to_first;
                r.high = Sums { sum: i64::from(high), count };
                r.low = Sums { sum: i64::from(span - high), count };
            }
        }
        // n x squares = span^2 x (1 + relative variance). The edges of a pulse train or of data are
        // uneven too, but they swing from 10 % to 90 %
        let (span, n) = r.rise_span();
        let square = span * span;
        let even = if scale.shift == 0 { EVEN_VARIANCE_HALF_CODES } else { EVEN_VARIANCE };
        if r.no_period.is_none()
            && u64::from(r.rise.count) * 4 < u64::from(r.rising) * 3
            && n * squares - square > square / even
        {
            r.no_period = Some(NoPeriod::Uneven {
                high_alike: alike(r.high, self.shortest[1]),
                low_alike: alike(r.low, self.shortest[0]),
            });
            let high = stretch(r.high, self.shortest[1]);
            let low = stretch(r.low, self.shortest[0]);
            if high.min(low) <= CLEAN_STRETCH && high.abs_diff(low) > MISSED_STRETCH {
                *(if high > low { &mut r.high } else { &mut r.low }) = Sums::default();
            }
        }
    }
}

/// The code that stands for the middle of a (min, max) pair: (min + max - `offset`) >> `shift`.
/// With `shift` 0 (a small signal, `Timing::of`) half codes are kept. `mid` and `hyst` are the
/// levels of the record in codes x 2, for the pairs themselves (`PairEdges`).
#[derive(Clone, Copy, Debug)]
pub(super) struct PairMid {
    pub(super) offset: i16,
    pub(super) shift: u8,
    pub(super) mid: i16,
    pub(super) hyst: i16,
}

/// The span (codes) of a PEAK record below which `Timing` keeps the half codes of the middles.
/// Derived: rounded down, a middle is a quarter of a code low on average, which moves the edges of
/// a sine of 4 codes by 2 % of its period, those of one of 16 codes (a span of 32) by 0.5 %; up to
/// 128 the code fits i8. Chosen, not fitted: that 0.5 % is little enough.
const HALF_CODE_SPAN: u8 = 32;

impl Timing {
    /// The timing of the record with these levels, None for a flat one. `pairs` = a PEAK record
    /// (AcqDerived::peak_active): the read gets (min, max) pairs (low lane, then high lane), which
    /// as plain samples alternate between the band edges and give a bogus rising crossing inside
    /// every falling edge pair (max of the pair before above mid, min of the edge pair below, its
    /// max above, the next min below). Each pair is read as (m, m) instead, m = its middle
    /// (`PairMid`): one sample per half pair at the nominal rate, the levels (read 0) unchanged.
    /// The pairs are aligned: the measure take reads from record sample 0 (take::record_window) and
    /// a pair split across two `add` calls is joined (`pair_min`).
    // Use: once per measure read.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn of(levels: &SignalLevels, pairs: bool) -> Option<Timing> {
        let record_lv = Thresholds::of(levels)?;
        let half_codes = pairs && levels.pkpk() < HALF_CODE_SPAN;
        // min + max is twice the middle: about the middle of the span it fits i8
        let (offset, scale) =
            if half_codes { (i16::from(levels.min) + i16::from(levels.max), 2) } else { (0, 1) };
        let lv = Thresholds {
            lo10: (record_lv.lo10 - offset) * scale,
            mid: (record_lv.mid - offset) * scale,
            hi90: (record_lv.hi90 - offset) * scale,
            amp: record_lv.amp * scale,
            hyst: record_lv.hyst * scale,
            fit: record_lv.fit * scale,
        };
        let mut t = Timing::new(lv);
        t.pairs = pairs;
        t.pair_mid = PairMid {
            offset,
            shift: u8::from(!half_codes),
            mid: record_lv.mid,
            hyst: record_lv.hyst,
        };
        Some(t)
    }
}

impl MissedCycles {
    /// Upper bound of the period (steps) in a record of `n` steps: a period holds a crossed pair or
    /// more, and two of its distances leave room for one whose crossings fall between pairs.
    pub fn longest_period(self, n: u32) -> u32 {
        2 * n / u32::from(self.crossed.max(1))
    }
}

impl PairEdges {
    /// The verdict on a record of `end` steps with the edges `r`. A part can be missing only when
    /// it is shorter than 4 steps, and one that is found then reads 6 steps at most (three pairs).
    /// So a part missed between long ones is a glitch or noise at a slow edge, and the edges are
    /// those of the signal. When high and low parts are both that short, the parts found can be
    /// long ones made of several: then a third of the pairs or more are crossed.
    // Use: once per record.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn missed(&self, r: &TimingResult, end: i32) -> Option<MissedCycles> {
        let short = |widths: Sums| widths.mean().map(|w| w <= 6 * SUB);
        let (high, low) = (short(r.high), short(r.low));
        let short = high == Some(true) || low == Some(true) || high.is_none() && low.is_none();
        let crossed = i32::from(self.crossed);
        if !self.lost || !(short || crossed * 6 >= end) {
            return None;
        }
        // four times the mean distance of the crossed pairs; with 4 or fewer that is the whole
        // record, which every first / last fits (one short pulse in a record at rest), so they
        // prove nothing about the record
        let gap = 4 * end / crossed.max(1);
        let throughout = gap < end && self.first.max(end - self.last) <= gap;
        Some(MissedCycles { crossed: self.crossed, throughout })
    }
}

/// A code holds 1 / REST of the samples or more: a level a signal rests at. The outermost code of a
/// sine of 4 codes holds a quarter, a code 2 codes off the middle of noise of 1 code 1 / 16.
const REST: u32 = 8;

impl LevelHistogram {
    /// Top and base (bins) of a low record `lo..=hi` without a plateau. One noise code is a large
    /// part of its height: it moves the middle, and with the hysteresis of `Thresholds::of` the
    /// signal then misses a threshold. So the outer codes that together hold less than `need`, the
    /// noise share, are no level. A pulse that holds more keeps its top, also if spread over two
    /// codes.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline(never)] // else a part of the hot caller
    pub(super) fn low_levels(&self, lo: usize, hi: usize, need: u32) -> (usize, usize) {
        let (top, base) =
            (self.outer_level(hi as u8, -1, need), self.outer_level(lo as u8, 1, need));
        // Levels closer than both thresholds would leave only the noise to cross them. Noise thins
        // out to both sides; a signal rests at one of its levels at least.
        let apart = top >= base + MIN_HYST as usize;
        let rests = u32::from(self.hist[top].max(self.hist[base])) >= self.n / REST;
        if apart && rests { (top, base) } else { (hi, lo) }
    }

    /// The first bin from `bin` inward up to which `need` samples lie; the record holds as many.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline(never)] // one copy for both ends
    fn outer_level(&self, mut bin: u8, inward: i8, need: u32) -> usize {
        let mut held = u32::from(self.hist[usize::from(bin)]);
        while held < need {
            bin = bin.wrapping_add_signed(inward);
            held += u32::from(self.hist[usize::from(bin)]);
        }
        usize::from(bin)
    }
}
