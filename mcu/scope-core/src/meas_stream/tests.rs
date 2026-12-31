//! Host tests of the measurement stream: levels, edges, pairs and the line fit.
use super::*;
use core::f64::consts::PI;

const N: usize = 8000;

fn measure(x: &[i8]) -> (SignalLevels, Option<TimingResult>) {
    let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
    let mut l = LevelHistogram::default();
    for c in pops.chunks(2048) {
        l.add(c);
    }
    let lr = l.finish().unwrap();
    let t = Thresholds::of(&lr).map(|lv| {
        let mut t = Timing::new(lv);
        for c in pops.chunks(2048) {
            t.add(&kept_codes(c));
        }
        t.finish()
    });
    (lr, t)
}

/// Deterministic +-1 code noise.
fn noise(n: usize) -> i8 {
    [0, 1, 0, -1, 0, 0, 1, -1, 0][(n * 7 + n / 3) % 9]
}

fn square(period: f64, duty: f64, base: i8, top: i8, phase: f64, noisy: bool) -> Vec<i8> {
    (0..N)
        .map(|n| {
            let f = ((n as f64 + phase) / period).fract();
            let v = if f < duty { top } else { base };
            v + if noisy { noise(n) } else { 0 }
        })
        .collect()
}

fn sine(period: f64, amp: f64, off: f64) -> Vec<i8> {
    (0..N).map(|n| (off + amp * (2.0 * PI * n as f64 / period).sin()).round() as i8).collect()
}

/// Tolerances vs the generator truth: period 1 step, levels 1 code, duty 1 %.
fn check_period(t: &TimingResult, period: f64) {
    let p = t.period().unwrap() as f64 / SUB as f64;
    assert!((p - period).abs() <= 1.0, "period {p} vs {period}");
}

/// A PEAK record of a square (every pair = (min, max) over its 2 samples, a +-3 code band on
/// both levels): read as plain samples the falling edge pair (base - 3, top + 3) after a top
/// pair gives one bogus rising edge per period (the cause, pinned: about twice the rising
/// count, period about half); with the pair adapter period and duty are within 1 step and 1 %
/// at depth 4000 (one-read replay: kept u8 codes, Step::Replay chunks) and 32768 (two reads:
/// FIFO pops, odd chunks).
#[test]
fn peak_pairs_time_as_their_mid() {
    fn peak_square(n: usize, period: f64, duty: f64, base: i8, top: i8) -> Vec<i8> {
        const SUBS: usize = 16; // sub-samples per pair (2 samples)
        let mut v = Vec::with_capacity(n);
        for k in 0..n / 2 {
            let (mut lo, mut hi) = (i8::MAX, i8::MIN);
            for j in 0..SUBS {
                let t = 2.0 * k as f64 + 2.0 * j as f64 / SUBS as f64;
                let x = if ((t + 31.0) / period).fract() < duty { top } else { base };
                (lo, hi) = (lo.min(x), hi.max(x));
            }
            v.extend([lo - 3, hi + 3]);
        }
        v
    }
    for (depth, period, duty) in
        [(4000usize, 250.5, 0.5), (4000, 177.3, 0.3), (32768, 250.5, 0.5), (32768, 1234.5, 0.25)]
    {
        let x = peak_square(depth, period, duty, -40, 60);
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        let mut l = LevelHistogram::default();
        pops.chunks(2048).for_each(|c| l.add(c));
        let lr = l.finish().unwrap();
        let lv = Thresholds::of(&lr).unwrap();
        let periods = depth as f64 / period;
        // the cause: plain samples
        let mut plain = Timing::new(lv);
        pops.chunks(64).for_each(|c| plain.add(&kept_codes(c)));
        let p = plain.finish();
        assert!(
            f64::from(p.rising) > 1.6 * periods,
            "{depth} {period}: plain rising {} of {periods:.1} periods",
            p.rising
        );
        let pp = p.period().unwrap() as f64 / SUB as f64;
        assert!(pp < 0.7 * period, "{depth} {period}: plain period {pp}");
        // the adapter: replay (u8 kept codes) at 4000, FIFO pops in odd chunks at 32768 (both
        // reads of the record)
        let t = if depth == 4000 {
            let kept: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
            let mut t = Timing::with_pairs(lv, true);
            kept.chunks(crate::take::CHUNK_POPS as usize).for_each(|c| t.add(c));
            t.finish()
        } else {
            let mut t = Timing::with_pairs(lv, true);
            pops.chunks(333).for_each(|c| t.add(&kept_codes(c)));
            t.finish()
        };
        let got = t.period().unwrap() as f64 / SUB as f64;
        assert!((got - period).abs() <= 1.0, "{depth}: period {got} vs {period}");
        assert!(
            (f64::from(t.rising) - periods).abs() <= 1.0,
            "{depth}: rising {} of {periods:.1}",
            t.rising
        );
        let d = f64::from(t.duty_permille().unwrap()) / 1000.0;
        assert!((d - duty).abs() <= 0.01, "{depth}: duty {d} vs {duty}");
        // chunking free: one add = many
        let mut one = Timing::with_pairs(lv, true);
        one.add(&kept_codes(&pops));
        assert_eq!(one.finish(), t, "{depth}: chunk invariant");
    }
}

/// The levels and the timing of a PEAK record of `n` samples of the generator `f` (code at a
/// time in steps): each pair = (min, max) over the time of its 2 samples.
fn peak_record(n: usize, f: impl Fn(f64) -> f64) -> (SignalLevels, TimingResult) {
    const SUBS: usize = 16;
    let pops: Vec<u16> = (0..n / 2)
        .flat_map(|k| {
            let (lo, hi) = (0..SUBS)
                .map(|j| f(2.0 * (k as f64 + j as f64 / SUBS as f64)))
                .fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
            [lo, hi].map(|v| i16::from(v.round() as i8) as u16)
        })
        .collect();
    let mut l = LevelHistogram::default();
    pops.chunks(2048).for_each(|c| l.add(c));
    let l = l.finish().unwrap();
    let t = Timing::of(&l, true).map(|mut t| {
        pops.chunks(63).for_each(|c| t.add(&kept_codes(c)));
        t.finish()
    });
    (l, t.unwrap_or_default())
}

/// The rise and fall times of small sines that are off by more than 3 % and half a step (the
/// first few): `time` = the timing of a record of the generator it gets (code at a time in
/// steps).
fn small_sine_swings_missed(time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult) -> Vec<String> {
    let mut missed = Vec::new();
    for codes in [5, 6, 7, 8, 9, 10, 11, 12, 14, 16, 19, 20, 24, 31, 40] {
        // top and base are whole codes: the middle of an odd number of them is half a code
        let (amp, off) = (f64::from(codes) / 2.0, f64::from(codes % 2) / 2.0);
        // no small ratio of whole numbers: such a period meets the codes at the same few places
        // in every cycle, and the time is off by up to the distance of two samples
        for period in [45.7, 61.3, 101.7, 333.3, 900.7] {
            for phase in [0.0, 0.2, 0.4, 0.6, 0.8] {
                let t = time(&|x| off + amp * (2.0 * PI * (x / period + phase)).sin());
                // sin from -0.8 to 0.8
                let right = 0.8f64.asin() / PI * period;
                let steps = |swings: Option<Sums>| {
                    swings.and_then(|s| s.mean()).unwrap_or(0) as f64 / SUB as f64
                };
                let (rise, fall) = (steps(t.rise_times()), steps(t.fall_times()));
                if (rise - right).abs().max((fall - right).abs()) > (0.03 * right).max(0.5) {
                    missed.push(format!(
                        "{codes} codes, period {period}, phase {phase}: rise {rise:.2} fall {fall:.2}, right {right:.2}"
                    ));
                }
            }
        }
    }
    missed.truncate(6);
    missed
}

#[test]
fn small_sine_shows_its_rise_and_fall_time() {
    let missed = small_sine_swings_missed(|f| {
        measure(&(0..4000).map(|n| f(f64::from(n)).round() as i8).collect::<Vec<_>>())
            .1
            .unwrap_or_default()
    });
    assert_eq!(missed, Vec::<String>::new());
}

#[test]
fn small_sine_of_peak_pairs_shows_its_rise_and_fall_time() {
    let missed = small_sine_swings_missed(|f| peak_record(4000, f).1);
    assert_eq!(missed, Vec::<String>::new());
}

/// The middle of a (min, max) pair with an odd sum is half a code: a rounded one moves both
/// edges of a small sine.
#[test]
fn small_sine_of_peak_pairs_has_equal_widths() {
    for amp in [3.0, 4.0, 6.0] {
        for period in [16.0, 24.0, 45.5, 60.0, 100.0, 333.0, 900.0] {
            // on the screen centre, and off it by an odd and by a large number of codes
            for (phase, off) in [(0.0, 0.0), (0.2, 1.0), (0.4, -87.0), (0.6, 100.0), (0.8, 0.0)] {
                let (_, t) =
                    peak_record(4000, |x| off + amp * (2.0 * PI * (x / period + phase)).sin());
                let steps = |widths: Option<Sums>| {
                    widths.and_then(|w| w.mean()).unwrap_or(0) as f64 / SUB as f64
                };
                let (high, low) = (steps(t.high_widths()), steps(t.low_widths()));
                let half = |w: f64| (w - period / 2.0).abs() <= 0.02 * period;
                assert!(
                    half(high) && half(low),
                    "{amp} codes at {off}, period {period}, phase {phase}: +W {high} -W {low}"
                );
            }
        }
    }
}

/// Periods from 2.0 to 40 steps, the fast ones close together.
fn peak_periods() -> impl Iterator<Item = f64> {
    let fine = (0..120).map(|i| 2.0 + 0.1 * f64::from(i));
    fine.chain((0..54).map(|i| 14.0 + 0.4833 * f64::from(i)))
}

const PEAK_PHASES: [f64; 4] = [0.0, 0.13, 0.5, 0.71];

/// The period `t` shows (steps).
fn shown(t: &TimingResult) -> Option<f64> {
    t.periods().map(|(span, n)| span as f64 / n as f64 / SUB as f64)
}

