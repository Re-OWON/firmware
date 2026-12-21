//! Low-battery power-off decision (pure; fw feeds it the POWER_POLL_MS battery readings).
//!
//! Stock function: battery monitor -> settings save -> power hold (PA1) off (docs/16 'Power-off paths'). Cutoff =
//! 3.2 V (project decision), on battery AND on
//! external power (a weak USB port can still drain the cell). Written rules:
//! - The decision uses the mean of the last [`WINDOW`] valid readings, so one load dip (relay, backlight, drive write)
//!   does not switch the unit off; no decision before the window is full.
//! - A missing reading (ADC error) is skipped: it neither counts nor clears the window. An unreadable ADC never switches
//!   the unit off (the BATFET / cell protection stay the hardware floor).
//! - The reading is ~+3 % high (4321-4336 mV on the charger; the unsafe direction for a cutoff): until k is
//!   measured the mean is divided by [`READING_HIGH_PERMILLE`] (taken as), so the cut happens at a true ~3.2 V.
//!   k stays this estimate: 8.1-BATK (meter reading) cancelled, user 12-14 "battery calibration doesnt matter!".
//! - The verdict latches: once `PowerOff`, it stays (the fw shows the note, saves the settings, drops PA1).

pub use ui::power_floor::{flash_floor, measurement_warning, Low, FLASH_MIN_READING_MV, MEASUREMENT_WARN_MV};

/// Why a file save is refused (the note shown; battery first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveRefusal {
    /// Below the flash floor (BAT FORCE applied by the caller's `mv`): a power-off during the FAT erase/program loses the volume.
    BatteryLow,
    /// The host wrote to the drive less than the window ago.
    HostWriting,
}

/// Save-refusal decision of the key path: only a file write (`file_write`) is refused. `mv` reads the battery and runs
/// only for a file write; a missing reading never refuses (unlike arm / S1E). `host_write_ms` = ms of the last host
/// block write, `window_ms` = how long after it a save waits.
pub fn save_refusal(
    file_write: bool,
    mv: impl FnOnce() -> Option<u32>,
    host_write_ms: Option<u32>,
    ms: u32,
    window_ms: u32,
) -> Option<SaveRefusal> {
    if !file_write {
        return None;
    }
    if matches!(flash_floor(mv()), Err(Low::Below(_))) {
        Some(SaveRefusal::BatteryLow)
    } else if host_write_ms.is_some_and(|t| ms.wrapping_sub(t) < window_ms) {
        Some(SaveRefusal::HostWriting)
    } else {
        None
    }
}

/// Cutoff on the corrected mean (mV).
pub const CUTOFF_MV: u32 = 3200;
/// Readings averaged per decision (8 x 2 s poll = 16 s).
pub const WINDOW: usize = 8;
/// Reading / true voltage in per mille (estimate; replace by the measured k).
pub const READING_HIGH_PERMILLE: u32 = 1030;
/// Time the 'low battery' note shows before the power drops (ms).
pub const NOTE_MS: u32 = 3000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    PowerOff,
}

#[derive(Clone, Copy, Debug)]
pub struct LowBattery {
    readings: [u32; WINDOW],
    count: usize,
    next: usize,
    off: bool,
}

impl Default for LowBattery {
    fn default() -> Self {
        Self::new()
    }
}

impl LowBattery {
    pub const fn new() -> Self {
        LowBattery { readings: [0; WINDOW], count: 0, next: 0, off: false }
    }

    /// The corrected mean of the window (true mV estimate), None until the window is full.
    pub fn mean_mv(&self) -> Option<u32> {
        if self.count < WINDOW {
            return None;
        }
        let sum: u64 = self.readings.iter().map(|&r| r as u64).sum();
        Some((sum * 1000 / (WINDOW as u64 * READING_HIGH_PERMILLE as u64)) as u32)
    }

    /// One poll: `reading_mv` = the ADC battery reading (None = no reading).
    pub fn push(&mut self, reading_mv: Option<u32>) -> Verdict {
        if let Some(mv) = reading_mv {
            self.readings[self.next] = mv;
            self.next = (self.next + 1) % WINDOW;
            self.count = (self.count + 1).min(WINDOW);
        }
        if self.mean_mv().is_some_and(|m| m < CUTOFF_MV) {
            self.off = true;
        }
        self.verdict()
    }

    pub fn verdict(&self) -> Verdict {
        if self.off { Verdict::PowerOff } else { Verdict::Ok }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reading that corresponds to a true `mv` (the +3 % high ADC).
    fn reading(mv: u32) -> Option<u32> {
        Some(mv * READING_HIGH_PERMILLE / 1000)
    }

    #[test]
    fn no_decision_before_the_window_is_full() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW - 1 {
            assert_eq!(l.push(reading(3000)), Verdict::Ok);
        }
        assert_eq!(l.push(reading(3000)), Verdict::PowerOff);
    }

