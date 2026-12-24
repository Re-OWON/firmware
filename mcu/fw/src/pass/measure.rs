//! The measure tick (`pass_measure`): the newest shadow-loop measurement and the counter to the
//! readouts, the trigger state, Hold = Mask, the Trend ring and the Bode sweep.
use crate::pass::state::{AcqState, DiagState, UiState};
use app::readout_view;

/// Measure period: the newest shadow-loop measurement + the FPGA counter are picked up this often
/// (the loop itself publishes one per finished run, ~20-25 runs/s at fast timebases).
const MEAS_PERIOD_MS: u32 = 100;

/// Hold = Mask each measure pass: On fail from the menu, the first failing frame's stop (the
/// RUN/STOP key's command, `Command::RunStop`), the readout "Mask <failed>/<tested>". Own frame.
#[inline(never)]
fn mask_tick(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, ui: &mut UiState) {
    let stop = acq.app.settings().on_fail_stop();
    acq.shadow.hold().set_on_fail_stop(stop);
    if acq.shadow.hold().take_stop() {
        let (app, mut ports) = acq.app_view(&mut *fpga);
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
        acq.app.set_hold(fpgamap::hold::HoldMode::Normal);
        ui.menu.set_note(ui::menu::Act::Hold, "Mask off");
        ui.redraw.request();
    }
    mask_tick(fpga, acq, ui);
    let Some(setup) = acq.app.acq_setup() else { return };
    ui.readout.counter_hold.track(setup, acq.app.settings(), ms);
    if ms.wrapping_sub(acq.meas_at) < MEAS_PERIOD_MS {
        return;
    }
    let setup = *setup;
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
    let trig_mean = acq
        .app
        .settings()
        .trigger_ac()
        .then(|| acq.acquire.engine.trig_means()[setup.trig_source.index()]);
    if trig_mean != ui.readout.trig_mean_shown {
        // DC -> AC / AC -> DC: the coupling key already requested a redraw; a second one is
        // harmless.
        ui.readout.trig_mean_shown = trig_mean;
        ui.redraw.request();
    }
    let math_take = acq
        .shadow
        .latest_math(Some(&setup), acq.acquire.engine.record())
        .filter(|_| !acq.loop_hold.held());
    let (settings, meas_last) = (acq.app.settings(), acq.app.meas_last());
    ui.readout.readout(settings, meas_last, math_take, &setup, ms, fresh);
    // the Bode plot owns the Trend ring while shown (app::bode): the measure Trend does not push
    if !acq.app.bode_plot() {
        readout_view::trend(acq.shadow.hold(), &ui.readout.meas_stats, settings, fresh);
    }
    readout_view::counter(
        &mut ui.readout.counter_shown,
        &ui.readout.counter_hold,
        acq.app.settings(),
        &setup,
        meas_last,
        ms,
    );
    bode_tick(fpga, acq, ui, fresh);
    if fresh {
        acq.app.autoset_measured();
        // only updates after the settle time count (the first one after a restart = old level).
        acq.app.selfcal_measured(ms);
    }
}

/// The Bode sweep's measure tick (app::bode_tick): a finished point fills its columns of the Trend
/// ring at the fixed plot range; the end clears the run bit (the menu's F4 reads Go again: redraw).
#[inline(never)]
fn bode_tick(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, ui: &mut UiState, fresh: bool) {
    let running = acq.app.settings().bode_running();
    let point = {
        let (app, mut ports) = acq.app_view(&mut *fpga);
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

/// The measure tick's new values: `meas_last` from the newest loop take and the stats snap; true =
/// a new take (autoset / self-cal count it). Own frame: the latest-take copy stays out of
/// pass_measure's.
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
        // a Math run measured the Math stream: no channel result (its readout:
        // app::readout_view::readout)
        let take = latest.as_ref().filter(|l| !l.ch[0].math).map(|l| &l.ch[ch]);
        acq.app.set_meas(
            ch,
            take.filter(|_| setup.ch[ch].on)
                .and_then(|t| fpgamap::measure::Update::of(t.levels, t.timing, t.run_mean, stats)),
        );
    }
    // autoset passes and self-cal steps count new measurements only (one per finished run;
    // LatestMeas::seq stays put for a K16 measure-thinned run that only carried the published lane
    // values: no new measurement)
    let fresh = latest.is_some_and(|l| acq.meas_seq != Some(l.seq));
    acq.meas_seq = latest.map(|l| l.seq).or(acq.meas_seq);
    fresh
}

/// The events register 0x0F is read once per main-loop pass (the v3 image only: 0x0F has no events
/// meaning on any other image), the read bits are cleared and the error bits counted (`LOOP?`
/// 'events').
#[inline(never)]
pub(crate) fn pass_events(
    fpga: &mut impl fpgamap::Bus,
    readout: &fpgamap::readout::ReadOut,
    ui: &UiState,
    diag: &mut DiagState,
) {
    if ui.image.is_match() {
        diag.events.poll(fpga, readout);
    }
}
