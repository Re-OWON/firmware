//! Timers pass helpers: the backlight register, key wake rule, the 2 s timers poll, Upgrade box
//! sync.
use crate::pass::state::UiState;
use crate::{display, status_page};
use app::timers::{Due, KeyUse, Lamp, Limits};

mod hot;
pub(crate) use hot::timers_poll;

/// Timers: a key press (panel, console KEY) through the backlight rule; false = it only woke the backlight (or
/// is an auto-repeat of the waking hold) and does not act.
// Use: key path.
#[inline(never)]
pub(crate) fn key_acts(
    ui: &mut UiState,
    settings: &ui::menu::UserSettings,
    ms: u32,
    repeat: u16,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    // a key press aborts a running sleep-current test (row 0xB9 = 0); the key is consumed
    #[cfg(feature = "debug-cmds")]
    let aborts_test = ui.sleeptest.active();
    #[cfg(not(feature = "debug-cmds"))]
    let aborts_test = false;
    #[cfg(feature = "debug-cmds")]
    if aborts_test {
        sleeptest_pass(ui, ms, fpga, true);
    }
    let done = ui.timers.key_during_test(ms, repeat, aborts_test);
    if done.relit {
        display::set_backlight(&mut *fpga, Lamp::Lit.duty(settings));
    }
    done.used == KeyUse::Act
}

/// The sleep-current test: every main-loop pass (`key` false) the state change writes row 0xB9 and the state line follows
/// the seconds left, the end writes 0 and shows "SLEEPTEST DONE"; a key (`key` true) aborts: row 0, "SLEEPTEST ABORTED".
// Use: a test is a rare console run.
#[cfg(feature = "debug-cmds")]
#[inline(never)]
pub(crate) fn sleeptest_pass(ui: &mut UiState, ms: u32, fpga: &mut impl fpgamap::Bus, key: bool) {
    let tick = if key { ui.sleeptest.abort() } else { ui.sleeptest.tick(ms) };
    if let Some(v) = tick.write {
        fpga.write_raw(app::sleeptest::SLEEP_ROW, v);
    }
    if tick.redraw {
        ui.note.show_text(ms, format_args!("{tick}"));
        ui.redraw.request();
    }
}

/// The bootloader's update flag as the status page record holds it, for `MenuInputs::upgrade`. That
/// input has three writers: ui::menu::effects on a written flag (the key press), a console ARM /
/// DISARM, and the timers poll (an arm from an earlier boot, a flag changed elsewhere).
// Use: console / 2 s poll.
#[inline(never)]
pub(crate) fn upgrade_state() -> ui::menu::UpgradeState {
    match status_page::flag() {
        status_page::Flag::Idle => ui::menu::UpgradeState::Idle,
        status_page::Flag::Armed => ui::menu::UpgradeState::Armed,
        status_page::Flag::Unknown => ui::menu::UpgradeState::Error,
    }
}
