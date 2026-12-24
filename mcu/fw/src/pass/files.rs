//! Main-loop pass of the files owner.
use crate::pass::keys::{log_mode, log_note};
use crate::pass::notes::{file_result_note, note_expire, note_show, shot_advance};
use crate::pass::state::{
    AcqState, FileState, POWER_OFF_MS, Pending, Store, Time, UiState, UsbState, app_view,
};

/// The main-loop pass of the files owner, the hot part (fast flash): the running settings are noted, then the pass
/// returns at once when no file work waits (no request, nothing running, no debounced settings write due, REF band as
/// shown); the body (`files_body`, cold flash with the helpers below) runs only then.
#[inline(never)]
pub(crate) fn pass_files(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    pending: &mut Pending,
    ms: u32,
) {
    files.saver.note(acq.app.saved_state(), acq.app.gen_settings(), ms);
    if usb.disk.take_host_write() {
        acq.app.drive_changed(); // a copied ARB<n>.CSV: the Type keys step from the shown slot again, also while idle
    }
    let in_mask = acq.shadow.hold().mode() == fpgamap::hold::HoldMode::Mask;
    let band_shown = files.ref_io.shown().band() != ui::refs::Band::None;
    let idle = !acq.acquire.arb_link().pending()
        && !files.ref_io.save_waiting()
        && in_mask == band_shown
        && files.saver.quiet(usb.disk.blocks_written)
        && files.shot.idle() // also a failed new file still to remove
        && files.csv.idle()
        && files.decode_csv.idle()
        && files.bode_csv.idle()
        && files.fft_csv.idle()
        && !files.log.active()
        && !files.arb.active();
    if !idle {
        files_body(fpga, time, store, acq, ui, usb, files, pending, ms);
    }
    acq.acquire.arb_link().set_running(files.arb.loading()); // the mirror the GEN edits read (settings-only edits wait for a file load, not a built-in render)
    note_expire(&mut ui.note, ms); // a timed note line goes after its 3 s / 5 s
}

/// The note of a finished Save Setting: "Saved to S<n>" only when the saver wrote the slot, else the write error
/// (the setting is not on the drive; the item box's "Saving" goes either way).
#[inline(never)]
fn setting_put_end(ui: &mut UiState, files: &mut FileState, ms: u32) {
    let Some((slot, written)) = files.saver.take_put_end() else {
        return;
    };
    ui.menu.clear_note(ui::menu::Act::SaveSetting);
    note_show(&mut ui.note, |n| {
        if written {
            n.setting_saved(ms, slot);
        } else {
            n.file_result(ms, ui::note::FileResult::WriteError, "");
        }
    });
    ui.redraw.request();
}