/// The period of a PEAK record is shown within 3 % or not at all, from 2 steps per period on:
/// a sine, and squares and pulses that are high or low for 50, 30 and 10 % of it. With 4 steps
/// in each part (a sine: 6) it is always shown.
#[test]
fn peak_period_is_right_or_not_shown() {
    let (mut wrong, mut hidden) = (Vec::new(), Vec::new());
    for (duty, amp) in
        [0.0, 0.5, 0.3, 0.1, 0.7, 0.9].map(|d| [4.0, 20.0, 119.0].map(|a| (d, a))).concat()
    {
        for (period, ph) in peak_periods().flat_map(|p| PEAK_PHASES.map(|ph| (p, ph))) {
            let t = peak_record(2000, |t| {
                let x = t / period + ph;
                match duty {
                    0.0 => amp * (2.0 * PI * x).sin(),
                    _ if x.fract() < duty => amp,
                    _ => -amp - 1.0,
                }
            })
            .1;
            let name = format!("duty {duty} amp {amp} period {period:.2} phase {ph}");
            let part = if duty == 0.0 { 0.5 } else { duty.min(1.0 - duty) } * period;
            match shown(&t) {
                Some(got) if (got - period).abs() > 0.03 * period => {
                    wrong.push(format!("{name}: shown {got:.2}"));
                }
                None if part >= 4.0 && !(duty == 0.0 && part < 6.0) => hidden.push(name),
                _ => {}
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:?}", wrong.len(), &wrong[..wrong.len().min(12)]);
    assert!(hidden.is_empty(), "not shown: {hidden:?}");
}

/// A part missed between long ones is no missed cycle: a square of 100 steps with a glitch in a
/// high part, and noise at the slow edges of a sine, keep the period and the edge times.
#[test]
fn peak_glitch_and_noise_keep_the_period_of_a_slow_signal() {
    let glitch = |t: f64| {
        if (t % 100.0 < 50.0) != (520.0..520.3).contains(&t) { 60.0 } else { -60.0 }
    };
    let noisy =
        |t: f64| 20.0 * (2.0 * PI * t / 400.0).sin() + 3.0 * ((t * 8.0).round() * 12.9898).sin();
    for (name, t, period) in [
        ("glitch", peak_record(4000, glitch).1, 100.0),
        ("noise", peak_record(4000, noisy).1, 400.0),
    ] {
        let got = shown(&t).unwrap_or_else(|| panic!("{name}: not shown"));
        assert!((got - period).abs() <= 0.01 * period, "{name}: {got}");
        assert!(t.high_widths().is_some() && t.rise_times().is_some(), "{name}: {t:?}");
    }
}

/// Noise of the sample `n`: a whole number of codes, -4 to 4, all equally often.
fn noise_of_4_codes(n: usize) -> f64 {
    let x = (n as u32 + 1).wrapping_mul(0x9e37_79b9);
    let x = (x ^ x >> 15).wrapping_mul(0x85eb_ca6b);
    f64::from((x ^ x >> 13) % 9) - 4.0
}

/// Sines of 20 codes with that noise whose period `time` shows wrong or not at all.
fn noisy_sines_missed(time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult) -> Vec<String> {
    let shown_of = |period: f64| {
        let sine = |t: f64| (20.0 * (2.0 * PI * t / period).sin()).round();
        shown(&time(&|t| sine(t) + noise_of_4_codes(t as usize)))
    };
    [40.0, 60.0, 100.0, 170.0, 300.0, 520.0, 900.0]
        .map(|p| (p, shown_of(p)))
        .into_iter()
        .filter(|(p, got)| got.is_none_or(|got| (got - p).abs() > 0.02 * p))
        .map(|(p, got)| format!("period {p}: {got:.1?}"))
        .collect()
}

/// Noise of 4 codes makes several edges at each slow edge of a sine of 20 codes: the period
/// shown is that of the sine.
#[test]
fn noisy_sine_shows_its_period() {
    let missed = noisy_sines_missed(|f| {
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
        measure(&x).1.unwrap()
    });
    assert!(missed.is_empty(), "{missed:?}");
}

/// The same sines as PEAK records.
#[test]
fn noisy_sine_of_peak_pairs_shows_its_period() {
    let missed = noisy_sines_missed(|f| peak_record(4000, f).1);
    assert!(missed.is_empty(), "{missed:?}");
}

/// The same sines whose mean high or low width is not half the period, within 2 % of the
/// period, or whose duty is not 50 % within 2 %.
fn noisy_sine_widths_missed(time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult) -> Vec<String> {
    let mut missed = Vec::new();
    for period in [40.0, 60.0, 100.0, 170.0, 300.0, 520.0, 900.0] {
        let sine = |t: f64| (20.0 * (2.0 * PI * t / period).sin()).round();
        let t = time(&|t| sine(t) + noise_of_4_codes(t as usize));
        let part = |widths: Option<Sums>| {
            widths.and_then(|w| w.mean()).map_or(0.0, |w| w as f64 / SUB as f64 / period)
        };
        let duty = t.duty_permille().map_or(0.0, |d| f64::from(d) / 1000.0);
        let got = [part(t.high_widths()), part(t.low_widths()), duty];
        if got.iter().any(|x| (x - 0.5).abs() > 0.02) {
            missed.push(format!("period {period}: high, low, duty {got:.3?}"));
        }
    }
    missed
}

/// The parts that noise makes at the slow edges do not shorten the widths.
#[test]
fn noisy_sine_shows_its_widths_and_duty() {
    let missed = noisy_sine_widths_missed(|f| {
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
        measure(&x).1.unwrap()
    });
    assert!(missed.is_empty(), "{missed:?}");
}

/// The same sines as PEAK records.
#[test]
fn noisy_sine_of_peak_pairs_shows_its_widths_and_duty() {
    let missed = noisy_sine_widths_missed(|f| peak_record(4000, f).1);
    assert!(missed.is_empty(), "{missed:?}");
}

/// Sines of `amp` codes, with that noise, that show a wrong period or a width without one. From
/// 100 steps per period on: noise cuts a faster one into fewer parts, a wrong mean can pass.
fn drowned_sines_shown(
    amp: f64,
    time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for period in [100.0, 170.0, 300.0, 520.0, 900.0] {
        let sine = |t: f64| (amp * (2.0 * PI * t / period).sin()).round();
        let t = time(&|t| sine(t) + noise_of_4_codes(t as usize));
        let widths = t.high_widths().is_some() || t.low_widths().is_some();
        match shown(&t) {
            Some(got) if (got - period).abs() > 0.02 * period => {
                wrong.push(format!("period {period}: {got:.1}"));
            }
            None if widths => wrong.push(format!("period {period}: only widths")),
            _ => {}
        }
    }
    wrong
}

/// Noise as large as the sine makes edges at any time: no period and no width is shown.
#[test]
fn sine_as_small_as_its_noise_shows_no_wrong_period() {
    let wrong = drowned_sines_shown(4.0, |f| {
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
        measure(&x).1.unwrap()
    });
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The same as PEAK records, whose pairs halve the noise: a sine of 3 codes.
#[test]
fn sine_of_peak_pairs_as_small_as_its_noise_shows_no_wrong_period() {
    let wrong = drowned_sines_shown(3.0, |f| peak_record(4000, f).1);
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Sines of 4 codes, 50 % modulated in amplitude, lose cycles where they are small. A missed
/// stretch is one long high or one long low part, so there is no period; the kind of width
/// without such a part is right and shown, the other one is not. The widths in steps that
/// `time` shows wrong, or none at all.
fn modulated_sine_widths_missed(time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult) -> Vec<String> {
    let mut missed = Vec::new();
    for period in [126.0, 167.0, 390.0] {
        let depth = |t: f64| (1.0 + 0.5 * (2.0 * PI * t / 1500.0).sin()) / 1.5;
        let t = time(&|t| (4.0 * depth(t) * (2.0 * PI * t / period).sin()).round());
        let steps = |widths: Option<Sums>| Some(widths?.mean()? as f64 / SUB as f64);
        let widths = [steps(t.high_widths()), steps(t.low_widths())];
        let wrong = |w: &f64| (w - period / 2.0).abs() > 0.02 * period;
        if shown(&t).is_some() || widths == [None; 2] || widths.iter().flatten().any(wrong) {
            missed.push(format!("period {period}: high, low {widths:.1?}"));
        }
    }
    missed
}

#[test]
fn modulated_sine_that_loses_cycles_shows_its_right_width() {
    let missed = modulated_sine_widths_missed(|f| {
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
        measure(&x).1.unwrap()
    });
    assert!(missed.is_empty(), "{missed:?}");
}

/// Sines modulated in amplitude: the duties in 1/1000 that `time` shows wrong by 2.5 % or more,
/// and the number of the right ones in records without a period.
fn modulated_sine_duties(
    time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult,
) -> (Vec<String>, usize) {
    let (mut wrong, mut right) = (Vec::new(), 0);
    for (modulation, codes) in [(0.5, 4.0), (0.8, 4.0), (0.8, 8.0)] {
        for period in [80.0, 97.0, 115.0, 126.0, 139.0, 167.0, 390.0] {
            let depth = |t: f64| 1.0 + modulation * (2.0 * PI * t / 1500.0).sin();
            let size = codes / (1.0 + modulation);
            let t = time(&|t| (size * depth(t) * (2.0 * PI * t / period).sin()).round());
            match t.duty_permille() {
                Some(476..=524) => right += usize::from(shown(&t).is_none()),
                Some(d) => wrong.push(format!("{modulation} {codes} {period}: {d}")),
                None => {}
            }
        }
    }
    (wrong, right)
}

#[test]
fn modulated_sine_that_loses_cycles_in_one_width_shows_no_duty() {
    let (wrong, right) = modulated_sine_duties(|f| {
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
        measure(&x).1.unwrap()
    });
    assert!(wrong.is_empty() && right > 0, "wrong {wrong:?}, right {right}");
}

#[test]
fn modulated_sine_of_peak_pairs_that_loses_cycles_in_one_width_shows_no_duty() {
    let (wrong, right) = modulated_sine_duties(|f| peak_record(4000, f).1);
    assert!(wrong.is_empty() && right > 0, "wrong {wrong:?}, right {right}");
}

/// The timing of the 4000 plain samples `f`.
fn plain_timing(f: &dyn Fn(f64) -> f64) -> TimingResult {
    let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)) as i8).collect();
    measure(&x).1.unwrap()
}

/// Sines whose frequency varies by `deviation` of its mean over `cycles` cycles: what `time`
/// shows for the period and the widths, where a value is missing or more than 2 % of the period
/// off. The cases are (deviation, cycles, codes, period).
fn varying_frequency_missed(
    time: impl Fn(&dyn Fn(f64) -> f64) -> TimingResult,
    cases: &[(f64, f64, f64, f64)],
) -> Vec<String> {
    let mut missed = Vec::new();
    for &(deviation, cycles, codes, period) in cases {
        let wave = |t: f64, period: f64| (2.0 * PI * t / period).sin();
        let swing = deviation * cycles / (2.0 * PI);
        let turns = |t: f64| t / period + swing * wave(t, cycles * period);
        let t = time(&|t| (codes * (2.0 * PI * turns(t)).sin()).round());
        let steps = |widths: Option<Sums>| Some(widths?.mean()? as f64 / SUB as f64);
        let got = [shown(&t), steps(t.high_widths()), steps(t.low_widths())];
        let want = [period, period / 2.0, period / 2.0];
        let right = |(got, want): (&Option<f64>, f64)| {
            got.is_some_and(|x| (x - want).abs() <= 0.02 * period)
        };
        if !got.iter().zip(want).all(right) {
            missed.push(format!("{deviation} {cycles} {codes} {period}: {got:.1?}"));
        }
    }
    missed
}

#[test]
fn sine_of_varying_frequency_shows_its_mean_period_and_widths() {
    let cases = [
        (0.5, 9.0, 8.0, 4.3),
        (0.5, 9.0, 20.0, 5.7),
        (0.5, 9.0, 60.0, 5.7),
        (0.8, 30.0, 20.0, 6.7),
        (0.8, 30.0, 60.0, 11.1),
    ];
    let missed = varying_frequency_missed(plain_timing, &cases);
    assert!(missed.is_empty(), "{missed:?}");
}

/// At 2.3 steps per cycle on average the shortest cycles have less than two samples.
#[test]
fn sine_of_varying_frequency_with_too_few_samples_shows_no_wrong_period() {
    for (deviation, cycles) in [(0.6, 20.0), (0.8, 30.0)] {
        let swing = deviation * cycles / (2.0 * PI);
        let turns = |t: f64| t / 2.3 + swing * (2.0 * PI * t / (cycles * 2.3)).sin();
        let t = plain_timing(&|t| (20.0 * (2.0 * PI * turns(t)).sin()).round());
        assert_eq!((shown(&t), t.high_widths().and_then(|w| w.mean())), (None, None));
    }
}

#[test]
fn sine_of_varying_frequency_shows_its_mean_period_and_widths_from_peak_pairs() {
    let cases = [
        (0.3, 9.0, 8.0, 15.0),
        (0.3, 9.0, 20.0, 17.0),
        (0.5, 9.0, 8.0, 15.0),
        (0.5, 9.0, 60.0, 17.0),
        // the longest high part is over 6 times the shortest: short cycles are no noise
        (0.8, 30.0, 4.0, 13.4),
        (0.8, 30.0, 20.0, 16.7),
    ];
    let missed = varying_frequency_missed(|f| peak_record(4000, f).1, &cases);
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn modulated_sine_of_peak_pairs_that_loses_cycles_shows_its_right_width() {
    let missed = modulated_sine_widths_missed(|f| peak_record(4000, f).1);
    assert!(missed.is_empty(), "{missed:?}");
}

/// The bits of a data line are uneven, but its edges swing from 10 % to 90 %: with noise too,
/// it keeps its mean period and its widths.
#[test]
fn noisy_data_line_keeps_its_mean_period() {
    let bit = |i: u32| i.wrapping_mul(0x9e37_79b9) >> 31 == 1;
    let x: Vec<i8> = (0..N).map(|n| if bit(n as u32 / 25) { 10 } else { -10 } + noise(n)).collect();
    let t = measure(&x).1.unwrap();
    assert!(shown(&t).is_some() && t.high_widths().is_some(), "{t:?}");
}

/// The short pulses of a pulse train swing from 10 % to 90 %: they are edges of the signal, not
/// of noise, however long the other pulses are.
#[test]
fn short_pulses_between_long_ones_count_as_edges() {
    // 100 steps high, 20 low, 10 high, 20 low
    let x: Vec<i8> = (0..N)
        .map(|n| if matches!(n % 150, 0..100 | 120..130) { 10 } else { -10 } + noise(n))
        .collect();
    let got = shown(&measure(&x).1.unwrap()).unwrap();
    assert!((got - 75.0).abs() <= 1.0, "{got}");
}

/// The mean high and low width and the mean period (steps) of the generator `f` over n samples,
/// from its own crossings of `mid`; a crossing counts once `f` has passed mid +- hyst (codes),
/// as an edge does.
fn true_times(n: usize, mid: f64, hyst: f64, f: impl Fn(f64) -> f64) -> [f64; 3] {
    const FINE: usize = 64;
    let (mut high, mut cross) = (None, 0.0);
    let mut edges: Vec<(bool, f64)> = Vec::new();
    for i in 1..n * FINE {
        let (t, u) = ((i - 1) as f64 / FINE as f64, i as f64 / FINE as f64);
        let (a, b) = (f(t) - mid, f(u) - mid);
        if (a < 0.0) != (b < 0.0) {
            cross = t + a / (a - b) / FINE as f64;
        }
        if b.abs() >= hyst && high != Some(b > 0.0) {
            if high.is_some() {
                edges.push((b > 0.0, cross));
            }
            high = Some(b > 0.0);
        }
    }
    let width = |up: bool| {
        let w: Vec<f64> =
            edges.windows(2).filter(|w| w[0].0 == up).map(|w| w[1].1 - w[0].1).collect();
        w.iter().sum::<f64>() / w.len() as f64
    };
    let rises: Vec<f64> = edges.iter().filter(|e| e.0).map(|e| e.1).collect();
    [width(true), width(false), (rises[rises.len() - 1] - rises[0]) / (rises.len() - 1) as f64]
}

/// Widths, duty and period of `t` against `true_times`: widths within a step, the period within
/// 1 %.
fn check_times(name: &str, t: &TimingResult, [high, low, period]: [f64; 3]) {
    let steps = |v: Option<i64>| v.unwrap() as f64 / SUB as f64;
    let got = [steps(t.high.mean()), steps(t.low.mean()), steps(t.period())];
    assert!(
        (got[0] - high).abs() <= 1.0 && (got[1] - low).abs() <= 1.0,
        "{name}: widths {got:?}, true {high} {low}"
    );
    assert!((got[2] - period).abs() <= 0.01 * period, "{name}: period {got:?}, true {period}");
    let duty = t.duty_permille().unwrap();
    let want = 1000.0 * high / (high + low);
    assert!((f64::from(duty) - want).abs() <= 10.0, "{name}: duty {duty}, true {want}");
}

/// A burst that rings down: its last cycles pass mid +- hyst and stay inside mid +- fit.
fn ringing(t: f64) -> f64 {
    100.0 * (-PI * t / 4000.0).exp() * (2.0 * PI * t / 100.0).sin()
}

/// The edges of cycles inside the fit band are timed, too, and no width is negative.
#[test]
fn ringing_burst_has_true_widths_duty_and_period() {
    for sign in [1.0, -1.0] {
        let f = |t: f64| sign * ringing(t);
        let x: Vec<i8> = (0..4000).map(|n| f(f64::from(n)).round() as i8).collect();
        let (l, t) = measure(&x);
        let lv = Thresholds::of(&l).unwrap();
        let truth = true_times(4000, f64::from(lv.mid) / 2.0, f64::from(lv.hyst) / 2.0, f);
        check_times(&format!("sign {sign}"), &t.unwrap(), truth);
    }
}

/// The same burst as a PEAK record (each pair = min and max of its two samples).
#[test]
fn ringing_burst_of_peak_pairs_has_true_widths_duty_and_period() {
    let mut x: Vec<i8> = (0..4000).map(|n| ringing(f64::from(n)).round() as i8).collect();
    x.as_chunks_mut::<2>().0.iter_mut().for_each(|p| p.sort_unstable());
    let levels = measure(&x).0;
    let lv = Thresholds::of(&levels).unwrap();
    let mut t = Timing::of(&levels, true).unwrap();
    t.add(&x.iter().map(|&c| c as u8).collect::<Vec<u8>>());
    let truth = true_times(4000, f64::from(lv.mid) / 2.0, f64::from(lv.hyst) / 2.0, ringing);
    check_times("pairs", &t.finish(), truth);
}

/// A pulse followed by a smaller bump that ends between mid + hyst (+10) and mid + fit (+25).
#[test]
fn pulse_with_a_small_bump_has_true_widths_duty_and_period() {
    for (peak, sign) in [12.0, 20.0, 24.0].into_iter().flat_map(|p| [(p, 1.0), (p, -1.0)]) {
        let f = |t: f64| {
            let x = t % 1000.0;
            let (pulse, bump) = (300.0 - 4.0 * (x - 250.0).abs(), peak - 2.0 * (x - 750.0).abs());
            sign * pulse.max(bump).clamp(-100.0, 100.0)
        };
        let x: Vec<i8> = (0..8000).map(|n| f(f64::from(n)).round() as i8).collect();
        let t = measure(&x).1.unwrap();
        check_times(&format!("bump {peak} x {sign}"), &t, true_times(8000, 0.0, 10.0, f));
    }
}

/// Sums that no record gives: no duty instead of a wrapped number.
#[test]
fn duty_of_impossible_sums_is_none() {
    let sums = |mean: i64| Sums { sum: mean, count: 1 };
    for (h, l) in [(-121, 200), (200, -121), (0, 0), (i64::MAX, 1), (1, i64::MIN)] {
        let t = TimingResult { high: sums(h), low: sums(l), ..TimingResult::default() };
        assert_eq!(t.duty_permille(), None, "{h} {l}");
    }
}

/// Deep depth: a 32768-sample record (depth K32, the whole record streamed, two reads) gives
/// the same period and Vpp as 8000 samples of the same signal (depth K8) within the tolerances
/// above (period 1 step, levels 1 code).
#[test]
fn k32_record_measures_as_k8() {
    const { assert!(32768 <= LevelHistogram::MAX_N) };
    for (period, sq) in [(250.0, true), (1234.5, false), (2500.0, true)] {
        let gen = |n: usize| -> i8 {
            if sq {
                (if ((n as f64 + 7.0) / period).fract() < 0.5 { 50 } else { -30 }) + noise(n)
            } else {
                (10.0 + 70.0 * (2.0 * PI * n as f64 / period).sin()).round() as i8
            }
        };
        let k8: Vec<i8> = (0..8000).map(gen).collect();
        let k32: Vec<i8> = (0..32768).map(gen).collect();
        let ((l8, t8), (l32, t32)) = (measure(&k8), measure(&k32));
        assert!(
            (i32::from(l8.pkpk()) - i32::from(l32.pkpk())).abs() <= 1,
            "{period}: Vpp {} vs {}",
            l8.pkpk(),
            l32.pkpk()
        );
        let (t8, t32) = (t8.unwrap(), t32.unwrap());
        check_period(&t8, period);
        check_period(&t32, period);
    }
}

#[test]
fn square_levels_period_duty() {
    for &(period, duty, noisy) in
        &[(100.0, 0.5, false), (250.5, 0.3, true), (37.3, 0.5, true), (1000.0, 0.1, false)]
    {
        let x = square(period, duty, -40, 60, 13.0, noisy);
        let (l, t) = measure(&x);
        assert!(
            (i16::from(l.top) - 60).abs() <= 1 && (i16::from(l.base) + 40).abs() <= 1,
            "{period} {l:?}"
        );
        let t = t.unwrap();
        check_period(&t, period);
        let d = f64::from(t.duty_permille().unwrap()) / 1000.0;
        assert!((d - duty).abs() <= 0.01, "duty {d} vs {duty} at {period}");
    }
}

/// Below 2.3 steps per period the count of edges is too low (misses_cycles): no period, no
/// widths. From there on the period is read, within 1 %.
#[test]
fn near_two_steps_per_period_misses_cycles() {
    let t = measure(&sine(2.08, 90.0, 0.0)).1.unwrap();
    assert!(t.periods().is_none() && t.high_widths().is_none() && t.low_widths().is_none());
    let t = measure(&sine(2.6, 90.0, 0.0)).1.unwrap();
    let (span, periods) = t.periods().expect("2.6 steps per period is read");
    let p = span as f64 / periods as f64 / SUB as f64;
    assert!((p - 2.6).abs() <= 0.026, "period {p}");
}

/// Whoever divides by the span or the number of periods never divides by 0, also for edges that
/// all lie at one time.
#[test]
fn periods_are_no_shorter_than_two_steps() {
    for (rising, last_rise) in [(0, 0), (1, 0), (2, 0), (3, -5), (3, 4 * SUB), (3, 5 * SUB)] {
        let t = TimingResult { rising, last_rise, ..TimingResult::default() };
        let want = (last_rise == 5 * SUB).then_some((5 * SUB as u64, 2));
        assert_eq!(t.periods(), want, "{rising} edges to {last_rise}");
    }
}

/// PEAK pairs of pulses narrower than one pair (base, top) never rise above their mid: the pair
/// does not tell where in its two samples the pulse lies. No value ('-') and no wrong one: the
/// record counts as missed cycles.
#[test]
fn pulses_narrower_than_a_pair_show_no_period() {
    let x: Vec<i8> = (0..4000usize)
        .flat_map(|k| if k % 250 == 125 { [-40i8, 60] } else { [-40, -40] })
        .collect();
    let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
    let mut l = LevelHistogram::default();
    pops.chunks(2048).for_each(|c| l.add(c));
    let mut t = Timing::with_pairs(Thresholds::of(&l.finish().unwrap()).unwrap(), true);
    pops.chunks(333).for_each(|c| t.add(&kept_codes(c)));
    let t = t.finish();
    assert!(t.missed().is_some(), "{:?}", t.no_period);
    assert!(t.periods().is_none() && t.high_widths().is_none() && t.period().is_none());
}

#[test]
fn sine_levels_mean_rms_freq() {
    let (period, amp, off) = (400.0, 80.0, 10.0);
    let (l, t) = measure(&sine(period, amp, off));
    assert!(
        (f64::from(l.max) - (off + amp)).abs() <= 1.0
            && (f64::from(l.min) - (off - amp)).abs() <= 1.0
    );
    // 20 whole periods: mean = off, rms vs off = amp / sqrt 2 (gnd = off)
    assert!((l.mean_milli(0) - 10_000).abs() <= 100, "{}", l.mean_milli(0));
    let rms = f64::from(l.rms_milli(10, 0)) / 1000.0;
    assert!((rms - amp / 2f64.sqrt()).abs() <= 1.0, "rms {rms}");
    let t = t.unwrap();
    check_period(&t, period);
    // 10-90 % rise of a sine: (asin 0.8 - asin -0.8) / 2 pi x period
    let rise = t.rise.mean().unwrap() as f64 / SUB as f64;
    let want = (0.8f64.asin() * 2.0) / (2.0 * PI) * period;
    assert!((rise - want).abs() <= 1.0, "rise {rise} vs {want}");
    // 1 MSa/s -> 2.5 kHz (measure::Update::freq_milli_hz)
    let freq = 1_000_000_000u64 * SUB as u64 / t.period().unwrap() as u64;
    assert!((freq as i64 - 2_500_000).abs() <= 2_500_000 / 400, "freq {freq}");
}

#[test]
fn ramp_and_trapezoid_edges() {
    // trapezoid: 20-step linear edges, plateaus 80: rise/fall 10-90 % = 16 steps
    let x: Vec<i8> = (0..N)
        .map(|n| {
            let p = n % 200;
            let v = match p {
                0..=19 => -50 + p as i32 * 5,
                20..=99 => 50,
                100..=119 => 50 - (p as i32 - 100) * 5,
                _ => -50,
            };
            v as i8
        })
        .collect();
    let (l, t) = measure(&x);
    assert_eq!((l.top, l.base), (50, -50));
    let t = t.unwrap();
    check_period(&t, 200.0);
    for s in [t.rise, t.fall] {
        let v = s.mean().unwrap() as f64 / SUB as f64;
        assert!((v - 16.0).abs() <= 1.0, "edge {v}");
    }
    // ramp (sawtooth): top/base = max/min (no plateau)
    let saw: Vec<i8> = (0..N).map(|n| ((n % 160) as i32 - 80) as i8).collect();
    let (l, _) = measure(&saw);
    assert_eq!((l.top, l.base), (79, -80));
}

/// GND / DC with +-1 code noise: levels within 1 code, no edges (hysteresis >= 2 codes).
#[test]
fn gnd_no_edges() {
    let x: Vec<i8> = (0..N).map(|n| 5 + noise(n)).collect();
    let (l, t) = measure(&x);
    assert!(l.min >= 4 && l.max <= 6);
    assert!((l.mean_milli(5)).abs() <= 100);
    if let Some(t) = t {
        assert_eq!(t.rising, 0, "{t:?}");
    }
}

/// Chunking does not change any result (stream state carried across `add` calls).
#[test]
fn chunk_invariant() {
    let x = square(77.7, 0.4, -30, 30, 5.0, true);
    let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
    let (l, t) = measure(&x);
    let lv = Thresholds::of(&l).unwrap();
    let mut one = Timing::new(lv);
    one.add(&kept_codes(&pops));
    assert_eq!(one.finish(), t.unwrap());
    let mut odd = Timing::new(lv);
    for c in pops.chunks(7) {
        odd.add(&kept_codes(c));
    }
    assert_eq!(odd.finish(), t.unwrap());
}

/// The zone fast path of `add` leaves the whole Timing state equal to `sample` per value, for
/// sine / square / ramp / triangle / noise / flat records, both levels sources, any chunking.
/// Acc::push_run == m Acc::push calls (every field), random k / m (0 .. 9000) / codes (absolute
/// k).
#[test]
fn acc_push_run_equals_push() {
    let mut seed = 0x1234_5678u32;
    let mut rnd = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % n
    };
    for case in 0..400 {
        let mut f = Acc::default();
        for _ in 0..rnd(50) {
            f.push(rnd(4000) as i32, rnd(256) as i16 * 2 - 256);
        }
        let (mut a, mut b) = (f, f);
        let k = rnd(9000) as i32;
        let m = (if case % 4 == 0 { rnd(3) } else { rnd(9000) }) as i32;
        let (mut sv, mut sjv) = (0i32, 0i64);
        for j in 0..m {
            let v = rnd(256) as i16 * 2 - 256;
            a.push(k + j, v);
            sv += i32::from(v);
            sjv += i64::from(j) * i64::from(v);
        }
        b.push_run(k, m, sv, sjv);
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "case {case} m {m}");
    }
}

