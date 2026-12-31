use super::*;
use fpgamap::take_run::RunMeas;
use scope_core::timebase::Tb;
use scope_core::{
    meas_stream::SignalLevels,
    measure::{StatsRaw, Value},
    spans::{EMPTY, SPAN_COLS},
};
use ui::menu::Setting;

fn levels(n: u32) -> SignalLevels {
    SignalLevels {
        n,
        min: -10,
        max: 30,
        top: 30,
        base: -10,
        rest: None,
        sum: 5 * i64::from(n),
        sq: 100 * u64::from(n),
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    }
}
fn update(n: u32, events: u32) -> Option<Update> {
    Update::of(Some(levels(n)), None, Some(2), StatsRaw { events, ticks: 125_000, extremes: None })
}
fn setup(ch1: bool, ch2: bool) -> Setup {
    let mut s = Setup::default();
    s.ch[0].on = ch1;
    s.ch[1].on = ch2;
    s
}
fn math_take(n: u32) -> MathMeas {
    let run = RunMeas { levels: Some(levels(n)), timing: None, run_mean: None };
    MathMeas { run, power: None }
}
/// Settings: Show On, the measures mask, the Source (0 / 1 = channels, 2 = Math with the Math item
/// on).
fn settings(mask: u32, source: u8, math: u8) -> UserSettings {
    let mut s = UserSettings::new();
    s.set(Setting::MeasureOn, 1);
    s.set(Setting::MeasureSource, source);
    s.set_math(math);
    s.set_measures(mask);
    s
}

/// The measures mask of these kinds (bit = `Kind::index`).
const fn mask(kinds: &[Kind]) -> u32 {
    let mut m = 0;
    let mut i = 0;
    while i < kinds.len() {
        m |= 1 << kinds[i].index();
        i += 1;
    }
    m
}
const MAX: u32 = mask(&[Kind::Max]);
const MEAN: u32 = mask(&[Kind::Mean]);

/// A readout whose stored values are all a marker, so a refreshed kind shows.
fn shown() -> ReadoutShown {
    let meas = MeasShown { values: [Some(Value::Uv(7)); Kind::COUNT], ..MeasShown::NEW };
    ReadoutShown { meas, ..ReadoutShown::new() }
}

#[test]
fn math_source_needs_item_both_channels_and_levels() {
    let ml = [update(10, 0), update(10, 0)];
    let (t, none) = (math_take(10), math_take(0));
    let on = setup(true, true);
    let math_on = settings(MAX, 2, 1);
    let got = source_update(Source::Math, &math_on, &on, &ml, Some(&t)).expect("math take read");
    assert_eq!((got.levels, got.run_mean, got.stats), (levels(10), None, StatsRaw::default()));
    assert_eq!(
        source_update(Source::Math, &settings(MAX, 2, 0), &on, &ml, Some(&t)),
        None,
        "Math item Off"
    );
    assert_eq!(
        source_update(Source::Math, &math_on, &setup(true, false), &ml, Some(&t)),
        None,
        "CH2 off"
    );
    assert_eq!(
        source_update(Source::Math, &math_on, &setup(false, true), &ml, Some(&t)),
        None,
        "CH1 off"
    );
    assert_eq!(source_update(Source::Math, &math_on, &on, &ml, None), None, "no Math run yet");
    assert_eq!(source_update(Source::Math, &math_on, &on, &ml, Some(&none)), None, "no levels");
}

#[test]
fn channel_source_reads_its_meas_last_while_on() {
    let ml = [update(10, 0), update(20, 0)];
    let t = math_take(30);
    let s = setup(true, false);
    let st = settings(MAX, 0, 1);
    assert_eq!(
        source_update(Source::CH1, &st, &s, &ml, Some(&t)),
        ml[0],
        "CH1 on, Math take ignored"
    );
    assert_eq!(source_update(Source::CH2, &st, &s, &ml, Some(&t)), None, "CH2 off");
    assert_eq!(source_update(Source::CH1, &st, &s, &[None, None], None), None, "nothing measured");
}

/// Channel values at hand (measured with Source Math too) do not get into the Math readout: Gain,
/// Phase and Delay compare the channels, so they have no Math value to show or to count.
#[test]
fn math_source_shows_and_counts_no_channel_value() {
    let pairs = mask(&[Kind::Gain, Kind::Phase, Kind::Delay]);
    let s = setup(true, true);
    let step = core::num::NonZeroU32::new(1 << 24);
    let ml = [16384, 8192].map(|re| {
        let mut u = update(10, 0).expect("levels");
        u.levels.tone = step.map(|step| scope_core::tone::Bin { re, im: 0, step });
        Some(u)
    });
    let count = |sh: &ReadoutShown, k: Kind| sh.stats.kind(k.index()).count;
    let mut channel = shown();
    channel.readout(&settings(MAX | pairs, 0, 1), &ml, None, &s, MEAS_SHOW_MS, true);
    assert_eq!(count(&channel, Kind::Gain), 1, "Source CH1 has the pair kinds");
    let (mut with, mut without) = (shown(), shown());
    let (st, t) = (settings(MAX | pairs, 2, 1), math_take(10));
    with.readout(&st, &ml, Some(&t), &s, MEAS_SHOW_MS, true);
    without.readout(&st, &[None, None], Some(&t), &s, MEAS_SHOW_MS, true);
    assert_eq!(count(&with, Kind::Max), 1);
    for k in Kind::ALL {
        assert_eq!(count(&with, k), count(&without, k), "{k:?} counted");
        assert_eq!(with.meas.values[k.index()], without.meas.values[k.index()], "{k:?} shown");
    }
}

#[test]
fn stats_push_only_on_fresh_with_all_kinds() {
    let (s, ml, st) = (setup(true, true), [update(10, 0), None], settings(MAX, 0, 0));
    let mut sh = shown();
    sh.readout(&st, &ml, None, &s, 0, false);
    assert!((0..Kind::COUNT).all(|k| sh.stats.kind(k).count == 0), "no push without a fresh run");
    sh.readout(&st, &ml, None, &s, 0, true);
    for kind in Kind::ALL {
        let k = kind.index();
        assert_eq!(
            sh.stats.kind(k).count,
            u32::from(measure::source_value(Source::CH1, ml[0].as_ref(), &s, None, kind).is_some()),
            "kind {k}"
        );
    }
    assert_eq!(sh.stats.kind(Kind::Max.index()).count, 1);
    sh.readout(&st, &[None, None], None, &s, 0, true);
    let k = sh.stats.kind(Kind::Max.index());
    assert_eq!((k.count, k.cur()), (1, None), "no value: cur cleared, not counted");
    sh.readout(&settings(MAX, 1, 0), &ml, None, &s, 0, true);
    assert_eq!(sh.stats.kind(Kind::Max.index()).count, 0, "a Source change resets the statistics");
}

