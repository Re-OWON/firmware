//! AUTO on one signal: range, position and the search for the timebase.

use super::*;

/// The way back of the flat look (`resume_tb`) ends with a pass at the timebase of a period that
/// shows it: a later pass without one searches on from its own timebase. Else the search leaves out
/// the timebases up to that of the flat pass, and a signal there is found late or not at all.
#[test]
fn a_period_ends_the_resume_of_the_flat_look() {
    let mut a = Autoset::new();
    a.pass = 1;
    assert_eq!(a.next_tb(TB_DEFAULT, &sine(0, 0, None)), (TB_FAST, true));
    a.pass = 2;
    let own = fit_tb(1_000_000);
    assert_eq!(a.next_tb(TB_FAST, &sine(60, 0, Some(1_000_000))), (own, true));
    assert_eq!(a.next_tb(own, &sine(60, 0, Some(1_000_000))), (own, true));
    assert_eq!(a.next_tb(Tb::Us2, &sine(60, 0, None)), (Tb::Us20, true));
}

#[test]
fn small_ac_on_large_dc_converges_on_screen() {
    // 2 V DC + 0.4 Vpp at 1 V/div; 5 V rail + 1 Vpp ripple; 1 Vpp on +1 V from 200 mV/div pos 0
    // (its top sits at the +119 rail, which a clip limit of 120 would not flag: AUTO would end
    // at 200 mV/div with the signal off screen).
    let r200 = VDIV_UV.iter().position(|&v| v == 200_000).unwrap() as u8;
    let def = Setup::default().ch[0].range;
    for (dc, vpp, r0) in
        [(2_000_000i64, 400_000i64, def), (5_000_000, 1_000_000, def), (1_000_000, 1_000_000, r200)]
    {
        let mut a = Autoset::new();
        let mut u = Setup::default();
        u.ch[0].range = r0;
        u.tb = fit_tb(1_000_000_000); // as on the unit: no timebase change gives the extra pass
        let mut s = Autoset::begin(&u);
        s.ch[1].on = false;
        let mut done = None;
        for _ in 0..MAX_PASSES {
            let m = adc_view(&s, dc, vpp, 1_000_000_000);
            match a.step(&s, [Some(m), None]) {
                Step::Again(n) => s = n,
                Step::Done(n) => {
                    done = Some((n, a.pass));
                    break;
                }
            }
        }
        let (n, passes) = done.expect("bounded");
        assert!(passes < MAX_PASSES, "dc {dc} hit MAX_PASSES");
        let v = adc_view(&n, dc, vpp, 1_000_000_000);
        assert!(v.level.top < CLIP_CODE && v.level.base > -CLIP_CODE, "dc {dc} clipped {v:?}");
        assert!(
            v.level.top <= 4 * PX_PER_DIV as i8 && v.level.base >= -4 * PX_PER_DIV as i8,
            "dc {dc} off screen {v:?}"
        );
        assert_eq!(n.tb, fit_tb(1_000_000_000), "dc {} passes {} {:?}", dc, passes, n.ch[0]);
    }
}

/// One channel on with the halves trim: the measure levels end at +-115 (`Fe::top_code`),
/// below CLIP_CODE. A 100 codes p2p on 140 codes of DC peaks at 190: seen as top 115 it would
/// pass for no clip and the pass would end with the top flattened at the rail (trace top 115,
/// off screen); the clip limit from the top code steps the range up.
#[test]
fn a_peak_beyond_a_low_rail_is_clipped_by_the_top_code() {
    {
        let mut u = Setup::default();
        u.ch[1].on = false;
        u.tb = fit_tb(1_000_000_000);
        let mut s = Autoset::begin(&u);
        let code_uv = i64::from(VDIV_UV[s.ch[0].range as usize]) / i64::from(PX_PER_DIV);
        let (dc, vpp) = (140 * code_uv, 100 * code_uv);
        let mut a = Autoset::new();
        a.set_top_code(115);
        let mut done = None;
        for _ in 0..MAX_PASSES {
            let m = adc_view_rails(&s, dc, vpp, 1_000_000_000, (-115, 115));
            match a.step(&s, [Some(m), None]) {
                Step::Again(n) => s = n,
                Step::Done(n) => {
                    done = Some(n);
                    break;
                }
            }
        }
        let v = adc_view_rails(&done.expect("bounded"), dc, vpp, 1_000_000_000, (-115, 115));
        let on_screen =
            v.level.top <= 4 * PX_PER_DIV as i8 && v.level.base >= -4 * PX_PER_DIV as i8;
        assert!(on_screen && v.level.top < 113, "{v:?}");
    }
}

