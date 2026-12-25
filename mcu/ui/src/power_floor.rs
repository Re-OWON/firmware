//! What the menus consult about the battery (pure): the refusal type of a flash write (Upgrade arm in the menu
//! effects). The flash floor itself, the low-battery power-off decision and the fw uses live in `app::low_battery`,
//! which re-exports it.

/// Why a flash write is refused for the battery (the flash floor and its decision are `app::low_battery`; the
/// menu reads the result through `menu::Effects::flash_floor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Low {
    /// The reading (mV) is below the flash floor.
    Below(u32),
    /// No reading (ADC error): refused, like the old host guard ("unreadable = refused"); `BAT FORCE` is the bench override.
    NoReading,
}
