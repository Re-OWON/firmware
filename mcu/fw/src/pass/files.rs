//! Main-loop pass of the files owner.
use crate::Hw;
use crate::pass::keys::{log_mode, log_note};
use crate::pass::notes::{file_result_note, note_expire, shot_advance};
use crate::pass::state::{AcqState, FileState, Io, POWER_OFF_MS, UiState, UsbState, Work};
use crate::settings_io::SlotEnd;
use files::refs::RefIo;
use ui::note::{FileResult, Message};

mod cold;
pub(crate) use cold::log_end;
use cold::{arb_revert, files_body};
#[cfg(test)]
mod arb_error_tests;
#[cfg(test)]
mod slot_end_tests;

/// The main-loop pass of the files owner, the hot part (fast flash): the running settings are
/// noted, then the pass returns at once when no file work waits (no request, nothing running, no
/// debounced settings write due, REF band as shown); the body (`files_body`, cold flash with the
/// helpers below) runs only then.
#[inline(never)]
pub(crate) fn pass_files(hw: &mut Hw, w: &mut Work<'_>, ms: u32) {
    w.files.saver.follow(&mut w.acq.app, ms);
    if w.usb.disk.take_host_write() {
        // a copied ARB<n>.CSV: the Type keys step from the shown slot again, also while idle
        w.acq.app.drive_changed();
    }
    if !files_idle(w) {
        files_body(hw, w, ms);
    }
    // the mirror for the GEN edits (settings-only edits wait for a file load, not a built-in
    // render) and the modulation
    w.acq.acquire.arb_link().set_feed(w.files.arb.table_feed());
    note_expire(&mut w.ui.note, ms); // a timed note line goes after its 3 s / 5 s
}

/// No file work waits: nothing for `files_body`. Mask without a band to show counts as idle, a
/// paused one as off.
#[inline(always)] // part of the hot stub
fn files_idle(w: &mut Work<'_>) -> bool {
    let Work { acq, usb, files, .. } = w;
    let band = files.ref_io.shown().band();
    let hold = acq.take_run.hold();
    let band_quiet = if hold.mask_runs() {
        band.settled() || hold.mask_ref_lane().is_none()
    } else {
        band == ui::refs::Band::None
    };
    !acq.acquire.arb_link().pending()
        && !files.ref_io.save_waiting()
        && files.ref_io.view_followed(&acq.take_run)
        && band_quiet
        && files.saver.quiet(usb.disk.blocks_written())
        && files.exports.idle()
        && files.log.idle()
        && !files.arb.active()
}

/// The note of a finished slot change: "Saved to S<n>" only when the saver wrote the slot, else the
/// write error (the item box's "Saving" goes either way).
#[inline(never)]
fn slot_end_note(ui: &mut UiState, files: &mut FileState, ms: u32) {
    let Some(end) = files.saver.take_slot_end() else {
        return;
    };
    ui.menu.clear_note(ui::menu::Act::SaveSetting);
    let message = match end {
        SlotEnd::Saved(slot) => Message::SettingSaved(slot.index()),
        SlotEnd::NotSaved => Message::File(FileResult::WriteError, ""),
        SlotEnd::NotErased => Message::SettingsNotErased,
    };
    ui.note.show(ms, message);
    ui.redraw.request();
}

/// An FPGA reload ends a running arbitrary-wave file load like an abort: the generator table
/// restarts with the new configuration, so what the load wrote is not a whole table. The load
/// failure's way out: the selection goes back (the previous shape with its output state again) and
/// the note "Bad file". No file load running: nothing. A built-in table render needs no handling
/// here: the fresh configuration has the generator off (`Start::ImageLoaded` = `App::gen_off` =
/// `set_gen(None)`), which ends the render at the next pass before it writes another table word;
/// the next `GEN` line renders the table anew.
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
    arb_revert(acq, fpga, ui, cold::RevertWrite::Replay, scpi::Error::MASS_STORAGE);
    file_result_note(ui, ms, files::FileResult::BadFile, Some(files.arb.name()));
    ui.redraw.request();
}

/// Entry point (Gen > Type ARB<n>, called by `arb_requests`): load ARB<slot>.CSV (slot 1..8) into
/// the generator table. Started = the load runs (`arb_step`; the output is off from its first table
/// write to its end); Busy = a load already runs; Missing = no such file (or no drive): nothing
/// happens, no note (the caller shows "No file"); NoGenerator = not this map's image (the caller
/// shows "Not clean image").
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

/// A file save (screenshot, CSV, a fixed-row export) that ended, at its request or in a pass: the
/// SAVE line, the note, a redraw.
pub(crate) fn export_end(
    o: &files::Outcome,
    ui: &mut UiState,
    tx: &mut crate::cdc_tx::TxQueue,
    ms: u32,
) {
    crate::console_cmd::push_save_line(tx, o);
    file_result_note(ui, ms, o.note, Some(o.name));
    ui.redraw.request();
}
