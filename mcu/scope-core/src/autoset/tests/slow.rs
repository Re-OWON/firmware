//! Signals too slow for the FPGA counter, and rails, beside a fast signal.

use super::*;

/// Beside a small fast signal (5 codes at 1 V/div) and a normal one, a sine of `codes` and
/// `hz`, slower than the counter measures, ends whole on the screen and at least 1 division
/// tall after `most_ms` or less. In 1 of 20 starts at most, every pass meets it near one
/// level, as it would a rail.
fn slow_signal_is_fitted_beside_a_fast_one(hz: f64, codes: f64, noise: [u8; 3], most_ms: u32) {
    for fast_uv in [200e3, 2e6] {
        let mut missed = std::vec![];
        for start in 0..40 {
            let (tb, phase) = ([TB_DEFAULT, Tb::Us5][start % 2], start as f64 / 40.0);
            let noise_codes = noise[start % 3];
            let vpp_uv = codes * 40e3;
            let slow = Input { phase, noise_codes, ..Input::sine(hz, vpp_uv) };
            let user = user_at(1_000_000, tb, [true, true]);
            let (n, passes, ms) = auto_with(&user, [Input::sine(1e3, fast_uv), slow]);
            let at = std::format!("tb {tb:?} phase {phase}: {passes} passes {ms} ms {n:?}");
            assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, fit_tb(1_000_000_000)), "{at}");
            let fast = fit_range(fast_uv as u64, 0);
            assert!((fast..=fast + 1).contains(&n.ch[0].range), "{at}");
            assert!(passes < MAX_PASSES && ms <= most_ms, "{at}");
            let px = vpp_uv * 25.0 / f64::from(vdiv_uv(n.ch[1].range));
            if px < 25.0 || px / 2.0 + f64::from(n.ch[1].pos.abs()) > 100.0 {
                missed.push(phase);
            }
        }
        let at = std::format!("{codes} codes {hz} Hz beside {fast_uv} uV");
        assert!(missed.len() <= 2, "{at}: missed from phases {missed:?}");
    }
}

#[test]
fn a_signal_too_slow_for_the_counter_is_fitted_beside_a_fast_one() {
    for (hz, codes) in [(1.8, 8.0), (1.3, 14.0), (0.7, 8.0), (0.7, 80.0), (0.4, 30.0)] {
        slow_signal_is_fitted_beside_a_fast_one(hz, codes, [2, 3, 4], 20_000);
    }
}

/// The passes at even distances meet it at one level, the longer one at another. It can clip in
/// two passes at `TB_SLOW` before the one that fits it. Without noise of 4 codes, which can
/// read as a period (then `MAX_PASSES` ends AUTO).
#[test]
fn a_signal_with_a_period_of_one_pass_is_fitted_beside_a_fast_one() {
    for (hz, codes) in [(1.1, 14.0), (1.0526, 14.0), (1.0526, 190.0), (1.0, 30.0), (1.0, 80.0)] {
        slow_signal_is_fitted_beside_a_fast_one(hz, codes, [0, 2, 3], 22_000);
    }
}

/// A rail beside a fast signal: AUTO ends with it centred at the range of its voltage or, flat
/// near GND, at the user's, after one longer pass more at most than the fit of both takes.
#[test]
fn a_rail_costs_one_longer_pass_at_most() {
    for (rail_uv, end_uv, passes_of_fit) in
        [(3.3e6, 500_000, [4, 3, 2]), (-3.3e6, 500_000, [4, 3, 2]), (200e3, 1_000_000, [4, 4, 4])]
    {
        for (tb, most) in [TB_DEFAULT, Tb::Us5, Tb::Ns200].into_iter().zip(passes_of_fit) {
            for noise_codes in [0, 2, 3] {
                // a quarter of a cycle that never moves on: the crest
                let dc = Input { phase: 0.25, ..Input::sine(0.0, 2.0 * rail_uv) };
                let rail = Input { noise_codes, ..dc };
                let user = user_at(1_000_000, tb, [true, true]);
                let (n, passes, ms) = auto_with(&user, [Input::sine(1e6, 200e3), rail]);
                let at = std::format!("tb {tb:?} beside {rail:?}: {passes} passes {ms} ms {n:?}");
                let end = range_of(end_uv);
                let centred = centre_pos((rail_uv / 40.0) as i32, 1_000_000, u64::from(end_uv));
                assert_eq!(n.ch[1].range, end, "{at}");
                assert!((n.ch[1].pos - centred).abs() <= 1, "{centred} px: {at}");
                assert!(passes <= most + 1 && ms <= u32::from(most) * 950 + 1425, "{at}");
            }
        }
    }
}

/// AUTO beside a fast signal on `other`, `rail` on the other channel `c`: its end and the
/// timebases of the passes.
fn auto_beside_rail(user_range: u8, c: usize, rail: Input) -> (Setup, u32, std::vec::Vec<Tb>) {
    let mut user = user_at(1_000_000, TB_DEFAULT, [true, true]);
    user.ch[0].range = user_range;
    user.ch[1].range = user_range;
    let mut inputs = [Input::sine(1e3, 2e6); 2];
    inputs[c] = rail;
    let (mut a, mut s) = (Autoset::new(), Autoset::begin(&user));
    let (mut ms, mut tbs) = (0, std::vec::Vec::new());
    loop {
        (ms, tbs) = (ms + a.pass_ms(&s), [tbs, std::vec![s.tb]].concat());
        let m = ChannelId::each(|ch| Some(inputs[ch.index()].meas(&s, ch)));
        match a.step(&s, m) {
            Step::Again(n) => s = n,
            Step::Done(n) => return (n, ms, tbs),
        }
    }
}

