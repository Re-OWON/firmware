//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The cold body of `pass_files` (the placement rule: mcu/fw/memory.x header). The settings note
/// and the two per-pass tails are in the hot part.
#[inline(never)]
pub(super) fn files_body(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    if w.files.power_off_ms.is_some_and(|at| ms.wrapping_sub(at) < POWER_OFF_MS) {
        return; // the power goes: a file opened now would stay unfinished
    }
    arb_requests(hw, w, ms);
    let Io { fpga, mut time, store, .. } = hw.io();
    let Work { acq, ui, usb, files, pending } = &mut *w;
    let mut kick = time.kick();
    // passes of a running screenshot / CSV file save = in the LOOP? exception set 'save' (the
    // settings saver is counted by its write/error counters below); read before the Drive holds the
    // disk
    let exempt =
        crate::task::list(acq.app.selfcal(), files, &usb.disk, acq.acquire.readout()).exempt();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    if files.ref_io.save_waiting() {
        let acq_setup = *acq.app.acq_setup();
        if let Some(end) = files.ref_io.poll_save(
            &acq.take_run,
            acq_setup.as_ref(),
            acq.app.settings(),
            ms,
            &mut drive,
            fpga,
        ) {
            if let Some(w) = end.menu {
                acq.app.apply_ref_menu(w);
            }
            ui.redraw.request();
            ui.menu.set_note(ui::menu::Act::SaveReference, end.note.text());
            pending.loop_exempt = true; // a file write (as a settings save)
        }
    }
    if !files.ref_io.view_followed(&acq.take_run) {
        files.ref_io.follow_view(&acq.take_run, fpga);
    }
    let settings = acq.app.settings();
    let band_end =
        mask_band_step(acq.take_run.hold(), &mut files.ref_io, settings, &mut drive, fpga);
    if let Some(w) = band_end {
        acq.app.apply_ref_menu(w);
        ui.redraw.request();
    }
    files.saver.poll(ms, false, &mut drive);
    slot_end_note(ui, files, ms);
    if exempt {
        pending.loop_exempt = true;
    }
    if let Some(o) = files.exports.shot.poll(fpga, ms, &mut time, &mut drive) {
        acq.acquire.engine.shot_release(fpga);
        export_end(&o, ui, usb.cdc_tx, ms);
    }
    if let Some(o) = files.exports.csv.poll(
        fpga,
        ms,
        &mut drive,
        acq.app.acq_setup().as_ref(),
        &acq.acquire.engine.record(),
    ) {
        export_end(&o, ui, usb.cdc_tx, ms);
    }
    if let Some(o) = files.exports.decode_csv.poll(&mut drive, acq.decode, ms) {
        export_end(&o, ui, usb.cdc_tx, ms);
    }
    if let Some(o) =
        files.exports.bode_csv.poll(&mut drive, acq.take_run.hold(), acq.app.bode(), ms)
    {
        export_end(&o, ui, usb.cdc_tx, ms);
    }
    if let Some(o) = files.exports.fft_csv.poll(&mut drive, acq.take_run.fft_traces(), ms) {
        export_end(&o, ui, usb.cdc_tx, ms);
    }
    drop(kick);
    if !w.files.log.idle() {
        log_step(hw, w, ms);
    }
    if w.files.arb.rendering() {
        render_step(&mut hw.fpga, hw.clock, w.acq, w.ui, w.files);
    } else if w.files.arb.active() {
        arb_step(hw, w, ms);
    }
    if let Some(error) = w.acq.app.take_file_error() {
        w.usb.scpi.push_error(error);
    }
}

