//! The menu actions the instrument carries out at once (About, Upgrade) and the notes they leave.
use super::*;

/// Why the bootloader's update flag was not written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlagError {
    /// A mass-storage transfer runs.
    DriveBusy,
    /// The flag word holds no value a flag has; nothing written.
    UnknownFlag,
    /// The USB drive is off until a write succeeds (as for the errors below).
    Program,
    Verify,
    Timeout,
}

/// How a confirmed Upgrade press ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UpgradeResult {
    Armed,
    Disarmed,
    /// Refused below the flash floor or without a battery reading, nothing written.
    LowBattery,
    Failed(FlagError),
}

/// The instrument side of the two menu actions that act at once (About, Upgrade): the fw implements
/// it, host tests count the calls. Kept small on purpose: every other menu event stays in the fw's
/// `menu_key`.
pub trait Effects {
    fn about_open(&mut self);
    /// The flash-write battery floor on the reading every flash floor uses (`BAT FORCE` applied):
    /// Ok = above the floor (`app::low_battery::FLASH_MIN_READING_MV`).
    fn flash_floor(&mut self) -> Result<(), crate::power_floor::Low>;
    /// Set (true) or clear the bootloader's update flag.
    fn set_update_flag(&mut self, armed: bool) -> Result<(), FlagError>;
}

/// Carry out `event` (the result of `Menu::key`) through `fx`; None = not an Upgrade event.
/// Upgrade (confirmed): refused below the flash floor (`Effects::flash_floor`, also when
/// unreadable), else one flag write. Disarm: one flag write, never refused on the battery (it only
/// makes the next boot safer).
/// A written flag sets the Upgrade state at once (Armed / Idle: the box follows the flag without
/// the fw's poll); a failed write leaves the state and notes "ERR".
pub fn effects(menu: &mut Menu, event: Event, fx: &mut impl Effects) -> Option<UpgradeResult> {
    use crate::power_floor::Low;
    let armed = match event {
        Event::Do(Act::About) => {
            fx.about_open();
            return None;
        }
        Event::Do(Act::Upgrade) => {
            if let Err(low) = fx.flash_floor() {
                let note = if low == Low::NoReading { "Bat ?" } else { "Low bat" };
                menu.set_note(Act::Upgrade, note);
                return Some(UpgradeResult::LowBattery);
            }
            true
        }
        Event::Do(Act::UpgradeDisarm) => false,
        _ => return None,
    };
    if let Err(e) = fx.set_update_flag(armed) {
        menu.set_note(Act::Upgrade, "ERR");
        return Some(UpgradeResult::Failed(e));
    }
    let (state, result) = if armed {
        (UpgradeState::Armed, UpgradeResult::Armed)
    } else {
        (UpgradeState::Idle, UpgradeResult::Disarmed)
    };
    menu.set_inputs(menu.inputs().with_upgrade(state));
    Some(result)
}
