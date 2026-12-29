//! The closer look at a flat channel, and what a pass tells of a channel for that at the other one.

use super::{
    Autoset, ChMeas, FLAT_CODES, SMALL_LOOK_RANGE, TB_DEFAULT, TB_NO_EDGE_MAX, code_uv, fit_range,
};
use crate::channel::ChannelId;
use crate::fe::{Channel, PX_PER_DIV, RANGE_MAX, vdiv_uv};
use crate::setup::Setup;
use core::num::NonZeroU8;

/// Closer looks (`Look`) at one channel at most: one that shows a part of a slow signal or a level
/// off GND is repeated, which a signal in bursts could ask for until `MAX_PASSES`.
pub(super) const MAX_LOOKS: u8 = 3;

/// The closer look at a flat channel near GND: one pass at the range that would fit it as a signal
/// tells signal from noise (`FLAT_CODES`). Flat there too, it is looked at closer again, down to
/// `SMALL_LOOK_RANGE`: noise of 3 codes at 1 V/div asks for 50 mV/div, where 10 mVpp are 5 codes.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Look {
    /// Looks taken; `MAX_LOOKS` once one has told signal from noise.
    pub(super) taken: u8,
    /// The running pass is a look: the range to go back to when it shows only noise (a range is
    /// `RANGE_MIN` or more, never 0).
    pub(super) from: Option<NonZeroU8>,
}

impl Look {
    /// `from` of a look from `range`.
    pub(super) fn back_to(range: u8) -> Option<NonZeroU8> {
        NonZeroU8::new(range)
    }
}

/// What a pass tells of one channel, for the look at the other one.
#[derive(Clone, Copy)]
pub(super) struct Seen {
    /// `ChMeas::real`.
    pub(super) real: bool,
    /// That, and the timebase is the one that shows its period.
    pub(super) shown: bool,
    /// Real, or taller than noise.
    pub(super) signal: bool,
    /// The first look at it showed a period, and so does this pass: there is none to search.
    pub(super) found: bool,
}

impl Seen {
    /// One look at `ch` must do, the closest one: it is beside a signal. Not when its flat record
    /// shows the period of its own signal: that shows the height, too, and the look fits it.
    pub(super) fn one_look(seen: &[Seen; 2], ch: ChannelId) -> bool {
        seen[ch.other().index()].signal && !seen[ch.index()].found
    }
}

/// A signal of `FLAT_CODES` at one range is at most 8 divisions tall this many ranges below: the
/// look after a clipped one at `SMALL_LOOK_RANGE`.
pub(super) const FLAT_FIT_RANGES: u8 = 4;

/// The range of the look at the search end (50 mV/div): 32 mVpp are `COUNTED_CODES` there,
/// 400 mVpp around GND do not clip. Up to here the counter counts the noise of a flat record.
pub(super) const SLOW_LOOK_RANGE: u8 = SMALL_LOOK_RANGE + 1;

impl Look {
    /// No look follows the running one, or the one that has just told signal from noise.
    pub(super) fn end_looks(&mut self) {
        self.taken = MAX_LOOKS;
    }

    /// What `m`, measured at Setup `s` before this pass is judged, tells of channel `ch`.
    pub(super) fn seen(&self, s: &Setup, ch: ChannelId, m: Option<ChMeas>) -> Seen {
        let real = m.is_some_and(|cm| cm.real(s, ch));
        Seen {
            real,
            shown: real && m.is_some_and(|cm| cm.hidden_until(s.tb).is_none()),
            signal: real || s.ch[ch.index()].on && m.is_some_and(|cm| !cm.level.flat()),
            found: self.taken == 1
                && self.from.is_none()
                && m.is_some_and(|cm| cm.period_ps.is_some()),
        }
    }
}

/// A signal whose period is about the time of a pass (`fresh_ms`, 950 ms at a fast timebase) is at
/// one level in every pass, as a rail is. One pass waits this much longer (ms), half of that
/// period: it meets the signal at the other side of its mean. A signal that this longer pass meets
/// at the same level again (0.7 Hz, 1.4 Hz) moves between the other passes.
pub(super) const UNEVEN_MS: u32 = 475;