/// A pan of a stopped record (no new measurement) or of a running one (a fresh one) goes on with
/// the count and the Trend; another time per division starts both again.
#[test]
fn a_pan_keeps_the_statistics_and_the_trend() {
    let (s, ml) = (setup(true, true), [update(10, 0), None]);
    let mut st = settings(MAX, 0, 0);
    st.set_trend(true);
    let (mut sh, mut h) = (shown(), trend_hold());
    let mut tick = |s: &Setup, ms, fresh| {
        sh.readout(&st, &ml, None, s, ms, fresh);
        trend(&mut h, &sh.stats, &st, s, fresh);
        (sh.stats.kind(Kind::Max.index()).count, h.trend_points().count())
    };
    tick(&s, 0, true);
    assert_eq!(tick(&s, 100, true), (2, 2));
    let panned = Setup { h_pos_ps: 1_000_000, ..s };
    assert_eq!(tick(&panned, 200, false), (2, 2), "stopped");
    assert_eq!(tick(&Setup { h_pos_ps: -3_000_000, ..s }, 300, true), (3, 3), "running");
    let zoomed = Setup { tb: Tb::Ns5, ..panned };
    assert_ne!(zoomed.tb, panned.tb);
    assert_eq!(tick(&zoomed, 400, false), (0, 0), "another time per division");
}

#[test]
fn math_source_values_follow_the_math_item() {
    let (s, t) = (setup(true, true), math_take(10));
    let (mut with, mut without) = (shown(), shown());
    with.readout(&settings(MAX, 2, 1), &[None, None], Some(&t), &s, 500, true);
    without.readout(&settings(MAX, 2, 0), &[None, None], Some(&t), &s, 500, true);
    assert_eq!(with.stats.kind(Kind::Max.index()).count, 1);
    assert_eq!(without.stats.kind(Kind::Max.index()).count, 0, "Math item Off: every value '-'");
    assert_eq!(
        (with.meas.source, without.meas.source),
        (Source::Math, Source::Math),
        "the Source stays Math"
    );
    assert_eq!(without.meas.values[Kind::Max.index()], None);
    assert!(with.meas.values[Kind::Max.index()].is_some());
}

#[test]
fn show_latch_every_500_ms_while_something_is_shown() {
    let (s, ml) = (setup(true, true), [update(10, 0), None]);
    let mut sh = shown();
    sh.readout(&settings(0, 0, 0), &ml, None, &s, 10_000, true);
    assert_eq!(sh.meas.at_ms, 0, "nothing chosen, no Trend: no latch");
    let st = settings(MAX, 0, 0);
    sh.readout(&st, &ml, None, &s, 499, true);
    assert_eq!(sh.meas.at_ms, 0);
    sh.readout(&st, &ml, None, &s, 500, true);
    let latched = sh.stats.shown_stamp();
    sh.readout(&st, &ml, None, &s, 999, true);
    assert_eq!(
        (sh.meas.at_ms, sh.stats.shown_stamp()),
        (500, latched),
        "100 ms pushes do not move the shown stamp"
    );
    let mut tr = settings(0, 0, 0);
    tr.set_trend(true);
    sh.readout(&tr, &ml, None, &s, 1000, false);
    assert_eq!(
        (sh.meas.at_ms, sh.stats.shown_stamp() != latched),
        (1000, true),
        "the Trend alone latches"
    );
    sh.meas.at_ms = u32::MAX - 100;
    sh.readout(&st, &ml, None, &s, 398, false);
    assert_eq!(sh.meas.at_ms, u32::MAX - 100, "wraps with the ms counter");
    sh.readout(&st, &ml, None, &s, 399, false);
    assert_eq!(sh.meas.at_ms, 399);
}

#[test]
fn chosen_kinds_only_are_stored() {
    let (s, ml) = (setup(true, true), [update(10, 0), None]);
    let st = settings(MAX | MEAN, 0, 0);
    let mut sh = shown();
    sh.readout(&st, &ml, None, &s, 500, false);
    assert_eq!(sh.meas.source, Source::CH1);
    for kind in Kind::ALL {
        let k = kind.index();
        let want = if (MAX | MEAN) & 1 << k != 0 {
            measure::source_value(Source::CH1, ml[0].as_ref(), &s, None, kind)
        } else {
            None
        };
        assert_eq!(sh.meas.values[k], want, "kind {k}");
    }
    // literals (1 V/div = 40 mV per code): max 30 codes, mean 5 codes
    assert_eq!(sh.meas.values[Kind::Max.index()], Some(Value::Uv(1_200_000)));
    assert_eq!(sh.meas.values[Kind::Mean.index()], Some(Value::Uv(200_000)));
    sh.readout(&settings(MAX, 0, 0), &[None, None], None, &s, 1000, false);
    assert_eq!(
        sh.meas.values[Kind::Max.index()],
        None,
        "a chosen kind without an update shows '-'"
    );
    assert_eq!(sh.meas.values[Kind::Mean.index()], None, "an unchosen kind has no value");
}

/// Unmark Max, change the signal, mark Max again: the old number is not shown until the next
/// refresh, whether another kind stays marked (`other`) or none does.
#[test]
fn a_kind_marked_again_does_not_show_its_old_value() {
    let s = setup(true, true);
    for other in [MEAN, 0] {
        let mut sh = shown();
        sh.readout(&settings(MAX | other, 0, 0), &[update(10, 0), None], None, &s, 500, true);
        assert!(sh.meas.values[Kind::Max.index()].is_some());
        sh.readout(&settings(other, 0, 0), &[update(10, 0), None], None, &s, 600, true);
        sh.readout(&settings(MAX | other, 0, 0), &[update(20, 0), None], None, &s, 700, true);
        assert_eq!(sh.meas.values[Kind::Max.index()], None, "other kinds {other:#x}");
        sh.readout(&settings(MAX | other, 0, 0), &[update(20, 0), None], None, &s, 1000, true);
        assert!(sh.meas.values[Kind::Max.index()].is_some(), "the value of now");
    }
}

#[test]
fn a_kind_the_log_writes_is_refreshed_although_not_shown() {
    let (s, ml) = (setup(true, true), [update(10, 0), None]);
    let mut sh = shown();
    sh.log_mask = MAX | MEAN;
    sh.readout(&settings(MAX, 0, 0), &ml, None, &s, 500, false);
    assert_eq!(
        sh.meas.values[Kind::Mean.index()],
        measure::source_value(Source::CH1, ml[0].as_ref(), &s, None, Kind::Mean),
        "logged kind"
    );
    assert_eq!(
        sh.meas.values[Kind::Mean.index()],
        Some(Value::Uv(200_000)),
        "logged kind, literal"
    );
    sh.readout(&settings(0, 0, 0), &[update(20, 0), None], None, &s, 1000, false);
    assert_eq!(
        sh.meas.values[Kind::Max.index()],
        measure::source_value(Source::CH1, update(20, 0).as_ref(), &s, None, Kind::Max),
        "readout Off"
    );
    assert_eq!(
        sh.meas.values[Kind::Max.index()],
        Some(Value::Uv(1_200_000)),
        "readout Off, literal"
    );
}