/// Episode::fit over the shared Acc == per-edge relative sums (reset clears, push x = k - k0),
/// random interleaved pushes / resets of two episodes, every field after every step, k up to
/// MEASURE_MAX_POPS; the last 6 cases step by 1 up to `LevelHistogram::MAX_N` (the longest
/// record one Timing streams: sx near 2^31, a fit starting near 2^16).
#[test]
fn episode_fit_equals_relative_sums() {
    let mut seed = 0x9e37_79b9u32;
    let mut rnd = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % n
    };
    fn rel_push(f: &mut Fit, k: i64, v: i16) {
        let x = k - f.k0;
        f.n += 1;
        f.sx += x;
        f.sy += i64::from(v);
        f.sxx += x * x;
        f.sxy += x * i64::from(v);
    }
    for case in 0..206 {
        let (mut acc, mut eps) = (Acc::default(), [Episode::default(); 2]);
        let mut refs = [Fit::default(); 2];
        let mut k = rnd(100) as i32;
        let (long, end) = (case >= 200, i32::from(crate::take::MEASURE_MAX_POPS));
        let end = if long { LevelHistogram::MAX_N as i32 } else { end };
        while k < end {
            match rnd(8) {
                0 | 1 => {
                    let e = rnd(2) as usize;
                    eps[e].reset(k, &acc);
                    refs[e] = Fit { k0: i64::from(k), ..Fit::default() };
                }
                _ => {
                    let v = rnd(256) as i16 * 2 - 256;
                    acc.push(k, v);
                    refs.iter_mut().for_each(|f| rel_push(f, i64::from(k), v));
                }
            }
            for e in 0..2 {
                assert_eq!(
                    format!("{:?}", eps[e].fit(&acc)),
                    format!("{:?}", refs[e]),
                    "case {case} k {k}"
                );
            }
            k += 1 + if long { 0 } else { rnd(if case % 2 == 0 { 3 } else { 200 }) as i32 };
        }
    }
}