/// The cold body of `pass_files` (the placement rule: mcu/fw/memory.x header). Same work as the pass before the split,
/// less the settings note and the two per-pass tails that stay in the hot part.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn files_body(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    pending: &mut Pending,
    ms: u32,
) {
    if files.power_off_ms.is_some_and(|at| ms.wrapping_sub(at) < POWER_OFF_MS) {
        return; // the power goes: a file opened now would stay unfinished
    }
    arb_requests(fpga, time, store, acq, ui, usb, files, ms);
    let mut kick = time.kick();
    let clock = time.clock;
    if files.ref_io.save_waiting() {
        let mut drive = store.drive(&mut kick, &mut usb.disk);
        let acq_setup = *acq.app.acq_setup();
        if let Some(end) = files.ref_io.poll_save(
            &acq.shadow,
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
    // The Hold = Mask band in REF slot R4: uploaded once when Mask has a band (the first frame after entry),
    // taken back when Mask is off (R4's previous shown state returns; NREF.BIN is only read).
    {
        use ui::refs::Band;
        let band = files.ref_io.shown().band();
        let hold = acq.shadow.hold();
        let in_mask = hold.mode() == fpgamap::hold::HoldMode::Mask;
        if in_mask && band == Band::None {
            if let Some(lane) = hold.mask_ref_lane() {
                let words = (0..fpgamap::refwave::COLS).map(|c| {
                    hold.mask_band(lane, c)
                        .map_or(fpgamap::refwave::EMPTY_WORD, fpgamap::refwave::word)
                });
                files.ref_io.mask_band_show(fpga, words);
            }
        } else if !in_mask && band != Band::None {
            let mut drive = store.drive(&mut kick, &mut usb.disk);
            files.ref_io.mask_band_end(&mut drive, fpga);
        }
    }
    files.saver.poll(ms, false, &mut store.drive(&mut kick, &mut usb.disk));
    setting_put_end(ui, files, ms);
    // passes of a running screenshot / CSV file save = in the LOOP? exception set 'save' (the settings saver
    // is counted by its write/error counters above)
    if crate::task::list(acq.app.selfcal(), files, &usb.disk).exempt() {
        pending.loop_exempt = true;
    }
    if let Some(o) = files.shot.poll(
        fpga,
        ms,
        |us| clock.wait_us(us),
        &mut store.drive(&mut kick, &mut usb.disk),
    ) {
        acq.acquire.engine.shot_release(fpga);
        crate::console_cmd::push_save_line(usb.cdc_tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        shot_advance(&mut files.shot_from_key, &mut acq.app, o.note);
        ui.redraw.request();
    }
    if let Some(o) = files.csv.poll(
        fpga,
        ms,
        &mut store.drive(&mut kick, &mut usb.disk),
        acq.app.acq_setup().as_ref(),
        acq.acquire.engine.record(),
    ) {
        crate::console_cmd::push_save_line(usb.cdc_tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        ui.redraw.request();
    }
    let o = files.decode_csv.poll(&mut store.drive(&mut kick, &mut usb.disk), acq.decode, ms);
    export_end(o, ui, usb, ms);
    let o = files.bode_csv.poll(
        &mut store.drive(&mut kick, &mut usb.disk),
        acq.shadow.hold(),
        acq.app.bode(),
        ms,
    );
    export_end(o, ui, usb, ms);
    let o =
        files.fft_csv.poll(&mut store.drive(&mut kick, &mut usb.disk), acq.shadow.fft_traces(), ms);
    export_end(o, ui, usb, ms);
    if files.log.active() {
        log_step(store, acq, ui, usb, files, &mut kick, ms);
    }
    if files.arb.rendering() {
        render_step(fpga, acq, ui, files);
    } else if files.arb.active() {
        arb_step(store, fpga, acq, ui, usb, files, &mut kick, ms);
    }
}

/// One pass of a built-in table's upload (`Acquire::set_gen` left the request): one bounded slice of
/// the live setting's table (`ArbLoad::render_poll`); the last slice ends as `gen::apply` does (point 0, the settings,
/// the output on: `arb_finish`). A table change is a new `set_gen` (it restarts the render), so the live setting is the
/// same table in every slice. No setting (output off meanwhile): the render ends. a last slice
/// `arb_finish` refuses (no calibration record, an image without the generator) ends the render and the output stays
/// off with the note (`render_failed`).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    if let Err(id) = acq.acquire.arb_finish(fpga, &mut files.arb, &g, true) {
        files.arb.abort();
        render_failed(acq, fpga, ui, id);
    }
}

/// A built-in table's render could not finish (`arb_finish` refused with `id`): the output goes off in the
/// engine and on the screen, the GEN screen shows the note of a failed generator write (`App::gen_render_failed`).
#[inline(never)]
fn render_failed(acq: &mut AcqState, fpga: &mut impl fpgamap::Bus, ui: &mut UiState, id: u16) {
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    app.gen_render_failed(id, &mut ports);
    ui.redraw.request();
}

/// One pass of a running data log: a mode change away from the logged mode stops it, a due row is
/// built (the only per-interval work) and queued, the writer steps (a sector write only when its flush policy says so),
/// the end shows its word (menu item box in scope mode, the DMM note line in DMM mode).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn log_step(
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    kick: &mut dyn FnMut(),
    ms: u32,
) {
    use files::logger::{Source, dmm_row, scope_row};
    let mode = acq.app.mode();
    let source = files.log.source();
    ui.readout.log_mask = match source {
        files::logger::Source::Scope { mask, .. } if files.log.logging() => mask,
        _ => 0,
    };
    if files.log.logging() && mode != log_mode(source) {
        files.log.stop();
    }
    if files.log.due(ms) {
        let t = files.log.elapsed_ms(ms);
        let row = match source {
            Source::Scope { mask, ch, probe } => {
                let values =
                    (ui.readout.meas_values.0 == ch as usize).then_some(&ui.readout.meas_values.1);
                scope_row(t, mask, values, probe, acq.app.settings().measure_probe())
            }
            Source::Dmm => dmm_row(t, ui.dmm_ui.shown().as_ref(), ui.dmm_ui.variant),
        };
        files.log.push_row(&row, ms);
    }
    let mut drive = store.drive(kick, &mut usb.disk);
    if let Some((note, _written)) = files.log.poll(&mut drive, ms) {
        acq.app.set_log_running(false);
        if note == files::FileResult::NotUsable && source != Source::Dmm {
            // the word is wider than the item box
            ui.menu.clear_note(ui::menu::Act::LogStart);
            file_result_note(ui, ms, note, "");
        } else {
            log_note(ui, source == Source::Dmm, ui::menu::Act::LogStart, note.word());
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
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn arb_requests(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    use files::{FileResult, arb::Start};
    let take = acq.acquire.arb_link().take(files.arb.active());
    if take.abort {
        files.arb.abort();
    }
    if take.render {
        files.arb.render_start(fpga); // the output stops, `arb_step` feeds the table
        return;
    }
    let Some(slot) = take.slot else { return };
    match arb_start(fpga, time, store, usb, files, slot) {
        Start::Started => {}
        Start::Missing => {
            arb_revert(acq, fpga, take.abort || take.stale);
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
    }
}

/// A file selection that found no file or whose load failed: the Type (and shape kind) goes back to the one
/// before (`Command::GenArbRevert`; built-in 0 when the previous one fails too); `replay` = re-render the settings (the
/// table or the output was disturbed by a load, or the table never held the Type it lands on): a built-in shape and the
/// output state come back through `set_gen`, a file slot through a new request marked stale (`Link::replayed`: its own
/// failure replays built-in 0 too).
#[inline(never)]
fn arb_revert(acq: &mut AcqState, fpga: &mut impl fpgamap::Bus, replay: bool) {
    {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        let _ = app.apply(app::command::Command::GenArbRevert, &mut ports);
    }
    if replay {
        let (on, g) = (acq.app.gen_settings().on, acq.app.gen_settings().gen());
        let _ = acq.acquire.set_gen(fpga, on.then_some(&g));
        acq.acquire.arb_link().replayed();
    }
}

/// An FPGA reload ends a running arbitrary-wave file load like an abort: the generator table restarts with the new
/// configuration, so what the load wrote is not a whole table. The load failure's way out: the selection goes back (the
/// previous shape with its output state again) and the note "Bad file". No file load running: nothing. A built-in table render needs no
/// handling here: the fresh configuration has the generator off (`Start::ImageLoaded` = `Command::GenOff` = `set_gen(None)`),
/// which ends the render at the next pass before it writes another table word; the next `GEN` line renders the table anew.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold: console RELOAD only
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
    arb_revert(acq, fpga, true);
    file_result_note(ui, ms, files::FileResult::BadFile, files.arb.name());
    ui.redraw.request();
}

/// Entry point (Gen > Type ARB<n>, called by `arb_requests`): load ARB<slot>.CSV (slot 1..8) into the generator table. Started = the
/// output is off until the load ends (`arb_step`); Busy = a load already runs; Missing = no such file (or no drive /
/// not this map's image): nothing happens, no note (the caller shows "No file").
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn arb_start(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    usb: &mut UsbState,
    files: &mut FileState,
    slot: u8,
) -> files::arb::Start {
    if files.arb.active() {
        return files::arb::Start::Busy;
    }
    if !crate::acquire::scope_image(fpga) {
        return files::arb::Start::Missing; // no generator registers on this image
    }
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut usb.disk);
    files.arb.start(&mut drive, fpga, slot)
}

/// One pass of a running arbitrary-wave file load (one cluster). Ready = the table plays with the current GEN
/// settings (the output state before the selection is kept: off stays off); every failure ("Bad file",
/// "Busy", no master record) = the selection goes back (`arb_revert`: the previous shape with its output state again) and
/// the note (as the file saves: `file_result_note`).
#[cfg_attr(target_os = "none", optimize(size))] // flash-600: cold, slow zone
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn arb_step(
    store: Store<'_>,
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    kick: &mut dyn FnMut(),
    ms: u32,
) {
    use files::{FileResult, arb::ArbPass};
    let mut drive = store.drive(kick, &mut usb.disk);
    let note = match files.arb.poll(&mut drive, fpga, ms) {
        ArbPass::Pending => return,
        ArbPass::Ready => {
            let g = acq.app.gen_settings().gen();
            let on = acq.app.gen_settings().on;
            if acq.acquire.arb_finish(fpga, &mut files.arb, &g, on).is_ok() {
                if !on {
                    let _ = acq.acquire.set_gen(fpga, None); // the table stays loaded, the gen-off levels as before the selection
                }
                ui.redraw.request();
                return;
            }
            files.arb.abort();
            FileResult::BadFile
        }
        ArbPass::Failed(note) => note,
    };
    arb_revert(acq, fpga, true);
    file_result_note(ui, ms, note, files.arb.name());
    ui.redraw.request();
}

/// A fixed-row export (decode / Bode / FFT CSV) request or pass that ended: the SAVE line, the note, a redraw.
#[inline(never)]
pub(crate) fn export_end(o: Option<files::Outcome>, ui: &mut UiState, usb: &mut UsbState, ms: u32) {
    if let Some(o) = o {
        crate::console_cmd::push_save_line(usb.cdc_tx, &o);
        file_result_note(ui, ms, o.note, o.name);
        ui.redraw.request();
    }
}