#[test]
fn clip_limit_from_the_top_code() {
    let at = |top: i16| {
        let mut a = Autoset::new();
        a.set_top_code(top);
        a.clip_limit()
    };
    assert_eq!([at(115), at(119), at(124), at(127)], [113, 117, 117, 117]);
    let l = LevelSample { mean_milli_code: 0, p2p: 0, top: 113, base: 113 };
    assert!(l.clipped_at(113) && !l.clipped());
}

#[test]
fn ch_meas_counts_from_the_gnd_marker() {
    // mean relative to the GND marker: record mean 30 codes, trace at +10 -> 20 codes above
    // GND; p2p = max - min.
    let mut s = Setup::default();
    s.ch[0].pos = 10;
    let l = crate::meas_stream::SignalLevels {
        n: 600,
        min: 10,
        max: 50,
        top: 50,
        base: 10,
        sum: 600 * 30,
        sq: 0,
        tone: None,
    };
    let u = crate::measure::Update {
        levels: l,
        timing: None,
        run_mean: None,
        stats: Default::default(),
    };
    let c = ch_meas(&u, &s, ChannelId::Ch1);
    assert_eq!(
        (c.level.p2p, c.level.top, c.level.base, c.level.mean_milli_code, c.period_ps),
        (40, 50, 10, 20_000, None)
    );
    // settle: never below 3 updates + 1, grows with the record time at slow timebases.
    s.tb = Tb::Ns5;
    assert_eq!(settle_ms(&s), 400);
    let mut slow = s;
    slow.tb = TB_NO_EDGE_MAX;
    let rec = slow.acq().record_ms();
    assert!(rec > SETTLE_UPDATE_MS);
    assert_eq!(u64::from(settle_ms(&slow)), 3 * rec + SETTLE_UPDATE_MS);
    // a pass reads only after a forced record of the new setup can have come (flat input)
    assert_eq!(fresh_ms(&s), 400 + AUTO_TIMEOUT_MS as u32);
    assert!(fresh_ms(&s) > 537 + 8, "past 2^26 + 2^20 clocks at 125 MHz");
    assert_eq!(fresh_ms(&slow), settle_ms(&slow) + AUTO_TIMEOUT_MS as u32);
}

/// Autoset keeps the user's Acquisition (Peak stays Peak through begin and the passes).
#[test]
fn begin_keeps_the_users_peak() {
    for peak in [false, true] {
        let user = Setup {
            mode: if peak { crate::setup::AcqMode::Peak } else { crate::setup::AcqMode::Sample },
            tb: Tb::S50,
            ..Setup::default()
        };
        let s = Autoset::begin(&user);
        assert_eq!(s.mode.is_peak(), peak);
        let mut a = Autoset::new();
        match a.step(&s, [None, None]) {
            Step::Again(n) | Step::Done(n) => assert_eq!(n.mode.is_peak(), peak),
        }
    }
}

