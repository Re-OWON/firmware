//! Key and menu helpers: menu_key, generator keys, FFT view, trigger centre, chords, focus.
use crate::pass::dmm::pass_dmm;
use crate::pass::image::{about_close, about_open};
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
use app::scpi_tree::{Need, Suspended};
use console::reply::keys::KeyNote;
use scope_core::decode::table::Query;
use ui::note::{FileResult, Message};

pub(crate) mod cold;
pub(crate) use cold::trigger_centre_pending;
use cold::{keys_press_run, menu_act_run};

/// A host that wrote within this time may still hold dirty FAT/dir sectors; Save -> File waits it
/// out.
pub(crate) const SAVE_AFTER_HOST_WRITE_MS: u32 = 5_000;
/// A key no scope-mode app step acted on (the DMM / GEN / overlay / About / Mode / Shot routes).
const NOT_DID: app::command::KeyDid = app::command::KeyDid::Nothing;

/// One menu key (console `KEY <name>` or a mapped physical key); any event but `Ignored` redraws,
/// and so does an `Ignored` one the app then acted on (the third value: RUN/STOP, AUTO;
/// `app::command::KeyReply` names it for the console).
fn menu_key(
    hw: &mut Hw,
    w: &mut Work<'_>,
    press: app::keyrep::Press,
    ms: u32,
) -> (ui::menu::Event, app::command::KeyDid) {
    let Work { acq, ui, .. } = w;
    let Io { fpga, dma, time, .. } = hw.io();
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
        KeyStep::Done(event) => return (event, NOT_DID),
        KeyStep::AboutClose => {
            about_close(&mut ui.about, &mut ui.redraw);
            return (ui::menu::Event::Redraw, NOT_DID);
        }
        KeyStep::Menu { result, overlay } => (result, overlay),
    };
    let event = result.event;
    if event == ui::menu::Event::Do(ui::menu::Act::About) {
        about_open(fpga, &mut ui.about, &mut ui.redraw);
    }
    if overlay_key {
        // the DMM / GEN screen has no scope controls: no key_after_menu (it would apply the scope
        // setup)
        if result.redraw {
            ui.redraw.request();
        }
        return (event, NOT_DID);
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
    (event, after.did)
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

/// The console's FFT view, applied as a menu change (`App::apply_fft_view`; a running self-cal ends
/// first, as before the ops of a SCPI message); a restart ends a running autoset.
pub(crate) fn fft_view_apply(
    hw: &mut Hw,
    ui: &mut UiState,
    stored: &Option<scope_core::selfcal::Correction>,
    acq: &mut AcqState,
    view: &scope_core::fft::Fft,
) {
    let cause = CancelCause::Key { dma: &mut hw.dma, clock: hw.clock };
    selfcal_cancel(&mut hw.fpga, acq, ui, stored, cause);
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    if app.apply_fft_view(&mut ports, &mut ui.menu, view) {
        // no second restart: the change already restarted
        app.autoset_end_remote(&mut ports, true);
    }
    if page.shown {
        ui.redraw.request();
    }
}

#[inline(never)]
pub(crate) fn pass_keys(hw: &mut Hw, w: &mut Work<'_>, t: Pass) {
    let Pass { now, ms } = t;
    hw.keys.poll(&hw.gpioc, &hw.gpioe, now, ms);
    let Work { acq, ui, .. } = &mut *w;
    let held = app::keyscan::held(hw.keys.code, &mut ui.console_hold, ms);
    // timers: a press while the backlight is dark only wakes it (it and its repeats do not act).
    let press = ui
        .key_events
        .update(held, ms)
        .filter(|p| key_acts(ui, acq.app.settings(), ms, p.repeat, &mut hw.fpga));
    if pass_dmm(hw, ui, &mut acq.app, ms) {
        ui.redraw.request();
    }
    // a key press runs its body (cold flash, mcu/fw/memory.x) per press; per pass only the scan and
    // the DMM link
    if let Some(press) = press {
        keys_press_run(hw, w, press, ms);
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
        // the first entry of another list (record, protocol or options); a `:DECode:DATA?` page
        // past the end brings the cursor to the last entry, once no query waits for that page
        let query = match usb.instrument.suspended {
            _ if !usb.scpi.busy() => Query::None,
            Suspended::Waiting { need: Need::Page { .. }, .. } => Query::Page,
            _ => Query::Other,
        };
        let cursor = ui.menu.list_cursor();
        let gen = acq.acquire.engine.record().record_gen();
        let kept = cursor.in_list(acq.decode, gen, &mut ui.list_set_in, query);
        if kept != cursor {
            ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(kept));
            ui.redraw.request();
        }
        let _ = acq.decode.set_page(kept.page());
    }
    // a menu action runs its body (cold flash, mcu/fw/memory.x) once; per pass only this take
    // (a file save reads the record that RUN/STOP holds: it waits for the stop)
    let reads_record =
        |a: &ui::menu::Act| matches!(a, ui::menu::Act::SaveFile | ui::menu::Act::SaveImage);
    if let Some(a) = ui.act.take_if(|a| !(reads_record(a) && acq.stop_waits())) {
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
    let live = acq.app.acq_setup().as_ref().unwrap_or(acq.app.user());
    let (view, shown) = acq.take_run.drawn_view(live);
    let (rate, ch_on) = (shown.acq().derive().rate_milli_sps(), [shown.ch[0].on, shown.ch[1].on]);
    use scope_core::user::ProbeUnit;
    let scale = scope_core::channel::ChannelId::each(|c| {
        let probe = acq.app.settings().probe(c);
        files::fft_csv::Scale {
            off_tenths: scope_core::fft::level_offset_tenths(
                shown.ch[c.index()].range,
                probe.factor(),
            ),
            unit: if probe.unit() == ProbeUnit::A { "dBA" } else { "dBV" },
        }
    });
    let shown = files::fft_csv::Shown {
        view: acq.take_run.has_spectrum().then_some(view),
        rate_milli_sps: rate,
        ch_on,
        scale,
        too_large: acq.take_run.fft_too_large().is_some(),
    };
    let traces = acq.take_run.fft_traces();
    if let Some(o) = files.exports.fft_csv.request(&shown, traces, ms) {
        super::files::export_end(&o, ui, usb.cdc_tx, ms);
    }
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

/// The source of a decode log that starts now: it holds the frames from here on. Refused with the
/// reason where none would come: the decode has nothing to read, the record is stopped, or the
/// picture rolls (a roll record shares samples with the one before).
fn decode_log(acq: &AcqState) -> Result<files::logger::LogSource, dmm::Note> {
    use scope_core::decode::job::Idle;
    match acq.decode.idle() {
        Some(Idle::Off) => return Err(dmm::Note::DecodeOff),
        Some(_) => return Err(dmm::Note::NoDecode),
        None => {}
    }
    if acq.acquire.engine.record().stopped {
        return Err(dmm::Note::Stopped);
    }
    if acq.app.acq_setup().is_some_and(|s| s.roll()) {
        return Err(dmm::Note::Rolls);
    }
    Ok(files::logger::LogSource::Decode)
}

/// Save > File F4 (Start / Stop), and the Save key in DMM mode (Start while none runs, Stop while
/// one runs): the act does what it says. Stop ends a running log (its end note comes from
/// `pass_files`), Start starts a log into LOG<File no.>.CSV at the Interval; an existing file is
/// kept ("Exists": the log never overwrites). A Start while a log runs and a Stop while none runs
/// (a stale menu item) change nothing and only resync the menu's running flag. A Start while the
/// old log is still stopping starts none, says "Stopping" and leaves the flag as it is. A log whose
/// end was told and whose file cut still waits (`State::Cutting`) is not active: the writer refuses
/// the Start (Busy). A decode log that could get no row starts not (`decode_log`).
#[inline(never)]
fn log_act(acq: &mut AcqState, ui: &mut UiState, files: &mut FileState, ms: u32, a: ui::menu::Act) {
    use app::scpi_tree::Mode;
    use files::logger::LogSource;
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
            Mode::Dmm => Ok(LogSource::Dmm),
            Mode::Osc if u.file_kind() == ui::menu::FileKind::DecodeLog => decode_log(acq),
            Mode::Osc => Ok(LogSource::Scope {
                mask: u.measures_shown(),
                ch: u.measure_source(),
                unit: u.level_unit(),
            }),
            _ => Err(dmm::Note::NoLogHere),
        };
        let name = files::FileName::Log(u.get(ui::menu::Setting::FileNumber));
        let interval = u.get(ui::menu::Setting::LogInterval) as usize;
        let started = src.and_then(|src| {
            files.log.start(name.text(&mut [0; 12]), interval, src, ms).map_err(dmm::Note::File)
        });
        match started {
            Ok(()) => {
                if matches!(files.log.source(), LogSource::Decode) {
                    acq.decode.log_starts();
                }
                acq.app.set_log_running(true);
                dmm::Note::Logging
            }
            Err(note) => note,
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

    /// A log that finds no room says so on the note line, where the text fits, and Start's item box
    /// is empty again. The short word of an end stays in the box.
    #[test]
    fn a_log_on_a_full_drive_is_told_on_the_note_line() {
        use files::logger::LogSource;
        use ui::menu::Act;
        let mut full = drive_with(&[]);
        full[0x40006..0x41000].fill(0xFF); // the FAT behind SYSTEM and TABLE.BIN: all in use
        for decode in [false, true] {
            let mut h = Harness::boot(full.clone());
            let ms = h.ms;
            let (_, w, ..) = h.s.split();
            super::log_act(w.acq, w.ui, w.files, ms, Act::LogStart);
            assert_eq!(w.ui.menu.note(Act::LogStart), Some("Logging"));
            if decode {
                w.files.log = files::logger::Logger::new();
                w.files.log.start("LOG1.CSV", 0, LogSource::Decode, ms).unwrap();
            }
            h.passes(4);
            assert!(h.s.files.log.idle() && !h.s.acq.app.settings().log_running());
            assert_eq!(h.s.ui.note.text(), Some("Drive full - not saved"), "decode {decode}");
            assert_eq!(h.s.ui.menu.note(Act::LogStart), None, "decode {decode}");
        }
        let mut h = Harness::boot(drive_with(&[("LOG1.CSV", b"rows")]));
        let ms = h.ms;
        h.s.files.log.start("LOG1.CSV", 0, LogSource::Decode, ms).unwrap();
        h.passes(4);
        assert_eq!(h.s.ui.menu.note(Act::LogStart), Some("Exists"));
    }

    /// A press in the pass of a queued menu action (a console KEY in the pass of a panel key) is
    /// not taken: it must not replace the action in the slot, nor move the menu.
    #[test]
    fn a_press_does_not_replace_a_queued_menu_action() {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (hw, mut w, ..) = h.s.split();
        w.ui.act = Some(ui::menu::Act::SelfCal);
        let press = app::keyrep::Press { key: ui::menu::Key::Save, repeat: 0 };
        let (event, _, _, _) = key_press(hw, &mut w, press, true, ms);
        assert_eq!(event, ui::menu::Event::Ignored);
        assert_eq!(w.ui.act, Some(ui::menu::Act::SelfCal));
    }
}
