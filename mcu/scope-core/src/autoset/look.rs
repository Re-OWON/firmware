//! The closer look at a flat channel, and what a pass tells of a channel for that at the other one.

use super::ChMeas;
use crate::channel::ChannelId;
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
