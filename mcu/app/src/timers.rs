//! Timers: backlight time, auto dim, auto shutdown and turned-on time (HDS300 manual p20). Pure
//! logic; the fw feeds it the uptime ms. The options are `BACKLIGHT_MS`, `DIM_MS` and
//! `SHUTDOWN_MS`; a key press or remote use (SCPI / console, mass-storage transfer, Self-cal)
//! counts as activity. The behaviour per setting is in the README of this crate, section "Timers".

use fpgamap::glass::display::BACKLIGHT_MAX;
use scope_core::display_id::LampCurve;
use scope_core::user::{AUTO_DIM_OFF, BACKLIGHT_UNLIMITED, SHUTDOWN_UNLIMITED};
use ui::menu::{Setting, UserSettings};

mod hot;

/// Backlight-time options in ms (index = `Setting::BacklightTime`; None = Unlimited).
pub const BACKLIGHT_MS: [Option<u32>; 4] = [Some(30_000), Some(60_000), Some(120_000), None];
/// Auto-dim options in ms (index = `Setting::AutoDim`; None = Off).
pub const DIM_MS: [Option<u32>; 4] = [None, Some(15_000), Some(30_000), Some(60_000)];
/// The dimmed backlight duty (per mille, the scale of `Brightness`: 20 %); never above the chosen
/// Brightness.
pub const DIM_DUTY: u16 = 200;
/// Shutdown-time options in ms (index = `Setting::ShutdownTime`; None = Unlimited).
pub const SHUTDOWN_MS: [Option<u32>; 4] =
    [Some(10 * 60_000), Some(30 * 60_000), Some(60 * 60_000), None];

const _: () = assert!(
    BACKLIGHT_MS[BACKLIGHT_UNLIMITED as usize].is_none()
        && SHUTDOWN_MS[SHUTDOWN_UNLIMITED as usize].is_none()
        && DIM_MS[AUTO_DIM_OFF as usize].is_none()
);

/// What `poll` asks the fw to do now: `BacklightOff`, `Dim` and `Undim` changed the lamp, the fw
/// writes the duty of `Timers::lamp`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Due {
    Nothing,
    /// Backlight time passed: duty 0 (once per dark period).
    BacklightOff,
    /// Auto dim time passed on battery: duty `DIM_DUTY` (once per dim period).
    Dim,
    /// The dim stops applying (external power, Auto dim Off): restore the duty.
    Undim,
    /// Shutdown time passed: the key power-off path (settings save, power hold off).
    PowerOff,
}

/// What a key press does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyUse {
    /// The key acts as usual.
    Act,
    /// The key woke the backlight (restore the duty): it does not act.
    Wake,
    /// An auto-repeat of the waking hold: it does not act.
    Swallow,
}

/// The backlight state the duty follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lamp {
    /// The menu Brightness.
    Lit,
    /// Auto dim on battery: at most `DIM_DUTY`.
    Dim,
    /// Backlight time passed: duty 0 until a key.
    Dark,
}

impl Lamp {
    /// The backlight duty (per mille) from the menu Brightness (10 % .. 100 %).
    #[inline(always)] // part of `Timers::duty`, which runs in the hot screen pass
    fn duty(self, curve: LampCurve, settings: &UserSettings) -> u16 {
        let step = (u16::from(settings.get(Setting::Brightness)) + 1) * 10;
        let lit = match curve {
            LampCurve::Even => step * 10,
            LampCurve::Raised => (step * (step / 10) + 190).min(BACKLIGHT_MAX),
        };
        match self {
            Lamp::Lit => lit,
            Lamp::Dim => lit.min(DIM_DUTY),
            Lamp::Dark => 0,
        }
    }
}

/// What `Timers::key` did with a key event.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyDone {
    pub used: KeyUse,
    /// The key relit a dimmed or dark backlight: the caller writes the duty of `Timers::lamp`.
    pub relit: bool,
}

/// The menu option indices that `Timers::poll` compares its counts with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limits {
    pub backlight: u8,
    pub shutdown: u8,
    pub dim: u8,
}

impl Limits {
    /// The user's choices.
    pub fn chosen(settings: &UserSettings) -> Limits {
        Limits {
            backlight: settings.get(Setting::BacklightTime),
            shutdown: settings.get(Setting::ShutdownTime),
            dim: settings.get(Setting::AutoDim),
        }
    }

