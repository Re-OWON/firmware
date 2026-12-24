//! Key and menu helpers: menu_key, generator keys, FFT view, trigger centre, chords, focus.
use crate::pass::battery::{BatterySource, MenuEffects, menu_effects};
use crate::pass::image::about_close;
use crate::pass::modes::dmm_service;
use crate::pass::notes::{file_result_note, note_show, shot_mark};
use crate::pass::screen::{FrameState, screen_view, screenshot_flash, task_percent};
use crate::pass::selfcal::{key_cancels_selfcal, selfcal_cancel, selfcal_end, table_state_set};
use crate::pass::state::{
    AcqState, FileState, Mode, Pass, Pending, PowerState, Store, Time, UiState, UsbState, app_view,
};
use crate::pass::timers::key_acts;
use crate::{dma, keypad, msc, settings_io};
use app::key_route::{KeyStep, KeyUi};

/// A host that wrote within this time may still hold dirty FAT/dir sectors; Save -> File waits it out.
pub(crate) const SAVE_AFTER_HOST_WRITE_MS: u32 = 5_000;
/// A key no scope-mode app step acted on (the DMM / GEN / overlay / About / Mode / Shot routes).
const NOT_DID: app::command::KeyDid = app::command::KeyDid::Nothing;

/// One menu key (console `KEY <name>` or a mapped physical key); any event but `Ignored` redraws,
/// and so does an `Ignored` one the app then acted on (the third value: RUN/STOP, AUTO;
/// `app::command::KeyReply` names it for the console). System > Upgrade (confirmed) arms the FW
/// upgrade like console `ARM` (same battery floor, same flag write): the own bootloader flashes
/// REOWON.UPP from the drive at the next restart (HDS300 manual p21: the menu arms, the user
/// restarts; no reboot here); a press while armed disarms. `battery` = the floor reading's source
/// (read only when an arm needs it). Returns the event and a console note on the arm result (empty
/// for every other event).
pub(crate) fn menu_key(
    ui: &mut UiState,
    acq: &mut AcqState,
    press: app::keyrep::Press,
    ms: u32,
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    battery: BatterySource<'_>,
    disk: &mut msc::Disk,
) -> (ui::menu::Event, &'static str, app::command::KeyDid) {
    let mut kick_hw = time.kick();
    let kick: &mut dyn FnMut() = &mut kick_hw;
    // app::key_route::App::key_route (host-tested): the note line, the Shot / About / Mode / DMM / GEN routes, the menu step
    let step = {
        let mut k = KeyUi {
            menu: &mut ui.menu,
            note: &mut ui.note,
            dmm: &mut ui.dmm_ui,
            act: &mut ui.act,
            redraw: &mut ui.redraw,
            about_open: ui.about.open,
        };
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        app.key_route(&mut ports, &mut k, press.key, ms)
    };
    let (event, overlay_key) = match step {
        KeyStep::Done(event) => return (event, "", NOT_DID),
        KeyStep::AboutClose => {
            about_close(&mut ui.about, &mut ui.redraw);
            return (ui::menu::Event::Redraw, "", NOT_DID);
        }
        KeyStep::Menu { event, overlay } => (event, overlay),
    };
    // About, Upgrade arm (battery floor) and disarm: ui::menu::effects (host-tested call counts)
    let note = menu_effects(
        &mut ui.menu,
        event,
        &mut MenuEffects {
            disk,
            kick,
            fpga,
            battery,
            about: &mut ui.about,
            redraw: &mut ui.redraw,
        },
    );
    if event == ui::menu::Event::Do(ui::menu::Act::Upgrade)
        && ui.menu.upgrade() == ui::menu::UpgradeState::Armed
    {
        note_show(&mut ui.note, |n| n.upgrade_armed(ms)); // the arm result was only on the console before
    }
    if overlay_key {
        // the DMM / GEN screen has no scope controls: no key_after_menu (it would apply the scope setup)
        if event != ui::menu::Event::Ignored || ui.menu.panel_cancelled() {
            ui.redraw.request();
        }
        return (event, note, NOT_DID);
    }
    // the rest of a scope-mode key: app::command::App::key_after_menu (host-tested)
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    let after = app.key_after_menu(
        &mut ports,
        &mut ui.menu,
        &mut ui.cursors,
        &mut ui.note,
        press,
        event,
        ms,
    );
    if after.redraw {
        ui.redraw.request();
    }
    (event, note, after.did)
}

