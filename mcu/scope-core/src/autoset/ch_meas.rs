//! What one pass measured on a channel, and what the record and the FPGA counter say of its period.

use super::{
    COUNTED_CODES, FLAT_CODES, LevelSample, NOISY_CODES, SMALL_LOOK_RANGE, fit_tb, mean_px,
};
use crate::acq::edge_hyst;
use crate::channel::ChannelId;
use crate::fe::{RANGE_MAX, RANGE_MIN, vdiv_uv};
use crate::setup::Setup;
use crate::timebase::Tb;

/// One channel's settled measure results at the Setup the pass ran with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChMeas {
    /// The levels, the mean relative to the GND marker in milli-codes
    /// (measure::Update::mean_gnd_milli_code).
    pub level: LevelSample,
    /// The lowest code of the record; the highest is `level.p2p` above it.
    pub min: i8,
    /// Period (measure::period_ps at the pass's sample rate, or the FPGA counter's when `hidden`),
    /// None = no edges.
    pub period_ps: Option<u64>,
    /// Period the record itself shows, also when `hidden`.
    pub record_ps: Option<u64>,
    /// The record does not show the period: too short, or sampled too slowly (flat, or an alias of
    /// a longer period). Its levels say nothing about the signal.
    pub hidden: bool,
}

impl ChMeas {
    /// The timebase to judge the signal at when a record at timebase `tb` hides it.
    pub(super) fn hidden_until(&self, tb: Tb) -> Option<Tb> {
        self.period_ps.filter(|_| self.hidden).map(fit_tb).filter(|&own| own != tb)
    }

    /// `hidden`, though the record at Setup `s` samples the counter's period twice or more: its own
    /// period is then no alias.
    pub(super) fn sampled(&self, s: &Setup) -> bool {
        let step_ps = PS_PER_KILOSECOND / s.acq().derive().rate_milli_sps().max(1);
        self.hidden && self.period_ps.is_some_and(|counter| counter >= 2 * step_ps)
    }

    /// The thresholds of the counter, a quarter of the height apart, are closer than the noise is
    /// tall, up to `SMALL_LOOK_RANGE`: it can count the noise on the slopes of a signal, too.
    pub(super) fn noise_counts(&self, s: &Setup, ch: ChannelId) -> bool {
        let c = ch.index();
        let apart = i16::from(self.level.p2p) / 4;
        let range = s.ch[c].range;
        range <= SMALL_LOOK_RANGE && apart < edge_hyst(range, s.bw_limit[c])
    }

    /// The channel is on and has a period that the counter did not get from the noise.
    pub(super) fn real(&self, s: &Setup, ch: ChannelId) -> bool {
        s.ch[ch.index()].on && self.periodic() && !(self.hidden && self.noise_counts(s, ch))
    }

    /// A period of a signal: the counter's, or that of a record tall enough for the counter. In a
    /// lower one the noise on a slow slope crosses the thresholds too.
    pub(super) fn periodic(&self) -> bool {
        self.period_ps.is_some() && (self.hidden || i32::from(self.level.p2p) >= COUNTED_CODES)
    }

    /// The period of this record, of channel `c` at Setup `s`, is to be measured again at the range
    /// of `n`: it is a low one, that can miss cycles of its signal.
    pub(super) fn unsure(&self, s: &Setup, n: &Setup, c: usize) -> bool {
        !self.periodic() && n.ch[c].range != s.ch[c].range
    }

    /// Trigger level (px from the GND marker) for the source `ch`, measured as this at Setup `s`,
    /// at its new range in `n`: the mean. A signal at `RANGE_MIN` can be too low, or its mean too
    /// near to one end, for the hysteresis below the level: there the nearest level to the mean
    /// that has both thresholds of a rising edge inside the signal.
    pub(super) fn trig_level_px(&self, s: &Setup, n: &Setup, ch: ChannelId) -> i32 {
        let c = ch.index();
        let [old, new] = [s, n].map(|s| s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX));
        let mean =
            mean_px(self.level.mean_milli_code, u64::from(vdiv_uv(old)), u64::from(vdiv_uv(new)))
                as i32;
        if old != RANGE_MIN
            || new != RANGE_MIN
            || self.hidden_until(s.tb).is_some()
            || self.level.flat()
        {
            return mean;
        }
        let hyst = i32::from(edge_hyst(RANGE_MIN, s.bw_limit[c]));
        let [top, base] = [self.level.top, self.level.base].map(|l| i32::from(l) - s.ch[c].pos);
        // The noise, at most as tall as the hysteresis, is part of the levels: half of it at each
        // end.
        let (lowest, highest) = (base + hyst + hyst / 2, top - hyst / 2);
        let middle = lowest.midpoint(highest);
        mean.clamp(middle.min(lowest), middle.max(highest))
    }

    /// The mean is below twice `FLAT_CODES`: what an open or a grounded input shows (noise and the
    /// offset error of the range). Between `FLAT_CODES` and twice that, `off_gnd` holds too.
    pub(super) fn at_gnd(&self) -> bool {
        i64::from(self.level.mean_milli_code).abs() < 2 * i64::from(FLAT_CODES) * 1000
    }

    /// The mean is `FLAT_CODES` or more away from zero: a signal with a DC part (`Levels::off_gnd`
    /// is the same test on the two levels of a slow signal).
    pub(super) fn off_gnd(&self) -> bool {
        i64::from(self.level.mean_milli_code).abs() >= i64::from(FLAT_CODES) * 1000
    }
}

/// The autoset input of one channel from its latest measure results at Setup `s`. The FPGA counter
/// sees every full-rate sample whatever the timebase, and sampling too slowly only ever makes a
/// period longer: a record without a period, with one over twice the counter's, or with one of
/// noise hides the signal. A period shorter than half the counter's is that of a signal in bursts
/// if the record is tall (`NOISY_CODES`), its top and base are at least a quarter of that apart and
/// an edge rises from 10 % to 90 % between them. The noise on a part of one slope, which is as tall
/// as the screen at a small range, makes several edges around the middle, none of them that tall;
/// on a flatter part top and base are a few codes apart, and the noise alone swings between them.
pub fn ch_meas(u: &crate::measure::Update, s: &Setup, ch: ChannelId) -> ChMeas {
    let l = &u.levels;
    let record = u.period_ps(s.acq().derive().rate_milli_sps());
    let counter =
        crate::measure::counter_milli_hz(&u.stats).and_then(|f| PS_PER_KILOSECOND.checked_div(f));
    let apart = l.top.abs_diff(l.base) >= l.pkpk() / 4;
    let swings = apart && u.timing.is_some_and(|t| t.rise.count > 0);
    let noisy = l.pkpk() < NOISY_CODES || !swings;
    let hidden = counter.is_some_and(|c| record.is_none_or(|r| r > 2 * c || noisy && r < c / 2));
    ChMeas {
        level: LevelSample {
            mean_milli_code: u.mean_gnd_milli_code(s, ch),
            p2p: l.pkpk(),
            top: l.top,
            base: l.base,
        },
        min: l.min,
        period_ps: if hidden { counter } else { record },
        record_ps: record,
        hidden,
    }
}

/// Period in ps = this / frequency in mHz.
const PS_PER_KILOSECOND: u64 = 1_000_000_000_000_000;
