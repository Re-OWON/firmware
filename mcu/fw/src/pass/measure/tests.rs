//! Host test (FWHOST harness + the fpga-model FIFO) of the measure tick with Measure Source = Math,
//! from a finished take run through `pass_measure_update` to the Trigger Center key. Untested here:
//! the run on the loop's bus (the harness bus holds no record: the loop's run is aborted and the
//! runs go on the model, which is the FIFO; the loop's own start, `take_run/hot.rs loop_start`, is
//! run by harness passes and its options stay) and the real menu pages for Measure Source (the
//! value goes in as `Command::MenuValues`).
use super::*;
use crate::console_cmd::host_harness::Harness;
use app::command::Command;
use fpgamap::regs;
use scope_core::readout::Holder;
use scope_core::user::{MEASURE_SOURCE_MATH, Setting};
use ui::menu::{Act, Event, Key};

/// Passes after which the loop has started its run of the gain measurement.
const PASSES_TO_START: u32 = 20;

/// The model of a stopped scope with one DUAL record of `setup`: CH1 a sine of 40 codes around
/// `ch1_mid` codes over the ground, CH2 a sine of 40 codes around its ground (the held-record bus
/// of fpgamap's take_run_tests `take_of`, whose helpers are not visible here).
fn model(setup: &scope_core::setup::Setup, ch1_mid: i32) -> fpga_model::RegFile<fpga_model::Take> {
    model_of(setup, [ch1_mid, 0], 40.0)
}

/// `model` with a sine of `amplitude` codes of each channel around `mids` codes over its ground.
fn model_of(
    setup: &scope_core::setup::Setup,
    mids: [i32; 2],
    amplitude: f64,
) -> fpga_model::RegFile<fpga_model::Take> {
    const START: usize = 1000;
    let acq = setup.acq();
    let (n, regs) = (acq.depth.samples() as usize, acq.derive().regs);
    let lane = |c: usize, mid: i32| -> Vec<i8> {
        (0..n)
            .map(|k| {
                let ph = 2.0 * core::f64::consts::PI * (100 * k) as f64 / n as f64;
                (setup.ch[c].pos + mid + (amplitude * ph.sin()).round() as i32) as i8
            })
            .collect()
    };
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        regs.ring_log2(),
        START,
        [&lane(0, mids[0]), &lane(1, mids[1])],
        Some((acq.derive().trig_sample as usize, 0)),
    );
    let take = fpga_model::Take::held(
        vec![record],
        fpgamap::regs::status::STOPPED | fpgamap::regs::status::DONE_ANY,
    );
    fpga_model::RegFile::with(take)
}

/// One key through the menu and `App::key_after_menu` (the fw's pass_menu_key without the DMM / GEN
/// screens and the menu effects).
fn press(h: &mut Harness, key: Key, ms: u32) -> app::command::AfterMenu {
    let result = h.s.acq.app.menu_key(&mut h.s.ui.menu, Default::default(), key, ms);
    after(h, key, result, ms)
}

fn after(
    h: &mut Harness,
    key: Key,
    result: impl Into<ui::menu::KeyResult>,
    ms: u32,
) -> app::command::AfterMenu {
    let (acq, ui) = (&mut *h.s.acq, &mut *h.s.ui);
    let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
    let press = app::keyrep::Press { key, repeat: 0 };
    app.key_after_menu(
        &mut ports,
        &mut ui.menu,
        &mut ui.cursors,
        &mut ui.note,
        press,
        result.into(),
        ms,
    )
}