/// A recalled setting: its menu choices, and the Setup they give as the user Setup
/// (`App::load_state`, `Command::Recall`); a running acquisition cancels a running Self-cal and
/// restarts. Own frame (the Setup copies; stack-frame budget check: pass_menu_act <= 1024 B).
#[inline(never)]
fn recall_setup(
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    st: &settings_io::State,
    fpga: &mut impl fpgamap::Bus,
) {
    let means = acq.acquire.engine.trig_means();
    // Reference > Display = what is shown, not the recalled value
    let user = acq.app.load_state(st, |u| files.ref_io.sync_menu(u), &acq.shadow, means);
    if acq.app.acq_setup().is_some() {
        selfcal_cancel(fpga, acq, ui, &files.saver.saved.selfcal); // before the restart
    }
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    let _ = app.apply(app::command::Command::Recall(user), &mut ports); // restarts a running acquisition
}

pub(crate) use app::controls::focus;

/// The console's FFT view (FFT 0|1, FFT view), applied as a menu change (`App::console_fft_view`; a
/// running self-cal ends first, as SHADOW DEPTH). true = restarted (a running autoset ends).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn fft_view_apply(
    fpga: &mut impl fpgamap::Bus,
    ui: &mut UiState,
    stored: &Option<fpgamap::selfcal::Correction>,
    acq: &mut AcqState,
    view: &fpgamap::fft::Fft,
) -> bool {
    let changed = {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        app.console_fft_view(&mut ports, &mut ui.menu, view)
    };
    if changed {
        selfcal_cancel(fpga, acq, ui, stored);
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        let _ = app.apply(app::command::Command::UserChanged, &mut ports);
        // the console FFT path ends a running autoset (no second restart: the change already restarted)
        let _ = app.apply(app::command::Command::AutosetEndRemote { setup: true }, &mut ports);
    }
    changed
}

/// Main loop, `CentreWait::pending` set: the source's record arrived -> the pending chord centres the level now; none by
/// `CentreWait::deadline_ms` -> red "No signal" note, flag cleared.
#[inline(never)]
pub(crate) fn trigger_centre_pending(
    acq: &mut AcqState,
    ui: &mut UiState,
    fpga: &mut impl fpgamap::Bus,
    ms: u32,
) {
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    if app.centre_tick(&mut ports, &mut ui.note, ms) {
        ui.redraw.request();
    }
}

/// Cold (mcu/fw/memory.x): runs once per accepted key press, never every pass.
/// One key press, the panel's and the console's alike (a console key = a panel key by construction): `acts` false = the
/// press only woke the backlight (event Ignored, note " Wake"); else `menu_key`, the menu's `Do` act queued in `ui.act`, then
/// Reference > Target / Display (8.x-REF). Returns the event, the console note and whether a file read / REF upload
/// ran (the LOOP? exempt flag), and what the app did beyond the menu (`KeyDid`, for the console reply).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
pub(crate) fn key_press(
    ui: &mut UiState,
    acq: &mut AcqState,
    files: &mut FileState,
    press: app::keyrep::Press,
    acts: bool,
    ms: u32,
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    battery: BatterySource<'_>,
    disk: &mut msc::Disk<'static>,
) -> (ui::menu::Event, &'static str, bool, app::command::KeyDid) {
    let (event, note, did) = if acts {
        menu_key(ui, acq, press, ms, fpga, time, battery, disk)
    } else {
        (ui::menu::Event::Ignored, " Wake", NOT_DID)
    };
    if let ui::menu::Event::Do(a) = event {
        ui.act = Some(a);
    }
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, disk);
    let ref_key = files.ref_io.key_event(
        ui::refs::ref_key(event, &ui.menu),
        acq.app.settings(),
        &mut drive,
        fpga,
    );
    if ref_key.redraw {
        ui.redraw.request();
    }
    if let Some(w) = ref_key.menu {
        acq.app.apply_ref_menu(w);
    }
    let exempt = ref_key.io;
    (event, note, exempt, did)
}