impl Autoset {
    /// Once per AUTO, before it ends: true = channel `ch`, final as `fitted`, stayed at one level
    /// off GND, and gets a look that waits longer. It has the smallest range measured at, where
    /// the level on the other side of GND is the most codes away.
    pub(super) fn uneven_look(&mut self, ch: ChannelId, fitted: &mut Channel) -> bool {
        let c = ch.index();
        let Some(levels) = self.still(ch).filter(|l| l.off_gnd() && self.uneven_after.is_none())
        else {
            return false;
        };
        self.next_waits_longer();
        self.look[c].from = Look::back_to(fitted.range);
        self.look[c].end_looks();
        // none that did not clip: the range fitted
        let range = Some(levels.clean_range.get()).filter(|r| *r <= RANGE_MAX);
        let range = range.unwrap_or(fitted.range);
        (fitted.range, fitted.pos) = (range, levels.centre_pos(range));
        true
    }

    /// After a look that shows channel `c` flat but off GND, so no open input: true = one more at
    /// the same range, as a slow signal leaves that level and a rail does not. The last one waits
    /// longer (`UNEVEN_MS`).
    pub(super) fn look_again(&mut self, ch: ChannelId, cm: &ChMeas) -> bool {
        let passes_left = self.passes_left();
        let look = &mut self.look[ch.index()];
        let again = look.from.is_some()
            && !cm.periodic()
            && cm.level.flat()
            && cm.off_gnd()
            && look.taken < MAX_LOOKS
            && passes_left;
        look.taken += u8::from(again);
        if again && look.taken == MAX_LOOKS && self.uneven_after.is_none() {
            self.next_waits_longer();
        }
        again
    }

    /// `n`, the Setup after `s` with the measures `m`, where it goes to the search end
    /// `TB_NO_EDGE_MAX`: a flat channel without a period is looked at closer there, at
    /// `SLOW_LOOK_RANGE` or the range that holds its level around GND. The records before are too
    /// short for a slow signal, and at the range before the looks a low one is a flat line at any
    /// timebase. The search takes this pass anyway: an input at rest costs no more time. A channel
    /// that goes back to a larger range is flat if its record would be flat there.
    pub(super) fn slow_look(&mut self, s: &Setup, m: &[Option<ChMeas>; 2], mut n: Setup) -> Setup {
        if n.tb != TB_NO_EDGE_MAX || s.tb >= TB_NO_EDGE_MAX {
            return n;
        }
        let parts = m.iter().zip(&mut self.look).zip(&self.levels);
        for (((cm, look), levels), (ch, old)) in parts.zip(n.ch.iter_mut().zip(&s.ch)) {
            let flat_uv = i64::from(FLAT_CODES) * code_uv(ch.range.max(old.range));
            let height_uv = |cm: &ChMeas| i64::from(cm.level.p2p) * code_uv(old.range);
            let flat = cm.is_some_and(|cm| cm.period_ps.is_none() && height_uv(&cm) < flat_uv);
            // the position is the level in whole codes: it can be up to one more
            let codes = ch.pos.unsigned_abs() + 1;
            let mean_uv = u64::from(codes * vdiv_uv(ch.range) / PX_PER_DIV as u32);
            // a code of a large range is taller than a small signal: the looks saw the level finer
            let seen_uv = levels.filter(|l| !l.signal).map(|l| l.beyond_uv());
            let mean_uv = seen_uv.map_or(mean_uv, |uv| uv.min(mean_uv));
            let range = fit_range(2 * mean_uv, mean_uv).max(SLOW_LOOK_RANGE);
            if flat && ch.on && range < ch.range && look.from.is_none() {
                look.from = Look::back_to(ch.range);
                look.end_looks();
                (ch.range, ch.pos) = (range, 0);
            }
        }
        n
    }

    /// While no source shows its period (`seen`): true = the look at channel `ch`, measured as `cm`
    /// at Setup `s`, goes on at the same range until `TB_DEFAULT`. A shorter record of a small
    /// signal shows its noise only, and the counter does not see the signal or counts the noise.
    pub(super) fn look_waits(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        seen: &[Seen; 2],
    ) -> bool {
        let c = ch.index();
        let other = seen[ch.other().index()];
        let waits = !(seen[c].real || other.shown)
            && self.look[c].from.is_some()
            && s.ch[c].range <= SMALL_LOOK_RANGE
            && s.tb < TB_DEFAULT
            && (cm.level.flat() || cm.hidden_until(s.tb).is_some())
            && self.passes_left();
        if waits && !other.found {
            self.resume_tb = Some(TB_DEFAULT);
        }
        waits
    }
}
