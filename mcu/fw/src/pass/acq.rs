//! Acquisition owner: the take loop's FFT take and hold edge, the start after an image load,
//! `pass_timed` (generator modulation, menu timeout, loop hold) and `pass_tasks` (Trigger Center,
//! Self-cal, autoset, scanned phase, restart).
use crate::pass::keys::trigger_centre_pending;
use crate::pass::screen::ScanPage;
use crate::pass::selfcal::{selfcal_end, store_correction};
use crate::pass::state::{AcqState, FileState, Mode, Pass, UiState, Work};
use crate::pass::take_run::{scan_gate_now, scan_preempt};
use crate::{Hw, acquire};
use files::refs::RefIo;

mod cold;
use cold::{tasks_arm, tasks_reboot, tasks_steps, tasks_store_phase};

/// The take loop's FFT: its mode's (`SHADOW LOOP FFT ..`, wins), else the take of an on FFT view
/// (`FFT 1`, scope_core::fft::view_take; None while the view's source channel is off or the shown
/// record is shorter than the take); loop off = None. A run's start reads it anew: the run that
/// ended in the same pass flipped the channel of a CH1+CH2 view (`scope_core::fft::Source::Both`).
#[inline(never)]
pub(crate) fn loop_fft_take(acq: &AcqState) -> Option<scope_core::fft::FftRequest> {
    match acq.take_loop.mode() {
        scope_core::take_loop_args::TakeLoop::On(f) => f.or_else(|| {
            let setup = acq.app.acq_setup().as_ref();
            let on = setup.map_or([true; 2], |s| [s.ch[0].on, s.ch[1].on]);
            let record = setup.map(|s| s.depth.samples());
            scope_core::fft::view_take(acq.take_run.fft_view_cfg(), on, record)
        }),
        scope_core::take_loop_args::TakeLoop::Off => None,
    }
}

/// Edge of the take loop hold (app::loophold): it begins = the measurements of the last scope run
/// are dropped (`meas_last` stays None while held: the measure tick reads no run); it ends = the
/// first scope pass starts a run with the same setup at once and the stay is no gap between runs.
#[inline(never)]
pub(crate) fn loop_hold_edge(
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

/// An FPGA image is loaded (boot: `fresh` = true, the power-up configuration; console RELOAD:
/// Loaded = fresh, else the image that answered before). `fresh` = the REF layer starts empty; then
/// the application's `Start::ImageLoaded` (measure results and a running autoset go, generator off
/// on a fresh configuration, start with the user Setup). A phase scan holds the main loop for
/// seconds: its page goes on the glass first, after the generator-off writes. The one "image
/// loaded" sequence.
pub(crate) fn image_loaded_start(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    ref_io: &mut RefIo,
    fresh: bool,
) -> acquire::Outcome {
    let fpga = &mut hw.fpga;
    if fresh {
        let w = ref_io.image_loaded(fpga, acq.app.settings());
        acq.app.apply_ref_menu(w);
    }
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(fpga, &mut page);
    app.start(app::command::Start::ImageLoaded { fresh }, &mut ports)
}

#[inline(never)]
pub(crate) fn pass_timed(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    ref_io: &mut RefIo,
    ms: u32,
) {
    acq.acquire.modulation_pass(fpga, acq.app.gen_settings().modulation());
    if ui.menu.tick(acq.app.settings(), ms) {
        ref_io.menu_closed(); // a "No waveform saved" line goes with the bar
        ui.redraw.request();
    }
    let hold_step = acq
        .loop_hold
        .step(matches!(acq.app.mode(), Mode::Dmm | Mode::Gen), acq.app.selfcal().active());
    if hold_step != app::loophold::HoldStep::Same {
        loop_hold_edge(hold_step, &mut acq.take_loop, &mut acq.app);
    }
}

/// The event-driven work of the pass. Each task runs its body (cold flash, mcu/fw/memory.x) only
/// when it has work; per pass only these tests.
#[inline(never)]
pub(crate) fn pass_tasks(hw: &mut Hw, w: &mut Work, t: Pass) {
    let Pass { now, ms } = t;
    if w.acq.app.centre().pending() {
        trigger_centre_pending(w.acq, w.ui, hw, ms);
    }
    if w.acq.app.selfcal().active() || w.acq.app.autoset().is_some() {
        tasks_steps(w.acq, w.ui, w.files, hw, ms);
    }
    if w.acq.acquire.engine.is_settling() {
        tasks_arm(w.acq, &mut hw.fpga);
    }
    if let Some(scanned) = w.acq.acquire.engine.take_scan() {
        tasks_store_phase(w.acq, w.files, scanned, ms);
    }
    pass_reboot(hw, w, now);
}

/// A due reset (`Pending::reboot_at`): the files and settings are flushed, then the MCU resets.
#[inline(always)]
pub(crate) fn pass_reboot(hw: &Hw, w: &mut Work, now: u32) {
    if let Some(at) = w.pending.reboot_at {
        if app::timers::reached(now, at) {
            tasks_reboot(hw, &mut w.usb.disk, w.files);
        }
    }
}

#[cfg(test)]
mod held_short_tests;