#[inline(never)]
pub(crate) fn pass_keys(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    battery: BatterySource<'_>,
    flash: Option<&crate::spi_flash::SpiFlash>,
    port_a: &mut crate::gpio::PortA,
    dmm: &mut crate::dmm_link::DmmLink,
    keys: &mut keypad::Keypad,
    gpiob: &crate::ports::PortB,
    gpioc: &crate::ports::PortC,
    gpiod: &crate::ports::PortD,
    gpioe: &crate::ports::PortE,
    rcu: &crate::ports::Rcu,
    acq: &mut AcqState,
    ui: &mut UiState,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    pending: &mut Pending,
    t: Pass,
) {
    let Pass { now, ms } = t;
    keys.poll(gpioc, gpioe, now, ms);
    let held = app::keyscan::held(keys.code, &ui.console_hold, ms);
    // timers: a press while the backlight is dark only wakes it (it and its repeats do not act).
    let press = ui
        .key_events
        .update(held, ms)
        .filter(|p| key_acts(ui, acq.app.settings(), ms, p.repeat, fpga));
    if dmm_service(ui, &mut acq.app, dmm, rcu, port_a, gpiob, gpiod, fpga, ms) {
        ui.redraw.request();
    }
    // a key press runs its body (cold flash, mcu/fw/memory.x) per press; per pass only the scan and the DMM link
    if let Some(press) = press {
        keys_press_run(
            fpga, time, battery, flash, port_a, acq, ui, disk, files, pending, press, ms,
        );
    }
}

/// One accepted key press (`pass_keys` took it from the key events). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per press and repeat) and check 6 of the architecture gate keeps
/// every main-loop pass_* hot.
#[inline(never)]
fn keys_press_run(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    battery: BatterySource<'_>,
    flash: Option<&crate::spi_flash::SpiFlash>,
    port_a: &mut crate::gpio::PortA,
    acq: &mut AcqState,
    ui: &mut UiState,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    pending: &mut Pending,
    press: app::keyrep::Press,
    ms: u32,
) {
    // a key during a Self-cal run only cancels it (consumed).
    if key_cancels_selfcal(acq, ui, &files.saver.saved.selfcal, fpga) {
        return;
    }
    pending.loop_exempt |= key_press(
        ui,
        acq,
        files,
        press,
        true,
        ms,
        fpga,
        time,
        Store { flash, port_a },
        battery,
        disk,
    )
    .2;
}

#[inline(never)]
pub(crate) fn pass_menu_act(
    fpga: &mut impl fpgamap::Bus,
    dma: &mut dma::Dma,
    time: Time<'_>,
    store: Store<'_>,
    battery: BatterySource<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &PowerState,
    pending: &mut Pending,
    ms: u32,
) {
    let writes = usb.disk.blocks_written.wrapping_add(usb.disk.blocks_skipped);
    if writes != usb.host_writes {
        usb.host_writes = writes;
        usb.host_write_ms = Some(ms);
    }
    // the decode event list's page: the table cursor's (a different page of a done list re-decodes the held record
    // on the next run read; refused while no list key or a read runs: asked again next pass)
    if files.decode_csv.idle() {
        let _ = acq.decode.set_page(ui.menu.list_cursor().page());
    }
    // a menu action runs its body (cold flash, mcu/fw/memory.x) once; per pass only this take
    if let Some(a) = ui.act.take() {
        menu_act_run(fpga, dma, time, store, battery, acq, ui, usb, files, power, pending, ms, a);
    }
}

