//! Main-loop pass of the files owner.
use crate::Hw;
use crate::pass::keys::{log_mode, log_note};
use crate::pass::notes::{file_result_note, note_expire, shot_advance};
use crate::pass::state::{AcqState, FileState, Io, POWER_OFF_MS, UiState, UsbState, Work};
use files::refs::RefIo;
use ui::note::{FileResult, Message};

/// The main-loop pass of the files owner, the hot part (fast flash): the running settings are noted, then the pass
/// returns at once when no file work waits (no request, nothing running, no debounced settings write due, REF band as
/// shown); the body (`files_body`, cold flash with the helpers below) runs only then.
#[inline(never)]
pub(crate) fn pass_files(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    w.files.saver.follow(&mut w.acq.app, ms);
    if w.usb.disk.take_host_write() {
        w.acq.app.drive_changed(); // a copied ARB<n>.CSV: the Type keys step from the shown slot again, also while idle
    }
    if !files_idle(w) {
        files_body(hw, w, ms);
    }
    // the mirror for the GEN edits (settings-only edits wait for a file load, not a built-in
    // render) and the modulation
    w.acq.acquire.arb_link().set_feed(w.files.arb.table_feed());
    note_expire(&mut w.ui.note, ms); // a timed note line goes after its 3 s / 5 s
}

/// No file work waits: nothing for `files_body`. Mask without a band to show counts as idle.
#[inline(always)] // part of the hot stub
fn files_idle(w: &mut Work<'_>) -> bool {
    let Work { acq, usb, files, .. } = w;
    let band = files.ref_io.shown().band();
    let hold = acq.take_run.hold();
    let band_quiet = if hold.mode() == scope_core::hold::HoldMode::Mask {
        band.settled() || hold.mask_ref_lane().is_none()
    } else {
        band == ui::refs::Band::None
    };
    !acq.acquire.arb_link().pending()
        && !files.ref_io.save_waiting()
        && band_quiet
        && files.saver.quiet(usb.disk.blocks_written())
        && files.exports.idle()
        && files.log.idle()
        && !files.arb.active()
}

/// The note of a finished Save Setting: "Saved to S<n>" only when the saver wrote the slot, else the write error
/// (the setting is not on the drive; the item box's "Saving" goes either way).
#[inline(never)]
fn setting_put_end(ui: &mut UiState, files: &mut FileState, ms: u32) {
    let Some((slot, written)) = files.saver.take_put_end() else {
        return;
    };
    ui.menu.clear_note(ui::menu::Act::SaveSetting);
    let message = if written {
        Message::SettingSaved(slot)
    } else {
        Message::File(FileResult::WriteError, "")
    };
    ui.note.show(ms, message);
    ui.redraw.request();
}

