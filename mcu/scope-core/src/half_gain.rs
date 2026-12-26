//! Gain ratio of the two ADC halves from a signal: the unit's own generator, sine TONE_UHZ, on one
//! channel alone (which both halves sample, `selfcal`). Console `SCAL GAIN`; the result is stored
//! once and kept across Self-cal runs.
//!
//! Three kinds of record, each read as the magnitude of its tone bin (`tone`), RECORDS of each,
//! summed. The pads carry own = p and other = k p:
//!   S: gain words +1, +1       (`HalfMatch::Sum`)   |X| ~ 1 + k
//!   P: gain words +1, -1       (`HalfMatch::Probe`) |X| ~ |1 - k|
//!   K: gain words +1, -922/1024 (`HalfMatch::Skew`) |X| ~ 1 - 0.9 k
//! P / S gives k or 1 / k; K / S tells which of the two. A change of the generator level between
//! the records enters k only times 1 - k (0.2 % of level = 0.004 % of k). K / S alone would give k
//! too, but up to 0.14 % off: the FPGA rounds pad x 922 / 1024 to a whole code, a sawtooth of 10
//! codes period that changes the fundamental of a 66-code sine by about 0.1 % (test
//! `skew_words_alone_are_biased`). The words +-1.0 round nothing.
//!
//! The same rounding acts on every trace shown: the gain words near 0.94 change the fundamental of
//! each half by up to about 0.2 %, by an amount that depends on level and offset. The shown codes
//! of a perfectly matched pair therefore differ by up to 0.4 % in fitted amplitude (calculated),
//! and a ratio read from them is not the ratio at the pads.
//! At the pads, fitted from records of one unit (CH1 | CH2): 100 kHz 1.013 | 1.013, 300 kHz
//! 1.014 | 1.016, 1 MHz 1.018 | 1.021, 3.003 MHz 1.025 | 1.025. One gain word matches one
//! frequency.
//! HYPOTHESIS: `SCAL GAIN` reads 1.018 | 1.020 (CH1 | CH2) on a unit; a unit run with other
//! readings shows it wrong.

use crate::channel::ChannelId;
use crate::fe::HalfMatch;
use crate::measure::Update;
use crate::num::div_round;
use crate::selfcal::{HALF_GAIN_MAX, HALF_RANGE, Sample, half_setup};
use crate::setup::Setup;

/// The generator frequency (uHz): 16 whole periods in the record, off the 1 MHz grid so the ADC
/// codes are not hit at the same phases in every period.
pub const TONE_UHZ: u64 = 1_003_000_000_000;
/// The range the ratio is measured at (that of the Self-cal steps of the halves).
pub const RANGE: u8 = HALF_RANGE;
/// Records of each kind.
const RECORDS: u8 = 8;
/// The kinds in run order: S first, it shows a missing or wrong signal.
const KINDS: [HalfMatch; 3] = [HalfMatch::Sum, HalfMatch::Probe, HalfMatch::Skew];
/// Below this amplitude (milli-codes) there is no signal.
const NO_SIGNAL_MC: i32 = 10_000;
/// Accepted amplitude at the pads (milli-codes). The ratio depends on the level (the ADC's steps
/// differ between the halves), so it is measured near the amplitude of a trace that fills the
/// screen.
/// HYPOTHESIS: 3000 mVpp gives about 66 codes; a unit run where it fits another amplitude shows it
/// wrong.
const AMP_MC: core::ops::RangeInclusive<i32> = 55_000..=75_000;
/// Largest difference of half the peak-to-peak from the bin's amplitude, percent: a square wave is
/// 21 % off, a triangle 23 %.
const SINE_PCT: i32 = 8;

/// Why no ratio was measured (nothing is stored then).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainFail {
    /// No tone at TONE_UHZ on the channel.
    NoSignal,
    /// The amplitude is outside AMP_MC.
    Amplitude,
    /// The level reached the ADC rails.
    Clipped,
    /// The waveform is no sine.
    NotSine,
    /// The gain is off by more than 10 %.
    Implausible,
}

