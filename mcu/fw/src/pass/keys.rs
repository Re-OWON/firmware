//! Key and menu helpers: menu_key, generator keys, FFT view, trigger centre, chords, focus.
use crate::pass::dmm::dmm_service;
use crate::pass::image::about_close;
use crate::pass::menu_effects::{MenuEffects, menu_effects};
use crate::pass::notes::{file_result_note, shot_mark};
use crate::pass::screen::{
    BandHw, FrameState, Glass, ScanPage, screen_view, screenshot_flash, task_percent,
};
use crate::pass::selfcal::{CancelCause, selfcal_cancel, selfcal_end, table_state_set};
use crate::pass::state::{
    AcqState, FileState, Io, Mode, Pass, PowerState, Store, Time, UiState, UsbState, Work,
};
use crate::pass::timers::key_acts;
use crate::{Hw, settings_io};
use app::key_route::{KeyStep, KeyUi};
use console::reply::keys::KeyNote;
use ui::note::{FileResult, Message};

/// A host that wrote within this time may still hold dirty FAT/dir sectors; Save -> File waits it out.
pub(crate) const SAVE_AFTER_HOST_WRITE_MS: u32 = 5_000;
/// A key no scope-mode app step acted on (the DMM / GEN / overlay / About / Mode / Shot routes).
const NOT_DID: app::command::KeyDid = app::command::KeyDid::Nothing;

/// One menu key (console `KEY <name>` or a mapped physical key); any event but `Ignored` redraws,
/// and so does an `Ignored` one the app then acted on (the third value: RUN/STOP, AUTO;
/// `app::command::KeyReply` names it for the console). System > Upgrade (confirmed) arms the FW
/// upgrade like console `ARM` (same battery floor, same flag write): the own bootloader flashes
/// REOWON.UPP from the drive at the next restart (HDS300 manual p21: the menu arms, the user
/// restarts; no reboot here); a press while armed disarms. `battery_force` =
/// `PowerState::battery_force` (the battery is read only when an arm needs it). Returns the event
/// and the Upgrade result for the console.
fn menu_key(
    hw: &mut Hw,
    w: &mut Work<'_>,
    press: app::keyrep::Press,
    battery_force: Option<u32>,
    ms: u32,
) -> (ui::menu::Event, KeyNote, app::command::KeyDid) {
    let Work { acq, ui, usb, .. } = w;
    let Io { fpga, dma, time, battery, .. } = hw.io();
    let mut kick_hw = time.kick();
    let kick: &mut dyn FnMut() = &mut kick_hw;
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, dma, time.clock);
    // app::key_route `App::key` (host-tested): the note line, the Shot / About / Mode / DMM / GEN routes, the menu step
    let step = {
        let mut k = KeyUi {
            menu: &mut ui.menu,
            note: &mut ui.note,
            dmm: &mut ui.dmm_ui,
            act: &mut ui.act,
            redraw: &mut ui.redraw,
            about_open: ui.about.open,
        };
        let (app, mut ports) = acq.app_view_paged(&mut *fpga, &mut page);
        app.key(&mut ports, &mut k, press.key, ms)
    };
    if page.shown {
        ui.redraw.request();
    }
    let (result, overlay_key) = match step {
        KeyStep::Done(event) => return (event, KeyNote::None, NOT_DID),
        KeyStep::AboutClose => {
            about_close(&mut ui.about, &mut ui.redraw);
            return (ui::menu::Event::Redraw, KeyNote::None, NOT_DID);
        }
        KeyStep::Menu { result, overlay } => (result, overlay),
    };
    let event = result.event;
    // About, Upgrade arm (battery floor) and disarm: ui::menu::effects (host-tested call counts)
    let upgrade = menu_effects(
        &mut ui.menu,
        event,
        &mut MenuEffects {
            disk: &mut usb.disk,
            kick,
            fpga,
            battery: battery.forced(battery_force),
            about: &mut ui.about,
            redraw: &mut ui.redraw,
        },
    );
    if upgrade == Some(ui::menu::UpgradeResult::Armed) {
        ui.note.show(ms, Message::UpgradeArmed);
    }
    let note = upgrade.map_or(KeyNote::None, KeyNote::Upgrade);
    if overlay_key {
        // the DMM / GEN screen has no scope controls: no key_after_menu (it would apply the scope setup)
        if result.redraw {
            ui.redraw.request();
        }
        return (event, note, NOT_DID);
    }
    // the rest of a scope-mode key: app::command::App::key_after_menu (host-tested)
    let (app, mut ports) = acq.app_view_paged(&mut *fpga, &mut page);
    let after = app.key_after_menu(
        &mut ports,
        &mut ui.menu,
        &mut ui.cursors,
        &mut ui.note,
        press,
        result,
        ms,
    );
    if after.redraw || page.shown {
        ui.redraw.request();
    }
    (event, note, after.did)
}

