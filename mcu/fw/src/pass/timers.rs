//! Timers pass helpers: the backlight register, key wake rule, the 2 s timers poll.
use crate::display;
use crate::pass::state::UiState;
use app::timers::{Due, KeyUse, Limits};

mod hot;
pub(crate) use hot::timers_poll;

/// Timers: a key press (panel, console KEY) through the backlight rule; false = it only woke the
/// backlight (or is an auto-repeat of the waking hold) and does not act.
pub(crate) fn key_acts(
    ui: &mut UiState,
    settings: &ui::menu::UserSettings,
    ms: u32,
    repeat: u16,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    let done = ui.timers.key(ms, repeat);
    if done.relit {
        display::set_backlight(&mut *fpga, ui.timers.duty(settings));
    }
    done.used == KeyUse::Act
}