/// `Timing::cross` is exact under negation of a, b and level (the falling edge = the rising
/// edge of the negated codes and levels, Thresholds::toward): (level - a) SUB / (b - a)
/// truncates toward zero, so (-x) / (-y) == x / y. Edge cases: non-divisible quotients of both
/// signs (rounding toward zero), level == a, level == b, the extreme code range (codes x 2 of
/// i8, +-256); a == b never reaches the division (`sample` divides only after a < b in the
/// direction's frame, which a == b fails in both frames). Fit::rel_small (i64) = Fit::rel_wide
/// (i128) for every fit `small` admits: its corners (no i64 overflow: the test profile panics
/// on one) and random sums inside; a fit beyond the bounds is not `small`.
#[test]
fn fit_cross_small_equals_wide() {
    let mut lcg = 0x2545_f491_4f6c_dd1du64;
    let mut next = |bits: u32| {
        lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (lcg >> 33) as i64 & ((1i64 << bits) - 1)
    };
    let seen = core::cell::Cell::new(0u32);
    let check = |f: Fit, level: i16| {
        assert!(f.small(level), "{f:?} {level}");
        for rising in [true, false] {
            let (s, w) = (f.rel_small(level, rising), f.rel_wide(level, rising));
            assert_eq!(s, w, "{f:?} {level} {rising}");
            seen.set(seen.get() + u32::from(s.is_some()));
        }
    };
    let (n, sx, sxx, sy, sxy) =
        (511, (1 << 17) - 1, (1 << 26) - 1, (1i64 << 18) - 1, (1i64 << 25) - 1);
    for (gy, gxy, level) in [
        (1, 1, 256),
        (1, -1, 256),
        (-1, 1, 256),
        (-1, -1, 256),
        (1, 1, -256),
        (1, -1, -256),
        (-1, 1, -256),
        (-1, -1, -256),
    ] {
        check(Fit { k0: 7, n, sx, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
        check(Fit { k0: 7, n, sx: 0, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
        check(Fit { k0: 7, n: 4, sx, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
    }
    for _ in 0..20000 {
        let f = Fit {
            k0: next(20),
            n: 4 + next(9) % 508,
            sx: next(17),
            sy: next(19) - (1 << 18) + 1,
            sxx: next(26),
            sxy: next(26) - (1 << 25) + 1,
        };
        check(f, (next(9) - 256) as i16);
    }
    assert!(seen.get() > 10000, "{}", seen.get());
    // real episodes: a ramp of slope 2 codes x 2 per step through level 3, n samples from x = 1
    for n in [4i64, 10, 100, 511] {
        let mut f = Fit { k0: 100, ..Fit::default() };
        for x in 1..=n {
            let y = 2 * x - n;
            f.n += 1;
            f.sx += x;
            f.sy += y;
            f.sxx += x * x;
            f.sxy += x * y;
        }
        check(f, 3);
        assert_eq!(f.cross(3, true, 100 + n + 1), Some(100 * SUB + (n + 3) * SUB / 2));
    }
    let base = Fit { k0: 0, n: 100, sx: 5000, sy: 100, sxx: 300000, sxy: 9000 };
    assert!(base.small(0) && !base.small(257) && !base.small(-257));
    for f in [
        Fit { n: 512, ..base },
        Fit { sx: 1 << 17, ..base },
        Fit { sxx: 1 << 26, ..base },
        Fit { sy: 1 << 18, ..base },
        Fit { sy: -(1 << 18), ..base },
        Fit { sxy: 1 << 25, ..base },
        Fit { sxy: -(1 << 25), ..base },
        Fit { sx: -1, ..base },
        Fit { sxx: -1, ..base },
    ] {
        assert!(!f.small(0), "{f:?}");
    }
}

/// `zone_bounds` over the sorted thresholds = the definition over the unsorted ones, for every
/// code x 2 and beyond, over level sets from flat-ish (hyst / fit at their floor, thresholds
/// out of order or equal) to full scale.
#[test]
fn zone_bounds_equals_reference() {
    fn reference(th: &[i16; 7], a: i16) -> (i16, i16) {
        if th.contains(&a) {
            return (a, a);
        }
        let (mut lo, mut hi) = (i16::MIN, i16::MAX);
        for &t in th {
            if t < a {
                lo = lo.max(t + 1);
            } else {
                hi = hi.min(t - 1);
            }
        }
        (lo, hi)
    }
    let mut sets = 0;
    for base in (-128i16..127).step_by(5) {
        for top in (base + 1..=127).step_by(3).chain([base + 1, base + 2, base + 3, 127]) {
            let l = SignalLevels {
                n: 100,
                min: base as i8,
                max: top as i8,
                top: top as i8,
                base: base as i8,
                rest: None,
                sum: 0,
                sq: 0,
                tone: None,
                rail: crate::meas_stream::Rail::HIGHEST,
            };
            let lv = Thresholds::of(&l).unwrap();
            let unsorted = [
                lv.lo10,
                lv.mid - lv.fit,
                lv.mid - lv.hyst,
                lv.mid,
                lv.mid + lv.hyst,
                lv.mid + lv.fit,
                lv.hi90,
            ];
            let th = zone_thresholds(&lv);
            assert!(th.windows(2).all(|w| w[0] <= w[1]), "{th:?}");
            let mut both = (unsorted, th);
            both.0.sort();
            assert_eq!(both.0, both.1);
            assert_eq!(Timing::new(lv).th, th);
            for a in -300i16..=300 {
                assert_eq!(zone_bounds(&th, a), reference(&unsorted, a), "{lv:?} a {a}");
            }
            sets += 1;
        }
    }
    assert!(sets > 1000);
}

/// PEAK `add` in any chunking (1 pop, odd, a stage, across stages, empty calls with a pair
/// open) = the (m, m) stream of the whole record through the plain `add`.
#[test]
fn pairs_chunk_invariant() {
    let x = sine(37.3, 90.0, 5.0);
    let pops: Vec<u8> = x[..3001].iter().map(|&c| c as u8).collect();
    let mids: Vec<u8> = pops
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|p| [((i16::from(p[0] as i8) + i16::from(p[1] as i8)) >> 1) as i8 as u8; 2])
        .collect();
    let lv = Thresholds { lo10: -144, mid: 10, hi90: 164, amp: 385, hyst: 18, fit: 45 };
    let mut plain = Timing::new(lv);
    plain.add(&mids);
    let want = plain.finish();
    assert!(want.rising > 50 && want.rise.count > 50);
    for size in [1usize, 2, 3, 5, 7, 63, 64, 65, 66, 127, 128, 129, 333, 3001] {
        let mut t = Timing::with_pairs(lv, true);
        for c in pops.chunks(size) {
            t.add(&c[..0]);
            t.add(c);
        }
        assert_eq!(t.finish(), want, "chunks of {size}");
        assert_eq!(t.pair_min, Some(i16::from(pops[3000] as i8)), "the odd last pop stays open");
    }
}

/// `Acc::push_run` at the edge of its i32 form (m = 1023 / 1024) and at the ends of the range
/// (k + m <= 2^16, the samples of a read: `Acc` keeps n, sx in u32) = the closed form in i64
/// (the i32 product (m - 1) m (2 m - 1) stays below 2^31: the test profile panics on an
/// overflow).
#[test]
fn push_run_narrow_equals_wide() {
    for m in [0i64, 1, 2, 3, 100, 1022, 1023, 1024, 1025, 4096, 1 << 16] {
        for k in [0i64, 1, 777, (1 << 16) - 1] {
            if k + m > 1 << 16 {
                continue;
            }
            let (sv, sjv) = (-3 * m, 5 * m * m);
            let mut a = Acc { n: 9, sx: 100, sy: -50, sxx: 4000, sxy: -700 };
            a.push_run(k as i32, m as i32, sv as i32, sjv);
            let (s1, s2) = (m * (m - 1) / 2, (m - 1) * m * (2 * m - 1) / 6);
            let want = Acc {
                n: (9 + m) as u32,
                sx: (100 + m * k + s1) as u32,
                sy: (-50 + sv) as i32,
                sxx: (4000 + m * k * k + 2 * k * s1 + s2) as u64,
                sxy: -700 + k * sv + sjv,
            };
            assert_eq!(format!("{a:?}"), format!("{want:?}"), "m {m} k {k}");
        }
    }
}

#[test]
fn cross_is_negation_symmetric() {
    let mut t =
        Timing::new(Thresholds { lo10: -80, mid: 0, hi90: 80, amp: 200, hyst: 10, fit: 12 });
    let mut vals: Vec<i16> = (-40..=40).collect();
    vals.extend([-256, -255, -254, -129, -128, 127, 128, 253, 254, 255, 256]);
    let mut n = 0u32;
    for k in [1i32, 2, 1000, 1 << 20] {
        t.k = k;
        for &a in &vals {
            for &b in &vals {
                if a == b {
                    assert!(a >= b && toward(false, a) >= toward(false, b));
                    continue;
                }
                let (lo, hi) = (a.min(b), a.max(b));
                for level in
                    [lo, hi, lo + (hi - lo) / 3, lo + (hi - lo) / 2, lo + 1, hi - 1, (a + b) / 2]
                {
                    assert_eq!(
                        t.cross(a, b, level),
                        t.cross(-a, -b, -level),
                        "k={k} a={a} b={b} level={level}"
                    );
                    n += 1;
                }
            }
        }
    }
    // the truncation side is actually exercised: a quotient with a remainder of each sign
    t.k = 1;
    assert_eq!(t.cross(0, 3, 1), 85);
    assert_eq!(t.cross(0, -3, -1), 85);
    assert_eq!(t.cross(3, 0, 1), 170);
    assert_eq!(t.cross(0, -3, 1), -85);
    assert_eq!(t.cross(0, 3, -1), -85);
    assert!(n > 100_000, "{n}");
}

#[test]
#[expect(
    clippy::approx_constant,
    reason = "the literal is the documented value of this table / tolerance, not the mathematical constant; the constant of std is not stable or would change the compared value"
)]
fn zone_skip_equals_sample() {
    let mut rng = Lcg(12345);
    let mut recs: Vec<Vec<i8>> = Vec::new();
    // pending-path records, first so a damage names them: slow edges that dip back into the
    // band after rising past level d, and a record that ends on a slow ramp at d (edge still
    // pending at the end)
    let seg = |r: &mut Vec<i8>, to: i32, n: usize| {
        let from = i32::from(*r.last().unwrap_or(&-100));
        r.extend((1..=n).map(|j| (from + (to - from) * j as i32 / n as i32) as i8));
    };
    for d in [2, 5, 10, 15, 20, 30, 45, 70] {
        let mut r = vec![-100i8; 400];
        seg(&mut r, d, 200);
        seg(&mut r, d / 3, 50);
        seg(&mut r, 100, 200);
        r.extend([100i8; 400]);
        seg(&mut r, -d, 200);
        seg(&mut r, -d / 3, 50);
        seg(&mut r, -100, 200);
        r.extend([-100i8; 400]);
        seg(&mut r, d, 300);
        recs.push(r);
    }
    // a jump past mid +- fit confirms and meets the close in one sample; the record ends flat
    // after it, so a stale pending edge would stay in the compared state
    for d in [-20, -10, -5, -2, 0, 3] {
        for up in [true, false] {
            let sg = if up { 1 } else { -1 };
            let mut r = vec![-100i8 * sg as i8; 400];
            seg(&mut r, -40 * sg, 50);
            seg(&mut r, d * sg, 300);
            r.extend([100i8 * sg as i8; 300]);
            recs.push(r);
        }
    }
    for i in 0..40 {
        let p = 7.0 + f64::from(i) * 13.3;
        let noise = f64::from(i % 4) * 0.7;
        recs.push(
            (0..4096)
                .map(|k| {
                    ((f64::from(k) * 6.283 / p).sin() * (20.0 + 3.0 * f64::from(i))
                        + noise * rng.g())
                    .round()
                    .clamp(-128.0, 127.0) as i8
                })
                .collect(),
        );
        recs.push(square(
            p,
            0.1 + f64::from(i % 8) * 0.1,
            -40 + i as i8,
            50,
            f64::from(i),
            i % 2 == 0,
        ));
        recs.push(
            (0..4096)
                .map(|k| {
                    (((f64::from(k) / p).fract() * 2.0 - 1.0).abs() * 120.0 - 60.0
                        + noise * rng.g())
                    .round()
                    .clamp(-128.0, 127.0) as i8
                })
                .collect(),
        );
        recs.push(
            (0..4096)
                .map(|_| (rng.g() * (1.0 + f64::from(i))).round().clamp(-128.0, 127.0) as i8)
                .collect(),
        );
    }
    recs.push(vec![5; 3000]); // DC: Thresholds::of -> None, skipped (no Timing)
    recs.push((0..3000).map(|k| if k % 500 < 250 { -100 } else { 100 }).collect());
    let mut checked = 0;
    for (n, x) in recs.iter().enumerate() {
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        let (l, _) = measure(x);
        let Some(lv) = Thresholds::of(&l) else { continue };
        let mut slow = Timing::new(lv);
        for &p in &pops {
            slow.sample(lv, i16::from(code(p)) * 2);
        }
        let mut fast = Timing::new(lv);
        for c in pops.chunks(1 + (n * 37) % 600) {
            fast.add(&kept_codes(c));
        }
        assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "record {n}");
        assert_eq!(fast.finish(), slow.finish(), "record {n}");
        // the u8 kept-code path (take-run Replay) equals the u16 pop path, other chunking
        let mut kept = Timing::new(lv);
        let codes: Vec<u8> = x.iter().map(|&c| c as u8).collect();
        for c in codes.chunks(1 + (n * 53) % 1000) {
            kept.add(c);
        }
        assert_eq!(format!("{kept:?}"), format!("{slow:?}"), "record {n} u8");
        checked += 1;
    }
    assert!(checked >= 180, "{checked}");
}

/// `finish` sums from the histogram equal the running per-pop sums (reference here) and hist /
/// n are unchanged: random 16-bit pops (high byte garbage), chunks 0/1/odd/large, records up to
/// MAX_N incl. MAX_N x code -128 and +127 (largest sums), lo..hi range edges.
#[test]
fn levels_hist_sums_match_reference() {
    let mut s = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 33) as u32
    };
    let max = LevelHistogram::MAX_N as usize;
    let mut records: Vec<Vec<u16>> = vec![vec![0x5580; max], vec![0x017f; max], vec![0x0000; 1]];
    records.push((0..max).map(|_| next() as u16).collect());
    // codes -4..4 around 0, wrap at 0xff/0x00
    records.push((0..8191).map(|_| (next() % 9) as u16 + 0x00fc).collect());
    for pops in &records {
        let mut l = LevelHistogram::default();
        let (mut n, mut sum, mut sq, mut hist) = (0u32, 0i64, 0u64, [0u16; 256]);
        let mut i = 0;
        for len in [1usize, 40_001, 2, 3, 7, 0, 65_536].iter().copied().cycle() {
            if i >= pops.len() {
                break;
            }
            let c = &pops[i..(i + len).min(pops.len())];
            l.add(c);
            for &p in c {
                let v = i64::from(code(p));
                let k = (v as u8 ^ 0x80) as usize;
                hist[k] += 1;
                n += 1;
                sum += v;
                sq += (v * v) as u64;
            }
            i += len.max(1);
        }
        assert_eq!((l.hist, l.n), (hist, n));
        let r = l.finish().unwrap();
        assert_eq!((r.n, r.sum, r.sq), (n, sum, sq));
    }
}