/// A recalled setting: its menu choices, and the Setup they give as the user Setup
/// (`App::load_state`, `Command::Recall`); a running acquisition cancels a running Self-cal, the
/// acquisition restarts; a refused start shows its note over the recall's. The caller requests the
/// live screen. Own frame (the Setup copies; stack-frame budget check: pass_menu_act <= 1024 B).
#[inline(never)]
fn recall_setup(
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    st: &settings_io::State,
    io: BandHw<'_, impl fpgamap::Bus>,
    ms: u32,
) {
    let BandHw { fpga, dma, clock } = io;
    let means = acq.acquire.engine.trig_means();
    // Reference > Display = what is shown, not the recalled value
    let user = acq.app.load_state(st, |u| files.ref_io.sync_menu(u), &acq.take_run, means);
    if acq.app.acq_setup().is_some() {
        // before the restart
        selfcal_cancel(fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    }
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, dma, clock);
    let (app, mut ports) = acq.app_view_paged(fpga, &mut page);
    // Err = refused start; its note is held for `show_start_note` below (command_tests.rs
    // recall_starts_with_the_recalled_setup_and_reports_a_refused_start)
    let _ = app.apply(app::command::Command::Recall(user), &mut ports);
    app.show_start_note(&mut ui.note, ms);
}

pub(crate) use app::controls::focus;

/// The console's FFT view (FFT 0|1, FFT view), applied as a menu change (`App::console_fft_view`; a
/// running self-cal ends first, as SHADOW DEPTH); a restart ends a running autoset.
#[inline(never)]
pub(crate) fn fft_view_apply(
    hw: &mut Hw,
    ui: &mut UiState,
    stored: &Option<scope_core::selfcal::Correction>,
    acq: &mut AcqState,
    view: &scope_core::fft::Fft,
) {
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let changed = app.console_fft_view(&mut ports, &mut ui.menu, view);
    let mut shown = page.shown;
    if changed {
        selfcal_cancel(&mut hw.fpga, acq, ui, stored, CancelCause::Restart);
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
        let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
        app.restart_with(&mut ports);
        // the console FFT path ends a running autoset (no second restart: the change already restarted)
        app.autoset_end_remote(&mut ports, true);
        shown |= page.shown;
    }
    if shown {
        ui.redraw.request();
    }
}

/// Main loop, while the Trigger Center wait is pending: `App::centre_tick`.
#[inline(never)]
pub(crate) fn trigger_centre_pending(acq: &mut AcqState, ui: &mut UiState, hw: &mut Hw, ms: u32) {
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    if app.centre_tick(&mut ports, &mut ui.note, ms) {
        ui.redraw.request();
    }
}

