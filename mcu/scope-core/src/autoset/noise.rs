//! The noise of an input that the FPGA counter counts, told from a signal.

use super::{
    Autoset, COUNTED_CODES, ChMeas, Counted, LevelSample, MIN_PERIODS, SMALL_LOOK_RANGE,
    TB_DEFAULT, TB_FAST, TB_NO_EDGE_MAX, TB_SLOW, code_uv,
};
use crate::acq::{ROLL_FROM_TB, TRIG_HYST, edge_hyst};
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

impl Autoset {
    /// The measure `cm` of channel `ch` at Setup `s` as the passes judge it: up to
    /// `SMALL_LOOK_RANGE` one below `least_codes` is that of a flat input, its period that of the
    /// noise. A taller one has the period its record shows, as the counter can count the noise on
    /// it. A counter period that the record does not show (too long for it, or perhaps an alias)
    /// is looked at first: noise only makes the counter's shorter, so a record with a shorter one
    /// yet shows the noise on a part of a slower signal.
    /// The look at the search end (`slow_look`) shows a signal from `COUNTED_CODES` on: a lower one
    /// is the hum of an open input, which the range it goes back to does not show.
    pub(super) fn or_noise(&mut self, s: &Setup, ch: ChannelId, cm: ChMeas) -> ChMeas {
        let c = ch.index();
        let at_rest = ChMeas {
            level: LevelSample { p2p: 0, ..cm.level },
            period_ps: None,
            hidden: false,
            ..cm
        };
        if cm.can_be_slow(s, ch) {
            // The counter has a period of any fast signal: one it had none of, here or in the
            // passes that showed its levels move, is slow. The record must be longer than a level
            // block of the counter.
            let moved = || self.still(ch).is_some_and(|l| l.move_apart());
            if s.tb >= ROLL_FROM_TB && (!cm.hidden || moved()) {
                self.counted[c] = Counted::NoiseOnSlow;
            }
            if self.counted[c] == Counted::NoiseOnSlow {
                return ChMeas { period_ps: cm.record_ps, hidden: false, ..cm };
            }
            // too long for this record not to show the counter's period, unless that is an alias
            if cm.hidden_until(s.tb).is_some_and(|own| own < s.tb) {
                self.counted[c] = Counted::Unproven;
                self.levels_move(s, ch, &cm);
                return cm;
            }
        }
        if self.counted[c] == Counted::Unproven && s.trig_source == ch {
            // This pass has the timebase of that period. A signal that has it is as tall here, one
            // too slow for the counter shows a small part of its height.
            self.counted[c] = Counted::Signal;
            let range = s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX);
            let height_uv = self.still(ch).map_or(0, |l| l.ends_uv().1 - l.ends_uv().0);
            if 2 * i64::from(cm.level.p2p) * code_uv(range) < height_uv {
                self.counted[c] = Counted::NoiseOnSlow;
                self.fast_look = true;
                self.resume_tb = Some(TB_SLOW);
                return ChMeas { period_ps: None, hidden: false, ..cm };
            }
        }
        if !cm.noise_counts(s, ch) {
            let low = i32::from(cm.level.p2p) < COUNTED_CODES;
            let rests = low && s.tb == TB_NO_EDGE_MAX && self.look[c].from.is_some();
            return if rests { at_rest } else { cm };
        }
        let tall = i16::from(cm.level.p2p) >= least_codes(s.ch[c].range, s.bw_limit[c]);
        let own = ChMeas { period_ps: cm.record_ps, hidden: false, ..cm };
        let sampled = cm.sampled(s);
        if tall && (!cm.hidden || sampled && own.period_ps > cm.period_ps) {
            return own;
        }
        // the record would show the period of the counter, if a signal had it
        let record_ps = u64::from(s.depth.samples()) * s.acq().derive().sample_ps();
        let held = cm.period_ps.is_some_and(|counted| MIN_PERIODS * counted <= record_ps);
        let shown = cm.hidden_until(s.tb).is_none() || held && (s.tb <= TB_FAST || sampled);
        let noise = matches!(self.counted[c], Counted::Noise | Counted::NoiseOnSlow);
        if !(shown || noise) {
            return cm;
        }
        if cm.period_ps.is_some() && !noise {
            self.counted[c] = Counted::Noise;
            // the noise chose the timebases up to here
            self.resume_tb = Some(TB_DEFAULT);
        }
        if tall {
            return own;
        }
        at_rest
    }

    /// The measure `cm` of the source `ch` at Setup `s`: up to `SMALL_LOOK_RANGE` without a period
    /// that may be that of the noise while a slower timebase is still to be looked at.
    pub(super) fn noise_waits(&self, s: &Setup, ch: ChannelId, cm: ChMeas) -> ChMeas {
        let small = s.ch[ch.index()].range <= SMALL_LOOK_RANGE;
        let waits = small && !cm.real(s, ch) && self.resume_tb.is_some_and(|resume| resume > s.tb);
        ChMeas { period_ps: cm.period_ps.filter(|_| !waits), ..cm }
    }
}