/// One menu action (`pass_menu_act` took it from `ui.act`). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per action) and check 6 of the architecture gate keeps every
/// main-loop pass_* hot.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn menu_act_run(
    fpga: &mut impl fpgamap::Bus,
    dma: &mut dma::Dma,
    time: Time<'_>,
    store: Store<'_>,
    battery: BatterySource<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &PowerState,
    pending: &mut Pending,
    ms: u32,
    a: ui::menu::Act,
) {
    // Save -> Setting (Save = current into the Target slot, Call = recall it), Default / Factory setting
    // (manual 'Save Settings', 'System'); then the debounced write of whatever changed.
    // The Shot key = Save -> File -> Save with Type Image, whatever File Type is set: the same
    // guards, notes and image branch below.
    let shot_key = a == ui::menu::Act::SaveImage;
    let a = if shot_key { ui::menu::Act::SaveFile } else { a };
    // a power-off during a FAT/root erase+program loses the volume -> no act that writes the drive below the flash
    // floor (app::low_battery::flash_floor, BAT FORCE applied). Unlike arm / S1E an unreadable ADC does not block a save.
    let refusal = app::low_battery::save_refusal(
        a.writes_drive(),
        || battery.mv(),
        usb.host_write_ms,
        ms,
        SAVE_AFTER_HOST_WRITE_MS,
    );
    if let Some(why) = refusal {
        // the note line texts; the item box keeps only state
        note_show(&mut ui.note, |n| match why {
            app::low_battery::SaveRefusal::BatteryLow => n.battery_low(ms),
            app::low_battery::SaveRefusal::HostWriting => n.usb_host_writing(ms),
        });
    } else if a == ui::menu::Act::SelfCal {
        // Self-cal (HDS300 manual 'Automatic Correction', inputs idle): from no correction, step by step.
        // a running autoset ends; inputs idle: the own generator output (test wire loop) off too; the run replaces
        // the last end (no stale end text while running).
        let started = {
            let (app, mut ports) = app_view!(acq, &mut *fpga);
            app.selfcal_begin(&mut ports, ms)
        };
        if started {
            ui.menu.set_selfcal_running();
        } else {
            // the first step did not start -> the stored correction back in RAM (not ZERO)
            selfcal_end(
                ui,
                ui::selfcal_note::SelfCalNote::NoAcquisition,
                &files.saver.saved.selfcal,
                acq,
                fpga,
            );
        }
        ui.redraw.request();
    } else if a == ui::menu::Act::Unsafe {
        if usb.disk.busy() {
            ui.menu.set_note(a, "Busy");
        } else {
            pending.rescue_drive = true;
            pending.reboot_at = Some(time.clock.now_cycles());
        }
    } else if a == ui::menu::Act::Restore {
        restore_act(time, store, acq, ui, usb, files, ms);
    } else if matches!(a, ui::menu::Act::LogStart | ui::menu::Act::LogStop) {
        log_act(acq, ui, files, ms, a);
    } else if a == ui::menu::Act::SaveReference {
        // 8.x-REF waits for the newest finished shadow run (ref_io.poll_save below)
        files.ref_io.request_save(acq.app.settings(), ms, crate::readout::get());
    } else if a == ui::menu::Act::FftExport {
        fft_export(acq, ui, usb, files, ms);
    } else if a == ui::menu::Act::SaveFile {
        file_act(fpga, dma, time, acq, ui, usb, files, power, pending, ms, shot_key, a);
    }
    setting_act(fpga, time, store, acq, ui, usb, files, ms, a);
    list_act(fpga, acq, ui, usb, files, ms, a);
    // Save -> Reference (8.x-REF): once no shadow run is in flight
}

