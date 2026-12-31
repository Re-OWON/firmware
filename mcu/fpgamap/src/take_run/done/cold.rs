//! The power values of a finished run (once per run), in the slow flash.

use super::*;
use scope_core::channel::ChannelId;
use scope_core::measure::{StatsRaw, Update};

/// Mean (milli-codes) and variance (code squared) of a whole Math stream.
#[derive(Clone, Copy)]
pub(super) struct MathLevel {
    mean: i32,
    variance: u32,
}

impl MathLevel {
    /// None = clipped or no result.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn of(l: &LatestMeas) -> Option<Self> {
        let l = l.math.run.levels.as_ref().filter(|l| !l.clipped())?;
        Some(MathLevel { mean: l.mean_milli(0), variance: l.variance() })
    }

    /// Two results agree: the means within 1/8 or 1 code, and the variances (the AC part, which
    /// does not depend on the phase between the channels: the mean of their product is near 0 at a
    /// quarter period) within 1/4 (1/8 of the RMS) or 1 code squared.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn agree(before: Option<Self>, after: Option<Self>) -> bool {
        let (Some(b), Some(a)) = (before, after) else { return false };
        b.mean.abs_diff(a.mean) <= (a.mean.unsigned_abs() / 8).max(1000)
            && b.variance.abs_diff(a.variance) <= (a.variance / 4).max(1)
    }
}

/// The power values of the results as they stand, `math` = the Math stream's; None = a channel is
/// not measured, at its rail, or has no full period.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn measured_power(l: &LatestMeas, math: MathLevel) -> Option<Power> {
    let mut rms = [0; 2];
    for ch in ChannelId::BOTH {
        let t = &l.ch[ch.index()];
        let u = Update::of(t.levels, t.timing, t.run_mean, StatsRaw::default())?;
        rms[ch.index()] = u.power_rms(&l.setup, ch)?;
    }
    Some(Power { rms, mean: math.mean, seq: l.seq })
}

/// Math runs in a row beside an FFT take without a pair that take the power values away.
const STALE_MATH_RUNS: u32 = 4;

/// The power values after a run: the new `now` of one signal (`one_signal`), or none when `now` is
/// none. Otherwise they stay, except when a Math run that could pair (`pairs`) is the 4th in a row
/// without a pair: a signal that changes at every Math run never pairs, and its old values go
/// (`seq` counts the Math runs of a Math source, the only one with a stored power).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn keep_power(
    latest: &mut LatestMeas,
    now: Option<Power>,
    one_signal: bool,
    pairs: bool,
) {
    if one_signal || now.is_none() {
        latest.math.power = now;
    } else if let Some(p) = latest.math.power.filter(|_| pairs) {
        if latest.seq.wrapping_sub(p.seq) >= STALE_MATH_RUNS {
            latest.math.power = None;
        }
    }
}