/// Gaussian-like noise (sum of 4 uniforms), sigma ~1, deterministic.
struct Lcg(u64);
impl Lcg {
    fn g(&mut self) -> f64 {
        let mut s = 0.0;
        for _ in 0..4 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s += (self.0 >> 33) as f64 / (1u64 << 31) as f64 - 0.5;
        }
        s * 1.732
    }
}

/// 1250-step sine / ramp of +-62 codes (the unit's 1 kHz at 4K, 0.1-0.3 code/step) + sigma 0.5
/// noise (unit GND sigma 0.48/0.55), 40 phases: period within 1 step (last mid crossing within
/// 2.4-8 steps, amp/20 fit band 1.08).
#[test]
fn slow_slope_period_with_noise() {
    for kind in 0..2 {
        let mut r = Lcg(7);
        let mut worst: f64 = 0.0;
        for ph in 0..40 {
            let x: Vec<i8> = (0..4000)
                .map(|n| {
                    let f = ((f64::from(n) + f64::from(ph) * 31.0) / 1250.0).fract();
                    let v = if kind == 0 { 62.0 * (2.0 * PI * f).sin() } else { -62.0 + 124.0 * f };
                    (v + 0.5 * r.g()).round() as i8
                })
                .collect();
            let p = measure(&x).1.unwrap().period().unwrap() as f64 / SUB as f64;
            worst = worst.max((p - 1250.0).abs());
        }
        assert!(worst < 0.75, "kind {kind}: worst period error {worst:.2} steps");
    }
}

