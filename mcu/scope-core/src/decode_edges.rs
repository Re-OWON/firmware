//! Level-edge tracker shared by the timing decoders (1-Wire, NEC): the Schmitt level of the input lane (decode_uart
//! `Threshold`) and the runs between the level changes, in samples; `us` converts a run to microseconds. Pure,
//! `no_std`, 20 B.
use crate::decode_uart::{CfgError, Threshold, MIN_SAMPLES_PER_BIT};

/// A level change: the first sample of the new level and where the run that just ended began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    /// The line went high (rising) or low (falling).
    pub rising: bool,
    /// First sample at the new level.
    pub at: u32,
    /// First sample of the run that ended (the previous level's); `at - from` = its length in samples.
    pub from: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edges {
    th: Threshold,
    /// Samples per second.
    rate: u32,
    /// Index of the next sample.
    idx: u32,
    /// First sample of the current run.
    since: u32,
    /// Level after the last sample, None before the first.
    level: Option<bool>,
}

impl Edges {
    /// A tracker for a record at `rate` samples/s; Err = a rate under `min_rate` (the caller's resolution need).
    pub(crate) fn new(rate: u32, min_rate: u32, th: Threshold) -> Result<Edges, CfgError> {
        if rate == 0 {
            return Err(CfgError::Zero);
        }
        if rate < min_rate {
            return Err(CfgError::TooFewSamplesPerBit);
        }
        Ok(Edges { th, rate, idx: 0, since: 0, level: None })
    }

    pub(crate) const fn empty() -> Edges {
        Edges { th: Threshold { lo2: 0, hi2: 0 }, rate: MIN_SAMPLES_PER_BIT * 1000, idx: 0, since: 0, level: None }
    }

    /// Samples fed so far (= the index of the next sample); host tests only.
    #[cfg(test)]
    pub(crate) fn samples(&self) -> u32 {
        self.idx
    }

    /// Line level after the last sample (None before the first).
    pub(crate) fn level(&self) -> Option<bool> {
        self.level
    }

    /// `n` samples in microseconds.
    pub(crate) fn us(&self, n: u32) -> u64 {
        n as u64 * 1_000_000 / self.rate as u64
    }

    /// The current run's length so far, samples.
    pub(crate) fn run(&self) -> u32 {
        self.idx - self.since
    }

    /// The next sample (2 x code, meas_stream::Sample::v2); the edge when the level changed.
    pub(crate) fn step(&mut self, v2: i16) -> Option<Edge> {
        let at = self.idx;
        self.idx += 1;
        let new = self.th.level(v2, self.level);
        let prev = self.level;
        self.level = Some(new);
        match prev {
            Some(p) if p != new => {
                let e = Edge { rising: new, at, from: self.since };
                self.since = at;
                Some(e)
            }
            _ => None,
        }
    }
}