    /// The same choices with the backlight always lit (the sleep-current test).
    pub fn lit(self) -> Limits {
        Limits { backlight: BACKLIGHT_UNLIMITED, dim: AUTO_DIM_OFF, ..self }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Timers {
    last_key_ms: u32,
    last_activity_ms: u32,
    lamp: Lamp,
    curve: LampCurve,
    /// The hold that woke the backlight is still down (its repeats are swallowed).
    waking_hold: bool,
}

/// Option `index` of `table`, an index past the options = the last one (same clamp as the menu
/// draw).
fn option(table: &[Option<u32>; 4], index: u8) -> Option<u32> {
    table[(index as usize).min(table.len() - 1)]
}

/// `now` is at or past `due`, both of the same wrapping 32-bit counter (uptime ms or CPU cycles);
/// a due time counts as ahead for up to 2^31 of its units.
#[inline]
pub const fn reached(now: u32, due: u32) -> bool {
    now.wrapping_sub(due) < 0x8000_0000
}

fn passed(now_ms: u32, since_ms: u32, limit: Option<u32>) -> bool {
    limit.is_some_and(|l| now_ms.wrapping_sub(since_ms) >= l)
}

impl Timers {
    pub const fn new(now_ms: u32) -> Timers {
        Timers {
            last_key_ms: now_ms,
            last_activity_ms: now_ms,
            lamp: Lamp::Lit,
            curve: LampCurve::Even,
            waking_hold: false,
        }
    }

    /// The same timers for a display with the lamp `curve`.
    pub const fn with_curve(self, curve: LampCurve) -> Timers {
        Timers { curve, ..self }
    }

    pub fn lamp(&self) -> Lamp {
        self.lamp
    }

    /// Lit without a key (the sleep-current test, a Backlight time change by SCPI);
    /// true = the lamp changes from dark to lit, the caller writes the duty.
    pub fn light(&mut self) -> bool {
        core::mem::replace(&mut self.lamp, Lamp::Lit) != Lamp::Lit
    }

    /// A key event at `now_ms`; `repeat` = 0 for the press, > 0 for its auto-repeats
    /// (`keyrep::Press`).
    pub fn key(&mut self, now_ms: u32, repeat: u16) -> KeyDone {
        self.last_key_ms = now_ms;
        self.last_activity_ms = now_ms;
        let used = if self.lamp == Lamp::Dark {
            self.waking_hold = true;
            KeyUse::Wake
        } else if self.waking_hold && repeat > 0 {
            KeyUse::Swallow
        } else {
            self.waking_hold = false;
            KeyUse::Act
        };
        KeyDone { used, relit: self.light() }
    }

    /// A key event while a sleep-current test may run: `aborts_test` = this press just aborted it
    /// (the caller ended the test). The aborting press does not act.
    pub fn key_during_test(&mut self, now_ms: u32, repeat: u16, aborts_test: bool) -> KeyDone {
        if aborts_test {
            // the Backlight time and Auto dim count from this key; its auto-repeats do not act (as
            // after a waking press)
            self.last_key_ms = now_ms;
            self.last_activity_ms = now_ms;
            self.waking_hold = true;
            return KeyDone { used: KeyUse::Swallow, relit: self.light() };
        }
        self.key(now_ms, repeat)
    }

    /// The fw's periodic poll while a sleep-current test may run (`test`): the lamp stays lit at
    /// the menu Brightness, the test counts as activity and the backlight time and Auto dim do not
    /// apply; `chosen` = the user's limits. Returns the due and whether the lamp is relit (the
    /// caller writes the duty of `lamp`).
    pub fn poll_during_test(
        &mut self,
        now_ms: u32,
        active: bool,
        chosen: Limits,
        on_battery: bool,
        test: bool,
    ) -> (Due, bool) {
        let limits = if test { chosen.lit() } else { chosen };
        // the test counts as a key at every poll: the Backlight time and Auto dim count from the
        // end of the test (at most one poll interval late)
        if test {
            self.last_key_ms = now_ms;
        }
        let relit = test && self.light();
        (self.poll(now_ms, active || test, limits, on_battery), relit)
    }

    /// Remote use at `now_ms` (restarts the shutdown count only; the backlight follows the keys).
    pub(crate) fn activity(&mut self, now_ms: u32) {
        self.last_activity_ms = now_ms;
    }

    /// The choices after a remote message at `now_ms` (`before` = ahead of it): another Backlight
    /// time lights the lamp and counts from now, as chosen by a key. The next sweep writes the
    /// duty.
    pub fn remote_choices(&mut self, now_ms: u32, before: Limits, after: Limits) {
        if after.backlight != before.backlight {
            self.last_key_ms = now_ms;
            self.light();
        }
    }

    /// The fw's periodic poll: `active` (remote use, or a busy task of the fw's task list: a
    /// running Self-cal, CSV save, data log, ARB load or drive transfer) counts as activity at
    /// `now_ms`, so the auto power-off stays off while it lasts and counts from its end; then
    /// `tick`.
    pub fn poll(&mut self, now_ms: u32, active: bool, limits: Limits, on_battery: bool) -> Due {
        if active {
            self.activity(now_ms);
        }
        match self.tick(now_ms, limits.backlight, limits.shutdown) {
            Due::Nothing => self.tick_dim(now_ms, limits.dim, on_battery),
            due => due,
        }
    }

    /// Auto dim at `now_ms` with the menu option index and the power source (`on_battery` false =
    /// external power or no reading yet: never dim). Dim once per period; Undim when it stops
    /// applying without a key.
    pub(crate) fn tick_dim(&mut self, now_ms: u32, dim: u8, on_battery: bool) -> Due {
        if self.lamp == Lamp::Dark {
            return Due::Nothing; // Backlight time wins; the waking key clears the dim
        }
        let limit = option(&DIM_MS, dim);
        let due = on_battery && passed(now_ms, self.last_key_ms, limit);
        match (self.lamp == Lamp::Dim, due) {
            (false, true) => {
                self.lamp = Lamp::Dim;
                Due::Dim
            }
            (true, false) => {
                self.lamp = Lamp::Lit;
                Due::Undim
            }
            _ => Due::Nothing,
        }
    }

    /// Poll at `now_ms` with the menu option indices of Backlight time and Shutdown time.
    pub(crate) fn tick(&mut self, now_ms: u32, backlight: u8, shutdown: u8) -> Due {
        if passed(now_ms, self.last_activity_ms, option(&SHUTDOWN_MS, shutdown)) {
            return Due::PowerOff;
        }
        if self.lamp != Lamp::Dark
            && passed(now_ms, self.last_key_ms, option(&BACKLIGHT_MS, backlight))
        {
            self.lamp = Lamp::Dark;
            return Due::BacklightOff;
        }
        Due::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sleeptest::SleepTest;
    use std::vec::Vec;
    use ui::about::turned_on;
    use ui::text::Text24;

    const UNLIMITED: u8 = 3;

    fn at(backlight: u8, shutdown: u8, dim: u8) -> Limits {
        Limits { backlight, shutdown, dim }
    }

    fn dark(t: &Timers) -> bool {
        t.lamp() == Lamp::Dark
    }

    fn dimmed(t: &Timers) -> bool {
        t.lamp() == Lamp::Dim
    }

    #[test]
    fn a_key_says_when_the_backlight_duty_needs_a_write() {
        let mut t = Timers::new(0);
        assert!(!t.key(1_000, 0).relit, "lit already");
        assert_eq!(t.poll(20_000, false, at(0, UNLIMITED, 1), true), Due::Dim);
        assert_eq!(t.key(21_000, 0), KeyDone { used: KeyUse::Act, relit: true });
        assert_eq!(t.poll(60_000, false, at(0, UNLIMITED, 1), true), Due::BacklightOff);
        assert_eq!(t.key(61_000, 0), KeyDone { used: KeyUse::Wake, relit: true });
        assert_eq!(t.key(61_500, 1), KeyDone { used: KeyUse::Swallow, relit: false });
        assert!(!t.light());
    }

    #[test]
    fn a_backlight_time_set_by_scpi_relights_and_counts_anew() {
        let (short, long) = (at(0, UNLIMITED, 0), at(1, UNLIMITED, 0));
        for after in [long, at(UNLIMITED, UNLIMITED, 0)] {
            let mut t = Timers::new(0);
            assert_eq!(t.poll(30_000, false, short, false), Due::BacklightOff);
            t.remote_choices(40_000, short, short);
            assert!(dark(&t), "nothing changed: a polling script keeps it dark");
            t.remote_choices(40_000, short, after);
            assert_eq!(t.lamp(), Lamp::Lit);
            assert_eq!(t.poll(99_999, false, after, false), Due::Nothing);
            assert_eq!(t.key(99_999, 0).used, KeyUse::Act);
        }
        // a shorter time counts from its choice, not from the last key
        let mut t = Timers::new(0);
        t.remote_choices(50_000, long, short);
        assert_eq!(t.poll(79_999, false, short, false), Due::Nothing);
        assert_eq!(t.poll(80_000, false, short, false), Due::BacklightOff);
    }

    #[test]
    fn the_duty_follows_the_lamp_and_the_brightness() {
        let mut m = UserSettings::new();
        for (option, lit, dim) in [(0, 100, 100), (4, 500, DIM_DUTY), (9, 1000, DIM_DUTY)] {
            m.set(Setting::Brightness, option);
            let duty = [Lamp::Lit, Lamp::Dim, Lamp::Dark].map(|l| l.duty(LampCurve::Even, &m));
            assert_eq!(duty, [lit, dim, 0]);
        }
    }

    /// A lower duty than this lamp's least (200 per mille): a screen too dark at Brightness 10 %.
    #[test]
    fn the_raised_curve_starts_at_200_and_ends_at_1000() {
        let mut m = UserSettings::new();
        let lit: Vec<u16> = (0..10)
            .map(|option| {
                m.set(Setting::Brightness, option);
                assert_eq!(Lamp::Dim.duty(LampCurve::Raised, &m), DIM_DUTY);
                Lamp::Lit.duty(LampCurve::Raised, &m)
            })
            .collect();
        assert_eq!(lit, [200, 230, 280, 350, 440, 550, 680, 830, 1000, 1000]);
    }

    #[test]
    fn a_due_time_is_reached_from_its_own_ms_on_across_the_counter_wrap() {
        for due in [0u32, 5_000, u32::MAX, 0x8000_0000] {
            assert!(!reached(due.wrapping_sub(1), due), "1 ms before {due}");
            assert!(reached(due, due), "at {due}");
            assert!(reached(due.wrapping_add(1), due), "1 ms after {due}");
            assert!(!reached(due.wrapping_sub(0x8000_0000), due), "2^31 ms before {due}");
        }
    }

    #[test]
    fn backlight_goes_dark_after_the_chosen_time_once() {
        let mut t = Timers::new(1000);
        assert_eq!(t.tick(1000 + 29_999, 0, UNLIMITED), Due::Nothing);
        assert_eq!(t.tick(1000 + 30_000, 0, UNLIMITED), Due::BacklightOff);
        assert!(dark(&t));
        assert_eq!(
            t.tick(1000 + 90_000, 0, UNLIMITED),
            Due::Nothing,
            "reported once per dark period"
        );
        // 120 s option, index past the options = Unlimited
        let mut t = Timers::new(0);
        assert_eq!(t.tick(119_999, 2, UNLIMITED), Due::Nothing);
        assert_eq!(t.tick(120_000, 2, UNLIMITED), Due::BacklightOff);
        let mut t = Timers::new(0);
        assert_eq!(t.tick(u32::MAX / 2, 3, UNLIMITED), Due::Nothing);
        assert_eq!(t.tick(u32::MAX / 2, 200, 200), Due::Nothing);
    }

    #[test]
    fn a_key_while_dark_only_wakes_and_its_repeats_do_not_act() {
        let mut t = Timers::new(0);
        assert_eq!(t.tick(60_000, 1, UNLIMITED), Due::BacklightOff);
        assert_eq!(t.key(70_000, 0).used, KeyUse::Wake);
        assert!(!dark(&t));
        assert_eq!(t.key(70_500, 1).used, KeyUse::Swallow, "auto-repeat of the waking hold");
        assert_eq!(t.key(70_600, 2).used, KeyUse::Swallow);
        assert_eq!(t.key(71_000, 0).used, KeyUse::Act, "the next press acts");
        assert_eq!(t.key(71_500, 1).used, KeyUse::Act, "its repeats act");
        // the key restarted the count
        assert_eq!(t.tick(71_500 + 59_999, 1, UNLIMITED), Due::Nothing);
        assert_eq!(t.tick(71_500 + 60_000, 1, UNLIMITED), Due::BacklightOff);
    }

    #[test]
    fn keys_keep_the_backlight_on() {
        let mut t = Timers::new(0);
        for k in 1..10u32 {
            assert_eq!(t.key(k * 25_000, 0).used, KeyUse::Act);
            assert_eq!(t.tick(k * 25_000 + 29_000, 0, UNLIMITED), Due::Nothing);
        }
    }

    #[test]
    fn shutdown_after_the_chosen_time_without_activity() {
        let mut t = Timers::new(0);
        assert_eq!(t.tick(10 * 60_000 - 1, UNLIMITED, 0), Due::Nothing);
        assert_eq!(t.tick(10 * 60_000, UNLIMITED, 0), Due::PowerOff);
        // remote activity restarts the shutdown count, not the backlight
        let mut t = Timers::new(0);
        t.activity(20 * 60_000);
        assert_eq!(t.tick(30 * 60_000, 0, 1), Due::BacklightOff, "dark: no key for 30 min");
        assert_eq!(
            t.tick(30 * 60_000 + 1, 0, 1),
            Due::Nothing,
            "shutdown counts from the activity"
        );
        assert_eq!(t.tick(50 * 60_000, 0, 1), Due::PowerOff);
        // a key restarts both
        let mut t = Timers::new(0);
        t.key(59 * 60_000, 0);
        assert_eq!(t.tick(60 * 60_000, UNLIMITED, 2), Due::Nothing);
        assert_eq!(t.tick(119 * 60_000, UNLIMITED, 2), Due::PowerOff);
    }

    /// : a busy task polled every 2 s (the fw's POWER_POLL_MS) holds the 30-min auto power-off off
    /// however long it runs; the count restarts at its end and the power-off still fires 30 min
    /// later.
    #[test]
    fn a_busy_task_holds_the_auto_power_off_off() {
        const POLL_MS: u32 = 2_000;
        const MIN: u32 = 60_000;
        let mut t = Timers::new(0);
        // e.g. a Self-cal or a CSV save from 10 to 70 min
        let busy = |ms: u32| (10 * MIN..70 * MIN).contains(&ms);
        let mut first_off = None;
        let mut ms = 0;
        while ms <= 200 * MIN {
            if t.poll(ms, busy(ms), at(UNLIMITED, 1, 0), false) == Due::PowerOff
                && first_off.is_none()
            {
                first_off = Some(ms);
            }
            ms += POLL_MS;
        }
        // the last busy poll is at 70 min - 2 s: off 30 min after it
        assert_eq!(first_off, Some(70 * MIN - POLL_MS + 30 * MIN));
        // without the task: off at 30 min
        let mut t = Timers::new(0);
        assert_eq!(t.poll(30 * MIN - 1, false, at(UNLIMITED, 1, 0), false), Due::Nothing);
        assert_eq!(t.poll(30 * MIN, false, at(UNLIMITED, 1, 0), false), Due::PowerOff);
        // busy at the due poll itself: not off
        let mut t = Timers::new(0);
        assert_eq!(t.poll(30 * MIN, true, at(UNLIMITED, 1, 0), false), Due::Nothing);
    }

    #[test]
    fn default_shutdown_is_unlimited() {
        let m = ui::menu::UserSettings::new();
        let opt = m.get(ui::menu::Setting::ShutdownTime);
        assert_eq!(option(&SHUTDOWN_MS, opt), None, "memory auto-power-off: default Unlimited");
        assert_eq!(option(&BACKLIGHT_MS, m.get(ui::menu::Setting::BacklightTime)), None);
        let mut t = Timers::new(0);
        assert_eq!(t.tick(u32::MAX, m.get(ui::menu::Setting::BacklightTime), opt), Due::Nothing);
    }

    #[test]
    fn timers_survive_the_ms_wrap() {
        let start = u32::MAX - 10_000;
        let mut t = Timers::new(start);
        assert_eq!(t.tick(start.wrapping_add(29_999), 0, 0), Due::Nothing);
        assert_eq!(t.tick(start.wrapping_add(30_000), 0, 0), Due::BacklightOff);
        assert_eq!(t.tick(start.wrapping_add(600_000), 0, 0), Due::PowerOff);
    }

    #[test]
    fn turned_on_uses_the_manual_format() {
        let fmt = |ms: u64| {
            let mut s = Text24::new();
            turned_on(&mut s, ms).unwrap();
            s
        };
        assert_eq!(fmt(0).as_str(), "00h:00m");
        assert_eq!(fmt(59_999).as_str(), "00h:00m");
        assert_eq!(fmt(61 * 60_000 + 5).as_str(), "01h:01m");
        assert_eq!(fmt(150 * 3_600_000).as_str(), "150h:00m");
    }

    #[test]
    fn auto_dim_on_battery_only_once_and_a_key_restores() {
        let mut t = Timers::new(1000);
        // option 1 = 15 s
        assert_eq!(t.poll(1000 + 14_999, false, at(UNLIMITED, UNLIMITED, 1), true), Due::Nothing);
        assert_eq!(t.poll(1000 + 15_000, false, at(UNLIMITED, UNLIMITED, 1), true), Due::Dim);
        assert!(dimmed(&t));
        assert_eq!(
            t.poll(1000 + 20_000, false, at(UNLIMITED, UNLIMITED, 1), true),
            Due::Nothing,
            "once per period"
        );
        // a key restores and acts (the screen is visible): KeyUse::Act, dimmed cleared
        assert_eq!(t.key(40_000, 0).used, KeyUse::Act);
        assert!(!dimmed(&t));
        assert_eq!(t.poll(40_000 + 14_999, false, at(UNLIMITED, UNLIMITED, 1), true), Due::Nothing);
        assert_eq!(
            t.poll(40_000 + 15_000, false, at(UNLIMITED, UNLIMITED, 1), true),
            Due::Dim,
            "dims again after the next idle time"
        );
    }

    #[test]
    fn auto_dim_never_on_external_power_and_undims_when_it_appears() {
        let mut t = Timers::new(0);
        assert_eq!(
            t.poll(60_000, false, at(UNLIMITED, UNLIMITED, 3), false),
            Due::Nothing,
            "external power: no dim"
        );
        assert_eq!(t.poll(60_000, false, at(UNLIMITED, UNLIMITED, 3), true), Due::Dim);
        assert_eq!(
            t.poll(62_000, false, at(UNLIMITED, UNLIMITED, 3), false),
            Due::Undim,
            "charger plugged in"
        );
        assert!(!dimmed(&t));
        assert_eq!(t.poll(64_000, false, at(UNLIMITED, UNLIMITED, 3), false), Due::Nothing);
    }

    #[test]
    fn auto_dim_off_never_dims_and_choosing_off_undims() {
        let mut t = Timers::new(0);
        assert_eq!(
            t.poll(10 * 60_000, false, at(UNLIMITED, UNLIMITED, 0), true),
            Due::Nothing,
            "Off"
        );
        assert_eq!(t.poll(10 * 60_000, false, at(UNLIMITED, UNLIMITED, 2), true), Due::Dim, "30 s");
        assert_eq!(
            t.poll(10 * 60_000 + 2000, false, at(UNLIMITED, UNLIMITED, 0), true),
            Due::Undim,
            "set to Off"
        );
    }

    #[test]
    fn auto_dim_waits_for_a_longer_backlight_time_and_yields_to_it() {
        let mut t = Timers::new(0);
        // Backlight 30 s (option 0), Auto dim 15 s: dim first, dark later
        assert_eq!(t.poll(15_000, false, at(0, UNLIMITED, 1), true), Due::Dim);
        assert_eq!(t.poll(30_000, false, at(0, UNLIMITED, 1), true), Due::BacklightOff);
        assert_eq!(
            t.poll(31_000, false, at(0, UNLIMITED, 1), true),
            Due::Nothing,
            "dark: no dim change"
        );
        assert_eq!(t.key(40_000, 0).used, KeyUse::Wake);
        assert!(!dimmed(&t) && !dark(&t));
    }

    #[test]
    fn auto_dim_key_before_the_time_keeps_it_lit() {
        let mut t = Timers::new(0);
        for k in 1..=10u32 {
            assert_eq!(t.key(k * 10_000, 0).used, KeyUse::Act);
            assert_eq!(
                t.poll(k * 10_000 + 9_000, false, at(UNLIMITED, UNLIMITED, 1), true),
                Due::Nothing
            );
        }
    }

    /// The fw's two sleep-current test paths (`fw/src/pass/timers.rs`): the main-loop poll with the
    /// test running, and a key (aborts the test when one runs: `SleepTest::abort`, then
    /// `key_during_test`).
    fn poll_every_2s(
        t: &mut Timers,
        test: &SleepTest,
        from_ms: u32,
        to_ms: u32,
        chosen: Limits,
    ) -> Vec<Due> {
        (from_ms..=to_ms)
            .step_by(2_000)
            .map(|ms| {
                let (due, relit) = t.poll_during_test(ms, false, chosen, true, test.active());
                assert!(!relit || ms == from_ms, "lit all along");
                due
            })
            .collect()
    }

    fn key_acts(t: &mut Timers, test: &mut SleepTest, ms: u32, repeat: u16) -> bool {
        let aborts = test.active();
        if aborts {
            test.abort();
        }
        t.key_during_test(ms, repeat, aborts).used == KeyUse::Act
    }

    #[test]
    fn backlight_time_counts_from_the_key_that_aborts_the_sleeptest() {
        let (mut t, mut test) = (Timers::new(0), SleepTest::new());
        let chosen = at(0, UNLIMITED, 0);
        assert!(test.start(0, 0));
        assert!(poll_every_2s(&mut t, &test, 0, 40_000, chosen).iter().all(|d| *d == Due::Nothing));
        assert!(!key_acts(&mut t, &mut test, 40_000, 0));
        assert_eq!(poll_every_2s(&mut t, &test, 42_000, 42_000, chosen), [Due::Nothing]);
        assert_eq!(t.lamp(), Lamp::Lit);
        let due = poll_every_2s(&mut t, &test, 44_000, 68_000, chosen);
        assert!(due.iter().all(|d| *d == Due::Nothing), "lit 30 s after the key");
        assert_eq!(t.poll(70_000, false, chosen, true), Due::BacklightOff);
    }

    #[test]
    fn backlight_time_counts_from_the_end_of_the_sleeptest() {
        let (mut t, mut test) = (Timers::new(0), SleepTest::new());
        let chosen = at(0, UNLIMITED, 0);
        assert!(test.start(0, 0));
        poll_every_2s(&mut t, &test, 0, 40_000, chosen);
        test.abort(); // the end of the run (the last state done, or the image restart)
        let due = poll_every_2s(&mut t, &test, 42_000, 68_000, chosen);
        assert!(due.iter().all(|d| *d == Due::Nothing), "lit 30 s after the end: {due:?}");
        assert_eq!(t.poll(70_000, false, chosen, true), Due::BacklightOff);
    }

    #[test]
    fn auto_dim_counts_from_the_end_of_the_sleeptest_with_backlight_unlimited() {
        let (mut t, mut test) = (Timers::new(0), SleepTest::new());
        let chosen = at(UNLIMITED, UNLIMITED, 1);
        assert!(test.start(0, 0));
        poll_every_2s(&mut t, &test, 0, 40_000, chosen);
        test.abort();
        let due = poll_every_2s(&mut t, &test, 42_000, 52_000, chosen);
        assert!(due.iter().all(|d| *d == Due::Nothing), "no dim 2 s after the end: {due:?}");
        assert_eq!(t.poll(60_000, false, chosen, true), Due::Dim, "15 s after the end");
    }

    #[test]
    fn the_repeats_of_the_key_that_aborts_the_sleeptest_are_swallowed() {
        let (mut t, mut test) = (Timers::new(0), SleepTest::new());
        assert!(test.start(0, 0));
        assert!(!key_acts(&mut t, &mut test, 1_000, 0), "the aborting press");
        assert!(!key_acts(&mut t, &mut test, 1_500, 1), "its auto-repeat");
        assert!(key_acts(&mut t, &mut test, 3_000, 0), "the next press acts");
    }
}