/// 40 records each of a sine and a triangle of 50 mVpp at 20 mV/div with noise, `period` steps
/// long, that rise in the middle: their name and timing.
fn noisy_slow_records(period: f64) -> Vec<(String, TimingResult)> {
    let sine = |x: f64| (2.0 * PI * x).sin();
    let triangle = |x: f64| sine(x).asin() / (PI / 2.0);
    let waves: [(&str, &dyn Fn(f64) -> f64); 2] = [("sine", &sine), ("triangle", &triangle)];
    let mut records = Vec::new();
    for (name, wave) in waves {
        let mut r = Lcg(7);
        records.extend((0..40).map(|record| {
            let x: Vec<i8> = (0..N)
                .map(|k| (31.0 * wave((k as f64 - 4000.0) / period) + 1.58 * r.g()).round() as i8)
                .collect();
            (format!("{name} {record}"), measure(&x).1.unwrap())
        }));
    }
    records
}

/// 0.8 periods in the record: its only rise is so slow that noise makes several of it, a few steps
/// apart. The user must not read a period or a duty of these steps.
#[test]
fn record_shorter_than_a_period_shows_no_period_of_noise() {
    let records = noisy_slow_records(10_000.0);
    for (name, t) in &records {
        let shown = (t.periods(), t.high_widths(), t.low_widths());
        assert!(t.rising < 2 || shown == (None, None, None), "{name}: {t:?}");
        assert_eq!(t.duty_permille(), None, "{name}: {t:?}");
    }
    assert!(records.iter().any(|(_, t)| t.rising >= 2), "no record with a second rise");
}

/// A burst of 40 periods in the middle of the record, from a rest level above its crests: no part
/// swings from 10 % to 90 % of the record's amplitude. The user reads the period of the burst.
#[test]
fn burst_below_its_rest_level_shows_its_period() {
    let mut r = Lcg(7);
    let burst = |k: usize| 60.0 * (2.0 * PI * k as f64 / 97.0).sin();
    let x: Vec<i8> = (0..N)
        .map(|k| {
            let level = if (20 * 97..60 * 97).contains(&k) { burst(k) } else { 85.0 };
            (level + 0.5 * r.g()).round() as i8
        })
        .collect();
    let (_, t) = measure(&x);
    let t = t.unwrap();
    let (span, periods) = t.periods().expect("a period");
    assert!((span as f64 / periods as f64 / SUB as f64 - 97.0).abs() < 1.0, "{t:?}");
}

/// A sine or triangle of 50 mVpp at 20 mV/div with 1.6 periods in the record: it rises once, in the
/// middle, and noise makes more rises on the falls half a period before and after. The user must
/// not read the double frequency. The duty needs no period.
#[test]
fn noisy_slow_signal_with_one_rise_shows_no_period() {
    let records = noisy_slow_records(5000.0);
    for (name, t) in &records {
        assert_eq!(t.periods(), None, "{name}: {t:?}");
        assert!(t.duty_permille().is_some_and(|d| d.abs_diff(500) <= 25), "{name}: {t:?}");
    }
    for wave in ["sine", "triangle"] {
        let half = |t: &TimingResult| t.period().is_some_and(|p| (2300..2700).contains(&(p / SUB)));
        let seen = records.iter().any(|(name, t)| name.starts_with(wave) && half(t));
        assert!(seen, "{wave}: no record with a rise on a fall");
    }
}

/// Coherent sampling (10 / 12.5 samples per period) spreads a sine / ramp over ~all codes
/// evenly: no plateau, so top / base sit at the signal extremes: from the noise-free extreme -
/// 1 code out to the record max / min (noise may lift the extreme), never an interior code
/// (device records: SIN 100k base 0, RAMP 100k top 47/17 = arbitrary mode).
#[test]
fn coherent_sampling_levels_are_extremes() {
    for kind in 0..2 {
        for per in [12.5, 12.499, 12.5003, 10.0] {
            for sigma in [0.0, 0.5] {
                let mut r = Lcg(3);
                let clean: Vec<f64> = (0..4000)
                    .map(|n| {
                        let f = (f64::from(n) / per).fract();
                        if kind == 0 { 62.0 * (2.0 * PI * f).sin() } else { -62.0 + 124.0 * f }
                    })
                    .collect();
                let x: Vec<i8> = clean.iter().map(|v| (v + sigma * r.g()).round() as i8).collect();
                // reference = the noise-free record quantised to codes
                let (t, b) = clean
                    .iter()
                    .fold((f64::MIN, f64::MAX), |(t, b), &v| (t.max(v.round()), b.min(v.round())));
                let l = measure(&x).0;
                let (top, base) = (f64::from(l.top), f64::from(l.base));
                assert!(
                    top >= t - 1.0 && l.top <= l.max && base <= b + 1.0 && l.base >= l.min,
                    "kind {kind} per {per} sigma {sigma}: top {} base {} vs {t:.1} {b:.1}",
                    l.top,
                    l.base
                );
            }
        }
    }
}

/// The device's 10 kHz square at 20 us/div (2500 steps per period, 1.6 periods, ~2.4-step
/// edges, max 65 / min -65 vs plateau +-62): overshoot 3 codes decaying with tau 100 steps +
/// sigma 0.5 noise. top / base = the plateau within 1 code, not the overshoot extreme.
#[test]
fn square_with_overshoot_levels() {
    let mut r = Lcg(11);
    for phase in [0.0, 400.0, 1300.0] {
        let x: Vec<i8> = (0..4000)
            .map(|n| {
                let t = (f64::from(n) + phase) % 2500.0;
                let (lvl, since) = if t < 1250.0 { (62.0, t) } else { (-62.0, t - 1250.0) };
                let v = if since < 2.0 {
                    -lvl + lvl * since
                } else {
                    lvl * (1.0 + 0.048 * (-(since - 2.0) / 100.0).exp())
                };
                (v + 0.5 * r.g()).round() as i8
            })
            .collect();
        let l = measure(&x).0;
        assert!(l.max >= 64 && l.min <= -64, "overshoot present: {} {}", l.max, l.min);
        assert!(
            (l.top - 62).abs() <= 1 && (l.base + 62).abs() <= 1,
            "phase {phase}: top {} base {}",
            l.top,
            l.base
        );
    }
}

/// No plateau in a slope segment or a small signal (device record SIN_1000_2us: record = a
/// 13-code slope, own top/base 0/-1; SMALL_1000_200us: 6-code sine, top 0 of max 2): top/base =
/// max/min.
#[test]
fn slope_segment_and_small_sine_levels_are_extremes() {
    let mut r = Lcg(5);
    let slope: Vec<i8> = (0..4000)
        .map(|n| (-6.5 + 12.6 * f64::from(n) / 4000.0 + 0.5 * r.g()).round() as i8)
        .collect();
    let small: Vec<i8> = (0..4000)
        .map(|n| {
            (-0.5 + 3.0 * (f64::from(n) * core::f64::consts::TAU / 500.0).sin() + 0.5 * r.g())
                .round() as i8
        })
        .collect();
    for (name, x) in [("slope", slope), ("small", small)] {
        let l = measure(&x).0;
        assert!(
            l.top == l.max && l.base == l.min,
            "{name}: top {} base {} max {} min {}",
            l.top,
            l.base,
            l.max,
            l.min
        );
    }
}

/// A DC level with noise skewed inside its code range (device record GND CH1: -3..0, mean
/// -1.04, sigma 0.5): top = base = the level, not the range extremes; a 4-code-step square is
/// no single level.
#[test]
fn dc_noise_is_one_level() {
    let mut r = Lcg(9);
    let gnd: Vec<i8> = (0..4000).map(|_| (-1.04 + 0.5 * r.g()).round() as i8).collect();
    let l = measure(&gnd).0;
    assert!(l.min <= -3 || l.max >= 1, "noise reaches 2 codes off: {} {}", l.min, l.max);
    assert!(l.top == -1 && l.base == -1, "gnd: top {} base {}", l.top, l.base);
    // the longest measured record at the largest sigma the share rule accepts
    for _ in 0..20 {
        let long: Vec<u16> = (0..LevelHistogram::MAX_N)
            .map(|_| (0.65 * (r.g() + r.g() + r.g()) / 3f64.sqrt()).round() as i16 as u16)
            .collect();
        let mut l = LevelHistogram::default();
        l.add(&long);
        let l = l.finish().unwrap();
        assert!(
            l.top == 0 && l.base == 0,
            "long: top {} base {} of {}..{}",
            l.top,
            l.base,
            l.min,
            l.max
        );
    }
    let sq = square(100.0, 0.5, -2, 2, 0.0, false);
    let l = measure(&sq).0;
    assert!(l.top == 2 && l.base == -2, "square: top {} base {}", l.top, l.base);
}

/// A record of the scope (1 kHz, 80 mVpp at 500 mV/div, 50 samples per cycle, codes from 41):
/// six samples of noise lie a code outside the sine. With such a code as the top the sine
/// misses a threshold in most cycles, and AUTO and the Freq reading show several cycles as one.
#[test]
fn a_rare_noise_code_is_no_level_of_a_low_sine() {
    let record = "\
        555555555442423232311121211111112121313242525455555555555552423232322121212\
        121112121213131425354555555555555534242323121212121212121213132324252545555\
        556555555342423231212121112121212131323242425455555555555554524232312121211\
        121212121213242425254555555555555535342323121211111212121212131324352545555\
        555555555452424231212111211121212131323242535455555555555454423232313121212\
        120111111213232425254555565555554534243323121212011211111213132324252535555\
        555555555342423231312121211111211121324242525454555565555552434232312111112\
        121112121313232425354546555555555535332323121212111112121213131324252545555";
    let x: Vec<i8> = record.bytes().map(|digit| (digit - b'0') as i8 + 41).collect();
    let (l, t) = measure(&x);
    assert_eq!((l.min, l.max), (41, 47), "the extremes are those of all samples");
    assert_eq!((l.base, l.top), (42, 46));
    check_period(&t.expect("a sine has edges"), 50.0);
}

/// The noise of an input at rest is no signal between its common codes: else the screen shows a
/// frequency with nothing connected.
#[test]
fn noise_of_a_few_codes_has_no_period() {
    let mut r = Lcg(9);
    let timed = (0..50)
        .filter(|_| {
            let noise: Vec<i8> = (0..4000).map(|_| (0.5 + 1.2 * r.g()).round() as i8).collect();
            measure(&noise).1.is_some_and(|t| t.periods().is_some())
        })
        .count();
    assert!(timed <= 5, "{timed} of 50 records with a period");
}

/// The levels and the timing of a record as the product reads it (`Timing::of`).
fn read(mut levels: LevelHistogram, pops: &[u16]) -> (SignalLevels, Option<TimingResult>) {
    levels.add(pops);
    let levels = levels.finish().unwrap();
    let timing = Timing::of(&levels, false).map(|mut t| {
        pops.chunks(63).for_each(|c| t.add(&kept_codes(c)));
        t.finish()
    });
    (levels, timing)
}

/// CH1 + CH2 of two inputs at rest at any place of their means between two codes: the noise of both
/// together is no signal, else Math shows a frequency, widths and edge times that change from read
/// to read with nothing connected. The channels have a part of their noise in common.
#[test]
fn sum_of_two_flat_channels_has_no_times() {
    use crate::chan_math::{Lane, Math, Op, PairStream, STAGE_POPS};
    let lane = Lane { pos: 0, vdiv_uv: 500_000 };
    let mut r = Lcg(9);
    // three of its values together: closer to normal noise, which has farther extremes
    let mut g = || (r.g() + r.g() + r.g()) / 3f64.sqrt();
    for (sigma1, sigma2) in [(0.25, 0.25), (0.39, 0.3), (0.45, 0.35), (0.55, 0.4), (0.9, 0.9)] {
        for i in 0..100 {
            let (mean1, mean2) = (f64::from(i % 20) / 20.0, f64::from(i / 20) / 5.0);
            let (mut ch1, mut sum) = (Vec::new(), Vec::new());
            for _ in 0..4000 {
                let common = 0.4f64.sqrt() * g();
                let mut code = |mean: f64, sigma: f64| {
                    (mean + sigma * (common + 0.6f64.sqrt() * g())).round() as i16 as u16
                };
                ch1.push(code(mean1, sigma1));
                sum.push(code(mean2, sigma2));
            }
            let mut stream = PairStream::new(Math::new(Op::Add, lane, lane), false);
            for (a, b) in ch1.chunks(STAGE_POPS).zip(sum.chunks_mut(STAGE_POPS)) {
                stream.lane_a(a);
                stream.lane_b_pops(b);
            }
            let (l, t) = read(LevelHistogram::of_math(), &sum);
            let t = t.unwrap_or_default();
            assert_eq!(
                t,
                TimingResult::default(),
                "{sigma1} {sigma2}, means {mean1} {mean2}: {l:?}"
            );
        }
    }
}

