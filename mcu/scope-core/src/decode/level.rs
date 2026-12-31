//! Line levels shared by the serial decoders: the record's range (pass 1), the Schmitt threshold
//! made from it, the two-lane level tracking and the bit period.
//!
//! The pass protocol (`Range::add_pops` over the whole record, `Range::threshold()`, then the
//! decoder) is in `mcu/scope-core/src/decode/README.md`, section "uart".

use crate::meas_stream::{code, v2};

/// Smallest record swing (max - min, ADC codes) that is decoded; less = a flat / noise-only record.
pub const MIN_SWING_CODES: i16 = 8;
/// Hysteresis: the band is +- 1/HYST_DIV of the swing around the 50 % level (noise on a level makes
/// no false edges).
pub const HYST_DIV: i16 = 8;
/// Fewest samples per bit accepted (below, a bit centre cannot be told from its edges).
pub const MIN_SAMPLES_PER_BIT: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CfgError {
    /// baud or sample rate 0.
    Zero,
    /// sample_rate / baud < MIN_SAMPLES_PER_BIT, or under the `MIN_RATE` of 1-Wire, NEC or WS2812,
    /// or a clock of I2C or SPI with runs of one sample (`ClockRuns::check`).
    TooFewSamplesPerBit,
}

/// Decision levels in 2 x code units (meas_stream::v2): low below `lo2`, high above `hi2`, else
/// unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Threshold {
    pub lo2: i16,
    pub hi2: i16,
}

impl Threshold {
    /// The level of `v2` (2 x code) given the previous level: Schmitt band (above `hi2` high, below
    /// `lo2` low, inside it the previous level stays); the first sample (`prev` None) decides by
    /// the band's middle (the 50 % level).
    #[inline]
    pub fn level(&self, v2: i16, prev: Option<bool>) -> bool {
        if v2 > self.hi2 {
            true
        } else if v2 < self.lo2 {
            false
        } else {
            prev.unwrap_or(v2 >= (self.lo2 + self.hi2) / 2)
        }
    }
}

/// The two-lane decoders' (I2C, SPI) level tracking: the Schmitt levels of one sample pair as
/// (clock lane, data lane); the options' lane swap makes lane B the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LanePair {
    th: [Threshold; 2],
    /// The clock is lane B (CH2), the data lane A.
    swapped: bool,
    /// The previous sample's (clock, data) levels; None before the first sample.
    last: Option<(bool, bool)>,
}

impl LanePair {
    pub(crate) const fn new(th: [Threshold; 2], swapped: bool) -> LanePair {
        LanePair { th, swapped, last: None }
    }

    /// Takes the next pair `[lane A, lane B]` (FIFO pops): the previous and the new levels.
    #[inline]
    pub(crate) fn step(&mut self, pair: [u16; 2]) -> (Option<(bool, bool)>, (bool, bool)) {
        let (c, d) = if self.swapped { (1, 0) } else { (0, 1) };
        let prev = self.last;
        let clock = self.th[c].level(v2(code(pair[c])), prev.map(|p| p.0));
        let data = self.th[d].level(v2(code(pair[d])), prev.map(|p| p.1));
        self.last = Some((clock, data));
        (prev, (clock, data))
    }
}

/// The one-sample runs from which a record can be refused (`ClockRuns::check`); fewer are glitches.
const MIN_SHORT_RUNS: u16 = 8;

/// The lengths of the clock's runs of the two-lane decoders (a run = the samples between two clock
/// changes). They have no bit rate to compare with the sample rate: the clock line itself shows
/// that it is too fast. Each level counts alone: a clock whose high pulses alone are too short
/// loses bits as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClockRuns {
    /// Sample of the last clock change.
    since: u32,
    /// Runs of the [low, high] clock.
    runs: [u16; 2],
    /// Those of them that are one sample long.
    short: [u16; 2],
}

impl ClockRuns {
    pub(crate) const fn new() -> ClockRuns {
        ClockRuns { since: 0, runs: [0; 2], short: [0; 2] }
    }

    /// The clock left the level `was` at sample `at`.
    #[inline]
    pub(crate) fn end_run(&mut self, at: u32, was: bool) {
        let level = usize::from(was);
        self.runs[level] = self.runs[level].saturating_add(1);
        if at - self.since == 1 {
            self.short[level] = self.short[level].saturating_add(1);
        }
        self.since = at;
    }

    /// Err = the clock is too fast for the sample rate: at least `MIN_SHORT_RUNS` runs, and at
    /// least half the runs of one level, are one sample long. A pulse a little shorter falls
    /// between two samples and is a lost bit.
    pub(crate) fn check(&self) -> Result<(), CfgError> {
        let [low, high] = self.short;
        let half = |level: usize| self.short[level] >= self.runs[level].div_ceil(2);
        if low.saturating_add(high) >= MIN_SHORT_RUNS && (half(0) || half(1)) {
            return Err(CfgError::TooFewSamplesPerBit);
        }
        Ok(())
    }
}

/// One bit at `rate` bit/s in samples x 256 at `sample_rate` samples/s (ByteSampler, decode::can
/// `Can`); Err = a rate 0 or fewer than `MIN_SAMPLES_PER_BIT` samples per bit.
pub(crate) fn bit_period_q8(sample_rate: u32, rate: u32) -> Result<u32, CfgError> {
    if rate == 0 || sample_rate == 0 {
        return Err(CfgError::Zero);
    }
    if sample_rate / rate < MIN_SAMPLES_PER_BIT {
        return Err(CfgError::TooFewSamplesPerBit);
    }
    Ok(((u64::from(sample_rate) << 8) / u64::from(rate)).min(u64::from(u32::MAX)) as u32)
}

/// Min / max of a record (pass 1), in 2 x code units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    min2: i16,
    max2: i16,
}

impl Default for Range {
    fn default() -> Self {
        Self::new()
    }
}

impl Range {
    pub const fn new() -> Self {
        Range { min2: i16::MAX, max2: i16::MIN }
    }

    /// From a min / max already known (e.g. the console RTAKE? TakeStats in fw); host tests only.
    #[cfg(test)]
    pub fn from_codes(min: i8, max: i8) -> Self {
        Range { min2: i16::from(min) * 2, max2: i16::from(max) * 2 }
    }

    /// FIFO pops (meas_stream::code).
    pub fn add_pops(&mut self, chunk: &[u16]) {
        for &pop in chunk {
            self.add_pop(pop);
        }
    }

    /// One FIFO pop (a lane of a two-lane pair, decode::job).
    #[inline(always)]
    pub fn add_pop(&mut self, pop: u16) {
        let v = v2(code(pop));
        self.min2 = self.min2.min(v);
        self.max2 = self.max2.max(v);
    }

    /// 50 % of min..max +- swing / HYST_DIV; None for no samples or a swing < MIN_SWING_CODES.
    pub fn threshold(&self) -> Option<Threshold> {
        let swing2 = self.max2.checked_sub(self.min2)?;
        if swing2 < MIN_SWING_CODES * 2 {
            return None;
        }
        let mid2 = self.min2 + swing2 / 2;
        let h2 = swing2 / (2 * HYST_DIV);
        Some(Threshold { lo2: mid2 - h2, hi2: mid2 + h2 })
    }
}
