//! What the `:DMM` sets asked the chip for, until its frames show it (`Session::queue_set`).
use crate::{Func, Reading, State};

/// Frames behind the keys of a `:DMM` set that end an ask the chip never shows (a refused key):
/// 2 s at one frame per `POLL_MS`.
pub const SET_END_FRAMES: u8 = 20;
/// Frames behind its keys in which the chip may still show the state from before them: 0.8 s at
/// one frame per `POLL_MS`.
pub(super) const SET_LAG_FRAMES: u8 = 8;

/// The chip keys of the `:DMM` sets on their way: queued, on the link, or sent with frames that may
/// still show the state before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    /// The function and input they lead to; None = no set switched them.
    pub(super) state: Option<SetAsk<State>>,
    /// The link runs a plan.
    pub(super) sending: bool,
    /// The waiting plan is that of a panel key, not of the sets.
    pub(super) key_waits: bool,
    /// REL and auto range as the sets asked for them; None = no set did.
    pub(super) rel: Option<FlagAsk>,
    pub(super) auto: Option<FlagAsk>,
}

/// A chip state a `:DMM` set asked for (a function and input, a chip flag): it counts until a frame
/// behind its own keys shows it, a function until the chip measured in it. A press the chip refused
/// is never shown: `SET_END_FRAMES` frames end it, then the frames tell again. REL is a toggle: a
/// set sent again before a frame shows the first must not press twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SetAsk<T> {
    pub(super) to: T,
    keys: SetKeys,
    /// Frames behind the keys that may show `to` from before them (`SET_LAG_FRAMES`, else 0).
    lag: u8,
    /// Frames until the ask ends: without being shown, or (`SetKeys::Shown`) with its stale frames
    /// over; 0 = settled.
    left: u8,
}

pub(super) type FlagAsk = SetAsk<bool>;

/// How far the keys of one `SetAsk` are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetKeys {
    Queued,
    OnLink,
    Sent,
    /// A frame showed the state; the stale ones run out.
    Shown,
}

impl<T: Copy + PartialEq> SetAsk<T> {
    pub(super) fn queued(to: T) -> SetAsk<T> {
        SetAsk { to, keys: SetKeys::Queued, lag: 0, left: SET_END_FRAMES }
    }

    /// An ask behind `before`. Where the chip shows `to` already and `before` leads away from it,
    /// the frames show `to`, the state between and `to` again: the first ones do not settle it.
    pub(super) fn behind(to: T, before: Option<SetAsk<T>>, shown: Option<T>) -> SetAsk<T> {
        let returns =
            before.is_some_and(|b| b.counts() && (b.lag > 0 || (b.to != to && shown == Some(to))));
        SetAsk { lag: if returns { SET_LAG_FRAMES } else { 0 }, ..SetAsk::queued(to) }
    }

    pub(super) fn counts(&self) -> bool {
        self.left > 0
    }

    /// The idle link takes the waiting plan (`starts`) or finds none.
    pub(super) fn link_idle(&mut self, starts: bool) {
        self.keys = match self.keys {
            SetKeys::Queued if starts => SetKeys::OnLink,
            SetKeys::OnLink => SetKeys::Sent,
            keys => keys,
        };
    }

    /// A frame arrived; `shown` = it shows `to`, which holds no measured value for `stale` frames
    /// behind the first one.
    pub(super) fn frame_in(&mut self, shown: bool, stale: u8) {
        match self.keys {
            SetKeys::Queued | SetKeys::OnLink => {}
            SetKeys::Sent if shown && self.lag == 0 => {
                (self.keys, self.left) = (SetKeys::Shown, stale);
            }
            SetKeys::Sent | SetKeys::Shown => {
                self.left = self.left.saturating_sub(1);
                self.lag = self.lag.saturating_sub(1);
            }
        }
    }

    /// A panel key replaces the waiting plan: keys the link never took ask for nothing. Those it
    /// took (`sending`: it runs a plan of the sets) still count, but the key may lead elsewhere:
    /// only for the time the chip needs to show them.
    pub(super) fn behind_a_key(self, sending: bool) -> Option<SetAsk<T>> {
        let keys = match self.keys {
            SetKeys::Queued if sending => SetKeys::OnLink,
            SetKeys::Queued => return None,
            keys => keys,
        };
        Some(SetAsk { keys, left: self.left.min(SET_LAG_FRAMES), ..self })
    }
}

/// Frames behind the first one of a new function that may still hold no measured value: continuity
/// and diode send count 0, a short, for up to 0.7 s; the others at most one frame.
fn stale_frames(func: Func) -> u8 {
    match func {
        Func::Cont | Func::Diode => 8,
        _ => 1,
    }
}

/// The function has manual ranges on its input: not mV / mA, continuity and diode.
fn has_ranges(s: State) -> bool {
    !s.input.is_low() && !matches!(s.func, Func::Cont | Func::Diode)
}

impl Asked {
    pub(super) fn link_idle(&mut self, starts: bool) {
        (self.sending, self.key_waits) = (starts, false);
        if let Some(s) = &mut self.state {
            s.link_idle(starts);
        }
        for flag in [&mut self.rel, &mut self.auto].into_iter().flatten() {
            flag.link_idle(starts);
        }
    }

    /// A frame arrived. Until it shows the function asked for, its flags are those of the old one.
    pub(super) fn frame_in(&mut self, r: &Reading) {
        if let Some(s) = &mut self.state {
            s.frame_in(r.state() == Some(s.to), stale_frames(s.to.func));
        }
        let tells = r.measuring() && !self.state.is_some_and(|s| s.counts());
        if let Some(rel) = &mut self.rel {
            rel.frame_in(tells && r.rel == rel.to, 0);
        }
        if let Some(auto) = &mut self.auto {
            // a function or input with one range need not show auto range
            let shown = r.auto == auto.to || !r.state().is_some_and(has_ranges);
            auto.frame_in(tells && shown, 0);
        }
    }

    /// What still counts once a panel key replaced the waiting plan.
    pub(super) fn behind_a_key(self) -> Option<Asked> {
        let state = self.state.and_then(|s| s.behind_a_key(self.sending));
        let [rel, auto] =
            [self.rel, self.auto].map(|f| f.and_then(|f| f.behind_a_key(self.sending)));
        let any = state.is_some() || rel.is_some() || auto.is_some();
        any.then_some(Asked { state, sending: self.sending, key_waits: true, rel, auto })
    }
}
