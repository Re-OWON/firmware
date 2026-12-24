//! Console domain handler: device: ARM / REBOOT, status page, DMM link, uptime, the no-kick HANG, generator trim, backlight, keypad, battery (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::device` (plain values in, text pinned by the host tests there).
use crate::{Hw, dmm_link, msc};
#[cfg(feature = "debug-deep")]
use crate::display;
use console::{Action, DeviceCmd};
use crate::console_cmd::flash::low_battery_reply;
use crate::pass::battery::{BatterySource, set_update_flag};
use crate::pass::state::{AcqState, app_view, FileState, Pass, Pending, PowerState, store, time, UiState, UsbState};
use crate::pass::timers::upgrade_sync;
use console::reply::device as reply;

/// USB reply time before the reboot detach: ~50 ms of main-loop passes at 120 MHz.
const REBOOT_DELAY_CYCLES: u32 = 6_000_000;
/// Console lines of the device: ARM / REBOOT, status page flag, DMM link, uptime, generator trim and registers,
/// backlight, keypad, battery.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_device(
    cmd: DeviceCmd, hw: &mut Hw, acq: &mut AcqState, ui: &mut UiState, usb: &mut UsbState, files: &mut FileState,
    power: &mut PowerState, pending: &mut Pending, t: Pass
) -> Action {
    let Pass { now, ms } = t;
    let mut kick = time!(hw).kick();
    match cmd {
        DeviceCmd::Arm(armed) => {
            let reply = console_arm(&mut usb.disk, armed, &mut kick,
                                    BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: power.battery_force });
            upgrade_sync(&mut ui.menu); // box-lag the box follows a console ARM/DISARM at once
            reply
        }
        DeviceCmd::Reboot if usb.disk.busy() => console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")),
        DeviceCmd::Reboot => {
            pending.reboot_at = Some(now.wrapping_add(REBOOT_DELAY_CYCLES));
            console::reply_lit(console::lit!(b"REBOOTING"))
        }
        DeviceCmd::Flag => {
            use crate::status_page::word;
            reply::flag(word(2), word(0), word(3))
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmRead => {
            let d = &ui.dmm_ui;
            let kept = dmm_link::RAW_KEEP.min(hw.dmm.frames as usize);
            let mut raw: [(u32, &[u8]); dmm_link::RAW_KEEP] = [(0, &[]); dmm_link::RAW_KEEP];
            for (k, slot) in raw.iter_mut().enumerate().take(kept) {
                let i = (hw.dmm.frames as usize + dmm_link::RAW_KEEP - 1 - k) % dmm_link::RAW_KEEP;
                *slot = (hw.dmm.raw_ms[i], &hw.dmm.raw[i][..usize::from(hw.dmm.raw_len[i])]);
            }
            reply::dmm(&reply::DmmLink {
                open: hw.dmm.is_open(), power: hw.dmm.power(), link: link_name(d.link), busy: hw.dmm.busy(), bytes: hw.dmm.bytes,
                frames: hw.dmm.frames, start_answers: hw.dmm.start_answers, ms, rx_prio: hw.dmm.rx_prio(), rx_overrun: hw.dmm.rx_overrun(),
                tx_bytes: hw.dmm.tx_bytes,
            }, &raw[..kept])
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmUi => reply::dmm_ui(ui.dmm_ui.hold, ui.dmm_ui.note),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::DmmPwr(on) => {
            if hw.dmm.raw_power(on, &mut hw.fpga) { console::reply_lit(console::lit!(b"DMMPWR OK")) } else { console::reply_lit(console::lit!(b"ERR DMMPWR link closed")) }
        }
        DeviceCmd::Crash => crash_reply(),
        DeviceCmd::Uptime => reply::uptime(hw.uptime.ms(), hw.reset_flags, crate::fault::debugger_seen()),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::Hang => match reply::hang_refusal(crate::fault::debugger_attached(), crate::fault::debugger_used()) {
            Some(refusal) => refusal,
            None if usb.disk.busy() => console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")),
            None => {
                pending.hang_at = Some(now.wrapping_add(REBOOT_DELAY_CYCLES));
                reply::hang_started()
            }
        },
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenTrim(counts) => {
            files.saver.update(ms, |s| s.gen_zero = Some(counts)); // stored (debounced save)
            reply::gen_trim(counts, acq.acquire.set_gen_trim(&mut hw.fpga, counts))
        }
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::Gen(a) => console_gen(&mut hw.fpga, acq, &mut ui.redraw, a),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenQuery => reply::gen_query(&acq.app.gen_settings().gen(), acq.app.gen_settings().on),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::GenMod(cmd) => console_gen_mod(&mut hw.fpga, acq, &mut ui.redraw, cmd),
        #[cfg(feature = "debug-deep")]
        DeviceCmd::GenTrig => {
            let fw = &mut acq.acquire.fw;
            if fw.modrun.trigger(&mut hw.fpga, fw.gen_live.as_ref(), fw.arb.running(), &acq.app.gen_settings().modulation, ms) {
                console::reply_lit(console::lit!(b"GEN TRIG OK"))
            } else {
                console::reply_lit(console::lit!(b"ERR GEN TRIG needs BURST MANUAL, output on"))
            }
        }
        #[cfg(feature = "debug-deep")]
        DeviceCmd::SleepTest(delay_s) => {
            if ui.image.is_match() && ui.sleeptest.start(ms, u32::from(delay_s)) {
                reply::sleeptest(delay_s)
            } else {
                console::reply_lit(console::lit!(b"ERR SLEEPTEST needs this firmware's FPGA image, none running"))
            }
        }
        #[cfg(feature = "debug-deep")]
        DeviceCmd::Backlight(duty) => reply::backlight(display::set_backlight(&mut hw.fpga, duty)),
        #[cfg(feature = "debug-deep")]
        DeviceCmd::Keys => reply::keys(hw.keys.word, hw.keys.code, hw.keys.presses, hw.keys.last_code),
        #[cfg(feature = "debug-cmds")]
        DeviceCmd::BatteryForce(f) => {
            power.battery_force = f;
            reply::battery_force(f)
        }
        DeviceCmd::Battery => reply::battery(match hw.battery.as_ref().map_err(|e| *e).and_then(|adc| adc.read(&hw.gpiob)) {
            Ok(r) => Ok(reply::Battery { mv: r.battery_mv, raw: r.battery_raw, vref: r.vrefint_raw, vref_min: r.vrefint_min,
                                         vref_max: r.vrefint_max, vdda_mv: r.vdda_mv, external_power: r.external_power }),
            Err(e) => Err(match e {
                crate::adc::AdcError::Calibration => "Calibration",
                crate::adc::AdcError::Conversion => "Conversion",
                crate::adc::AdcError::Reference => "Reference",
            }),
        }),
        #[cfg(not(feature = "debug-deep"))]
        _ => Action::None, // the debug set (debug-cmds) / its deep tail (debug-deep): never parsed in this build (console/Cargo.toml)
    }
}

/// `GEN MOD?` = the settings; `GEN MOD <mode>..` sets them as an SCPI set does (the GenMod setters'
/// clamps, Command::Gen: a running output retunes, the pass then syncs the modulation rows).
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn console_gen_mod(
    fpga: &mut crate::Fpga, acq: &mut AcqState, redraw: &mut ui::sweep::Redraw, cmd: Option<console::GenModCmd>,
) -> Action {
    if let Some(c) = cmd {
        let mut next = *acq.app.gen_settings();
        let f = next.f_uhz();
        c.apply(&mut next.modulation, f);
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        if app.apply(app::command::Command::Gen(next), &mut ports).error.is_some() {
            return console::reply_lit(console::lit!(b"ERR GEN MOD refused (file load running or generator write failed)"));
        }
        redraw.request(); // the GEN screen shows it at once
    }
    reply::gen_mod(&acq.app.gen_settings().modulation)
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
pub(super) fn hang_due(hw: &mut Hw, usb: &mut UsbState, files: &mut FileState, pending: &mut Pending, t: Pass) {
    let Some(at) = pending.hang_at else { return };
    if t.now.wrapping_sub(at) >= 0x8000_0000 {
        return; // not due yet
    }
    pending.hang_at = None;
    pending.loop_exempt = true; // the pass holds HANG_MS: not a loop-rate sample
    let line = match reply::hang_refusal(crate::fault::debugger_attached(), crate::fault::debugger_used()) {
        Some(refusal) => refusal,
        None if usb.disk.busy() => console::reply_lit(console::lit!(b"ERR mass storage transfer in progress")),
        None => {
            {
                let mut kick = time!(hw).kick();
                files.flush_now(&mut store!(hw).drive(&mut kick, &mut usb.disk));
            }
            let clock = hw.clock;
            let start = clock.now_cycles();
            let mut spins: u32 = 0;
            while clock.now_cycles().wrapping_sub(start) < HANG_CYCLES && spins < HANG_SPIN_CAP {
                spins += 1;
            }
            reply::hang_survived()
        }
    };
    if let Action::Reply(l) = line {
        let _ = usb.cdc_tx.push(l.as_bytes());
    }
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
pub(crate) fn console_gen(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, redraw: &mut ui::sweep::Redraw, a: Option<console::GenArgs>) -> console::Action {
    let g = a.map(|a| a.gen());
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    // the screen takes the setting (limits = the record's), the generator gets what the screen holds
    if app.apply(app::command::Command::GenConsole(g), &mut ports).error.is_some() {
        return console::reply::keys::gen(console::reply::keys::GenOutcome::Busy); // a file load runs
    }
    redraw.request(); // the GEN screen shows it at once
    use console::reply::keys::GenOutcome;
    console::reply::keys::gen(match app.gen_console_result() {
        Ok(Some(r)) => GenOutcome::On { band_word: r.band_word, band_ref: r.band_ref, gain: r.gain, phase: r.phase },
        Ok(None) => GenOutcome::Off,
        Err(0) => GenOutcome::NoMaster,
        Err(id) => GenOutcome::NotClean { id },
    })
}

/// Console `ARM` / `DISARM`. arming is refused below the flash floor (also when unreadable), nothing written;
/// DISARM is never refused (it only makes the next boot safer). `battery` = the floor reading's source (read for ARM only).
// Cold (console path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn console_arm(disk: &mut msc::Disk, armed: bool, kick: &mut dyn FnMut(), battery: BatterySource) -> Action {
    if armed {
        if let Err(low) = app::low_battery::flash_floor(battery.mv()) {
            return low_battery_reply("", low);
        }
    }
    match set_update_flag(disk, armed, kick) {
        Ok(()) if armed => console::reply_lit(console::lit!(b"ARMED")),
        Ok(()) => console::reply_lit(console::lit!(b"DISARMED")),
        Err(e) => console::reply(e.trim_ascii_start()),
    }
}

#[cfg(not(test))] // FWHOST: target only (linker symbols)
unsafe extern "C" {
    /// Start of the app image: the cortex-m-rt vector table = the memory.x FLASH origin (the symbol's address).
    // static: debugger-read: linker symbol, the lower bound of the image `CRASH?` may read
    static __vector_table: u8;
    /// Load address of `.data` in flash; `.data` is the last part of the image.
    // static: debugger-read: linker symbol, the end of the image is this plus the `.data` size
    static __sidata: u8;
    /// Run address bounds of `.data` (their difference = its size).
    // static: debugger-read: linker symbol, start of `.data` in RAM
    static __sdata: u8;
    // static: debugger-read: linker symbol, end of `.data` in RAM
    static __edata: u8;
}

#[cfg(test)]
fn crash_reply() -> Action {
    reply::crash_none() // FWHOST: no preserved RAM and no flash image on the host
}

/// `CRASH?`: the crash record decoded (app::diag::crash_of) against the app image bytes. The record is read, not erased.
#[cfg(not(test))]
fn crash_reply() -> Action {
    use app::diag::{crash_of, Crash, FAULT_RECORD_WORDS};
    use core::ptr::{addr_of, read_volatile};
    let mut words = [0u32; FAULT_RECORD_WORDS];
    let rec = addr_of!(crate::fault::FAULT_RECORD) as *const u32;
    for (i, w) in words.iter_mut().enumerate() {
        // SAFETY: FAULT_RECORD is FAULT_RECORD_WORDS aligned words; volatile because a reset-surviving crash path writes it.
        *w = unsafe { read_volatile(rec.add(i)) };
    }
    let base = addr_of!(__vector_table) as usize;
    let end = addr_of!(__sidata) as usize + (addr_of!(__edata) as usize - addr_of!(__sdata) as usize);
    // SAFETY: base..end is the flash image the linker laid out (vector table up to the end of the `.data` load image);
    // flash is mapped read-only for the whole run, so a shared slice of it is valid for 'static.
    let image = unsafe { core::slice::from_raw_parts(base as *const u8, end - base) };
    match crash_of(&words, base as u32, image) {
        Crash::None => reply::crash_none(),
        Crash::Panic { file, line } => reply::crash_panic(file, line),
        Crash::Fault { kind, pc, lr, cfsr, irq } => reply::crash_fault(kind, irq, pc, lr, cfsr),
    }
}