/// Measure Source Math with the Math option on and a signal on the trigger channel (CH1: a sine of
/// 40 codes around +20 codes over the ground): a run of the take loop measures the Math stream and
/// the channels (it has both), `pass_measure_update` hands the channels' values to the app, and
/// Trigger Center puts the level in the middle of the signal, with no "No signal" note.
/// Before the fix the update dropped the channels' values of a Math run
/// (`filter(|l| !l.is_math())`), so Trigger Center waited for a record that never came.
#[test]
fn trigger_centre_with_measure_source_math_centres_on_the_signal() {
    const MID: i32 = 20;
    let mut h = Harness::boot(crate::test_drive::drive());
    // CH1 > page 2 > Math = A+B (ui menu_tests ch1_f4_f2_sets_math...)
    for k in [Key::Ch1, Key::F4, Key::F2] {
        press(&mut h, k, 0);
    }
    let acq = &mut *h.s.acq;
    let mut v = acq.app.settings().values();
    v[Setting::MeasureSource as usize] = MEASURE_SOURCE_MATH;
    {
        let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
    }
    assert!(acq.app.runs_measure_math(), "Source Math with Math on");
    let setup = acq.app.acq_setup().expect("the acquisition runs");
    assert!(setup.ch[0].on && setup.ch[1].on, "Math acquires both channels");
    assert_eq!(setup.trig_source, scope_core::channel::ChannelId::Ch1);
    let mut m = model(&setup, MID);
    // pass/take_run/hot.rs loop_start: the Math option and the source of the run
    let (op, probe) = acq.math_choice();
    acq.take_run.set_math(op, probe, acq.app.runs_measure_math());
    let rec = acq.acquire.engine.record();
    let record = fpgamap::take_run::RunRecord { setup: Some(&setup), view: rec };
    acq.take_run.start(&mut m, record, Default::default(), 0, Holder::TakeRun).expect("start");
    while acq.take_run.active() {
        if acq.take_run.compute_pending() {
            acq.take_run.compute_step(Some(&setup));
        } else {
            acq.take_run.poll(&mut m, Some(&setup), 0, rec, &mut ());
        }
    }
    assert!(acq.take_run.latest_meas(Some(&setup), rec).is_some_and(|l| l.math_source));
    assert_eq!(acq.app.meas_last().map(|m| m.is_some()), [false, false], "nothing handed on yet");
    // the measure tick of the pass
    let mut hold = app::readout_view::CounterHold::NEW;
    let fresh = pass_measure_update(&mut h.s.hw.fpga, acq, &h.s.ui.image, &mut hold, &setup, 0);
    assert!(fresh, "a new measurement of the channels and Math");
    let fresh = pass_measure_update(&mut h.s.hw.fpga, acq, &h.s.ui.image, &mut hold, &setup, 0);
    assert!(!fresh, "the same run");
    assert!(acq.math_take(&setup).is_some_and(|m| m.power.is_some()), "the power values");
    assert_eq!(acq.app.meas_last().map(|m| m.is_some()), [true, true], "the channels' values");
    // the power kinds need the periods of both channels beside the Math stream
    let periods = |m: Option<scope_core::measure::Update>| m.and_then(|u| u.timing?.periods());
    assert_eq!(acq.app.meas_last().map(|m| periods(m).is_some()), [true, true], "their timing");
    // Trigger > Center
    assert_eq!(h.s.acq.app.user().trig_level_px, 0);
    after(&mut h, Key::F4, Event::Do(Act::TriggerCenter), 1000);
    let (app, note) = (&h.s.acq.app, &h.s.ui.note);
    assert!(!app.centre().pending(), "centred now, no wait for a next record");
    assert!(*note != no_signal(1000), "no \"No signal\" note");
    let level = app.user().trig_level_px;
    assert!((level - MID).abs() <= 2, "the level {level} is in the middle of the signal ({MID})");
}

/// Math option `option` (`chan_math::MATH_OPTIONS`) and Measure Source Math; the setup.
fn measure_math(h: &mut Harness, option: u8) -> scope_core::setup::Setup {
    press(h, Key::Ch1, 0);
    press(h, Key::F4, 0);
    for _ in 0..option {
        press(h, Key::F2, 0);
    }
    let acq = &mut *h.s.acq;
    let mut v = acq.app.settings().values();
    v[Setting::MeasureSource as usize] = MEASURE_SOURCE_MATH;
    let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
    assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
    assert_eq!(acq.app.settings().math(), option);
    acq.app.acq_setup().expect("the acquisition runs")
}

/// The Max of Source Math after a run at `ms` over sines of 40 codes around `mids`.
fn math_max(
    h: &mut Harness,
    setup: &scope_core::setup::Setup,
    mids: [i32; 2],
    ms: u32,
) -> Option<scope_core::measure::Value> {
    math_run(h, setup, mids, 40.0, ms);
    shown_math(h, setup, scope_core::measure::Kind::Max)
}

/// A run at `ms` over sines of `amplitude` codes around `mids`, and the measure tick after it.
fn math_run(
    h: &mut Harness,
    setup: &scope_core::setup::Setup,
    mids: [i32; 2],
    amplitude: f64,
    ms: u32,
) {
    let acq = &mut *h.s.acq;
    let mut m = model_of(setup, mids, amplitude);
    let (op, probe) = acq.math_choice();
    acq.take_run.set_math(op, probe, acq.app.runs_measure_math());
    let rec = acq.acquire.engine.record();
    let record = fpgamap::take_run::RunRecord { setup: Some(setup), view: rec };
    acq.take_run.start(&mut m, record, Default::default(), ms, Holder::TakeRun).expect("start");
    while acq.take_run.active() {
        if acq.take_run.compute_pending() {
            acq.take_run.compute_step(Some(setup));
        } else {
            acq.take_run.poll(&mut m, Some(setup), ms, rec, &mut ());
        }
    }
    acq.take_run.upload_spans(&mut m, true);
    let mut hold = app::readout_view::CounterHold::NEW;
    pass_measure_update(&mut h.s.hw.fpga, acq, &h.s.ui.image, &mut hold, setup, ms);
}

