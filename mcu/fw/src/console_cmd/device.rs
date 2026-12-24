//! Console domain handler: device: ARM / REBOOT, status page, DMM link, uptime, the no-kick HANG, generator trim, backlight, keypad, battery (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::device` (plain values in, text pinned by the host tests there).
use crate::console_cmd::flash::low_battery_reply;
#[cfg(feature = "debug-deep")]
use crate::display;
use crate::pass::battery::{BatterySource, set_update_flag};
use crate::pass::state::{
    AcqState, FileState, Pass, Pending, PowerState, Store, Time, UiState, UsbState, Work,
};
use crate::pass::timers::upgrade_state;
use crate::{Hw, dmm_link, msc};
use console::reply::device as reply;
use console::{DeviceCmd, Line};

/// USB reply time before the reboot detach: ~50 ms of main-loop passes at 120 MHz.
const REBOOT_DELAY_CYCLES: u32 = 6_000_000;
/// Console lines of the device: ARM / REBOOT, status page flag, DMM link, uptime, generator trim and registers,
/// backlight, keypad, battery.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_device(
    out: &mut Line,
    cmd: DeviceCmd,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
    t: Pass,
) {
    let Pass { now, ms } = t;
    let Work { acq, ui, usb, files, pending } = w;
    match cmd {
        DeviceCmd::Arm(armed) => arm_reply(out, hw, ui, usb, power.battery_force, armed),
        DeviceCmd::Reboot if usb.disk.busy() => {
            out.say(console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")));
        }
        DeviceCmd::Reboot => {
            pending.reboot_at = Some(now.wrapping_add(REBOOT_DELAY_CYCLES));
            out.say(console::reply_lit(console::lit!(b"REBOOTING")));
        }
        DeviceCmd::Flag => {
            use crate::status_page::{reported_word, word};
            out.say(reply::flag(reported_word(), word(0), word(3)));
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmRead => dmm_read_reply(out, hw, ui, ms),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmUi => out.say(reply::dmm_ui(ui.dmm_ui.hold, ui.dmm_ui.note)),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmPwr(on) => {
            if hw.dmm.raw_power(on, &mut hw.fpga) {
                out.say(console::reply_lit(console::lit!(b"DMMPWR OK")));
            } else {
                out.say(console::reply_lit(console::lit!(b"ERR DMMPWR link closed")));
            }
        }
        DeviceCmd::Crash => crash_reply(out),
        DeviceCmd::Uptime => {
            out.say(reply::uptime(hw.uptime.ms(), hw.reset_flags, crate::fault::debugger_seen()));
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::Hang => hang_reply(out, usb, pending, now),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenTrim(counts) => {
            files.saver.update(ms, |s| s.gen_zero = Some(counts)); // stored (debounced save)
            out.say(reply::gen_trim(counts, acq.acquire.set_gen_trim(&mut hw.fpga, counts)));
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::Gen(a) => console_gen(out, &mut hw.fpga, acq, &mut ui.redraw, a),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenQuery => {
            out.say(reply::gen_query(&acq.app.gen_settings().gen(), acq.app.gen_settings().on));
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenMod(cmd) => console_gen_mod(out, &mut hw.fpga, acq, &mut ui.redraw, cmd),
        #[cfg(feature = "debug-deep")]
        DeviceCmd::GenTrig => {
            if acq.acquire.modulation_trigger(&mut hw.fpga, &acq.app.gen_settings().modulation, ms)
            {
                out.say(console::reply_lit(console::lit!(b"GEN TRIG OK")))
            } else {
                out.say(console::reply_lit(console::lit!(
                    b"ERR GEN TRIG needs BURST MANUAL, output on"
                )))
            }
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::SleepTest(delay_s) => {
            if ui.image.is_match() && ui.sleeptest.start(ms, u32::from(delay_s)) {
                out.say(reply::sleeptest(delay_s));
            } else {
                out.say(console::reply_lit(console::lit!(
                    b"ERR SLEEPTEST needs this firmware's FPGA image, none running"
                )));
            }
        }
        #[cfg(feature = "debug-deep")]
        DeviceCmd::Backlight(duty) => {
            out.say(reply::backlight(display::set_backlight(&mut hw.fpga, duty)))
        }
        #[cfg(feature = "debug-deep")]
        DeviceCmd::Keys => {
            out.say(reply::keys(hw.keys.word, hw.keys.code, hw.keys.presses, hw.keys.last_code))
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::BatteryForce(f) => {
            power.battery_force = f;
            out.say(reply::battery_force(f));
        }
        DeviceCmd::Battery => battery_reply(out, hw),
        #[cfg(not(feature = "debug-deep"))]
        _ => {} // the debug set (debug-cmds) / its deep tail (debug-deep): never parsed in this build (console/Cargo.toml)
    }
}

/// `ARM` / `DISARM`: the update flag, then the Upgrade box follows at once.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn arm_reply(
    out: &mut Line,
    hw: &Hw,
    ui: &mut UiState,
    usb: &mut UsbState,
    battery_force: Option<u32>,
    armed: bool,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    console_arm(
        out,
        &mut usb.disk,
        armed,
        &mut kick,
        BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: battery_force },
    );
    // the Upgrade box follows a console ARM / DISARM at once
    ui.menu.set_inputs(ui.menu.inputs().with_upgrade(upgrade_state()));
}

/// `DMM?`: the link state and the last raw frames.
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn dmm_read_reply(out: &mut Line, hw: &Hw, ui: &UiState, ms: u32) {
    let d = &ui.dmm_ui;
    let kept = dmm_link::RAW_KEEP.min(hw.dmm.frames as usize);
    let mut raw: [(u32, &[u8]); dmm_link::RAW_KEEP] = [(0, &[]); dmm_link::RAW_KEEP];
    for (k, slot) in raw.iter_mut().enumerate().take(kept) {
        let i = (hw.dmm.frames as usize + dmm_link::RAW_KEEP - 1 - k) % dmm_link::RAW_KEEP;
        *slot = (hw.dmm.raw_ms[i], &hw.dmm.raw[i][..usize::from(hw.dmm.raw_len[i])]);
    }
    out.say(reply::dmm(
        &reply::DmmLink {
            open: hw.dmm.is_open(),
            power: hw.dmm.power(),
            link: link_name(d.link),
            busy: hw.dmm.busy(),
            bytes: hw.dmm.bytes,
            frames: hw.dmm.frames,
            start_answers: hw.dmm.start_answers,
            ms,
            rx_prio: hw.dmm.rx_prio(),
            rx_overrun: hw.dmm.rx_overrun(),
            tx_bytes: hw.dmm.tx_bytes,
        },
        &raw[..kept],
    ));
}

/// `HANG`: the no-kick hang after the reply, unless a debugger is attached or a transfer runs.
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn hang_reply(out: &mut Line, usb: &UsbState, pending: &mut Pending, now: u32) {
    match reply::hang_refusal(crate::fault::debugger_attached(), crate::fault::debugger_used()) {
        Some(refusal) => out.say(refusal),
        None if usb.disk.busy() => {
            out.say(console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")));
        }
        None => {
            pending.hang_at = Some(now.wrapping_add(REBOOT_DELAY_CYCLES));
            out.say(reply::hang_started());
        }
    }
}

/// `BATTERY?`: the ADC read of the battery.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn battery_reply(out: &mut Line, hw: &Hw) {
    out.say(reply::battery(
        match hw.battery.as_ref().map_err(|e| *e).and_then(|adc| adc.read(&hw.gpiob)) {
            Ok(r) => Ok(reply::Battery {
                mv: r.battery_mv,
                raw: r.battery_raw,
                vref: r.vrefint_raw,
                vref_min: r.vrefint_min,
                vref_max: r.vrefint_max,
                vdda_mv: r.vdda_mv,
                external_power: r.external_power,
            }),
            Err(e) => Err(match e {
                crate::adc::AdcError::Calibration => "Calibration",
                crate::adc::AdcError::Conversion => "Conversion",
                crate::adc::AdcError::Reference => "Reference",
            }),
        },
    ));
}

/// `GEN MOD?` = the settings; `GEN MOD <mode>..` sets them as an SCPI set does (the GenMod setters'
/// clamps, Command::Gen: a running output retunes, the pass then syncs the modulation rows).
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn console_gen_mod(
    out: &mut Line,
    fpga: &mut crate::Fpga,
    acq: &mut AcqState,
    redraw: &mut ui::sweep::Redraw,
    cmd: Option<console::GenModCmd>,
) {
    if let Some(c) = cmd {
        let mut next = *acq.app.gen_settings();
        let f = next.f_uhz();
        c.apply(&mut next.modulation, f);
        let (app, mut ports) = acq.app_view(&mut *fpga);
        if app.apply(app::command::Command::Gen(next), &mut ports).error.is_some() {
            return out.say(console::reply_lit(console::lit!(
                b"ERR GEN MOD refused (file load running or generator write failed)"
            )));
        }
        redraw.request(); // the GEN screen shows it at once
    }
    out.say(reply::gen_mod(&acq.app.gen_settings().modulation));
}

/// `HANG`: the spin bound in DWT cycles (25 s at 120 MHz = 3.0e9 < 2^32: one wrapping u32 span, no wrap ambiguity).
#[cfg(feature = "debug-cmds")]
const HANG_CYCLES: u32 = console::HANG_MS * crate::clock::CYCLES_PER_MS;
/// `HANG`: iteration cap of the spin, should the DWT counter stop (a stopped counter must not leave the unit on with no
/// power key). One iteration is a volatile DWT read, a subtract, a compare, a counter add and a taken branch: >= 4
/// cycles, so the cap is never reached while the counter runs; a stopped counter ends after <= HANG_CYCLES / 4
/// iterations (a few times HANG_MS at most).
#[cfg(feature = "debug-cmds")]
const HANG_SPIN_CAP: u32 = HANG_CYCLES / 4;

/// Console `HANG`, the due part (called at the top of `console_dispatch`, a main-loop pass, after the acceptance reply
/// went out): the debugger refusal is asked again, a pending settings save is written (a FWDGT reset loses RAM; the
/// host compares SETUP? before and after), then the loop spins `HANG_CYCLES` without a watchdog reload (interrupts stay
/// on: the USBD interrupt only latches events, it never reloads FWDGT; `Clock::kick` is the only reload). A running
/// FWDGT resets the MCU inside the spin; past the bound the pass goes on and `HANG SURVIVED` is queued.
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn hang_due(
    hw: &mut Hw,
    usb: &mut UsbState,
    files: &mut FileState,
    pending: &mut Pending,
    t: Pass,
) {
    let Some(at) = pending.hang_at else { return };
    if !app::timers::reached(t.now, at) {
        return; // not due yet
    }
    pending.hang_at = None;
    pending.loop_exempt = true; // the pass holds HANG_MS: not a loop-rate sample
    let mut out = Line::new();
    match reply::hang_refusal(crate::fault::debugger_attached(), crate::fault::debugger_used()) {
        Some(refusal) => out.say(refusal),
        None if usb.disk.busy() => {
            out.say(console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")));
        }
        None => {
            {
                let mut kick = Time::new(hw.clock, &hw.uptime).kick();
                files.flush_now(
                    &mut Store::new(&hw.flash, &hw.port_a).drive(&mut kick, &mut usb.disk),
                );
            }
            let clock = hw.clock;
            let start = clock.now_cycles();
            let mut spins: u32 = 0;
            while clock.now_cycles().wrapping_sub(start) < HANG_CYCLES && spins < HANG_SPIN_CAP {
                spins += 1;
            }
            out.say(reply::hang_survived());
        }
    }
    let _ = usb.cdc_tx.push(out.as_bytes());
}

/// The `DMM?` link word: the `dmm::session::Link` variant name (no `derive(Debug)` text).
#[cfg(feature = "debug-cmds")]
#[cfg_attr(target_os = "none", optimize(size))]
fn link_name(l: dmm::session::Link) -> &'static str {
    use dmm::session::Link;
    match l {
        Link::Off => "Off",
        Link::Starting => "Starting",
        Link::Failed => "Failed",
        Link::Running => "Running",
    }
}

/// Console `GEN`: the setting goes through the GEN screen's state (the GEN screen state), so the screen shows what was last set by
/// any path, and the generator gets what the screen holds (clamped to its limits). The reply format is unchanged.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn console_gen(
    out: &mut Line,
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    redraw: &mut ui::sweep::Redraw,
    a: Option<console::GenArgs>,
) {
    let g = a.map(|a| a.gen());
    let (app, mut ports) = acq.app_view(&mut *fpga);
    // the screen takes the setting (limits = the record's), the generator gets what the screen holds
    if app.apply(app::command::Command::GenConsole(g), &mut ports).error.is_some() {
        return out.say(console::reply::keys::gen(console::reply::keys::GenOutcome::Busy)); // a file load runs
    }
    redraw.request(); // the GEN screen shows it at once
    use console::reply::keys::GenOutcome;
    out.say(console::reply::keys::gen(match app.gen_console_result() {
        Ok(Some(r)) => GenOutcome::On {
            band_word: r.band_word,
            band_ref: r.band_ref,
            gain: r.gain,
            phase: r.phase,
        },
        Ok(None) => GenOutcome::Off,
        Err(app::command::GenError::NoCalibration) => GenOutcome::NoMaster,
        Err(app::command::GenError::OtherImage { id }) => GenOutcome::NotClean { id },
    }));
}

/// Console `ARM` / `DISARM`. arming is refused below the flash floor (also when unreadable), nothing written;
/// DISARM is never refused (it only makes the next boot safer). `battery` = the floor reading's source (read for ARM only).
// Cold (console path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn console_arm(
    out: &mut Line,
    disk: &mut msc::Disk,
    armed: bool,
    kick: &mut dyn FnMut(),
    battery: BatterySource,
) {
    if armed {
        if let Err(low) = app::low_battery::flash_floor(battery.mv()) {
            return low_battery_reply(out, "", low);
        }
    }
    match set_update_flag(disk, armed, kick) {
        Ok(()) if armed => out.say(console::reply_lit(console::lit!(b"ARMED"))),
        Ok(()) => out.say(console::reply_lit(console::lit!(b"DISARMED"))),
        Err(e) => out.say(console::reply(e.trim_ascii_start())),
    }
}

#[cfg(test)]
fn crash_reply(out: &mut Line) {
    out.say(reply::crash_none()) // FWHOST: no preserved RAM on the host
}

/// `CRASH?`: the crash record decoded (app::diag::crash_of). The record is read, not erased.
#[cfg(not(test))]
fn crash_reply(out: &mut Line) {
    use app::diag::{Crash, FAULT_RECORD_WORDS, crash_of};
    use core::ptr::{addr_of, read_volatile};
    let mut words = [0u32; FAULT_RECORD_WORDS];
    let rec = addr_of!(crate::fault::FAULT_RECORD) as *const u32;
    for (i, w) in words.iter_mut().enumerate() {
        // SAFETY: FAULT_RECORD is FAULT_RECORD_WORDS aligned words; volatile because its content
        // survives a reset, unknown to the compiler.
        *w = unsafe { read_volatile(rec.add(i)) };
    }
    match crash_of(&words) {
        Crash::None => out.say(reply::crash_none()),
        Crash::Panic { calls } => out.say(reply::crash_panic(&calls)),
        Crash::Fault { kind, pc, lr, cfsr, irq } => {
            out.say(reply::crash_fault(kind, irq, pc, lr, cfsr));
        }
    }
}