/// The Hold = Mask band in REF slot R4: uploaded once when Mask has a band (the first frame after
/// entry), taken back when Mask is off or a Bode sweep pauses it (R4's previous shown state
/// returns, over several passes while the PC transfers on the drive; NREF.BIN is only read). Some =
/// the Display write of the end.
#[inline(never)]
pub(super) fn mask_band_step(
    hold: &scope_core::hold::Hold,
    ref_io: &mut RefIo,
    u: &ui::menu::UserSettings,
    drive: &mut crate::drive::Drive,
    fpga: &mut crate::Fpga,
) -> Option<ui::refs::RefMenuWrite> {
    let band = ref_io.shown().band();
    let in_mask = hold.mask_runs();
    if in_mask && !band.settled() {
        if let Some(lane) = hold.mask_ref_lane() {
            let words = (0..scope_core::refwave::COLS).map(|c| {
                hold.mask_band(lane, c)
                    .map_or(scope_core::refwave::EMPTY_RECORD_WORD, scope_core::refwave::word)
            });
            ref_io.mask_band_show(fpga, words);
        }
    } else if !in_mask && band != ui::refs::Band::None {
        return ref_io.mask_band_end(u, drive, fpga);
    }
    None
}

/// One pass of a built-in table's upload (`Acquire::set_gen` left the request): one slice
/// (`RENDER_SLICE_US`) of the live setting's table (`ArbLoad::render_poll`); the last slice ends in
/// `arb_finish` (point 0, the settings, the output on). A table change is a new `set_gen` (it
/// restarts the render), so the live setting is the same table in every slice. No setting (output
/// off meanwhile): the render ends. A last slice `arb_finish` refuses (no calibration record, an
/// image without the generator) ends the render and the output stays off with the note
/// (`render_failed`).
#[inline(never)]
pub(super) fn render_step(
    fpga: &mut impl fpgamap::Bus,
    clock: crate::clock::Clock,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
) {
    let Some(g) = acq.acquire.gen_live() else {
        files.arb.abort();
        return;
    };
    let start = clock.now_cycles();
    let late = || clock.us_since(start) >= fpgamap::gen::RENDER_SLICE_US;
    if files.arb.render_poll(fpga, &g, late) != files::arb::ArbPass::Ready {
        return;
    }
    if let Err(why) = acq.acquire.arb_finish(fpga, &mut files.arb, &g, true) {
        files.arb.abort();
        render_failed(acq, fpga, ui, why);
    }
}

/// A built-in table's render could not finish (`arb_finish` refused for `why`): the output goes off
/// in the engine and on the screen, the GEN screen shows the note of a failed generator write
/// (`App::gen_render_failed`).
pub(super) fn render_failed(
    acq: &mut AcqState,
    fpga: &mut impl fpgamap::Bus,
    ui: &mut UiState,
    why: app::command::GenError,
) {
    let (app, mut ports) = acq.app_view(&mut *fpga);
    app.gen_render_failed(why, &mut ports);
    ui.redraw.request();
}

/// One pass of a running data log: a mode change away from the logged mode stops it (the decode
/// log: also a setup that rolls, whose records share samples), a due row is
/// built (the only per-interval work) and queued (the decode log: rows of a new live list), the
/// writer steps (a sector write only when its flush policy says so), the end is told (`log_end`).
#[inline(never)]
pub(super) fn log_step(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    use files::logger::{LogSource, dmm_row, scope_row};
    let Work { acq, ui, usb, files, .. } = w;
    let Io { time, store, .. } = hw.io();
    let mode = acq.app.mode();
    let source = files.log.source();
    ui.readout.set_log_mask(match source {
        files::logger::LogSource::Scope { mask, .. } if files.log.logging() => mask,
        _ => 0,
    });
    if files.log.logging() && mode != log_mode(source) {
        files.log.stop();
    }
    if let LogSource::Decode = source {
        let setup = acq.app.acq_setup();
        if setup.is_some_and(|s| s.roll()) {
            files.log.stop();
        }
        if let Some(setup) = setup.filter(|_| files.log.logging()) {
            let format = acq.app.settings().decode().format;
            let samples = setup.acq().depth.samples();
            files.log.push_decoded(&acq.decode.live_list(), format, samples, ms);
        }
    } else if files.log.due(ms) {
        let t = files.log.elapsed_ms(ms);
        let row = match source {
            LogSource::Scope { mask, ch, unit } => {
                let values = ui.readout.meas().of(ch);
                let shown = acq.app.acq_setup().as_ref().unwrap_or(acq.app.user());
                let limit_ps = scope_core::measure::edge_limit_ps(shown);
                scope_row(t, mask, values, unit, acq.app.settings().level_unit(), limit_ps)
            }
            _ => dmm_row(t, ui.dmm_ui.shown().as_ref()),
        };
        files.log.push_row(&row, ms);
    }
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    if let Some((note, _written)) = files.log.poll(&mut drive, ms) {
        log_end(acq, ui, source, note, ms);
    }
}

