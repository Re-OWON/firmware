//! Timers: backlight time, auto dim, auto shutdown and turned-on time (HDS300 manual p20). Pure
//! logic; the fw feeds it the uptime ms. Changing a setting restarts its count.
//! - Backlight time (30 / 60 / 120 s / Unlimited): dark that long after the last key press. A key
//!   press while dark only relights; it and its auto-repeats do not act.
//! - Auto dim (Off / 15 / 30 / 60 s, default Off): on battery only; any key restores the duty and
//!   acts. A dark backlight wins over the dim.
//! - Shutdown time (10 / 30 / 60 min / Unlimited, default Unlimited): power-off that long after the
//!   last activity: a key press or remote use (SCPI / console, mass-storage transfer, Self-cal).

use fpgamap::user::{AUTO_DIM_OFF, BACKLIGHT_UNLIMITED, SHUTDOWN_UNLIMITED};

/// Backlight-time options in ms (index = `Setting::BacklightTime`; None = Unlimited).
pub const BACKLIGHT_MS: [Option<u32>; 4] = [Some(30_000), Some(60_000), Some(120_000), None];
/// Auto-dim options in ms (index = `Setting::AutoDim`; None = Off).
pub const DIM_MS: [Option<u32>; 4] = [None, Some(15_000), Some(30_000), Some(60_000)];
/// The dimmed backlight duty (per mille, the scale of `Brightness`: 20 %); never above the chosen Brightness.
pub const DIM_DUTY: u16 = 200;
/// Shutdown-time options in ms (index = `Setting::ShutdownTime`; None = Unlimited).
pub const SHUTDOWN_MS: [Option<u32>; 4] =
    [Some(10 * 60_000), Some(30 * 60_000), Some(60 * 60_000), None];

const _: () = assert!(
    BACKLIGHT_MS[BACKLIGHT_UNLIMITED as usize].is_none()
        && SHUTDOWN_MS[SHUTDOWN_UNLIMITED as usize].is_none()
        && DIM_MS[AUTO_DIM_OFF as usize].is_none()
);

/// What `tick` asks the fw to do now.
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

#[derive(Clone, Copy, Debug)]
pub struct Timers {
    last_key_ms: u32,
    last_activity_ms: u32,
    dark: bool,
    /// The backlight is dimmed (Auto dim).
    dimmed: bool,
    /// The hold that woke the backlight is still down (its repeats are swallowed).
    waking_hold: bool,
}