#[test]
fn range_timebase_and_position_fit_the_signal() {
    // 2 Vpp -> 500 mV/div (4 div), 3 Vpp -> 1 V/div (5 div = 5 V >= 3 V; 500 mV x 5 = 2.5 V too
    // small).
    assert_eq!(VDIV_UV[fit_range(2_000_000, 0) as usize], 500_000);
    assert_eq!(VDIV_UV[fit_range(3_000_000, 0) as usize], 1_000_000);
    assert_eq!(fit_range(u64::MAX / 8, 0), RANGE_MAX);
    assert_eq!(fit_range(0, 0), RANGE_MIN);
    // 1 kHz (1 ms): 2 periods need 12 div >= 2 ms -> 200 us/div (12 x 200 us = 2.4 ms).
    assert_eq!(fit_tb(1_000_000_000).label(), "200us");
    assert_eq!(fit_tb(1), Tb::Ns5);
    // Mean +50 codes at 1 V/div, new 500 mV/div -> +100 px -> pos clamped to -75.
    assert_eq!(centre_pos(50_000, 1_000_000, 500_000), -POS_SPAN);
    assert_eq!(centre_pos(-20_000, 1_000_000, 1_000_000), 20);
}

#[test]
fn sine_1khz_2vpp_converges() {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&Setup::default());
    s.ch[1].on = false;
    // Pass 1 at 1 V/div: 2 Vpp = 50 codes, 1 kHz.
    let Step::Again(n) = a.step(&s, [Some(sine(50, 0, Some(1_000_000_000))), None]) else {
        panic!("range changes")
    };
    assert_eq!(VDIV_UV[n.ch[0].range as usize], 500_000);
    assert_eq!(n.tb, s.tb, "timebase waits for the final range");
    // Pass 2 at 500 mV/div: 100 codes.
    let Step::Again(n2) = a.step(&n, [Some(sine(100, 0, Some(1_000_000_000))), None]) else {
        panic!("tb changes")
    };
    assert_eq!(n2.tb.label(), "200us");
    // Pass 3: nothing changes -> Done.
    let Step::Done(f) = a.step(&n2, [Some(sine(100, 0, Some(1_000_000_000))), None]) else {
        panic!("done")
    };
    assert_eq!(
        (f.trig_source, f.slope, f.sweep, f.trig_level_px, f.h_pos_ps),
        (ChannelId::Ch1, Slope::Rising, Sweep::Auto, 0, 0)
    );
    assert_eq!(f, n2);
}

#[test]
fn clipped_steps_up_and_offset_is_centred() {
    let mut a = Autoset::new();
    let mut s = Setup::default();
    s.ch[0].range = 6; // 50 mV/div
    let clip = ChMeas {
        level: LevelSample { p2p: 250, top: 127, base: -128, mean_milli_code: 0 },
        min: -128,
        period_ps: None,
        record_ps: None,
        hidden: false,
    };
    let Step::Again(n) = a.step(&s, [Some(clip), None]) else { panic!() };
    assert_eq!(n.ch[0].range, 8, "x4 up");
    // At 200 mV/div (8 mV/code): 40 codes p2p = 320 mV with a +20-code mean (+160 mV).
    let above = ChMeas { min: 0, ..sine(40, 20_000, Some(10_000_000)) };
    let Step::Again(n2) = a.step(&n, [Some(above), None]) else { panic!() };
    // 320 mVpp -> 100 mV/div (3.2 div); middle 160 mV = 40 px at 100 mV/div -> pos -40, level
    // +40.
    assert_eq!(
        (VDIV_UV[n2.ch[0].range as usize], n2.ch[0].pos, n2.trig_level_px),
        (100_000, -40, 40)
    );
}

#[test]
fn a_tall_record_without_edges_searches_slower_then_ends_at_that_of_a_slow_signal() {
    let mut a = Autoset::new();
    let mut s = Setup::default();
    s.ch[1].on = false;
    s.tb = Tb::Ms1;
    let slow = sine(100, 0, None);
    let Step::Again(n) = a.step(&s, [Some(slow), None]) else { panic!() };
    assert_eq!(n.tb, Tb::Ms10);
    let Step::Again(n) = a.step(&n, [Some(slow), None]) else { panic!() };
    assert_eq!(n.tb, Tb::Ms100);
    let Step::Done(f) = a.step(&n, [Some(slow), None]) else {
        panic!("search ends at TB_NO_EDGE_MAX")
    };
    assert_eq!(f.tb, TB_PART);
}

