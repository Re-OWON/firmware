//! What the edges of a record tell: counts, widths, edge times, and why they give no period.
use super::{SUB, Sums};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimingResult {
    /// Rising mid crossings: count, first and last (1/256 steps).
    pub rising: u32,
    pub first_rise: i64,
    pub last_rise: i64,
    pub high: Sums,
    pub low: Sums,
    pub rise: Sums,
    pub fall: Sums,
    /// The edges tell that their mean distance is no period; None = nothing speaks against it.
    pub no_period: Option<NoPeriod>,
}

/// Fewest steps per period, in tenths, of a record without pairs that has an edge for every cycle:
/// near two some cycles stay inside the hysteresis band (a sine of 2.08 steps reads 2.27).
const MIN_PERIOD_TENTHS: u64 = 23;

impl TimingResult {
    /// A record without pairs at `rate_milli_sps` has enough steps per period of a signal of
    /// `milli_hz` to show it.
    pub fn shows_periods_of(milli_hz: u64, rate_milli_sps: u64) -> bool {
        rate_milli_sps * 10 >= milli_hz * MIN_PERIOD_TENTHS
    }

    /// Time from the first to the last rising edge (1/256 steps) and the number of periods in it.
    pub(super) fn rise_span(&self) -> (u64, u64) {
        ((self.last_rise - self.first_rise).max(0) as u64, u64::from(self.rising).saturating_sub(1))
    }

    /// What the pairs of a PEAK record tell of missed cycles.
    pub fn missed(&self) -> Option<MissedCycles> {
        match self.no_period {
            Some(NoPeriod::Missed(missed)) => Some(missed),
            _ => None,
        }
    }

    /// Whole cycles are missing between the edges, so the count is too low and the widths are too
    /// long. The pairs of a PEAK record tell it (`missed`). Without pairs it is so below
    /// `MIN_PERIOD_TENTHS`. False with fewer than two rising edges in a record without pairs: there
    /// is no period to judge, and the width of a single pulse is right.
    #[inline(never)]
    fn misses_cycles(&self) -> bool {
        let (span, periods) = self.rise_span();
        self.missed().is_some() || span * 10 < periods * MIN_PERIOD_TENTHS * SUB as u64
    }

    /// Time from the first to the last rising edge (1/256 steps) and the periods in it (>= 1): at
    /// least 2.3 steps per period (`misses_cycles`), so both are divisors. None with fewer than two
    /// rising edges, with missed or with uneven cycles.
    pub fn periods(&self) -> Option<(u64, u64)> {
        let regular = self.no_period.is_none() && !self.misses_cycles();
        Some(self.rise_span()).filter(|&(_, periods)| periods > 0 && regular)
    }

    /// The widths of the high parts; None with missed cycles, or uneven ones and widths not alike.
    pub fn high_widths(&self) -> Option<Sums> {
        let unlike = matches!(self.no_period, Some(NoPeriod::Uneven { high_alike: false, .. }));
        (!unlike && !self.misses_cycles()).then_some(self.high)
    }

    /// The widths of the low parts; None as `high_widths`.
    pub fn low_widths(&self) -> Option<Sums> {
        let unlike = matches!(self.no_period, Some(NoPeriod::Uneven { low_alike: false, .. }));
        (!unlike && !self.misses_cycles()).then_some(self.low)
    }

    /// The 10 % to 90 % times of the rising edges; None with missed cycles (the pairs tell of them,
    /// or without pairs the edges are closer than 2.3 steps).
    pub fn rise_times(&self) -> Option<Sums> {
        (!self.misses_cycles()).then_some(self.rise)
    }

    /// The 90 % to 10 % times of the falling edges; None with missed cycles, as `rise_times`.
    pub fn fall_times(&self) -> Option<Sums> {
        (!self.misses_cycles()).then_some(self.fall)
    }

    /// Period in whole 1/256 steps (>= 2 rising edges).
    pub fn period(&self) -> Option<i64> {
        (self.rising >= 2)
            .then(|| (self.last_rise - self.first_rise) / (i64::from(self.rising) - 1))
    }

    /// Duty in 1/1000 (0 ..= 1000) from the mean high and low widths; None with missed cycles and
    /// for a width that is no time in a record (negative, or past u32).
    pub fn duty_permille(&self) -> Option<u32> {
        let mean = |widths: Sums| u32::try_from(widths.mean()?).ok().map(u64::from);
        let (h, l) = (mean(self.high)?, mean(self.low)?);
        (h + l > 0 && !self.misses_cycles()).then(|| ((h * 1000 + (h + l) / 2) / (h + l)) as u32)
    }
}

/// Why the edges of a record give no period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPeriod {
    /// Cycles are missing between them (`PairEdges::missed`).
    Missed(MissedCycles),
    /// They are uneven, or few and with noise, and not because the frequency varies
    /// (`LongHighs::judge_edges`). Noise adds to both widths: the duty holds when the record has a
    /// whole high and a whole low part, else it is noise too: no duty. A signal at times too
    /// small for hyst loses cycles in one part: the other widths are alike, and when the high or
    /// the low widths alone hold such parts, these are dropped: no width, no duty.
    Uneven { high_alike: bool, low_alike: bool },
}

/// A PEAK record in which cycles are missing between the edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissedCycles {
    /// Pairs that hold a whole crossing (at most half the 65535 samples of a read).
    pub crossed: u16,
    /// They lie all over the record: the signal is one from its start to its end (5 pairs or more:
    /// with fewer, any place of them fits and they prove nothing about the record).
    pub throughout: bool,
}