/// AUTO from `user_range` beside a fast signal, a `rail_uv` rail on channel `c`: it ends at the
/// range of the rail, centred, with no pass at `TB_SLOW`.
fn rail_is_fitted(rail_uv: f64, c: usize, user_range: u8) {
    let dc = Input { phase: 0.25, ..Input::sine(0.0, 2.0 * rail_uv) };
    let (n, ms, tbs) = auto_beside_rail(user_range, c, dc);
    let at = std::format!("{rail_uv} uV on ch{c} from range {user_range}: {n:?}, {ms} ms {tbs:?}");
    // 0.33 div at 10 V/div is flat near GND: the range stays, as at 1 V/div with 200 mV
    // (`a_rail_costs_one_longer_pass_at_most`)
    let end = if user_range == RANGE_MAX { RANGE_MAX } else { range_of(500_000) };
    assert_eq!(n.ch[c].range, end, "{at}");
    let centred = centre_pos((rail_uv / 40.0) as i32, 1_000_000, u64::from(vdiv_uv(end)));
    assert!((n.ch[c].pos - centred).abs() <= 1, "{centred} px: {at}");
    // one pass per range up, the last at 500 mV/div, and one longer pass
    assert!(!tbs.contains(&TB_SLOW) && ms <= 7_125, "{at}");
}

/// A rail clips at the user's range and at the next ones: the records show the clip level, not
/// the rail, and that is no slow signal (before: AUTO ended at 1 V/div, after a pass at
/// 100 ms/div).
#[test]
fn a_rail_from_100_mv_div_is_no_slow_signal() {
    rail_is_fitted(3.3e6, 1, range_of(100_000));
}

#[test]
fn a_rail_from_10_mv_div_is_no_slow_signal() {
    rail_is_fitted(3.3e6, 1, RANGE_MIN);
}

#[test]
fn a_rail_that_clips_is_no_slow_signal() {
    for rail_uv in [3.3e6, -3.3e6] {
        for c in [0, 1] {
            for user_range in RANGE_MIN..=RANGE_MAX {
                rail_is_fitted(rail_uv, c, user_range);
            }
        }
    }
}

/// A signal too slow for the counter that never comes near GND, beside a fast one: a record
/// that clips at a small range tells nothing of its low level, so that is the one of a later
/// record. It ends on the screen from every range.
#[test]
fn a_slow_signal_off_gnd_that_clips_first_is_fitted() {
    for hz in [1.5, 1.23, 0.9, 0.7, 0.4, 0.23, 0.11] {
        for (dc_uv, c) in [(2e6, 0), (-2e6, 1), (3e6, 0)] {
            for user_range in RANGE_MIN..=RANGE_MAX {
                let mut user = user_at(1_000_000, Tb::Us5, [true, true]);
                user.ch[c].range = user_range;
                let mut inputs = [Input::sine(1e6, 2e6); 2];
                inputs[c] = Input { dc_uv, ..Input::sine(hz, 2e6) };
                let end = auto_with(&user, inputs).0.ch[c];
                let code_uv = f64::from(vdiv_uv(end.range)) / f64::from(PX_PER_DIV);
                let ends = [-1e6, 1e6].map(|v| (dc_uv + v) / code_uv + f64::from(end.pos));
                let at = std::format!("{hz} Hz at {dc_uv} uV, ch{c} from range {user_range}");
                assert!(ends.iter().all(|px| px.abs() <= 100.0), "{at}: {end:?} {ends:?}");
            }
        }
    }
}

/// Levels that move and then clip in every record: up to the largest range, then done at the
/// timebase of the source.
#[test]
fn a_slow_signal_that_always_clips_ends_at_the_largest_range() {
    let fast = sine(100, 0, Some(1_000_000));
    let clipped = LevelSample { p2p: 2, top: 119, base: 117, mean_milli_code: 118_000 };
    let mut a = Autoset::new();
    let mut s = user_at(100_000, fit_tb(1_000_000), [true, true]);
    let mut slow_passes = 0;
    let end = loop {
        let level = if a.pass == 0 { sine(2, 0, None).level } else { clipped };
        let slow = ChMeas { level, ..sine(2, 0, None) };
        slow_passes += u8::from(s.tb == TB_SLOW);
        match a.step(&s, [Some(fast), Some(slow)]) {
            Step::Again(n) => s = n,
            Step::Done(n) => break n,
        }
    };
    assert!(a.pass <= MAX_PASSES && slow_passes >= 1, "{} passes, {slow_passes} slow", a.pass);
    assert_eq!((end.ch[1].range, end.tb), (RANGE_MAX, fit_tb(1_000_000)));
}