/// CH1 + CH2 of the scope with nothing connected (500 mV/div, 500 kSa/s, codes from -57): most
/// samples lie on one code, those beside it are more than in normal noise.
#[test]
fn recorded_sum_of_two_flat_channels_has_no_times() {
    let record = "\
        666566667466677666656566666676766666666566666666667665566666665666565564666\
        675666767576666666366666665675666766456676667656666654666757676666674666665\
        666665667665655666646646645466666666665565466666657665567765666465766557655\
        667756466666467666666666667656576666666576575664664767656566666556665666666\
        557764566765745667466667666665666766646665555667464776656666665666575666566\
        567665666666666666666566656666666667676656566565666766666666666666566666666\
        666665666676656466666666645566757756666666766655756666666646665666666666675\
        666666656666666676466756657675656566686565566666657466566465656476576666675\
        666666576654656554556676665656757476554667666666666666665766665666655466765\
        666564465666666576566677756666666565666666665566566665657466566646665567666\
        366665666666766666665665676465576666566465566646666566667546645666666664466\
        756665546665647646767566466667477565556664666656666666666576666675666477656\
        666565555546566656676664767564666656667655666666656666666666665666646666665\
        466665476666666566674665746665666466476665666766664666666676665666666676666\
        666657656666666666646667777766766664666565566566676445666575666664665667666\
        666666666656646674766665566667666666666666566666666665664666656665646666455\
        656666666756466667465566665676656666666676654667666676666666676665666666566\
        666666566665666666666666566666666666666676765665666456666666666666665666766\
        646666666666665666666675666675666674666566666666667676576666766667666756665\
        667675665656666667566666765555556666666666666565665666667656666666666666645";
    let pops: Vec<u16> =
        record.bytes().map(|digit| (i16::from(digit - b'0') - 57) as u16).collect();
    let (l, t) = read(LevelHistogram::default(), &pops);
    assert_eq!((l.min, l.max), (-54, -49));
    assert_eq!(t.expect("two levels"), TimingResult::default());
}

/// A signal of a few codes in the same noise is timed, also one of pulses of one sample: else
/// Freq is lost where the trace still shows the signal.
#[test]
fn small_signals_in_noise_keep_their_period() {
    let mut r = Lcg(9);
    for (name, period, sigma) in
        [("sine", 101.7, 0.5), ("triangle", 333.3, 0.5), ("pulse", 23.7, 0.1)]
    {
        let pops: Vec<u16> = (0..4000)
            .map(|n| {
                let phase = (f64::from(n) / period).fract();
                let v = match name {
                    "sine" => 2.0 * (2.0 * PI * phase).sin(),
                    "triangle" => 4.0 * (2.0 * phase - 1.0).abs(),
                    _ => f64::from(u8::from(phase * period < 1.0)) * 5.0,
                };
                (v + sigma * r.g()).round() as i16 as u16
            })
            .collect();
        let (l, t) = read(LevelHistogram::default(), &pops);
        assert!(usize::from(l.pkpk()) < LEVEL_SPAN_CODES, "{name}: {l:?}");
        let got = shown(&t.expect("edges")).expect(name);
        assert!((got - period).abs() < 0.02 * period, "{name}: {got}");
    }
}

/// Narrow pulses fill less than the noise share of a DC level but lie far from it: the levels
/// are the rail and the pulse top, and the pulses are timed.
#[test]
fn narrow_pulses_have_amplitude_and_period() {
    for duty in [0.01, 0.02] {
        for (duty, rail) in [(duty, -40), (1.0 - duty, 60)] {
            let (l, t) = measure(&square(500.0, duty, -40, 60, 13.5, false));
            assert_eq!((l.top, l.base), (60, -40), "duty {duty}, rail {rail}");
            let t = t.expect("the pulses have edges");
            check_period(&t, 500.0);
            assert!(
                (f64::from(t.duty_permille().unwrap()) / 1000.0 - duty).abs() <= 0.001,
                "duty {duty}"
            );
        }
    }
}

/// The top of a narrow pulse in a long record is its plateau, not the highest of its noise: else
/// the amplitude of a pulse one division high reads about a tenth too large.
#[test]
fn noisy_narrow_pulse_levels_are_its_plateaus() {
    for duty in [0.01, 0.02, 0.98, 0.99] {
        let mut r = Lcg(7);
        let x: Vec<i8> = (0..65535)
            .map(|n| {
                let v = if (f64::from(n) / 1000.3).fract() < duty { 13.0 } else { -12.0 };
                (v + 0.8 * r.g()).round() as i8
            })
            .collect();
        let (l, _) = measure(&x);
        assert!(
            (l.top - 13).abs() <= 1 && (l.base + 12).abs() <= 1,
            "duty {duty}: top {} base {}",
            l.top,
            l.base
        );
    }
}

/// A signal of three levels that rests in the middle (a bridge, a differential bus): Ampl is the
/// whole swing and Duty the share of the top, wherever noise and offset put the rest level against
/// the middle of the record; else Ampl reads half the swing or the noise and Duty jumps. The same
/// for the samples 0, +A, 0, -A.
#[test]
fn a_level_in_the_middle_is_no_top_or_base() {
    let mut r = Lcg(7);
    for a in [10.0, 40.0, 100.0] {
        // the top a code or two lower or higher moves the middle of the record by one
        for shift in [-2.0, 0.0, 2.0] {
            let levels = [a + shift, 0.0, -a, 0.0];
            let x: Vec<i8> = (0..N).map(|n| (levels[n / 100 % 4] + r.g()).round() as i8).collect();
            let (l, t) = measure(&x);
            let ampl = f64::from(l.top) - f64::from(l.base);
            assert!((ampl - 2.0 * a - shift).abs() <= 1.0, "{a} {shift}: {l:?}");
            let duty = t.expect("edges").duty_permille().expect("a duty");
            assert!(duty.abs_diff(250) <= 2, "{a} {shift}: duty {duty}");
        }
    }
    let x: Vec<i8> = (0..N).map(|n| [0, 40, 0, -40][n % 4]).collect();
    let (l, _) = measure(&x);
    assert_eq!((l.top, l.base), (40, -40));
}

/// Unit record shape (SQUare 100 Hz, 1 V/div = 25 codes/div, +-12.5 code levels between two
/// codes, sigma 0.2 .. 0.8 noise, 8K record = 2.8 periods): top / base = the level modes, VAMP
/// = top - base within 1 code of the true amplitude for every level phase (the unit image, FPGA
/// persistence top / base: ch2 1.04 auto = +1 code, 1.08 single = +2 codes; this MCU measure
/// has no merge / hold of LevelResult between takes: auto and single feed the same pops to
/// `finish`, which is a pure function of the record, checked here by a re-feed in other
/// chunks). A level tilting by 4+ codes is no flat level and falls back to the extremes (the
/// test scans only <= 3 codes of tilt).
#[test]
fn dithering_square_levels_are_modes() {
    for sigma in [0.2, 0.5, 0.8] {
        for seed in 0..8u64 {
            for frac in [0.0, 0.25, 0.5, 0.75] {
                let mut r = Lcg(100 + seed);
                let (hi, lo) = (12.0 + frac, -13.0 + frac);
                let x: Vec<i8> = (0..8000)
                    .map(|n| {
                        let t = (f64::from(n) + 37.0 * seed as f64) % 2857.0;
                        let v = if t < 1428.5 { hi } else { lo };
                        (v + sigma * r.g()).round() as i8
                    })
                    .collect();
                let (l, _) = measure(&x);
                let amp = (hi - lo).round() as i16;
                let vamp = i16::from(l.top) - i16::from(l.base);
                let at = format!(
                    "sigma {sigma} seed {seed} frac {frac}: top {} base {} vamp {vamp} true {amp}",
                    l.top, l.base
                );
                assert!((vamp - amp).abs() <= 1, "{at}");
                assert!(
                    (f64::from(l.top) - hi).abs() <= 1.0 && (f64::from(l.base) - lo).abs() <= 1.0,
                    "{at}"
                );
                // the same record in other chunks = the same levels (a held single record
                // re-reads the same pops)
                let mut again = LevelHistogram::default();
                for c in x.iter().map(|&c| i16::from(c) as u16).collect::<Vec<_>>().chunks(333) {
                    again.add(c);
                }
                let again = again.finish().unwrap();
                assert_eq!((again.top, again.base), (l.top, l.base), "{at}");
            }
        }
    }
    // tilt 3 codes per level half (ringing / droop): still the level
    let mut r = Lcg(7);
    let x: Vec<i8> = (0..8000)
        .map(|n| {
            let t = f64::from(n) % 2857.0;
            let (v, u) =
                if t < 1428.5 { (12.5, t / 1428.5) } else { (-12.5, (t - 1428.5) / 1428.5) };
            (v - 3.0 * u + 1.5 + 0.5 * r.g()).round() as i8
        })
        .collect();
    let l = measure(&x).0;
    assert!(
        (i16::from(l.top) - i16::from(l.base) - 25).abs() <= 1,
        "tilt: top {} base {}",
        l.top,
        l.base
    );
}

/// The Debug text of a `TimingResult` as recorded before its `pairs` field existed.
fn without_pairs_field(text: String) -> String {
    text.replace(", no_period: None", "")
}