#[test]
fn a_source_change_drops_the_values_of_the_old_source() {
    let (s, ml) = (setup(true, true), [update(10, 0), update(30, 0)]);
    let mut sh = shown();
    sh.readout(&settings(MAX, 0, 0), &ml, None, &s, 500, false);
    assert!(sh.meas.values[Kind::Max.index()].is_some());
    sh.readout(&settings(MEAN, 1, 0), &ml, None, &s, 1000, false);
    assert_eq!(sh.meas.source, Source::CH2);
    assert_eq!(
        sh.meas.values[Kind::Max.index()],
        None,
        "not chosen now: no value of the other channel"
    );
    assert!(sh.meas.values[Kind::Mean.index()].is_some());
}

fn trend_hold() -> std::boxed::Box<Hold> {
    let mut h = std::boxed::Box::new(Hold::new());
    h.set_trend_owner(true);
    h
}
fn freq_stats(values: &[Option<Value>]) -> Stats {
    let mut stats = Stats::new();
    for v in values {
        let mut all = [None; Kind::COUNT];
        all[Kind::Freq.index()] = *v;
        stats.push(&all, None);
    }
    stats
}

#[test]
fn trend_follows_the_lowest_chosen_kind_and_its_range() {
    let mut tr = settings(1 << 11 | 1 << 2 | 1, 0, 0);
    tr.set_trend(true);
    let mut h = trend_hold();
    trend(&mut h, &freq_stats(&[Some(Value::MilliHz(1_499_500))]), &tr, &setup(true, true), true);
    assert_eq!(
        h.trend_points().collect::<std::vec::Vec<_>>(),
        [1500],
        "Freq (bit 0) in Hz, rounded"
    );
    trend(
        &mut h,
        &freq_stats(&[Some(Value::MilliHz(1_499_500)), Some(Value::MilliHz(3_000_000))]),
        &tr,
        &setup(true, true),
        true,
    );
    assert_eq!(
        h.trend_points().collect::<std::vec::Vec<_>>(),
        [1500, 3000],
        "a fresh run adds a point"
    );
    trend(
        &mut h,
        &freq_stats(&[Some(Value::MilliHz(1_499_500)), Some(Value::MilliHz(3_000_000))]),
        &tr,
        &setup(true, true),
        false,
    );
    assert_eq!(h.trend_points().count(), 2, "no fresh run: no point");
}

/// The Trend of a Phase that reads +179.9 and -179.9 degrees in turn is a trace of 0.2 degrees, not
/// one of full height.
#[test]
fn trend_of_a_phase_goes_on_past_180_degrees() {
    let (mut tr, mut h) = (settings(mask(&[Kind::Phase]), 0, 0), trend_hold());
    tr.set_trend(true);
    let mut stats = Stats::new();
    for phase in [179_900, -179_900, 179_900] {
        let mut all = [None; Kind::COUNT];
        all[Kind::Phase.index()] = Some(Value::MilliDeg(phase));
        stats.push(&all, None);
        trend(&mut h, &stats, &tr, &setup(true, true), true);
    }
    assert_eq!(h.trend_points().collect::<std::vec::Vec<_>>(), [179_900, 180_100, 179_900]);
}

#[test]
fn trend_restart_range_and_gating() {
    let mut tr = settings(1, 0, 0);
    let mut h = trend_hold();
    let one = freq_stats(&[Some(Value::MilliHz(2_000_000))]);
    trend(&mut h, &one, &tr, &setup(true, true), true);
    assert_eq!(h.trend_points().count(), 0, "Trend off: untouched");
    tr.set_trend(true);
    trend(&mut h, &one, &tr, &setup(true, true), true);
    trend(
        &mut h,
        &freq_stats(&[Some(Value::MilliHz(2_000_000)), None]),
        &tr,
        &setup(true, true),
        true,
    );
    assert_eq!(
        h.trend_points().collect::<std::vec::Vec<_>>(),
        [2000],
        "a run without a value pushes nothing"
    );
    let mut reset = freq_stats(&[Some(Value::MilliHz(2_000_000)), None]);
    reset.clear();
    let mut all = [None; Kind::COUNT];
    all[Kind::Freq.index()] = Some(Value::MilliHz(5_000_000));
    reset.push(&all, None);
    trend(&mut h, &reset, &tr, &setup(true, true), true);
    assert_eq!(
        h.trend_points().collect::<std::vec::Vec<_>>(),
        [5000],
        "the statistics were reset: the ring restarts"
    );
    let mut off = trend_hold();
    off.set_trend_owner(false);
    trend(&mut off, &one, &tr, &setup(true, true), true);
    assert_eq!(off.trend_points().count(), 0, "not the Trend owner");
    let mut none = settings(0, 0, 0);
    none.set_trend(true);
    let drawn = |h: &Hold| {
        let mut lane = [EMPTY; SPAN_COLS];
        h.draw_trend(&mut lane);
        lane.iter().any(|s| *s != EMPTY)
    };
    assert!(drawn(&h), "a range from the statistics: the trace is drawn");
    trend(&mut h, &reset, &none, &setup(true, true), true);
    assert_eq!(h.trend_points().count(), 1, "nothing chosen: no push (the range is cleared)");
    assert_eq!(h.trend_points().collect::<std::vec::Vec<_>>(), [5000], "the point stays");
    assert!(!drawn(&h), "no range: nothing drawn");
}

fn trend_drawn(h: &Hold) -> bool {
    let mut lane = [EMPTY; SPAN_COLS];
    h.draw_trend(&mut lane);
    lane.iter().any(|s| *s != EMPTY)
}

#[test]
fn a_chosen_kind_without_points_shows_an_empty_lane() {
    let mut tr = settings(1, 0, 0);
    tr.set_trend(true);
    let mut h = trend_hold();
    h.trend_push(5, 100, false);
    // Freq has a min / max of earlier runs, but no value in the last one
    let freq = freq_stats(&[Some(Value::MilliHz(2_000_000)), None]);
    assert!(freq.kind(Kind::Freq.index()).min().is_some());
    assert!(freq.kind(Kind::Freq.index()).cur().is_none());
    trend(&mut h, &freq, &tr, &setup(true, true), true);
    assert!(!trend_drawn(&h), "the points of kind 5 are not drawn on the scale of Freq");
}

