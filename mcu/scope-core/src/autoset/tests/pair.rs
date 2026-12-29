//! AUTO with a signal on both channels.

use super::*;

/// The same signal on both channels, a small one beside a large one, logic, and one far below
/// GND: AUTO ends with CH1 above CH2, each at the V/div (mV) that leaves room for both. CH1 at
/// -60 V stays below the middle of the screen at the largest range: both end centred.
#[test]
fn two_signals_end_apart() {
    let sine = |vpp_uv| Input::sine(1e3, vpp_uv);
    let small = Input { noise_codes: 3, noise_at_min: 19, ..sine(10e3) };
    let logic = Input { logic: true, ..sine(3.3e6) };
    let dc = |dc_uv, vpp_uv| Input { dc_uv, ..sine(vpp_uv) };
    for (inputs, mv, apart) in [
        ([small, small], [10, 10], true),
        ([sine(1e6), sine(1e6)], [500, 500], true),
        ([small, sine(1e6)], [10, 500], true),
        ([logic, logic], [2_000, 2_000], true),
        ([dc(-5e6, 2e6), sine(2e6)], [2_000, 1_000], true),
        ([dc(-60e6, 10e6), sine(2e6)], [10_000, 500], false),
    ] {
        let (n, passes, _) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), inputs);
        let at = std::format!("{inputs:?}: {passes} passes {n:?}");
        assert_eq!(n.ch.map(|c| vdiv_uv(c.range) / 1000), mv, "{at}");
        let uv = inputs.map(|i| {
            let low = if i.logic { 0.0 } else { i.dc_uv - i.vpp_uv / 2.0 };
            (low, low + i.vpp_uv)
        });
        assert_eq!(shown_apart(&n, uv), apart, "{at}");
        assert!(apart || n.ch[0].pos == POS_SPAN && n.ch[1].pos.abs() <= 2, "{at}");
    }
}

/// A square of 1 Vpp on +1 V on both channels: CH2 is at the end of the position span and leaves
/// CH1 more room than it needs. CH1 stays half a division or more below the upper edge, not with
/// its top on the first line of the grid, where it reads as cut off. Below GND it is CH2 at the
/// lower edge.
#[test]
fn a_signal_on_dc_on_both_channels_keeps_away_from_the_edge() {
    for dc_uv in [500e3, -1.5e6] {
        let square = Input { logic: true, dc_uv, noise_codes: 3, ..Input::sine(1e3, 1e6) };
        let (n, ..) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), [square; 2]);
        assert_eq!(n.ch.map(|c| vdiv_uv(c.range)), [500_000; 2], "{n:?}");
        assert!(shown_apart(&n, [(dc_uv, dc_uv + 1e6); 2]), "{n:?}");
        let px = |uv: f64, c: usize| uv / 20e3 + f64::from(n.ch[c].pos);
        let room_px = (100.0 - px(dc_uv + 1e6, 0)).min(100.0 + px(dc_uv, 1));
        assert!(room_px >= 12.5, "{room_px} px, {n:?}");
    }
}

/// A sine of 500 mVpp on 2 V or on -2 V and pulses of 100 mVpp on 1 V, on both channels: the trace
/// at the end of the position span leaves the other one less than 1 division to the edge and to
/// itself. That one lies half a division from both, not with its top on the first line of the grid.
#[test]
fn a_trace_between_the_edge_and_the_other_one_shares_its_room() {
    let sine = Input { vpp_uv: 500e3, ..Input::sine(1e3, 0.0) };
    let pulses = Input { logic: true, duty: 0.05, vpp_uv: 100e3, ..sine };
    for (input, lo_uv, vdiv) in [
        (Input { dc_uv: 2e6, ..sine }, 1.75e6, 500_000),
        (Input { dc_uv: -2e6, ..sine }, -2.25e6, 500_000),
        (Input { dc_uv: 950e3, ..pulses }, 950e3, 200_000),
    ] {
        let input = Input { noise_codes: 2, ..input };
        let (n, ..) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), [input; 2]);
        assert_eq!(n.ch.map(|c| vdiv_uv(c.range)), [vdiv; 2], "{n:?}");
        let px = |uv: f64, c: usize| uv * 25.0 / f64::from(vdiv) + f64::from(n.ch[c].pos);
        let hi_uv = lo_uv + input.vpp_uv;
        let edge_px = (100.0 - px(hi_uv, 0)).min(100.0 + px(lo_uv, 1));
        let gap_px = px(lo_uv, 0) - px(hi_uv, 1);
        assert!(edge_px >= 12.5 && gap_px >= 12.5, "edge {edge_px} gap {gap_px} px, {n:?}");
    }
}

