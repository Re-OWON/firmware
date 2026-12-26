//! Key and menu helpers: menu_key, generator keys, FFT view, trigger centre, chords, focus.
use crate::pass::dmm::dmm_service;
use crate::pass::image::about_close;
use crate::pass::menu_effects::{MenuEffects, menu_effects};
use crate::pass::notes::{file_result_note, shot_mark};
use crate::pass::screen::{
    BandHw, FrameState, Glass, ScanPage, ShotRefused, screen_view, screenshot_flash, task_percent,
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

pub(crate) mod cold;
use cold::{keys_press_run, menu_act_run};

mod hot;
pub(crate) use hot::trigger_centre_pending;

/// A host that wrote within this time may still hold dirty FAT/dir sectors; Save -> File waits it
/// out.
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
    // app::key_route `App::key` (host-tested): the note line, the Shot / About / Mode / DMM / GEN
    // routes, the menu step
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
        // the DMM / GEN screen has no scope controls: no key_after_menu (it would apply the scope
        // setup)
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
        // the console FFT path ends a running autoset (no second restart: the change already
        // restarted)
        app.autoset_end_remote(&mut ports, true);
        shown |= page.shown;
    }
    if shown {
        ui.redraw.request();
    }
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
    // a key press runs its body (cold flash, mcu/fw/memory.x) per press; per pass only the scan and
    // the DMM link
    if let Some(press) = press {
        keys_press_run(hw, w, press, battery_force, ms);
    }
}

#[inline(never)]
pub(crate) fn pass_menu_act(hw: &mut Hw, w: &mut Work<'_>, power: &PowerState, ms: u32) {
    let Work { acq, ui, usb, files, .. } = &mut *w;
    let writes = usb.disk.blocks_written().wrapping_add(usb.disk.blocks_skipped());
    if writes != usb.host_writes {
        usb.host_writes = writes;
        usb.host_write_ms = Some(ms);
    }
    // the decode event list's page: the table cursor's (a different page of a done list re-decodes
    // the held record on the next run read; refused while no list key or a read runs: asked again
    // next pass)
    if files.exports.decode_csv.idle() {
        // a finished list smaller than the cursor's number (another record, protocol or baud, or a
        // `:DECode:DATA?` page past the end) brings the cursor to its last entry; not while a SCPI
        // query waits for the page it asked
        let cursor = ui.menu.list_cursor();
        let kept = acq
            .decode
            .page()
            .filter(|_| !usb.scpi.busy())
            .map_or(cursor, |p| cursor.within(p.total));
        if kept != cursor {
            ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(kept));
            ui.redraw.request();
        }
        let _ = acq.decode.set_page(kept.page());
    }
    // a menu action runs its body (cold flash, mcu/fw/memory.x) once; per pass only this take
    if let Some(a) = ui.act.take() {
        menu_act_run(hw, w, power, ms, a);
    }
}

