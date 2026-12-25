//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// Timers poll (every POWER_POLL_MS): shutdown activity (`busy` or REMOTE_USE), the Backlight
/// time, the Turned-on item. True = Shutdown time passed (power-off on the key path: settings
/// save, power hold off).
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
    // a running sleep-current test: backlight at the menu Brightness all along (Unlimited, Auto
    // dim Off) and the test is activity (no auto power-off); the key abort path ends it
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