/// Pulses of 100 mVpp on +1 V or on -1 V on both channels, which AUTO sees as a level only: at the
/// end of the position span both would lie one on the other. CH1 ends above CH2, both complete.
/// On 3.3 V no position brings CH1 higher: both stay where the span ends.
#[test]
fn a_small_signal_on_a_rail_on_both_channels_does_not_lie_on_itself() {
    for (dc_uv, apart) in [(950e3, true), (-1050e3, true), (3250e3, false)] {
        for noise_codes in [0, 3] {
            let pulses =
                Input { logic: true, duty: 0.05, dc_uv, noise_codes, ..Input::sine(1e3, 100e3) };
            let (n, ..) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), [pulses; 2]);
            assert_eq!(n.ch[0].range, n.ch[1].range, "{n:?}");
            let code_uv = f64::from(vdiv_uv(n.ch[0].range)) / f64::from(PX_PER_DIV);
            let px = |uv: f64, c: usize| uv / code_uv + f64::from(n.ch[c].pos);
            assert_eq!(px(dc_uv, 0) > px(dc_uv + 100e3, 1), apart, "{n:?}");
            assert!(px(dc_uv + 100e3, 0) <= 100.0 && px(dc_uv, 1) >= -100.0, "{n:?}");
        }
    }
}

/// One signal on both channels, whose records differ by offset and noise: both end at the same
/// V/div, whatever its height, also as logic, which lies on one side of GND, and as a ripple on a
/// rail, also where that is too small for the V/div of the rail and one record shows it as flat.
/// 60 mVpp ends at one V/div, whatever the noise.
#[test]
fn one_signal_on_both_channels_ends_at_one_range() {
    let sine = Input::sine(1e3, 0.0);
    let logic = Input { logic: true, ..sine };
    let ripple = Input { dc_uv: 3.3e6, ..sine };
    let end = |input: Input, noise: [u8; 2], offset: f64| {
        let inputs = [(noise[0], offset), (noise[1], -offset)]
            .map(|(noise_codes, offset_codes)| Input { noise_codes, offset_codes, ..input });
        auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), inputs).0.ch.map(|c| c.range)
    };
    for (kind, smallest_uv) in [(sine, 20e3), (logic, 20e3), (ripple, 80e3)] {
        for step in 0..150 {
            let input = Input { vpp_uv: smallest_uv * 1.03f64.powi(step), ..kind };
            for (noise, offset) in [([4, 2], 1.0), ([2, 5], -1.0)] {
                let [ch1, ch2] = end(input, noise, offset);
                assert_eq!(ch1, ch2, "{noise:?} {offset} {input:?}");
            }
        }
    }
    for noise in [[2, 2], [4, 6], [8, 4], [8, 8]] {
        let input = Input { vpp_uv: 60e3, ..sine };
        assert_eq!(end(input, noise, 0.5), [range_of(50_000); 2], "{noise:?}");
    }
}

/// 5 divisions of a range (1 Vpp at 200 mV/div) read 126 codes there, 1 more than fits beside
/// another signal, and at the next one a height that fits the smaller. AUTO ends at the smaller
/// for a signal alone and at the larger beside another one or for a rail 7 divisions from GND,
/// not after all passes between the two.
#[test]
fn a_signal_at_the_limit_of_a_range_does_not_flip_between_two() {
    let small = Input { noise_codes: 3, noise_at_min: 19, ..Input::sine(1e3, 10e3) };
    for range in RANGE_MIN..RANGE_MAX {
        let vdiv = vdiv_uv(range);
        let sine = Input::sine(1e3, f64::from(5 * vdiv));
        let rail = Input { offset_codes: 0.7, dc_uv: f64::from(7 * vdiv), ..Input::sine(0.0, 0.0) };
        for (input, pair) in [(sine, false), (sine, true), (rail, false)] {
            let user = user_at(vdiv_uv(range + 1), TB_DEFAULT, [true, pair]);
            let (n, passes, _) = auto_with(&user, [input, small]);
            let at = std::format!("{vdiv} uV/div {input:?} pair {pair}: {passes} passes {n:?}");
            assert!(passes <= 7, "{at}");
            assert!((range..=range + 1).contains(&n.ch[0].range), "{at}");
        }
    }
}

