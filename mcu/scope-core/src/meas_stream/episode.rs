//! The samples of the line fits: running sums of the band samples, and where each fit starts.
use super::{Fit, LevelHistogram};

/// In-band sample sums with absolute x = k: both edges' fits collect exactly the same in-band
/// samples (mid - fit < v < mid + fit), so one set of sums gets every push and each edge keeps only
/// its episode start + a snapshot (Episode); its Fit = the difference re-based to k0
/// (Episode::fit), exact integers = the per-edge relative sums. Range: a record has at most 65535
/// samples (`LevelHistogram::MAX_N`, asserted below): k, n < 2^16, so n, sx (< 2^32) are u32, sy
/// (|y| <= 256) i32, and only sxx (< 2^48) and sxy go to 64 bits; times (k x 256 < 2^24) are i32
/// (widened in `Fit`, the fit products).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Acc {
    pub(super) n: u32,
    pub(super) sx: u32,
    pub(super) sy: i32,
    pub(super) sxx: u64,
    pub(super) sxy: i64,
}

const _: () = assert!(LevelHistogram::MAX_N <= 65536);

impl Acc {
    /// Products as 32x32->64 (one SMULL on the M4): x = k < 2^20, y = a code.
    pub(super) fn push(&mut self, k: i32, v: i16) {
        let y = i32::from(v);
        self.n += 1;
        self.sx += k as u32;
        self.sy += y;
        self.sxx += i64::from(k).pow(2) as u64;
        self.sxy += i64::from(k) * i64::from(y);
    }

    /// `push` of m consecutive samples k .. k + m - 1 (sv = sum of y, sjv = sum of j * y, j = 0 ..
    /// m - 1) in closed form: x = k + j, so sx = m k + S1, sxx = m k^2 + 2 k S1 + S2 (S1 = sum j,
    /// S2 = sum j^2) and sxy = k sv + sjv; all exact integers = the same sums as m `push` calls
    /// (acc_push_run_equals_push). k + m <= 2^16: S2 < 2^46. S1 / S2 of a run below 1024 samples in
    /// i32 ((m - 1) m (2 m - 1) < 2^31): the i64 `/ 6` is a library divide on the M4 (~150 cycles
    /// per run; a PEAK record's in-band runs are 1..2 samples, one per pair).
    pub(super) fn push_run(&mut self, k: i32, m: i32, sv: i32, sjv: i64) {
        let (s1, s2) = if m < 1024 {
            (i64::from(m * (m - 1) / 2), i64::from((m - 1) * m * (2 * m - 1) / 6))
        } else {
            let m = i64::from(m);
            (m * (m - 1) / 2, (m - 1) * m * (2 * m - 1) / 6)
        };
        let (k, m) = (i64::from(k), i64::from(m));
        self.n += m as u32;
        self.sx += (m * k + s1) as u32;
        self.sy += sv;
        self.sxx += (m * k * k + 2 * k * s1 + s2) as u64;
        self.sxy += k * i64::from(sv) + sjv;
    }
}

/// One edge's fit episode: start k0 (last far-side sample) and the Acc sums at that point.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Episode {
    pub(super) k0: i32,
    at: Acc,
}

impl Episode {
    /// Restart at k (a far-side sample). The snapshot is copied only when samples were pushed since
    /// the last one (equal n = no push since = equal sums; this runs on every far-side sample).
    pub(super) fn reset(&mut self, k: i32, acc: &Acc) {
        if self.at.n != acc.n {
            self.at = *acc;
        }
        self.k0 = k;
    }

    /// The episode's sums relative to k0 (x = k - k0): n = dN, sx = dSX - k0 dN, sxx = dSXX - 2 k0
    /// dSX + k0^2 dN, sxy = dSXY - k0 dSY.
    pub(super) fn fit(&self, acc: &Acc) -> Fit {
        let k0 = i64::from(self.k0);
        let (n, sx, sy) = (
            i64::from(acc.n - self.at.n),
            i64::from(acc.sx - self.at.sx),
            i64::from(acc.sy - self.at.sy),
        );
        let (sxx, sxy) = ((acc.sxx - self.at.sxx) as i64, acc.sxy - self.at.sxy);
        Fit { k0, n, sx: sx - k0 * n, sy, sxx: sxx - 2 * k0 * sx + k0 * k0 * n, sxy: sxy - k0 * sy }
    }
}
