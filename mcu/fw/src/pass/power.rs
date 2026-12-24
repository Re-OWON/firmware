//! Main-loop pass of the power owner.
use crate::pass::battery::BatterySource;
use crate::pass::state::{
    AcqState, DiagState, FileState, Pass, Pending, PowerState, Store, Time, UiState,
};
use crate::pass::timers::timers_poll;
use crate::{HEARTBEAT, clock, msc};
use core::sync::atomic::Ordering;

/// Battery / external-power poll period (one ADC average, ~1-2 ms).
pub(crate) const POWER_POLL_MS: u32 = 2000;
/// The pass top: returns the time of this pass (`Pass`) for the later passes.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(speed))] // per-pass loop timing, hot (fw crate at "z")
pub(crate) fn pass_power(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    power_key: &mut crate::power::PowerKey,
    battery: &Result<crate::adc::BatteryAdc, crate::adc::AdcError>,
    gpiob: &crate::ports::PortB,
    acq: &AcqState,
    ui: &mut UiState,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    power: &mut PowerState,
    diag: &mut DiagState,
    pending: &mut Pending,
) -> Pass {
    let mut kick = time.kick();
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
    kick();
    let now = time.clock.now_cycles();
    {
        // the pass that just ended (top to top); exempt also when a settings save ran in it or an exempt task (the one
        // task list: Self-cal, a CSV / screenshot save) ran at its top or still runs now
        let saves = (files.saver.writes, files.saver.errors);
        let cal = crate::task::list(acq.app.selfcal(), files, disk).exempt();
        let exempt = pending.loop_exempt || saves != diag.loop_saves || cal || diag.loop_cal;
        let pass_us = now.wrapping_sub(diag.loop_prev) / (clock::SYSCLK_HZ / 1_000_000);
        if !exempt && pass_us > diag.loop_stat.max_us {
            (diag.max_pass_sh_us, diag.max_pass_sw_us) = (diag.pass_sh_us, ui.pass_sw_us);
        }
        diag.max_sw_us = diag.max_sw_us.max(ui.pass_sw_us);
        diag.loop_stat.record(pass_us, exempt);
        (diag.loop_prev, diag.loop_saves, diag.loop_cal, pending.loop_exempt) =
            (now, saves, cal, false);
    }
    let low_battery_due = power
        .low_battery_off_at
        .is_some_and(|t| (time.uptime.ms() as u32).wrapping_sub(t) < 1 << 31);
    let key = power_key.poll(store.port_a, now);
    // the window is only asked when a power-off is due (cold path); the low-battery power-off is never refused
    let verdict = if key | power.auto_off_due {
        power.slot_a_window.power_off(time.uptime.ms() as u32, key, disk.busy())
    } else {
        app::flashwin::PowerOff::Refused
    };
    if low_battery_due || verdict != app::flashwin::PowerOff::Refused {
        // the log, a running save and the settings are ended before the power drops
        files.flush_now(&mut store.drive(&mut kick, disk));
        if verdict == app::flashwin::PowerOff::Restart && !low_battery_due {
            // slot A without an image: the power key restarts the update step (`pass::fpga_update::finish`)
            pending.reboot_at = Some(now);
        } else {
            store.port_a.release_power_hold();
            // the unit runs on while the key is held: no file step until the power is gone (pass_files)
            files.power_off_ms = Some(time.uptime.ms() as u32);
        }
    }
    time.uptime.update(now);
    let ms = time.uptime.ms() as u32;
    if ui.sleeptest.active() {
        crate::pass::timers::sleeptest_pass(ui, ms, fpga, false);
    }
    if ms.wrapping_sub(power.power_polled_ms) >= POWER_POLL_MS {
        // status slot (bars, USB plug, bolt); redraw only when what it shows changes.
        power.power_polled_ms = ms;
        #[cfg(not(test))] // host: no preserved RAM
        if ms >= settings::crash_count::GOOD_RUN_MS {
            crate::fault::clear_restart_count();
        }
        let reading = BatterySource { adc: battery, gpiob, force: power.battery_force }.reading();
        // 8.x-LOWBAT: mean over a window, latched; power drops NOTE_MS after the note (save first, key path).
        if power.low_battery.push(reading.map(|(mv, _)| mv)) == app::low_battery::Verdict::PowerOff
            && power.low_battery_off_at.is_none()
        {
            power.low_battery_off_at = Some(ms.wrapping_add(app::low_battery::NOTE_MS));
        }
        let p = reading.map_or(0, |(mv, ext)| 1 << 31 | (ext as u32) << 30 | mv.min(0xFFFF))
            | (power.low_battery_off_at.is_some() as u32) << 29;
        power.reading = p; // a shown change redraws the top bar: ui::screen::dirty
        let busy = crate::task::list(acq.app.selfcal(), files, disk).busy();
        power.auto_off_due = timers_poll(
            ui,
            acq.app.settings(),
            ms,
            time.uptime.ms(),
            busy,
            reading.is_some_and(|(_, ext)| !ext),
            fpga,
        );
    }
    // the key scan runs every pass; events (press, chord, arrow repeat) from the debounced held key.
    Pass { now, ms }
}

/// The status slot's battery / external-power input from `PowerState::reading`.
pub(crate) fn power_input(reading: u32) -> ui::main_screen::PowerInput {
    ui::main_screen::PowerInput {
        battery_mv: (reading & 1 << 31 != 0).then_some(reading & 0xFFFF),
        external: reading & 1 << 30 != 0,
        low_battery_off: reading & 1 << 29 != 0,
    }
}
