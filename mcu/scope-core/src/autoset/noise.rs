//! The noise of an input that the FPGA counter counts, told from a signal.

use super::look::{MAX_LOOKS, SLOW_LOOK_RANGE};
use super::{
    Autoset, COUNTED_CODES, ChMeas, Levels, MIN_PERIODS, SMALL_LOOK_RANGE, TB_NO_EDGE_MAX, code_uv,
    fit_tb,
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
    /// The measure `cm` of channel `ch` at Setup `s` as the passes judge it: without a period that
    /// is that of the noise, and flat where the record shows no signal.
    ///
    /// `floor_tb` is the timebase of the slowest period that proved to be noise. From then on the
    /// counter counts the noise, and a period leads to a faster timebase only above the floor.
    pub(super) fn or_noise(&mut self, s: &Setup, ch: ChannelId, mut cm: ChMeas) -> ChMeas {
        let c = ch.index();
        let range = s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX);
        let low = range <= SMALL_LOOK_RANGE
            && i16::from(cm.level.p2p) < least_codes(range, s.bw_limit[c]);
        let record = Tallest { codes: cm.level.p2p, range };
        let clipped = cm.level.clipped_at(self.clip_limit());
        // Less than half of the levels that moved, or at the trigger source of the tallest record,
        // is a part of the signal: the period of the signal is longer than one that fits this
        // timebase. Not so when the record clips, and one of a coarse range is up to a code taller
        // than it reads.
        let tallest_uv = if s.trig_source == ch { self.tallest[c].uv() } else { 0 };
        let still = self.levels[c].as_ref().filter(|l| !l.signal);
        let seen_uv = still.map_or(0, Levels::moved_uv).max(tallest_uv);
        let part = !clipped && 2 * (record.uv() + code_uv(range)) < seen_uv;
        // A period that led to this faster timebase is noise when the record there shows no signal.
        let too_fast = part || s.trig_source == ch && low && self.resume_tb.is_some();
        if too_fast {
            self.floor_tb[c] = self.floor_tb[c].max(Some(s.tb));
        }
        if !(low || cm.level.flat()) && record.uv() > self.tallest[c].uv() {
            self.tallest[c] = record;
        }
        // So is one of the counter that the record does not show, though it is long enough for it
        // and has two samples or more in it, where the record is so low that the noise is counted.
        let sample_ps = s.acq().derive().sample_ps();
        let shows_ps = 2 * sample_ps..=u64::from(s.depth.samples()) * sample_ps / MIN_PERIODS;
        let counted = cm.hidden && cm.noise_counts(s, ch) && !clipped;
        if let Some(p) = cm.period_ps.filter(|p| counted && shows_ps.contains(p)) {
            self.floor_tb[c] = self.floor_tb[c].max(Some(fit_tb(p)));
        }
        let floor = self.floor_tb[c];
        let above = |p: u64| Some(fit_tb(p)) > floor;
        // A record at the rail has no period of its own: it keeps the counter's above the floor.
        if cm.hidden && floor.is_some() && !(clipped && cm.period_ps.is_some_and(above)) {
            (cm.period_ps, cm.hidden) = (cm.record_ps, false);
        }
        // The looks showed a flat record at GND to be noise: so is the period it shows, and that of
        // any flat record up to `SLOW_LOOK_RANGE`, where the counter counts the noise.
        let at_rest = cm.level.flat()
            && (range <= SLOW_LOOK_RANGE || cm.at_gnd() && self.look[c].taken == MAX_LOOKS);
        let kept = |p: u64| above(p) || !too_fast && fit_tb(p) >= s.tb;
        cm.period_ps = cm.period_ps.filter(|&p| kept(p) && (cm.hidden || !at_rest));
        // The look at the search end (`slow_look`) shows a signal from `COUNTED_CODES` on: a lower
        // one is the hum of an open input, which the range it goes back to does not show. Above
        // `SLOW_LOOK_RANGE` hum that low is flat.
        let hum = i32::from(cm.level.p2p) < COUNTED_CODES
            && s.tb == TB_NO_EDGE_MAX
            && range <= SLOW_LOOK_RANGE
            && self.look[c].from.is_some();
        if low && !cm.hidden || hum {
            cm.level.p2p = 0;
            (cm.period_ps, cm.hidden) = (None, false);
        }
        cm
    }
}
