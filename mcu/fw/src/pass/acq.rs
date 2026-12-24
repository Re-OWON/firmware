//! Acquisition owner: the shadow loop's FFT take and hold edge, the start after an image load,
//! `pass_timed` (generator modulation, menu timeout, loop hold) and `pass_tasks` (Trigger Center,
//! Self-cal, autoset, scanned phase, restart).
use crate::pass::keys::trigger_centre_pending;
use crate::pass::selfcal::selfcal_end;
use crate::pass::shadow::{scan_gate_now, scan_preempt};
use crate::pass::state::{AcqState, FileState, Mode, Pass, UiState, Work};
use crate::{Hw, acquire, msc, ref_io};

/// `SHADOW FFT ..` / `SHADOW LOOP FFT ..` arguments -> shadow::Shadow::start's FFT tuple.
pub(crate) fn shadow_fft_args(
    f: fpgamap::shadow_args::ShadowFft,
) -> (fpgamap::take::FftTake, fpgamap::fft::Window, bool) {
    let size = if f.k16 { fpgamap::take::FftSize::K16 } else { fpgamap::take::FftSize::K8 };
    let window = match f.window {
        0 => fpgamap::fft::Window::Rect,
        1 => fpgamap::fft::Window::Hann,
        _ => fpgamap::fft::Window::FlatTop,
    };
    (
        fpgamap::take::FftTake { size, source: fpgamap::take::FftSource::channel(f.ch2) },
        window,
        f.raw,
    )
}

/// The shadow loop's FFT take, window and RAW flag: its mode's (`SHADOW LOOP FFT ..`, wins), else
/// the take of an on FFT view (`FFT 1`, fpgamap::fft::view_take; None while the view's source
/// channel is off); loop off = None. A run's start reads it anew: the run that ended in the same
/// pass flipped the channel of a CH1+CH2 view (`fpgamap::fft::Source::Both`).
#[inline(never)]
pub(crate) fn loop_fft_take(
    acq: &AcqState,
) -> Option<(fpgamap::take::FftTake, fpgamap::fft::Window, bool)> {
    match acq.shadow_loop.mode {
        fpgamap::shadow_args::ShadowLoop::On(f) => f.map(shadow_fft_args).or_else(|| {
            let setup = acq.app.acq_setup().as_ref();
            let on = setup.map_or([true; 2], |s| [s.ch[0].on, s.ch[1].on]);
            fpgamap::fft::view_take(acq.shadow.fft_view_cfg(), on)
        }),
        fpgamap::shadow_args::ShadowLoop::Off => None,
    }
}

/// Edge of the shadow loop hold (app::loophold): it begins = the measurements of the last scope run
/// are dropped (`meas_last` stays None while held: the measure tick reads no run); it ends = the
/// first scope pass starts a run with the same setup at once and the stay is no gap between runs.
// Cold (a mode change): own section, out of the fast-flash main loop.
#[inline(never)]
pub(crate) fn loop_hold_edge(
    step: app::loophold::HoldStep,
    shadow_loop: &mut app::shadow_loop::LoopRunner,
    app: &mut app::command::App,
) {
    match step {
        app::loophold::HoldStep::Begins => app.clear_meas(),
        app::loophold::HoldStep::Ends => shadow_loop.hold_ended(),
        app::loophold::HoldStep::Same => {}
    }
}

/// An FPGA image is loaded (boot: `fresh` = true, the power-up configuration; console RELOAD:
/// Loaded = fresh, else the image that answered before). `fresh` = the REF layer starts empty; then
/// the application's `Start::ImageLoaded` (measure results and a running autoset go, generator off
/// on a fresh configuration, start with the user Setup). The one "image loaded" sequence.
pub(crate) fn image_loaded_start(
    acq: &mut AcqState,
    ref_io: &mut ref_io::RefIo,
    fpga: &mut impl fpgamap::Bus,
    fresh: bool,
) -> acquire::Outcome {
    if fresh {
        let w = ref_io.image_loaded(fpga, acq.app.settings());
        acq.app.apply_ref_menu(w);
    }
    let (app, mut ports) = acq.app_view(&mut *fpga);
    app.start(app::command::Start::ImageLoaded { fresh }, &mut ports)
}