/// The search looks at TB_NO_EDGE_MAX last from every start (a 1 Hz sine is found only there).
#[test]
fn no_edge_search_ends_on_tb_no_edge_max_from_every_start() {
    for (start, want) in [
        (Tb::Us200, [Some(Tb::Ms2), Some(Tb::Ms100), None]),
        (Tb::Us500, [Some(Tb::Ms5), Some(Tb::Ms100), None]),
        (Tb::Us50, [Some(Tb::Us500), Some(Tb::Ms5), Some(Tb::Ms100)]),
        (Tb::Ms1, [Some(Tb::Ms10), Some(Tb::Ms100), None]),
    ] {
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[1].on = false;
        s.tb = start;
        let slow = sine(100, 0, None);
        let mut n = s;
        let mut seen = [None; 3];
        for (i, w) in want.iter().enumerate() {
            match a.step(&n, [Some(slow), None]) {
                Step::Again(m) => {
                    assert!(w.is_some(), "start {start:?}: look {i} past the end");
                    seen[i] = Some(m.tb);
                    n = m;
                }
                Step::Done(f) => {
                    assert_eq!((*w, f.tb), (None, TB_PART), "start {start:?}: ends after {seen:?}");
                    break;
                }
            }
        }
        assert_eq!(seen, want, "start {start:?}");
    }
}

#[test]
fn flat_record_at_a_fast_timebase_searches_slower() {
    // A 200 Hz 400 mVpp square from a 20 kHz setup (10 us/div, 1 V/div): the pass record holds
    // one level (p2p 0, mean -5 codes), so the search must go on to slower timebases.
    let mut a = Autoset::new();
    let mut s = Setup::default();
    s.ch[1].on = false;
    s.tb = Tb::Us5;
    let Step::Again(mut n) = a.step(&s, [Some(sine(0, -5_000, None)), None]) else {
        panic!("flat searches")
    };
    assert_eq!(n.tb, Tb::Us50);
    let mean_mc = -200_000 / vdiv_uv(n.ch[0].range) as i32 * 25_000;
    // once the looks for a faster signal, then on from there
    for tb in [TB_FAST, TB_MIDDLE, Tb::Us500] {
        let Step::Again(next) = a.step(&n, [Some(sine(0, mean_mc, None)), None]) else { panic!() };
        assert_eq!(next.tb, tb);
        n = next;
    }
    let Step::Again(n) = a.step(&n, [Some(sine(10, 0, Some(5_000_000_000))), None]) else {
        panic!("edges: zoom")
    };
    assert_eq!(
        (n.tb, n.ch[0].range < s.ch[0].range),
        (Tb::Us500, true),
        "range first, timebase waits"
    );
    let (Step::Again(f) | Step::Done(f)) =
        a.step(&n, [Some(sine(100, 0, Some(5_000_000_000))), None]);
    assert_eq!(f.tb, fit_tb(5_000_000_000), "edges found -> period fit");
    let mut b = Autoset::new();
    let mut g = s;
    g.tb = TB_NO_EDGE_MAX;
    let Step::Again(look) = b.step(&g, [Some(sine(0, 0, None)), None]) else {
        panic!("flat: a closer look")
    };
    let Step::Done(d) = b.step(&look, [Some(sine(0, 0, None)), None]) else {
        panic!("flat at the search end = done")
    };
    assert_eq!((d.tb, d.ch[0].range), (TB_DEFAULT, g.ch[0].range));
}

