//! The measure tick (`pass_measure`): the newest take-run-loop measurement and the counter to the
//! readouts, the trigger state, Hold = Mask, the Trend ring and the Bode sweep.
use crate::pass::state::{AcqState, DiagState, UiState};
use app::readout_view::{self, Fresh};

/// Measure period: the newest take-run-loop measurement + the FPGA counter are picked up this often
/// (the loop itself publishes one per finished run, ~20-25 runs/s at fast timebases).
const MEAS_PERIOD_MS: u32 = 100;

/// Hold = Mask each measure pass: On fail from the menu, the first failing frame's stop (the
/// RUN/STOP key's command, `Command::RunStop`), the readout "Mask <failed>/<tested>". Own frame.
#[inline(never)]
fn mask_tick(fpga: &mut impl fpgamap::Bus, acq: &mut AcqState, ui: &mut UiState) {
    let stop = acq.app.settings().on_fail_stop();
    acq.take_run.hold().set_on_fail_stop(stop);
    if acq.take_run.hold().take_stop() {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        let _ = app.apply(app::command::Command::RunStop { stop: true }, &mut ports);
        ui.redraw.request();
    }
    let hold = acq.take_run.hold();
    let shown = (hold.mode() == scope_core::hold::HoldMode::Mask).then(|| hold.mask_counts());
    if ui.readout.show_mask(shown) {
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
    if acq.take_run.hold().take_mask_off() {
        acq.app.set_hold(scope_core::hold::HoldMode::Normal);
        ui.menu.set_note(ui::menu::Act::Hold, "Mask off");
        ui.redraw.request();
    }
    mask_tick(fpga, acq, ui);
    let Some(setup) = acq.app.acq_setup() else { return };
    ui.readout.counter_hold().track(setup, acq.app.settings(), ms);
    if ms.wrapping_sub(acq.meas_at) < MEAS_PERIOD_MS {
        return;
    }
    let setup = *setup;
    acq.meas_at = ms;
    let fresh = pass_measure_update(fpga, acq, ui.readout.counter_hold(), &setup);
    acq.acquire.engine.read_trig_means(fpga);
    acq.acquire.engine.follow_trig_mean(fpga, &setup);
    // a Single that finished turns the top bar to 'Stop' without a key (poll on the measure tick);
    // Trig / Ready / Auto follow the FPGA trigger state the same way.
    let held = acq.acquire.engine.held(fpga, &setup);
    let trig_changed = acq.acquire.engine.read_trig_state(fpga);
    if ui.readout.show_held(held) || trig_changed {
        ui.redraw.request();
    }
    let trig_mean = acq
        .app
        .settings()
        .trigger_ac()
        .then(|| acq.acquire.engine.trig_means()[setup.trig_source.index()]);
    if ui.readout.show_trig_mean(trig_mean) {
        // DC -> AC / AC -> DC: the coupling key already requested a redraw; a second one is
        // harmless.
        ui.redraw.request();
    }
    let math_take = acq.math_take(&setup);
    let (settings, meas_last) = (acq.app.settings(), acq.app.meas_last());
    ui.readout.readout(settings, meas_last, math_take, &setup, ms, fresh);
    // the Bode plot owns the Trend ring while shown (app::bode): the measure Trend does not push
    if !acq.app.bode_plot() {
        readout_view::trend(acq.take_run.hold(), ui.readout.stats(), settings, &setup, fresh);
    }
    ui.readout.refresh_counter(settings, &setup, meas_last, ms);
    let fresh = fresh != Fresh::No;
    bode_tick(fpga, acq, ui, ms, fresh);
    if fresh {
        acq.app.autoset_measured();
        // only updates after the settle time count (the first one after a restart = old level).
        acq.app.selfcal_measured(ms);
    }
}

/// The Bode sweep's measure tick (app::bode_tick): a finished point fills its columns of the Trend
/// ring at the fixed plot range; the end clears the run bit (the menu's F4 reads Go again: redraw).
#[inline(never)]
fn bode_tick(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    ms: u32,
    fresh: bool,
) {
    let running = acq.app.settings().bode_running();
    let point = {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        app.bode_tick(&mut ports, &mut ui.note, ms, fresh)
    };
    if let Some(p) = point {
        let hold = acq.take_run.hold();
        for k in 0..p.cols {
            hold.trend_push(scope_core::bode::TREND_KIND, p.value, p.first && k == 0);
        }
        hold.set_trend_range(Some(scope_core::bode::PLOT_MDB));
    }
    if running != acq.app.settings().bode_running() {
        ui.redraw.request();
    }
}

/// The measure tick's new values: `meas_last` from the newest loop take and the stats snap;
/// `Fresh::No` = no new take (autoset / self-cal count the others). Own frame: the latest-take copy
/// stays out of pass_measure's.
#[inline(never)]
fn pass_measure_update(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    hold: &mut readout_view::CounterHold,
    setup: &scope_core::setup::Setup,
) -> Fresh {
    // levels + timing = the take loop's take of the newest record of this setup and record
    // generation (None until one finished: '-') with the running mean captured at its take (the
    // mean bound, not acquire::trig_means read below: that follows the live input); the counter
    // pair from one stats snap; none during a loop hold: the last scope run's values are stale
    let latest = acq
        .take_run
        .latest_meas(Some(setup), acq.acquire.engine.record())
        .filter(|_| !acq.loop_hold.held());
    fpgamap::stats_regs::snap_stats(&mut *fpga);
    for ch in scope_core::channel::ChannelId::BOTH {
        let stats = hold.filter(ch, fpgamap::stats_regs::read_stats(&mut *fpga, ch));
        // the channels' values with a Math source too: the trigger centre, SCPI and the counter
        // read them (the readout of Math itself: app::readout_view::readout)
        acq.app.set_meas(
            ch,
            latest.filter(|_| setup.ch[ch.index()].on).and_then(|l| {
                let t = &l.ch[ch.index()];
                let u = scope_core::measure::Update::of(t.levels, t.timing, t.run_mean, stats)?;
                Some(scope_core::measure::Update { math_mean: l.math_mean, ..u })
            }),
        );
    }
    // autoset passes, self-cal steps and the statistics count new measurements of the measure
    // source only (LatestMeas::seq stays put for a run that only carried its published values); a
    // run started under the other source counts for nobody
    let math = acq.app.runs_measure_math();
    let Some(l) = latest else { return Fresh::No };
    let last = acq.meas_seq.replace(l.seq);
    if last == Some(l.seq) || l.math_source != math {
        return Fresh::No;
    }
    if l.paired_since(last) { Fresh::All } else { Fresh::Source }
}

/// The events register 0x0F is read once per main-loop pass (the v3 image only: 0x0F has no events
/// meaning on any other image), the read bits are cleared and the error bits counted (`LOOP?`
/// 'events').
#[inline(never)]
pub(crate) fn pass_events(
    fpga: &mut impl fpgamap::Bus,
    readout: &scope_core::readout::ReadOut,
    ui: &UiState,
    diag: &mut DiagState,
) {
    if ui.image.is_match() {
        diag.events.poll(fpga, readout);
    }
}

#[cfg(test)]
mod tests;
