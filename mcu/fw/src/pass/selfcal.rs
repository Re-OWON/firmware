//! Self-cal run state and passes.
use crate::pass::notes::{note_key_clears, note_show};
use crate::pass::state::{AcqState, UiState, app_view};

/// The run state lives in the app (app::selfcal); the fw keeps the hardware side (AppPorts), the
/// stored correction (settings file) and the notes.
pub(crate) use app::selfcal::SelfCalState;

/// A running self-cal, probe or gain measurement: busy, shows its bar, its passes are left out of the LOOP? maximum.
impl crate::task::Task for SelfCalState {
    fn busy(&self) -> bool {
        self.active()
    }
    fn progress(&self) -> Option<u8> {
        self.run().map(|r| r.model().percent()).or_else(|| self.gain().map(|g| g.percent()))
    }
    fn exempt(&self) -> bool {
        self.active()
    }
}

/// Any key (panel or console KEY) cancels a running Self-cal; the key is consumed, the stored correction stays
/// and the user's acquisition restarts. Returns whether a run was cancelled.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn key_cancels_selfcal(
    acq: &mut AcqState,
    ui: &mut UiState,
    stored: &Option<fpgamap::selfcal::Correction>,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    note_key_clears(&mut ui.note);
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    if !app.selfcal_key_cancel(&mut ports, stored) {
        return false;
    }
    selfcal_note(ui, "Cancel");
    ui.redraw.request();
    true
}

/// A console / recall restart ends a running Self-cal: the stored correction back in RAM
/// before the caller's restart, note Cancel. No run = no change.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn selfcal_cancel(
    bus: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    stored: &Option<fpgamap::selfcal::Correction>,
) {
    let (app, mut ports) = app_view!(acq, &mut *bus);
    if app.selfcal_cancel(&mut ports, stored) {
        selfcal_note(ui, "Cancel");
    }
}

/// After a run: the stored correction in force, the user's acquisition back, the note on the menu item.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn selfcal_end(
    ui: &mut UiState,
    note: &'static str,
    stored: &Option<fpgamap::selfcal::Correction>,
    acq: &mut AcqState,
    fpga: &mut impl fpgamap::Bus,
) {
    let (app, mut ports) = app_view!(acq, &mut *fpga);
    let _ = app.selfcal_end(&mut ports, stored);
    selfcal_note(ui, note);
}

/// Boot, once: the note "Self-cal needed" when the stored correction was measured on another FPGA build or fw arithmetic
/// (`settings::selfcal_check`; it stays in force). No note without this fw's image (its own panel shows).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn selfcal_boot_note(ui: &mut UiState, saved: &crate::settings_io::Saved, ms: u32) {
    let (true, Some(build)) = (ui.image.is_match(), ui.image.build) else {
        return;
    };
    if settings::selfcal_check(
        saved.selfcal.is_some(),
        saved.selfcal_on,
        settings::CalOn::now(ui.image.id, build),
    )
    .note()
    {
        note_show(&mut ui.note, |n| n.selfcal_needed(ms));
    }
}

/// Boot, once: the note "Calibration record bad - no trace" when the master record in the internal flash is erased or
/// damaged (`Cal::parse_master` refuses it): every start answers `Outcome::NoCal` then. Last of `boot_notes`, so
/// the error replaces a "Self-cal needed" hint and a settings note.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn cal_boot_note(ui: &mut UiState, acq: &AcqState, ms: u32) {
    if acq.acquire.master().is_none() {
        note_show(&mut ui.note, |n| n.cal_refused(ms));
    }
}

/// SYSTEM/TABLE.BIN as the boot or a restore left it: the System menu offers Restore while it differs or is missing.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // boot and one menu action = cold
pub(crate) fn table_state_set(acq: &mut AcqState, state: settings::table::State) {
    acq.app.set_table_restore(matches!(
        state,
        settings::table::State::Differs | settings::table::State::Missing
    ));
}

/// Boot, once: the start notes in the order that decides which one stays on the one note line (the last call wins):
/// Self-cal needed (a hint), then TABLE.BIN differs / missing (a hint), then the settings note, then the calibration
/// record note (no trace at all); so every red note replaces the TABLE.BIN note.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn boot_notes(
    ui: &mut UiState,
    acq: &mut AcqState,
    files: &crate::pass::state::FileState,
    ms: u32,
) {
    let saver = &files.saver;
    table_state_set(acq, files.calib.table);
    selfcal_boot_note(ui, &saver.saved, ms);
    match files.calib.table {
        settings::table::State::Differs => note_show(&mut ui.note, |n| n.table_changed(ms, false)),
        settings::table::State::Missing => note_show(&mut ui.note, |n| n.table_changed(ms, true)),
        settings::table::State::Equal | settings::table::State::NoVolume => {}
    }
    // `Opened::fallback`: lost, other format, no drive, drive not usable; None when the saved settings loaded or the file is new
    if let Some(why) = saver.opened.fallback() {
        note_show(&mut ui.note, |n| n.settings_fallback(ms, why));
    }
    cal_boot_note(ui, acq, ms);
}

/// Console SCAL line `note=`: "Running" while the item box holds it, else the end tag of the note line ("-" = none).
pub(crate) fn selfcal_tag(ui: &UiState) -> &'static str {
    let tag = ui.note.tag();
    ui.menu.note(ui::menu::Act::SelfCal).unwrap_or(if tag.is_empty() { "-" } else { tag })
}

/// The run's end on the note line in plain words (until the next key); the item box keeps only its state, so the
/// "Running" note goes. The short tag stays readable on the console SCAL line (`Note::tag`).
pub(crate) fn selfcal_note(ui: &mut UiState, tag: &'static str) {
    ui.menu.clear_note(ui::menu::Act::SelfCal);
    note_show(&mut ui.note, |n| {
        n.selfcal_result(0, tag);
    });
}