/// System page 2 Restore (confirmed): SYSTEM/TABLE.BIN written again from this scope's calibration (`drive::restore_table`
/// lends the drive, arms the guard again and tells the PC). The note line gives the end; a drive that is not free is
/// the usual "Busy - retry".
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, one menu action
pub(crate) fn restore_act(
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let mut kick = time.kick();
    match crate::drive::restore_table(
        store.flash,
        store.port_a,
        &mut kick,
        &mut usb.disk,
        crate::acquire::calibration(),
    ) {
        Ok(state) => {
            files.calib.table = state;
            table_state_set(acq, state);
            note_show(&mut ui.note, |n| {
                n.table_restored(ms, state == settings::table::State::Equal);
            });
        }
        Err(_) => note_show(&mut ui.note, |n| {
            n.file_result(ms, ui::note::FileResult::Busy, "");
        }),
    }
    ui.redraw.request();
}

/// Save -> File (and the Shot key) of `menu_act_run`: its own frame (the screenshot FrameState /
/// screen view and the CSV request) so that menu_act_run stays under the 1024 B non-main frame
/// limit of the stack-frame budget check.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn file_act(
    fpga: &mut impl fpgamap::Bus,
    dma: &mut dma::Dma,
    time: Time<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &PowerState,
    pending: &mut Pending,
    ms: u32,
    shot_key: bool,
    a: ui::menu::Act,
) {
    // a file save (its request pass draws a full sweep) = in the LOOP? exception set 'save'
    pending.loop_exempt = true;
    let image = shot_key || acq.app.settings().get(ui::menu::Setting::FileKind) == 1;
    if image && crate::readout::get().refusing(fpgamap::readout::Holder::Shot).is_some() {
        // a save already runs: it owns the read-back and the flash write
        ui.menu.set_note(a, "Busy");
        ui.redraw.request();
    } else if image {
        // Screenshot(target flash); the key cleared the previous note
        let state = FrameState {
            view: screen_view!(ui, acq, power, files),
            progress: task_percent(acq.app.selfcal(), files, &usb.disk),
            shadow: &acq.shadow,
        };
        if screenshot_flash(
            &mut ui.sweep,
            ui.frame,
            &mut ui.redraw,
            &mut ui.held_drawn,
            &mut acq.acquire,
            &state,
            fpga,
            dma,
            time.clock,
            &mut files.shot,
        )
        .is_some()
        {
            shot_mark(&mut files.shot_from_key, shot_key);
        } else {
            // the request was refused (a save still removes its failed file, or the read-out refuses the claim)
            ui.menu.set_note(a, "Busy");
            ui.redraw.request();
        }
    } else {
        let ch = acq.app.settings().get(ui::menu::Setting::FileSource) as usize & 1;
        let number = acq.app.settings().get(ui::menu::Setting::FileNumber);
        let probe = acq.app.settings().probe_tag(ch);
        if crate::readout::get().refusing(fpgamap::readout::Holder::Csv)
            == Some(fpgamap::readout::Holder::Screen)
        {
            // SCPI read-out: a CHn? query holds the read-out path (at most the take's Acq::ready_deadline_ms)
            ui.menu.set_note(a, "Busy");
            ui.redraw.request();
        } else if let Some(o) = {
            // the key preempts a shadow run (the loop is on by default; as a host read-out, B4 Failed)
            acq.shadow.abort(&mut *fpga);
            files.csv.request(
                fpga,
                crate::readout::get(),
                &files::csv::Wanted {
                    number,
                    ch,
                    probe,
                    setup: acq.app.acq_setup().as_ref(),
                    meas: acq.app.meas_last()[ch],
                },
                &acq.acquire.engine.record(),
                ms,
            )
        } {
            crate::console_cmd::push_save_line(usb.cdc_tx, &o);
            file_result_note(ui, ms, o.note, o.name);
            ui.redraw.request();
        }
    }
}

/// Measure > FFT page 3 Export (Act::FftExport): FFT.CSV from the shown view's columns and peak table (files::fft_csv); a note at
/// once only when it cannot start. Own frame, cold.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn fft_export(
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let shown = acq.app.acq_setup().as_ref().unwrap_or(acq.app.user());
    let (rate, ch_on) = (shown.acq().rate_milli_sps(), [shown.ch[0].on, shown.ch[1].on]);
    let off = [0, 1].map(|c| {
        ui::fft_label::level_offset_tenths(shown.ch[c].range, acq.app.settings().probe_factor(c))
    });
    let o = files.fft_csv.request(
        acq.shadow.fft_view_cfg(),
        rate,
        ch_on,
        off,
        acq.shadow.fft_traces(),
        ms,
    );
    super::files::export_end(o, ui, usb, ms);
    ui.redraw.request();
}

