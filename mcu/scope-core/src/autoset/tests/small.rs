//! Small signals and the noise of an input.

use super::*;

/// AUTO on `input` from `from_uv` V/div ends at `fit_uv` V/div with two periods across: alone,
/// beside a channel with noise and, a range up for two traces, with the same signal on both.
fn small_signal_is_fitted(input: Input, from_uv: u32, fit_uv: u32) {
    let period = (1e12 / input.hz) as u64;
    for tb in [Tb::Ms10, TB_DEFAULT, Tb::Us200, Tb::Us5, Tb::Ns200] {
        for (on, other) in
            [([true, false], input), ([true, true], input), ([true, true], Input::open())]
        {
            let user = user_at(from_uv, tb, on);
            let (n, passes, ms) = auto_with(&user, [input, other]);
            let at = std::format!("tb {tb:?} {on:?} {other:?}: {passes} passes {ms} ms {n:?}");
            let two = on[1] && other.hz > 0.0;
            let fit = range_of(fit_uv) + u8::from(two);
            assert_eq!((n.ch[0].range, n.tb), (fit, fit_tb(period)), "{at}");
            let ch2 = if two { fit } else { range_of(from_uv) };
            assert!(!on[1] || n.ch[1].range == ch2, "CH2: {at}");
            assert!(n.trig_source == ChannelId::Ch1 && passes < MAX_PASSES, "{at}");
        }
    }
}

/// 6 codes at 1 V/div.
#[test]
fn a_small_sine_near_gnd_is_fitted() {
    small_signal_is_fitted(Input::sine(1e3, 240e3), 1_000_000, 50_000);
}

/// 4.5 codes at 10 V/div, the mean 2 codes above GND.
#[test]
fn logic_at_a_large_range_is_fitted() {
    let logic = Input { logic: true, ..Input::sine(1e3, 1.8e6) };
    small_signal_is_fitted(logic, 10_000_000, 500_000);
}

/// Both signals 5 codes at 10 V/div, the slow one flat at the timebase of the fast one.
#[test]
fn two_small_signals_of_different_speed_are_both_fitted() {
    for tb in [TB_DEFAULT, Tb::Us50, Tb::Us5, Tb::Ns200] {
        for hz in [[100.0, 1e6], [1e6, 100.0]] {
            let user = user_at(10_000_000, tb, [true, true]);
            let (n, passes, _) = auto_from(&user, hz.map(|f| (f, 2e6)));
            let at = std::format!("{hz:?} Hz tb {tb:?}: {passes} passes {n:?}");
            assert_eq!([n.ch[0].range, n.ch[1].range], [range_of(1_000_000); 2], "{at}");
            let period = (1e12 / hz[n.trig_source.index()]) as u64;
            assert!(n.tb == fit_tb(period) && passes < MAX_PASSES, "{at}");
        }
    }
}

/// The closer look costs a signal of 8 codes or more no pass, alone or beside a channel with
/// noise: the most passes each took from three timebases when a flat channel kept its range.
#[test]
fn a_normal_signal_takes_no_pass_for_the_closer_look() {
    // not the noise of the scope: with that the open input can cost one pass
    let open = Input { noise: InputNoise::Codes(4), ..Input::open() };
    for (hz, vpp_uv, from_uv, most) in [
        (10.0, 2e6, 1_000_000, [3, 3, 3]),
        (1e3, 2e6, 1_000_000, [3, 3, 3]),
        (1e6, 2e6, 1_000_000, [3, 3, 3]),
        (1e3, 2e6, 100_000, [3, 3, 3]),
        (10.0, 6e6, 10_000_000, [5, 6, 8]),
        (1e3, 6e6, 10_000_000, [3, 4, 6]),
        (1e6, 6e6, 10_000_000, [4, 3, 3]),
    ] {
        for (tb, most) in [TB_DEFAULT, Tb::Us2, Tb::Ns50].into_iter().zip(most) {
            for ch2 in [false, true] {
                let user = user_at(from_uv, tb, [true, ch2]);
                let inputs = [Input::sine(hz, vpp_uv), open];
                let (n, passes, _) = auto_with(&user, inputs);
                let at = std::format!("{hz} Hz {vpp_uv} uV tb {tb:?} CH2 {ch2:?}: {n:?}");
                assert_eq!(n.ch[0].range, fit_range(vpp_uv as u64, 0), "{at}");
                assert_eq!((n.ch[1].range, n.trig_source), (range_of(from_uv), ChannelId::Ch1));
                assert!(passes <= most, "{passes} passes, not {most}: {at}");
            }
        }
    }
}