/// Measure > FFT page 3 Export (Act::FftExport): FFT.CSV from the shown view's columns and peak
/// table (files::fft_csv); a note at once only when it cannot start. Own frame, cold.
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
    let scale = scope_core::channel::ChannelId::each(|c| {
        let probe = acq.app.settings().probe(c);
        files::fft_csv::Scale {
            off_tenths: ui::fft_label::level_offset_tenths(shown.ch[c.index()].range, probe),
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

/// The mode a log source belongs to (a mode change away from it stops the log: `log_step`) and back
/// (`log_act`).
pub(crate) fn log_mode(source: files::logger::LogSource) -> Mode {
    if source == files::logger::LogSource::Dmm { Mode::Dmm } else { Mode::Osc }
}

/// The note of a log start / end: the DMM note line in DMM mode, else the note of the menu item
/// `act`.
pub(crate) fn log_note(ui: &mut UiState, dmm: bool, act: ui::menu::Act, note: dmm::Note) {
    if dmm {
        ui.dmm_ui.set_note(note);
    } else {
        ui.menu.set_note(act, ui::dmm_screen::note_text(Some(note)));
    }
}

/// Save > File F4 (Start / Stop), and the Save key in DMM mode (Start while none runs, Stop while
/// one runs): the act does what it says. Stop ends a running log (its end note comes from
/// `pass_files`), Start starts a log into LOG<File no.>.CSV at the Interval; an existing file is
/// kept ("Exists": the log never overwrites). A Start while a log runs and a Stop while none runs
/// (a stale menu item) change nothing and only resync the menu's running flag. A Start while the
/// old log is still stopping starts none, says "Stopping" and leaves the flag as it is. A log whose
/// end was told and whose file cut still waits (`State::Cutting`) is not active: the writer refuses
/// the Start (Busy).
#[inline(never)]
fn log_act(acq: &mut AcqState, ui: &mut UiState, files: &mut FileState, ms: u32, a: ui::menu::Act) {
    use app::scpi_tree::Mode;
    use files::logger::{LOG_FILE_NAMES, LogSource};
    let mode = acq.app.mode();
    let (active, running) = (files.log.active(), files.log.logging());
    let note = if a == ui::menu::Act::LogStop {
        if active {
            files.log.stop();
            dmm::Note::Stopping
        } else {
            acq.app.set_log_running(false);
            dmm::Note::NoLogHere
        }
    } else if running {
        acq.app.set_log_running(true);
        dmm::Note::Logging
    } else if active {
        dmm::Note::Stopping
    } else {
        let u = acq.app.settings();
        let src = match mode {
            Mode::Dmm => Some(LogSource::Dmm),
            Mode::Osc => Some(LogSource::Scope {
                mask: u.measures_shown(),
                ch: u.measure_source(),
                unit: u.level_unit(),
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
    use super::cold::key_press;
    use crate::console_cmd::host_harness::{Harness, drive_with};

    /// A Stop, or a mode change, before the log's file is made (the PC's transfer holds the drive
    /// for some passes).
    #[test]
    fn a_log_stopped_before_its_file_exists_is_told_and_the_menu_offers_start() {
        use app::scpi_tree::Mode;
        use ui::menu::Act;
        for by_key in [true, false] {
            let mut h = Harness::boot(drive_with(&[]));
            let ms = h.ms;
            let (hw, w, ..) = h.s.split();
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
            assert!(w.acq.app.settings().log_running() && w.files.log.active());
            if by_key {
                super::log_act(w.acq, w.ui, w.files, ms, Act::LogStop);
            } else {
                let (app, mut ports) = w.acq.app_view(&mut hw.fpga);
                app.mode_key(&mut ports);
                assert_eq!(app.mode(), Mode::Dmm);
            }
            h.passes(2);
            assert!(!h.s.acq.app.settings().log_running(), "by key {by_key}");
            assert!(h.s.files.log.idle());
            assert_eq!(h.s.ui.menu.note(Act::LogStart), Some("Log stopped"), "by key {by_key}");
        }
    }

    /// A power-off that does not switch the unit off (USB supply) ended the log in `flush_now`: its
    /// end is told like the end of a normal stop (note, menu flag): the menu offers Start again.
    #[test]
    fn a_log_ended_by_a_power_off_is_told_and_the_menu_offers_start() {
        use ui::menu::Act;
        let end_note = |power_off: bool| {
            let mut h = Harness::boot(drive_with(&[]));
            let ms = h.ms;
            let (_, w, ..) = h.s.split();
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
            h.passes(40);
            assert!(h.s.acq.app.settings().log_running() && h.s.files.log.active());
            if power_off {
                h.s.power.auto_off_due = true;
            } else {
                let (_, w, ..) = h.s.split();
                super::log_act(w.acq, w.ui, w.files, ms, Act::LogStop);
            }
            h.passes(2);
            assert!(h.s.files.log.idle(), "power off {power_off}");
            assert!(!h.s.acq.app.settings().log_running(), "menu flag, power off {power_off}");
            h.s.ui.menu.note(Act::LogStart).map(str::to_owned)
        };
        let by_stop = end_note(false);
        assert!(by_stop.is_some());
        assert_eq!(end_note(true), by_stop, "the same end note as a Stop gives");
    }

    /// A Start while the old log is still stopping starts no log and does not tell one runs: its
    /// end would clear the flag again and the rows would not be recorded.
    #[test]
    fn a_start_while_the_old_log_stops_starts_none_and_says_stopping() {
        use ui::menu::Act;
        for created in [false, true] {
            let mut h = Harness::boot(drive_with(&[]));
            let ms = h.ms;
            let (_, w, ..) = h.s.split();
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
            if created {
                h.passes(40);
            }
            let (_, w, ..) = h.s.split();
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStop);
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
            assert_eq!(w.ui.menu.note(Act::LogStart), Some("Stopping"), "created {created}");
            assert!(!w.files.log.logging(), "created {created}");
            h.passes(4);
            assert!(
                h.s.files.log.idle() && !h.s.acq.app.settings().log_running(),
                "created {created}"
            );
        }
    }

    /// A Start in a running log changes nothing and keeps the flag set.
    #[test]
    fn a_start_in_a_running_log_says_logging() {
        use ui::menu::Act;
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (_, w, ..) = h.s.split();
        super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
        super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
        assert_eq!(w.ui.menu.note(Act::LogStart), Some("Logging"));
        assert!(w.acq.app.settings().log_running() && w.files.log.logging());
    }

    /// A press in the pass of a queued menu action (a console KEY in the pass of a panel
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