/// The `kind` of Source Math a readout shows now.
fn shown_math(
    h: &Harness,
    setup: &scope_core::setup::Setup,
    kind: scope_core::measure::Kind,
) -> Option<scope_core::measure::Value> {
    let acq = &*h.s.acq;
    let mut shown = app::readout_view::ReadoutShown::default();
    shown.set_log_mask(1 << kind.index());
    let (s, last) = (acq.app.settings(), acq.app.meas_last());
    shown.readout(s, last, acq.math_take(setup), setup, app::readout_view::MEAS_SHOW_MS, true);
    shown.meas().values[kind.index()]
}

/// A - B with CH1 overdriven in one record: that record gives no Math value, whatever the channels'
/// values of up to MEAS_RENEW_MS before say (a clipped Max would stay in the statistics).
#[test]
fn math_of_a_record_with_a_channel_at_its_rail_has_no_value_at_once() {
    let mut h = Harness::boot(crate::test_drive::drive());
    let setup = measure_math(&mut h, 2);
    assert!(math_max(&mut h, &setup, [0, 0], 0).is_some(), "both channels in range");
    assert_eq!(math_max(&mut h, &setup, [80, 0], 100), None, "CH1 to 120 codes");
    let l = h.s.acq.app.meas_last()[0].expect("CH1").levels;
    assert!(!l.at_rail(), "the values of CH1 are those of the record before");
}

/// A + B of two flat inputs that get a signal too fast for the time base: the first Math record of
/// it shows no frequency of its alias, whatever the channels' values of up to MEAS_RENEW_MS before
/// say.
#[test]
fn math_of_the_first_record_of_an_alias_has_no_frequency() {
    use scope_core::measure::Kind;
    let mut h = Harness::boot(crate::test_drive::drive());
    let setup = measure_math(&mut h, 1);
    math_run(&mut h, &setup, [0, 0], 0.0, 5000);
    math_run(&mut h, &setup, [0, 0], 40.0, 5100);
    assert!(shown_math(&h, &setup, Kind::Freq).is_some(), "no count of a fast signal");
    // a steady count of 60000 events in 8000000 ticks (937.5 MHz: above every sample rate) and
    // extremes of +-40 codes
    let [_, b1, b2, b3] = 8_000_000_u32.to_be_bytes();
    let [hi, lo] = [u16::from(b1), u16::from_be_bytes([b2, b3])];
    let answers = &mut h.s.hw.fpga.ungated().0.rows;
    for (addr, value) in [
        (regs::addr::EVENTS_LO_CH1, 60_000),
        (regs::addr::TICKS_HI_CH1, hi),
        (regs::addr::TICKS_LO_CH1, lo),
        (regs::addr::EXTREMES_CH1, 0x28D8),
    ] {
        answers.answer(addr, value);
    }
    math_run(&mut h, &setup, [0, 0], 40.0, 5200);
    assert!(shown_math(&h, &setup, Kind::Max).is_some(), "the levels are true");
    assert_eq!(shown_math(&h, &setup, Kind::Freq), None, "the edges are those of the alias");
    let l = h.s.acq.app.meas_last()[0].expect("CH1").levels;
    assert_eq!(l.pkpk(), 0, "the values of CH1 are those of the record before");
}

/// The low-pass of CH1 has its values while CH2, which it does not read, is overdriven.
#[test]
fn low_pass_of_one_channel_has_values_with_the_other_at_its_rail() {
    let mut h = Harness::boot(crate::test_drive::drive());
    let setup = measure_math(&mut h, 4);
    assert!(math_max(&mut h, &setup, [0, 80], 0).is_some(), "CH2 to 120 codes");
}

/// A + B, then the probe of CH1 set from 10X to 1X before the next run: the levels at hand are sums
/// over the probe before, and with the new unit they would read as a wrong voltage. The next run
/// has values.
#[test]
fn math_has_no_value_from_a_probe_change_to_the_next_run() {
    let mut h = Harness::boot(crate::test_drive::drive());
    let setup = measure_math(&mut h, 1);
    assert!(math_max(&mut h, &setup, [0, 0], 0).is_some(), "the run before the change");
    let acq = &mut *h.s.acq;
    let mut v = acq.app.settings().values();
    assert_eq!(v[Setting::Ch1Probe as usize], 1, "10X at power-on");
    v[Setting::Ch1Probe as usize] = 0; // 1X
    let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
    assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
    let setup = acq.app.acq_setup().expect("the acquisition runs");
    assert_eq!(
        shown_math(&h, &setup, scope_core::measure::Kind::Max),
        None,
        "no run with the new probe yet"
    );
    assert!(math_max(&mut h, &setup, [0, 0], 100).is_some(), "the run after the change");
}