/// Option `index` of `table`, an index past the options = the last one (same clamp as the menu draw).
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
            dark: false,
            dimmed: false,
            waking_hold: false,
        }
    }

    pub fn dark(&self) -> bool {
        self.dark
    }

    pub fn dimmed(&self) -> bool {
        self.dimmed
    }

    /// A key event at `now_ms`; `repeat` = 0 for the press, > 0 for its auto-repeats (`keyrep::Press`).
    pub fn key(&mut self, now_ms: u32, repeat: u16) -> KeyUse {
        self.last_key_ms = now_ms;
        self.last_activity_ms = now_ms;
        self.dimmed = false; // the fw restores the duty from its own lamp state
        if self.dark {
            self.dark = false;
            self.waking_hold = true;
            return KeyUse::Wake;
        }
        if self.waking_hold && repeat > 0 {
            return KeyUse::Swallow;
        }
        self.waking_hold = false;
        KeyUse::Act
    }

    /// Remote use at `now_ms` (restarts the shutdown count only; the backlight follows the keys).
    pub(crate) fn activity(&mut self, now_ms: u32) {
        self.last_activity_ms = now_ms;
    }

    /// A setting change restarts both counts (`key` already did for a key press; SCPI / a settings recall call this).
    pub fn restart(&mut self, now_ms: u32) {
        self.last_key_ms = now_ms;
        self.last_activity_ms = now_ms;
    }

    /// The fw's periodic poll: `active` (remote use, or a busy task of the fw's task list: a running Self-cal, CSV save,
    /// data log, ARB load or drive transfer) counts as activity at `now_ms`, so the auto power-off stays off while it
    /// lasts and counts from its end; then `tick`.
    pub fn poll(
        &mut self,
        now_ms: u32,
        active: bool,
        backlight: u8,
        shutdown: u8,
        dim: u8,
        on_battery: bool,
    ) -> Due {
        if active {
            self.activity(now_ms);
        }
        match self.tick(now_ms, backlight, shutdown) {
            Due::Nothing => self.tick_dim(now_ms, dim, on_battery),
            due => due,
        }
    }

    /// Auto dim at `now_ms` with the menu option index and the power source (`on_battery` false =
    /// external power or no reading yet: never dim). Dim once per period; Undim when it stops
    /// applying without a key.
    pub(crate) fn tick_dim(&mut self, now_ms: u32, dim: u8, on_battery: bool) -> Due {
        if self.dark {
            return Due::Nothing; // Backlight time wins; the waking key clears the dim
        }
        let limit = option(&DIM_MS, dim);
        let due = on_battery && passed(now_ms, self.last_key_ms, limit);
        match (self.dimmed, due) {
            (false, true) => {
                self.dimmed = true;
                Due::Dim
            }
            (true, false) => {
                self.dimmed = false;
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
        if !self.dark && passed(now_ms, self.last_key_ms, option(&BACKLIGHT_MS, backlight)) {
            self.dark = true;
            return Due::BacklightOff;
        }
        Due::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::about::turned_on;
    use ui::text::Text24;

    const UNLIMITED: u8 = 3;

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
        assert!(t.dark());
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
        assert_eq!(t.key(70_000, 0), KeyUse::Wake);
        assert!(!t.dark());
        assert_eq!(t.key(70_500, 1), KeyUse::Swallow, "auto-repeat of the waking hold");
        assert_eq!(t.key(70_600, 2), KeyUse::Swallow);
        assert_eq!(t.key(71_000, 0), KeyUse::Act, "the next press acts");
        assert_eq!(t.key(71_500, 1), KeyUse::Act, "its repeats act");
        // the key restarted the count
        assert_eq!(t.tick(71_500 + 59_999, 1, UNLIMITED), Due::Nothing);
        assert_eq!(t.tick(71_500 + 60_000, 1, UNLIMITED), Due::BacklightOff);
    }

    #[test]
    fn keys_keep_the_backlight_on() {
        let mut t = Timers::new(0);
        for k in 1..10u32 {
            assert_eq!(t.key(k * 25_000, 0), KeyUse::Act);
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

    /// : a busy task polled every 2 s (the fw's POWER_POLL_MS) holds the 30-min auto power-off off however
    /// long it runs; the count restarts at its end and the power-off still fires 30 min later.
    #[test]
    fn a_busy_task_holds_the_auto_power_off_off() {
        const POLL_MS: u32 = 2_000;
        const MIN: u32 = 60_000;
        let mut t = Timers::new(0);
        let busy = |ms: u32| (10 * MIN..70 * MIN).contains(&ms); // e.g. a Self-cal or a CSV save from 10 to 70 min
        let mut first_off = None;
        let mut ms = 0;
        while ms <= 200 * MIN {
            if t.poll(ms, busy(ms), UNLIMITED, 1, 0, false) == Due::PowerOff && first_off.is_none()
            {
                first_off = Some(ms);
            }
            ms += POLL_MS;
        }
        // the last busy poll is at 70 min - 2 s: off 30 min after it
        assert_eq!(first_off, Some(70 * MIN - POLL_MS + 30 * MIN));
        // without the task: off at 30 min
        let mut t = Timers::new(0);
        assert_eq!(t.poll(30 * MIN - 1, false, UNLIMITED, 1, 0, false), Due::Nothing);
        assert_eq!(t.poll(30 * MIN, false, UNLIMITED, 1, 0, false), Due::PowerOff);
        // busy at the due poll itself: not off
        let mut t = Timers::new(0);
        assert_eq!(t.poll(30 * MIN, true, UNLIMITED, 1, 0, false), Due::Nothing);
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
        assert_eq!(t.poll(1000 + 14_999, false, UNLIMITED, UNLIMITED, 1, true), Due::Nothing);
        assert_eq!(t.poll(1000 + 15_000, false, UNLIMITED, UNLIMITED, 1, true), Due::Dim);
        assert!(t.dimmed());
        assert_eq!(
            t.poll(1000 + 20_000, false, UNLIMITED, UNLIMITED, 1, true),
            Due::Nothing,
            "once per period"
        );
        // a key restores and acts (the screen is visible): KeyUse::Act, dimmed cleared
        assert_eq!(t.key(40_000, 0), KeyUse::Act);
        assert!(!t.dimmed());
        assert_eq!(t.poll(40_000 + 14_999, false, UNLIMITED, UNLIMITED, 1, true), Due::Nothing);
        assert_eq!(
            t.poll(40_000 + 15_000, false, UNLIMITED, UNLIMITED, 1, true),
            Due::Dim,
            "dims again after the next idle time"
        );
    }

    #[test]
    fn auto_dim_never_on_external_power_and_undims_when_it_appears() {
        let mut t = Timers::new(0);
        assert_eq!(
            t.poll(60_000, false, UNLIMITED, UNLIMITED, 3, false),
            Due::Nothing,
            "external power: no dim"
        );
        assert_eq!(t.poll(60_000, false, UNLIMITED, UNLIMITED, 3, true), Due::Dim);
        assert_eq!(
            t.poll(62_000, false, UNLIMITED, UNLIMITED, 3, false),
            Due::Undim,
            "charger plugged in"
        );
        assert!(!t.dimmed());
        assert_eq!(t.poll(64_000, false, UNLIMITED, UNLIMITED, 3, false), Due::Nothing);
    }

    #[test]
    fn auto_dim_off_never_dims_and_choosing_off_undims() {
        let mut t = Timers::new(0);
        assert_eq!(t.poll(10 * 60_000, false, UNLIMITED, UNLIMITED, 0, true), Due::Nothing, "Off");
        assert_eq!(t.poll(10 * 60_000, false, UNLIMITED, UNLIMITED, 2, true), Due::Dim, "30 s");
        assert_eq!(
            t.poll(10 * 60_000 + 2000, false, UNLIMITED, UNLIMITED, 0, true),
            Due::Undim,
            "set to Off"
        );
    }

    #[test]
    fn auto_dim_waits_for_a_longer_backlight_time_and_yields_to_it() {
        let mut t = Timers::new(0);
        // Backlight 30 s (option 0), Auto dim 15 s: dim first, dark later
        assert_eq!(t.poll(15_000, false, 0, UNLIMITED, 1, true), Due::Dim);
        assert_eq!(t.poll(30_000, false, 0, UNLIMITED, 1, true), Due::BacklightOff);
        assert_eq!(
            t.poll(31_000, false, 0, UNLIMITED, 1, true),
            Due::Nothing,
            "dark: no dim change"
        );
        assert_eq!(t.key(40_000, 0), KeyUse::Wake);
        assert!(!t.dimmed() && !t.dark());
    }

    #[test]
    fn auto_dim_key_before_the_time_keeps_it_lit() {
        let mut t = Timers::new(0);
        for k in 1..=10u32 {
            assert_eq!(t.key(k * 10_000, 0), KeyUse::Act);
            assert_eq!(
                t.poll(k * 10_000 + 9_000, false, UNLIMITED, UNLIMITED, 1, true),
                Due::Nothing
            );
        }
    }
}