/// The cold body of `pass_files` (the placement rule: mcu/fw/memory.x header). The
/// settings note and the two per-pass tails are in the hot part.
#[inline(never)]
fn files_body(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    if w.files.power_off_ms.is_some_and(|at| ms.wrapping_sub(at) < POWER_OFF_MS) {
        return; // the power goes: a file opened now would stay unfinished
    }
    arb_requests(hw, w, ms);
    let Io { fpga, mut time, store, .. } = hw.io();
    let Work { acq, ui, usb, files, pending } = &mut *w;
    let mut kick = time.kick();
    // passes of a running screenshot / CSV file save = in the LOOP? exception set 'save' (the settings saver
    // is counted by its write/error counters below); read before the Drive holds the disk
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
    let settings = acq.app.settings();
    let band_end =
        mask_band_step(acq.take_run.hold(), &mut files.ref_io, settings, &mut drive, fpga);
    if let Some(w) = band_end {
        acq.app.apply_ref_menu(w);
        ui.redraw.request();
    }
    files.saver.poll(ms, false, &mut drive);
    setting_put_end(ui, files, ms);
    if exempt {
        pending.loop_exempt = true;
    }
    if let Some(o) = files.exports.shot.poll(fpga, ms, &mut time, &mut drive) {
        acq.acquire.engine.shot_release(fpga);
        crate::console_cmd::push_save_line(usb.cdc_tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        shot_advance(&mut files.shot_from_key, &mut acq.app, o.note);
        ui.redraw.request();
    }
    if let Some(o) = files.exports.csv.poll(
        fpga,
        ms,
        &mut drive,
        acq.app.acq_setup().as_ref(),
        &acq.acquire.engine.record(),
    ) {
        crate::console_cmd::push_save_line(usb.cdc_tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        ui.redraw.request();
    }
    let o = files.exports.decode_csv.poll(&mut drive, acq.decode, ms);
    export_end(o, ui, usb.cdc_tx, ms);
    let o = files.exports.bode_csv.poll(&mut drive, acq.take_run.hold(), acq.app.bode(), ms);
    export_end(o, ui, usb.cdc_tx, ms);
    let o = files.exports.fft_csv.poll(&mut drive, acq.take_run.fft_traces(), ms);
    export_end(o, ui, usb.cdc_tx, ms);
    drop(kick);
    if !w.files.log.idle() {
        log_step(hw, w, ms);
    }
    if w.files.arb.rendering() {
        render_step(&mut hw.fpga, w.acq, w.ui, w.files);
    } else if w.files.arb.active() {
        arb_step(hw, w, ms);
    }
}

/// The Hold = Mask band in REF slot R4: uploaded once when Mask has a band (the first frame after entry),
/// taken back when Mask is off (R4's previous shown state returns, over several passes while the PC
/// transfers on the drive; NREF.BIN is only read). Some = the Display write of the end.
#[inline(never)]
fn mask_band_step(
    hold: &scope_core::hold::Hold,
    ref_io: &mut RefIo,
    u: &ui::menu::UserSettings,
    drive: &mut crate::drive::Drive,
    fpga: &mut crate::Fpga,
) -> Option<ui::refs::RefMenuWrite> {
    let band = ref_io.shown().band();
    let in_mask = hold.mode() == scope_core::hold::HoldMode::Mask;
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

/// One pass of a built-in table's upload (`Acquire::set_gen` left the request): one bounded slice of
/// the live setting's table (`ArbLoad::render_poll`); the last slice ends in `arb_finish` (point 0, the settings,
/// the output on). A table change is a new `set_gen` (it restarts the render), so the live setting is the
/// same table in every slice. No setting (output off meanwhile): the render ends. a last slice
/// `arb_finish` refuses (no calibration record, an image without the generator) ends the render and the output stays
/// off with the note (`render_failed`).
#[inline(never)]
fn render_step(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
) {
    let Some(g) = acq.acquire.gen_live() else {
        files.arb.abort();
        return;
    };
    if files.arb.render_poll(fpga, &g) != files::arb::ArbPass::Ready {
        return;
    }
    if let Err(why) = acq.acquire.arb_finish(fpga, &mut files.arb, &g, true) {
        files.arb.abort();
        render_failed(acq, fpga, ui, why);
    }
}

/// A built-in table's render could not finish (`arb_finish` refused for `why`): the output goes off in the
/// engine and on the screen, the GEN screen shows the note of a failed generator write (`App::gen_render_failed`).
#[inline(never)]
fn render_failed(
    acq: &mut AcqState,
    fpga: &mut impl fpgamap::Bus,
    ui: &mut UiState,
    why: app::command::GenError,
) {
    let (app, mut ports) = acq.app_view(&mut *fpga);
    app.gen_render_failed(why, &mut ports);
    ui.redraw.request();
}

/// One pass of a running data log: a mode change away from the logged mode stops it, a due row is
/// built (the only per-interval work) and queued, the writer steps (a sector write only when its flush policy says so),
/// the end shows its word (menu item box in scope mode, the DMM note line in DMM mode).
#[inline(never)]
fn log_step(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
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
    if files.log.due(ms) {
        let t = files.log.elapsed_ms(ms);
        let row = match source {
            LogSource::Scope { mask, ch, probe } => {
                let values = ui.readout.meas().of(ch);
                scope_row(t, mask, values, probe, acq.app.settings().measure_probe())
            }
            LogSource::Dmm => dmm_row(t, ui.dmm_ui.shown().as_ref()),
        };
        files.log.push_row(&row, ms);
    }
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    if let Some((note, _written)) = files.log.poll(&mut drive, ms) {
        acq.app.set_log_running(false);
        if note == files::FileResult::NotUsable && source != LogSource::Dmm {
            // the word is wider than the item box
            ui.menu.clear_note(ui::menu::Act::LogStart);
            file_result_note(ui, ms, note, "");
        } else {
            log_note(ui, source == LogSource::Dmm, ui::menu::Act::LogStart, dmm::Note::File(note));
        }
        ui.redraw.request();
    }
}

/// The main-loop side of a Gen > Type ARB<n> selection. The generator write (`Acquire::set_gen`, from a key, SCPI
/// or console handler) left a request in the link: a built-in table or output-off write ends a running load first
/// (`ArbLoad::abort`: the write itself made the table whole again), a file slot starts its load (`arb_start`). No file =
/// the note "No file" and the selection goes back (`arb_revert`: the previous shape keeps playing; re-rendered when a
/// load was aborted for it or when the table never got it: `Take::stale`, two Type changes before one pass).
#[inline(never)]
fn arb_requests(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    use files::{FileResult, arb::Start};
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
            arb_revert(acq, &mut hw.fpga, ui, table_lost);
            file_result_note(
                ui,
                ms,
                FileResult::NoFile,
                files::arb::ARB_FILE_NAMES[usize::from(slot.clamp(1, 8) - 1)],
            );
            ui.redraw.request();
        }
        Start::Busy => {
            file_result_note(ui, ms, FileResult::Busy, files.arb.name());
            ui.redraw.request();
        }
        Start::NoGenerator => {
            // not our image: no table to replay into, `set_gen` would only meet the image gate
            arb_revert(acq, &mut hw.fpga, ui, false);
            let id = fpgamap::image::Loaded::read(&mut hw.fpga).id();
            render_failed(acq, &mut hw.fpga, ui, app::command::GenError::OtherImage { id });
        }
    }
}

/// A file selection that found no file or whose load failed: the Type (and shape kind) goes back to the one
/// before (`Command::GenArbRevert`; built-in 0 when the previous one fails too); `replay` = re-render the settings (the
/// table or the output was disturbed by a load, or the table never held the Type it lands on): a built-in shape and the
/// output state come back through `set_gen`, a file slot through a new request marked stale (`Link::replayed`: its own
/// failure replays built-in 0 too).
#[inline(never)]
fn arb_revert(acq: &mut AcqState, fpga: &mut impl fpgamap::Bus, ui: &mut UiState, replay: bool) {
    {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        // never Err: the arm is `Ok(true)` (command_tests
        // gen_type_revert_goes_back_then_to_builtin_0)
        let _ = app.apply(app::command::Command::GenArbRevert, &mut ports);
    }
    if replay {
        let (on, g) = (acq.app.gen_settings().on, acq.app.gen_settings().gen());
        // Err = not this map's image / no calibration: the GEN screen shows the note
        // (`render_failed`)
        if let Err(why) = acq.acquire.set_gen(fpga, on.then_some(&g)) {
            render_failed(acq, fpga, ui, why);
        }
        acq.acquire.arb_link().replayed();
    }
}

/// An FPGA reload ends a running arbitrary-wave file load like an abort: the generator table restarts with the new
/// configuration, so what the load wrote is not a whole table. The load failure's way out: the selection goes back (the
/// previous shape with its output state again) and the note "Bad file". No file load running: nothing. A built-in table render needs no
/// handling here: the fresh configuration has the generator off (`Start::ImageLoaded` =
/// `App::gen_off` = `set_gen(None)`),
/// which ends the render at the next pass before it writes another table word; the next `GEN` line renders the table anew.
#[inline(never)]
pub(crate) fn arb_reload_end(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
) {
    if !files.arb.loading() {
        return;
    }
    files.arb.abort();
    arb_revert(acq, fpga, ui, true);
    file_result_note(ui, ms, files::FileResult::BadFile, files.arb.name());
    ui.redraw.request();
}

/// Entry point (Gen > Type ARB<n>, called by `arb_requests`): load ARB<slot>.CSV (slot 1..8) into the generator table. Started = the
/// load runs (`arb_step`; the output is off from its first table write to its end); Busy = a load
/// already runs; Missing = no such file (or no drive): nothing happens, no note (the caller shows
/// "No file");
/// NoGenerator = not this map's image (the caller shows "Not clean image").
#[inline(never)]
fn arb_start(
    io: Io<'_>,
    usb: &mut UsbState,
    files: &mut FileState,
    slot: u8,
    table_lost: bool,
) -> files::arb::Start {
    if files.arb.active() {
        return files::arb::Start::Busy;
    }
    let Io { fpga, time, store, .. } = io;
    if !crate::acquire::scope_image(fpga) {
        return files::arb::Start::NoGenerator;
    }
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    files.arb.start(&mut drive, slot, table_lost)
}

/// One pass of a running arbitrary-wave file load (one cluster). Ready = the table plays with the current GEN
/// settings (the output state before the selection is kept: off stays off); every failure = the
/// selection goes back (`arb_revert`: the previous shape with its output state; a load that failed
/// before its first table write never stopped it) and the note: the file's ("Bad file", "Busy", as
/// the file saves: `file_result_note`) or, when the generator refuses the end (no calibration
/// record, not this map's image), the GEN screen's (`render_failed`).
#[inline(never)]
fn arb_step(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    use files::arb::ArbPass;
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
                    arb_revert(acq, fpga, ui, files.arb.table_lost());
                    render_failed(acq, fpga, ui, why);
                }
            }
            return;
        }
        ArbPass::Failed(note) => note,
    };
    arb_revert(acq, fpga, ui, files.arb.table_lost());
    file_result_note(ui, ms, note, files.arb.name());
    ui.redraw.request();
}

/// A fixed-row export (decode / Bode / FFT CSV) request or pass that ended: the SAVE line, the note, a redraw.
#[inline(never)]
pub(crate) fn export_end(
    o: Option<files::Outcome>,
    ui: &mut UiState,
    tx: &mut crate::cdc_tx::TxQueue,
    ms: u32,
) {
    if let Some(o) = o {
        crate::console_cmd::push_save_line(tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        ui.redraw.request();
    }
}