/// A 1 kHz sine of 5 codes on CH1 and 80 codes of 1.05 Hz with 4 codes of noise on CH2, which
/// is all that a record at a fast timebase shows of it.
#[test]
fn noise_on_a_slow_signal_does_not_become_the_source() {
    let fast = Input::sine(1e3, 20e3);
    for (tb, phase) in [(Tb::Ms1, 0.405), (Tb::Ms1, 0.905), (Tb::Us5, 0.405), (Tb::Us5, 0.905)] {
        let slow = Input { phase, noise_codes: 4, ..Input::sine(1.0526, 320e3) };
        let (n, passes, ms) = auto_with(&user_at(100_000, tb, [true, true]), [fast, slow]);
        let at = std::format!("tb {tb:?} phase {phase}: {passes} passes {ms} ms {n:?}");
        assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, fit_tb(1_000_000_000)), "{at}");
        assert_eq!(n.ch[1].range, fit_range(320_000, 0) + 1, "{at}");
        assert!(passes < MAX_PASSES, "{at}");
    }
}

/// 0.11 Hz between 0.2 and 2.2 V on both channels, from 1 V/div and any phase, whose records differ
/// by offset and noise: both end at one V/div. Else the same signal is shown at two heights.
#[test]
fn one_slow_signal_on_both_channels_ends_at_one_range() {
    for step in 0..40 {
        let phase = f64::from(step) / 40.0;
        let input = Input { dc_uv: 1.2e6, phase, ..Input::sine(0.11, 2e6) };
        for (noise, offset) in [([4, 2], 1.0), ([2, 5], -1.0)] {
            let inputs = [(noise[0], offset), (noise[1], -offset)]
                .map(|(noise_codes, offset_codes)| Input { noise_codes, offset_codes, ..input });
            let (n, ..) = auto_with(&user_at(1_000_000, Tb::Us500, [true; 2]), inputs);
            assert_eq!(n.ch[0].range, n.ch[1].range, "{noise:?} {offset} {input:?}");
        }
    }
}

/// The same signal from 5 and 10 V/div, where one code is 0.2 or 0.4 V: the end is one V/div with
/// the signal whole on the screen and 1 division tall or more.
#[test]
fn one_slow_signal_on_both_channels_is_shown_tall_from_a_large_range() {
    for step in 0..40 {
        let phase = f64::from(step) / 40.0;
        let input = Input { dc_uv: 1.2e6, phase, ..Input::sine(0.11, 2e6) };
        let inputs = [(2, -1.0), (5, 1.0)].map(|(noise_codes, offset_codes)| Input {
            noise_codes,
            offset_codes,
            ..input
        });
        for from_uv in [5_000_000, 10_000_000] {
            let (n, ..) = auto_with(&user_at(from_uv, Tb::Us500, [true; 2]), inputs);
            let code_uv = f64::from(vdiv_uv(n.ch[0].range)) / f64::from(PX_PER_DIV);
            let whole = n.ch.iter().all(|c| {
                [0.2e6, 2.2e6].iter().all(|uv| (uv / code_uv + f64::from(c.pos)).abs() <= 100.0)
            });
            let at = std::format!("from {from_uv} phase {phase}: {:?}", n.ch);
            assert!(n.ch[0].range == n.ch[1].range && 2e6 / code_uv >= 25.0 && whole, "{at}");
        }
    }
}

/// Two slow signals that differ, 1.2 to 3.2 V and 0.2 to 2.2 V, from unlike ranges: each is fitted
/// from its own levels. Else one is shown at the 10 V/div it started from, 0.2 divisions tall, or
/// in part beyond the edge.
#[test]
fn two_slow_signals_from_unlike_ranges_are_shown_whole_and_tall() {
    for step in 0..40 {
        let phase = f64::from(step) / 40.0;
        let inputs =
            [(2.2e6, 4, 1.0), (1.2e6, 2, -1.0)].map(|(dc_uv, noise_codes, offset_codes)| Input {
                dc_uv,
                phase,
                noise_codes,
                offset_codes,
                ..Input::sine(0.11, 2e6)
            });
        for from_uv in [[500_000, 10_000_000], [10_000_000, 1_000_000]] {
            let mut user = user_at(1_000_000, Tb::Us500, [true; 2]);
            for c in 0..2 {
                user.ch[c].range = range_of(from_uv[c]);
            }
            let (n, ..) = auto_with(&user, inputs);
            for c in 0..2 {
                let code_uv = f64::from(vdiv_uv(n.ch[c].range)) / f64::from(PX_PER_DIV);
                let ends =
                    [-1e6, 1e6].map(|uv| (inputs[c].dc_uv + uv) / code_uv + f64::from(n.ch[c].pos));
                let shown = ends.iter().all(|px| px.abs() <= 100.0) && ends[1] - ends[0] >= 25.0;
                assert!(shown, "from {from_uv:?} phase {phase} ch{c}: {ends:?} {:?}", n.ch);
            }
        }
    }
}