#[test]
fn flat_channel_keeps_range_and_source_follows_the_signal() {
    let mut a = Autoset::new();
    let s = Setup::default();
    let m = [Some(sine(2, -1_000, None)), Some(sine(100, 0, Some(1_000_000_000)))];
    let Step::Again(look) = a.step(&s, m) else { panic!("flat CH1: a closer look") };
    assert!(look.ch[0].range < s.ch[0].range && look.trig_source == ChannelId::Ch2);
    // 1 code below GND at 1 V/div, the same 2 codes of noise at the look's range
    let mean_mc = -40_000 * 25_000 / vdiv_uv(look.ch[0].range) as i32;
    let m = [Some(sine(2, mean_mc, None)), m[1]];
    // off GND at the look's range: looked at again, `MAX_LOOKS` times in all
    for _ in 1..MAX_LOOKS {
        let Step::Again(n) = a.step(&look, m) else { panic!("another look") };
        assert_eq!(n.ch[0], look.ch[0]);
    }
    let (Step::Again(f) | Step::Done(f)) = a.step(&look, m);
    assert_eq!(
        (f.ch[0].range, f.ch[0].pos, f.trig_source),
        (s.ch[0].range, 1, ChannelId::Ch2),
        "flat CH1: range kept, mean centred"
    );
}

#[test]
fn source_is_the_channel_with_edges() {
    let mut a = Autoset::new();
    let s = Setup::default();
    let r = a.step(&s, [Some(sine(20, 0, None)), Some(sine(100, 0, Some(1_000_000)))]);
    let (Step::Again(n) | Step::Done(n)) = r;
    assert_eq!(n.trig_source, ChannelId::Ch2);
    assert_eq!(
        n.ch[0].range,
        s.ch[0].range - 2,
        "20 codes = 800 mV at 1 V/div -> 200 mV/div (4 div)"
    );
}

#[test]
fn a_trigger_source_that_is_off_does_not_stop_the_search() {
    // CH1 on, CH2 off but the trigger source: a slow square looks flat at 10 us/div, and AUTO
    // triggers on CH1.
    let mut a = Autoset::new();
    let mut s = Setup { tb: Tb::Us5, trig_source: ChannelId::Ch2, ..Setup::default() };
    s.ch[1].on = false;
    let Step::Again(n) = a.step(&s, [Some(sine(0, -5_000, None)), None]) else {
        panic!("flat CH1 ends without a search")
    };
    assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, Tb::Us50));
    let (Step::Again(n) | Step::Done(n)) = Autoset::new().step(
        &Setup { trig_source: ChannelId::Ch2, ..Setup::default() },
        [Some(sine(0, 0, None)); 2],
    );
    assert_eq!(n.trig_source, ChannelId::Ch2, "both on and flat: the user's source stays");
}

/// A tone at a multiple of the sample rate is a flat record or a slow alias at the user's
/// timebase; AUTO still ends on its own period and height. 500 us/div samples at 500 kSa/s.
#[test]
fn a_tone_above_the_sample_rate_is_found() {
    for (f, vpp) in [
        (1e6, 2e6),
        (1e7, 2e6),
        (1.000_1e6, 2e6),
        (1e6, 4e5),
        (1e7, 4e5),
        (1.000_1e6, 4e5),
        (3e7, 6e6),
    ] {
        for tb in [TB_DEFAULT, Tb::Us500, Tb::Us50, Tb::Ns200] {
            let (n, passes) = auto_on(tb, [(f, vpp), (0.0, 0.0)]);
            let at = std::format!(
                "{f} Hz {vpp} uV from tb {tb:?}: tb {:?} range {} passes {passes}",
                n.tb,
                n.ch[0].range
            );
            assert_eq!(
                (n.tb, n.ch[0].range),
                (fit_tb((1e12 / f) as u64), fit_range(vpp as u64, 0)),
                "{at}"
            );
            let p = sine_meas(&n, ChannelId::Ch1, f, vpp).period_ps.expect("a period") as f64;
            assert!((p * f / 1e12 - 1.0).abs() < 0.01 && passes <= 5, "{at}: period {p} ps");
        }
    }
}

