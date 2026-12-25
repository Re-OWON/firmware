//! Timers pass helpers: the backlight register, key wake rule, the 2 s timers poll, Upgrade box
//! sync.
use crate::pass::state::UiState;
use crate::{display, status_page};
use app::timers::{Due, KeyUse, Lamp, Limits};

/// Timers: a key press (panel, console KEY) through the backlight rule; false = it only woke the backlight (or
/// is an auto-repeat of the waking hold) and does not act.
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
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
    if ui.sleeptest.active() {
        sleeptest_pass(ui, ms, fpga, true);
        return false;
    }
    let done = ui.timers.key(ms, repeat);
    if done.relit {
        display::set_backlight(&mut *fpga, Lamp::Lit.duty(settings));
    }
    done.used == KeyUse::Act
}

/// Timers poll (every POWER_POLL_MS): shutdown activity (`busy` or REMOTE_USE), the Backlight time, the
/// Turned-on item. True = Shutdown time passed (power-off on the key path: settings save, power hold off).
// Cold (2 s poll): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn timers_poll(
    ui: &mut UiState,
    settings: &ui::menu::UserSettings,
    ms: u32,
    uptime_ms: u64,
    busy: bool,
    on_battery: bool,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    #[cfg(feature = "debug-cmds")]
    let test = ui.sleeptest.active();
    #[cfg(not(feature = "debug-cmds"))]
    let test = false;
    let UiState { timers, menu, remote_use, .. } = ui;
    // a new Turned-on / About minute or flag redraws through ui::screen::dirty
    menu.set_inputs(menu.inputs().with_on_ms(uptime_ms).with_upgrade(upgrade_state()));
    // a running sleep-current test: backlight at the menu Brightness all along (Unlimited, Auto dim Off) and the test is
    // activity (no auto power-off); the key abort path ends it
    let chosen = Limits::chosen(settings);
    let limits = if test { chosen.lit() } else { chosen };
    if test && timers.light() {
        display::set_backlight(&mut *fpga, Lamp::Lit.duty(settings));
    }
    let active = core::mem::take(remote_use) || busy || test;
    match timers.poll(ms, active, limits, on_battery) {
        Due::BacklightOff | Due::Dim | Due::Undim => {
            display::set_backlight(&mut *fpga, timers.lamp().duty(settings));
            false
        }
        Due::PowerOff => true,
        Due::Nothing => false,
    }
}

/// The sleep-current test: every main-loop pass (`key` false) the state change writes row 0xB9 and the state line follows
/// the seconds left, the end writes 0 and shows "SLEEPTEST DONE"; a key (`key` true) aborts: row 0, "SLEEPTEST ABORTED".
// Cold (a test is a rare console run): own section.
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
// Cold (console / 2 s poll): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn upgrade_state() -> ui::menu::UpgradeState {
    match status_page::flag() {
        status_page::Flag::Idle => ui::menu::UpgradeState::Idle,
        status_page::Flag::Armed => ui::menu::UpgradeState::Armed,
        status_page::Flag::Unknown => ui::menu::UpgradeState::Error,
    }
}
