//! Key events from the debounced held key (fw keypad, polled every main-loop pass). The keypad
//! reports one held pattern; this turns it into presses:
//!   idle -> key            press (repeat 0)
//!   single key -> chord    press of the chord (Up+Down = Key::UpDown,
//!                          Left+Right = Key::LeftRight; manual p12/p13)
//!   arrow held             repeats after REPEAT_DELAY_MS, then every REPEAT_PERIOD_MS
//!                          (repeat = 1, 2, ...)
//!   anything else          nothing until idle (chord -> single, key -> other key, unknown
//!                          pattern), so releasing a chord one key at a time does not press
//!                          the remaining key.
//! Only the four arrows repeat (never F-keys: their 400 ms confirm, or the other one-shot keys).
//! `step_mult(repeat)` is the held-key acceleration of the consumers (cursor lines, ...).

use crate::timers::reached;
use ui::menu::Key;

/// First repeat after this hold time.
pub const REPEAT_DELAY_MS: u32 = 500;
/// Repeat period after the first repeat.
pub const REPEAT_PERIOD_MS: u32 = 100;

/// Held-arrow step multiplier by the repeat number (x1, x5 from repeat 6, x25 from repeat 16);
/// defined in fpgamap (channel position and trigger level use it there), shared here with the
/// cursor lines.
pub use scope_core::focus::step_mult;

/// What the keypad holds at a poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Idle,
    Key(Key),
    /// A pattern that is no key (e.g. three keys).
    Unknown,
}

/// One key event: the key and its repeat number (0 = the press itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub key: Key,
    pub repeat: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    /// `key` pressed; the next repeat is due at `next_ms` (arrows only).
    Down {
        key: Key,
        next_ms: u32,
        repeat: u16,
    },
    /// No event until idle.
    Blocked,
}

#[derive(Clone, Copy, Debug)]
pub struct Repeater {
    state: State,
}

impl Default for Repeater {
    fn default() -> Self {
        Self::new()
    }
}

fn is_arrow(k: Key) -> bool {
    matches!(k, Key::Up | Key::Down | Key::Left | Key::Right)
}

fn is_chord(k: Key) -> bool {
    matches!(k, Key::UpDown | Key::LeftRight)
}

impl Repeater {
    pub const fn new() -> Repeater {
        Repeater { state: State::Idle }
    }

    /// Feed the held key at `now_ms` (every pass; at most one event per call).
    pub fn update(&mut self, held: Held, now_ms: u32) -> Option<Press> {
        let k = match held {
            Held::Idle => {
                self.state = State::Idle;
                return None;
            }
            Held::Unknown => {
                self.state = State::Blocked;
                return None;
            }
            Held::Key(k) => k,
        };
        match self.state {
            State::Idle => {
                self.state = State::Down {
                    key: k,
                    next_ms: now_ms.wrapping_add(REPEAT_DELAY_MS),
                    repeat: 0,
                };
                Some(Press { key: k, repeat: 0 })
            }
            State::Down { key, next_ms, repeat } if key == k => {
                if !is_arrow(k) || !reached(now_ms, next_ms) {
                    return None;
                }
                let repeat = repeat.saturating_add(1);
                // a pass a whole period late (a stall) owes no missed repeats: the pace restarts
                // here
                let late = now_ms.wrapping_sub(next_ms) >= REPEAT_PERIOD_MS;
                let from = if late { now_ms } else { next_ms };
                self.state =
                    State::Down { key: k, next_ms: from.wrapping_add(REPEAT_PERIOD_MS), repeat };
                Some(Press { key: k, repeat })
            }
            State::Down { key, .. } if !is_chord(key) && is_chord(k) => {
                self.state = State::Blocked;
                Some(Press { key: k, repeat: 0 })
            }
            State::Down { .. } | State::Blocked => {
                self.state = State::Blocked;
                None
            }
        }
    }
}