/// The end of a data log is told: the menu offers Start again, and a note says how it ended. A DMM
/// log: the DMM note line. Else the item box of Start for a short word, and the note line for the
/// reason why no file could be made: such a text can be wider than the box. The end of the log poll
/// (`log_step`) and of the log that `FileState::flush_now` ended before the PC got the unsafe
/// drive.
#[inline(never)]
pub(crate) fn log_end(
    acq: &mut AcqState,
    ui: &mut UiState,
    source: files::logger::LogSource,
    note: files::FileResult,
    ms: u32,
) {
    use files::FileResult::{Exists, LogFull, LogStopped, Saved};
    acq.app.set_log_running(false);
    let dmm = source == files::logger::LogSource::Dmm;
    if dmm || matches!(note, Saved | Exists | LogFull | LogStopped) {
        log_note(ui, dmm, ui::menu::Act::LogStart, dmm::Note::File(note));
    } else {
        ui.menu.clear_note(ui::menu::Act::LogStart);
        file_result_note(ui, ms, note, None);
    }
    ui.redraw.request();
}

/// The main-loop side of a Gen > Type ARB<n> selection. The generator write (`Acquire::set_gen`,
/// from a key, SCPI or console handler) left a request in the link: a built-in table or output-off
/// write ends a running load first (`ArbLoad::abort`: the write itself made the table whole again),
/// a file slot starts its load (`arb_start`). No file = the note "No file" and the selection goes
/// back (`arb_revert`: the previous shape keeps playing; re-rendered when a load was aborted for it
/// or when the table never got it: `Take::stale`, two Type changes before one pass).
#[inline(never)]
pub(super) fn arb_requests(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    use files::{FileResult, arb::Start};
    use scpi::Error;
    let Work { acq, ui, usb, files, .. } = w;
    let take = acq.acquire.arb_link().take(files.arb.active());
    if take.abort {
        files.arb.abort();
    }
    if take.render {
        files.arb.render_start(&mut hw.fpga); // the output stops, `arb_step` feeds the table
        return;
    }
    let Some(slot) = take.slot else { return };
    let table_lost = take.abort || take.stale;
    match arb_start(hw.io(), usb, files, slot, table_lost) {
        Start::Started => {}
        Start::Missing => {
            arb_revert(
                acq,
                &mut hw.fpga,
                ui,
                RevertWrite::after(table_lost),
                Error::FILE_NAME_NOT_FOUND,
            );
            file_result_note(ui, ms, FileResult::NoFile, Some(files::arb::file_name(slot)));
            ui.redraw.request();
        }
        Start::Busy => {
            file_result_note(ui, ms, FileResult::Busy, Some(files.arb.name()));
            ui.redraw.request();
        }
        Start::NoGenerator => {
            // not our image: no table to replay into, `set_gen` would only meet the image gate
            arb_revert(acq, &mut hw.fpga, ui, RevertWrite::Nothing, Error::HARDWARE_MISSING);
            let id = fpgamap::image::Loaded::read(&mut hw.fpga).id();
            render_failed(acq, &mut hw.fpga, ui, app::command::GenError::OtherImage { id });
        }
    }
}

/// What `arb_revert` writes to the generator once the Type went back.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RevertWrite {
    /// The table or the output was disturbed by a load, or the table never held the Type it lands
    /// on: the settings are rendered anew (`set_gen`).
    Replay,
    /// The table that runs is intact: the settings the screen shows are written, settings only
    /// (`retune_gen`, no gap) when the table is the same, else a new table (`set_gen`).
    Settings,
    /// Not this map's image: nothing is written.
    Nothing,
}

