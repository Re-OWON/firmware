//! Main-loop pass of the power owner.
use crate::pass::state::{DiagState, Io, Pass, PowerState, Work};
use crate::pass::timers::timers_poll;
use crate::{HEARTBEAT, Hw, clock};
use core::sync::atomic::Ordering;
use ui::main_screen::PowerInput;

/// Battery / external-power poll period (one ADC average, ~1-2 ms).
pub(crate) const POWER_POLL_MS: u32 = 2000;
/// The pass top: returns the time of this pass (`Pass`) for the later passes.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // per-pass loop timing, hot (fw crate at "z")
pub(crate) fn pass_power(
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
    diag: &mut DiagState,
) -> Pass {
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
    (hw.time().kick())();
    let now = hw.clock.now_cycles();
    loop_pass_top(w, diag, now);
    // once: a power-off that came after the due time ended it (the unit may stay supplied by USB)
    let low_battery_due = power.low_battery_off_at.is_some_and(|due_ms| {
        app::timers::reached(hw.uptime.ms32(), due_ms)
            && !w.files.power_off_ms.is_some_and(|at| app::timers::reached(at, due_ms))
    });
    let key = hw.power_key.poll(&hw.port_a, now);
    if low_battery_due || key || power.auto_off_due {
        // the log, a running save and the settings are ended before the power drops
        let Io { time, store, .. } = hw.io();
        let log_end = w.files.flush_now(&mut store.drive(&mut time.kick(), &mut w.usb.disk));
        // the unit can stay on (USB supply): the end of the log is told (the menu offers Start)
        if let Some((note, source)) = log_end {
            crate::pass::files::log_end(w.acq, w.ui, source, note, time.uptime.ms32());
        }
        store.port_a.release_power_hold();
        // the unit runs on while the key is held: no file step until the power is gone
        // (pass_files)
        w.files.power_off_ms = Some(time.uptime.ms32());
    }
    // the clock is read again: a power-off flush kicked the watchdog, and each kick extended the
    // uptime to a time newer than `now`; updating with `now` would add a whole wrap (35.8 s)
    hw.uptime.update(hw.clock.now_cycles());
    let ms = hw.uptime.ms32();
    #[cfg(feature = "debug-cmds")]
    if w.ui.sleeptest.active() {
        crate::pass::timers::sleeptest_pass(w.ui, ms, &mut hw.fpga, false);
    }
    if ms.wrapping_sub(power.power_polled_ms) >= POWER_POLL_MS {
        power.power_polled_ms = ms;
        battery_poll(hw, w, power, ms);
    }
    Pass { now, ms }
}

/// The LOOP? statistics of the pass that just ended (top to top).
#[inline]
fn loop_pass_top(w: &mut Work<'_>, diag: &mut DiagState, now: u32) {
    // exempt also when a settings save ran in it or an exempt task (the one task list: Self-cal, a
    // CSV / screenshot save) ran at its top or still runs now
    let saves = (w.files.saver.writes, w.files.saver.errors);
    let cal = crate::task::list(w.acq.app.selfcal(), w.files, &w.usb.disk, w.acq.acquire.readout())
        .exempt();
    let exempt = w.pending.loop_exempt || saves != diag.loop_saves || cal || diag.loop_cal;
    let pass_us = now.wrapping_sub(diag.loop_prev) / (clock::SYSCLK_HZ / 1_000_000);
    if !exempt && pass_us > diag.loop_stat.max_us {
        (diag.max_pass_sh_us, diag.max_pass_sw_us) = (diag.pass_sh_us, w.ui.pass_sw_us);
    }
    diag.max_sw_us = diag.max_sw_us.max(w.ui.pass_sw_us);
    diag.loop_stat.record(pass_us, exempt);
    (diag.loop_prev, diag.loop_saves, diag.loop_cal, w.pending.loop_exempt) =
        (now, saves, cal, false);
}

