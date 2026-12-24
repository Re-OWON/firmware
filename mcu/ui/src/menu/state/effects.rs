//! The menu actions the instrument carries out at once (About, Upgrade) and the notes they leave.
use super::*;

/// The instrument side of the two menu actions that act at once (About, Upgrade): the fw implements
/// it, host tests count the calls. Kept small on purpose: every other menu event stays in the fw's
/// `menu_key`.
pub trait Effects {
    fn about_open(&mut self);
    /// The flash-write battery floor on the reading every flash floor uses (`BAT FORCE` applied):
    /// Ok =
    /// above the floor; the floor is `app::low_battery::FLASH_MIN_READING_MV`.
    fn flash_floor(&mut self) -> Result<(), crate::power_floor::Low>;
    /// Set (true) or clear the bootloader's update flag; Err = the reply text with a leading space.
    fn set_update_flag(&mut self, armed: bool) -> Result<(), &'static str>;
}

/// Carry out `event` (the result of `Menu::key`) through `fx`. Returns the console note the `KEY`
/// reply appends (leading space; empty for every event without an effect). Upgrade (confirmed):
/// refused below the flash floor (`Effects::flash_floor`, also when unreadable), else one flag
/// write. Disarm: one flag write, never refused on the battery (it only makes the next boot safer).
/// A written flag sets the Upgrade state at once (Armed / Idle: the box follows the flag without
/// the fw's poll); a failed write leaves the state and notes "ERR".
pub fn effects(menu: &mut Menu, event: Event, fx: &mut impl Effects) -> &'static str {
    use crate::power_floor::Low;
    let written = |menu: &mut Menu,
                   result: Result<(), &'static str>,
                   state: UpgradeState,
                   ok: &'static str| match result {
        Ok(()) => {
            menu.set_inputs(menu.inputs().with_upgrade(state));
            ok
        }
        Err(e) => {
            menu.set_note(Act::Upgrade, "ERR");
            e
        }
    };
    match event {
        Event::Do(Act::About) => {
            fx.about_open();
            ""
        }
        Event::Do(Act::Upgrade) => match fx.flash_floor() {
            Err(low) => {
                menu.set_note(
                    Act::Upgrade,
                    if low == Low::NoReading { "Bat ?" } else { "Low bat" },
                );
                " ERR low battery"
            }
            Ok(()) => {
                let result = fx.set_update_flag(true);
                written(menu, result, UpgradeState::Armed, " ARMED")
            }
        },
        Event::Do(Act::UpgradeDisarm) => {
            let result = fx.set_update_flag(false);
            written(menu, result, UpgradeState::Idle, " DISARMED")
        }
        _ => "",
    }
}
