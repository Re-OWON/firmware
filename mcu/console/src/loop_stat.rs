//! The main-loop time histogram that `LOOP?` and `LOOP BINS?` print: the fw records each pass,
//! `reply` formats it. Targets the numbers are read against: pass p99 <= 5 ms, max <= 30 ms outside
//! the exception set (save, self-cal, slot write).

/// Upper bin edges in us: bin i counts passes with time < EDGES_US[i] (and >= the previous edge);
/// the last bin = the rest.
pub const EDGES_US: [u32; 11] =
    [100, 250, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 30_000, 50_000, 100_000];
pub const BINS: usize = EDGES_US.len() + 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoopStat {
    pub bins: [u32; BINS],
    /// passes in the bins (exempt passes excluded)
    pub count: u32,
    pub max_us: u32,
    /// passes that contained an exception-set action (not in the bins)
    pub exempt: u32,
    pub exempt_max_us: u32,
}

pub fn bin_of(us: u32) -> usize {
    EDGES_US.iter().position(|&e| us < e).unwrap_or(BINS - 1)
}

impl LoopStat {
    pub const fn new() -> Self {
        LoopStat { bins: [0; BINS], count: 0, max_us: 0, exempt: 0, exempt_max_us: 0 }
    }

    pub fn record(&mut self, us: u32, exempt: bool) {
        if exempt {
            self.exempt = self.exempt.saturating_add(1);
            self.exempt_max_us = self.exempt_max_us.max(us);
        } else {
            let b = &mut self.bins[bin_of(us)];
            *b = b.saturating_add(1);
            self.count = self.count.saturating_add(1);
            self.max_us = self.max_us.max(us);
        }
    }

    /// Passes (exempt ones excluded) that took 5000 us or more since the start / LOOP CLEAR: the
    /// bins from the one holding 5000 us on (LOOP? `over5ms`: over5ms / n <= 1 % is the same
    /// quantity as p99 <= 5000 without the bin-edge rounding).
    pub fn over5ms(&self) -> u32 {
        self.bins[bin_of(5_000)..].iter().fold(0u32, |a, &n| a.saturating_add(n))
    }

    /// Conservative p-th percentile (per mille, 990 = p99): the upper edge of the bin holding it,
    /// so the true value is below the result; the last (open) bin and an empty histogram give None
    /// (no bound).
    pub fn percentile_bound_us(&self, per_mille: u32) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        // rank = ceil(count * p / 1000): the pass that must lie at or below the bound
        let rank = (u64::from(self.count) * u64::from(per_mille)).div_ceil(1000).max(1);
        let mut seen = 0u64;
        for (i, &n) in self.bins.iter().enumerate() {
            seen += u64::from(n);
            if seen >= rank {
                return EDGES_US.get(i).copied();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopstat_bins_and_edges() {
        assert_eq!(bin_of(0), 0);
        assert_eq!(bin_of(99), 0);
        assert_eq!(bin_of(100), 1);
        assert_eq!(bin_of(9_999), 6);
        assert_eq!(bin_of(10_000), 7);
        assert_eq!(bin_of(99_999), 10);
        assert_eq!(bin_of(100_000), BINS - 1);
        assert_eq!(bin_of(u32::MAX), BINS - 1);
    }

    #[test]
    fn loopstat_record_exempt_and_percentile() {
        let mut s = LoopStat::new();
        assert_eq!(s.percentile_bound_us(990), None);
        for _ in 0..990 {
            s.record(400, false);
        }
        for _ in 0..10 {
            s.record(12_000, false);
        }
        s.record(250_000, true);
        assert_eq!((s.count, s.max_us, s.exempt, s.exempt_max_us), (1000, 12_000, 1, 250_000));
        assert_eq!(s.bins[bin_of(400)], 990);
        assert_eq!(s.percentile_bound_us(990), Some(500)); // rank 990 = the last 400 us pass
        assert_eq!(s.percentile_bound_us(991), Some(20_000)); // rank 991 = the first 12 ms pass
        s.record(150_000, false); // one pass in the open bin
        assert_eq!(s.percentile_bound_us(1000), None);
        assert_eq!(s.max_us, 150_000);
        // over5ms: passes of 5000 us or more (exempt ones excluded); 10 x 12 ms + 1 x 150 ms
        assert_eq!(s.over5ms(), 11);
        s.record(4_999, false);
        s.record(5_000, false);
        s.record(250_000, true);
        assert_eq!(s.over5ms(), 12);
        assert_eq!(LoopStat::new().over5ms(), 0);
        // a single pass: p99 = its bin edge
        let mut one = LoopStat::new();
        one.record(1_500, false);
        assert_eq!(one.percentile_bound_us(990), Some(2_000));
    }
}
