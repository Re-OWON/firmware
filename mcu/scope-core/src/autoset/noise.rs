//! The noise of an input that the FPGA counter counts, told from a signal.

use super::look::MAX_LOOKS;
use super::{
    Autoset, COUNTED_CODES, ChMeas, MIN_PERIODS, SMALL_LOOK_RANGE, TB_NO_EDGE_MAX, code_uv, fit_tb,
};
use crate::acq::{TRIG_HYST, edge_hyst};
use crate::channel::ChannelId;
use crate::fe::{RANGE_MAX, RANGE_MIN};
use crate::setup::Setup;

/// Peak-to-peak (codes) from where on a record at `range`, up to `SMALL_LOOK_RANGE`, shows a
/// signal: that of the trigger hysteresis, which is at least as tall as the noise. At 20 mV/div
/// that is below the 12.5 codes of a sine of 10 mVpp. No range below `RANGE_MIN` makes a signal
/// taller, so there it must be enough for the edge trigger: half of `TRIG_HYST` more is still
/// below 1 division with noise on it.
const fn least_codes(range: u8, bw_limit: bool) -> i16 {
    edge_hyst(range, bw_limit) + if range <= RANGE_MIN { TRIG_HYST / 2 } else { 0 }
}

/// The tallest record a channel showed.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tallest {
    codes: u8,
    range: u8,
}

impl Tallest {
    fn uv(self) -> i64 {
        i64::from(self.codes) * code_uv(self.range)
    }
}

impl Autoset {
    /// The measure `cm` of channel `ch` at Setup `s` as the passes judge it.
    /// A record up to `SMALL_LOOK_RANGE` below `least_codes` shows no signal: it is flat.
    /// `floor_tb` is the timebase of the slowest period that proved to be noise: the record at a
    /// faster timebase it led to is flat, or under half as tall as the tallest one, so it is
    /// shorter than the period of the signal; or a record would show it that is not at the rail
    /// and so low that the counter counts its noise (`noise_counts`). From then on the counter
    /// counts the noise, and a period of a record leads to a faster timebase only above the floor.
    /// A record at the rail has no period of its own: there the counter's is kept above the floor.
    /// A flat record at GND after the looks has no period either: they showed it to be noise.
    /// The look at the search end (`slow_look`) shows a signal from `COUNTED_CODES` on: a lower one
    /// is the hum of an open input, which the range it goes back to does not show.
    pub(super) fn or_noise(&mut self, s: &Setup, ch: ChannelId, mut cm: ChMeas) -> ChMeas {
        let c = ch.index();
        let range = s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX);
        let low = range <= SMALL_LOOK_RANGE
            && i16::from(cm.level.p2p) < least_codes(range, s.bw_limit[c]);
        let record = Tallest { codes: cm.level.p2p, range };
        let clipped = cm.level.clipped_at(self.clip_limit());
        let part = 2 * record.uv() < self.tallest[c].uv();
        let faster = self.resume_tb.is_some() && s.trig_source == ch;
        if faster && (low || part) {
            self.floor_tb[c] = self.floor_tb[c].max(Some(s.tb));
        }
        if !(low || cm.level.flat()) && record.uv() > self.tallest[c].uv() {
            self.tallest[c] = record;
        }
        // the record would show a period that it holds and samples twice or more
        let sample_ps = s.acq().derive().sample_ps();
        let held_ps = 2 * sample_ps..=u64::from(s.depth.samples()) * sample_ps / MIN_PERIODS;
        let counted = cm.hidden && cm.noise_counts(s, ch) && !clipped;
        if let Some(p) = cm.period_ps.filter(|p| counted && held_ps.contains(p)) {
            self.floor_tb[c] = self.floor_tb[c].max(Some(fit_tb(p)));
        }
        let at_rest = cm.level.flat() && cm.at_gnd() && self.look[c].taken == MAX_LOOKS;
        // the floor bounds the steps to a faster timebase only
        let signal = |p: &u64| fit_tb(*p) >= s.tb || Some(fit_tb(*p)) > self.floor_tb[c];
        let above = cm.period_ps.is_some_and(|p| Some(fit_tb(p)) > self.floor_tb[c]);
        // with a floor the counter counts the noise, but for a record at the rail
        if cm.hidden && self.floor_tb[c].is_some() && !(clipped && above) {
            (cm.period_ps, cm.hidden) = (cm.record_ps, false);
        }
        cm.period_ps = cm.period_ps.filter(|p| signal(p) && (cm.hidden || !at_rest));
        let hum = i32::from(cm.level.p2p) < COUNTED_CODES
            && s.tb == TB_NO_EDGE_MAX
            && self.look[c].from.is_some();
        if low && !cm.hidden || hum {
            cm.level.p2p = 0;
            (cm.period_ps, cm.hidden) = (None, false);
        }
        cm
    }
}