#[test]
fn a_statistics_reset_empties_the_ring_whatever_is_chosen() {
    let mut tr = settings(1, 0, 0);
    tr.set_trend(true);
    let mut none = settings(0, 0, 0);
    none.set_trend(true);
    let mut h = trend_hold();
    let mut stats = freq_stats(&[Some(Value::MilliHz(1_000_000)), Some(Value::MilliHz(2_000_000))]);
    trend(&mut h, &stats, &tr, &setup(true, true), true);
    assert_eq!(h.trend_points().count(), 1);
    trend(&mut h, &stats, &none, &setup(true, true), true);
    // Setup / Source change: reset while no kind is chosen, two runs before a kind is chosen again
    stats.clear();
    for hz in [3_000_000, 4_000_000] {
        let mut all = [None; Kind::COUNT];
        all[Kind::Freq.index()] = Some(Value::MilliHz(hz));
        stats.push(&all, None);
    }
    trend(&mut h, &stats, &tr, &setup(true, true), true);
    assert_eq!(
        h.trend_points().collect::<std::vec::Vec<_>>(),
        [4000],
        "the points of the old statistics are gone"
    );
}

/// The hold with settled readings of `events` in 125000 clocks per channel, long after a change.
fn settled(events: [u32; 2]) -> CounterHold {
    let mut hold = CounterHold::NEW;
    for ch in ChannelId::BOTH {
        let raw = StatsRaw { events: events[ch.index()], ticks: 125_000, extremes: None };
        hold.filter(ch, raw, None, 10_000);
    }
    hold
}

/// The counter is of the FPGA alone: no record (a slow time base, no trigger) hides it.
#[test]
fn counter_reads_trigger_source_every_500_ms_while_on() {
    let hold = settled([3, 7]);
    let mut s = setup(true, true);
    s.trig_source = ChannelId::Ch2;
    let mut on = UserSettings::new();
    on.set(Setting::Counter, 1);
    let mut shown = CounterShown::NEW;
    let at = |at_ms, ch, milli_hz| CounterShown { at_ms, ch, milli_hz };
    counter(&mut shown, &hold, &on, &s, false, 499);
    assert_eq!(shown, at(0, ChannelId::Ch1, None), "not yet");
    counter(&mut shown, &hold, &on, &s, false, 500);
    assert_eq!(shown, at(500, ChannelId::Ch2, Some(7_000_000)));
    counter(&mut shown, &hold, &UserSettings::new(), &s, false, 5000);
    assert_eq!(shown, at(500, ChannelId::Ch2, Some(7_000_000)), "Counter off");
    s.ch[1].on = false;
    counter(&mut shown, &hold, &on, &s, false, 1000);
    assert_eq!(shown, at(1000, ChannelId::Ch2, None), "trigger source channel off");
    s.trig_source = ChannelId::Ch1;
    counter(&mut shown, &hold, &on, &s, false, 1500);
    assert_eq!(shown, at(1500, ChannelId::Ch1, Some(3_000_000)));
    counter(&mut shown, &hold, &on, &s, true, 1600);
    assert_eq!(shown.milli_hz, None, "DMM or GEN screen");
    counter(&mut shown, &hold, &on, &s, false, 1700);
    assert_eq!(shown, at(1700, ChannelId::Ch1, Some(3_000_000)), "back at once");
}

/// `AcqRegs::interleave` with CH2 on or off.
fn lanes(s: &Setup, ch2: bool) -> bool {
    let mut s = *s;
    s.ch[1].on = ch2;
    s.acq().derive().regs.interleave
}

/// After a V/div, offset, coupling, invert, on/off, bandwidth limit or probe change the source
/// channel has no counter value for 810 ms (longer for a slow signal), on the screen and in the
/// update the USB replies read; the other channel keeps its value.
#[test]
fn counter_has_no_value_until_810_ms_after_a_front_end_change() {
    let raw = measure::StatsRaw { events: 67, ticks: 67 * 125_000, extremes: None }; // 1 kHz
    let slow = measure::StatsRaw { events: 1, ticks: 25_000_000, extremes: None }; // 5 Hz
    let (mut s, mut user) = (setup(true, true), UserSettings::new());
    user.set(Setting::Counter, 1);
    let (mut hold, mut shown, mut t) = (CounterHold::NEW, CounterShown::NEW, 10_000);
    // one measure tick: the updates as the fw stores them, then the screen value
    let mut tick = |s: &Setup, user: &UserSettings, raw: measure::StatsRaw, ms: u32| {
        hold.track(s, user, ms);
        let ml = [0, 1].map(|c| {
            update(10, 3).map(|u| Update {
                stats: hold.filter(scope_core::channel::ChannelId::BOTH[c], raw, None, ms),
                ..u
            })
        });
        counter(&mut shown, &hold, user, s, false, ms);
        (shown.milli_hz, ml.map(|m| measure::counter_milli_hz(&m.unwrap().stats)))
    };
    for step in 0..9 {
        match step {
            0 => {} // the first look: levels not known yet
            1 => s.ch[0].range += 1,
            2 => s.ch[0].pos += 20,
            3 => {
                s.ch[0].coupling = if s.ch[0].coupling == scope_core::fe::Coupling::Ac {
                    scope_core::fe::Coupling::Dc
                } else {
                    scope_core::fe::Coupling::Ac
                }
            }
            4 => user.set(Setting::Ch1Probe, 1 - user.get(Setting::Ch1Probe)),
            5 => s.ch[0].invert = !s.ch[0].invert,
            6 => s.ch[0].on = false,
            7 => s.ch[0].on = true,
            _ => s.bw_limit[0] = !s.bw_limit[0],
        }
        let ch2 = (step > 0).then_some(1_000_000);
        for dt in [0, 400, 809] {
            assert_eq!(tick(&s, &user, raw, t + dt), (None, [None, ch2]), "step {step} +{dt} ms");
        }
        // a channel that is off shows no counter value (readout), but its reading is back after the
        // hold
        let shown_back = s.ch[0].on.then_some(1_000_000);
        assert_eq!(
            tick(&s, &user, raw, t + 810),
            (shown_back, [Some(1_000_000); 2]),
            "step {step}: value back"
        );
        t += 10_000;
    }
    // CH2 off at the fastest rate: CH1 gets both ADC lanes, so it is held too although its own
    // settings stay, and until no pair of the other input is left. On the HDS2202 each lane keeps
    // its channel: CH1 is not held, CH2 as after any on/off
    s.tb = Tb::Ns5;
    let hds2202 = crate::board_facts::is_hds2202();
    assert_eq!(
        lanes(&s, false) != lanes(&s, true),
        !hds2202,
        "the setup must reach the two-lane rate"
    );
    for on in [false, true] {
        s.ch[1].on = on;
        if hds2202 {
            let ch1 = Some(1_000_000);
            for dt in [0, 809] {
                assert_eq!(tick(&s, &user, raw, t + dt), (ch1, [ch1, None]), "CH2 on {on}");
            }
            assert_eq!(tick(&s, &user, raw, t + 810), (ch1, [ch1; 2]), "CH2 on {on}: value back");
            t += 10_000;
            continue;
        }
        assert_eq!(tick(&s, &user, raw, t), (None, [None; 2]), "CH2 on {on}");
        assert_eq!(tick(&s, &user, raw, t + 1399), (None, [None; 2]), "CH2 on {on}");
        assert_eq!(
            tick(&s, &user, raw, t + 1400).1,
            [Some(1_000_000); 2],
            "CH2 on {on}: value back"
        );
        t += 10_000;
    }
    // 5 Hz: a wrong pair can stay up to 3 periods (600 ms) longer
    assert_eq!(tick(&s, &user, slow, t).1, [Some(5000); 2]);
    s.ch[0].range += 1;
    assert_eq!(tick(&s, &user, slow, t + 100).0, None);
    assert_eq!(tick(&s, &user, slow, t + 1509), (None, [None, Some(5000)]));
    assert_eq!(tick(&s, &user, slow, t + 1510), (Some(5000), [Some(5000); 2]));
}