/// The measured ratio of one channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfGain {
    /// `HalfMatch::gain`: 1/16384 of the own half.
    pub gain: i16,
    /// Other half / own half at the pads, 1e-5.
    pub ratio_e5: i32,
    /// Amplitude at the pads, milli-codes (mean of both halves).
    pub amp_mc: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainStep {
    /// More records with the setup and words in force.
    More,
    /// Apply `halves()` and restart: the next kind of record.
    Next,
    Done(HalfGain),
    Failed(GainFail),
}

/// A running measurement of channel `ch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GainRun {
    ch: ChannelId,
    kind: u8,
    n: u8,
    /// Sum of the bin magnitudes per kind (`tone::Bin`: amplitude x 16384).
    mag: [u32; 3],
}

impl GainRun {
    pub fn new(ch: ChannelId) -> GainRun {
        GainRun { ch, kind: 0, n: 0, mag: [0; 3] }
    }

    pub fn channel(&self) -> ChannelId {
        self.ch
    }

    /// Records done of all kinds, percent.
    pub fn percent(&self) -> u8 {
        let total = u32::from(RECORDS) * KINDS.len() as u32;
        ((u32::from(self.kind) * u32::from(RECORDS) + u32::from(self.n)) * 100 / total).min(100)
            as u8
    }

    /// The acquisition: that channel alone, position 0, 250 MSa/s, forced records.
    pub fn setup(&self) -> Setup {
        half_setup(self.ch, RANGE, 0)
    }

    /// The match of the halves the records due now are taken with.
    pub fn halves(&self) -> HalfMatch {
        KINDS[self.kind as usize % 3]
    }

    /// One settled measure update of the channel (None: no result).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn push(&mut self, u: Option<&Update>) -> GainStep {
        let Some((bin, s)) = u.and_then(|u| Some((u.levels.tone?, Sample::from(u)))) else {
            return GainStep::Failed(GainFail::NoSignal);
        };
        let (re, im) = (i64::from(bin.re), i64::from(bin.im));
        // <= 128 x 32768 x 2, RECORDS of them < 2^27
        let mag = ((re * re + im * im) as u64).isqrt() as u32;
        if self.kind == 0 {
            if let Err(f) = usable(((u64::from(mag) * 1000) >> 14) as i32, &s) {
                return GainStep::Failed(f);
            }
        }
        self.mag[self.kind as usize] += mag;
        self.n += 1;
        if self.n < RECORDS {
            return GainStep::More;
        }
        self.n = 0;
        self.kind += 1;
        if (self.kind as usize) < KINDS.len() {
            return GainStep::Next;
        }
        match ratio(self.mag) {
            Some(r) => GainStep::Done(r),
            None => GainStep::Failed(GainFail::Implausible),
        }
    }
}

/// A record with the sum words holds the sine asked for: `amp` = its bin's amplitude (milli-codes).
fn usable(amp: i32, s: &Sample) -> Result<(), GainFail> {
    if s.clipped() {
        return Err(GainFail::Clipped);
    }
    if amp < NO_SIGNAL_MC {
        return Err(GainFail::NoSignal);
    }
    if (i32::from(s.p2p) * 500 - amp).abs() > amp / 100 * SINE_PCT {
        return Err(GainFail::NotSine);
    }
    if !AMP_MC.contains(&amp) {
        return Err(GainFail::Amplitude);
    }
    Ok(())
}