/// Cold (mcu/fw/memory.x): runs once per accepted key press, never every pass.
/// One key press, the panel's and the console's alike (a console key = a panel key by construction): `acts` false = the
/// press only woke the backlight (event Ignored, `KeyNote::Wake`); else `menu_key`, the menu's `Do` act
/// queued in `ui.act`, then
/// Reference > Target / Display (8.x-REF). Returns the event, the console note and whether a file read / REF upload
/// ran (the LOOP? exempt flag), and what the app did beyond the menu (`KeyDid`, for the console reply).
#[inline(never)]
pub(crate) fn key_press(
    hw: &mut Hw,
    w: &mut Work<'_>,
    press: app::keyrep::Press,
    acts: bool,
    battery_force: Option<u32>,
    ms: u32,
) -> (ui::menu::Event, KeyNote, bool, app::command::KeyDid) {
    // a press in the pass of a queued menu action (the slot empties later in the pass) only wakes
    let (event, note, did) = if acts && w.ui.act.is_none() {
        menu_key(hw, w, press, battery_force, ms)
    } else {
        (ui::menu::Event::Ignored, KeyNote::Wake, NOT_DID)
    };
    let Work { acq, ui, usb, files, .. } = w;
    if let ui::menu::Event::Do(a) = event {
        ui.act = Some(a);
    }
    let Io { fpga, time, store, .. } = hw.io();
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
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
pub(crate) fn pass_keys(hw: &mut Hw, w: &mut Work<'_>, battery_force: Option<u32>, t: Pass) {
    let Pass { now, ms } = t;
    hw.keys.poll(&hw.gpioc, &hw.gpioe, now, ms);
    let Work { acq, ui, .. } = &mut *w;
    let held = app::keyscan::held(hw.keys.code, &mut ui.console_hold, ms);
    // timers: a press while the backlight is dark only wakes it (it and its repeats do not act).
    let press = ui
        .key_events
        .update(held, ms)
        .filter(|p| key_acts(ui, acq.app.settings(), ms, p.repeat, &mut hw.fpga));
    if dmm_service(hw, ui, &mut acq.app, ms) {
        ui.redraw.request();
    }
    // a key press runs its body (cold flash, mcu/fw/memory.x) per press; per pass only the scan and the DMM link
    if let Some(press) = press {
        keys_press_run(hw, w, press, battery_force, ms);
    }
}

/// One accepted key press (`pass_keys` took it from the key events). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per press and repeat) and check 6 of the architecture gate keeps
/// every main-loop pass_* hot.
#[inline(never)]
fn keys_press_run(
    hw: &mut Hw,
    w: &mut Work<'_>,
    press: app::keyrep::Press,
    battery_force: Option<u32>,
    ms: u32,
) {
    // a key during a Self-cal run only cancels it (consumed).
    let cause = CancelCause::Key { dma: &mut hw.dma, clock: hw.clock };
    if selfcal_cancel(&mut hw.fpga, w.acq, w.ui, &w.files.saver.saved.selfcal, cause) {
        return;
    }
    let exempt = key_press(hw, w, press, true, battery_force, ms).2;
    w.pending.loop_exempt |= exempt;
}

#[inline(never)]
pub(crate) fn pass_menu_act(hw: &mut Hw, w: &mut Work<'_>, power: &PowerState, ms: u32) {
    let Work { acq, ui, usb, files, .. } = &mut *w;
    let writes = usb.disk.blocks_written().wrapping_add(usb.disk.blocks_skipped());
    if writes != usb.host_writes {
        usb.host_writes = writes;
        usb.host_write_ms = Some(ms);
    }
    // the decode event list's page: the table cursor's (a different page of a done list re-decodes the held record
    // on the next run read; refused while no list key or a read runs: asked again next pass)
    if files.exports.decode_csv.idle() {
        let _ = acq.decode.set_page(ui.menu.list_cursor().page());
    }
    // a menu action runs its body (cold flash, mcu/fw/memory.x) once; per pass only this take
    if let Some(a) = ui.act.take() {
        menu_act_run(hw, w, power, ms, a);
    }
}

/// One menu action (`pass_menu_act` took it from `ui.act`). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per action) and check 6 of the architecture gate keeps every
/// main-loop pass_* hot.
#[inline(never)]
fn menu_act_run(hw: &mut Hw, w: &mut Work<'_>, power: &PowerState, ms: u32, a: ui::menu::Act) {
    let Work { acq, ui, usb, files, pending } = &mut *w;
    // Save -> Setting (Save = current into the Target slot, Call = recall it), Default / Factory setting
    // (manual 'Save Settings', 'System'); then the debounced write of whatever changed.
    // The Shot key = Save -> File -> Save with Type Image, whatever File Type is set: the same
    // guards, notes and image branch below.
    let shot_key = a == ui::menu::Act::SaveImage;
    let a = if shot_key { ui::menu::Act::SaveFile } else { a };
    // a power-off during a FAT/root erase+program loses the volume -> no act that writes the drive below the flash
    // floor (app::low_battery::flash_floor, BAT FORCE applied). Unlike arm / S1E an unreadable ADC does not block a save.
    let refusal = app::save_guard::save_refusal(
        a.writes_drive(),
        || hw.battery_source(power.battery_force).mv(),
        usb.host_write_ms,
        ms,
        SAVE_AFTER_HOST_WRITE_MS,
    );
    if let Some(why) = refusal {
        // the note line texts; the item box keeps only state
        let message = match why {
            app::save_guard::SaveRefusal::BatteryLow => Message::BatteryLow,
            app::save_guard::SaveRefusal::HostWriting => Message::UsbHostWriting,
        };
        ui.note.show(ms, message);
    } else if a == ui::menu::Act::SelfCal {
        // Self-cal (HDS300 manual 'Automatic Correction', inputs idle): from no correction, step by step.
        // a running autoset ends; inputs idle: the own generator output (test wire loop) off too; the run replaces
        // the last end (no stale end text while running).
        let started = {
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
            let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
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
                hw,
            );
        }
        ui.redraw.request();
    } else if a == ui::menu::Act::Unsafe {
        if usb.disk.busy() {
            ui.menu.set_note(a, "Busy");
        } else {
            pending.rescue_drive = true;
            pending.reboot_at = Some(hw.clock.now_cycles());
        }
    } else if a == ui::menu::Act::Restore {
        let Io { time, store, .. } = hw.io();
        restore_act(time, store, acq, ui, usb, files, ms);
    } else if matches!(a, ui::menu::Act::LogStart | ui::menu::Act::LogStop) {
        log_act(acq, ui, files, ms, a);
    } else if a == ui::menu::Act::SaveReference {
        // the trace on the screen is saved by the next files pass (RefIo::poll_save)
        if !files.ref_io.request_save(acq.app.settings(), ms, acq.acquire.readout()) {
            ui.menu.set_note(a, "Busy");
        }
    } else if a == ui::menu::Act::FftExport {
        fft_export(acq, ui, usb, files, ms);
    } else if a == ui::menu::Act::SaveFile {
        file_act(hw, w, power, ms, shot_key, a);
    }
    setting_act(hw, w, ms, a);
    list_act(hw, w, ms, a);
}