/// Decode event list acts of `menu_act_run` (Act::List*, Act::DecodeExport): the arrows move the table cursor within the done page's total,
/// the jump puts the selected frame in the screen centre (App::list_jump). Its own frame; no done page = the key is ignored.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
fn list_act(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
    a: ui::menu::Act,
) {
    use fpgamap::decode_table::Move;
    use ui::menu::Act;
    if a == Act::DecodeExport {
        // the file text comes from the job's pages (files::decode_csv); a note at once only when it cannot start
        let options = acq.app.settings().decode();
        let o = files.decode_csv.request(acq.decode, options, acq.app.acq_setup().as_ref(), ms);
        super::files::export_end(o, ui, usb, ms);
        ui.redraw.request();
        return;
    }
    if a == Act::BodeExport {
        let o = files.bode_csv.request(acq.app.bode(), acq.shadow.hold(), ms);
        super::files::export_end(o, ui, usb, ms);
        ui.redraw.request();
        return;
    }
    let step = match a {
        Act::ListUp => Move::Up,
        Act::ListDown => Move::Down,
        Act::ListPageUp => Move::PageUp,
        Act::ListPageDown => Move::PageDown,
        Act::ListJump => Move::Down,
        _ => return,
    };
    let cursor = ui.menu.list_cursor();
    let Some((total, jump)) = acq
        .decode
        .page()
        .map(|p| (p.total, cursor.entry(p.first, p.entries).map(|e| p.offset + e.start)))
    else {
        return;
    };
    if a == Act::ListJump {
        if let Some(sample) = jump {
            let (app, mut ports) = app_view!(acq, &mut *fpga);
            let _ = app.list_jump(&mut ports, sample);
        }
    } else {
        ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(cursor.moved(step, total)));
    }
    ui.redraw.request();
}

/// Save -> Setting / Call / Default / Factory of `menu_act_run`: its own frame (the settings State
/// copies: `now`, the loaded one) so that menu_act_run stays under the 1024 B non-main frame limit
/// of the stack-frame budget check.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
pub(crate) fn setting_act(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
    a: ui::menu::Act,
) {
    if !matches!(
        a,
        ui::menu::Act::SaveSetting
            | ui::menu::Act::CallSetting
            | ui::menu::Act::DefaultSetting
            | ui::menu::Act::FactorySetting
    ) {
        return;
    }
    let mut kick = time.kick();
    let slot_setting = ui::menu::Setting::SaveSlot as usize;
    let slot =
        (acq.app.settings().get(ui::menu::Setting::SaveSlot) as usize).min(settings::SLOTS - 1);
    let now = acq.app.saved_state();
    // S1..S8 live on the drive (Saver::slot_op / load_slot); a refusal shows its note.
    let load = match a {
        ui::menu::Act::SaveSetting => {
            if files.saver.slot_op(settings_io::SlotOp::Put(slot, now), ms) {
                ui.menu.set_note(a, "Saving"); // the note line follows with the saver's result (`setting_put_end`)
                ui.redraw.request();
            } else if files.saver.has_store() {
                ui.menu.set_note(a, "Busy, retry"); // no fixed note text yet
                ui.redraw.request();
            } else {
                note_show(&mut ui.note, |n| {
                    n.file_result(ms, files.saver.no_store(), "");
                });
            }
            None
        }
        ui::menu::Act::CallSetting => {
            match files.saver.load_slot(slot, &mut store.drive(&mut kick, &mut usb.disk)) {
                Ok(Some(st)) => Some(st),
                Ok(None) => {
                    note_show(&mut ui.note, |n| n.setting_empty(ms, slot));
                    None
                }
                Err(settings_io::LoadError::NoDrive) => {
                    note_show(&mut ui.note, |n| {
                        n.file_result(ms, files.saver.no_store(), "");
                    });
                    None
                }
                Err(e) => {
                    // "USB busy", "Read error": no fixed note text yet
                    ui.menu.set_note(a, e.note());
                    ui.redraw.request();
                    None
                }
            }
        }
        ui::menu::Act::DefaultSetting => Some(settings_io::defaults()),
        ui::menu::Act::FactorySetting => {
            files.saver.saved.factory(settings_io::defaults());
            ui.readout.meas_stats.clear(); // Clear all resets the measurement statistics
            if !files.saver.slot_op(settings_io::SlotOp::ClearAll, ms) {
                files.saver.touch(ms); // no drive: the current state only (RAM)
            }
            Some(settings_io::defaults())
        }
        _ => None,
    };
    if let Some(mut st) = load {
        st.menu[slot_setting] = now.menu[slot_setting]; // the Target slot shown stays selected
        if a == ui::menu::Act::CallSetting {
            note_show(&mut ui.note, |n| n.setting_recalled(ms, slot));
        }
        recall_setup(acq, ui, files, &st, fpga);
        ui.redraw.request();
    }
}