/// AUTO on two 2 Vpp sines around GND, both channels on at `vdiv` (uV) and off centre, from
/// timebase `tb`: both end at 1 V/div and apart, with the timebase and the trigger of
/// channel `src`.
fn both_channels_fitted(hz: [f64; 2], vdiv: [u32; 2], tb: Tb, src: ChannelId) {
    let mut user = Setup { tb, ..Setup::default() };
    for c in 0..2 {
        user.ch[c].on = true;
        user.ch[c].range = range_of(vdiv[c]);
        user.ch[c].pos = 40;
    }
    let (n, passes, ms) = auto_from(&user, hz.map(|f| (f, 2e6)));
    let at = std::format!("{hz:?} Hz at {vdiv:?} uV/div, tb {tb:?}: {passes} passes {ms} ms {n:?}");
    assert_eq!([n.ch[0].range, n.ch[1].range], [range_of(1_000_000); 2], "range: {at}");
    assert!(shown_apart(&n, [(-1e6, 1e6); 2]), "position: {at}");
    let period = (1e12 / hz[src.index()]) as u64;
    assert_eq!((n.tb, n.trig_source), (fit_tb(period), src), "{at}");
    assert!(n.trig_level_px.abs() <= 5 && passes < MAX_PASSES, "{at}");
}

#[test]
fn fast_ch1_and_slow_ch2_are_both_fitted() {
    both_channels_fitted([1e6, 100.0], [2_000_000; 2], Tb::Us5, ChannelId::Ch1);
}

#[test]
fn slow_ch1_and_fast_ch2_are_both_fitted() {
    both_channels_fitted([100.0, 1e6], [2_000_000; 2], Tb::Us5, ChannelId::Ch2);
}

/// A sine of 200 mVpp beside a fast narrow pulse, from 10 V/div. It clips the closest look and is
/// too low for the counter in the next one, at 500 mV/div: with the timebase of the pulse that one
/// is flat, and AUTO takes the sine for noise and ends with a flat line at 10 V/div.
#[test]
fn a_sine_that_clips_the_closest_look_is_fitted_beside_a_fast_pulse() {
    let noisy = |input| Input { noise_codes: 3, noise_at_min: 19, ..input };
    let sine = noisy(Input::sine(1e3, 200e3));
    for (duty, hz, vpp_uv, dc_uv) in [
        (0.05, 20e3, 300e3, -1.3e6),
        (0.05, 20e3, 100e3, -50e3),
        (0.05, 100e3, 300e3, 2e6),
        (0.99, 20e3, 3e6, 0.0),
    ] {
        let pulse = noisy(Input { logic: true, duty, dc_uv, ..Input::sine(hz, vpp_uv) });
        for (inputs, c) in [([sine, pulse], 0), ([pulse, sine], 1)] {
            let user = user_at(10_000_000, TB_DEFAULT, [true; 2]);
            let (n, passes, _) = auto_with(&user, inputs);
            let vdiv = vdiv_uv(n.ch[c].range);
            let at = std::format!("{duty} at {hz} Hz, sine on {c}: {passes} passes {n:?}");
            assert!([50_000, 100_000].contains(&vdiv) && passes < MAX_PASSES, "{at}");
        }
    }
}

/// The same with a signal that is flat at 500 mV/div with its period in the record, as 0 to 100 mV
/// is: it swings between that range and the closest look, and ends as a flat line at 10 V/div.
#[test]
fn a_square_that_clips_the_closest_look_and_is_flat_after_it_is_fitted() {
    for hz in [1e3, 100e3] {
        let input = Input { logic: true, noise_codes: 2, noise_at_min: 19, ..Input::sine(hz, 100e3) };
        for (c, other_uv) in [(0, 50_000), (1, 50_000), (0, 1_000_000), (1, 1_000_000)] {
            let mut user = user_at(other_uv, TB_DEFAULT, [true; 2]);
            user.ch[c].range = RANGE_MAX;
            let (n, passes, _) = auto_with(&user, [input; 2]);
            let at = std::format!("{hz} Hz, 10 V/div on {c}, {other_uv}: {passes} passes {n:?}");
            assert!(n.ch.iter().all(|ch| vdiv_uv(ch.range) <= 50_000) && passes < 9, "{at}");
        }
    }
}

/// 2 Vpp at 200 mV/div reaches the rails: the short records show a part of the slow signal
/// that does not clip, the whole of it does. At 50 mV/div the short records clip too.
#[test]
fn a_slow_channel_that_clips_is_fitted() {
    for v in [200_000, 50_000] {
        both_channels_fitted([1e6, 100.0], [2_000_000, v], Tb::Us5, ChannelId::Ch1);
        both_channels_fitted([100.0, 1e6], [v, 2_000_000], Tb::Us5, ChannelId::Ch2);
    }
}