/// 1 Hz, 100 mVpp from 50 mV/div to 1 V/div: the 5 events of the switching stay in the counter for
/// up to 40 of its ticks. Taken as a signal they are 2.18 kHz, and AUTO ends at 100 us/div.
#[test]
fn events_of_a_range_change_are_no_frequency_and_auto_waits_for_their_end() {
    let extremes = Some(measure::Extremes { min: -3, max: 4 });
    let switching = measure::StatsRaw { events: 5, ticks: 286_861, extremes };
    // the rows stay `raw` from the change on, or `raw` replaces the switching at the last time
    let series = |reads: &[(measure::StatsRaw, u32)]| {
        let (mut hold, user, mut s) = (CounterHold::NEW, UserSettings::new(), setup(true, false));
        hold.track(&s, &user, 0);
        s.ch[0].range += 1;
        let mut last = None;
        for (count, &(raw, ms)) in (0..).zip(reads) {
            hold.track(&s, &user, ms);
            let latches = Some(if raw == switching { 0 } else { count });
            let stats = hold.filter(ChannelId::Ch1, raw, latches, ms);
            last = update(3, 0).map(|u| Update { stats, ..u });
        }
        last.unwrap()
    };
    let shows = |u: Update| (measure::counter_milli_hz(&u.stats), u.stats.counter_unsure());
    let first = (switching, 10_000);
    assert_eq!(shows(series(&[first])), (None, false));
    // the extremes of a level block of the old range are none of the new one
    let extremes_at = |ms| series(&[first, (switching, ms)]).stats.extremes;
    assert_eq!([10_809, 10_810].map(extremes_at), [None, extremes]);
    for ms in [10_810, 10_950, 11_399] {
        assert_eq!(shows(series(&[first, (switching, ms)])), (None, true), "{ms}");
        let cleared = series(&[first, (measure::StatsRaw::default(), ms)]);
        assert_eq!(shows(cleared), (None, false), "{ms}: cleared");
        // a steady 150 Hz has its value, and AUTO its pass, after 810 ms
        let steady = measure::StatsRaw { events: 9, ticks: 7_500_000, extremes: None };
        let reads = [first, (steady, ms - 100), (steady, ms)];
        assert_eq!(shows(series(&reads)), (Some(150_000), false), "{ms}");
    }
    // 10 Hz: the counter tells it from the switching only by the time
    let slow = measure::StatsRaw { events: 1, ticks: 12_500_000, extremes: None };
    let reads = [first, (switching, 11_300), (slow, 11_400)];
    assert_eq!(shows(series(&reads)), (Some(10_000), false));
}

/// The counter value (mHz) and "unsure" of each read of CH1: the rows, their count of latched pairs
/// and the ms after a V/div change.
fn reads_after_a_change(
    reads: &[(StatsRaw, Option<u8>, u32)],
) -> std::vec::Vec<(Option<u64>, bool)> {
    reads_between_changes(&[], 10_000, reads)
}

/// The same with the reads `before` it, `gap_ms` after another change.
fn reads_between_changes(
    before: &[(StatsRaw, Option<u8>, u32)],
    gap_ms: u32,
    after: &[(StatsRaw, Option<u8>, u32)],
) -> std::vec::Vec<(Option<u64>, bool)> {
    let (mut hold, user, mut s) = (CounterHold::NEW, UserSettings::new(), setup(true, false));
    hold.track(&s, &user, 0);
    let mut read = |s: &Setup, &(raw, latches, ms): &(StatsRaw, Option<u8>, u32), from_ms: u32| {
        hold.track(s, &user, from_ms + ms);
        let shown = hold.filter(ChannelId::Ch1, raw, latches, from_ms + ms);
        (measure::counter_milli_hz(&shown), shown.counter_unsure())
    };
    for r in before {
        read(&s, r, 0);
    }
    s.ch[0].range += 1;
    let first = after.first().map_or(StatsRaw::default(), |r| r.0);
    read(&s, &(first, before.last().and_then(|r| r.1), 0), gap_ms);
    after.iter().map(|r| read(&s, r, gap_ms)).collect()
}

/// 1 Hz from 500 to 200 mV/div: many false events in the counter window of the change make a pair
/// that looks steady, 101 Hz. No event replaces it, so it is still read after the hold.
#[test]
fn many_false_events_of_a_range_change_are_no_frequency() {
    let burst = StatsRaw { events: 8, ticks: 9_903_245, extremes: None };
    assert_eq!(measure::counter_milli_hz(&burst), Some(100_977));
    let (none, unsure) = ((None, false), (None, true));
    let reads = [
        (StatsRaw::default(), Some(3), 100),
        (burst, Some(4), 200),
        (burst, Some(4), 800),
        (burst, Some(4), 900),
        (burst, Some(4), 1300),
        (StatsRaw::default(), Some(5), 1400),
    ];
    assert_eq!(reads_after_a_change(&reads), [none, none, none, unsure, unsure, none]);
    // a real 150 Hz gives a new pair in every window: no wait after the hold
    let steady = StatsRaw { events: 9, ticks: 7_500_000, extremes: None };
    let reads = [(steady, Some(9), 710), (steady, Some(10), 810)];
    assert_eq!(reads_after_a_change(&reads), [none, (Some(150_000), false)]);
}