/// A sine of 0.7 Hz alone, flat in the records at 1 V/div. Only the closer look at the end of the
/// search can show that it is no flat input, and clips. Else AUTO ends at 1 V/div at some phases,
/// where 400 mVpp are a line of 10 codes.
#[test]
fn a_slow_signal_alone_that_clips_the_last_look_is_fitted() {
    for vpp_uv in [400e3, 1e6] {
        for tb in [Tb::Ms1, Tb::Us5, Tb::Ns200] {
            for step in 0..20 {
                let phase = f64::from(step) / 20.0;
                let slow = Input { phase, noise_codes: 2, ..Input::sine(0.7, vpp_uv) };
                let (n, ..) = auto_with(&user_at(1_000_000, tb, [true, false]), [slow; 2]);
                let vdiv = f64::from(vdiv_uv(n.ch[0].range));
                assert!(vpp_uv >= 2.0 * vdiv, "{vpp_uv} uV, {tb:?}, phase {phase}: {n:?}");
            }
        }
    }
}

/// 100 mVpp alone at 0.7 or 1.4 Hz are 2.5 codes at 1 V/div. The records before the end of the
/// search show only a level; without a closer look there AUTO ends with a flat line at 1 V/div.
#[test]
fn a_slow_signal_alone_of_a_few_codes_is_looked_at_closer_at_the_search_end() {
    for hz in [0.7, 1.4] {
        for step in 0..20 {
            let phase = f64::from(step) / 20.0;
            let slow = Input { phase, noise_codes: 2, ..Input::sine(hz, 100e3) };
            let (n, ..) = auto_with(&user_at(1_000_000, Tb::Ms1, [true, false]), [slow; 2]);
            assert_eq!(vdiv_uv(n.ch[0].range), 20_000, "{hz} Hz, phase {phase}: {n:?}");
        }
    }
}

/// Sines alone, of which the last record of the search, 1.6 s, often shows no whole
/// period. Else AUTO ends at 1 ms/div, where they are a flat line, or, when the ranges of the parts
/// went up and down until `MAX_PASSES`, cut off at the edge of the screen.
fn slow_signal_alone_is_shown_whole(hz: &[f64], vpp_uv: f64) {
    for &hz in hz {
        for step in 0..40 {
            let phase = f64::from(step) / 40.0;
            let slow = Input { phase, noise_codes: 2, ..Input::sine(hz, vpp_uv) };
            let (n, ..) = auto_with(&user_at(1_000_000, Tb::Ms1, [true, false]), [slow; 2]);
            let periods = hz * 12.0 * n.tb.ns() as f64 / 1e9;
            let px = vpp_uv * 25.0 / f64::from(vdiv_uv(n.ch[0].range));
            let whole = px >= 25.0 && px / 2.0 + f64::from(n.ch[0].pos.abs()) <= 104.0;
            let at = std::format!("{vpp_uv} uV {hz} Hz phase {phase}: {n:?}");
            assert!((1.5..=12.0).contains(&periods) && whole, "{periods} periods, {px} px, {at}");
        }
    }
}

#[test]
fn a_slow_signal_alone_ends_at_a_timebase_that_shows_it() {
    slow_signal_alone_is_shown_whole(&[0.5, 0.7, 1.0], 100e3);
}

#[test]
fn a_part_of_a_slow_signal_does_not_choose_its_range() {
    slow_signal_alone_is_shown_whole(&[0.5, 0.7, 1.0], 2e6);
}

/// The last record shows half a period: one end of the signal and a part of the way to the other.
/// With that part in the middle, a quarter of the signal is off the screen.
#[test]
fn a_part_of_a_slow_signal_does_not_choose_its_position() {
    slow_signal_alone_is_shown_whole(&[0.32], 400e3);
}

/// AUTO's next Setup after passes on CH1 alone at 50 mV/div and 100 ms/div, all with a sine of 60
/// codes; of each pass the period of the counter and that of the record.
fn after_roll_passes(periods: &[(Option<u64>, Option<u64>)]) -> Setup {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&user_at(50_000, TB_DEFAULT, [true, false]));
    s.tb = TB_NO_EDGE_MAX;
    let mut next = s;
    for &(counter, record_ps) in periods {
        let level = LevelSample { mean_milli_code: 0, p2p: 60, top: 30, base: -30 };
        let period_ps = counter.or(record_ps);
        let cm = ChMeas { level, min: -30, period_ps, record_ps, hidden: counter.is_some() };
        next = match a.step(&s, [Some(cm), None]) {
            Step::Again(n) | Step::Done(n) => n,
        };
    }
    next
}

/// A period the counter gets from the noise at the crest of a slow signal (200 us).
const NOISE_PS: u64 = 200_000_000;

/// 10 kHz sampled at 100 ms/div can look like a slow signal; judged as one it gets a wrong range.
#[test]
fn a_fast_signal_that_a_slow_record_aliases_is_judged_at_its_period() {
    let period_ps = 100_000_000;
    let n = after_roll_passes(&[(Some(period_ps), Some(5_000_000_000_000))]);
    assert_eq!(n.tb, fit_tb(period_ps));
}

/// 0.3 Hz: passes at the timebases of its period, 500 ms/div and up, took 100 s.
#[test]
fn a_period_longer_than_the_search_ends_it() {
    let (mut a, mut s) = (Autoset::new(), user_at(50_000, TB_SLOW, [true, false]));
    let level = LevelSample { mean_milli_code: 0, p2p: 120, top: 60, base: -60 };
    let period_ps = Some(3_333_000_000_000);
    let cm = ChMeas { level, min: -60, period_ps, record_ps: period_ps, hidden: false };
    loop {
        match a.step(&s, [Some(cm), None]) {
            Step::Again(n) => s = n,
            Step::Done(n) => break assert!(n.tb > TB_SLOW, "{n:?}"),
        }
        assert!(s.tb <= TB_SLOW, "a pass at {:?}", s.tb);
    }
}

