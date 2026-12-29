//! Range and position of one channel after a pass, for a signal with a period and for a slow one.

use super::look::{FLAT_FIT_RANGES, Look, MAX_LOOKS};
use super::{
    Autoset, COUNTED_CODES, ChMeas, Levels, Refit, SMALL_LOOK_RANGE, TB_NO_EDGE_MAX, centre_pos,
    code_uv, fit_range, fits,
};
use crate::channel::ChannelId;
use crate::fe::{Channel, RANGE_MAX, RANGE_MIN, vdiv_uv};
use crate::setup::Setup;
use core::num::NonZeroU8;

/// The range after a closest look, begun at `from`, that clipped: a signal flat at `from` fits it.
fn after_clipped_look(from: u8) -> u8 {
    from.saturating_sub(FLAT_FIT_RANGES).max(SMALL_LOOK_RANGE + 1)
}

impl Autoset {
    /// Adds the levels of `cm`, channel `ch` at Setup `s`; true = they move from record to record.
    pub(super) fn levels_move(&mut self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> bool {
        let old = s.ch[ch.index()];
        let range = old.range.clamp(RANGE_MIN, RANGE_MAX);
        let new = Levels::of(cm, range, old.pos, self.clip_limit());
        let levels = self.still(ch).map_or(new, |l| l.with(new));
        self.levels[ch.index()].insert(levels).move_apart()
    }

    /// The levels of channel `ch` in its records without a period.
    pub(super) fn still(&self, ch: ChannelId) -> Option<Levels> {
        self.levels[ch.index()].filter(|l| !l.signal)
    }

    /// `fit_slow` beside a channel with a period. The pass at `TB_SLOW` comes last and measures a
    /// slow signal again, but where the counter counts the noise it can be a fast one of which the
    /// record `cm` shows no period: that is looked at first, taller at a smaller range.
    /// `both_slow`: beside another slow one; one that clips is then measured again at once.
    pub(super) fn fit_slow_beside(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        both_slow: bool,
    ) -> (Channel, Refit) {
        self.look[ch.index()].from = None;
        self.fitted[ch.index()] = false;
        let (n, refit) = self.fit_slow(s, ch, cm);
        if both_slow {
            return (n, refit);
        }
        let look = n.range < s.ch[ch.index()].range && cm.noise_counts(s, ch);
        (n, if look { Refit::Look } else { Refit::Settled })
    }

    /// Channel `ch` with the range and position for all levels a slow signal showed, `cm` at Setup
    /// `s` the last of them; to be measured again only when that one clips.
    pub(super) fn fit_slow(&self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> (Channel, Refit) {
        let mut n = s.ch[ch.index()];
        let Some(l) = self.one_slow_levels().or(self.levels[ch.index()]) else {
            return (n, Refit::Settled);
        };
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        n.range = fit_range(l.vpp_uv(cm, range), l.mid_uv().unsigned_abs());
        let mut refit = Refit::Settled;
        if cm.level.clipped_at(self.clip_limit()) && range < RANGE_MAX {
            n.range = n.range.max(range + 2).min(RANGE_MAX);
            refit = Refit::Range;
        }
        n.pos = l.centre_pos(n.range);
        (n, refit)
    }

    /// `fit` of channel `ch`, whose levels move, unless its record `cm` at Setup `s` is a part of a
    /// slow signal: it has no period. While the search goes on, that one takes no smaller range, as
    /// the next part would clip there. Where the search ends, a part as tall as the counter needs
    /// (`end_tb`) gets the range and position for all levels the signal showed: centred alone, it
    /// can put another part off the screen.
    pub(super) fn fit_part(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        fit: (Channel, Refit),
    ) -> (Channel, Refit) {
        let old = s.ch[ch.index()];
        if cm.period_ps.is_some() {
            return fit;
        }
        if s.tb < TB_NO_EDGE_MAX {
            let smaller = fit.1 == Refit::Range && fit.0.range < old.range;
            return if smaller { (old, Refit::Settled) } else { fit };
        }
        let tall = i32::from(cm.level.p2p) >= COUNTED_CODES;
        let Some(l) = self.still(ch).filter(|_| tall && !cm.level.clipped_at(self.clip_limit()))
        else {
            return fit;
        };
        let mut n = old;
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        let coarsest = l.coarsest_range().max(range);
        n.range =
            self.fit_from(ch, coarsest, false, l.vpp_uv(cm, range), l.mid_uv().unsigned_abs());
        n.pos = l.centre_pos(n.range);
        (n, if n.range == range { Refit::Settled } else { Refit::Range })
    }

    /// `n`, channel `ch` clipped at the closest look as `cm`, at the range for a signal that fits
    /// the flat record at `from`. It can be a few codes tall there, too low for the counter: a
    /// timebase that shows its period is kept.
    fn after_closest_look(
        &self,
        mut n: Channel,
        ch: ChannelId,
        cm: &ChMeas,
        from: u8,
    ) -> (Channel, Refit) {
        n.range = after_clipped_look(from);
        n.pos = self.levels[ch.index()].map_or(0, |l| l.centre_pos(n.range));
        (n, if cm.period_ps.is_some() { Refit::Range } else { Refit::Look })
    }

    /// `fit_channel` for a record `cm` that clips and has a larger range left.
    fn fit_clipped(&mut self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> (Channel, Refit) {
        let c = ch.index();
        let mut n = s.ch[c];
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        n.pos = 0;
        self.fitted[c] = false;
        if let (Some(from), SMALL_LOOK_RANGE) = (self.look[c].from.map(NonZeroU8::get), range) {
            return self.after_closest_look(n, ch, cm, from);
        }
        // The flat record held a part of a slow signal: its height is still unknown. Back at the
        // range before the look, and measured there at the timebase of the period. After a closer
        // look, which a flat one at a larger range led to, that is a few ranges up. So it is
        // without a period at the end of the search, as no pass at a slower one comes.
        if let Some(from) = self.look[c].from.take().map(NonZeroU8::get) {
            let back = Channel { range: from, ..n };
            match cm.period_ps {
                Some(_) if self.look[c].taken == 1 => return (back, Refit::Look),
                None if s.tb < TB_NO_EDGE_MAX => return (back, Refit::Settled),
                _ => self.look[c].end_looks(),
            }
        }
        n.range = (range + 2).min(RANGE_MAX);
        (n, Refit::Range)
    }

    /// `n`, channel `ch` in a look `from` a range, of which the counter alone saw the signal. The
    /// first look is repeated at a timebase that shows it; a later one waits for that timebase, as
    /// the other channel may set another. After the last pass none comes: the range of the look
    /// was fitted to no signal.
    fn hidden_look(&mut self, mut n: Channel, ch: ChannelId, from: u8) -> (Channel, Refit) {
        let c = ch.index();
        if self.look[c].taken == 1 || !self.passes_left() {
            self.look[c].from = None;
            (n.range, n.pos) = (from, 0);
        }
        (n, Refit::Settled)
    }

    /// Channel `ch` with the range and position for its signal, measured as `cm` at Setup `s`:
    /// unchanged when the record hides the signal, 2 ranges up when it clips, back at the range the
    /// look started from when the look shows only noise. `beside_signal`, where each pass is one
    /// more for the other channel, one look must do: the closest one, at GND as the offset of a
    /// large range is many divisions there, and the one that fits the flat record when it clips.
    pub(super) fn fit_channel(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        beside_signal: bool,
    ) -> (Channel, Refit) {
        let c = ch.index();
        let mut n = s.ch[c];
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        let hidden = cm.hidden_until(s.tb).is_some();
        if let (true, Some(from)) = (hidden, self.look[c].from.map(NonZeroU8::get)) {
            return self.hidden_look(n, ch, from);
        }
        let clipped = cm.level.clipped_at(self.clip_limit());
        if clipped {
            self.levels[c] = self.still(ch);
            if range < RANGE_MAX {
                return self.fit_clipped(s, ch, cm);
            }
        }
        if hidden {
            return (n, Refit::Settled); // judged at a timebase that shows the signal
        }
        if cm.period_ps.is_some() && !(clipped || cm.level.flat()) {
            self.levels[c] = Some(Levels::of_signal(cm, range, s.ch[c].pos));
        }
        let one_code_uv = code_uv(range).unsigned_abs();
        // The range also keeps the offset on screen (else small AC on a large DC oscillates).
        let centre = centre_milli_code(cm, s.ch[c].pos);
        let centre_uv = i64::from(centre).unsigned_abs() * one_code_uv / 1000;
        let vpp_uv = u64::from(cm.level.p2p) * one_code_uv;
        let fit = self.fit_from(ch, range, clipped, vpp_uv, centre_uv);
        // A flat channel with an offset zooms in to the offset's range (a small ripple on a rail
        // shows up there and is fitted next pass); one at GND keeps its range or is looked at.
        let noise = cm.level.flat() && cm.at_gnd() && fits(0, centre_uv, range);
        // a record of 0 codes can hide a signal of up to 1 code
        let look = fit_range(vpp_uv.max(one_code_uv), centre_uv);
        let from = self.look[c].from.take().map(NonZeroU8::get);
        // above that range a flat look leaves a sine of 10 mVpp possible
        let closer = from.is_some() && noise && range > SMALL_LOOK_RANGE;
        if from.is_some() && !closer {
            self.look[c].end_looks();
        }
        let refit;
        (n.range, refit) = match from {
            _ if noise && look < range && self.look[c].taken < MAX_LOOKS && self.passes_left() => {
                let taken = (self.look[c].taken + 1).min(MAX_LOOKS);
                self.look[c] = Look { taken, from: Look::back_to(from.unwrap_or(range)) };
                // not again after one that clipped: the range that fits this record tells
                let clipped = from.is_some_and(|from| range == after_clipped_look(from));
                if beside_signal && !clipped && !cm.off_gnd() && look > SMALL_LOOK_RANGE {
                    (n.range, n.pos) = (SMALL_LOOK_RANGE, 0);
                    self.fitted[c] = false;
                    return (n, Refit::Look);
                }
                (look, if closer && !beside_signal { Refit::CloserLook } else { Refit::Look })
            }
            Some(from) if cm.level.flat() => (from, Refit::Settled),
            _ if noise || fit == range => (range, Refit::Settled),
            _ => {
                // Noise can be as tall as a small signal: the smaller range tells them apart.
                if fit < range && !cm.level.flat() && cm.noise_counts(s, ch) {
                    self.look[c].from = Look::back_to(from.unwrap_or(range));
                    self.look[c].end_looks();
                }
                (fit, Refit::Range)
            }
        };
        let vdiv = |range| u64::from(vdiv_uv(range));
        n.pos = centre_pos(centre, vdiv(range), vdiv(n.range));
        self.fitted[c] = cm.period_ps.is_some() && n.range == range;
        (n, refit)
    }
}

/// What a channel measured as `cm` with the GND marker at `pos` is sized and centred around, in
/// milli-codes from the marker: the middle of its lowest and highest point. The mean of a narrow
/// pulse is near one of them, and the other one would be off the screen. A flat record has a level
/// and noise: its mean, which is finer than a code.
fn centre_milli_code(cm: &ChMeas, pos: i32) -> i32 {
    if cm.level.flat() {
        return cm.level.mean_milli_code;
    }
    (2 * (i32::from(cm.min) - pos) + i32::from(cm.level.p2p)) * 500
}
