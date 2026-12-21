//! The two battery floors the screens and menus consult (pure): the status-bar measurement warning (main screen) and the
//! flash-write floor (Upgrade arm in the menu effects). The low-battery power-off decision and the fw uses live in
//! `app::low_battery`, which re-exports these (`ui` cannot depend on `app`, so the items ui itself reads stay here).

/// Battery READING (mV, as `BAT?` shows it) below which, running on the battery, the status bar warns that measurements
/// may be affected (a red '!' in the battery icon; RULES the stock level of 3.5 V, where the patched stock
/// app showed '!' + red). It equals the lowest battery-bar level (`main_screen::battery_bars` shows 0 bars below it),
/// so the fw top-bar redraw key (bars, external power, power-off note) also covers the warning.
pub const MEASUREMENT_WARN_MV: u32 = 3500;
/// Lowest battery READING (mV, as `BAT?` shows it) at which the app writes flash on the user's behalf: Save -> File,
/// Upgrade arm (menu + console `ARM`) and the slot-B erase `S1E` (RULES.md). = the true 3.4 V flash rule x
/// `app::low_battery::READING_HIGH_PERMILLE` (3502, rounded to 3500). One constant on purpose: a change goes here only
/// (the host scripts' copy in toolchain/flash/battery.py is checked against this line by rescue_unit_test.py --selftest).
pub const FLASH_MIN_READING_MV: u32 = 3500;

/// Why [`flash_floor`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Low {
    /// The reading (mV) is below [`FLASH_MIN_READING_MV`].
    Below(u32),
    /// No reading (ADC error): refused, like the old host guard ("unreadable = refused"); `BAT FORCE` is the bench override.
    NoReading,
}

/// The flash-write battery floor: one reading against [`FLASH_MIN_READING_MV`]. No external-power exemption (a weak
/// USB port can still drain the cell, see the module doc). A caller that must not block on a missing reading (Save ->
/// File) maps `NoReading` to allowed itself.
pub fn flash_floor(reading_mv: Option<u32>) -> Result<(), Low> {
    match reading_mv {
        None => Err(Low::NoReading),
        Some(mv) if mv < FLASH_MIN_READING_MV => Err(Low::Below(mv)),
        Some(_) => Ok(()),
    }
}

/// Whether the status bar warns that measurements may be affected: on the battery (not on external power)
/// with a reading below [`MEASUREMENT_WARN_MV`]. No reading (ADC error / none yet) gives no warning.
pub fn measurement_warning(battery_mv: Option<u32>, external: bool) -> bool {
    !external && battery_mv.is_some_and(|mv| mv < MEASUREMENT_WARN_MV)
}

