//! SCPI link: `scpi_sync` / `scpi_apply` around each SCPI message (cold, slow flash by memory.x).
use crate::pass::selfcal::key_cancels_selfcal;
use crate::pass::state::{AcqState, UiState, app_view};
use crate::{acquire, instrument, ref_io, shadow};

/// The fw-only facts of the message about to execute / resume (scpi_apply follows each execute, so no op is pending
/// here), borrowed by the run's `Remote` next to the App: the App state (menu values, user Setup,
/// generator, mode, measurements, the shown acquisition) is read through the Remote, not copied. Into the Instrument go
/// only the DMM screen state, a cleared DMM plan and the read-out availability (3 fields). Status = the top bar's
/// (main_screen, draw_screen's `shown` setup).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn scpi_sync<'a>(
    i: &mut instrument::Instrument,
    ui: &mut UiState,
    app: &app::command::App,
    ac: &acquire::Acquire,
    shadow: &shadow::Shadow,
    decode: &'a fpgamap::decode_job::DecodeJob,
    fpga: &mut impl fpgamap::Bus,
) -> instrument::Facts<'a> {
    use app::scpi_tree::Status;
    let csv_busy = crate::readout::csv_held();
    let selfcal_running = app.selfcal().active();
    ui.remote_use = true; // timers: an SCPI message = shutdown activity
    i.dmm = ui.dmm_ui.remote_copy();
    let shown = app.acq_setup().unwrap_or(*app.user());
    let stopped = app.acq_setup().as_ref().is_some_and(|s| ac.engine.held(fpga, s));
    let mc = app::controls::menu_choices(app.settings(), shadow); // SCPI menu applies as the key path's
    instrument::Facts {
        // the calibrated level limit also before the first GEN entry (set_mode sets it only on entering GEN), so a
        // remote generator set in OSC mode or after ':MODe AG' in the same message clamps at the unit's limit.
        gen_cal: ac.gen_cal(),
        // a running self-cal or SCAL GAIN owns the acquisition (its own setups), so no record read-out then either; no
        // acquisition or a csv save between its take and pops = no read-out.
        screen_available: app.acq_setup().is_some() && !csv_busy && !selfcal_running,
        stopped,
        status: Status::of(
            stopped,
            shown.sweep == fpgamap::acq::Sweep::Single,
            shown.sweep == fpgamap::acq::Sweep::Auto,
            ac.engine.triggered(),
            shown.acq().roll(shown.sweep, shown.xy),
        ),
        // HEAD DATALEN: the points the next CHn? returns (a running roll record: its written part,; a cut
        // deep record: its written part,; TAKE_LEN / TAKE_START / TAKE_REF of the last take, read only for those)
        screen_len: fpgamap::window::SCREEN_POINTS
            - if app.acq_setup().is_some() {
                let (rec, roll) = (ac.engine.record(), shown.roll());
                let part = if roll && rec.stopped {
                    fpgamap::take::Partial::Whole
                } else {
                    fpgamap::take::read_part(&mut *fpga, &shown.acq(), roll)
                };
                let (skip, tail) = fpgamap::start::screen_cut(&shown, &rec, part);
                skip + tail
            } else {
                0
            },
        means: ac.engine.trig_means(),
        fft_on: mc.fft_on,
        fft_size: mc.fft_size,
        depth_override: shadow.depth(),
        seg: {
            let (count, index, time_clocks) =
                app.acq_setup().map_or((0, 0, 0), |s| ac.engine.segment_view(fpga, &s));
            instrument::SegFacts { count, index, time_clocks }
        },
        decode,
    }
}

/// After each execute / resume of a message: apply its ops (`scpi_apply`) and queue the error the apply reports.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn scpi_after(
    session: &mut scpi::ScpiSession<instrument::Instrument>,
    i: &mut instrument::Instrument,
    ui: &mut UiState,
    acq: &mut AcqState,
    stored: &Option<fpgamap::selfcal::Correction>,
    ref_io: &mut ref_io::RefIo,
    ms: u32,
    fpga: &mut impl fpgamap::Bus,
) {
    if let Some(e) = scpi_apply(i, ui, acq, stored, ref_io, ms, fpga) {
        session.push_error(e);
    }
    // a remote Gain / Phase / Delay query (no pair type chosen in the Measure menu) still needs the tone bin (App::tone_uhz)
    acq.app.set_pair_asked(i.pair_asked);
    // a `:DECode:DATA? p` of another list page: the event list's table moves to it (the job re-decodes; the query is asked again)
    if let Some(p) = i.decode_page.take() {
        let list_cursor = fpgamap::decode_table::Cursor {
            sel: u16::from(p) * fpgamap::decode_list::MAX_ENTRIES as u16,
        };
        ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(list_cursor));
    }
}

/// The message's ops in message order after an execute, each the way the key path does it (app::scpi_link::scpi_apply):
/// any op ends a running self-cal (Cancel, user setup back) or autoset like any key; self-cal through the menu action
/// (main loop `act`, same pass); DMM state back + its plan (`dmm::Session::remote_apply`).
pub(crate) fn scpi_apply(
    i: &mut instrument::Instrument,
    ui: &mut UiState,
    acq: &mut AcqState,
    stored: &Option<fpgamap::selfcal::Correction>,
    ref_io: &mut ref_io::RefIo,
    ms: u32,
    fpga: &mut impl fpgamap::Bus,
) -> Option<scpi::Error> {
    if !i.has_pending() {
        return None;
    }
    key_cancels_selfcal(acq, ui, stored, fpga);
    let mode_before = acq.app.mode();
    // autoset end, Mode, Trigger Center wait, menu values, Setup, generator, Run/Stop, Autoset (host-tested)
    let done = {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        // 8.x-REF Display = what is shown
        app::scpi_link::scpi_apply(app, &mut ports, i, |u| ref_io.sync_menu(u), ms)
    };
    let mut failed = done.failed;
    if acq.app.mode() != mode_before {
        ui.menu.close(); // like the Mode key (pass::keys), a menu does not follow `:MODe` to the next screen
    }
    // Manual burst triggers, after the message's generator op: one gen_mode[3] flip each (Burst + manual, output
    // on; the tree checked the mode, an output off here starts nothing)
    for _ in 0..done.gen_trigs {
        let fw = &mut acq.acquire.fw;
        fw.modrun.trigger(
            &mut *fpga,
            fw.gen_live.as_ref(),
            fw.arb.running(),
            &acq.app.gen_settings().modulation,
            ms,
        );
    }
    if done.selfcal {
        // a key act of this pass is not overwritten; the remote start then reports -200.
        if ui.act.is_none() {
            ui.act = Some(ui::menu::Act::SelfCal);
        } else {
            failed = failed.or(Some(scpi::Error::EXECUTION));
        }
    }
    if done.stop_note {
        crate::pass::notes::note_show(&mut ui.note, |n| n.stopped_applies_at_run(ms));
    }
    if done.dmm {
        // A plan replaces a queued one, as a DMM key does.
        ui.dmm_ui.remote_apply(i.dmm);
    }
    ui.redraw.request();
    failed
}