/// Every `POWER_POLL_MS`: the battery reading of the status slot (bars, USB plug, bolt), the
/// low-battery power-off and the backlight / auto-shutdown timers.
#[inline]
fn battery_poll(hw: &mut Hw, w: &mut Work<'_>, power: &mut PowerState, ms: u32) {
    #[cfg(not(test))] // host: no preserved RAM
    if ms >= settings::crash_count::GOOD_RUN_MS {
        crate::fault::clear_restart_count();
    }
    let reading = hw.battery_source(power.battery_force).reading();
    // the mean over a window, latched; the power drops NOTE_MS after the note (save first, key
    // path)
    if power.low_battery.push(reading.map(|(mv, _)| mv)) == app::low_battery::Verdict::PowerOff
        && power.low_battery_off_at.is_none()
    {
        power.low_battery_off_at = Some(ms.wrapping_add(app::low_battery::NOTE_MS));
    }
    // a shown change redraws the top bar: ui::screen::dirty
    power.input = PowerInput {
        battery_bars: ui::main_screen::battery_bars_poll(
            power.input.battery_bars,
            &mut power.bar_misses,
            reading.map(|(mv, _)| mv),
        ),
        external: reading.is_some_and(|(_, external)| external),
        low_battery_off: power.low_battery_off_at.is_some(),
    };
    let busy =
        crate::task::list(w.acq.app.selfcal(), w.files, &w.usb.disk, w.acq.acquire.readout())
            .busy();
    power.auto_off_due = timers_poll(
        w.ui,
        w.acq.app.settings(),
        ms,
        hw.uptime.ms(),
        busy,
        reading.is_some_and(|(_, external)| !external),
        &mut hw.fpga,
    );
}

#[cfg(test)]
mod tests {
    use crate::console_cmd::host_harness::{Harness, PASS_MS, drive_with};

    /// A low-battery power-off that does not cut the power (USB supply) runs once: the
    /// following passes do not flush again (which would drop a running drive transfer) and the
    /// file steps resume after `POWER_OFF_MS`.
    #[test]
    fn a_low_battery_power_off_runs_once() {
        let mut h = Harness::boot(drive_with(&[]));
        h.s.power.low_battery_off_at = Some(h.ms);
        h.passes(1);
        let first = h.s.files.power_off_ms.expect("the power-off ran");
        h.passes(5);
        assert_eq!(h.s.files.power_off_ms, Some(first), "the power-off ran again");
    }

    /// A due auto power-off and the held power key both power off; neither restarts the scope.
    #[test]
    fn a_due_auto_power_off_or_the_held_power_key_powers_off() {
        for key in [false, true] {
            let mut h = Harness::boot(drive_with(&[]));
            h.passes(1);
            assert_eq!(h.s.files.power_off_ms, None, "nothing is due");
            if key {
                h.s.hw.port_a.host_power_key(true);
                h.passes(2_000 / PASS_MS); // longer than the hold time of the key
            } else {
                h.s.power.auto_off_due = true;
                h.passes(1);
            }
            assert!(h.s.files.power_off_ms.is_some(), "key {key}");
            assert_eq!(h.s.pending.reboot_at, None, "key {key}");
        }
    }

    /// A power-off flush kicks the watchdog, and each kick extends the uptime with a newer time:
    /// the pass's own update must not then add a whole wrap of the cycle counter (35.8 s).
    #[test]
    fn a_power_off_flush_does_not_add_a_wrap_to_the_uptime() {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        h.s.files.saver.update(ms, |s| s.gen_zero = Some(7));
        h.s.power.low_battery_off_at = Some(ms);
        h.passes(1);
        assert!(h.s.files.power_off_ms.is_some(), "the power-off ran");
        assert_eq!(h.s.files.saver.writes, 1, "the flush wrote the settings (and kicked)");
        let real_ms = u64::from(crate::clock::host::cycles() / crate::clock::CYCLES_PER_MS);
        let up = h.s.hw.uptime.ms();
        assert!(up.abs_diff(real_ms) < 100, "uptime {up} ms, real {real_ms} ms");
    }
}