/// The note of "No signal" shown at `ms`.
fn no_signal(ms: u32) -> ui::note::Note {
    let mut n = ui::note::Note::new();
    n.show(ms, ui::note::Message::NoSignal);
    n
}

/// The gain measurement of the ADC halves (console `SCAL GAIN`) with Measure Source Math, Math on:
/// its setup shows one channel alone, so its runs measure the channels and every run counts as a
/// new measurement (the Math stream of a setup without both channels renews nothing: only the first
/// run counted and the measurement ended as no signal). The run options come from the loop's own
/// start (harness passes), not from the test.
#[cfg(feature = "debug-cmds")]
#[test]
fn gain_run_with_measure_source_math_counts_the_channel_measures() {
    use scope_core::gen_settings::Field;
    const MID: i32 = 20;
    let mut h = Harness::boot(crate::test_drive::drive());
    for k in [Key::Ch1, Key::F4, Key::F2] {
        press(&mut h, k, 0);
    }
    let acq = &mut *h.s.acq;
    let mut v = acq.app.settings().values();
    v[Setting::MeasureSource as usize] = MEASURE_SOURCE_MATH;
    {
        let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
        let mut g = *app.gen_settings();
        g.on = true;
        g.set(Field::Freq, scope_core::half_gain::TONE_UHZ as i64);
        assert_eq!(app.apply(Command::Gen(g), &mut ports), Ok(true));
        let stored = scope_core::selfcal::ZERO;
        let answer = app.half_gain(&mut ports, 1000, scope_core::channel::ChannelId::Ch1, &stored);
        assert_eq!(answer, app::selfcal::GainAnswer::Run, "the gain run starts");
    }
    assert!(acq.app.selfcal().gain_running());
    let setup = acq.app.acq_setup().expect("the acquisition runs");
    assert!(setup.ch[0].on && !setup.ch[1].on, "one channel alone");
    let mut m = model(&setup, MID);
    // the loop's own start (pass_loop_tick -> loop_start) hands over the run's options (set_math,
    // set_tone) and starts a run on the harness bus, which holds no record; the runs below start on
    // the model (start aborts that run first) and keep those options
    h.passes(PASSES_TO_START);
    let acq = &mut *h.s.acq;
    assert!(acq.take_run.active(), "the loop started the gain run");
    let rec = acq.acquire.engine.record();
    let mut hold = app::readout_view::CounterHold::NEW;
    let mut fresh = [false; 4];
    for (k, ms) in [0u32, 100, 200, 300].into_iter().enumerate() {
        let record = fpgamap::take_run::RunRecord { setup: Some(&setup), view: rec };
        acq.take_run.start(&mut m, record, Default::default(), ms, Holder::TakeRun).expect("start");
        while acq.take_run.active() {
            if acq.take_run.compute_pending() {
                acq.take_run.compute_step(Some(&setup));
            } else {
                acq.take_run.poll(&mut m, Some(&setup), ms, rec, &mut ());
            }
        }
        fresh[k] = pass_measure_update(&mut h.s.hw.fpga, acq, &h.s.ui.image, &mut hold, &setup, ms);
    }
    assert_eq!(fresh, [true; 4], "every run is a new measurement");
    assert!(acq.app.meas_last()[0].is_some_and(|u| u.levels.tone.is_some()), "the tone bin");
    // the end of the run gives the user's source back
    {
        let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
        assert!(app.selfcal_cancel(&mut ports, &None));
    }
    assert!(!acq.app.selfcal().active());
    assert!(acq.app.runs_measure_math(), "the user's Math source is used again");
}

