//! The slope tables of `RampTable`, played by a model of the generator's ramp (`Ramp` in the
//! FPGA): every segment end is on `mod_step`. One table per kind of modulation is written to
//! testdata/gen_ramp.txt, which the FPGA test bench of the generator plays and compares.
use super::*;
use std::string::String;

fn table(g: &Gen, m: &GenMod, timing: RampTiming) -> (RampTable, Vec<[u16; 4]>) {
    let (c, mut t) = (cal(), RampTable::with_timing(&cal(), g, m, timing));
    let words = core::iter::from_fn(|| t.segment(&c, g, m)).collect();
    (RampTable::with_timing(&c, g, m, timing), words)
}

/// `mod_step` at the end of each segment.
fn targets(g: &Gen, m: &GenMod, segments: u32) -> Vec<ModStep> {
    let (c, a) = (cal(), mod_amplitude(&cal(), g, m));
    (1..=segments).map(|k| mod_step(&c, g, m, a, (k << FRAC_BITS) / segments)).collect()
}

/// Highest minus lowest value over the start and the segment ends.
fn span(start: i64, ends: impl Iterator<Item = i64> + Clone) -> i64 {
    let all = ends.chain([start]);
    all.clone().max().unwrap() - all.min().unwrap()
}

/// The step and the gain the FPGA plays at each segment end: its sums are 48 and 28 bits wide and
/// wrap.
fn play(start: ModStep, words: &[[u16; 4]], ticks: u32) -> Vec<(i64, i64)> {
    let (mut step, mut gain) = ((start.phase as i64) << 8, i64::from(start.gain) << 12);
    words
        .iter()
        .map(|w| {
            let w = w.map(i64::from);
            let step_slope = (w[0] | w[1] << 16 | (w[2] & 0xFF) << 32) << 24 >> 24;
            let gain_slope = (w[2] >> 8 | w[3] << 8) << 40 >> 40;
            step = (step + step_slope * i64::from(ticks)) & ((1 << 48) - 1);
            gain = (gain + gain_slope * i64::from(ticks)) & ((1 << 28) - 1);
            (step >> 8, gain >> 12)
        })
        .collect()
}

/// Every segment end is within 0.1 % of the span; `slack` = further units of the step and the
/// gain.
fn assert_on_mod_step(g: &Gen, m: &GenMod, timing: RampTiming, slack: (i64, i64)) {
    let (t, words) = table(g, m, timing);
    let to = targets(g, m, timing.segments);
    assert_eq!(words.len(), to.len());
    let step_span = span(t.start.phase as i64, to.iter().map(|s| s.phase as i64));
    let gain_span = span(t.start.gain.into(), to.iter().map(|s| s.gain.into()));
    for (k, ((step, gain), to)) in play(t.start, &words, timing.ticks).iter().zip(&to).enumerate() {
        let (step_error, gain_error) = (step - to.phase as i64, gain - i64::from(to.gain));
        let at = std::format!("{g:?} {m:?} {timing:?} segment {k}");
        assert!(step_error.abs() * 1000 <= step_span + slack.0 * 1000, "{at}: step {step_error}");
        assert!(gain_error.abs() * 1000 <= gain_span + slack.1 * 1000, "{at}: gain {gain_error}");
    }
}

/// The five modulations of the test bench, each with its segment count there.
fn cases() -> [(Gen, GenMod, u32); 5] {
    [
        (mg(10), sweep(25_000_000, 12_800, false), 128),
        (mg(100), sweep(25_000_000, 12_800, true), 128),
        (mg(10_000_000), sweep(1000, 12_800, true), 128),
        (mg(1_000_000), am(1000, 1), 125),
        (mg(10_000_000), fm(5_000_000, 1), 125),
    ]
}

#[test]
fn the_slope_table_reaches_mod_step_at_each_segment_end_for_any_tick_count() {
    for (g, m, segments) in cases() {
        assert_on_mod_step(&g, &m, RampTiming::of(m.period_clocks()), (0, 1));
        for ticks in [64, 100, 625, 2048] {
            assert_on_mod_step(&g, &m, RampTiming { segments, ticks, clocks: 8 }, (0, 1));
        }
    }
}

/// The steepest settings at the shortest periods (1 ms sweep, 20 kHz AM and FM) and the longest
/// ones: no slope leaves its word. The slack is the rounding of a slope over the ticks of a
/// segment.
#[test]
fn the_steepest_modulations_fit_the_slope_words() {
    let lowest = Gen { f_uhz: MIN_UHZ, ..mg(1) };
    let highest = mg(30_000_000);
    for (g, m) in [
        (lowest, sweep(30_000_000, 1000, true)),
        (lowest, sweep(30_000_000, 1000, false)),
        (highest, sweep(1, 1000, true)),
        (highest, sweep(1, 1000, false)),
        (mg(1000), sweep(1000, 1000, true)),
        (Gen { ampl_mv: 5000, ..mg(1000) }, am(1000, 10)),
        (mg(15_000_000), fm(15_000_000, 10)),
    ] {
        let shortest = if m.mode == ModMode::Sweep { 125_000 } else { 6250 };
        for period in [shortest, 1_250_000, 1_250_000_000, 12_500_000_000] {
            let timing = RampTiming::of(period);
            assert_on_mod_step(&g, &m, timing, (4, 1));
        }
    }
}