/// AUTO's Setup after a pass on CH1 alone at `vdiv` and `tb`, where the counter gave `counted_ps`
/// and the record of `codes` none, and one at the Setup that led to, with a record of
/// `codes_there`.
fn after_period_checked(tb: Tb, vdiv: u32, counted_ps: u64, codes: [u8; 2]) -> Setup {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&user_at(vdiv, TB_DEFAULT, [true, false]));
    s.tb = tb;
    for (pass, p2p) in codes.into_iter().enumerate() {
        let half = (p2p / 2) as i8;
        let level = LevelSample { mean_milli_code: 0, p2p, top: half, base: -half };
        let counted = Some(counted_ps);
        let record_ps = counted.filter(|_| pass == 1 && p2p >= NOISY_CODES);
        let hidden = record_ps.is_none();
        let cm = ChMeas { level, min: -half, period_ps: counted, record_ps, hidden };
        let next = a.step(&s, [Some(cm), None]);
        let (Step::Again(n) | Step::Done(n)) = next;
        if pass == 0 {
            assert_eq!(n.tb, fit_tb(counted_ps), "the pass that tells");
        }
        s = n;
    }
    s
}

/// AUTO's end on CH1 alone, first measured at `vdiv` and `tb`: `record` gives the height (uV) of a
/// record at a timebase, the period of the counter and that of the record.
fn end_on_parts(
    tb: Tb,
    vdiv: u32,
    mut record: impl FnMut(Tb) -> (i64, Option<u64>, Option<u64>),
) -> Setup {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&user_at(vdiv, TB_DEFAULT, [true, false]));
    s.tb = tb;
    loop {
        let (uv, counter, record_ps) = record(s.tb);
        let p2p = (uv / code_uv(s.ch[0].range)).min(239) as u8;
        let half = (p2p / 2) as i8;
        let cm = ChMeas {
            level: LevelSample { mean_milli_code: 0, p2p, top: half, base: -half },
            min: -half,
            period_ps: counter.or(record_ps),
            record_ps,
            hidden: counter.is_some(),
        };
        match a.step(&s, [Some(cm), None]) {
            Step::Again(n) => s = n,
            Step::Done(n) => return n,
        }
    }
}

/// 0.7 Hz with its noise counted in every pass, met first at 100 ms/div or on a slope at 10 ms/div:
/// AUTO ends where the signal is shown. Else it is a flat line at the timebase of the noise.
#[test]
fn noise_counted_on_a_slow_signal_sets_no_timebase() {
    for (tb, vdiv) in [(TB_SLOW, 50_000), (Tb::Ms10, 10_000)] {
        for shown in [None, Some(1_430_000_000_000)] {
            let n = end_on_parts(tb, vdiv, |tb| match tb {
                _ if tb >= TB_SLOW => (100_000, Some(NOISE_PS), shown),
                _ if tb >= Tb::Ms10 => (48_000, Some(NOISE_PS), None),
                _ => (8_000, Some(NOISE_PS), None),
            });
            assert!(n.tb >= TB_SLOW, "{tb:?} {shown:?}: {n:?}");
        }
    }
}

/// A slope at 10 ms/div with its noise counted, then the crest there with a period of noise in
/// every record. The record at 1 ms/div, where that leads to, is over half as tall as the crest,
/// but not as the slope, the tallest record. Else AUTO goes to and fro between the two until
/// `MAX_PASSES` and ends on a part of the signal.
#[test]
fn a_second_period_of_noise_is_judged_by_the_tallest_record_of_all() {
    let noise_ps = Some(5_000_000_000);
    let mut slope = true;
    let n = end_on_parts(Tb::Ms10, 20_000, |tb| match tb {
        _ if tb >= TB_SLOW => (100_000, None, None),
        _ if tb >= Tb::Ms10 && core::mem::take(&mut slope) => (48_000, Some(NOISE_PS), None),
        _ if tb >= Tb::Ms10 => (30_000, None, noise_ps),
        Tb::Ms1 => (18_000, None, None),
        _ => (8_000, None, None),
    });
    assert!(n.tb >= TB_SLOW, "{n:?}");
}

/// A signal of 800 mVpp around GND, so slow that a record is flat at one level and the next one at
/// the other, then one of a low or a clipped part of it with a period of the noise. AUTO keeps the
/// levels it saw. Else range and position fit that part, and the trace leaves the screen.
#[test]
fn a_period_of_noise_in_a_part_of_a_slow_signal_keeps_the_levels_seen() {
    let flat = [[396_000, 400_000], [-400_000, -396_000]];
    for part in [[300_000, 340_000], [-100_000, 9_000_000]] {
        let mut a = Autoset::new();
        let mut s = Autoset::begin(&user_at(200_000, TB_DEFAULT, [true, false]));
        for (uv, noise_ps) in [(flat[0], None), (flat[1], None), (part, Some(NOISE_PS))] {
            let code_uv = code_uv(s.ch[0].range);
            let pos = i64::from(s.ch[0].pos);
            let [base, top] = uv.map(|uv| (uv / code_uv + pos).clamp(-119, 119) as i8);
            let mean_milli_code = ((uv[0] + uv[1]) * 500 / code_uv) as i32;
            let level = LevelSample { mean_milli_code, p2p: top.abs_diff(base), top, base };
            let hidden = noise_ps.is_some();
            let cm = ChMeas { level, min: base, period_ps: noise_ps, record_ps: None, hidden };
            let Step::Again(n) = a.step(&s, [Some(cm), None]) else { panic!("ends at {s:?}") };
            s = n;
        }
        let (lo_uv, hi_uv) = a.still(ChannelId::Ch1).expect("the levels seen").ends_uv();
        assert!(lo_uv < -390_000 && hi_uv > 390_000, "{part:?}: {lo_uv} to {hi_uv}");
    }
}