/// The counter and the extremes of a channel come from the rows its signal is counted in: with one
/// channel alone at a fast timebase both ADC lanes sample it and the FPGA counts them in the CH1
/// rows. A reading of the CH2 rows gives CH2 alone no frequency and AUTO no signal. After a change
/// of the input of a lane the rows keep the steady pair of the other channel for up to 1343 ms:
/// shown, it is the frequency of a signal that is not on this channel. On the HDS2202 each lane
/// keeps its channel: every channel reads its own rows and only the switched one is held.
#[test]
fn a_channel_alone_reads_the_counter_its_samples_go_to() {
    use scope_core::channel::ChannelId;
    use scope_core::measure::Extremes;
    use scope_core::timebase::Tb;
    let h = Harness::boot(crate::test_drive::drive());
    // events 66, ticks 66 x 125000 (1 kHz) in the CH1 rows, 33 and the double (500 Hz) in CH2's
    let ticks = (66 * 125_000_u32).to_be_bytes();
    let [hi, lo] = [[ticks[0], ticks[1]], [ticks[2], ticks[3]]].map(u16::from_be_bytes);
    let answers = &mut h.s.hw.fpga.ungated().0.rows;
    for (addr, value) in [
        (regs::addr::EVENTS_LO_CH1, 66),
        (regs::addr::TICKS_HI_CH1, hi),
        (regs::addr::TICKS_LO_CH1, lo),
        (regs::addr::EXTREMES_CH1, 0x1EE2),
        (regs::addr::EVENTS_LO_CH2, 33),
        (regs::addr::TICKS_HI_CH2, hi),
        (regs::addr::TICKS_LO_CH2, lo),
        (regs::addr::EXTREMES_CH2, 0x14EC),
    ] {
        answers.answer(addr, value);
    }
    let ch1_rows = StatsRaw {
        events: 66,
        ticks: 66 * 125_000,
        extremes: Some(Extremes { min: -30, max: 30 }),
    };
    let ch2_rows =
        StatsRaw { events: 33, extremes: Some(Extremes { min: -20, max: 20 }), ..ch1_rows };
    let off = StatsRaw::default();
    let (fast, slow) = (Tb::Us1, Tb::Ms1);
    let hds2202 = regs::image_kind::BOARD_CODE == regs::board::HDS2202_LS;
    let ch2_alone = if hds2202 { ch2_rows } else { ch1_rows };
    for (on, tb, lanes_joined, expected) in [
        ([false, true], fast, !hds2202, [off, ch2_alone]),
        ([false, true], slow, false, [off, ch2_rows]),
        ([true, false], fast, !hds2202, [ch1_rows, off]),
        ([true, false], slow, false, [ch1_rows, off]),
        ([true, true], fast, false, [ch1_rows, ch2_rows]),
    ] {
        let mut setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
        setup.tb = tb;
        setup.depth = scope_core::acq::Depth::K4;
        for ch in ChannelId::BOTH {
            setup.ch[ch.index()].on = on[ch.index()];
        }
        assert_eq!(setup.acq().derive().regs.interleave, lanes_joined, "{on:?} {tb:?}");
        let mut hold = app::readout_view::CounterHold::NEW;
        pass_measure_update(&mut h.s.hw.fpga, h.s.acq, &h.s.ui.image, &mut hold, &setup, 5000);
        assert_eq!(*hold.last(), expected, "{on:?} {tb:?}");
    }
    let mut setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
    (setup.tb, setup.depth) = (fast, scope_core::acq::Depth::K4);
    let mut hold = app::readout_view::CounterHold::NEW;
    let mut read = |setup: &scope_core::setup::Setup, ms: u32| {
        // steady signals: another count of latched pairs ([14:11]) at each read
        let count = (ms / 100 % 16) as u16;
        for addr in [regs::addr::TICKS_HI_CH1, regs::addr::TICKS_HI_CH2] {
            h.s.hw.fpga.ungated().0.rows.answer(addr, hi | count << 11);
        }
        hold.track(setup, h.s.acq.app.settings(), ms);
        pass_measure_update(&mut h.s.hw.fpga, h.s.acq, &h.s.ui.image, &mut hold, setup, ms);
        *hold.last()
    };
    (setup.ch[0].on, setup.ch[1].on) = (true, true);
    read(&setup, 0);
    // the last look inside the hold, and what the channel that stays on reads at the switch
    let (held_ms, stays) = if hds2202 { (809, [ch2_rows, ch1_rows]) } else { (1399, [off; 2]) };
    for (n, on, at_once, expected) in [
        (1, [false, true], [off, stays[0]], [off, ch2_alone]),
        (2, [true, false], [off; 2], [ch1_rows, off]),
        (3, [true, true], [stays[1], off], [ch1_rows, ch2_rows]),
    ] {
        let ms = 10_000 * n;
        (setup.ch[0].on, setup.ch[1].on) = (on[0], on[1]);
        assert_eq!(read(&setup, ms), at_once, "{on:?}");
        // V/div turned soon after does not end the hold earlier
        setup.ch[1].range ^= 1;
        for after_ms in [100, held_ms] {
            let held = [at_once[0], off];
            assert_eq!(read(&setup, ms + after_ms), held, "{on:?} +{after_ms} ms");
        }
        assert_eq!(read(&setup, ms + 1400), expected, "{on:?}");
    }
}

