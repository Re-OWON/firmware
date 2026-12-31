//! Self-cal run state and passes.
use crate::Hw;
use crate::pass::screen::ScanPage;
use crate::pass::state::{AcqState, UiState};
use ui::selfcal_note::SelfCalNote;

/// The run state lives in the app (app::selfcal); the fw keeps the hardware side (AppPorts), the
/// stored correction (settings file) and the notes.
pub(crate) use app::selfcal::SelfCalState;
use ui::note::Message;

/// A running self-cal, probe or gain measurement: busy, shows its bar, its passes are left out of
/// the LOOP? maximum.
impl crate::task::Task for SelfCalState {
    fn busy(&self) -> bool {
        self.active()
    }
    fn progress(&self) -> Option<u8> {
        self.run().map(|r| r.model().percent()).or_else(|| self.gain_percent())
    }
    fn exempt(&self) -> bool {
        self.active()
    }
}

/// What ends a running Self-cal through `selfcal_cancel`.
pub(crate) enum CancelCause<'a> {
    /// Any key (panel or console KEY): the key is consumed, the note line is cleared first. The
    /// restart of the user's acquisition shows the page of a capture phase scan (`ScanPage`).
    Key { dma: &'a mut crate::dma::Dma, clock: crate::clock::Clock },
    /// A console / recall restart: the caller restarts the acquisition itself.
    Restart,
}

/// Ends a running Self-cal: the stored correction back in RAM, note Cancel; a key also restarts the
/// user's acquisition (`App::selfcal_key_cancel`). No run = no change. Returns whether a run was
/// cancelled.
pub(crate) fn selfcal_cancel(
    bus: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    stored: &Option<scope_core::selfcal::Correction>,
    cause: CancelCause,
) -> bool {
    let key = matches!(cause, CancelCause::Key { .. });
    if key {
        ui.note.clear();
    }
    let cancelled = match cause {
        CancelCause::Key { dma, clock } => {
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, dma, clock);
            let (app, mut ports) = acq.app_view_paged(&mut *bus, &mut page);
            // a shown page is a cancel: the live screen is requested below
            app.selfcal_key_cancel(&mut ports, stored)
        }
        CancelCause::Restart => {
            let (app, mut ports) = acq.app_view(&mut *bus);
            app.selfcal_cancel(&mut ports, stored)
        }
    };
    if cancelled {
        selfcal_note(ui, SelfCalNote::Cancelled);
        if key {
            ui.redraw.request();
        }
    }
    cancelled
}

/// After a run: the stored correction in force, the user's acquisition back, the note on the menu
/// item. The caller requests the live screen.
pub(crate) fn selfcal_end(
    ui: &mut UiState,
    end: SelfCalNote,
    stored: &Option<scope_core::selfcal::Correction>,
    acq: &mut AcqState,
    hw: &mut Hw,
) {
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    // The outcome is the refusal held in the start note (command_tests/scope_key.rs, refused start
    // = `CalibrationBad`): the run's note, then the refusal over it.
    let _ = app.selfcal_end(&mut ports, stored);
    selfcal_note(ui, end);
    acq.app.show_start_note(&mut ui.note, 0);
}

/// The image and arithmetic a correction measured now belongs to: stored with it and compared at
/// boot. None: not the image of this fw.
pub(crate) fn measured_on(image: &fpgamap::image::Loaded) -> Option<settings::CalOn> {
    match image.v3() {
        Some((_, build)) if image.is_match() => Some(settings::CalOn::now(image.id(), build)),
        _ => None,
    }
}

/// Store the correction of a Self-cal that ended well (the saver writes it).
pub(crate) fn store_correction(
    saver: &mut crate::settings_io::Saver,
    image: &fpgamap::image::Loaded,
    correction: scope_core::selfcal::Correction,
    ms: u32,
) {
    saver.update(ms, |s| s.set_selfcal(correction, measured_on(image)));
}

/// Boot, once: the note "Self-cal needed" when the stored correction was measured on another FPGA
/// build or fw arithmetic (`settings::selfcal_check`; it stays in force). No note without this fw's
/// image (its own panel shows).
#[inline(never)]
pub(crate) fn selfcal_boot_note(ui: &mut UiState, saved: &crate::settings_io::Saved, ms: u32) {
    let Some(now) = measured_on(&ui.image) else {
        return;
    };
    if settings::selfcal_check(saved.selfcal.is_some(), saved.selfcal_on, now).note() {
        ui.note.show(ms, Message::SelfCalNeeded);
    }
}

/// Boot, once: the note "Calibration record bad - no trace" when the master record in the internal
/// flash is erased or damaged (`Cal::parse_master` refuses it): every start answers
/// `Outcome::NoCal` then. Last of `boot_notes`, so the error replaces a "Self-cal needed" hint and
/// a settings note.
#[inline(never)]
pub(crate) fn cal_boot_note(ui: &mut UiState, acq: &AcqState, ms: u32) {
    if acq.acquire.master().is_none() {
        ui.note.show(ms, Message::CalibrationBad);
    }
}

/// SYSTEM/TABLE.BIN as the boot or a restore left it: the System menu offers Restore while it
/// differs or is missing.
#[inline(never)]
pub(crate) fn table_state_set(acq: &mut AcqState, state: settings::table::State) {
    acq.app.set_table_restore(matches!(
        state,
        settings::table::State::Differs | settings::table::State::Missing
    ));
}

/// Boot, once: the start notes in the order that decides which one stays on the one note line (the
/// last call wins): Self-cal needed (a hint), then TABLE.BIN differs / missing (a hint), then the
/// settings note, then the calibration record note (no trace at all); so every red note replaces
/// the TABLE.BIN note.
#[inline(never)]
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
        settings::table::State::Differs => _ = ui.note.show(ms, Message::TableChanged),
        settings::table::State::Missing => _ = ui.note.show(ms, Message::TableMissing),
        settings::table::State::Equal | settings::table::State::NoVolume => {}
    }
    // `Opened::fallback`: lost, other format, no drive, drive full or not usable; None when the
    // saved settings loaded or the file is new
    if let Some(why) = saver.opened.fallback() {
        ui.note.show(ms, Message::Settings(why));
    }
    cal_boot_note(ui, acq, ms);
}

/// The run's end on the note line in plain words (until the next key); the item box keeps only its
/// state, so the "Running" note goes. The short tag stays readable on the console SCAL line
/// (`Note::tag`).
pub(crate) fn selfcal_note(ui: &mut UiState, end: SelfCalNote) {
    ui.menu.clear_note(ui::menu::Act::SelfCal);
    ui.note.show(0, Message::SelfCal(end));
}