/// Every TimingResult field of fixed sample streams (plain and PEAK-pair mode, chunks 2048 and
/// 333) equals the Debug text recorded with `Timing` holding `Option<i64>` fields (the guard
/// for a change of the Timing state representation), except the `rise` and `fall` sums of three
/// of the nine streams (the sines of 1250 and 400 steps, the square of 37.3 steps with 9
/// codes): those are the sums that `Thresholds::scale_swings` scales, each recalculated by hand
/// as the recorded sum x its factor (amp 248, 12, 22: 0.98799, 0.93999, 0.96667). The sums of
/// the sine of 400 steps (2.5 codes, which reads 3 only at the very peak) are then those
/// between the levels +-2; every other field of every text is still the recorded one.
#[test]
#[expect(
    clippy::vec_init_then_push,
    reason = "each case is pushed with its own helper call and comment so the table of waveforms reads one line per case; vec! would lose the order of the comments"
)]
fn timing_result_fields_match_the_recorded_text_with_scaled_swings() {
    let mut sets: Vec<(Vec<i8>, bool)> = Vec::new();
    sets.push((sine(100.0, 60.0, 0.0), false));
    sets.push((sine(1250.0, 62.0, 3.0), false));
    sets.push((square(100.0, 0.5, -40, 60, 0.0, false), false));
    sets.push((square(250.5, 0.3, -40, 60, 7.0, true), false));
    sets.push((square(37.3, 0.5, 0, 9, 7.0, true), false));
    sets.push((square(100.0, 0.5, -40, 60, 0.0, false), true));
    sets.push((sine(400.0, 2.5, 0.0), false));
    sets.push((sine(90.0, 50.0, -5.0), true));
    sets.push((square(64.0, 0.25, -20, 20, 3.0, false), false));
    let mut got: Vec<String> = Vec::new();
    for (x, pairs) in &sets {
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        let Some(lv) = Thresholds::of(&{
            let mut l = LevelHistogram::default();
            pops.chunks(2048).for_each(|c| l.add(c));
            l.finish().unwrap()
        }) else {
            got.push("no levels".into());
            continue;
        };
        for chunk in [2048usize, 333] {
            let mut t = Timing::with_pairs(lv, *pairs);
            pops.chunks(chunk).for_each(|c| t.add(&kept_codes(c)));
            got.push(without_pairs_field(format!("{:?}", t.finish())));
        }
    }
    const EXPECT: [&str; 18] = [
        "TimingResult { rising: 79, first_rise: 25600, last_rise: 2022400, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 593211, count: 79 }, fall: Sums { sum: 600720, count: 80 } }",
        "TimingResult { rising: 79, first_rise: 25600, last_rise: 2022400, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 593211, count: 79 }, fall: Sums { sum: 600720, count: 80 } }",
        "TimingResult { rising: 6, first_rise: 320000, last_rise: 1920000, high: Sums { sum: 800000, count: 5 }, low: Sums { sum: 960000, count: 6 }, rise: Sums { sum: 566047, count: 6 }, fall: Sums { sum: 566047, count: 6 } }",
        "TimingResult { rising: 6, first_rise: 320000, last_rise: 1920000, high: Sums { sum: 800000, count: 5 }, low: Sums { sum: 960000, count: 6 }, rise: Sums { sum: 566047, count: 6 }, fall: Sums { sum: 566047, count: 6 } }",
        "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
        "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
        "TimingResult { rising: 31, first_rise: 62337, last_rise: 1986176, high: Sums { sum: 599044, count: 31 }, low: Sums { sum: 1388798, count: 31 }, rise: Sums { sum: 6353, count: 31 }, fall: Sums { sum: 6564, count: 32 } }",
        "TimingResult { rising: 31, first_rise: 62337, last_rise: 1986176, high: Sums { sum: 599044, count: 31 }, low: Sums { sum: 1388798, count: 31 }, rise: Sums { sum: 6353, count: 31 }, fall: Sums { sum: 6564, count: 32 } }",
        "TimingResult { rising: 214, first_rise: 7808, last_rise: 2041712, high: Sums { sum: 1024257, count: 214 }, low: Sums { sum: 1019132, count: 214 }, rise: Sums { sum: 158874, count: 214 }, fall: Sums { sum: 151828, count: 215 } }",
        "TimingResult { rising: 214, first_rise: 7808, last_rise: 2041712, high: Sums { sum: 1024257, count: 214 }, low: Sums { sum: 1019132, count: 214 }, rise: Sums { sum: 158874, count: 214 }, fall: Sums { sum: 151828, count: 215 } }",
        "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
        "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
        "TimingResult { rising: 19, first_rise: 102400, last_rise: 1945600, high: Sums { sum: 972800, count: 19 }, low: Sums { sum: 972800, count: 19 }, rise: Sums { sum: 476669, count: 19 }, fall: Sums { sum: 501757, count: 20 } }",
        "TimingResult { rising: 19, first_rise: 102400, last_rise: 1945600, high: Sums { sum: 972800, count: 19 }, low: Sums { sum: 972800, count: 19 }, rise: Sums { sum: 476669, count: 19 }, fall: Sums { sum: 501757, count: 20 } }",
        "TimingResult { rising: 88, first_rise: 23074, last_rise: 2027554, high: Sums { sum: 1007688, count: 88 }, low: Sums { sum: 1019832, count: 88 }, rise: Sums { sum: 619520, count: 88 }, fall: Sums { sum: 603776, count: 89 } }",
        "TimingResult { rising: 88, first_rise: 23074, last_rise: 2027554, high: Sums { sum: 1007688, count: 88 }, low: Sums { sum: 1019832, count: 88 }, rise: Sums { sum: 619520, count: 88 }, fall: Sums { sum: 603776, count: 89 } }",
        "TimingResult { rising: 125, first_rise: 15488, last_rise: 2047104, high: Sums { sum: 507904, count: 124 }, low: Sums { sum: 1536000, count: 125 }, rise: Sums { sum: 25625, count: 125 }, fall: Sums { sum: 25625, count: 125 } }",
        "TimingResult { rising: 125, first_rise: 15488, last_rise: 2047104, high: Sums { sum: 507904, count: 124 }, low: Sums { sum: 1536000, count: 125 }, rise: Sums { sum: 25625, count: 125 }, fall: Sums { sum: 25625, count: 125 } }",
    ];
    if got.len() != EXPECT.len() || got.iter().zip(EXPECT).any(|(g, e)| g != e) {
        panic!("RECORD {got:#?}");
    }
}

/// Bit-exact guard for speed edits of Levels / Timing: FNV1a of the Debug results over sine /
/// square / noisy / ramp sets in 2048 and odd chunks. GOLDEN = the value of the code with
/// `scale_swings` (the 10 % and 90 % levels kept) and rare codes left out of a low record. One
/// hash says that something changed, not which field: the fields are guarded one by one in
/// `timing_result_fields_match_the_recorded_text_with_scaled_swings`.
#[test]
fn golden_hash_levels_timing() {
    const GOLDEN: u64 = 0x8fa779304d55bda3;
    let mut timed = 0;
    let mut sets: Vec<Vec<i8>> = Vec::new();
    for &(p, a, o) in
        &[(100.0, 60.0, 0.0), (1250.0, 62.0, 3.0), (37.7, 20.0, -5.0), (400.0, 2.5, 0.0)]
    {
        sets.push(sine(p, a, o));
    }
    for &(p, d, b, t, noisy) in
        &[(100.0, 0.5, -40, 60, false), (250.5, 0.3, -40, 60, true), (37.3, 0.5, 0, 9, true)]
    {
        sets.push(square(p, d, b, t, 7.0, noisy));
    }
    let mut r = Lcg(5);
    for &(p, a, s) in &[(1250.0, 62.0, 0.5), (300.0, 100.0, 1.0), (90.0, 10.0, 0.6)] {
        sets.push(
            (0..N)
                .map(|n| (a * (2.0 * PI * n as f64 / p).sin() + s * r.g()).round() as i8)
                .collect(),
        );
        // ramp: rise over 3/4 period, sharp fall
        sets.push(
            (0..N)
                .map(|n| ((n as f64 / p).fract() * 4.0 / 3.0).min(1.0) * 2.0 * a - a + s * r.g())
                .map(|v| v.clamp(-127.0, 127.0).round() as i8)
                .collect(),
        );
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for x in &sets {
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        for chunk in [2048usize, 333] {
            let mut l = LevelHistogram::default();
            pops.chunks(chunk).for_each(|c| l.add(c));
            let lr = l.finish();
            let t = lr.as_ref().and_then(Thresholds::of).map(|lv| {
                let mut t = Timing::new(lv);
                pops.chunks(chunk).for_each(|c| t.add(&kept_codes(c)));
                t.finish()
            });
            timed += t.map_or(0, |t| usize::from(t.rising >= 2));
            // GOLDEN is the hash of texts that call `SignalLevels` `LevelResult`, without its rail
            // and without the rest level, which none of these sets has
            let text = without_pairs_field(format!("{lr:?}{t:?}"))
                .replace("SignalLevels", "LevelResult")
                .replace(", rail: Rail(115)", "")
                .replace(", rest: None", "");
            for b in text.bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
        }
    }
    assert_eq!(timed, 2 * sets.len(), "sets with >= 2 rising edges");
    assert_eq!(h, GOLDEN, "golden hash {h:#x}");
}

/// The tone bin of `levels` over a sine of `amp` codes: 10 cycles of 100 samples, 1000 pops in
/// chunks of 300.
fn tone_bin(cfg: Option<crate::tone::Cfg>, amp: f64) -> Option<crate::tone::Bin> {
    let pops: Vec<u16> = (0..1000)
        .map(|n| i16::from((amp * (2.0 * PI * f64::from(n) / 100.0).sin()).round() as i8) as u16)
        .collect();
    let mut l = LevelHistogram::of_channel(Rail::HIGHEST, cfg);
    for c in pops.chunks(300) {
        l.add(c);
    }
    l.finish().unwrap().tone
}

/// A tone in the pops is binned (one bin per lane, at the asked step), so the gain of a lane at
/// half the amplitude reads 20 log10 (0.5) = -6.02 dB; no tone asked, no bin.
#[test]
fn a_tone_in_the_pops_gives_a_bin_that_measures_gain() {
    use crate::tone::{Cfg, gain};
    // 1 MSa/s, 10 kHz = 100 samples per cycle
    let (rate_milli_sps, f_uhz) = (1_000_000_000, 10_000_000_000);
    let cfg = Cfg::of(f_uhz, rate_milli_sps, 1000);
    assert!(cfg.is_some());
    let (full, half) = (
        tone_bin(cfg, 80.0).expect("bin of the full sine"),
        tone_bin(cfg, 40.0).expect("bin of the half sine"),
    );
    assert_eq!(full.step.get(), cfg.unwrap().step);
    let mdb = gain(Some(full), Some(half), [1, 1]).and_then(|g| g.measured()).expect("both bins");
    let db = f64::from(mdb) / 1000.0;
    assert!((db - 20.0 * 0.5f64.log10()).abs() <= 0.1, "gain {db} dB");
    assert_eq!(tone_bin(None, 80.0), None, "no tone asked, no bin");
}

/// Codes of a square half with its level spread over three codes: 10 % one below, 80 % the
/// level, 10 % one above.
fn spread(level: i8, n: usize) -> impl Iterator<Item = u16> {
    (0..n).map(move |k| {
        i16::from(
            level
                + if k < n / 10 {
                    -1
                } else if k >= n - n / 10 {
                    1
                } else {
                    0
                },
        ) as u16
    })
}

/// A small noisy square (levels 6 / -7, each spread over three codes): top and base are the
/// levels, not the extremes.
#[test]
fn a_noisy_small_square_keeps_its_levels_as_top_and_base() {
    let mut l = LevelHistogram::default();
    let pops: Vec<u16> = spread(6, 1000).chain(spread(-7, 1000)).collect();
    for c in pops.chunks(500) {
        l.add(c);
    }
    let r = l.finish().unwrap();
    assert_eq!((r.max, r.min), (7, -8));
    assert_eq!((r.top, r.base), (6, -7));
}

/// A half whose samples spread over eight codes with a bump at the mode is no plateau (the mode
/// +- 2 codes hold 430 of 730 samples, 3 440 against the 5 840 the density asks): top and base
/// stay the extremes.
#[test]
fn a_half_with_a_bump_but_no_dense_plateau_keeps_its_extremes() {
    // codes 0..=7, mirrored below zero as -1..=-8
    let counts = [100u32, 100, 100, 100, 100, 130, 140, 60];
    let mut l = LevelHistogram::default();
    for (k, &c) in counts.iter().enumerate() {
        let (up, down) = (k as i16 as u16, (-(k as i16) - 1) as u16);
        l.add(&std::vec![up; c as usize]);
        l.add(&std::vec![down; c as usize]);
    }
    let r = l.finish().unwrap();
    assert_eq!((r.max, r.min), (7, -8));
    assert_eq!((r.top, r.base), (7, -8));
}

/// High 512 and low 256 steps: duty 2/3 = 666.67 permille, rounded to 667 (not cut to 666).
#[test]
fn duty_rounds_to_the_nearest_permille() {
    let sums = |steps: i64| Sums { sum: steps * SUB, count: 1 };
    let t = TimingResult { high: sums(512), low: sums(256), ..TimingResult::default() };
    assert_eq!(t.duty_permille(), Some(667));
}