/// The noise of two open inputs at 20 mV/div is no signal: AUTO does not look closer again at every
/// timebase, which takes it half a minute and can leave another V/div.
#[test]
fn open_inputs_at_20_mv_div_end_soon_at_their_range() {
    for tb in [Tb::Us5, TB_DEFAULT] {
        for run in 0..20 {
            let user = user_at(20_000, tb, [true; 2]);
            let open = |k: f64| Input { phase: (f64::from(run) * k).fract(), ..Input::open() };
            let (n, _, ms) = auto_with(&user, [open(0.618), open(0.755)]);
            let at = std::format!("{tb:?} run {run}: {ms} ms {n:?}");
            assert_eq!(n.ch.map(|c| c.range), user.ch.map(|c| c.range), "{at}");
            assert!(ms < 13_000, "{at}");
        }
    }
}

/// Bursts: a flat record between two of them at the user's range, beyond the rails in every closer
/// look, which can show a period.
#[test]
fn a_signal_that_clips_in_every_look_ends_at_the_users_range() {
    let clipped = LevelSample { p2p: 239, top: 119, base: -120, mean_milli_code: 0 };
    for period_ps in [None, Some(1_000_000_000)] {
        let mut a = Autoset::new();
        let user = user_at(1_000_000, fit_tb(1_000_000_000), [true, false]);
        let mut s = Autoset::begin(&user);
        let end = loop {
            let seen = s.ch[0].range < user.ch[0].range;
            let m = if seen {
                ChMeas { level: clipped, ..sine(0, 0, period_ps) }
            } else {
                sine(3, 0, None)
            };
            match a.step(&s, [Some(m), None]) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
        };
        assert_eq!(end.ch[0].range, user.ch[0].range, "{period_ps:?}");
        assert!(a.pass < MAX_PASSES, "{period_ps:?}: {} passes", a.pass);
    }
}

/// The noise both inputs have, 6 codes at 10 mV/div with the bandwidth limit, is counted too: AUTO
/// ends with the period of the sine, both channels at 10 mV/div, 35 mVpp for two traces at
/// 20 mV/div, and a trigger on every sine from 10 mVpp on, whatever the noise adds. Beside
/// 1 Vpp it is found, too.
#[test]
fn a_small_signal_shown_at_10_mv_div_triggers() {
    for (limit, noise) in [(false, InputNoise::Scope), (true, InputNoise::Codes(6))] {
        for vpp_uv in [10e3, 15e3, 19e3, 25e3, 35e3] {
            for from_uv in [10_000, 100_000, 1_000_000, 10_000_000] {
                let mut user = user_at(from_uv, TB_DEFAULT, [true, true]);
                user.bw_limit = [limit; 2];
                let sine = Input { noise, ..Input::sine(1e3, vpp_uv) };
                let (n, passes, _) = auto_with(&user, [sine; 2]);
                let at = std::format!("{vpp_uv} uV limit {limit} from {from_uv}: {n:?}");
                let end = (n.ch.map(|c| c.range), n.tb);
                let range = RANGE_MIN + u8::from(vpp_uv == 35e3);
                assert_eq!(end, ([range; 2], fit_tb(1_000_000_000)), "{passes} {at}");
                assert!(
                    triggers(&n, (-vpp_uv / 2.0, vpp_uv / 2.0)) && passes < MAX_PASSES,
                    "{passes} {at}"
                );
                let larger = Input { vpp_uv: 1e6, ..sine };
                let (n, passes, _) = auto_with(&user, [sine, larger]);
                let end = (n.ch[0].range, n.tb);
                assert_eq!(end, (RANGE_MIN, fit_tb(1_000_000_000)), "{passes} beside: {at}");
            }
        }
    }
}

/// The noise of 10 and 20 mV/div is no signal, though it is taller than `FLAT_CODES` and the
/// counter counts it: from every range AUTO ends at the user's and the default timebase, with the
/// trace in the middle, and beside a signal on the other channel at the timebase of that one.
#[test]
fn the_noise_of_an_open_input_is_no_signal() {
    let open = Input::open();
    // not from 20 mV/div: AUTO finds a period in the noise there and can take 12 passes
    let from = VDIV_UV[usize::from(RANGE_MIN)..].iter().copied();
    for from_uv in from.filter(|&uv| uv != 20_000) {
        for tb in [TB_DEFAULT, Tb::Us5, Tb::Ns200] {
            let both = user_at(from_uv, tb, [true, true]);
            for user in [user_at(from_uv, tb, [true, false]), both] {
                let (n, passes, ms) = auto_with(&user, [open; 2]);
                let at = std::format!("{from_uv} uV {tb:?}: {passes} passes {ms} ms {n:?}");
                assert_eq!((n.ch.map(|c| c.range), n.tb), (user.ch.map(|c| c.range), TB_DEFAULT));
                assert!(n.ch.iter().all(|c| c.pos.abs() <= 2) && passes < MAX_PASSES, "{at}");
            }
            let (n, passes, _) = auto_with(&both, [open, Input::sine(1e3, 2e6)]);
            let end = (n.ch[0].range, n.trig_source, n.tb);
            let want = (both.ch[0].range, ChannelId::Ch2, fit_tb(1_000_000_000));
            assert_eq!(end, want, "{passes} passes beside a signal: {from_uv} uV {tb:?}");
        }
    }
}