/// Five clipped passes from the smallest range and the fit leave the search no passes to reach
/// its end: the timebase is then the one for a slow signal, as the record is tall, not where the
/// search stood.
#[test]
fn passes_used_up_on_a_tall_record_without_a_period_end_at_that_of_a_slow_signal() {
    let mut a = Autoset::new();
    let mut s = Setup::default();
    s.ch[1].on = false;
    (s.ch[0].range, s.tb) = (RANGE_MIN, Tb::Ns5);
    let end = loop {
        let m = ChMeas { period_ps: None, ..adc_view(&s, 0, 40_000_000, 0) };
        match a.step(&s, [Some(m), None]) {
            Step::Again(n) => s = n,
            Step::Done(n) => break n,
        }
    };
    assert_eq!((a.pass, end.tb), (MAX_PASSES, TB_PART));
}

#[test]
fn passes_are_bounded() {
    let mut a = Autoset::new();
    let mut s = Setup::default();
    s.ch[1].on = false;
    let (mut done, mut final_tb) = (false, Tb::Ns5);
    for i in 0..MAX_PASSES {
        // Alternating periods: never stable.
        let p = if i % 2 == 0 { 1_000_000 } else { 1_000_000_000 };
        match a.step(&s, [Some(sine(100, 0, Some(p))), None]) {
            Step::Again(n) => s = n,
            Step::Done(f) => {
                done = true;
                final_tb = f.tb;
                break;
            }
        }
    }
    assert!(done, "Done by MAX_PASSES");
    assert!(
        [1_000_000, 1_000_000_000].map(fit_tb).contains(&final_tb),
        "the end keeps one of the two fitted timebases: {final_tb:?}"
    );
}

/// Ten cycles of 1 kHz in 100 ms: the counter gives their mean rate, a tall record the period.
/// Noise on a part of a slope is as tall, but its levels are 2 codes apart: with its period
/// AUTO would end at 50 ns/div.
#[test]
fn a_tall_burst_keeps_the_period_of_its_cycles() {
    use crate::meas_stream::{SignalLevels, Sums, TimingResult};
    let s = Setup::default();
    let step_ps = 1_000_000_000_000_000 / s.acq().derive().rate_milli_sps();
    let last_rise = (9 * 1_000_000_000 / step_ps * 256) as i64;
    let rise = Sums { sum: 0, count: 10 };
    let update = |max: i8, top: i8| crate::measure::Update {
        levels: SignalLevels { n: 600, min: -max, max, top, base: -top, sum: 0, sq: 0, tone: None },
        timing: Some(TimingResult { rising: 10, last_rise, rise, ..TimingResult::default() }),
        run_mean: None,
        stats: crate::measure::StatsRaw { events: 10, ticks: 12_500_000 },
    };
    let tall = ch_meas(&update(50, 50), &s, ChannelId::Ch1);
    assert!(!tall.hidden && tall.period_ps.is_some_and(|p| p.abs_diff(1_000_000_000) < 1_000_000));
    for (max, top) in [(10, 10), (16, 1)] {
        let noise = ch_meas(&update(max, top), &s, ChannelId::Ch1);
        assert_eq!((noise.hidden, noise.period_ps), (true, Some(10_000_000_000)), "{max}");
    }
}

/// 0.5 Hz of 100 mVpp at 20 mV/div and 100 ms/div: the record is a part with one rise, and the
/// counter counts the noise near the peak. With its period AUTO goes back to the fast timebases and
/// can end there, with a flat line.
#[test]
fn a_part_of_a_slow_signal_does_not_take_the_period_of_its_noise() {
    use crate::meas_stream::{SignalLevels, Sums, TimingResult};
    let s = user_at(20_000, TB_NO_EDGE_MAX, [true, false]);
    let (n, max) = (600, 62);
    let rise = Sums { sum: 0, count: 1 };
    let part = crate::measure::Update {
        levels: SignalLevels { n, min: -max, max, top: max, base: -max, sum: 0, sq: 0, tone: None },
        timing: Some(TimingResult { rising: 1, rise, ..TimingResult::default() }),
        run_mean: None,
        stats: crate::measure::StatsRaw { events: 500, ticks: 12_500_000 },
    };
    assert_eq!(ch_meas(&part, &s, ChannelId::Ch1).period_ps, None);
}
