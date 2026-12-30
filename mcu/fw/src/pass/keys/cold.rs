//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::pass::selfcal::selfcal_note;
use settings::Slot;
use ui::selfcal_note::SelfCalNote;

/// Cold (mcu/fw/memory.x): runs once per accepted key press, never every pass. One key press, the
/// panel's and the console's alike (a console key = a panel key by construction): `acts` false =
/// the press only woke the backlight (event Ignored, `KeyNote::Wake`); else `menu_key`, the menu's
/// `Do` act queued in `ui.act`, then Reference > Target / Display. Returns the event, the console
/// note and whether a file read / REF upload ran (the LOOP? exempt flag), and what the app did
/// beyond the menu (`KeyDid`, for the console reply).
pub(crate) fn key_press(
    hw: &mut Hw,
    w: &mut Work<'_>,
    press: app::keyrep::Press,
    acts: bool,
    ms: u32,
) -> (ui::menu::Event, KeyNote, bool, app::command::KeyDid) {
    // a press in the pass of a queued menu action (the slot empties later in the pass) only wakes
    let (event, note, did) = if acts && w.ui.act.is_none() {
        let (event, did) = menu_key(hw, w, press, ms);
        (event, KeyNote::None, did)
    } else {
        (ui::menu::Event::Ignored, KeyNote::Wake, NOT_DID)
    };
    let Work { acq, ui, usb, files, .. } = w;
    if let ui::menu::Event::Do(a) = event {
        ui.act = Some(a);
    }
    let Io { fpga, time, store, .. } = hw.io();
    let mut kick = time.kick();
    let mut drive = store.drive_on_event(&mut kick, &mut usb.disk);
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

/// One accepted key press (`pass_keys` took it from the key events). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per press and repeat); the architecture gate keeps every main-loop
/// pass_* function hot.
#[inline(never)]
pub(super) fn keys_press_run(hw: &mut Hw, w: &mut Work<'_>, press: app::keyrep::Press, ms: u32) {
    // a key during a Self-cal run only cancels it (consumed).
    let cause = CancelCause::Key { dma: &mut hw.dma, clock: hw.clock };
    if selfcal_cancel(&mut hw.fpga, w.acq, w.ui, &w.files.saver.saved.selfcal, cause) {
        return;
    }
    let exempt = key_press(hw, w, press, true, ms).2;
    w.pending.loop_exempt |= exempt;
}

/// One menu action (`pass_menu_act` took it from `ui.act`). Not named pass_*: it is cold
/// (mcu/fw/memory.x, runs once per action); the architecture gate keeps every main-loop pass_*
/// function hot.
#[inline(never)]
pub(super) fn menu_act_run(
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    ms: u32,
    a: ui::menu::Act,
) {
    let Work { acq, ui, usb, files, pending } = &mut *w;
    // Save -> Setting (Save = current into the Target slot, Call = recall it), Default / Factory
    // setting (manual 'Save Settings', 'System'); then the debounced write of whatever changed.
    // The Shot key = Save -> File -> Save with Type Image, whatever File Type is set: the same
    // guards, notes and image branch below.
    let shot_key = a == ui::menu::Act::SaveImage;
    let a = if shot_key { ui::menu::Act::SaveFile } else { a };
    // a power-off during a FAT/root erase+program loses the volume -> no act that writes the drive
    // below the flash floor (app::low_battery::flash_floor, BAT FORCE applied). Unlike RAMLOADGO an
    // unreadable ADC does not block a save.
    let refusal = app::save_guard::save_refusal(
        a.writes_drive(),
        || hw.battery_source(power.battery_force).mv(),
        app::save_guard::HostUse {
            unprotected: usb.disk.is_unprotected(),
            wrote_ms: usb.host_write_ms,
        },
        ms,
        SAVE_AFTER_HOST_WRITE_MS,
    );
    if let Some(why) = refusal {
        // the note line texts; the item box keeps only state
        let message = match why {
            app::save_guard::SaveRefusal::BatteryLow => Message::BatteryLow,
            app::save_guard::SaveRefusal::HostWriting => Message::UsbHostWriting,
            app::save_guard::SaveRefusal::Unprotected => Message::DriveUnprotected,
        };
        ui.note.show(ms, message);
        // a refused act does nothing else: `setting_act` and `list_act` below also run acts that
        // write the drive without an arm in the chain
        return;
    }
    if a == ui::menu::Act::SelfCal {
        // Self-cal (HDS300 manual 'Automatic Correction', inputs idle): from no correction, step by
        // step. a running autoset ends; inputs idle: the own generator output (test wire loop) off
        // too; the run replaces the last end (no stale end text while running).
        let started = {
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
            let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
            app.selfcal_begin(&mut ports, ms)
        };
        match started {
            Ok(()) => ui.menu.set_selfcal_running(),
            // refused before anything changed
            Err(note @ SelfCalNote::NoCalibration) => selfcal_note(ui, note),
            // the first step did not start -> the stored correction back in RAM (not ZERO)
            Err(note) => selfcal_end(ui, note, &files.saver.saved.selfcal, acq, hw),
        }
        ui.redraw.request();
    } else if a == ui::menu::Act::Unsafe {
        if usb.disk.busy() {
            ui.menu.set_note(a, "Busy");
        } else if usb.disk.is_unprotected() {
            pending.reboot_at = Some(hw.clock.now_cycles());
        } else {
            unsafe_drive_begin(hw, acq, ui, usb, files, ms);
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

/// System > System > Unsafe drive (confirmed): the files are ended as before a power-off, then the
/// PC sees the drive detach and attach again, now without a guard, and the scope keeps off it until
/// the restart (`usb_disk::Disk::serve_unprotected`). A mode of the running app, not a restart into
/// one: the start would have to leave out each file it opens, and no restart = none to count.
#[inline(never)]
fn unsafe_drive_begin(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let mut kick = hw.time().kick();
    let log_end = files.flush_now(&mut hw.store().drive(&mut kick, &mut usb.disk));
    crate::usb::reattach(&hw.gpiob, &mut kick, || usb.disk.serve_unprotected());
    if let Some((note, source)) = log_end {
        crate::pass::files::log_end(acq, ui, source, note, ms);
    }
    // last: it replaces the note of the log's end
    ui.note.show(ms, Message::DriveUnprotected);
    ui.redraw.request();
}

/// System page 2 Restore (confirmed): SYSTEM/TABLE.BIN written again from this scope's calibration
/// (`drive::restore_table` lends the drive, arms the guard again and tells the PC). The note line
/// gives the end; a drive that is not free is the usual "Busy - retry".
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
pub(super) fn file_act(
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
        match screenshot_flash(&mut glass, &state, &mut files.exports.shot) {
            Ok(_) => shot_mark(&mut files.shot_from_key, shot_key),
            Err(refused) => {
                // refused: a save still removes its failed file, or the read-out refuses the claim;
                // or a failed band push left the glass part old (no true picture to save)
                ui.menu.set_note(
                    a,
                    match refused {
                        ShotRefused::Busy => "Busy",
                        ShotRefused::GlassCut => "Draw failed",
                    },
                );
                ui.redraw.request();
            }
        }
    } else {
        let ch = scope_core::channel::ChannelId::of(
            acq.app.settings().get(ui::menu::Setting::FileSource) != 0,
        );
        let number = acq.app.settings().get(ui::menu::Setting::FileNumber);
        let probe = acq.app.settings().probe(ch);
        if acq.acquire.readout().refusing(scope_core::readout::Holder::Csv)
            == Some(scope_core::readout::Holder::Screen)
        {
            // SCPI read-out: a CHn? query holds the read-out path (at most the take's
            // Acq::ready_deadline_ms)
            ui.menu.set_note(a, "Busy");
            ui.redraw.request();
        } else if let Some(o) = {
            // the key preempts a take run (the loop is on by default; a host read-out reports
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
                    meas: acq.app.meas_last()[ch.index()],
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

/// Decode event list acts of `menu_act_run` (Act::List*, Act::DecodeExport, Act::BaudFind): the
/// arrows move the table cursor within the done page's total, the jump puts the selected frame in
/// the screen centre
/// (App::list_jump). Its own frame; no done page = the key is ignored.
#[inline(never)]
pub(crate) fn list_act(hw: &mut Hw, w: &mut Work<'_>, ms: u32, a: ui::menu::Act) {
    use scope_core::decode::baud_find::NotFound;
    use scope_core::decode::table::Move;
    use ui::menu::Act;
    let Work { acq, ui, usb, files, .. } = w;
    if a == Act::DecodeExport {
        // the file text comes from the job's pages (files::decode_csv); a note at once only when it
        // cannot start
        let options = acq.app.settings().decode();
        let split = acq.acquire.engine.record().split;
        let shown = acq.app.acq_setup().as_ref().map(|s| (s, split));
        let o = files.exports.decode_csv.request(acq.decode, options, shown, ms);
        super::super::files::export_end(o, ui, usb.cdc_tx, ms);
        ui.redraw.request();
        return;
    }
    if a == Act::BaudFind {
        let source = files.log.source();
        if files.log.logging() && matches!(source, files::logger::LogSource::Decode { .. }) {
            ui.note.show(ms, ui::note::Message::BaudFind(Err(NotFound::DecodeLog)));
            ui.redraw.request();
        } else {
            acq.decode.find_baud(ms); // `tasks_baud_found` ends it
        }
        return;
    }
    if a == Act::BodeExport {
        let o = files.exports.bode_csv.request(acq.app.bode(), acq.take_run.hold(), ms);
        super::super::files::export_end(o, ui, usb.cdc_tx, ms);
        ui.redraw.request();
        return;
    }
    let cursor = ui.menu.list_cursor();
    let Some(p) = acq.decode.page() else { return };
    let to = match a {
        Act::ListUp => cursor.moved(Move::Up, p.total),
        Act::ListDown => cursor.moved(Move::Down, p.total),
        Act::ListPageUp => cursor.moved(Move::PageUp, p.total),
        Act::ListPageDown => cursor.moved(Move::PageDown, p.total),
        Act::ListNextFault => cursor.next_fault(&p),
        Act::ListJump => {
            if let Some(sample) = cursor.entry(p.first, p.entries).map(|e| p.offset + e.start) {
                // a running record restarts: the page of a capture phase scan first
                let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
                let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
                let _ = app.list_jump(&mut ports, sample); // the redraw below shows the live screen
            }
            cursor
        }
        // the dispatcher passes all acts
        _ => return,
    };
    ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(to));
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
    let target = usize::from(acq.app.settings().get(ui::menu::Setting::SaveSlot));
    let slot = Slot::ALL[target.min(settings::SLOTS - 1)];
    let now = acq.app.saved_state();
    // S1..S8 live on the drive (Saver::slot_op / load_slot); a refusal shows its note.
    let load = match a {
        ui::menu::Act::SaveSetting => {
            if files.saver.slot_op(settings_io::SlotOp::Put(slot, now), ms) {
                // The note line follows with the saver's result (`slot_end_note`)
                ui.menu.set_note(a, "Saving");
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
            match files.saver.load_slot(slot, &mut store.drive_on_event(&mut kick, &mut usb.disk)) {
                Ok(Some(st)) => Some(st),
                Ok(None) => {
                    ui.note.show(ms, Message::SettingEmpty(slot.index()));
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
            ui.note.show(ms, Message::SettingRecalled(slot.index()));
        }
        let io = BandHw { fpga, dma, clock: time.clock };
        recall_setup(acq, ui, files, &st, io, ms);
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

#[cfg(test)]
mod refusal_tests;
