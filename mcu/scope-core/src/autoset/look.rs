//! The closer look at a flat channel, and what a pass tells of a channel for that at the other one.

use super::{Autoset, ChMeas, SMALL_LOOK_RANGE, TB_DEFAULT};
use crate::channel::ChannelId;
use crate::fe::{Channel, RANGE_MAX};
use crate::setup::Setup;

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
    /// The running pass is a look: the range to go back to when it shows only noise.
    pub(super) from: Option<u8>,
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
        self.look[c].from = Some(fitted.range);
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