impl RevertWrite {
    /// The write after a failed selection: a lost table is rendered again, an intact one stays.
    pub(super) fn after(table_lost: bool) -> Self {
        if table_lost { Self::Replay } else { Self::Settings }
    }
}

/// A file selection that found no file or whose load failed: the Type (and shape kind) goes back to
/// the one before (`Command::GenArbRevert`; built-in 0 when the previous one fails too; the
/// frequency and the sweep stop / FM deviation the file limit cut come back there), and `write`
/// brings the generator to the settings the screen and SCPI show (every field of the Gen write the
/// selection came with, the output on or off, the modulation): a built-in shape and the output
/// state come back through `set_gen`, a file slot through a new request marked stale
/// (`Link::replayed`: its own failure replays built-in 0 too). `error` is what the error queue gets
/// for a selection that a message made (`files_body` queues it).
pub(super) fn arb_revert(
    acq: &mut AcqState,
    fpga: &mut impl fpgamap::Bus,
    ui: &mut UiState,
    write: RevertWrite,
    error: scpi::Error,
) {
    let live = acq.acquire.gen_live();
    acq.app.file_failed(error);
    {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        // never Err: the arm is `Ok(true)` (command_tests
        // gen_type_revert_goes_back_then_to_builtin_0)
        let _ = app.apply(app::command::Command::GenArbRevert, &mut ports);
    }
    if write == RevertWrite::Nothing {
        return;
    }
    let (on, g) = (acq.app.gen_settings().on, acq.app.gen_settings().gen());
    // Err = not this map's image / no calibration: the GEN screen shows the note (`render_failed`)
    let written = match (write, on, &live) {
        (RevertWrite::Settings, true, Some(live)) if scope_core::gen::same_table(live, &g) => {
            acq.acquire.retune_gen(fpga, &g).map(drop)
        }
        (RevertWrite::Settings, false, None) => Ok(()),
        _ => acq.acquire.set_gen(fpga, on.then_some(&g)),
    };
    if let Err(why) = written {
        render_failed(acq, fpga, ui, why);
    }
    // a file slot requested here lands on a table that never held it: its own failure replays too
    acq.acquire.arb_link().replayed();
}

/// One pass of a running arbitrary-wave file load (one cluster). Ready = the table plays with the
/// current GEN settings (the output state before the selection is kept: off stays off); every
/// failure = the selection goes back (`arb_revert`: the previous shape with its output state; a
/// load that failed before its first table write never stopped it) and the note: the file's ("Bad
/// file", "Busy", as the file saves: `file_result_note`) or, when the generator refuses the end (no
/// calibration record, not this map's image), the GEN screen's (`render_failed`).
#[inline(never)]
pub(super) fn arb_step(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    use files::arb::ArbPass;
    use scpi::Error;
    let Work { acq, ui, usb, files, .. } = w;
    let Io { fpga, time, store, .. } = hw.io();
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    let note = match files.arb.poll(&mut drive, fpga, ms) {
        ArbPass::Pending => return,
        ArbPass::Ready => {
            let g = acq.app.gen_settings().gen();
            let on = acq.app.gen_settings().on;
            match acq.acquire.arb_finish(fpga, &mut files.arb, &g, on) {
                Ok(_) => {
                    if !on {
                        // the table stays loaded, the gen-off levels as before the selection
                        let _ = acq.acquire.set_gen(fpga, None);
                    }
                    ui.redraw.request();
                }
                Err(why) => {
                    // no calibration record / not this map's image: the generator's reason
                    files.arb.abort();
                    arb_revert(
                        acq,
                        fpga,
                        ui,
                        RevertWrite::after(files.arb.table_lost()),
                        Error::HARDWARE_MISSING,
                    );
                    render_failed(acq, fpga, ui, why);
                }
            }
            return;
        }
        ArbPass::Failed(note) => note,
    };
    arb_revert(acq, fpga, ui, RevertWrite::after(files.arb.table_lost()), Error::MASS_STORAGE);
    file_result_note(ui, ms, note, Some(files.arb.name()));
    ui.redraw.request();
}
