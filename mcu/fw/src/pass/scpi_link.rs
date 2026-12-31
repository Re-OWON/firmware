//! SCPI link: `remote_facts` / `apply_ops` around each SCPI message (cold, slow flash by memory.x).
use crate::Hw;
use crate::instrument::{self, Facts};
use crate::pass::screen::ScanPage;
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::state::{AcqState, FileState, UiState, UsbState};
use app::scpi_tree::Status;
use app::timers::Limits;
use core::cell::LazyCell;

/// The start of a message or of its resumed run (apply_ops follows each run, so no op is pending
/// here): the DMM screen state goes into the Instrument, and the run's `Remote` gets the fw-only
/// facts, read when a handler first asks. What the App holds is read through the Remote.
pub(crate) fn remote_facts<'a, B: fpgamap::Bus>(
    i: &mut instrument::Instrument,
    ui: &mut UiState,
    acq: &'a AcqState,
    fpga: &'a mut B,
) -> LazyCell<Facts<'a>, impl FnOnce() -> Facts<'a> + use<'a, B>> {
    ui.remote_use = true; // timers: an SCPI message = shutdown activity
    i.dmm = ui.dmm_ui.remote_copy();
    LazyCell::new(move || read_facts(acq, fpga))
}

/// Status = the top bar's (main_screen, draw_screen's `shown` setup).
#[inline(never)]
fn read_facts<'a>(acq: &'a AcqState, fpga: &mut impl fpgamap::Bus) -> Facts<'a> {
    let (app, engine) = (&acq.app, &acq.acquire.engine);
    let setup = app.acq_setup();
    let shown = setup.unwrap_or(*app.user());
    let held = setup.as_ref().is_some_and(|s| engine.held(fpga, s));
    // a RUN in the wait of a stop has a stop to take back
    let stopping = acq.stop_waits();
    let stopped = held || stopping;
    Facts {
        // the calibrated level limit also before the first GEN entry (set_mode sets it only on
        // entering GEN), so a remote generator set in OSC mode or after ':MODe AG' in the same
        // message clamps at the unit's limit.
        gen_cal: acq.acquire.gen_cal(),
        // a running self-cal or SCAL GAIN owns the acquisition (its own setups), so no record
        // read-out then either; no acquisition or a csv save between its take and pops = no
        // read-out.
        screen_available: setup.is_some()
            && !acq.acquire.readout().is_held(scope_core::readout::Holder::Csv)
            && !app.selfcal().active(),
        stopped,
        stopping,
        record_split: engine.record().split,
        record_view: engine.record().view,
        status: Status::of(scope_core::instrument::StatusFacts {
            stopped: held, // as the box on the screen: STOP once the stop is written
            single: shown.sweep == scope_core::acq::Sweep::Single,
            auto_sweep: shown.sweep == scope_core::acq::Sweep::Auto,
            triggered: engine.triggered(),
            roll: shown.acq().roll(shown.sweep, shown.xy),
        }),
        // HEAD DATALEN: the points the next CHn? returns (a roll record: its written part; a cut
        // deep record: its written part; TAKE_LEN / TAKE_START / TAKE_REF of the last take, read
        // only for those). Before the first picture of a held record they are those of the nominal
        // place of its trace: a host asks HEAD? again after CHn?
        screen_len: scope_core::window::SCREEN_POINTS
            - if setup.is_some() {
                let rec = engine.record();
                let part = fpgamap::take::read_part(
                    &mut *fpga,
                    &shown.record_acq(rec.split),
                    shown.roll(),
                );
                let trace = if held { acq.take_run.held_trace(&shown, &rec) } else { None };
                let (skip, tail) = scope_core::setup::screen_cut(&shown, &rec, part, trace);
                skip + tail
            } else {
                0
            },
        means: engine.trig_means(),
        fft: acq.take_run.fft_view_cfg().unwrap_or_default(),
        fft_drawn: acq
            .take_run
            .has_spectrum()
            .then(|| acq.take_run.drawn_view(app.acq_setup().as_ref().unwrap_or(app.user())))
            .filter(|(v, _)| acq.take_run.fft_too_large(v.source).is_none()),
        fft_traces: acq.take_run.fft_traces(),
        depth_override: acq.take_run.depth(),
        seg: {
            let v = setup.map_or_else(Default::default, |s| engine.segment_view(fpga, &s));
            instrument::SegFacts { count: v.count, index: v.index, time_clocks: v.time_clocks }
        },
        record_gen: engine.record().gen,
        record_stopped: engine.record().stopped,
        decode: &*acq.decode,
        math: setup.as_ref().and_then(|s| acq.math_take(s)),
    }
}

/// After each execute / resume of a message: apply its ops (`apply_ops`) and queue the error the
/// apply reports.
pub(crate) fn scpi_after(
    usb: &mut UsbState,
    ui: &mut UiState,
    acq: &mut AcqState,
    files: &mut FileState,
    ms: u32,
    hw: &mut Hw,
) {
    if let Some(e) = apply_ops(&mut usb.instrument, ui, acq, files, ms, hw) {
        usb.scpi.push_error(e);
    }
}

/// The message's ops in message order after an execute, each the way the key path does it
/// (app::scpi_link::apply_ops): any op ends a running self-cal (Cancel, user setup back) or autoset
/// like any key; self-cal through the menu action (main loop `act`, same pass); DMM state back +
/// its plan (`dmm::Session::remote_apply`).
pub(crate) fn apply_ops(
    i: &mut instrument::Instrument,
    ui: &mut UiState,
    acq: &mut AcqState,
    files: &mut FileState,
    ms: u32,
    hw: &mut Hw,
) -> Option<scpi::Error> {
    if !i.has_pending() {
        return None;
    }
    let Hw { fpga, dma, clock, .. } = hw;
    let cause = CancelCause::Key { dma: &mut *dma, clock: *clock };
    selfcal_cancel(fpga, acq, ui, &files.saver.saved.selfcal, cause);
    let mode_before = acq.app.mode();
    let limits_before = Limits::chosen(acq.app.settings());
    // autoset end, Mode, Trigger Center wait, menu values, Setup, generator, Run/Stop, Autoset
    // (host-tested)
    let done = {
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, dma, *clock);
        let (app, mut ports) = acq.app_view_paged(&mut *fpga, &mut page);
        // Reference Display = what is shown
        let synced = |u: &_| files.ref_io.sync_menu(u);
        app::scpi_link::apply_ops(app, &mut ports, &mut ui.menu, i, synced, ms)
    };
    let mut failed = done.failed;
    ui.timers.remote_choices(ms, limits_before, Limits::chosen(acq.app.settings()));
    if acq.app.mode() != mode_before {
        // like the Mode key (pass::keys), a menu does not follow `:MODe` to the next screen
        ui.menu.close();
    }
    // Manual burst triggers, after the message's generator op: one gen_mode[3] flip each (Burst +
    // manual, output on; the tree checked the mode, an output off here starts nothing)
    for _ in 0..done.gen_trigs {
        acq.acquire.modulation_trigger(&mut *fpga, acq.app.gen_settings().modulation());
    }
    if done.selfcal {
        // a key act of this pass is not overwritten; the remote start then reports -200.
        if ui.act.is_none() {
            ui.act = Some(ui::menu::Act::SelfCal);
        } else {
            failed = failed.or(Some(scpi::Error::EXECUTION));
        }
    }
    if let Some(message) = done.start_note {
        ui.note.show(ms, message);
    }
    if done.dmm {
        // A plan replaces a queued one, as a DMM key does.
        ui.dmm_ui.remote_apply(i.dmm);
    }
    ui.redraw.request();
    failed
}
