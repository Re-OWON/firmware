//! Timers pass helpers: backlight duty, key wake rule, the 2 s timers poll, Upgrade box sync.
use crate::pass::state::UiState;
use crate::{display, status_page};

/// The backlight state the duty follows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lamp {
    /// The menu Brightness.
    Lit,
    /// Auto dim on battery: at most `app::timers::DIM_DUTY`.
    Dim,
    /// Backlight time passed: duty 0.
    Dark,
}

/// Backlight duty from the menu Brightness (10 % .. 100 %), written at every sweep start: boot, RELOAD (an FPGA reload
/// resets 0xAD to off: a dark screen was seen on the device), settings recall and a Brightness change all redraw. Console BL =
/// until the next redraw.
#[inline(always)] // tiny per-pass helper, kept inside its hot caller at opt-level z (hot calls)
pub(crate) fn brightness(settings: &ui::menu::UserSettings, lamp: Lamp) -> u16 {
    let duty = (u16::from(settings.get(ui::menu::Setting::Brightness)) + 1) * 100;
    match lamp {
        Lamp::Dark => 0, // Backlight time passed
        Lamp::Dim => duty.min(app::timers::DIM_DUTY),
        Lamp::Lit => duty,
    }
}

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
    if ui.sleeptest.active() {
        sleeptest_pass(ui, ms, fpga, true);
        return false;
    }
    let UiState { timers, lamp, .. } = ui;
    match timers.key(ms, repeat) {
        app::timers::KeyUse::Act => {
            if *lamp == Lamp::Dim {
                // Auto dim: the key restores the duty and acts (the dimmed screen is readable).
                *lamp = Lamp::Lit;
                display::set_backlight(&mut *fpga, brightness(settings, Lamp::Lit));
            }
            true
        }
        app::timers::KeyUse::Wake => {
            *lamp = Lamp::Lit;
            display::set_backlight(&mut *fpga, brightness(settings, Lamp::Lit));
            false
        }
        app::timers::KeyUse::Swallow => false,
    }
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
    let UiState { timers, menu, lamp, remote_use, sleeptest, .. } = ui;
    menu.set_on_ms(uptime_ms); // the Turned-on item / About minute redraw: ui::screen::dirty
    upgrade_sync(menu);
    // a running sleep-current test: backlight at the menu Brightness all along (Unlimited, Auto dim Off) and the test is
    // activity (no auto power-off); the key abort path ends it
    let test = sleeptest.active();
    let (bl, off) = if test {
        (3, settings.get(ui::menu::Setting::ShutdownTime))
    } else {
        (
            settings.get(ui::menu::Setting::BacklightTime),
            settings.get(ui::menu::Setting::ShutdownTime),
        )
    };
    let dim = if test { 0 } else { settings.get(ui::menu::Setting::AutoDim) };
    if test && *lamp != Lamp::Lit {
        *lamp = Lamp::Lit;
        display::set_backlight(&mut *fpga, brightness(settings, Lamp::Lit));
    }
    match timers.poll(ms, core::mem::take(remote_use) || busy || test, bl, off, dim, on_battery) {
        app::timers::Due::BacklightOff => {
            *lamp = Lamp::Dark;
            display::set_backlight(&mut *fpga, 0);
            false
        }
        app::timers::Due::Dim | app::timers::Due::Undim => {
            *lamp = if timers.dimmed() { Lamp::Dim } else { Lamp::Lit };
            display::set_backlight(&mut *fpga, brightness(settings, *lamp));
            false
        }
        app::timers::Due::PowerOff => true,
        app::timers::Due::Nothing => false,
    }
}

/// The sleep-current test: every main-loop pass (`key` false) the state change writes row 0xB9 and the state line follows
/// the seconds left, the end writes 0 and shows "SLEEPTEST DONE"; a key (`key` true) aborts: row 0, "SLEEPTEST ABORTED".
// Cold (a test is a rare console run): own section.
#[inline(never)]
pub(crate) fn sleeptest_pass(ui: &mut UiState, ms: u32, fpga: &mut impl fpgamap::Bus, key: bool) {
    let tick = if key { ui.sleeptest.abort() } else { ui.sleeptest.tick(ms) };
    if let Some(v) = tick.write {
        fpga.write_raw(app::sleeptest::SLEEP_ROW, v);
    }
    if tick.redraw {
        crate::pass::notes::note_show(&mut ui.note, |n| {
            n.sleeptest(ms, app::sleeptest::LABELS[usize::from(tick.text)], tick.left_s);
        });
        ui.redraw.request();
    }
}

/// The Upgrade box state from the bootloader's update flag as the status page record holds it (settings upgrade_record); the bar
/// rows are redrawn when it changed on the open Upgrade page. The state has three writers: ui::menu::effects on a
/// written flag (the key press), this sync after a console ARM/DISARM, and this sync in the timers poll (every
/// POWER_POLL_MS: an arm from an earlier boot, a flag changed elsewhere).
// Cold (key / console / 2 s poll): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn upgrade_sync(menu: &mut ui::menu::Menu) {
    let upgrade = match status_page::flag() {
        status_page::Flag::Idle => ui::menu::UpgradeState::Idle,
        status_page::Flag::Armed => ui::menu::UpgradeState::Armed,
        status_page::Flag::Unknown => ui::menu::UpgradeState::Error,
    };
    menu.set_upgrade(upgrade); // the bar's redraw: ui::screen::dirty
}