/// A slope at 10 ms/div with its noise counted, then a record at 1 ms/div that shows a period of
/// 5 ms, under half as tall as the slope. Else AUTO ends there, on a part of the signal.
#[test]
fn a_period_in_a_low_part_of_the_signal_does_not_end_the_search() {
    let noise_ps = Some(5_000_000_000);
    let n = end_on_parts(Tb::Ms10, 20_000, |tb| match tb {
        _ if tb >= TB_SLOW => (100_000, None, None),
        _ if tb >= Tb::Ms10 => (48_000, Some(NOISE_PS), None),
        Tb::Ms1 => (18_000, None, noise_ps),
        _ => (8_000, None, None),
    });
    assert!(n.tb >= TB_SLOW, "{n:?}");
}

/// 1 kHz of 250 mVpp from any Setup: a record that clips and one of 10 V/div read less than half of
/// the tallest, and are no part of a slower signal.
#[test]
fn a_record_that_cannot_show_the_height_is_no_part_of_a_signal() {
    for vdiv in VDIV_UV {
        for tb in [Tb::Ns200, Tb::Us5, TB_DEFAULT] {
            let user = user_at(vdiv, tb, [true, false]);
            let (n, ..) = auto_from(&user, [(1e3, 250e3), (0.0, 0.0)]);
            assert_eq!(n.tb, fit_tb(1_000_000_000), "from {vdiv} uV {tb:?}: {n:?}");
        }
    }
}

/// 10 kHz, sampled once per period by the slow record, is as tall at its own timebase.
#[test]
fn a_fast_signal_as_tall_at_its_timebase_keeps_it() {
    let period_ps = 100_000_000;
    let n = after_period_checked(TB_NO_EDGE_MAX, 50_000, period_ps, [53, 53]);
    assert_eq!(n.tb, fit_tb(period_ps));
}

/// 1 Hz, 100 mVpp: the last pass clipped, and AUTO ended at 100 ms/div with 1.2 periods shown.
#[test]
fn a_last_pass_that_clips_still_sets_the_timebase_of_the_period() {
    let period_ps = Some(1_000_000_000_000);
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&user_at(20_000, TB_DEFAULT, [true, false]));
    s.tb = TB_NO_EDGE_MAX;
    let level = LevelSample { mean_milli_code: 0, p2p: 239, top: 119, base: -120 };
    let cm = ChMeas { level, min: -120, period_ps, record_ps: period_ps, hidden: false };
    let ends = (1..=MAX_PASSES).find_map(|_| match a.step(&s, [Some(cm), None]) {
        Step::Done(n) => Some(n.tb),
        Step::Again(_) => None,
    });
    assert_eq!(ends, period_ps.map(fit_tb));
}

/// A period of noise that a pass at this timebase and V/div (mV) meets once; `counted`: the counter
/// gives it, else the record shows it.
struct Noise {
    tb: Tb,
    vdiv_mv: u32,
    ps: u64,
    counted: bool,
}

/// AUTO from 1 V/div and 1 ms/div on a sine of 100 mVpp and `hz` alone, from any phase, whose
/// passes meet the periods `met` in this order: it ends whole on the screen, 1 division tall or
/// more, at 100 ms/div or slower.
fn slow_sine_is_shown_whole_despite(hz: f64, met: &[Noise]) {
    for step in 0..500 {
        for noise_codes in [2, 3] {
            let phase = f64::from(step) / 500.0;
            let sine = Input { phase, noise_codes, noise_at_min: 19, ..Input::sine(hz, 100e3) };
            let mut left = met.iter().peekable();
            let (n, ..) = auto_run(&user_at(1_000_000, TB_DEFAULT, [true, false]), |s, ms| {
                let mut cm = sine.after(ms).meas(s, ChannelId::Ch1);
                // no other period than those of `met` and that of the sine
                (cm.period_ps, cm.hidden) = (cm.record_ps, false);
                let here = |n: &&Noise| (n.tb, n.vdiv_mv * 1000) == (s.tb, vdiv_uv(s.ch[0].range));
                if let Some(n) = left.next_if(here) {
                    (cm.period_ps, cm.hidden) = (Some(n.ps), n.counted);
                    cm.record_ps = cm.period_ps.filter(|_| !n.counted);
                }
                [Some(cm), None]
            });
            let px = 100e3 * 25.0 / f64::from(vdiv_uv(n.ch[0].range));
            let whole = px >= 25.0 && px / 2.0 + f64::from(n.ch[0].pos.abs()) <= 104.0;
            assert!(whole && n.tb >= TB_SLOW, "phase {phase}, {noise_codes} codes: {n:?}");
        }
    }
}