    #[test]
    fn cut_at_the_true_3200_mv_not_at_the_raw_reading() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW {
            assert_eq!(l.push(reading(3210)), Verdict::Ok);
        }
        // raw 3285 = true ~3189: below the cutoff although the raw reading is far above 3200
        let mut l2 = LowBattery::new();
        for _ in 0..WINDOW {
            l2.push(Some(3285));
        }
        assert_eq!(l2.verdict(), Verdict::PowerOff);
        let mut l3 = LowBattery::new();
        for _ in 0..WINDOW {
            l3.push(Some(3300)); // true ~3204
        }
        assert_eq!(l3.verdict(), Verdict::Ok);
    }

    #[test]
    fn one_load_dip_does_not_switch_off() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW {
            l.push(reading(3400));
        }
        assert_eq!(l.push(reading(2600)), Verdict::Ok); // mean ~3300
        for _ in 0..WINDOW {
            l.push(reading(3400));
        }
        assert_eq!(l.verdict(), Verdict::Ok);
    }

    #[test]
    fn sustained_low_switches_off_and_latches() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW {
            l.push(reading(3600));
        }
        let mut polls = 0;
        while l.push(reading(3100)) == Verdict::Ok {
            polls += 1;
            assert!(polls < WINDOW, "no power-off within one window of low readings");
        }
        for _ in 0..3 * WINDOW {
            assert_eq!(l.push(reading(4200)), Verdict::PowerOff); // charger plugged in late: still off
        }
    }

    #[test]
    fn missing_readings_are_skipped_never_switch_off() {
        let mut l = LowBattery::new();
        for _ in 0..10 * WINDOW {
            assert_eq!(l.push(None), Verdict::Ok);
        }
        assert_eq!(l.mean_mv(), None);
        for _ in 0..WINDOW - 1 {
            l.push(reading(3000));
            assert_eq!(l.push(None), Verdict::Ok); // gaps neither count nor clear
        }
        assert_eq!(l.push(reading(3000)), Verdict::PowerOff);
    }

    #[test]
    fn flash_floor_bounds() {
        assert_eq!(flash_floor(Some(3499)), Err(Low::Below(3499)));
        assert_eq!(flash_floor(Some(FLASH_MIN_READING_MV)), Ok(()));
        assert_eq!(flash_floor(Some(4200)), Ok(()));
        assert_eq!(flash_floor(None), Err(Low::NoReading));
        // the floor is the 3.4 V rule through the high reading, rounded to 100 mV (3502 -> 3500)
        let exact = 3400 * READING_HIGH_PERMILLE / 1000;
        assert_eq!((exact + 50) / 100 * 100, FLASH_MIN_READING_MV, "3.4 V x {READING_HIGH_PERMILLE} = {exact}");
    }

    #[test]
    fn mean_is_the_corrected_true_voltage() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW {
            l.push(Some(4120));
        }
        assert_eq!(l.mean_mv(), Some(4000));
    }

    #[test]
    fn measurement_warning_only_on_battery_below_the_level() {
        assert!(measurement_warning(Some(3499), false));
        assert!(measurement_warning(Some(0), false));
        assert!(!measurement_warning(Some(3500), false), "at the level: no warning");
        assert!(!measurement_warning(Some(4000), false));
        assert!(!measurement_warning(Some(3499), true), "external power: no warning");
        assert!(!measurement_warning(Some(0), true));
        assert!(!measurement_warning(None, false), "unreadable battery: no warning");
        assert!(!measurement_warning(None, true));
    }

    #[test]
    fn save_refusal_not_a_file_write_reads_nothing() {
        let r = save_refusal(false, || panic!("battery read"), Some(100), 100, 3000);
        assert_eq!(r, None);
    }

    #[test]
    fn save_refusal_battery_low_wins_over_host_write() {
        assert_eq!(save_refusal(true, || Some(3499), Some(100), 101, 3000), Some(SaveRefusal::BatteryLow));
    }

    #[test]
    fn save_refusal_host_write_inside_the_window() {
        assert_eq!(save_refusal(true, || Some(4000), Some(1000), 3999, 3000), Some(SaveRefusal::HostWriting));
        assert_eq!(save_refusal(true, || Some(4000), Some(1000), 4000, 3000), None, "window over");
        // ms wraps
        assert_eq!(save_refusal(true, || Some(4000), Some(u32::MAX - 10), 5, 3000), Some(SaveRefusal::HostWriting));
    }

    #[test]
    fn save_refusal_allowed_cases() {
        assert_eq!(save_refusal(true, || Some(3500), None, 0, 3000), None);
        assert_eq!(save_refusal(true, || None, None, 0, 3000), None, "unreadable ADC does not block a save");
    }
}