/// The slowest period the counter measures (2^26 clocks, 1.87 Hz) beside a fast channel: a few
/// passes at 100 ms/div.
#[test]
fn the_slowest_counted_signal_is_fitted_beside_a_fast_one() {
    let slowest_hz = 1.87;
    both_channels_fitted([1e6, slowest_hz], [2_000_000; 2], Tb::Us5, ChannelId::Ch1);
    let mut user = Setup { tb: Tb::Us5, ..Setup::default() };
    (user.ch[1].on, user.ch[1].range) = (true, range_of(2_000_000));
    let (_, passes, ms) = auto_from(&user, [(1e6, 2e6), (slowest_hz, 2e6)]);
    assert!(passes <= 6 && ms <= 20_000, "{passes} passes {ms} ms");
}

/// From a timebase that shows the slow channel it is fitted before that of the source, the
/// taller trace, hides it: no pass goes back for it.
#[test]
fn a_channel_fitted_before_it_is_hidden_is_not_measured_again() {
    let mut s = Setup { tb: fit_tb(10_000_000_000), ..Setup::default() };
    s.ch[1].on = true;
    (s.ch[0].range, s.ch[1].range) = (range_of(500_000), range_of(2_000_000));
    let mut a = Autoset::new();
    let end = loop {
        let m = [(1.000_3e6, 2e6), (100.0, 3e6)];
        let m = ChannelId::each(|ch| {
            let (f_hz, vpp_uv) = m[ch.index()];
            Some(sine_meas(&s, ch, f_hz, vpp_uv))
        });
        match a.step(&s, m) {
            Step::Again(n) => s = n,
            Step::Done(n) => break n,
        }
        assert!(a.hidden_fit.is_none(), "pass {}: {s:?}", a.pass);
    };
    assert_eq!([end.ch[0].range, end.ch[1].range], [range_of(1_000_000); 2]);
    assert_eq!((end.tb, end.trig_source), (fit_tb(999_700), ChannelId::Ch1));
}

/// A channel that clips in every record of its own timebase, or whose period reads differently
/// in each pass: AUTO ends at the largest range or after `MAX_PASSES`, at the source's
/// timebase.
#[test]
fn a_hidden_channel_that_never_settles_ends_at_the_sources_timebase() {
    let fast = sine(100, 0, Some(1_000_000));
    let slow = |period_ps| ChMeas { hidden: true, ..sine(20, 0, Some(period_ps)) };
    let clipped = LevelSample { p2p: 20, top: 119, base: 99, mean_milli_code: 109_000 };
    for clips in [true, false] {
        let mut a = Autoset::new();
        let mut s = Setup { tb: fit_tb(1_000_000), ..Setup::default() };
        s.ch[1].on = true;
        let end = loop {
            let m = if clips && a.hidden_fit.is_some() {
                ChMeas { level: clipped, min: 99, hidden: false, ..slow(10_000_000_000) }
            } else if a.pass % 2 == 0 || clips {
                slow(10_000_000_000)
            } else {
                slow(100_000_000_000)
            };
            match a.step(&s, [Some(fast), Some(m)]) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
        };
        let ends_at_limit = if clips { end.ch[1].range == RANGE_MAX } else { a.pass == MAX_PASSES };
        assert!(ends_at_limit, "clips {clips}: {} passes {end:?}", a.pass);
        assert_eq!((end.tb, end.trig_source), (fit_tb(1_000_000), ChannelId::Ch1));
    }
}

/// A channel that is flat off GND in its first two closer looks, and from then on hidden with a
/// period that reads differently in each pass (bursts): AUTO does not end at the range of the
/// look, which nothing was fitted to.
#[test]
fn a_channel_hidden_to_the_last_pass_does_not_keep_the_range_of_a_look() {
    let fast = sine(100, 0, Some(1_000_000));
    let user_range = range_of(2_000_000);
    let mut kept = std::vec::Vec::new();
    for off_gnd in 1..=20 {
        let mut a = Autoset::new();
        let mut s = Setup { tb: fit_tb(1_000_000), ..Setup::default() };
        (s.ch[1].on, s.ch[1].range) = (true, user_range);
        let end = loop {
            let slow = |period_ps| ChMeas { hidden: true, ..sine(20, 0, Some(period_ps)) };
            let m = match a.pass {
                0 => sine(0, 0, None),
                1 => sine(0, 1000 * off_gnd, None),
                n if n % 2 == 0 => slow(10_000_000_000),
                _ => slow(100_000_000_000),
            };
            match a.step(&s, [Some(fast), Some(m)]) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
        };
        if a.pass == MAX_PASSES && end.ch[1].range < user_range {
            kept.push((off_gnd, a.look[1].taken, end.ch[1].range));
        }
    }
    assert_eq!(kept, [], "(level of the looks in codes, looks, end range)");
}