/// A slow time base or a trigger that does not come: no record is finished, and the counter shows
/// the frequency that the FPGA counts. After a V/div change the rows still hold a pair of before:
/// it is not shown.
#[test]
fn the_counter_reads_without_a_record() {
    let mut h = Harness::boot(crate::test_drive::drive());
    let mut v = h.s.acq.app.settings().values();
    v[Setting::Counter as usize] = 1;
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
    // `events` in 66 x 125000 clocks at `ms`; another count of latched pairs ([14:11]) each time
    let shown = |h: &mut Harness, ms: u32, events: u16| {
        let ticks = 66 * 125_000_u32;
        let answers = &mut h.s.hw.fpga.ungated().0.rows;
        answers.answer(regs::addr::EVENTS_LO_CH1, events);
        let count = (ms / 100 % 16) as u16;
        answers.answer(regs::addr::TICKS_HI_CH1, (ticks >> 16) as u16 | count << 11);
        answers.answer(regs::addr::TICKS_LO_CH1, ticks as u16);
        pass_measure(&mut h.s.hw.fpga, h.s.acq, h.s.ui, ms);
        assert!(h.s.acq.app.meas_last()[0].is_none(), "no record is finished");
        h.s.ui.readout.counter().milli_hz
    };
    shown(&mut h, 10_000, 66);
    assert_eq!(shown(&mut h, 15_000, 66), Some(1_000_000));
    let mut user = *h.s.acq.app.user();
    user.ch[0].range ^= 1;
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    app.apply(Command::SetUser(user), &mut ports).expect("applied");
    for ms in [20_000, 20_100, 20_800] {
        assert_eq!(shown(&mut h, ms, 66), None, "a pair of the V/div before, {ms} ms");
    }
    assert_eq!(shown(&mut h, 25_000, 132), Some(2_000_000));
}

/// Normal with the level above the signal finishes no record. The fault: Trigger Center says "No
/// signal" beside a signal and leaves the level, also right after a time base or channel change
/// that joins the ADC lanes, or takes the height of the V/div before, or half a slow signal. A flat
/// input still has no signal.
#[test]
fn trigger_centre_without_a_trigger_centres_on_the_signal() {
    use scope_core::{acq::Depth, acq::Sweep, setup::Setup, timebase::Tb};
    const BEGUN: u32 = 20_000;
    const ABOVE: i32 = 90;
    // the level blocks at `ms` after Center and the events in 66 x 125000 clocks
    type Rows = fn(u32) -> ([i8; 2], u16);
    let sine: Rows = |_| ([-20, 60], 66);
    let old_range: Rows = |ms| if ms < 805 { ([-100, 100], 66) } else { ([-20, 60], 66) };
    let old_signal: Rows = |ms| if ms < 537 { ([-100, 100], 66) } else { ([-20, 60], 66) };
    let slow_square: Rows = |ms| if ms < 800 { ([-21, -20], 0) } else { ([59, 60], 0) };
    let flat: Rows = |_| ([-20, -18], 0);
    // the change of the Setup right before Center
    type Change = fn(&mut Setup);
    let none: Change = |_| ();
    let range: Change = |s| s.ch[0].range ^= 1;
    let lanes: Change = |s| (s.tb, s.depth, s.ch[1].on) = (Tb::Us1, Depth::K4, false);
    // the HDS2202 never joins its lanes: no hold
    let joins = regs::image_kind::BOARD_CODE != regs::board::HDS2202_LS;
    let (lanes_ms, lanes_flat_ms) = if joins { (1400, 1900) } else { (600, 1000) };
    for (name, rows, change, ends_ms, level) in [
        ("a sine", sine, none, 600, Some(20)),
        ("the signal changed before", old_signal, none, 600, Some(20)),
        ("a V/div step before", old_range, range, 900, Some(20)),
        ("the lanes joined before", sine, lanes, lanes_ms, Some(20)),
        ("a slow square", slow_square, none, 1100, Some(20)),
        ("a flat input", flat, none, 1100, None),
        ("a flat input, the lanes joined before", flat, lanes, lanes_flat_ms, None),
    ] {
        let mut h = Harness::boot(crate::test_drive::drive());
        let mut user = Setup { sweep: Sweep::Normal, ..*h.s.acq.app.user() };
        (user.trig_level_px, user.trig_ac, user.ch[0].pos) = (ABOVE, false, 0);
        let apply = |h: &mut Harness, user: Setup| {
            let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
            app.apply(Command::SetUser(user), &mut ports).expect("applied");
        };
        apply(&mut h, user);
        let tick = |h: &mut Harness, ms: u32| {
            let ([min, max], events) = rows(ms.saturating_sub(BEGUN));
            let ticks = 66 * 125_000_u32;
            let answers = &mut h.s.hw.fpga.ungated().0.rows;
            let count = (ms / 100 % 16) as u16;
            for (addr, value) in [
                (regs::addr::EXTREMES_CH1, u16::from_be_bytes([max, min].map(i8::cast_unsigned))),
                (regs::addr::EVENTS_LO_CH1, events),
                (regs::addr::TICKS_HI_CH1, (ticks >> 16) as u16 | count << 11),
                (regs::addr::TICKS_LO_CH1, ticks as u16),
            ] {
                answers.answer(addr, value);
            }
            pass_measure(&mut h.s.hw.fpga, h.s.acq, h.s.ui, ms);
            assert!(h.s.acq.app.meas_last()[0].is_none(), "{name}: no record is finished");
        };
        for ms in [10_000, 15_000, 15_100] {
            tick(&mut h, ms);
        }
        let before = user;
        change(&mut user);
        if user != before {
            apply(&mut h, user);
        }
        after(&mut h, Key::F4, Event::Do(Act::TriggerCenter), BEGUN);
        let mut ms = BEGUN;
        while h.s.acq.app.centre().pending() {
            assert!(ms < BEGUN + 2000, "{name}: the wait ends");
            tick(&mut h, ms);
            let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
            app.centre_tick(&mut ports, &mut h.s.ui.note, ms);
            ms += MEAS_PERIOD_MS;
        }
        assert_eq!(h.s.acq.app.user().trig_level_px, level.unwrap_or(ABOVE), "{name}");
        let end = ms - MEAS_PERIOD_MS;
        let note = if level.is_none() { "NoSig" } else { "" };
        assert_eq!(h.s.ui.note.tag(), note, "{name}");
        assert_eq!(end - BEGUN, ends_ms, "{name}");
    }
}

