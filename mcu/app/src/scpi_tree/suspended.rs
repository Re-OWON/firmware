//! What a suspended message waits for: the query names it, the fw ends the wait, the resumed query
//! goes on or answers -230.

use scope_core::acq::READY_MAX_MS;
use scope_core::channel::ChannelId;

/// What a suspended query waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// `:DATa:WAVe:SCReen:CHn?`: a fresh record of channel `ch`. Its deadline and end are the
    /// read-out's (fpgamap `ScreenWait`); the resumed query gets it as `ScreenRead`.
    Record { ch: ChannelId },
    /// `:DECode:DATA?`: the decode job holds this list page; `list` = the event list is on, so its
    /// table moves to the page.
    Page { page: u8, list: bool },
    /// `:DECode:DATA?`: the part of the reply in the transport's buffer left; the resumed query
    /// goes on at `row` of its page.
    Room { row: u8 },
    /// A read of the record: the stop of RUN/STOP is written (`Remote::settle_stop`).
    Stop,
}

/// The one wait of a message between its runs. `:DECode:DATA?` takes it, so every run starts from
/// `Idle`; a message that is dropped leaves no wait (fw pass/usb_io.rs `pass_wait_start`: `Idle`
/// while no message is suspended).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Suspended {
    /// No query waits.
    #[default]
    Idle,
    /// The query suspended its message; the fw has not seen the need yet.
    Asked(Need),
    /// The fw works on the need since `since_ms`.
    Waiting { need: Need, since_ms: u32 },
    /// The need is met: the resumed query goes on.
    Continue(Need),
    /// `READY_MAX_MS` passed first: the resumed query answers -230.
    Late,
}

impl Suspended {
    /// The need of a query that suspended just now, returned once; its wait starts at `ms`.
    pub fn start(&mut self, ms: u32) -> Option<Need> {
        let Self::Asked(need) = *self else { return None };
        *self = Self::Waiting { need, since_ms: ms };
        Some(need)
    }

    /// One look at a running wait that is not for a record, `met` = its need is met. True = the
    /// wait ended, the fw resumes the message.
    pub fn poll(&mut self, ms: u32, met: bool) -> bool {
        let Self::Waiting { need, since_ms } = *self else { return false };
        if met {
            *self = Self::Continue(need);
        } else if ms.wrapping_sub(since_ms) >= READY_MAX_MS {
            *self = Self::Late;
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Need = Need::Page { page: 3, list: true };
    const ROOM: Need = Need::Room { row: 7 };

    #[test]
    fn a_need_is_returned_once_and_keeps_its_start_time() {
        for need in [PAGE, ROOM] {
            let mut r = Suspended::Asked(need);
            assert_eq!(r.start(100), Some(need));
            assert_eq!(r.start(900), None);
            assert_eq!(r, Suspended::Waiting { need, since_ms: 100 });
        }
    }

    #[test]
    fn a_met_need_continues_also_at_the_deadline() {
        for ms in [0, READY_MAX_MS - 1, READY_MAX_MS] {
            let mut r = Suspended::Waiting { need: ROOM, since_ms: 0 };
            assert!(r.poll(ms, true));
            assert_eq!(r, Suspended::Continue(ROOM));
        }
    }

    #[test]
    fn a_wait_is_late_at_the_deadline_across_the_clock_wrap() {
        let since_ms = u32::MAX - 5;
        let mut r = Suspended::Waiting { need: PAGE, since_ms };
        assert!(!r.poll(since_ms.wrapping_add(READY_MAX_MS - 1), false));
        assert_eq!(r, Suspended::Waiting { need: PAGE, since_ms });
        assert!(r.poll(since_ms.wrapping_add(READY_MAX_MS), false));
        assert_eq!(r, Suspended::Late);
    }

    #[test]
    fn only_a_running_wait_ends_and_only_a_new_need_starts() {
        for state in [Suspended::Idle, Suspended::Continue(PAGE), Suspended::Late] {
            let mut r = state;
            assert_eq!(r.start(0), None);
            assert!(!r.poll(READY_MAX_MS, true));
            assert_eq!(r, state);
        }
        let mut r = Suspended::Asked(PAGE);
        assert!(!r.poll(READY_MAX_MS, true), "the fw starts the wait first");
    }
}
