//! Low-battery power-off decision (pure; fw feeds it the POWER_POLL_MS battery readings).
//!
//! Chain: battery monitor -> settings save -> power hold (PA1) off. Cutoff 3.2 V, on battery and on
//! external power (a weak USB port can still drain the cell). The decision uses the mean of the
//! last [`WINDOW`] valid readings (none before the window is full), so one load dip does not switch
//! the unit off; a missing ADC reading is skipped and never switches off. The reading is ~3 % high,
//! so the mean is divided by [`READING_HIGH_PERMILLE`]. The verdict latches: once `PowerOff`, it
//! stays.
//!
//! HYPOTHESIS: the divider ratio (`drivers::adc`) and the 3 % are the board's; a unit reading
//! against a meter proves both.

/// Why a flash write is refused for the battery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Low {
    /// The reading (mV) is below the flash floor.
    Below(u32),
    /// No reading (ADC error): refused; `BAT FORCE` is the bench override.
    NoReading,
}

/// Lowest battery READING (mV, as `BAT?` shows it) at which the app writes flash on the user's
/// behalf (Save -> File) or starts the RAM loader (`RAMLOADGO`). = the true 3.4 V flash rule x
/// [`READING_HIGH_PERMILLE`] (3502, rounded to 3500). One constant on purpose: a change goes here
/// only (the host
/// flash scripts keep a copy of this value and check it against this line in their self-test).
pub const FLASH_MIN_READING_MV: u32 = 3500;

/// The flash-write battery floor: one reading against [`FLASH_MIN_READING_MV`]. No external-power
/// exemption (a weak
/// USB port can still drain the cell, see the module doc). A caller that must not block on a
/// missing reading (Save ->
/// File) maps `NoReading` to allowed itself.
pub fn flash_floor(reading_mv: Option<u32>) -> Result<(), Low> {
    match reading_mv {
        None => Err(Low::NoReading),
        Some(mv) if mv < FLASH_MIN_READING_MV => Err(Low::Below(mv)),
        Some(_) => Ok(()),
    }
}

/// Cutoff on the corrected mean (mV).
pub const CUTOFF_MV: u32 = 3200;
/// Readings averaged per decision (8 x 2 s poll = 16 s).
pub const WINDOW: usize = 8;
/// Reading / true voltage in per mille (the ~3 % of the module header).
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
        let sum = self.readings.iter().fold(0u32, |a, &r| a.saturating_add(r));
        Some(sum.saturating_mul(1000) / (WINDOW as u32 * READING_HIGH_PERMILLE))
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
            // charger plugged in late: still off
            assert_eq!(l.push(reading(4200)), Verdict::PowerOff);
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
    fn one_missing_reading_between_good_ones_does_not_switch_off() {
        // 3.7 V readings (the ADC gives None for a failed reference conversion): one gap between
        // good ones does not switch the unit off
        let mut l = LowBattery::new();
        for i in 0..3 * WINDOW {
            let reading = if i == WINDOW + 3 { None } else { Some(3700) };
            assert_eq!(l.push(reading), Verdict::Ok, "poll {i}");
        }
    }

    #[test]
    fn flash_floor_bounds() {
        assert_eq!(flash_floor(Some(3499)), Err(Low::Below(3499)));
        assert_eq!(flash_floor(Some(FLASH_MIN_READING_MV)), Ok(()));
        assert_eq!(flash_floor(Some(4200)), Ok(()));
        assert_eq!(flash_floor(None), Err(Low::NoReading));
        // the floor is the 3.4 V rule through the high reading, rounded to 100 mV (3502 -> 3500)
        let exact = 3400 * READING_HIGH_PERMILLE / 1000;
        assert_eq!(
            (exact + 50) / 100 * 100,
            FLASH_MIN_READING_MV,
            "3.4 V x {READING_HIGH_PERMILLE} = {exact}"
        );
    }

    #[test]
    fn mean_is_the_corrected_true_voltage() {
        let mut l = LowBattery::new();
        for _ in 0..WINDOW {
            l.push(Some(4120));
        }
        assert_eq!(l.mean_mv(), Some(4000));
    }
}
