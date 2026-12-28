//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// Timers poll (every POWER_POLL_MS): shutdown activity (`busy` or `remote_use`), the Backlight
/// time, the Turned-on item. True = Shutdown time passed (power-off on the key path: settings save,
/// power hold off).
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
    let UiState { timers, menu, remote_use, .. } = ui;
    // a new Turned-on / About minute redraws through ui::screen::dirty
    menu.set_inputs(menu.inputs().with_on_ms(uptime_ms));
    let active = core::mem::take(remote_use) || busy;
    match timers.poll(ms, active, Limits::chosen(settings), on_battery) {
        Due::BacklightOff | Due::Dim | Due::Undim => {
            display::set_backlight(&mut *fpga, timers.duty(settings));
            false
        }
        Due::PowerOff => true,
        Due::Nothing => false,
    }
}