/// The ratio from the summed magnitudes S, P, K (module header); None = off by more than
/// HALF_GAIN_MAX.
fn ratio([s, p, k]: [u32; 3]) -> Option<HalfGain> {
    let (s, p, k) = (i64::from(s), i64::from(p), i64::from(k));
    let e5 = |num: i64, den: i64| {
        if den > 0 { div_round(num * 100_000, den) } else { i64::from(i32::MAX) }
    };
    // from the skewed words: which half is the larger one
    let near = e5((s - k) * 1024, i64::from(HalfMatch::SKEW_WORD) * s + 1024 * k);
    let (below, above) = (e5(s - p, s + p), e5(s + p, s - p));
    let (ratio, own, other) = if (below - near).abs() <= (above - near).abs() {
        (below, s + p, s - p)
    } else {
        (above, s - p, s + p)
    };
    let gain =
        if other > 0 { div_round(i64::from(HalfMatch::ONE) * own, other) } else { return None };
    ((gain - i64::from(HalfMatch::ONE)).abs() <= HALF_GAIN_MAX).then(|| HalfGain {
        gain: gain as i16,
        ratio_e5: ratio as i32,
        amp_mc: ((s * 1000 / i64::from(RECORDS)) >> 14) as i32,
    })
}

/// A simulated unit for the tests of the halves (also `selfcal`'s): one channel alone on both ADC
/// halves.
#[cfg(test)]
pub(crate) mod model {
    use super::*;
    use crate::fe::{Cal, POS_SPAN, front_end};
    use crate::meas_stream::SignalLevels;
    use crate::tone;

    /// B - A (codes) at each pad level -128..=127 of the channel that is on.
    pub type Diff = [f64; 256];

    /// Straight line plus two jumps of 1.2 codes at -32 and +30 (between them the line's own
    /// offset), the size and the places seen on the unit.
    pub fn staircase(slope: f64, offset: f64) -> Diff {
        core::array::from_fn(|i| {
            let x = i as f64 - 128.0;
            slope * x
                + offset
                + if x < -32.0 {
                    -1.2
                } else if x > 30.0 {
                    1.2
                } else {
                    0.0
                }
        })
    }

    pub fn diff_at(d: &Diff, level: f64) -> f64 {
        d[(level.round() as i32 + 128).clamp(0, 255) as usize]
    }

    /// The other half's level where the own one is at `own` (channel `c`: 0 = A is its own half).
    pub fn other_of(d: &Diff, c: usize, own: f64) -> f64 {
        own + if c == 0 { diff_at(d, own) } else { -diff_at(d, own) }
    }

    /// Other / own of the fundamental of a sine of amplitude `amp` around 0.
    pub fn sine_ratio(d: &Diff, c: usize, amp: f64) -> f64 {
        let n = 100_000;
        (0..n)
            .map(|i| {
                let s = (std::f64::consts::TAU * (f64::from(i) + 0.5) / f64::from(n)).sin();
                2.0 * other_of(d, c, amp * s) * s / f64::from(n)
            })
            .sum::<f64>()
            / amp
    }