/// A fast signal beside an open or a grounded input, noise and an offset of its own at each
/// range: the passes and ms from three timebases are those of the fast signal's fit, and one
/// more where that fit ends in the pass of the first look.
#[test]
fn an_open_input_costs_no_pass_and_no_time() {
    for (hz, vpp_uv, most) in [
        (1e6, 200e3, [(4, 3_800), (3, 2_850), (3, 2_850)]),
        (1e3, 2e6, [(3, 2_850); 3]),
        (10.0, 2e6, [(3, 4_170); 3]),
    ] {
        for (tb, most) in [TB_DEFAULT, Tb::Us5, Tb::Ns200].into_iter().zip(most) {
            for offset_codes in [0.0, 1.0, -1.0, 2.0, -2.0] {
                let open = Input { offset_codes, ..Input::open() };
                // not the noise of the scope: with that this input can cost one pass
                let fast = Input { noise: InputNoise::Codes(0), ..Input::sine(hz, vpp_uv) };
                let user = user_at(1_000_000, tb, [true, true]);
                let (n, passes, ms) = auto_with(&user, [fast, open]);
                let at = std::format!("{hz} Hz {vpp_uv} uV tb {tb:?} beside {open:?}: {n:?}");
                assert_eq!(n.ch[1].range, user.ch[1].range, "{at}");
                assert!(passes <= most.0 && ms <= most.1, "{passes} passes {ms} ms: {at}");
            }
        }
    }
}

/// The counter sees the slow signal; the records at the user's timebase show its noise.
#[test]
fn noise_does_not_hide_the_period_of_a_counted_signal() {
    for (hz, uv, tb) in
        [(1.9, 2e6, Tb::Us5), (1.9, 2e6, Tb::Ms1), (7.0, 240e3, Tb::Us5), (50.0, 2e6, Tb::Us5)]
    {
        let input = Input::sine(hz, uv);
        let (n, passes, ms) = auto_with(&user_at(1_000_000, tb, [true, false]), [input; 2]);
        let at = std::format!("{hz} Hz {uv} uV tb {tb:?}: {passes} passes {ms} ms {n:?}");
        assert_eq!(n.tb, fit_tb((1e12 / hz) as u64), "{at}");
        assert!(passes <= 5, "{at}");
    }
    // the closest look at 1 kHz: a record at 2 us/div shows a part of it, with noise on it
    let s = user_at(vdiv_uv(SMALL_LOOK_RANGE), Tb::Us2, [true; 2]);
    let (period_ps, record_ps) = (Some(1_000_000_000), Some(551_312));
    let part = ChMeas { period_ps, record_ps, hidden: true, ..sine(31, 0, None) };
    assert_eq!(Autoset::new().or_noise(&s, ChannelId::Ch2, part), part);
}

#[test]
fn a_real_period_is_not_taken_for_noise() {
    let mut user = user_at(10_000, Tb::Ms1, [true, false]);
    user.bw_limit[0] = true;
    // the noise with the bandwidth limit
    let sine = |hz, vpp_uv| Input { noise: InputNoise::Codes(6), ..Input::sine(hz, vpp_uv) };
    let pulse = Input { logic: true, duty: 0.1, ..sine(1e3, 40e3) };
    for (name, input) in [
        ("sine", sine(1e3, 40e3)),
        ("24 codes", sine(1e3, 9_600.0)),
        ("slow", sine(1.9, 40e3)),
        ("pulse", pulse),
        ("low pulse", Input { vpp_uv: 9_600.0, ..pulse }),
    ] {
        let period = 1e12 / input.hz;
        let s = Setup { tb: fit_tb(period as u64), ..user };
        let read = input.meas(&s, ChannelId::Ch1).period_ps.map(|p| p as f64 / period);
        assert!(read.is_some_and(|r| (0.98..1.02).contains(&r)), "{name}: {read:?} periods");
        let (n, passes, _) = auto_with(&user, [input; 2]);
        assert_eq!(n.tb, fit_tb(period as u64), "{name}: {passes} passes");
    }
}