/// A stopped record looked at closer, then moved: it is measured again for each picture, and that
/// is one measurement, not three. The fault: turning the time base in Stop fills the statistics and
/// the Trend with copies of one record, and the readouts blink to '-' at each step.
#[test]
fn a_look_at_a_held_record_is_no_new_measurement() {
    use scope_core::{acq::Sweep, timebase::Tb};
    let mut h = Harness::boot(crate::test_drive::drive());
    let mut setup = scope_core::setup::Setup {
        tb: Tb::Us500,
        sweep: Sweep::Single,
        ..h.s.acq.app.acq_setup().expect("started")
    };
    (setup.ch[0].on, setup.ch[1].on) = (true, true);
    let mut m = model(&setup, 0);
    let mut hold = app::readout_view::CounterHold::NEW;
    let mut tick = |h: &mut Harness,
                    m: &mut fpga_model::RegFile<fpga_model::Take>,
                    setup: &scope_core::setup::Setup,
                    runs: bool| {
        let acq = &mut h.s.acq;
        if runs {
            let rec = acq.acquire.engine.record();
            let record = fpgamap::take_run::RunRecord { setup: Some(setup), view: rec };
            acq.take_run
                .start(&mut *m, record, Default::default(), 0, Holder::TakeRun)
                .expect("start");
            while acq.take_run.active() {
                acq.take_run.poll(&mut *m, Some(setup), 0, rec, &mut ());
            }
        }
        let bus = &mut h.s.hw.fpga;
        let fresh = pass_measure_update(bus, acq, &h.s.ui.image, &mut hold, setup, 0);
        (fresh, std::format!("{:?}", acq.app.meas_last().map(|m| m.map(|u| u.timing))))
    };
    let (fresh, values) = tick(&mut h, &mut m, &setup, true);
    assert!(fresh && !values.contains("None, None"), "the record's own measurement: {values}");
    assert!(h.s.acq.acquire.engine.view(&mut m, &setup, Tb::Us100), "the record can be looked at");
    assert_eq!(tick(&mut h, &mut m, &setup, false), (false, values.clone()), "before the run");
    assert_eq!(tick(&mut h, &mut m, &setup, true), (false, values.clone()), "another time base");
    setup.h_pos_ps += 20_000_000;
    assert_eq!(tick(&mut h, &mut m, &setup, false), (false, values.clone()), "before the run");
    assert_eq!(tick(&mut h, &mut m, &setup, true), (false, values), "a pan");
}

