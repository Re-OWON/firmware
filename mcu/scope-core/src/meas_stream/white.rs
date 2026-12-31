//! Tells the noise of an input at rest from a signal of a few codes. The levels cannot: the noise
//! of two channels in one Math code reaches as far as a small signal. But the noise of one sample
//! tells nothing about the next one, and its codes lie as those of a normal distribution.
use super::{LEVEL_SPAN_CODES, SignalLevels, v2};

/// Sums over the samples of a record of fewer than `LEVEL_SPAN_CODES` codes, in half codes.
#[derive(Clone, Copy, Debug)]
pub(super) struct WhiteNoise {
    /// The mean of the record.
    mean: i16,
    /// The largest distance of a sample from it, in milli-codes.
    reach_milli: u32,
    prev: Option<i16>,
    n: u32,
    /// Squares and fourth powers of the distances from the mean, at most 14 half codes: 14^4 x
    /// `LevelHistogram::MAX_N` fits a u32.
    squares: u32,
    fourths: u32,
    /// Squares of the steps from one sample to the next.
    steps: u32,
}

impl WhiteNoise {
    /// None: a record that spans more codes. One of pairs is not asked: their (min, max) alternate.
    pub(super) fn of(levels: &SignalLevels) -> Option<WhiteNoise> {
        if usize::from(levels.pkpk()) >= LEVEL_SPAN_CODES {
            return None;
        }
        // the mean of a Math record that is cut at the code range can lie past its codes
        let (min, max) = (i32::from(levels.min) * 1000, i32::from(levels.max) * 1000);
        let mean_milli = levels.mean_milli(0).clamp(min, max);
        let reach_milli = (max - mean_milli).max(mean_milli - min) as u32;
        let mean = (mean_milli + 250).div_euclid(500) as i16;
        Some(WhiteNoise { mean, reach_milli, prev: None, n: 0, squares: 0, fourths: 0, steps: 0 })
    }

    /// More samples of the record, in their order.
    #[inline(never)] // beside the loops of `Timing`, for small records only
    pub(super) fn add(&mut self, codes: &[u8]) {
        let Some(&first) = codes.first() else { return };
        let mut prev = self.prev.unwrap_or(v2(first as i8));
        for &c in codes {
            let v = v2(c as i8);
            let square = i32::from(v - self.mean).pow(2) as u32;
            self.squares += square;
            self.fourths += square * square;
            self.steps += i32::from(v - prev).pow(2) as u32;
            prev = v;
        }
        self.prev = Some(prev);
        self.n += codes.len() as u32;
    }

    /// The samples are noise alone. For independent ones the mean square of the steps is twice the
    /// variance; a signal of more than two samples per half period makes it smaller. The mean
    /// fourth power of normal noise is 3 times the squared variance: a sine or square has less,
    /// narrow pulses, also those of one sample, have more. A few pulses in the record do not show
    /// there, but they reach farther than 5.5 deviations; noise of 65535 samples does not. Limits
    /// chosen: 1.7 to 2.2 and 2.5 to 4, noise of 1000 samples stays inside.
    #[inline(never)] // once per record
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn is_all(&self) -> bool {
        let [n, reach_milli, squares, fourths, steps] =
            [self.n, self.reach_milli, self.squares, self.fourths, self.steps].map(u64::from);
        let square = squares * squares;
        // squares are in half codes: 500 milli-codes
        reach_milli * reach_milli * n <= 30 * squares * 500 * 500
            && (17 * squares..=22 * squares).contains(&(steps * 10))
            && (5 * square..=8 * square).contains(&(fourths * n * 2))
    }
}