/// A record of 33 us from 10 mV/div holds up to 70 codes of the slope of a 1 kHz sine of
/// 250 mVpp, and the noise crosses its middle more than once: AUTO does not end there.
#[test]
fn noise_on_the_slope_of_a_tall_signal_is_no_period() {
    for phase in 0..40 {
        let phase = 0.96 + f64::from(phase) / 1000.0;
        let sine = Input { phase, ..Input::sine(1e3, 250e3) };
        let (n, passes, _) =
            auto_with(&user_at(10_000, Tb::Ns200, [true; 2]), [Input::open(), sine]);
        let at = std::format!("phase {phase}: {passes} passes {n:?}");
        assert_eq!((n.trig_source, n.tb), (ChannelId::Ch2, fit_tb(1_000_000_000)), "{at}");
        let fit = fit_range(250_000, 0);
        assert!((fit..=fit + 1).contains(&n.ch[1].range), "{at}");
    }
}

/// 10 mVpp beside 200 mVpp, both 1 kHz. The noise can hide the period of the small one in a
/// record at 20 mV/div. Taken for a slow signal it would get room for more height than it has,
/// and the tall one 100 mV/div.
#[test]
fn a_small_signal_without_a_period_in_one_record_is_not_a_slow_one() {
    let khz = Some(1_000_000_000);
    let noise = ChMeas { period_ps: Some(28_061_395), hidden: true, ..sine(22, 0, None) };
    let mut user = user_at(50_000, Tb::Us200, [true; 2]);
    user.ch[0].range = SMALL_LOOK_RANGE;
    let mut a = Autoset::new();
    let Step::Again(s) = a.step(&Autoset::begin(&user), [Some(noise), Some(sine(102, 0, khz))])
    else {
        panic!("the small signal is measured again");
    };
    assert_eq!((s.ch[0].range, s.tb), (RANGE_MIN, Tb::Us200));
    let Step::Done(n) = a.step(&s, [Some(sine(40, 0, khz)), Some(sine(97, 0, khz))]) else {
        panic!("both are fitted");
    };
    assert_eq!(n.ch.map(|c| vdiv_uv(c.range)), [10_000, 50_000]);
}

/// A ripple of 4 to 10 codes on a rail, on both channels: a record at a slow timebase misses cycles
/// of it. Else AUTO ends at the timebase of its period once and at 1 ms/div the next time, where it
/// is a flat band. It triggers there: else the picture runs through.
#[test]
fn a_ripple_on_a_rail_ends_at_the_timebase_of_its_period() {
    let ripples = [(1e3, Tb::Us200), (10e3, Tb::Us20), (30e3, Tb::Us10), (100e3, Tb::Us2)];
    for (hz, tb) in ripples {
        for vpp_uv in [80e3, 120e3, 200e3] {
            for step in 0..20 {
                let part = f64::from(step) / 20.0;
                // not the noise of the scope: with that 80 mVpp can end one timebase slower
                let ripple = |offset_codes| Input {
                    noise: InputNoise::Codes(2),
                    dc_uv: 2.4e6,
                    offset_codes,
                    phase: part,
                    ..Input::sine(hz, vpp_uv)
                };
                let inputs = [ripple(part - 0.5), ripple(0.3)];
                let (n, ..) = auto_with(&user_at(1_000_000, Tb::Ms1, [true; 2]), inputs);
                assert_eq!(n.tb, tb, "{hz} Hz, {vpp_uv} uV, offset and phase {part}");
                assert!(fires_in_record(&n, inputs), "{hz} Hz, {vpp_uv} uV, {part}: {n:?}");
            }
        }
    }
}

/// The first record without a period can be a later one: the first pass clips at the user's range,
/// or its low record shows a false period. Without a look at a fast timebase from there, the search
/// only goes slower and AUTO ends at 1 ms/div, where the ripple is a flat band.
#[test]
fn a_fast_ripple_is_found_after_a_first_pass_that_clips() {
    for step in 0..20 {
        let part = f64::from(step) / 20.0;
        let ripple = Input {
            dc_uv: 2.4e6,
            offset_codes: part - 0.5,
            phase: part,
            ..Input::sine(100e3, 80e3)
        };
        let (n, ..) = auto_with(&user_at(200_000, Tb::Ms1, [true; 2]), [ripple; 2]);
        assert_eq!(n.tb, Tb::Us2, "offset and phase {part}");
    }
}