/// 2 Hz after a V/div change: the first pair is a false event, from the load of the new edge
/// levels, and the next real one 322 ms later. It stays until the next two real events, and AUTO
/// took it for a signal of 3.1 Hz. The times are those of a simulation of the FPGA block.
#[test]
fn a_slow_signal_has_no_value_until_the_pair_with_a_false_event_is_replaced() {
    let pair = |ms: u32| measure::StatsRaw { events: 1, ticks: ms * 125_000, extremes: None };
    let (none, unsure) = ((None, false), (None, true));
    let reads = [
        (pair(322), Some(4), 750),
        (pair(322), Some(4), 850),
        (pair(322), Some(4), 1450),
        (pair(500), Some(5), 1550),
    ];
    assert_eq!(reads_after_a_change(&reads), [none, unsure, unsure, (Some(2000), false)]);
    // the false event can come up to 850 ms after the change: this pair is new, but began before
    let reads = [
        (measure::StatsRaw::default(), Some(15), 975),
        (pair(326), Some(0), 1075),
        (pair(326), Some(0), 1975),
    ];
    assert_eq!(reads_after_a_change(&reads), [none, unsure, unsure]);
    // 25 Hz, equal to the clock: a new pair in every window, so it counts before 1400 ms
    let reads = [(pair(40), Some(7), 960), (pair(40), Some(8), 1060), (pair(40), Some(8), 1160)];
    assert_eq!(
        reads_after_a_change(&reads),
        [unsure, (Some(25_000), false), (Some(25_000), false)]
    );
    // an image without the count: another value alone is no new pair, the time decides
    let reads = [(pair(322), None, 1000), (pair(500), None, 1550), (pair(500), None, 2597)];
    assert_eq!(reads_after_a_change(&reads), [unsure, unsure, (Some(2000), false)]);
    // a pair that never changes counts once a false event cannot be left for any period
    let settled_ms = measure::counter_settled_ms(0, 0);
    let reads = [1400, settled_ms - 1, settled_ms].map(|ms| (pair(500), Some(3), ms));
    assert_eq!(reads_after_a_change(&reads), [unsure, unsure, (Some(2000), false)]);
}

/// Below 3.73 Hz the FPGA has edge levels of two blocks, so their fourth load after a V/div change
/// can still give a false event: a pair of it and the next real one was shown as the frequency.
#[test]
fn a_false_event_of_levels_of_two_blocks_is_no_frequency() {
    let pair = |ms: u32| StatsRaw { events: 1, ticks: ms * 125_000, extremes: None };
    let (unsure, empty) = ((None, true), StatsRaw::default());
    // 3.7 Hz, 750 ms after another change: event at 882 ms, the next real one at 1039 ms
    let before = [(pair(270), Some(1), 100), (pair(270), Some(2), 700)];
    let after = [
        (pair(270), Some(3), 875),
        (empty, Some(4), 975),
        (empty, Some(4), 1075),
        (pair(156), Some(5), 1175),
        (pair(156), Some(5), 1575),
        (pair(270), Some(6), 1675),
    ];
    let shown = reads_between_changes(&before, 750, &after);
    assert_eq!(shown[3..], [unsure, unsure, (Some(3703), false)]);
    // 2.5 Hz, known before: event at 832 ms, its pair stays until 2039 ms
    let before = [(pair(400), Some(1), 8_900), (pair(400), Some(2), 9_700)];
    let after = [
        (pair(400), Some(3), 825),
        (empty, Some(4), 925),
        (pair(354), Some(5), 1325),
        (pair(354), Some(5), 2025),
        (pair(400), Some(6), 2125),
    ];
    let shown = reads_between_changes(&before, 10_000, &after);
    assert_eq!(shown[2..], [unsure, unsure, (Some(2500), false)]);
    // 4 Hz can have two long pairs only after the change: its wait is that of one block
    let before = [(pair(250), Some(1), 9_000), (pair(250), Some(2), 9_600)];
    let after = [
        (pair(321), Some(3), 125),
        (pair(500), Some(4), 825),
        (pair(500), Some(4), 1225),
        (pair(250), Some(5), 1325),
    ];
    let shown = reads_between_changes(&before, 10_000, &after);
    assert_eq!(shown[1..], [unsure, unsure, (Some(4000), false)]);
}

/// Source Math, AxB: a probe going from V to A changes unit and scale of the values, so the shown
/// ones and the statistics start over at once.
#[test]
fn a_probe_change_restarts_the_math_values() {
    let (s, t) = (setup(true, true), math_take(10));
    let mut user = settings(MAX, 2, 3);
    let mut shown = shown();
    let max = |r: &ReadoutShown| r.meas().of(Source::Math).and_then(|v| v[Kind::Max.index()]);
    shown.readout(&user, &[None, None], Some(&t), &s, 500, true);
    assert!(matches!(max(&shown), Some(Value::Product(_))));
    assert_eq!(shown.stats().kind(Kind::Max.index()).count, 1);
    user.set(Setting::Ch2Probe, 5);
    shown.readout(&user, &[None, None], Some(&t), &s, 600, false);
    assert_eq!(max(&shown), None, "V^2 values are no W");
    assert_eq!(shown.stats().kind(Kind::Max.index()).count, 0);
}

/// Two channel updates whose tones at `f_uhz` give Gain / Phase / Delay, `ch2` = the bin of CH2
/// (real and imaginary part) against a CH1 of phase 0.
fn tone_pair(f_uhz: u64, ch2: (i32, i32)) -> [Option<Update>; 2] {
    let rate = Setup::default().acq().derive().rate_milli_sps();
    let step = core::num::NonZeroU32::new(scope_core::bode::step_of(f_uhz, rate)).unwrap();
    let upd = |re, im| {
        let tone = Some(scope_core::tone::Bin { re, im, step });
        Update::of(Some(SignalLevels { tone, ..levels(10) }), None, Some(2), StatsRaw::default())
    };
    [upd(16384, 0), upd(ch2.0, ch2.1)]
}

