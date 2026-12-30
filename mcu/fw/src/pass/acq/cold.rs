//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use app::command::Command;

/// Edge of the take loop hold (app::loophold): it begins = the measurements of the last scope run
/// are dropped (`meas_last` stays None while held: the measure tick reads no run); it ends = the
/// first scope pass starts a run with the same setup at once and the stay is no gap between runs.
#[inline(never)]
pub(super) fn loop_hold_edge(
    step: app::loophold::HoldStep,
    take_loop: &mut app::take_loop::LoopRunner,
    app: &mut app::command::App,
) {
    match step {
        app::loophold::HoldStep::Begins => app.clear_meas(),
        app::loophold::HoldStep::Ends => take_loop.hold_ended(),
        app::loophold::HoldStep::Same => {}
    }
}

/// A clean phase scan (boot without a stored phase, Self-cal, PHASE SCAN, a Glitch check) is stored
/// for its configuration key (image id + build + image kind; debounced save; written only when
/// changed).
#[inline(never)]
pub(super) fn tasks_store_phase(
    acq: &mut AcqState,
    files: &mut FileState,
    scanned: settings::CapPhase,
    ms: u32,
) {
    let stored = Some(scanned);
    if files.saver.saved.phase != stored {
        files.saver.update(ms, |s| s.phase = stored);
    }
    acq.acquire.set_stored_phase(stored);
}

/// The end of Find (Measure > Decode > Setup of UART): the rate goes into the Baud item, the note
/// names it or says why there is none.
#[inline(never)]
pub(super) fn tasks_baud_found(
    fpga: &mut crate::Fpga,
    acq: &mut AcqState,
    ui: &mut UiState,
    end: Result<u8, scope_core::decode::baud_find::NotFound>,
    ms: u32,
) {
    use scope_core::decode::menu::{BAUDS, DecodeItem, Protocol};
    let options = acq.app.settings().decode();
    // the user chose another protocol since: its Baud item has another list
    if options.protocol != Protocol::Uart {
        return;
    }
    let end = end.map(|k| {
        let (app, mut ports) = acq.app_view(fpga);
        // this command has no error
        let _ = app.apply(Command::SetDecode(DecodeItem::Baud.put(options, k)), &mut ports);
        BAUDS[usize::from(k)]
    });
    ui.note.show(ms, ui::note::Message::BaudFind(end));
    ui.redraw.request();
}

/// A due restart (console REBOOT, the end of the unsafe drive): every file is ended before the
/// reset (`FileState::flush_now`).
#[inline(never)]
pub(super) fn tasks_reboot(hw: &Hw, disk: &mut usb_disk::Disk<'static>, files: &mut FileState) {
    let mut kick = hw.time().kick();
    // the reset follows: no end of a log to tell
    let _ = files.flush_now(&mut hw.store().drive(&mut kick, disk));
    crate::usb::reboot(&hw.gpiob, &mut kick);
}

/// The arm of a start that waits for the analog side, when it is due. Self-cal judges its
/// records after a wait of its own: its starts arm in the same pass.
#[inline(never)]
pub(super) fn tasks_arm(acq: &mut AcqState, fpga: &mut impl fpgamap::Bus) {
    let own_wait = acq.app.selfcal().active();
    let acquire::Acquire { engine, fw } = &mut acq.acquire;
    engine.arm_settled(fpga, &*fw, own_wait);
}

/// The Self-cal and autoset steps of `pass_tasks` (one of them runs), only while one is active.
#[inline(never)]
pub(super) fn tasks_steps(
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    hw: &mut Hw,
    ms: u32,
) {
    let ended = {
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
        let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
        let ended = app.selfcal_step(&mut ports, ms);
        if page.shown {
            ui.redraw.request();
        }
        ended
    };
    if let Some((note, done)) = ended {
        // Ended: Done stores the correction (the saver writes it), a failure keeps the stored one.
        let mut end = note;
        if let (true, Some(l)) = (done, acq.app.selfcal().last()) {
            store_correction(&mut files.saver, &ui.image, *l.model().current(), ms);
            // the inputs are open (Self-cal instruction) and the offsets fresh: the restart in
            // selfcal_end scans the capture phase; a clean result replaces the stored one
            // (take_scan). Not under a read-out or a running screenshot (scan_gate: Some = the
            // stored phase is kept; the correction is stored and the note as without a scan); a Go
            // preempts the take run.
            if scan_gate_now(app::scangate::ScanEntry::SelfCalDone, acq, &mut hw.fpga).is_none() {
                scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
                acq.acquire.engine.rescan_phase();
            }
            if !files.saver.has_store() {
                end = ui::selfcal_note::SelfCalNote::Unsaved;
            }
        }
        selfcal_end(ui, end, &files.saver.saved.selfcal, acq, hw);
        ui.redraw.request();
    }
    let stepped = {
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
        let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
        let hold = ui.readout.counter_hold();
        app.autoset_step(&mut ports, &mut ui.note, hold.last(), hold.changed_ms(), ms)
    };
    #[cfg(feature = "debug-cmds")]
    if let Some(look) = stepped {
        let last = ui.autoset_pass;
        ui.autoset_pass = Some(crate::pass::state::AutosetPass::after(last, look, ms));
    }
    if stepped.is_some() {
        ui.redraw.request();
    }
}
