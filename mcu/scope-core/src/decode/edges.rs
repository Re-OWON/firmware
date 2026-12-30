//! Level-edge tracker shared by the timing decoders (1-Wire, NEC, WS2812, DALI): the Schmitt level
//! of the input lane (decode::level `Threshold`) and the runs between the level changes, in
//! samples; `us` converts a run to microseconds. Pure, `no_std`, 20 B.
use crate::decode::level::{CfgError, Threshold};
use crate::meas_stream::{code, v2};

/// A level change: the first sample of the new level and where the run that just ended began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    /// The line went high (rising) or low (falling).
    pub rising: bool,
    /// First sample at the new level.
    pub at: u32,
    /// First sample of the run that ended (the previous level's); `at - from` = its length in
    /// samples.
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
    /// A tracker for a record at `rate` samples/s; Err = a rate under `min_rate` (the caller's
    /// resolution need).
    pub(crate) fn new(rate: u32, min_rate: u32, th: Threshold) -> Result<Edges, CfgError> {
        if rate == 0 {
            return Err(CfgError::Zero);
        }
        if rate < min_rate {
            return Err(CfgError::TooFewSamplesPerBit);
        }
        Ok(Edges { th, rate, idx: 0, since: 0, level: None })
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

    /// Samples per second.
    pub(crate) fn rate(&self) -> u32 {
        self.rate
    }

    /// `n` samples in microseconds.
    pub(crate) fn us(&self, n: u32) -> u64 {
        u64::from(n) * 1_000_000 / u64::from(self.rate)
    }

    /// `n` samples in nanoseconds.
    pub(crate) fn ns(&self, n: u32) -> u64 {
        u64::from(n) * 1_000_000_000 / u64::from(self.rate)
    }

    /// The shortest run, in samples, longer than `us` microseconds: `us(n) > us` exactly from `n`
    /// on, so a per-sample test can compare samples and skip the division.
    pub(crate) fn run_over(&self, us: u64) -> u32 {
        ((us + 1) * u64::from(self.rate)).div_ceil(1_000_000).min(u64::from(u32::MAX)) as u32
    }

    /// First sample of the current run.
    pub(crate) fn since(&self) -> u32 {
        self.since
    }

    /// The current run's length so far, samples.
    pub(crate) fn run(&self) -> u32 {
        self.idx - self.since
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call; `on_edge` gets every level change.
    pub(crate) fn feed(&mut self, pops: &[u16], mut on_edge: impl FnMut(Edge)) {
        for &p in pops {
            if let Some(edge) = self.step(v2(code(p))) {
                on_edge(edge);
            }
        }
    }

    /// The next sample (2 x code, meas_stream::v2); the edge when the level changed.
    #[inline(never)] // one copy for the three `feed`s (size)
    fn step(&mut self, v2: i16) -> Option<Edge> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_over_is_the_first_run_longer_than_the_time() {
        for rate in [1_000_000, 2_500_000, 12_345_678, 100_000_000, 500_000_000] {
            let e = Edges::new(rate, 0, Threshold { lo2: 0, hi2: 0 }).unwrap();
            for us in [0, 1, 300, 480, 9999] {
                let n = e.run_over(us);
                assert!(e.us(n) > us && (n == 0 || e.us(n - 1) <= us), "{rate} {us} {n}");
            }
        }
    }
}