/// An image saved while Statistics, Trend and Hold = Mask run: the stopped recorder answers each
/// run with the record it holds. The fault: this one record counts again for each run until the
/// image is saved, so the average moves to its value and a failed record fails several times. The
/// first record after the image counts.
#[test]
fn a_record_held_for_a_screenshot_counts_once() {
    use fpgamap::acquire::RunState;
    use scope_core::{hold::HoldMode, measure::Kind};
    let mut h = Harness::boot(crate::test_drive::drive());
    // channel 2 off: with it on, Trend and Mask exclude each other
    for k in [Key::Ch2, Key::F1, Key::Measure, Key::F1, Key::F4] {
        press(&mut h, k, 0);
    }
    {
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        app.apply(Command::ChooseMeasures(1 << Kind::Mean.index()), &mut ports).unwrap();
        app.set_hold(HoldMode::Mask);
    }
    let settings = h.s.acq.app.settings();
    assert!(settings.trend() && settings.hold() == HoldMode::Mask as u8);
    let setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
    let mut ms = 10_000;
    // one run of the take loop on the record in `m`, then the measure tick
    let mut run = |h: &mut Harness, m: &mut fpga_model::RegFile<fpga_model::Take>| {
        ms += MEAS_PERIOD_MS;
        let acq = &mut *h.s.acq;
        // pass/take_run/hot.rs loop_start: the views of the run
        acq.take_run.set_hold(HoldMode::Mask);
        acq.take_run.set_trend(true);
        let rec = acq.acquire.engine.record();
        let record = fpgamap::take_run::RunRecord { setup: Some(&setup), view: rec };
        acq.take_run.start(&mut *m, record, Default::default(), ms, Holder::TakeRun).unwrap();
        while acq.take_run.active() {
            acq.take_run.poll(&mut *m, Some(&setup), ms, rec, &mut ());
        }
        pass_measure(&mut h.s.hw.fpga, acq, h.s.ui, ms);
        let hold = acq.take_run.hold();
        let mask = (hold.mask_counts().tested, hold.mask_counts().failed);
        let mean = h.s.ui.readout.stats().in_line(Kind::Mean.index());
        (mean.count, mean.mean(), hold.trend_points().count(), mask)
    };
    // the band's record, then one outside the band
    let (mut inside, mut outside) = (model(&setup, 0), model(&setup, 20));
    let (count, _, points, mask) = run(&mut h, &mut inside);
    assert_eq!((count, points, mask), (1, 1, (0, 0)), "the band");
    let before = run(&mut h, &mut outside);
    assert_eq!((before.0, before.2, before.3), (2, 2, (1, 1)));

    h.s.acq.acquire.engine.shot_hold(&mut outside, Some(&setup));
    assert_eq!(h.s.acq.acquire.engine.run_state(), RunState::ShotHold);
    for _ in 0..3 {
        assert_eq!(run(&mut h, &mut outside), before, "the image is being saved");
    }
    h.s.acq.acquire.engine.shot_release(&mut outside);
    assert_eq!(h.s.acq.acquire.engine.run_state(), RunState::Running);
    let (count, _, points, mask) = run(&mut h, &mut inside);
    assert_eq!((count, points, mask), (3, 3, (2, 1)), "the first record after the image");
}

/// An image saved while Hold = Average, Persist or Envelope runs. The fault: each run of the held
/// recorder goes into the trace again, so the averaged trace on the screen and in the image moves
/// to that one record. The first record after the image goes in.
#[test]
fn a_held_trace_stays_while_an_image_is_saved() {
    use scope_core::hold::HoldMode;
    use scope_core::spans::SPAN_COLS;
    for mode in [HoldMode::Average, HoldMode::Persist, HoldMode::Envelope] {
        let mut h = Harness::boot(crate::test_drive::drive());
        let setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
        let run = |h: &mut Harness, m: &mut fpga_model::RegFile<fpga_model::Take>| {
            let acq = &mut *h.s.acq;
            acq.take_run.set_hold(mode);
            let rec = acq.acquire.engine.record();
            let record = fpgamap::take_run::RunRecord { setup: Some(&setup), view: rec };
            acq.take_run.start(&mut *m, record, Default::default(), 0, Holder::TakeRun).unwrap();
            while acq.take_run.active() {
                acq.take_run.poll(&mut *m, Some(&setup), 0, rec, &mut ());
            }
            let hold = acq.take_run.hold();
            (0..SPAN_COLS).map(|col| hold.column(0, col)).collect::<Vec<_>>()
        };
        let (mut shown, mut other) = (model(&setup, 0), model(&setup, 20));
        let trace = run(&mut h, &mut shown);
        assert!(trace.iter().any(|c| c.is_some()), "{mode:?}: a trace");
        h.s.acq.acquire.engine.shot_hold(&mut other, Some(&setup));
        for _ in 0..3 {
            assert!(run(&mut h, &mut other) == trace, "{mode:?}: the image is being saved");
        }
        h.s.acq.acquire.engine.shot_release(&mut other);
        let mut next = model(&setup, 20);
        assert!(run(&mut h, &mut next) != trace, "{mode:?}: the first record after the image");
    }
}