    fn noise(seed: &mut u64) -> f64 {
        let mut u = || {
            *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((*seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
        };
        0.3 * (0..12).map(|_| u()).sum::<f64>() / 2.0 // uniform -1..1: variance 1/3; rms 0.3 codes
    }

    /// One record of the channel that is on alone: pad level = `pos` through the offset DAC
    /// (calibrated on the own half) + `wave`(time, s), noise 0.3 codes, 8-bit steps, then the FPGA
    /// arithmetic (clamp rows, trim, gain / 1024 rounded). Mean of the halves A and B in codes, and
    /// the measure update (with the tone bin at TONE_UHZ).
    pub fn record(
        cal: &Cal,
        s: &Setup,
        d: &Diff,
        wave: impl Fn(f64) -> f64,
        seed: &mut u64,
    ) -> ([f64; 2], Update) {
        const N: usize = 4_000;
        let c = if s.ch[0].on { 0 } else { 1 };
        let r = s.ch[c].range as usize;
        let fe = front_end(cal, &s.ch);
        let rows = fe.clamp_rows();
        let x = (f64::from(fe.offset[c]) - f64::from(cal.dac_lo[c][r]))
            / f64::from(cal.dac_span(ChannelId::BOTH[c], r));
        let level = (2.0 * x - 1.0) * f64::from(POS_SPAN) * 1024.0 / f64::from(cal.gain[c][r]);
        let rate = s.acq().derive().rate_milli_sps();
        let mut acc = tone::Acc::new(tone::Cfg::of(TONE_UHZ, rate, N as u32).unwrap());
        let ten = |v: u16| i32::from((v << 6) as i16 >> 6);
        let (mut sum, mut lo, mut hi) = ([0i64; 2], 127, -128);
        for i in 0..N {
            let g = i % 2;
            let own = level + wave(i as f64 * 1000.0 / rate as f64);
            let pad = if g == c { own } else { other_of(d, c, own) };
            let pad = (pad + noise(seed)).round().clamp(-128.0, 127.0) as i32;
            let v = if pad > ten(rows.over_thr[g]) {
                i32::from((rows.clamp_vals[g] >> 8) as i8)
            } else if pad < ten(rows.under_thr[g]) {
                i32::from(rows.clamp_vals[g] as i8)
            } else {
                pad + i32::from(fe.adc_ofs[g] as i8)
            };
            let out = ((v * i32::from(fe.gain[g] as i16) + 512) >> 10).clamp(-128, 127);
            acc.add(&[u16::from(out as i8 as u8)]);
            sum[g] += i64::from(out);
            (lo, hi) = (lo.min(out), hi.max(out));
        }
        let (min, max) = (lo as i8, hi as i8);
        let levels = SignalLevels {
            n: N as u32,
            min,
            max,
            top: max,
            base: min,
            sum: sum[0] + sum[1],
            sq: 0,
            tone: acc.finish((sum[0] + sum[1]) as f32 / N as f32),
        };
        let u = Update {
            levels,
            timing: None,
            run_mean: None,
            math_mean: None,
            stats: Default::default(),
        };
        (sum.map(|v| v as f64 / (N / 2) as f64), u)
    }

    /// The generator's sine of `amp` codes, a new phase per call.
    pub fn sine(amp: f64, seed: &mut u64) -> impl Fn(f64) -> f64 {
        let ph = noise(seed) * 20.0;
        move |t| amp * (std::f64::consts::TAU * TONE_UHZ as f64 * 1e-6 * t + ph).sin()
    }
}

#[cfg(test)]
mod tests {
    use super::model::*;
    use super::*;
    use crate::fe::Cal;

    fn master() -> Cal {
        let mut m = Cal::parse(crate::test_record::TABLE).unwrap();
        m.gain = [[963; 16], [951; 16]];
        m
    }

    /// A whole run with the level drifting between the records by up to +-0.4 %.
    fn run(ch: u8, d: &Diff, amp: f64, seed: &mut u64) -> (GainStep, [u32; 3]) {
        let mut g = GainRun::new(ChannelId::BOTH[usize::from(ch)]);
        let mut cal = master();
        for n in 0.. {
            let s = g.setup();
            assert!(
                s.ch[ch as usize].on
                    && !s.ch[1 - ch as usize].on
                    && s.acq().derive().regs.interleave
            );
            cal.halves[ch as usize] = g.halves();
            let amp = amp * (1.0 + 0.004 * (f64::from(n) * 2.4).sin());
            let u = record(&cal, &s, d, sine(amp, seed), seed).1;
            match g.push(Some(&u)) {
                GainStep::More | GainStep::Next => {}
                end => return (end, g.mag),
            }
        }
        unreachable!()
    }

    /// The staircase of `selfcal`'s tests: the ratio of the fundamentals is met within 0.05 % for
    /// both channels, for a larger and a smaller other half and over the accepted amplitudes.
    #[test]
    fn signal_ratio_is_met_on_the_staircase() {
        let mut seed = 11;
        for ch in 0..2u8 {
            for slope in [0.009, -0.004, -0.035, 0.0] {
                for amp in [57.0, 62.0, 66.0, 72.0] {
                    let d = staircase(slope, -1.7);
                    let want = sine_ratio(&d, ch as usize, amp);
                    let (GainStep::Done(h), _) = run(ch, &d, amp, &mut seed) else {
                        panic!("{ch} {slope} {amp}")
                    };
                    let (r, g) = (f64::from(h.ratio_e5) / 1e5, f64::from(h.gain) / 16384.0);
                    assert!(
                        (r / want - 1.0).abs() < 5e-4 && (r * g - 1.0).abs() < 1e-4,
                        "{ch} {slope} {amp}: {r} want {want}, gain {g}"
                    );
                    assert!(
                        (f64::from(h.amp_mc) / 1000.0 / (amp * (1.0 + want) / 2.0) - 1.0).abs()
                            < 0.01,
                        "{h:?}"
                    );
                }
            }
        }
    }

    /// The ratio from the skewed words alone: more than 0.08 % off at some amplitude (the rounding
    /// of 922 / 1024), while the words +-1.0 of the same runs are not.
    #[test]
    fn skew_words_alone_are_biased() {
        let (d, mut seed) = (staircase(0.009, -1.7), 5);
        let (mut skew, mut probe) = (0f64, 0f64);
        for amp in [57.0, 60.0, 62.0, 66.0, 70.0, 72.0] {
            let want = sine_ratio(&d, 0, amp);
            let (GainStep::Done(h), [s, _, k]) = run(0, &d, amp, &mut seed) else { panic!() };
            let r = f64::from(k) / f64::from(s);
            skew = skew.max(((1.0 - r) / (922.0 / 1024.0 + r) / want - 1.0).abs());
            probe = probe.max((f64::from(h.ratio_e5) / 1e5 / want - 1.0).abs());
        }
        assert!(skew > 8e-4 && probe < 4e-4, "skew {skew} probe {probe}");
    }

    #[test]
    fn unusable_signals_are_refused_by_name() {
        let (d, mut seed) = (staircase(0.009, -1.7), 3);
        let mut first = |wave: &dyn Fn(f64) -> f64| {
            let mut cal = master();
            let mut g = GainRun::new(ChannelId::Ch1);
            cal.halves[0] = g.halves();
            g.push(Some(&record(&cal, &g.setup(), &d, wave, &mut seed).1))
        };
        let w = |a: f64| move |t: f64| a * (std::f64::consts::TAU * 1.003e6 * t).sin();
        assert_eq!(first(&|_| 0.0), GainStep::Failed(GainFail::NoSignal));
        assert_eq!(first(&w(40.0)), GainStep::Failed(GainFail::Amplitude));
        assert_eq!(first(&w(85.0)), GainStep::Failed(GainFail::Amplitude));
        assert_eq!(first(&w(140.0)), GainStep::Failed(GainFail::Clipped));
        assert_eq!(first(&|t| 62.0 * w(1.0)(t).signum()), GainStep::Failed(GainFail::NotSine));
        assert_eq!(first(&w(66.0)), GainStep::More);
        assert_eq!(GainRun::new(ChannelId::Ch2).push(None), GainStep::Failed(GainFail::NoSignal));
        // the generator elsewhere: no tone in the bin
        assert_eq!(
            first(&|t| 66.0 * (std::f64::consts::TAU * 0.5e6 * t).sin()),
            GainStep::Failed(GainFail::NoSignal)
        );
        // a half 15 % larger or smaller is a fault (its larger peak-to-peak may be named NotSine
        // before)
        let mags =
            |k: f64| [1.0 + k, (1.0 - k).abs(), 1.0 - k * 922.0 / 1024.0].map(|v| (v * 4e6) as u32);
        assert_eq!((ratio(mags(1.15)), ratio(mags(0.85))), (None, None));
        assert_eq!(
            (ratio(mags(1.02)).unwrap().gain, ratio(mags(0.98)).unwrap().gain),
            (16063, 16718)
        );
        let GainStep::Failed(GainFail::NotSine | GainFail::Implausible) =
            run(0, &staircase(0.15, 0.0), 60.0, &mut 9).0
        else {
            panic!()
        };
    }
}
