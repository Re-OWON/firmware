//! Acquisition: shadow loop replies and hold edge, restart / autoset helpers.
use crate::pass::keys::trigger_centre_pending;
use crate::pass::selfcal::selfcal_end;
use crate::pass::shadow::{scan_gate_now, scan_preempt};
use crate::pass::state::{
    AcqState, FileState, Mode, Pass, Pending, Store, Time, UiState, app_view,
};
use crate::{acquire, msc, ref_io};
use app::readout_view;

/// Measure period: the newest shadow-loop measurement + the FPGA counter are picked up this often
/// (the loop itself publishes one per finished run, ~20-25 runs/s at fast timebases).
const MEAS_PERIOD_MS: u32 = 100;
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

/// NB fft the shadow loop's FFT take = its mode's (`SHADOW LOOP FFT..`, wins), else the take of an on FFT view
/// (`FFT 1`, fpgamap::fft::view_take; None while the view's source channel is off); loop off = None. Called at the
/// pass start (loop_fft_switch) and again at the loop start site, out of line: the take held inline across the pass
/// made main ~2.7-2.9 KB larger in trial builds (fast-flash margin 16-272 B).
#[inline(never)]
pub(crate) fn loop_fft_take(
    mode: fpgamap::shadow_args::ShadowLoop,
    setup: Option<&fpgamap::start::Setup>,
    view: Option<fpgamap::fft::Fft>,
) -> Option<(fpgamap::take::FftTake, fpgamap::fft::Window, bool)> {
    match mode {
        fpgamap::shadow_args::ShadowLoop::On(f) => f.map(shadow_fft_args).or_else(|| {
            fpgamap::fft::view_take(view, setup.map_or([true; 2], |s| [s.ch[0].on, s.ch[1].on]))
        }),
        fpgamap::shadow_args::ShadowLoop::Off => None,
    }
}

/// NB fft once per pass, (had the loop an FFT take at the last pass, has it one now) (loop_fft_take); the caller
/// restarts the pacing on an off -> on edge (FftPacer::take_switched), so the first run after `FFT 1` carries the take.
/// The pacer stays outside: a `&mut` of it passed out of line made main ~2.1 KB larger in a trial build.
#[inline(never)]
pub(crate) fn loop_fft_switch(
    take_on: &mut bool,
    mode: fpgamap::shadow_args::ShadowLoop,
    setup: Option<&fpgamap::start::Setup>,
    view: Option<fpgamap::fft::Fft>,
) -> (bool, bool) {
    let on = loop_fft_take(mode, setup, view).is_some();
    (core::mem::replace(take_on, on), on)
}

/// Edge of the shadow loop hold (app::loophold): it begins = the measurements of the last scope
/// run are dropped (`meas_last` stays None while held: the measure tick reads no run); it ends = the first scope pass
/// starts a run with the same setup at once and the stay is no gap between runs.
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