/// Longest console hold (`KEY <name> HOLD <ms>`).
pub const CONSOLE_HOLD_MAX_MS: u32 = 10_000;

/// A key held by the console (`KEY <name> HOLD <ms>`): while active it replaces the scanned keypad
/// value as the `Held` input of the per-pass `Repeater::update` (same path as a physically held
/// key); after `until_ms` it gives one `Idle` pass (the release), then hands back to the scan.
#[derive(Debug)]
pub struct ConsoleHold {
    /// Index into `Key::ALL` + 1; 0 = not active.
    key: u8,
    until_ms: u32,
    /// `held` gave the key once (a hold shorter than a pass still gives one press).
    served: bool,
}

impl Default for ConsoleHold {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsoleHold {
    pub const fn new() -> ConsoleHold {
        ConsoleHold { key: 0, until_ms: 0, served: false }
    }

    /// Hold `key` from `now_ms` for `ms` (1..=CONSOLE_HOLD_MAX_MS), else refused with false; also
    /// refused while an earlier hold has not ended (the repeater would see a key change with no
    /// release between and block).
    pub fn start(&mut self, key: Key, ms: u32, now_ms: u32) -> bool {
        let Some(i) = Key::ALL.iter().position(|k| *k == key) else { return false };
        if ms == 0 || ms > CONSOLE_HOLD_MAX_MS || self.key != 0 {
            return false;
        }
        self.until_ms = now_ms.wrapping_add(ms);
        self.key = i as u8 + 1;
        self.served = false;
        true
    }