/// 1 Hz. Else the search goes up and down between parts of the slope until `MAX_PASSES`, and the
/// signal ends cut off at the edge of the screen.
#[test]
fn periods_of_noise_on_a_slope_do_not_use_up_the_passes() {
    let noise = |tb, ps| Noise { tb, vdiv_mv: 10, ps, counted: false };
    let met = [
        noise(Tb::Ms1, 67_000_000),
        noise(Tb::Ms10, 3_450_000_000),
        noise(Tb::Ms10, 5_100_000_000),
    ];
    slow_sine_is_shown_whole_despite(1.0, &met);
}

/// 1.4 Hz. Else the passes at the timebases of the two periods leave none for the signal: AUTO ends
/// on a flat line.
#[test]
fn a_period_of_noise_counted_and_one_recorded_leave_passes_for_the_signal() {
    let noise = |ps, counted| Noise { tb: Tb::Ms1, vdiv_mv: 10, ps, counted };
    slow_sine_is_shown_whole_despite(1.4, &[noise(33_000, true), noise(50_000_000, false)]);
}

/// 1 Hz, and a flat record at 1 V/div after the closer look with a period of noise that fits its
/// timebase. Else AUTO ends there after 3 passes, on a flat line.
#[test]
fn a_period_of_a_flat_record_after_the_looks_ends_no_search() {
    let noise = Noise { tb: Tb::Us100, vdiv_mv: 1000, ps: 590_000_000, counted: false };
    slow_sine_is_shown_whole_despite(1.0, &[noise]);
}

/// 0.3 Hz at 100 ms/div, half a period in the record: noise on its rise or fall is no period. Else
/// AUTO can end at the timebase of that period, with less than one of the signal on the screen.
#[test]
fn half_a_period_with_noise_on_an_edge_has_no_period() {
    let mut s = user_at(50_000, TB_SLOW, [true, false]);
    for (step, noise_codes) in (0..1000).flat_map(|step| [4, 6, 8].map(|noise| (step, noise))) {
        let phase = f64::from(step) / 1000.0;
        s.ch[0].range = range_of(if step % 2 == 0 { 50_000 } else { 100_000 });
        let cm = Input { phase, noise_codes, ..Input::sine(0.3, 100e3) }.meas(&s, ChannelId::Ch1);
        assert_eq!(cm.record_ps, None, "phase {phase}, {noise_codes} codes of noise");
    }
}

/// 1 Hz of 100 mVpp on 2.5 V, 5 codes tall at 500 mV/div: the record at 100 ms/div keeps its period
/// at a third of the phases or more, a quarter with the rule for taller ones. Else AUTO ends at
/// 1 ms/div, with a flat line.
#[test]
fn a_low_record_keeps_a_period_with_two_full_edges() {
    let mut s = user_at(500_000, TB_SLOW, [true, false]);
    s.ch[0].pos = -125;
    let shown = |step: &u32| {
        let phase = f64::from(*step) / 100.0;
        let input = Input { phase, dc_uv: 2.5e6, ..Input::sine(1.0, 100e3) };
        input.meas(&s, ChannelId::Ch1).record_ps.is_some()
    };
    let kept = (0..100).filter(shown).count();
    assert!(kept >= 33, "{kept} of 100 phases");
}

/// 2 Vpp at 1.4 Hz from 1 V/div: the record at 100 ms/div that shows its period also sets its
/// smaller V/div. Else AUTO takes 5 s more to confirm that. Beside 8 Vpp, which clips there and
/// needs more passes, both still end whole and 1 division tall or more.
#[test]
fn the_smaller_range_for_a_slow_period_takes_no_pass_of_its_own() {
    for (step, beside) in (0..40).flat_map(|step| [(step, false), (step, true)]) {
        let phase = f64::from(step) / 40.0;
        let vpp_uv = [2e6, 8e6];
        let inputs = vpp_uv.map(|v| Input { phase, noise_codes: 2, ..Input::sine(1.4, v) });
        let (mut period_shown, mut more_passes) = (false, 0);
        let (n, ..) = auto_run(&user_at(1_000_000, TB_DEFAULT, [true, beside]), |s, ms| {
            more_passes += u32::from(period_shown);
            let m = ChannelId::each(|ch| {
                s.ch[ch.index()].on.then(|| inputs[ch.index()].after(ms).meas(s, ch))
            });
            let shown = |cm: &ChMeas| cm.periodic() && !cm.hidden && !cm.level.clipped();
            period_shown |= s.tb >= TB_SLOW && m.iter().flatten().all(shown);
            m
        });
        assert!(beside || more_passes == 0, "phase {phase}: {more_passes} more passes");
        for c in 0..1 + usize::from(beside) {
            let px = vpp_uv[c] / f64::from(vdiv_uv(n.ch[c].range)) * f64::from(PX_PER_DIV);
            let whole = px / 2.0 + f64::from(n.ch[c].pos.abs()) <= 104.0;
            assert!(px >= 25.0 && whole, "phase {phase}, beside {beside}: {:?}", n.ch);
        }
    }
}