/// An FPGA image is loaded (boot: `fresh` = true, the power-up configuration; console RELOAD: Loaded = fresh, else the
/// image that answered before): the REF layer starts empty (8.x-REF) and the application's `Start::ImageLoaded`
/// (measure results and a running autoset go, generator off on a fresh configuration, start with the user Setup). The one
/// "image loaded" sequence.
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
    let (app, mut ports) = app_view!(acq, &mut *fpga);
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
    // The generator modulation (one flag test unless a sync is due or Sweep / AM / FM runs)
    let fw = &mut acq.acquire.fw;
    fw.modrun.pass(
        fpga,
        fw.gen_live.as_ref(),
        || acquire::gen_cal(fw.gen_trim),
        fw.arb.running(),
        &acq.app.gen_settings().modulation,
        ms,
    );
    if ui.menu.tick(acq.app.settings(), ms) {
        ref_io.menu_closed(&ui.menu); // a "No waveform saved" line goes with the bar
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

/// Hold = Mask each measure pass: On fail from the menu, the first failing frame's stop (the RUN/STOP key's
/// command, `Command::RunStop`), the readout "Mask <failed>/<tested>". Own frame.
#[inline(never)]
fn mask_tick(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, ui: &mut UiState) {
    let stop = acq.app.settings().on_fail_stop();
    acq.shadow.hold().set_on_fail_stop(stop);
    if acq.shadow.hold().take_stop() {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        let _ = app.apply(app::command::Command::RunStop { stop: true }, &mut ports);
        ui.redraw.request();
    }
    let hold = acq.shadow.hold();
    let shown = (hold.mode() == fpgamap::hold::HoldMode::Mask).then(|| hold.mask_counts());
    if shown != ui.readout.mask_shown {
        ui.readout.mask_shown = shown;
        ui.redraw.request();
    }
}

#[inline(never)]
pub(crate) fn pass_measure(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    ms: u32,
) {
    // A Setup change left Mask (the hold is Normal already): the menu's Hold follows, with the note
    if acq.shadow.hold().take_mask_off() {
        acq.app.set_hold(0);
        ui.menu.set_note(ui::menu::Act::Hold, "Mask off");
        ui.redraw.request();
    }
    mask_tick(fpga, acq, ui);
    if let Some(setup) = *acq.app.acq_setup() {
        ui.readout.counter_hold.track(&setup, acq.app.settings(), ms);
        if ms.wrapping_sub(acq.meas_at) >= MEAS_PERIOD_MS {
            acq.meas_at = ms;
            let fresh = pass_measure_update(fpga, acq, &mut ui.readout.counter_hold, &setup);
            acq.acquire.engine.read_trig_means(fpga);
            // a Single that finished turns the top bar to 'Stop' without a key (poll on the measure tick);
            // Trig / Ready / Auto follow the FPGA trigger state the same way.
            let held = acq.acquire.engine.held(fpga, &setup);
            let trig_changed = acq.acquire.engine.read_trig_state(fpga);
            if held != ui.readout.held_shown || trig_changed {
                ui.readout.held_shown = held;
                ui.redraw.request();
            }
            let trig_mean = (acq.app.settings().get(ui::menu::Setting::TriggerCoupling) == 1)
                .then(|| acq.acquire.engine.trig_means()[(setup.trig_source & 1) as usize]);
            if trig_mean != ui.readout.trig_mean_shown {
                // DC -> AC / AC -> DC: the coupling key already requested a redraw; a second one is harmless.
                ui.readout.trig_mean_shown = trig_mean;
                ui.redraw.request();
            }
            let math_take = acq
                .shadow
                .latest_math(Some(&setup), acq.acquire.engine.record())
                .filter(|_| !acq.loop_hold.held());
            let (settings, meas_last) = (acq.app.settings(), acq.app.meas_last());
            ui.readout.readout(settings, &meas_last, math_take, &setup, ms, fresh);
            // the Bode plot owns the Trend ring while shown (app::bode): the measure Trend does not push
            if !acq.app.bode_plot() {
                readout_view::trend(acq.shadow.hold(), &ui.readout.meas_stats, settings, fresh);
            }
            readout_view::counter(
                &mut ui.readout.counter_shown,
                &ui.readout.counter_hold,
                acq.app.settings(),
                &setup,
                &meas_last,
                ms,
            );
            bode_tick(fpga, acq, ui, fresh);
            if fresh {
                acq.app.autoset_measured();
            }
            if fresh {
                // only updates after the settle time count (the first one after a restart = old level).
                acq.app.selfcal_measured(ms);
            }
        }
    }
}

/// The Bode sweep's measure tick (app::bode_tick): a finished point fills its columns of the Trend ring at the fixed
/// plot range; the end clears the run bit (the menu's F4 reads Go again: redraw).
#[inline(never)]
fn bode_tick(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, ui: &mut UiState, fresh: bool) {
    let running = acq.app.settings().bode_running();
    let point = {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        app.bode_tick(&mut ports, fresh)
    };
    if let Some(p) = point {
        let hold = acq.shadow.hold();
        for k in 0..p.cols {
            hold.trend_push(fpgamap::bode::TREND_KIND, p.value, p.first && k == 0);
        }
        hold.set_trend_range(Some(fpgamap::bode::PLOT_MDB));
    }
    if running != acq.app.settings().bode_running() {
        ui.redraw.request();
    }
}

/// The measure tick's new values: `meas_last` from the newest loop take and the stats snap; true = a new take
/// (autoset / self-cal count it). Own frame: the latest-take copy stays out of pass_measure's.
#[inline(never)]
fn pass_measure_update(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    hold: &mut readout_view::CounterHold,
    setup: &fpgamap::start::Setup,
) -> bool {
    // levels + timing = the shadow loop's take of the newest record of this setup and record
    // generation (None until one finished: '-') with the running mean captured at its take (the
    // mean bound, not acquire::trig_means read below: that follows the live input); the counter
    // pair from one stats snap; none during a loop hold: the last scope run's values are stale
    let latest = acq
        .shadow
        .latest_meas(Some(setup), acq.acquire.engine.record())
        .filter(|_| !acq.loop_hold.held());
    fpgamap::stats_regs::snap_stats(&mut *fpga);
    for ch in 0..2 {
        let stats = hold.filter(ch, fpgamap::stats_regs::read_stats(&mut *fpga, ch));
        // a Math run measured the Math stream: no channel result (its readout: app::readout_view::readout)
        let take = latest.as_ref().filter(|l| !l.ch[0].math).map(|l| &l.ch[ch]);
        acq.app.set_meas(
            ch,
            take.filter(|_| setup.ch[ch].on)
                .and_then(|t| fpgamap::measure::Update::of(t.levels, t.timing, t.run_mean, stats)),
        );
    }
    // autoset passes and self-cal steps count new measurements only (one per finished run; LatestMeas::seq stays
    // put for a K16 measure-thinned run that only carried the published lane values: no new measurement)
    let fresh = latest.is_some_and(|l| acq.meas_seq != Some(l.seq));
    acq.meas_seq = latest.map(|l| l.seq).or(acq.meas_seq);
    fresh
}

#[inline(never)]
pub(crate) fn pass_tasks(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    gpiob: &crate::ports::PortB,
    acq: &mut AcqState,
    ui: &mut UiState,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    pending: &Pending,
    t: Pass,
) {
    let Pass { now, ms } = t;
    if acq.app.centre().pending {
        trigger_centre_pending(acq, ui, fpga, ms);
    }
    // each task runs its body (cold flash, mcu/fw/memory.x) only when it has work; per pass only these tests
    if acq.app.selfcal().active() || acq.app.autoset().is_some() {
        tasks_steps(acq, ui, files, fpga, ms);
    }
    if let Some(scanned) = acq.acquire.take_scanned() {
        tasks_store_phase(acq, files, scanned, ms);
    }
    if let Some(at) = pending.reboot_at {
        if now.wrapping_sub(at) < 0x8000_0000 {
            tasks_reboot(time, store, gpiob, disk, files, pending.rescue_drive);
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
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        app.selfcal_step(&mut ports, ms)
    } {
        // Ended: Done stores the correction (the saver writes it), a failure keeps the stored one.
        let mut text = note;
        if let (true, Some(l)) = (done, acq.app.selfcal().last()) {
            let on = acq.acquire.phase_key().map(|(k, _)| settings::CalOn::now(k.image, k.build));
            files.saver.update(ms, |s| s.set_selfcal(*l.model.current(), on));
            // the inputs are open (Self-cal instruction) and the offsets fresh: the restart in
            // selfcal_end scans the capture phase; a clean result replaces the stored one (take_scanned).
            // Not under a read-out or a running screenshot (scan_gate: Skip = the stored phase is kept; the
            // correction is stored and the note as without a scan); a Go preempts the shadow run.
            let gate = scan_gate_now(
                app::scangate::ScanEntry::SelfCalDone,
                &acq.app.acq_setup(),
                acq.acquire.engine.record(),
                fpga,
            );
            if gate == app::scangate::ScanGate::Go {
                scan_preempt(fpga, &mut acq.shadow, &mut acq.shadow_loop);
                acq.acquire.engine.rescan_phase();
            }
            if !files.saver.has_store() {
                text = "Unsaved"; // Done, applied until reboot only (no store)
            }
        }
        selfcal_end(ui, text, &files.saver.saved.selfcal, acq, fpga);
        ui.redraw.request();
    }
    let stepped = {
        let (app, mut ports) = app_view!(acq, &mut *fpga);
        app.autoset_step(&mut ports, ms)
    };
    if stepped {
        ui.redraw.request();
    }
}

/// A clean phase scan (boot without a stored phase, Self-cal, PHASE SCAN, a Glitch check) is stored for its configuration
/// key (image id + build + image kind; debounced save; written only when changed).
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

/// A due restart (console REBOOT, System > Unsafe drive): every file is ended before the reset (`FileState::flush_now`).
#[inline(never)]
fn tasks_reboot(
    time: Time<'_>,
    store: Store<'_>,
    gpiob: &crate::ports::PortB,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    rescue: bool,
) {
    let mut kick = time.kick();
    files.flush_now(&mut store.drive(&mut kick, disk));
    crate::usb::reboot(gpiob, &mut kick, rescue);
}