/// An inverting amplifier at 1 kHz: the phase goes to and fro between 179.9 and -179.9 degrees and
/// the delay between -499.7 and 499.7 us. The average is half a period, not 0, and the Trend has no
/// jump of a period. A new generator frequency starts the statistics and the Trend again.
#[test]
fn delay_statistics_count_around_half_a_period_of_one_tone() {
    let s = setup(true, true);
    let (mut st, mut sh, mut h) = (settings(mask(&[Kind::Delay]), 0, 0), shown(), trend_hold());
    st.set_trend(true);
    let mut run = |f_uhz, ch2| {
        sh.readout(&st, &tone_pair(f_uhz, ch2), None, &s, 0, true);
        trend(&mut h, &sh.stats, &st, &s, true);
        let k = sh.stats.kind(Kind::Delay.index());
        // the shown times in units of 0.1 us
        let shown = [k.cur(), k.mean(), k.min(), k.max()]
            .map(|x| (x.unwrap() + 50_000).div_euclid(100_000));
        (k.count, shown, h.trend_points().collect::<std::vec::Vec<_>>())
    };
    let (ahead, behind) = ((-8192, 16), (-8192, -16));
    run(1_000_000_000, ahead);
    run(1_000_000_000, behind);
    let (count, shown, trend) = run(1_000_000_000, ahead);
    assert_eq!((count, shown), (3, [-4997, -4999, 4997, -4997]), "trend {trend:?}");
    assert!(trend.iter().all(|&ns| (ns + 500_000).abs() < 1000), "{trend:?}");
    let (count, shown, trend) = run(2_000_000_000, behind);
    assert_eq!((count, shown, trend.len()), (1, [2498; 4], 1), "another tone: {trend:?}");
}

#[test]
fn a_probe_change_restarts_the_gain_statistics() {
    let (s, ml) = (setup(true, true), tone_pair(1_000_000_000, (0, 8192)));
    let gain = mask(&[Kind::Gain]);
    let mut st = settings(gain, 0, 0);
    let mut sh = shown();
    sh.readout(&st, &ml, None, &s, 0, true);
    sh.readout(&st, &ml, None, &s, 500, true);
    let k = Kind::Gain.index();
    let (before, count) = (sh.stats.kind(k).cur(), sh.stats.kind(k).count);
    assert_eq!(count, 2);
    st.set(Setting::Ch2Probe, 1 - st.get(Setting::Ch2Probe));
    sh.readout(&st, &ml, None, &s, 1000, true);
    let after = sh.stats.kind(k);
    assert_ne!(after.cur(), before, "the probe factor is in the Gain value");
    assert_eq!(after.count, 1, "the old factor's values are gone");
    assert_eq!(
        (after.min(), after.max()),
        (after.cur(), after.cur()),
        "min and max hold the new factor only"
    );
}

#[test]
fn a_probe_change_restarts_the_math_source_statistics() {
    let (s, t) = (setup(true, true), math_take(10));
    let mut st = settings(MAX, 2, 1);
    let mut sh = shown();
    sh.readout(&st, &[None, None], Some(&t), &s, 0, true);
    sh.readout(&st, &[None, None], Some(&t), &s, 500, true);
    let k = Kind::Max.index();
    assert_eq!(sh.stats.kind(k).count, 2);
    st.set(Setting::Ch1Probe, 1 - st.get(Setting::Ch1Probe));
    sh.readout(&st, &[None, None], Some(&t), &s, 1000, true);
    let after = sh.stats.kind(k);
    assert_eq!(after.count, 1, "the old factor's values are gone");
    assert_eq!((after.min(), after.max()), (after.cur(), after.cur()));
}

/// The Math result `t` with the power values of measurement `seq`, `mean` that of the product.
fn with_power(t: &MathMeas, mean: i32, seq: u32) -> MathMeas {
    MathMeas { power: Some(Power { rms: [20_000; 2], mean, seq }), ..*t }
}

/// CH1 a voltage and CH2 a current (probe option 5), Math AxB, both channels with 10 periods.
fn power_inputs() -> (UserSettings, Setup, [Option<Update>; 2], MathMeas) {
    let timing = scope_core::meas_stream::TimingResult {
        rising: 11,
        last_rise: 10 * 100 * 256,
        ..Default::default()
    };
    let channel = || Update::of(Some(levels(1000)), Some(timing), None, StatsRaw::default());
    let mut s = settings(mask(&[Kind::Apparent, Kind::PowerFactor]), 2, 3);
    s.set(Setting::Ch2Probe, 5);
    (s, setup(true, true), [channel(), channel()], with_power(&math_take(1000), 10_000, 1))
}
const POWER: [usize; 2] = [Kind::Apparent.index(), Kind::PowerFactor.index()];

/// Both power kinds have a value with Source Math, AxB and one voltage and one current probe, and
/// none at another Source, Math choice or probe pair.
#[test]
fn power_kinds_need_the_product_of_a_voltage_and_a_current() {
    let (good, st, ml, t) = power_inputs();
    let read = |s: &UserSettings| {
        let mut sh = shown();
        sh.readout(s, &ml, Some(&t), &st, 500, true);
        POWER.map(|k| sh.meas.values[k].is_some())
    };
    assert_eq!(read(&good), [true; 2]);
    let changed = |f: &dyn Fn(&mut UserSettings)| {
        let mut s = good;
        f(&mut s);
        read(&s)
    };
    assert_eq!(changed(&|s| s.set(Setting::Ch2Probe, 0)), [false; 2], "two voltages");
    assert_eq!(changed(&|s| s.set(Setting::Ch1Probe, 5)), [false; 2], "two currents");
    assert_eq!(changed(&|s| s.set_math(1)), [false; 2], "a sum");
    assert_eq!(changed(&|s| s.set_math(0)), [false; 2], "Math off");
    assert_eq!(changed(&|s| s.set(Setting::MeasureSource, 0)), [false; 2], "Source CH1");
}

/// A+B of a channel at the rail and a small one stays inside the code range (its Max looks
/// measured): no value of Source Math then, while a trace off the screen below the rail keeps them.
#[test]
fn math_source_has_no_value_with_a_channel_at_the_rail() {
    let kinds = [Kind::Max, Kind::Mean, Kind::Rms];
    let read = |c: usize, min: i8, max: i8| {
        let mut ml = [update(10, 0), update(10, 0)];
        let u = ml[c].as_mut().unwrap();
        (u.levels.min, u.levels.max) = (min, max);
        let mut sh = shown();
        let s = settings(mask(&kinds), 2, 1);
        sh.readout(&s, &ml, Some(&math_take(10)), &setup(true, true), 500, true);
        kinds.map(|k| sh.meas.values[k.index()])
    };
    for c in 0..2 {
        assert_eq!(read(c, -10, 119), [None; 3], "CH{} at the top", c + 1);
        assert_eq!(read(c, -118, 30), [None; 3], "CH{} at the bottom", c + 1);
        assert!(read(c, -110, 110).iter().all(Option::is_some), "CH{} off the screen", c + 1);
    }
}