    /// The `Held` value to feed `Repeater::update` at `now_ms` given the scanned one.
    pub fn held(&mut self, scanned: Held, now_ms: u32) -> Held {
        let k = self.key;
        if k == 0 {
            return scanned;
        }
        if self.served && reached(now_ms, self.until_ms) {
            self.key = 0;
            Held::Idle
        } else {
            self.served = true;
            Held::Key(Key::ALL[k as usize - 1])
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{vec, vec::Vec};

    fn feed(r: &mut Repeater, held: Held, from: u32, to: u32) -> Vec<(u32, Press)> {
        (from..to).step_by(3).filter_map(|t| r.update(held, t).map(|p| (t, p))).collect()
    }

    #[test]
    fn press_once_for_non_arrows() {
        let mut r = Repeater::new();
        let ev = feed(&mut r, Held::Key(Key::F1), 0, 3000);
        assert_eq!(ev, vec![(0, Press { key: Key::F1, repeat: 0 })]);
        assert_eq!(r.update(Held::Idle, 3000), None);
        assert_eq!(r.update(Held::Key(Key::F1), 3003), Some(Press { key: Key::F1, repeat: 0 }));
    }

    #[test]
    fn arrow_repeats_after_delay_then_period() {
        let mut r = Repeater::new();
        let ev = feed(&mut r, Held::Key(Key::Left), 0, 1000);
        let times: Vec<u32> = ev.iter().map(|e| e.0).collect();
        // polls every 3 ms: the first poll at or past 500, 600, 700, ...
        assert_eq!(times, vec![0, 501, 600, 702, 801, 900]);
        assert_eq!(ev.iter().map(|e| e.1.repeat).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4, 5]);
    }

    /// APP-72: a stall with an arrow held gives one repeat, not the missed ones in the next passes
    /// (that would jump the value, from repeat 16 on x25): the next is due one period later.
    #[test]
    fn a_stall_gives_one_repeat_then_the_pace_goes_on() {
        let mut r = Repeater::new();
        assert!(r.update(Held::Key(Key::Up), 0).is_some());
        assert_eq!(r.update(Held::Key(Key::Up), 750).map(|p| p.repeat), Some(1));
        assert_eq!(r.update(Held::Key(Key::Up), 751), None);
        assert_eq!(r.update(Held::Key(Key::Up), 849), None);
        assert_eq!(r.update(Held::Key(Key::Up), 850).map(|p| p.repeat), Some(2));
        // on time (a pass 1 ms late) the pace keeps its grid: due 950, taken at 951, next due 1050
        assert_eq!(r.update(Held::Key(Key::Up), 951).map(|p| p.repeat), Some(3));
        assert_eq!(r.update(Held::Key(Key::Up), 1049), None);
        assert_eq!(r.update(Held::Key(Key::Up), 1050).map(|p| p.repeat), Some(4));
    }

    #[test]
    fn chord_from_single_and_release_one_by_one() {
        let mut r = Repeater::new();
        assert_eq!(r.update(Held::Key(Key::Left), 0), Some(Press { key: Key::Left, repeat: 0 }));
        assert_eq!(
            r.update(Held::Key(Key::LeftRight), 40),
            Some(Press { key: Key::LeftRight, repeat: 0 })
        );
        // chord held: no repeat; one key released: no press of the other; idle re-arms.
        assert!(feed(&mut r, Held::Key(Key::LeftRight), 41, 2000).is_empty());
        assert_eq!(r.update(Held::Key(Key::Right), 2000), None);
        assert!(feed(&mut r, Held::Key(Key::Right), 2001, 3000).is_empty());
        assert_eq!(r.update(Held::Idle, 3000), None);
        assert_eq!(
            r.update(Held::Key(Key::UpDown), 3001),
            Some(Press { key: Key::UpDown, repeat: 0 })
        );
    }

    #[test]
    fn rollover_and_unknown_block_until_idle() {
        let mut r = Repeater::new();
        assert!(r.update(Held::Key(Key::F2), 0).is_some());
        assert_eq!(r.update(Held::Key(Key::F3), 10), None);
        assert_eq!(r.update(Held::Key(Key::F3), 900), None);
        assert_eq!(r.update(Held::Idle, 901), None);
        assert!(r.update(Held::Key(Key::Up), 902).is_some());
        assert_eq!(r.update(Held::Unknown, 903), None);
        assert_eq!(r.update(Held::Key(Key::Up), 2000), None, "no press after an unknown pattern");
        // Chord -> chord (Left+Right -> Up+Down cannot happen without passing a pattern; blocked
        // anyway).
        assert_eq!(r.update(Held::Key(Key::LeftRight), 2001), None);
    }

    #[test]
    fn ms_wrap() {
        let mut r = Repeater::new();
        let t0 = u32::MAX - 200;
        assert!(r.update(Held::Key(Key::Down), t0).is_some());
        assert_eq!(r.update(Held::Key(Key::Down), t0.wrapping_add(499)), None);
        assert_eq!(r.update(Held::Key(Key::Down), t0.wrapping_add(500)).map(|p| p.repeat), Some(1));
    }

    #[test]
    fn step_mult_table() {
        let m: Vec<i32> =
            [0u16, 1, 5, 6, 15, 16, 17, 1000, u16::MAX].iter().map(|&r| step_mult(r)).collect();
        assert_eq!(m, vec![1, 1, 1, 5, 5, 25, 25, 25, 25]);
    }

    #[test]
    fn multiplier_follows_the_hold_time() {
        // x1 up to 0.9 s of hold, x5 from 1.0 s, x25 from 2.0 s (polls every 3 ms).
        let mut r = Repeater::new();
        let ev = feed(&mut r, Held::Key(Key::Right), 0, 2200);
        let at = |t: u32| ev.iter().find(|e| e.0 >= t).map(|e| step_mult(e.1.repeat)).unwrap();
        assert_eq!(
            (at(0), at(501), at(900), at(1000), at(1900), at(2000), at(2100)),
            (1, 1, 1, 5, 5, 25, 25)
        );
    }

    /// Drive a Repeater like the fw main loop (polls every 3 ms, scan idle) with a console hold;
    /// returns the events.
    fn hold_events(key: Key, ms: u32, until: u32) -> Vec<(u32, Press)> {
        let (mut r, mut h) = (Repeater::new(), ConsoleHold::new());
        assert!(h.start(key, ms, 0));
        (0..until)
            .step_by(3)
            .filter_map(|t| r.update(h.held(Held::Idle, t), t).map(|p| (t, p)))
            .collect()
    }

    fn mults(ev: &[(u32, Press)]) -> Vec<i32> {
        let mut m: Vec<i32> = ev.iter().map(|e| step_mult(e.1.repeat)).collect();
        m.dedup();
        m
    }

    #[test]
    fn hold_3000_on_right_is_the_x1_x5_x25_step_sequence() {
        let ev = hold_events(Key::Right, 3000, 4000);
        assert_eq!(mults(&ev), vec![1, 5, 25]);
        // same events as the physical key held for 3 s (feed() = 3 ms polls)
        let mut r = Repeater::new();
        assert_eq!(ev, feed(&mut r, Held::Key(Key::Right), 0, 3000));
        assert!(ev.iter().all(|e| e.0 < 3000), "no event after the release");
        // x5 starts at 1.0 s of hold: HOLD 1000 is x1 only, HOLD 1500 reaches x5, none reaches x25
        assert_eq!(mults(&hold_events(Key::Right, 1000, 3000)), vec![1]);
        assert_eq!(mults(&hold_events(Key::Right, 1500, 3000)), vec![1, 5]);
    }

    #[test]
    fn hold_releases_and_a_new_press_works_again() {
        let (mut r, mut h) = (Repeater::new(), ConsoleHold::new());
        assert!(h.start(Key::Left, 100, 1000));
        assert_eq!(
            r.update(h.held(Held::Idle, 1000), 1000),
            Some(Press { key: Key::Left, repeat: 0 })
        );
        assert_eq!(
            h.held(Held::Key(Key::F1), 1050),
            Held::Key(Key::Left),
            "physical keys idle while held"
        );
        assert_eq!(h.held(Held::Key(Key::F1), 1100), Held::Idle, "release pass");
        assert_eq!(h.held(Held::Key(Key::F1), 1103), Held::Key(Key::F1), "scan again");
        assert_eq!(r.update(Held::Idle, 1100), None);
        assert!(r.update(Held::Key(Key::Left), 1200).is_some());
    }

    /// APP-74: a hold shorter than one pass still gives its press (the reply says yes).
    #[test]
    fn a_hold_shorter_than_a_pass_gives_one_press() {
        let mut hold = ConsoleHold::new();
        let mut r = Repeater::new();
        assert!(hold.start(Key::F1, 1, 0));
        let first = r.update(hold.held(Held::Idle, 10), 10);
        assert_eq!(first, Some(Press { key: Key::F1, repeat: 0 }));
        assert_eq!(hold.held(Held::Idle, 20), Held::Idle);
        assert_eq!(r.update(Held::Idle, 20), None);
    }

    #[test]
    fn hold_refuses_zero_and_over_10_s() {
        let mut h = ConsoleHold::new();
        assert!(!h.start(Key::Up, 0, 0));
        assert!(!h.start(Key::Up, 10_001, 0));
        assert_eq!(h.held(Held::Idle, 5), Held::Idle);
        assert!(h.start(Key::Up, 10_000, 0));
    }

    #[test]
    fn a_second_hold_is_refused_until_the_first_has_ended() {
        let (mut r, mut h) = (Repeater::new(), ConsoleHold::new());
        assert!(h.start(Key::F1, 1000, 0));
        assert!(!h.start(Key::F2, 100, 10), "F2 would block the repeater: no release between");
        r.update(h.held(Held::Idle, 3), 3);
        assert!(!h.start(Key::F2, 100, 20));
        assert_eq!(h.held(Held::Idle, 1000), Held::Idle);
        assert!(h.start(Key::F2, 100, 1003), "the first hold has ended");
    }
}