/// 100 mVpp at 0.7 Hz from 10 V/div, alone and beside 1 Vpp. A code there is 0.4 V, so only the
/// looks before show that the signal is near GND, and the one at the search end is close enough for
/// it. Else it is taken for the hum of an open input and stays a flat line at 10 V/div.
#[test]
fn a_small_slow_signal_from_a_large_range_is_shown_tall() {
    for (step, beside) in (0..40).flat_map(|step| [(step, false), (step, true)]) {
        let phase = f64::from(step) / 40.0;
        let vpp_uv = [100e3, 1e6];
        let inputs = vpp_uv.map(|v| Input {
            phase,
            noise_codes: 2,
            noise_at_min: 19,
            ..Input::sine(0.7, v)
        });
        let (n, ..) = auto_with(&user_at(10_000_000, TB_DEFAULT, [true, beside]), inputs);
        for c in 0..1 + usize::from(beside) {
            let px = vpp_uv[c] / f64::from(vdiv_uv(n.ch[c].range)) * f64::from(PX_PER_DIV);
            let whole = px / 2.0 + f64::from(n.ch[c].pos.abs()) <= 104.0;
            assert!(px >= 25.0 && whole, "phase {phase}, beside {beside}: {:?}", n.ch);
        }
    }
}

/// AUTO's end on CH1 alone from `vdiv`, 1 ms/div: each pass shows the next one of the parts `fast`
/// (mV, and the period its noise shows), from 100 ms/div on the `part` (mV) of a slow signal that
/// AUTO sees no period of.
fn end_on_levels(vdiv: u32, fast: &[([i32; 2], Option<u64>)], part: [i32; 2]) -> Setup {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(&user_at(vdiv, TB_DEFAULT, [true, false]));
    let mut fast = fast.iter().cycle();
    loop {
        let (ends, period_ps) = match fast.next() {
            Some(&fast) if s.tb < TB_SLOW => fast,
            _ => (part, None),
        };
        let ch = s.ch[0];
        let code = |mv: i32| i64::from(mv) * 1000 / code_uv(ch.range) + i64::from(ch.pos);
        let [base, top] = ends.map(|mv| code(mv).clamp(-120, 119) as i8);
        let p2p = top.abs_diff(base);
        let mean_milli_code = (i32::from(base.midpoint(top)) - ch.pos) * 1000;
        let level = LevelSample { mean_milli_code, p2p, top, base };
        let cm = ChMeas { level, min: base, period_ps, record_ps: period_ps, hidden: false };
        match a.step(&s, [Some(cm), None]) {
            Step::Again(n) => s = n,
            Step::Done(n) => return n,
        }
    }
}

/// 0.3 Hz of 400 mVpp on 2.5 V, 20 codes tall at 500 mV/div: the last record is a part of 15, but
/// the levels of all are 19 apart. Else AUTO ends at 1 ms/div, with a flat line.
#[test]
fn a_last_part_too_low_for_the_counter_ends_at_a_slow_timebase() {
    let flat = [2316, 2680, 2297, 2693, 2297].map(|mv| ([mv; 2], None));
    let n = end_on_levels(1_000_000, &flat, [2400, 2700]);
    assert!(n.tb >= TB_SLOW, "{n:?}");
}

/// 100 mVpp from 10 V/div: the look at the search end is at 200 mV/div, where it is 14 codes tall.
/// Taken for hum, it ends as a flat line at 10 V/div.
#[test]
fn a_slow_signal_low_in_the_look_at_the_search_end_is_no_hum() {
    let sine = Input { phase: 0.125, noise_codes: 2, noise_at_min: 19, ..Input::sine(1.0, 100e3) };
    let user = user_at(10_000_000, Tb::Ms1, [true, false]);
    let (n, _, _) = auto_with(&user, [sine; 2]);
    assert!(vdiv_uv(n.ch[0].range) <= 100_000, "{n:?}");
}

/// 0.3 Hz of 100 mVpp on 0.3 V from 100 mV/div: the flat record at 50 mV/div, 100 us/div has a
/// period of noise that fits its timebase. Else AUTO ends there, with a flat line.
#[test]
fn a_period_of_a_flat_record_where_the_counter_counts_noise_ends_no_search() {
    let flat =
        [([300; 2], None), ([310; 2], None), ([290; 2], None), ([300; 2], Some(450_000_000))];
    let n = end_on_levels(100_000, &flat, [250, 350]);
    assert!(n.tb >= TB_SLOW, "{n:?}");
}

/// 0.7 Hz of 100 mVpp from 1 V/div: a part at 10 ms/div and 20 mV/div, with a period of its noise,
/// leads to 10 mV/div. The next one clips there, and the search end is at 1 V/div again. Without a
/// look the signal is 3 codes tall there, and AUTO ends at 1 ms/div, with a flat line.
#[test]
fn a_slow_signal_that_clips_the_look_before_the_search_end_is_shown() {
    let mut parts =
        [[0, 80], [-22, -14], [-4, 4], [-16, -5], [6, 42], [-30, 0]].map(|mv| (mv, None));
    parts[4].1 = Some(3_400_000_000);
    let n = end_on_levels(1_000_000, &parts, [-30, 70]);
    assert!(n.tb >= TB_SLOW && vdiv_uv(n.ch[0].range) <= 50_000, "{n:?}");
}