/// System page 2 Restore (confirmed): SYSTEM/TABLE.BIN written again from this scope's calibration (`drive::restore_table`
/// lends the drive, arms the guard again and tells the PC). The note line gives the end; a drive that is not free is
/// the usual "Busy - retry".
#[inline(never)]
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
        crate::acquire::generator::calibration(),
    ) {
        Ok(state) => {
            files.calib.table = state;
            table_state_set(acq, state);
            ui.note.show(ms, Message::TableRestored(state == settings::table::State::Equal));
        }
        Err(_) => _ = ui.note.show(ms, Message::File(FileResult::Busy, "")),
    }
    ui.redraw.request();
}

/// Save -> File (and the Shot key) of `menu_act_run`: its own frame (the screenshot FrameState /
/// screen view and the CSV request) so that menu_act_run stays under the 1024 B non-main frame
/// limit of the stack-frame budget check.
#[inline(never)]
fn file_act(
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    ms: u32,
    shot_key: bool,
    a: ui::menu::Act,
) {
    let Work { acq, ui, usb, files, pending } = w;
    // a file save (its request pass draws a full sweep) = in the LOOP? exception set 'save'
    pending.loop_exempt = true;
    let image = shot_key || acq.app.settings().file_kind() == ui::menu::FileKind::Image;
    if image && acq.acquire.readout().refusing(scope_core::readout::Holder::Shot).is_some() {
        // a save already runs: it owns the read-back and the flash write
        ui.menu.set_note(a, "Busy");
        ui.redraw.request();
    } else if image {
        // Screenshot(target flash); the key cleared the previous note
        let state = FrameState {
            view: screen_view!(ui, acq, power, files),
            progress: task_percent(acq.app.selfcal(), files, &usb.disk, acq.acquire.readout()),
            take_run: &acq.take_run,
        };
        let mut glass = Glass {
            sweep: &mut ui.sweep,
            frame: ui.frame,
            redraw: &mut ui.redraw,
            held_drawn: &mut ui.held_drawn,
            fpga: &mut hw.fpga,
            dma: &mut hw.dma,
            clock: hw.clock,
            ac: &mut acq.acquire,
        };
        if screenshot_flash(&mut glass, &state, &mut files.exports.shot).is_some() {
            shot_mark(&mut files.shot_from_key, shot_key);
        } else {
            // the request was refused (a save still removes its failed file, or the read-out refuses the claim)
            ui.menu.set_note(a, "Busy");
            ui.redraw.request();
        }
    } else {
        let ch = acq.app.settings().get(ui::menu::Setting::FileSource) as usize & 1;
        let number = acq.app.settings().get(ui::menu::Setting::FileNumber);
        let probe = acq.app.settings().probe(ch);
        if acq.acquire.readout().refusing(scope_core::readout::Holder::Csv)
            == Some(scope_core::readout::Holder::Screen)
        {
            // SCPI read-out: a CHn? query holds the read-out path (at most the take's Acq::ready_deadline_ms)
            ui.menu.set_note(a, "Busy");
            ui.redraw.request();
        } else if let Some(o) = {
            // the key preempts a take run (the loop is on by default; as a host read-out, B4
            // Failed)
            acq.take_run.abort(&mut hw.fpga);
            files.exports.csv.request(
                &mut hw.fpga,
                acq.acquire.readout(),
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
fn fft_export(
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let shown = acq.app.acq_setup().as_ref().unwrap_or(acq.app.user());
    let (rate, ch_on) = (shown.acq().derive().rate_milli_sps(), [shown.ch[0].on, shown.ch[1].on]);
    use scope_core::user::ProbeUnit;
    let scale = [0, 1].map(|c| {
        let probe = acq.app.settings().probe(c);
        files::fft_csv::Scale {
            off_tenths: ui::fft_label::level_offset_tenths(shown.ch[c].range, probe),
            unit: if probe.unit() == ProbeUnit::A { "dBA" } else { "dBV" },
        }
    });
    let o = files.exports.fft_csv.request(
        acq.take_run.fft_view_cfg(),
        rate,
        ch_on,
        scale,
        acq.take_run.fft_traces(),
        ms,
    );
    super::files::export_end(o, ui, usb.cdc_tx, ms);
    ui.redraw.request();
}

/// Decode event list acts of `menu_act_run` (Act::List*, Act::DecodeExport): the arrows move the table cursor within the done page's total,
/// the jump puts the selected frame in the screen centre (App::list_jump). Its own frame; no done page = the key is ignored.
#[inline(never)]
pub(crate) fn list_act(hw: &mut Hw, w: &mut Work<'_>, ms: u32, a: ui::menu::Act) {
    use scope_core::decode::table::Move;
    use ui::menu::Act;
    let Work { acq, ui, usb, files, .. } = w;
    if a == Act::DecodeExport {
        // the file text comes from the job's pages (files::decode_csv); a note at once only when it cannot start
        let options = acq.app.settings().decode();
        let split = acq.acquire.engine.record().split;
        let shown = acq.app.acq_setup().as_ref().map(|s| (s, split));
        let o = files.exports.decode_csv.request(acq.decode, options, shown, ms);
        super::files::export_end(o, ui, usb.cdc_tx, ms);
        ui.redraw.request();
        return;
    }
    if a == Act::BodeExport {
        let o = files.exports.bode_csv.request(acq.app.bode(), acq.take_run.hold(), ms);
        super::files::export_end(o, ui, usb.cdc_tx, ms);
        ui.redraw.request();
        return;
    }
    // None = the jump key; every other act is not a list act (the dispatcher passes all acts)
    let step = match a {
        Act::ListUp => Some(Move::Up),
        Act::ListDown => Some(Move::Down),
        Act::ListPageUp => Some(Move::PageUp),
        Act::ListPageDown => Some(Move::PageDown),
        Act::ListJump => None,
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
    match (step, jump) {
        (Some(step), _) => {
            ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(cursor.moved(step, total)));
        }
        (None, Some(sample)) => {
            // a running record restarts: the page of a capture phase scan first
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
            let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
            let _ = app.list_jump(&mut ports, sample); // the redraw below shows the live screen
        }
        (None, None) => {}
    }
    ui.redraw.request();
}

/// Save -> Setting / Call / Default / Factory of `menu_act_run`: its own frame (the settings State
/// copies: `now`, the loaded one) so that menu_act_run stays under the 1024 B non-main frame limit
/// of the stack-frame budget check.
#[inline(never)]
pub(crate) fn setting_act(hw: &mut Hw, w: &mut Work<'_>, ms: u32, a: ui::menu::Act) {
    if !matches!(
        a,
        ui::menu::Act::SaveSetting
            | ui::menu::Act::CallSetting
            | ui::menu::Act::DefaultSetting
            | ui::menu::Act::FactorySetting
    ) {
        return;
    }
    let Work { acq, ui, usb, files, .. } = w;
    let Io { fpga, dma, time, store, .. } = hw.io();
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
                ui.note.show(ms, Message::File(files.saver.no_store(), ""));
            }
            None
        }
        ui::menu::Act::CallSetting => {
            match files.saver.load_slot(slot, &mut store.drive(&mut kick, &mut usb.disk)) {
                Ok(Some(st)) => Some(st),
                Ok(None) => {
                    ui.note.show(ms, Message::SettingEmpty(slot));
                    None
                }
                Err(settings_io::LoadError::NoDrive) => {
                    ui.note.show(ms, Message::File(files.saver.no_store(), ""));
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
            // the hardware's values (Self-cal, trims, phase) stay; `ClearAll` drops S1..S8
            files.saver.saved.current = settings_io::defaults();
            ui.readout.clear_stats();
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
            ui.note.show(ms, Message::SettingRecalled(slot));
        }
        let io = BandHw { fpga, dma, clock: time.clock };
        recall_setup(acq, ui, files, &st, io, ms);
        ui.redraw.request();
    }
}

/// The mode a log source belongs to (a mode change away from it stops the log: `log_step`) and back (`log_act`).
pub(crate) fn log_mode(source: files::logger::LogSource) -> Mode {
    if source == files::logger::LogSource::Dmm { Mode::Dmm } else { Mode::Osc }
}

/// The note of a log start / end: the DMM note line in DMM mode, else the note of the menu item `act`.
pub(crate) fn log_note(ui: &mut UiState, dmm: bool, act: ui::menu::Act, note: dmm::Note) {
    if dmm {
        ui.dmm_ui.set_note(note);
    } else {
        ui.menu.set_note(act, ui::dmm_screen::note_text(Some(note)));
    }
}

/// Save > File F4 (Start / Stop), and the Save key in DMM mode (Start while none runs, Stop while one runs): the act
/// does what it says. Stop ends a running log (its end note comes from `pass_files`), Start starts a log into
/// LOG<File no.>.CSV at the Interval; an existing file is kept ("Exists": the log never overwrites). A Start while a log
/// runs and a Stop while none runs (a stale menu item) change nothing and only resync the menu's running flag.
#[inline(never)]
fn log_act(acq: &mut AcqState, ui: &mut UiState, files: &mut FileState, ms: u32, a: ui::menu::Act) {
    use app::scpi_tree::Mode;
    use files::logger::{LOG_FILE_NAMES, LogSource};
    let mode = acq.app.mode();
    let running = files.log.active();
    let note = if a == ui::menu::Act::LogStop {
        if running {
            files.log.stop();
            dmm::Note::Stopping
        } else {
            acq.app.set_log_running(false);
            dmm::Note::NoLogHere
        }
    } else if running {
        acq.app.set_log_running(true);
        dmm::Note::Logging
    } else {
        let u = acq.app.settings();
        let src = match mode {
            Mode::Dmm => Some(LogSource::Dmm),
            Mode::Osc => Some(LogSource::Scope {
                mask: u.measures_shown(),
                ch: u.measure_source(),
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
                dmm::Note::Logging
            }
            Some(Err(e)) => dmm::Note::File(e),
            None => dmm::Note::NoLogHere,
        }
    };
    log_note(ui, mode == Mode::Dmm, a, note);
    ui.redraw.request();
}

#[cfg(test)]
mod tests {
    use super::key_press;
    use crate::console_cmd::host_harness::{Harness, drive_with};

    /// FWA-85: a press in the pass of a queued menu action (a console KEY in the pass of a panel
    /// key) is not taken: it must not replace the action in the slot, nor move the menu.
    #[test]
    fn a_press_does_not_replace_a_queued_menu_action() {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (hw, mut w, ..) = h.s.split();
        w.ui.act = Some(ui::menu::Act::SelfCal);
        let press = app::keyrep::Press { key: ui::menu::Key::Save, repeat: 0 };
        let (event, _, _, _) = key_press(hw, &mut w, press, true, None, ms);
        assert_eq!(event, ui::menu::Event::Ignored);
        assert_eq!(w.ui.act, Some(ui::menu::Act::SelfCal));
    }
}