#[inline(never)]
pub(crate) fn pass_timed(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    ref_io: &mut ref_io::RefIo,
    ms: u32,
) {
    acq.acquire.modulation_pass(fpga, &acq.app.gen_settings().modulation, ms);
    if ui.menu.tick(acq.app.settings(), ms) {
        ref_io.menu_closed(); // a "No waveform saved" line goes with the bar
        ui.redraw.request();
    }
    let hold_step = acq.loop_hold.step(
        acq.app.mode() == Mode::Dmm,
        acq.app.mode() == Mode::Gen,
        acq.app.selfcal().active(),
    );
    if hold_step != app::loophold::HoldStep::Same {
        loop_hold_edge(hold_step, &mut acq.shadow_loop, &mut acq.app);
    }
}

/// The event-driven work of the pass. Each task runs its body (cold flash, mcu/fw/memory.x) only
/// when it has work; per pass only these tests.
#[inline(never)]
pub(crate) fn pass_tasks(hw: &mut Hw, w: &mut Work, t: Pass) {
    let Pass { now, ms } = t;
    if w.acq.app.centre().pending {
        trigger_centre_pending(w.acq, w.ui, &mut hw.fpga, ms);
    }
    if w.acq.app.selfcal().active() || w.acq.app.autoset().is_some() {
        tasks_steps(w.acq, w.ui, w.files, &mut hw.fpga, ms);
    }
    if let Some(scanned) = w.acq.acquire.take_scanned() {
        tasks_store_phase(w.acq, w.files, scanned, ms);
    }
    if let Some(at) = w.pending.reboot_at {
        if app::timers::reached(now, at) {
            tasks_reboot(hw, &mut w.usb.disk, w.files, w.pending.rescue_drive);
        }
    }
}

/// The Self-cal and autoset steps of `pass_tasks` (one of them runs). Not named pass_*: cold
/// (mcu/fw/memory.x); check 6 of the architecture gate keeps every main-loop pass_* hot.
#[inline(never)]
fn tasks_steps(
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    fpga: &mut impl fpgamap::Bus,
    ms: u32,
) {
    if let Some((note, done)) = {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        app.selfcal_step(&mut ports, ms)
    } {
        // Ended: Done stores the correction (the saver writes it), a failure keeps the stored one.
        let mut end = note;
        if let (true, Some(l)) = (done, acq.app.selfcal().last()) {
            let on = acq.acquire.phase_key().map(|(k, _)| settings::CalOn::now(k.image, k.build));
            files.saver.update(ms, |s| s.set_selfcal(*l.model.current(), on));
            // the inputs are open (Self-cal instruction) and the offsets fresh: the restart in
            // selfcal_end scans the capture phase; a clean result replaces the stored one
            // (take_scanned). Not under a read-out or a running screenshot (scan_gate: Skip = the
            // stored phase is kept; the correction is stored and the note as without a scan); a Go
            // preempts the shadow run.
            let gate = scan_gate_now(
                app::scangate::ScanEntry::SelfCalDone,
                acq.app.acq_setup(),
                acq.acquire.engine.record(),
                fpga,
            );
            if gate == app::scangate::ScanGate::Go {
                scan_preempt(fpga, &mut acq.shadow, &mut acq.shadow_loop);
                acq.acquire.engine.rescan_phase();
            }
            if !files.saver.has_store() {
                end = ui::selfcal_note::SelfCalNote::Unsaved;
            }
        }
        selfcal_end(ui, end, &files.saver.saved.selfcal, acq, fpga);
        ui.redraw.request();
    }
    let stepped = {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        app.autoset_step(&mut ports, ms)
    };
    if stepped {
        ui.redraw.request();
    }
}

/// A clean phase scan (boot without a stored phase, Self-cal, PHASE SCAN, a Glitch check) is stored
/// for its configuration key (image id + build + image kind; debounced save; written only when
/// changed).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn tasks_store_phase(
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

/// A due restart (console REBOOT, System > Unsafe drive): every file is ended before the reset
/// (`FileState::flush_now`).
#[inline(never)]
fn tasks_reboot(hw: &Hw, disk: &mut msc::Disk<'static>, files: &mut FileState, rescue: bool) {
    let mut kick = hw.time().kick();
    files.flush_now(&mut hw.store().drive(&mut kick, disk));
    crate::usb::reboot(&hw.gpiob, &mut kick, rescue);
}