/// A slow sine from a fast timebase, and two channels whose signals need different timebases.
#[test]
fn slow_and_mixed_sines_converge() {
    for f in [5.0, 200.0, 1e3, 2e4] {
        for tb in [Tb::Us500, Tb::Us5, Tb::Ns20] {
            let (n, passes) = auto_on(tb, [(f, 2e6), (0.0, 0.0)]);
            assert_eq!(
                (n.tb, n.ch[0].range),
                (fit_tb((1e12 / f) as u64), fit_range(2_000_000, 0)),
                "{f} Hz from tb {tb:?}, {passes} passes"
            );
            assert!(passes <= 6, "{f} Hz from tb {tb:?}: {passes} passes");
        }
    }
    for tb in [Tb::Us500, Tb::Us5] {
        let (n, passes) = auto_on(tb, [(1e6, 2e6), (100.0, 2e6)]);
        assert!(
            passes < MAX_PASSES && [1e6, 100.0].map(|f| fit_tb((1e12 / f) as u64)).contains(&n.tb),
            "tb {:?} {passes} passes",
            n.tb
        );
    }
}

/// The same signal on both channels, one of them `more` codes taller by its noise: the trigger is
/// on CH1 for either channel, also where the other range of 100 mVpp or a closer look makes CH2
/// taller on the screen. Else the T mark jumps from one AUTO to the next. A CH2 clearly taller,
/// in volts and on the screen, is the source.
#[test]
fn two_equal_signals_trigger_on_ch1() {
    let period = Some(1_000_000_000);
    let source = |mv: [u32; 2], p2p: [u8; 2], looks: u8| {
        let mut s = user_at(1_000_000, fit_tb(1_000_000_000), [true; 2]);
        (s.ch[0].range, s.ch[1].range) = (range_of(mv[0] * 1000), range_of(mv[1] * 1000));
        let mut a = Autoset::new();
        a.look[0].taken = looks;
        let m = p2p.map(|p2p| Some(sine(p2p, 0, period)));
        let (Step::Again(n) | Step::Done(n)) = a.step(&s, m);
        n.trig_source
    };
    for (mv, p2p) in [([200; 2], [100, 100]), ([50, 20], [50, 125]), ([20, 50], [125, 50])] {
        for (ch1, ch2) in [(0, 2), (2, 0)] {
            for looks in [0, 1] {
                let p2p = [p2p[0] + ch1, p2p[1] + ch2];
                assert_eq!(source(mv, p2p, looks), ChannelId::Ch1, "{mv:?} {p2p:?} {looks}");
            }
        }
    }
    assert_eq!(source([200; 2], [70, 115], 0), ChannelId::Ch2);
}

/// 400 mVpp too slow for a record of the search, the same on both channels: 2 divisions at
/// 200 mV/div. With the room for a taller signal counted as height it is under 1, at 500 mV/div.
#[test]
fn one_slow_signal_on_both_channels_is_a_division_or_taller() {
    for phase in [0.0, 0.25, 0.5, 0.75] {
        let sine = Input { phase, noise_codes: 2, noise_at_min: 19, ..Input::sine(0.7, 400e3) };
        let (n, _, _) = auto_with(&user_at(1_000_000, Tb::Ms1, [true; 2]), [sine; 2]);
        assert_eq!(n.ch.map(|c| vdiv_uv(c.range)), [200_000; 2], "phase {phase}");
        assert!(shown_apart(&n, [(-200e3, 200e3); 2]), "phase {phase}: {:?}", n.ch);
    }
}

/// A part of a slow signal on both channels, off GND, with the period of its noise on one of them:
/// at the timebase of that one AUTO would end after 2 s, with a flat line. A rail with a ripple
/// that low ends there after one look more.
#[test]
fn a_period_of_noise_on_one_slow_signal_does_not_end_the_search() {
    let mut s = user_at(50_000, TB_FAST, [true; 2]);
    (s.ch[0].pos, s.ch[1].pos) = (-75, -75);
    let part = |period| Some(sine(5, 90_000, period));
    let m = [part(Some(7_600_000)), part(None)];
    let mut a = Autoset::new();
    let Step::Again(n) = a.step(&s, m) else { panic!("ends on a period of noise") };
    assert!(a.pass_ms(&n) > fresh_ms(&n), "the look waits longer");
    assert!(matches!(a.step(&n, m), Step::Done(_)));
}