/// The mode a log source belongs to (a mode change away from it stops the log: `log_step`) and back (`log_act`).
pub(crate) fn log_mode(source: files::logger::Source) -> Mode {
    if source == files::logger::Source::Dmm { Mode::Dmm } else { Mode::Osc }
}

/// The note of a log start / end: the DMM note line in DMM mode, else the note of the menu item `act`.
pub(crate) fn log_note(ui: &mut UiState, dmm: bool, act: ui::menu::Act, note: &'static str) {
    if dmm {
        ui.dmm_ui.note = note;
    } else {
        ui.menu.set_note(act, note);
    }
}

/// Save > File F4 (Start / Stop), and the Save key in DMM mode (Start while none runs, Stop while one runs): the act
/// does what it says. Stop ends a running log (its end note comes from `pass_files`), Start starts a log into
/// LOG<File no.>.CSV at the Interval; an existing file is kept ("Exists": the log never overwrites). A Start while a log
/// runs and a Stop while none runs (a stale menu item) change nothing and only resync the menu's running flag.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn log_act(acq: &mut AcqState, ui: &mut UiState, files: &mut FileState, ms: u32, a: ui::menu::Act) {
    use app::scpi_tree::Mode;
    use files::logger::{LOG_FILE_NAMES, Source};
    let mode = acq.app.mode();
    let running = files.log.active();
    let note: &'static str = if a == ui::menu::Act::LogStop {
        if running {
            files.log.stop();
            "Stopping"
        } else {
            acq.app.set_log_running(false);
            "No log here"
        }
    } else if running {
        acq.app.set_log_running(true);
        "Logging"
    } else {
        let u = acq.app.settings();
        let src = match mode {
            Mode::Dmm => Some(Source::Dmm),
            Mode::Osc => Some(Source::Scope {
                mask: u.measures_shown(),
                ch: u.measure_source() as u8,
                probe: u.measure_probe(),
            }),
            _ => None,
        };
        let name = LOG_FILE_NAMES[(u.get(ui::menu::Setting::FileNumber) as usize).min(7)];
        match src
            .map(|s| files.log.start(name, u.get(ui::menu::Setting::LogInterval) as usize, s, ms))
        {
            Some(Ok(())) => {
                acq.app.set_log_running(true);
                "Logging"
            }
            Some(Err(e)) => e.word(),
            None => "No log here",
        }
    };
    log_note(ui, mode == Mode::Dmm, a, note);
    ui.redraw.request();
}

pub(crate) fn key_name(key: ui::menu::Key) -> &'static str {
    ui::menu::Key::NAMES[ui::menu::Key::ALL.iter().position(|k| *k == key).unwrap_or(0)]
}
