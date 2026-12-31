//! The measure tick (`pass_measure`): the newest take-run-loop measurement and the counter to the
//! readouts, the trigger state, Hold = Mask, the Trend ring and the Bode sweep.
use crate::pass::state::{AcqState, DiagState, UiState};
use app::readout_view;
use scope_core::measure::{StatsRaw, Update};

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
    }
    let hold = acq.take_run.hold();
    let shown = (hold.mode() == scope_core::hold::HoldMode::Mask).then(|| hold.mask_counts());
    ui.readout.show_mask(shown);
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
    let fresh = pass_measure_update(fpga, acq, &ui.image, ui.readout.counter_hold(), &setup, ms);
    acq.acquire.engine.read_trig_means(fpga);
    if fresh {
        acq.acquire.engine.see_heights(&setup, acq.app.meas_last());
    }
    acq.acquire.engine.follow_trig(fpga, &setup);
    // Trig / Ready / Auto of the top bar follow the FPGA trigger state without a key.
    acq.acquire.engine.read_trig_state(fpga);
    let math_take = acq.math_take(&setup);
    let (settings, meas_last) = (acq.app.settings(), acq.app.meas_last());
    ui.readout.readout(settings, meas_last, math_take, &setup, ms, fresh);
    // the Bode plot owns the Trend ring while shown (app::bode): the measure Trend does not push
    if !acq.app.bode_plot() {
        readout_view::trend(acq.take_run.hold(), ui.readout.stats(), settings, &setup, fresh);
    }
    ui.readout.refresh_counter(settings, &setup, acq.loop_hold.held(), ms);
    bode_tick(fpga, acq, ui, ms, fresh);
    if fresh {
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
    let setup = *acq.app.acq_setup();
    let point = {
        let (app, mut ports) = acq.app_view(&mut *fpga);
        app.bode_tick(&mut ports, &mut ui.note, ms, fresh)
    };
    if let Some(p) = point {
        let (hold, word) = (acq.take_run.hold(), scope_core::bode::ring_word(p.gain));
        for k in 0..p.cols {
            hold.trend_push(scope_core::bode::TREND_KIND, word, p.first && k == 0);
        }
        hold.set_trend_range(Some(scope_core::bode::PLOT_MDB));
    }
    // a point or the end can start the acquisition with another Setup (the top bar)
    if running != acq.app.settings().bode_running() || setup != *acq.app.acq_setup() {
        ui.redraw.request();
    }
}

/// The measure tick's new values: `meas_last` from the newest loop take and the stats snap;
/// true = a new take (self-cal counts these). Own frame: the latest-take copy stays out of
/// pass_measure's.
#[inline(never)]
fn pass_measure_update(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    image: &fpgamap::image::Loaded,
    hold: &mut readout_view::CounterHold,
    setup: &scope_core::setup::Setup,
    ms: u32,
) -> bool {
    // levels + timing = the take loop's take of the newest record of this setup and record
    // generation (None until one finished: '-') with the running mean captured at its take (the
    // mean bound, not acquire::trig_means read below: that follows the live input); the counter
    // pair from one stats snap; none during a loop hold: the last scope run's values are stale
    let latest = acq
        .take_run
        .latest_meas(Some(setup), acq.acquire.engine.record())
        .filter(|_| !acq.loop_hold.held());
    fpgamap::stats_regs::snap_stats(&mut *fpga);
    // `setup` is the one of the last start, so its registers are those the FPGA runs with
    let derived = setup.acq().derive();
    let regs = derived.regs;
    let stats = scope_core::channel::ChannelId::each(|ch| {
        let rows = fpgamap::stats_regs::rows_of(&regs, ch);
        let raw = rows.map(|rows| StatsRaw {
            extremes: fpgamap::stats_regs::read_extremes(&mut *fpga, image, rows),
            ..fpgamap::stats_regs::read_stats(&mut *fpga, rows)
        });
        let latches =
            rows.and_then(|rows| fpgamap::stats_regs::read_latches(&mut *fpga, image, rows));
        hold.filter(ch, raw.unwrap_or_default(), latches, ms)
    });
    // AUTO reads no record: its looks go on without a trigger and at any timebase
    if !scope_core::channel::ChannelId::BOTH.iter().any(|&c| setup.ch[c.index()].on && hold.held(c))
    {
        acq.app.autoset_stats(hold.last());
    }
    if acq.app.centre().pending() {
        acq.app.centre_stats(hold, ms);
    }
    let rec = acq.acquire.engine.record();
    let held = fpgamap::start::held(&rec, setup, fpga.read_row(fpgamap::regs::STATUS));
    let record_stats = latest.map(|l| hold.of_record(rec.record_gen(), l.seq, held));
    for ch in scope_core::channel::ChannelId::BOTH {
        let stats = stats[ch.index()];
        // the channels' values with a Math source too: the trigger centre, SCPI and the counter
        // read them (the readout of Math itself: app::readout_view::readout)
        acq.app.set_meas(
            ch,
            latest.filter(|_| setup.ch[ch.index()].on).and_then(|l| {
                let t = &l.ch[ch.index()];
                let mut u = Update::of(t.levels, t.timing, t.run_mean, stats)?;
                if let Some(counters) = &record_stats {
                    let counter = &counters[ch.index()];
                    u.judge_alias(counter, &derived);
                    let in_math = l.math.variances[ch.index()].into();
                    u.aliased_in_math =
                        l.math_source && Update::is_alias(counter, in_math, &derived);
                }
                Some(u)
            }),
        );
    }
    // self-cal steps and the statistics count new measurements of the measure source only
    // (LatestMeas::seq stays put for a run that only carried its published values); a
    // run started under the other source counts for nobody
    let math = acq.app.runs_measure_math();
    let Some(l) = latest else { return false };
    acq.meas_seq.replace(l.seq) != Some(l.seq) && l.math_source == math
}

/// The events register 0x0F is read once per main-loop pass (the v3 image only: 0x0F has no events
/// meaning on any other image), the read bits are cleared and the error bits counted (`LOOP?`
/// 'events').
#[inline(never)]
pub(crate) fn pass_events(
    fpga: &mut impl fpgamap::Bus,
    acquire: &mut crate::acquire::Acquire,
    ui: &UiState,
    diag: &mut DiagState,
) {
    if ui.image.is_match() && diag.events.poll(fpga, acquire.readout()) {
        acquire.engine.record_finished();
    }
}

#[cfg(test)]
mod tests;