/// A channel cut at the rail has a tone of the right frequency and a wrong amplitude: Gain, Phase
/// and Delay read '-' and are not counted, and a Bode point gets no gain (`pair_gain`).
#[test]
fn pair_kinds_have_no_value_with_a_channel_at_the_rail() {
    let kinds = [Kind::Gain, Kind::Phase, Kind::Delay];
    let (s, st) = (setup(true, true), settings(mask(&kinds), 0, 0));
    let good = tone_pair(1_000_000_000, (0, 8192));
    for c in 0..2 {
        let mut cut = good;
        cut[c].as_mut().unwrap().levels.max = 119;
        let mut sh = shown();
        sh.readout(&st, &good, None, &s, MEAS_SHOW_MS, true);
        assert!(kinds.iter().all(|k| sh.meas.values[k.index()].is_some()));
        sh.readout(&st, &cut, None, &s, 2 * MEAS_SHOW_MS, true);
        assert_eq!(kinds.map(|k| sh.meas.values[k.index()]), [None; 3], "CH{} cut", c + 1);
        assert_eq!(kinds.map(|k| sh.stats.kind(k.index()).count), [1; 3], "CH{} cut", c + 1);
        assert_eq!(measure::pair_gain(&cut, &s, ChannelId::each(|c| st.probe(c))), None);
    }
}

/// A-B of two signals too fast for the time base shows the edges of their aliases: Source Math has
/// no frequency and no times then, and keeps its levels.
#[test]
fn math_source_has_no_times_of_an_aliased_channel() {
    let kinds = [Kind::Freq, Kind::Period, Kind::PosWidth];
    let (s, st) = (setup(true, true), settings(MAX | mask(&kinds), 2, 1));
    let mut t = math_take(1000);
    t.run.timing = Some(scope_core::meas_stream::TimingResult {
        rising: 11,
        last_rise: 10 * 100 * 256,
        high: scope_core::meas_stream::Sums { sum: 50 * 256, count: 1 },
        ..Default::default()
    });
    let mut ml = [update(1000, 0), update(1000, 0)];
    let read = |ml: &[Option<Update>; 2]| {
        let mut sh = shown();
        sh.readout(&st, ml, Some(&t), &s, MEAS_SHOW_MS, true);
        assert!(sh.meas.values[Kind::Max.index()].is_some());
        kinds.map(|k| sh.meas.values[k.index()].is_some())
    };
    assert_eq!(read(&ml), [true; 3]);
    ml[1].as_mut().unwrap().aliased = true;
    assert_eq!(read(&ml), [false; 3]);
}

/// A change of a probe or of the Math choice starts the statistics of the power kinds over.
#[test]
fn a_probe_or_math_change_restarts_the_power_statistics() {
    let (s, st, ml, t) = power_inputs();
    let mut scaled = s;
    scaled.set(Setting::Ch2Probe, 4);
    let mut sum = s;
    sum.set_math(1);
    for (next, count) in [(scaled, 1), (sum, 0)] {
        let mut sh = shown();
        sh.readout(&s, &ml, Some(&t), &st, 0, true);
        sh.readout(&s, &ml, Some(&with_power(&t, 10_000, 2)), &st, 500, true);
        assert_eq!(POWER.map(|k| sh.stats.kind(k).count), [2; 2]);
        sh.readout(&next, &ml, Some(&with_power(&t, 10_000, 3)), &st, 1000, true);
        assert_eq!(POWER.map(|k| sh.stats.kind(k).count), [count; 2]);
    }
}

/// The Trend of the apparent power counts in milli-codes of the product, that of the power factor
/// in 1/1000: neither saturates.
#[test]
fn trend_draws_the_power_kinds() {
    let (s, st, ml, t) = power_inputs();
    for kind in [Kind::Apparent, Kind::PowerFactor] {
        let mut s = s;
        s.set_measures(mask(&[kind]));
        s.set_trend(true);
        let (mut sh, mut h) = (shown(), trend_hold());
        sh.readout(&s, &ml, Some(&t), &st, 500, true);
        trend(&mut h, sh.stats(), &s, &st, true);
        let points = h.trend_points().collect::<std::vec::Vec<_>>();
        assert!(matches!(points[..], [1..=1_648_000]), "{kind:?}: {points:?}");
    }
}

/// Between two measurements of the power values the shown ones, their statistics and the Trend
/// stay, while the Math kinds count every run; without power values (a clipped run) none is shown
/// at once, also before the next new result.
#[test]
fn power_kinds_count_each_measurement_once() {
    let (mut s, st, ml, t) = power_inputs();
    s.set_measures(mask(&[Kind::Apparent, Kind::PowerFactor, Kind::Mean]));
    let mut pf = s;
    pf.set_measures(mask(&[Kind::PowerFactor]));
    pf.set_trend(true);
    let (mut sh, mut h) = (shown(), trend_hold());
    let mut tick = |t: &MathMeas, ms, fresh| {
        sh.readout(&s, &ml, Some(t), &st, ms, fresh);
        trend(&mut h, sh.stats(), &pf, &st, fresh);
        let k = POWER.map(|k| sh.stats().kind(k));
        let mean = sh.stats().kind(Kind::Mean.index()).count;
        (POWER.map(|k| sh.meas.values[k]), k, mean, h.trend_points().count())
    };
    let first = tick(&t, 500, true);
    // the Math stream has another mean already
    let levels = t.run.levels.map(|l| SignalLevels { sum: l.sum / 4, ..l });
    let later = MathMeas { run: RunMeas { levels, ..t.run }, ..t };
    let between = tick(&later, 1000, true);
    assert_eq!((between.0, between.1, between.3), (first.0, first.1, first.3));
    assert_eq!((first.2, between.2), (1, 2));
    let whole = tick(&with_power(&later, 2_500, 2), 1500, true);
    let value = |v: Option<Value>| scope_core::measure::raw(v.unwrap());
    let (old, new) = (value(first.0[1]), value(whole.0[1]));
    assert!((old - 4 * new).abs() <= 4, "{old} {new}");
    let k = whole.1[1];
    assert_eq!((k.count, k.min(), k.max()), (2, Some(new), Some(old)));
    assert_eq!(whole.3, first.3 + 1);
    let gone = tick(&MathMeas { power: None, ..later }, 2000, false);
    assert_eq!((gone.0, gone.1[1].count, gone.3), ([None; 2], 2, whole.3));
}

/// A held record keeps the counter of its own time when another signal comes to the input after the
/// STOP, also when it is measured again; a new record takes the new counter.
#[test]
fn a_held_record_keeps_the_counter_of_its_signal() {
    let mut hold = CounterHold::NEW;
    let read = |events| StatsRaw { events, ticks: 8_000_000, extremes: None };
    hold.last = [read(64); 2];
    assert_eq!(hold.of_record(7, 1, false), [read(64); 2]);
    hold.last = [read(64_000); 2];
    assert_eq!(hold.of_record(7, 1, true), [read(64); 2]);
    assert_eq!(hold.of_record(7, 2, true), [read(64); 2], "measured again");
    assert_eq!(hold.of_record(8, 3, false), [read(64_000); 2]);
}
