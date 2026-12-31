//! Tells the noise of an input at rest from a signal of a few codes. The levels cannot: the noise
//! of two channels in one Math code reaches as far as a small signal. But the noise of one sample
//! tells nothing about the next ones, and it has no samples far from all others.
use super::SignalLevels;

/// A record of noise spans fewer codes than this, also the sum of two channels.
const NOISE_SPAN_CODES: u8 = 16;
/// The distances from the mean are in 1 / PER_CODE codes.
const PER_CODE: i32 = 8;

/// Sums over the samples of a record of fewer than `NOISE_SPAN_CODES` codes.
#[derive(Clone, Copy, Debug)]
pub(super) struct WhiteNoise {
    /// The mean of the record (1 / PER_CODE codes).
    mean: i32,
    /// The largest distance of a sample from it, in milli-codes.
    reach_milli: u32,
    n: u32,
    /// The distances of the last two samples, the last one first.
    last: [i32; 2],
    /// Squares and fourth powers of the distances, at most 15 x PER_CODE: the squares of
    /// `LevelHistogram::MAX_N` of them fit an i32.
    squares: u32,
    fourths: u64,
    /// The distance of each sample times that of the sample before it, and of the one before that.
    products: [i32; 2],
}

impl WhiteNoise {
    /// None: a record that spans more codes. One of pairs is not asked: their (min, max) alternate.
    pub(super) fn of(levels: &SignalLevels) -> Option<WhiteNoise> {
        if levels.pkpk() >= NOISE_SPAN_CODES {
            return None;
        }
        // the mean of a Math record that is cut at the code range can lie past its codes
        let (min, max) = (i32::from(levels.min) * 1000, i32::from(levels.max) * 1000);
        let mean_milli = levels.mean_milli(0).clamp(min, max);
        Some(WhiteNoise {
            mean: (mean_milli * PER_CODE + 500).div_euclid(1000),
            reach_milli: (max - mean_milli).max(mean_milli - min) as u32,
            n: 0,
            last: [0; 2],
            squares: 0,
            fourths: 0,
            products: [0; 2],
        })
    }

    /// More samples of the record, in their order.
    #[inline(never)] // beside the loops of `Timing`, for small records only
    pub(super) fn add(&mut self, codes: &[u8]) {
        let mut sums = *self;
        // the distance of `c`, after those of the `last` two samples
        let mut take = |c: u8, last: [i32; 2]| {
            let d = i32::from(c as i8) * PER_CODE - sums.mean;
            let square = (d * d) as u32;
            sums.squares += square;
            sums.fourths += u64::from(square) * u64::from(square);
            sums.products[0] += d * last[0];
            sums.products[1] += d * last[1];
            d
        };
        let [mut last, mut before] = self.last;
        // two at a time: no distance moves from register to register
        let (pairs, odd) = codes.as_chunks::<2>();
        for &[a, b] in pairs {
            before = take(a, [last, before]);
            last = take(b, [before, last]);
        }
        for &c in odd {
            (last, before) = (take(c, [last, before]), last);
        }
        sums.last = [last, before];
        sums.n += codes.len() as u32;
        *self = sums;
    }

    /// The samples are noise alone. Independent samples have no correlation with the next one nor
    /// with the one after it; a signal has one of them, but for narrow pulses. Those lie far from
    /// the mean: many of them make the mean fourth power larger than the 3 squared variances of
    /// normal noise, a few reach farther than 5.5 deviations, noise of 65535 samples does not.
    ///
    /// Noise of less than a code is mostly one code with a few samples beside it, which also makes
    /// the fourth power large, above all where both channels of a sum have a part of it in common.
    /// So the limit does not fall below that of a variance of 0.6: pulses that cross the thresholds
    /// are 4 codes high and lie above it. Limits chosen: correlation -0.1 to 0.15, 4 squared
    /// variances; noise of 4000 samples stays inside.
    #[inline(never)] // once per record
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn is_all(&self) -> bool {
        const MILLI: u64 = 1000 / PER_CODE as u64;
        const LEAST_VARIANCE: u64 = 6 * (PER_CODE * PER_CODE) as u64;
        let [n, reach_milli, squares] = [self.n, self.reach_milli, self.squares].map(u64::from);
        let spread = squares.max(LEAST_VARIANCE * n / 10);
        let limits = -2 * i64::from(self.squares)..=3 * i64::from(self.squares);
        reach_milli * reach_milli * n <= 30 * squares * MILLI * MILLI
            && self.products.iter().all(|&p| limits.contains(&(20 * i64::from(p))))
            && self.fourths * n <= 4 * spread * spread
    }
}
