//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Fit {
    /// The crossing relative to k0 (1/256 steps) of the least-squares line through the episode's
    /// samples, in i128 (k, n <= 2^20: sxx <= 2^60); None with a slope of the wrong sign. A
    /// function of its own: the long episodes only (slow slopes), off `close`'s straight line.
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

/// Noise reaches this hyst (codes x 2) at most: above it every edge is one of the signal.
const NOISE_HYST: i16 = 16;
/// The longest high part (1/256 steps) from which on short ones are noise: in a faster signal a
/// long part is one with missed edges, and the short ones are right.
const NOISE_LONGEST: i32 = 12 * SUB32;

/// Times between edges with a relative variance above 1 / 15 (a deviation of 26 % of their mean)
/// are those of noise, or of cycles that noise hides. Below, a square of 2.3 steps per period
/// passes, whose edges are 2 or 3 steps apart.
const EVEN_VARIANCE: u64 = 15;

impl LongHighs {
    /// Counts the rising edges of the long high parts only, when `r` holds edges made by noise:
    /// there are short high parts, and they do not swing from 10 % to 90 % as those of a pulse
    /// train do (one swing more than long parts is the high part the record ends in).
    /// The widths are then the high and the low time per period between the first and the last of
    /// these edges: at a slow edge noise makes as much high time as low time. A long part longer
    /// than that period holds missed edges; the widths stay those of all parts.
    /// Then judges the times between the edges that count, `squares` = the sum of the squares of
    /// those between all edges: `NoPeriod::Uneven`.
    // Use: once per record.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn judge_edges(&self, hyst: i16, mut squares: u64, r: &mut TimingResult) {
        if hyst >= NOISE_HYST {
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
            if self.longest * count as i32 <= span {
                let high = self.high_to_last - self.high_to_first;
                r.high = Sums { sum: i64::from(high), count };
                r.low = Sums { sum: i64::from(span - high), count };
            }
        }
        // n x squares = span^2 x (1 + relative variance). The edges of a pulse train or of data
        // are uneven too, but they swing from 10 % to 90 %
        let (span, n) = r.rise_span();
        if r.no_period.is_none()
            && u64::from(r.rise.count) * 4 < u64::from(r.rising) * 3
            && squares / 16 * n * EVEN_VARIANCE > span * span / 16 * (EVEN_VARIANCE + 1)
        {
            r.no_period = Some(NoPeriod::Uneven);
        }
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