/// A log sweep from the lowest to the highest frequency in too few ticks: its last slopes are
/// beyond the word. They are held at the word's limit, so the step falls behind and never turns
/// round.
#[test]
fn a_slope_beyond_its_word_never_turns_the_sweep_round() {
    let (g, m) = (Gen { f_uhz: MIN_UHZ, ..mg(1) }, sweep(30_000_000, 1000, true));
    let timing = RampTiming { segments: 125, ticks: 8, clocks: 125 };
    let (t, words) = table(&g, &m, timing);
    let to = targets(&g, &m, timing.segments);
    let steepest = to.windows(2).map(|w| w[1].phase - w[0].phase).max().unwrap();
    assert!(steepest / u64::from(timing.ticks) >= 1 << 31, "the case reaches the limit");
    let mut before = t.start.phase as i64;
    for ((step, _), to) in play(t.start, &words, timing.ticks).into_iter().zip(&to) {
        assert!(step >= before - 1 && step <= to.phase as i64 + 1, "{before} -> {step}, {to:?}");
        before = step;
    }
}

/// The rows of a division hold count - 1 in 16 and 7 bits, and the played period is the set one:
/// exact for every sweep time up to 51.2 s, else within 25 ppm; every rate within 0.04 % up to 2
/// kHz, 0.07 % up to 10 kHz and 0.23 % up to 20 kHz (a tick has 8 clocks at least, so a short
/// period has few divisions).
#[test]
fn the_timing_is_playable_and_meets_the_period() {
    let check = |period: u64| {
        let t = RampTiming::of(period);
        assert!((1..=128).contains(&t.segments), "{period}: {t:?}");
        assert!((8..=1 << 16).contains(&t.clocks), "{period}: {t:?}");
        assert!((1..=2000).contains(&t.ticks), "{period}: {t:?}");
        t.period().abs_diff(period)
    };
    for ms in (1..=2000u32).chain((2000..=100_000).step_by(37)).chain([100_000]) {
        let period = u64::from(ms) * 125_000;
        let error = check(period);
        assert!(
            if ms <= 51_200 { error == 0 } else { error * 40_000 <= period },
            "{ms} ms: {error}"
        );
    }
    for rate_dhz in 1..=200_000u64 {
        let period = (1_250_000_000 + rate_dhz / 2) / rate_dhz;
        let error = check(period);
        let part = match rate_dhz {
            ..=20_000 => 2500,
            20_001..=100_000 => 1400,
            _ => 440,
        };
        assert!(error * part <= period, "{rate_dhz} dHz: {error} of {period}");
    }
}

#[test]
fn the_slope_tables_of_the_testbench_are_current() {
    const TICKS: u32 = 64;
    let mut out = String::from(
        "# Slope tables of the generator's ramp, written by mcu/scope-core/src/gen_mod/tests/ramp_table.rs;\n\
         # read by fpga/verify/gen/tb_gen.v. Sweep Lin, Log up, Log down, AM, FM; all numbers are hex.\n\
         # C segments ticks step gain step_span gain_span, then per segment S word0..word3 step gain (at its end)\n",
    );
    for (g, m, segments) in cases() {
        let (t, words) = table(&g, &m, RampTiming { segments, ticks: TICKS, clocks: 8 });
        let to = targets(&g, &m, segments);
        out += &format!(
            "C {segments:x} {TICKS:x} {:x} {:x} {:x} {:x}\n",
            t.start.phase,
            t.start.gain,
            span(t.start.phase as i64, to.iter().map(|s| s.phase as i64)),
            span(t.start.gain.into(), to.iter().map(|s| s.gain.into())),
        );
        for (w, to) in words.iter().zip(to) {
            out += &format!(
                "S {:x} {:x} {:x} {:x} {:x} {:x}\n",
                w[0], w[1], w[2], w[3], to.phase, to.gain
            );
        }
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/gen_ramp.txt");
    if std::env::var_os("GEN_RAMP_WRITE").is_some() {
        std::fs::write(path, &out).expect("testdata/gen_ramp.txt");
    } else {
        assert!(
            std::fs::read_to_string(path).unwrap_or_default() == out,
            "testdata/gen_ramp.txt is out of date: GEN_RAMP_WRITE=1 rewrites"
        );
    }
}
