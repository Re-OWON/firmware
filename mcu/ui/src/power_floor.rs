//! What the screens and menus consult about the battery (pure): the status-bar measurement warning (main screen) and
//! the refusal type of a flash write (Upgrade arm in the menu effects). The flash floor itself, the low-battery
//! power-off decision and the fw uses live in `app::low_battery`, which re-exports these.

/// Battery READING (mV, as `BAT?` shows it) below which, running on the battery, the status bar
/// warns that measurements may be affected (a red '!' in the battery icon). It equals the lowest
/// battery-bar level (`main_screen::battery_bars_next` shows 0 bars below it), so the fw top-bar
/// redraw key (bars, external power, power-off note) also covers the warning.
pub const MEASUREMENT_WARN_MV: u32 = 3500;
/// Why a flash write is refused for the battery (the flash floor and its decision are `app::low_battery`; the
/// menu reads the result through `menu::Effects::flash_floor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Low {
    /// The reading (mV) is below the flash floor.
    Below(u32),
    /// No reading (ADC error): refused, like the old host guard ("unreadable = refused"); `BAT FORCE` is the bench override.
    NoReading,
}

/// Whether the status bar warns that measurements may be affected: on the battery (not on external power)
/// with a reading below [`MEASUREMENT_WARN_MV`]. No reading (ADC error / none yet) gives no warning.
pub fn measurement_warning(battery_mv: Option<u32>, external: bool) -> bool {
    !external && battery_mv.is_some_and(|mv| mv < MEASUREMENT_WARN_MV)
}
