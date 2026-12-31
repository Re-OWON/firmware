//! Tone bin (frequency response, phase / delay): one single-bin DFT (Goertzel bin, computed as a
//! direct correlation) of a record lane at a known frequency, the generator's. It runs inside the
//! measure take's read 0 (`meas_stream::LevelHistogram::of_channel`: the same pops, no sample copy,
//! no new buffer), so CH1 and CH2 of one shown record each give one complex bin; gain, phase and
//! delay are ratios of the two bins. Integer-only arithmetic with the FFT's Q15 sine table, so host
//! and target sums are bit-identical. The correlation, the whole-period rule and the limits
//! (`Cfg::of`): `mcu/scope-core/README.md`, section "tone".

use crate::fft_mcu::{QN, cos_q, sin_q};

/// Fewest whole periods a bin is computed over.
pub const MIN_CYCLES: u64 = 2;
/// Largest phase step: 0.4 cycles per sample (Q32 format).
pub const MAX_STEP: u64 = (4u64 << 32) / 10;
/// Smallest squared bin magnitude a ratio is formed from: a tone of 1/4 code amplitude (|X| = A
/// 32768 / 2 = 4096), below which the 8-bit quantisation and noise dominate.
const MIN_MAG2: f32 = 4096.0 * 4096.0;
/// Samples summed in i32 before the i64 add: |x cos| <= 128 x 32768 = 2^22, 256 of them < 2^31.
const INNER: usize = 256;

/// The phase step f / rate in Q32 (cycles per sample x 2^32) from the tone `f_uhz` and the rate in
/// uHz, in u64 only: both shifted right until the rate fits 31 bits (a relative error of 2^-31, one
/// step LSB). u64::MAX = above 0.4 cycles per sample (more than MAX_STEP; the shifted numerator
/// would overflow) or no rate.
#[inline(never)] // once per measured record with a tone and per sweep point: one copy
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn step_q32(f_uhz: u64, rate_uhz: u64) -> u64 {
    if rate_uhz == 0 || f_uhz.saturating_mul(5) > rate_uhz.saturating_mul(2) {
        return u64::MAX;
    }
    let sh = (64 - rate_uhz.leading_zeros()).saturating_sub(31);
    ((f_uhz >> sh) << 32) / (rate_uhz >> sh).max(1)
}

/// Whole periods of `f_uhz` in `n` samples at `rate_uhz` (not 0), from the exact ratio (the rounded
/// step would lose one at an exact fit); u64 only (records <= 2^16 samples at <= 25 MHz in uHz:
/// n f < 2^62). None = above u64.
pub fn whole_periods(f_uhz: u64, rate_uhz: u64, n: u32) -> Option<u64> {
    Some(u64::from(n).checked_mul(f_uhz)? / rate_uhz)
}

/// The tone of one measure read: phase step (Q32 cycles per sample) and the number of samples
/// summed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfg {
    pub step: u32,
    pub len: u32,
}

impl Cfg {
    /// The tone at `f_uhz` (uHz) in a record of `n` samples at `rate_milli_sps`; None = fewer than
    /// MIN_CYCLES periods, above MAX_STEP or no rate.
    pub fn of(f_uhz: u64, rate_milli_sps: u64, n: u32) -> Option<Cfg> {
        if rate_milli_sps == 0 || f_uhz == 0 {
            return None;
        }
        let rate_uhz = rate_milli_sps.checked_mul(1000)?;
        let step = step_q32(f_uhz, rate_uhz);
        if step == 0 || step > MAX_STEP {
            return None;
        }
        let cycles = whole_periods(f_uhz, rate_uhz, n)?;
        if cycles < MIN_CYCLES {
            return None;
        }
        let len = (cycles * rate_uhz / f_uhz).min(u64::from(n)) as u32;
        Some(Cfg { step: step as u32, len })
    }
}

/// The finished bin of one lane: X / len = re + j im (Q15 products per sample: codes x 32768, |re|,
/// |im| <= 2^22, cut to whole units), at phase step `step` (never 0: Cfg::of). 12 B with the Option
/// (the step's niche): LevelResult carries one per copy (AcqState budget, fw pass/state.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bin {
    pub re: i32,
    pub im: i32,
    pub step: core::num::NonZeroU32,
}

impl Bin {
    /// |X|^2 (Q15 code^2; no square root: the ratios and the amplitude test work on the squares).
    pub fn mag2(&self) -> f32 {
        let (re, im) = (self.re as f32, self.im as f32);
        re * re + im * im
    }
}

/// The running correlation of one lane's read 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acc {
    cfg: Cfg,
    phase: u32,
    n: u32,
    re: i64,
    im: i64,
}

impl Acc {
    pub fn new(cfg: Cfg) -> Acc {
        Acc { cfg, phase: 0, n: 0, re: 0, im: 0 }
    }

    /// Adds the next pops (FIFO words: the low byte is the signed code, meas_stream::code); past
    /// `len` nothing counts.
    pub fn add(&mut self, pops: &[u16]) {
        let room = (self.cfg.len - self.n) as usize;
        let pops = &pops[..pops.len().min(room)];
        let step = self.cfg.step;
        for chunk in pops.chunks(INNER) {
            let (mut re, mut im) = (0i32, 0i32);
            let mut ph = self.phase;
            for &p in chunk {
                let x = i32::from(crate::meas_stream::code(p));
                let j = (ph.wrapping_add(1 << 17) >> 18) as usize & (QN - 1);
                re += x * cos_q(j);
                im -= x * sin_q(j);
                ph = ph.wrapping_add(step);
            }
            self.phase = ph;
            self.re += i64::from(re);
            self.im += i64::from(im);
        }
        self.n += pops.len() as u32;
    }

    /// The bin without the share of the DC level `mean` (codes), once all `len` samples were added
    /// (None = a short read). A period rarely ends on a sample, so a DC level m leaves m x S in the
    /// sum: S = sum of e^(-j t n) over `len` samples = e^(j (t - d) / 2) sin(d / 2) / sin(t / 2), t
    /// = the angle of one step, d = that of `len` steps past the whole turns. |S| <= 1, but m = 75
    /// codes against a tone of 1 code in 1500 samples is up to 1 dB or 6 degrees.
    // cold (once per lane and take): mcu/README.md, flash placement; kept out of the hot
    // LevelHistogram::finish.
    #[inline(never)]
    pub fn finish(&self, mean: f32) -> Option<Bin> {
        /// `sum` / `len` without the DC level's `share` at the table index `turn`.
        #[inline(never)]
        fn dc_free(sum: i64, len: u32, share: f32, turn: usize) -> i32 {
            (sum / i64::from(len)) as i32 - (share * sin_q(turn) as f32) as i32
        }
        let Cfg { step, len } = self.cfg;
        // d; |d| <= t: `len` misses the end of the last period by less than one sample
        let rest = step.wrapping_mul(len) as i32;
        // sin(d / 2) / sin(t / 2) = d / t (1 + (t^2 - d^2) / 24), angles of 2^32 per turn: 5 % low
        // at MAX_STEP, so a twentieth of the DC share stays there
        const PER_24: f32 = 8.917e-20; // (2 pi / 2^32)^2 / 24
        let (t, d) = (step as f32, rest as f32);
        let share = mean * d / (t * len as f32) * (1.0 + PER_24 * (t * t - d * d));
        // (t - d) / 2 as a table index; t - d <= 2 MAX_STEP < 2^32
        let turn = (step.wrapping_sub(rest as u32) >> 19) as usize;
        let step = core::num::NonZeroU32::new(step).filter(|_| self.n == len)?;
        let re = dc_free(self.re, len, share, turn + QN / 4);
        Some(Bin { re, im: dc_free(self.im, len, share, turn), step })
    }
}

/// Both bins of one record at one tone; None = a missing bin, bins of different tones / lengths, or
/// a tone below MIN_MAG2 on `a`.
fn on_tone(a: Option<Bin>, b: Option<Bin>) -> Option<(Bin, Bin)> {
    let (a, b) = (a?, b?);
    (a.step == b.step && a.mag2() >= MIN_MAG2).then_some((a, b))
}

/// `on_tone` with the tone of `b` at MIN_MAG2 or above too.
fn pair(a: Option<Bin>, b: Option<Bin>) -> Option<(Bin, Bin)> {
    on_tone(a, b).filter(|(_, b)| b.mag2() >= MIN_MAG2)
}

/// Gain of CH2 over CH1 (milli-dB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gain {
    Measured(i32),
    /// CH2 holds less than the smallest tone that counts (`MIN_MAG2`): the gain is at most this.
    AtMost(i32),
}

impl Gain {
    /// The gain itself; None = only a bound is known.
    pub fn measured(self) -> Option<i32> {
        match self {
            Gain::Measured(mdb) => Some(mdb),
            Gain::AtMost(_) => None,
        }
    }
}

/// Gain of CH2 over CH1: 20 log10(|X2| scale2 / (|X1| scale1)), `scale` = uV per code of each
/// channel; for a CH2 below the tone floor the same with the floor as |X2|. None = no tone on CH1
/// or no pair of bins.
pub fn gain(ch1: Option<Bin>, ch2: Option<Bin>, scale: [u64; 2]) -> Option<Gain> {
    let (a, b) = on_tone(ch1, ch2)?;
    // 20 log10(r) = 10 log10(r^2): the squares, no square root scale = V/div (up to 1e7 uV) x probe
    // (up to 1000) = 1e10: past u32, so no u32 clamp; the scale ratio first (f32)
    let [ka, kb] = scale.map(|k| k.max(1) as f32);
    let kr = kb / ka;
    let ratio2 = (b.mag2().max(MIN_MAG2) / a.mag2()) * (kr * kr);
    let mdb = libm::roundf(10.0 * core::f32::consts::LOG10_E * libm::logf(ratio2) * 1000.0) as i32;
    Some(if b.mag2() >= MIN_MAG2 { Gain::Measured(mdb) } else { Gain::AtMost(mdb) })
}

/// Phase of CH2 relative to CH1 in milli-degrees, (-180000, 180000]: arg(X2 conj X1); positive =
/// CH2 leads.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn phase_mdeg(ch1: Option<Bin>, ch2: Option<Bin>) -> Option<i32> {
    let (a, b) = pair(ch1, ch2)?;
    // conj of X1 times X2 in f32 (the products of two i64 sums overflow i64)
    let (ar, ai, br, bi) = (a.re as f32, a.im as f32, b.re as f32, b.im as f32);
    let (re, im) = (br * ar + bi * ai, bi * ar - br * ai);
    let mdeg = libm::roundf(libm::atan2f(im, re) * (180_000.0 / core::f32::consts::PI)) as i32;
    Some(if mdeg <= -180_000 { mdeg + 360_000 } else { mdeg })
}

/// CH1 -> CH2 delay in ps at the tone `f_uhz`: the phase lag of CH2 as time, -phase / (360 f),
/// within half a period (positive = CH2 later).
pub fn delay_ps(ch1: Option<Bin>, ch2: Option<Bin>, f_uhz: u64) -> Option<i64> {
    let mdeg = phase_mdeg(ch1, ch2)?;
    if f_uhz == 0 {
        return None;
    }
    // t = -mdeg / 360000 / f; ps = 1e12 t = -mdeg 1e15 / (360 f_uHz) = -mdeg 2.5e13 / (9 f_uHz):
    // |mdeg| <= 180000 keeps the product under 4.5e18 (i64 fits), f_uHz exact
    let f_uhz = i64::try_from(f_uhz).ok()?;
    Some(-i64::from(mdeg) * 25_000_000_000_000 / (9 * f_uhz))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_mdb(ch1: Option<Bin>, ch2: Option<Bin>, scale: [u64; 2]) -> Option<i32> {
        gain(ch1, ch2, scale)?.measured()
    }

    /// Codes of A cos(2 pi f n / rate + phi) + dc + a small deterministic noise (+-`noise` codes),
    /// as FIFO pops.
    fn sine(
        n: usize,
        f_hz: f64,
        rate: f64,
        amp: f64,
        phi_deg: f64,
        dc: f64,
        noise: i32,
    ) -> Vec<u16> {
        let mut seed = 12345u32;
        (0..n)
            .map(|k| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let nz = if noise > 0 { (seed >> 16) as i32 % (2 * noise + 1) - noise } else { 0 };
                let v = amp
                    * (2.0 * core::f64::consts::PI * f_hz * k as f64 / rate + phi_deg.to_radians())
                        .cos()
                    + dc;
                u16::from((v.round() as i32 + nz).clamp(-128, 127) as i8 as u8)
            })
            .collect()
    }

    fn bin(pops: &[u16], f_hz: f64, rate: f64) -> Option<Bin> {
        let cfg = Cfg::of((f_hz * 1e6) as u64, (rate * 1e3) as u64, pops.len() as u32)?;
        let mut a = Acc::new(cfg);
        // in uneven pieces, as the measure pops arrive
        for piece in pops.chunks(777) {
            a.add(piece);
        }
        let sum: i32 = pops.iter().map(|&p| i32::from(crate::meas_stream::code(p))).sum();
        a.finish(sum as f32 / pops.len() as f32)
    }

    /// Gain within 0.1 dB and phase within 1 degree over tones, record lengths, amplitudes, DC and
    /// noise.
    #[test]
    fn synthetic_sine_gain_and_phase() {
        let rate = 1.0e6;
        let cases = [
            // (n, f, amp1, amp2, phi2 - phi1, dc, noise)
            (600usize, 10_000.0, 100.0, 50.0, -45.0, 0.0, 0),
            (4096, 1_234.5, 90.0, 9.0, 30.0, 10.0, 1),
            (8192, 97_000.0, 100.0, 100.0, -170.0, -5.0, 2),
            (65535, 333.3, 60.0, 120.0, 90.0, 3.0, 2),
            (65535, 399_000.0, 100.0, 25.0, -90.0, 0.0, 1),
            (1000, 2_500.0, 100.0, 70.7, 179.0, 0.0, 0),
        ];
        for (n, f, a1, a2, dphi, dc, nz) in cases {
            let c1 = sine(n, f, rate, a1, 20.0, dc, nz);
            let c2 = sine(n, f, rate, a2, 20.0 + dphi, -dc, nz);
            let (b1, b2) = (bin(&c1, f, rate), bin(&c2, f, rate));
            let want_mdb = 20.0 * (a2 / a1).log10() * 1000.0;
            let g = gain_mdb(b1, b2, [1, 1]).unwrap();
            assert!(
                (f64::from(g) - want_mdb).abs() <= 100.0,
                "n {n} f {f}: gain {g} mdB, want {want_mdb:.0}"
            );
            let p = phase_mdeg(b1, b2).unwrap();
            let mut err = (f64::from(p) - dphi * 1000.0).rem_euclid(360_000.0);
            if err > 180_000.0 {
                err -= 360_000.0;
            }
            assert!(err.abs() <= 1000.0, "n {n} f {f}: phase {p} mdeg, want {dphi}");
        }
    }

    /// The channel scales enter the ratio: CH2 at 2x the V/div of CH1 with the same codes reads
    /// +6.02 dB.
    #[test]
    fn scales_and_delay() {
        let (rate, f) = (1.0e6, 1_000.0);
        let c1 = sine(8192, f, rate, 100.0, 0.0, 0.0, 0);
        let c2 = sine(8192, f, rate, 100.0, -45.0, 0.0, 0);
        let (b1, b2) = (bin(&c1, f, rate), bin(&c2, f, rate));
        let g = gain_mdb(b1, b2, [40_000, 80_000]).unwrap();
        assert!((g - 6021).abs() <= 100, "{g}");
        // -45 deg at 1 kHz = CH2 125 us later
        let d = delay_ps(b1, b2, 1_000_000_000).unwrap();
        assert!((d - 125_000_000).abs() <= 125_000_000 / 45, "{d}");
    }

    /// Scales past u32 (10 V/div x probe 1000 = 1e10 uV per div) enter the ratio unclamped: the
    /// same codes at 1e10 against 1e6 uV (1 V/div x 1) read +80 dB on CH2, -80 dB on CH1; 5 V/div x
    /// 1000 against 1 V/div x 1 = +73.98 dB.
    #[test]
    fn scales_past_u32() {
        let (rate, f) = (1.0e6, 1_000.0);
        let c = sine(8192, f, rate, 100.0, 0.0, 0.0, 0);
        let (b1, b2) = (bin(&c, f, rate), bin(&c, f, rate));
        let g = gain_mdb(b1, b2, [1_000_000, 10_000_000_000]).unwrap();
        assert!((g - 80_000).abs() <= 100, "CH2 10 V/div x 1000: {g}");
        let g = gain_mdb(b1, b2, [10_000_000_000, 1_000_000]).unwrap();
        assert!((g + 80_000).abs() <= 100, "CH1 10 V/div x 1000: {g}");
        let g = gain_mdb(b1, b2, [1_000_000, 5_000_000_000]).unwrap();
        assert!((g - 73_979).abs() <= 100, "5 V/div x 1000: {g}");
        let g = gain_mdb(b1, b2, [10_000_000_000, 10_000_000_000]).unwrap();
        assert!(g.abs() <= 100, "equal scales: {g}");
    }

    /// No bin: too few periods, above 0.4 cycles / sample, a short read; no ratio from a flat lane
    /// or mixed tones.
    #[test]
    fn limits() {
        assert_eq!(
            Cfg::of(1_000_000, 1_000_000_000, 1000),
            None,
            "1 Hz at 1 MSa/s in 1000 samples: < 2 periods"
        );
        assert_eq!(Cfg::of(450_000_000_000, 1_000_000_000, 1000), None, "0.45 cycles / sample");
        let cfg = Cfg::of(10_000_000_000, 1_000_000_000, 600).unwrap();
        assert_eq!(cfg.len, 600, "6 whole periods of 100 samples");
        let mut a = Acc::new(cfg);
        a.add(&[0; 100]);
        assert_eq!(a.finish(0.0), None, "short read");
        a.add(&[0; 600]);
        let flat = a.finish(0.0);
        assert!(flat.is_some());
        let tone = bin(&sine(600, 10_000.0, 1.0e6, 100.0, 0.0, 0.0, 0), 10_000.0, 1.0e6);
        assert_eq!(gain_mdb(tone, flat, [1, 1]), None, "flat CH2");
        let other = bin(&sine(600, 20_000.0, 1.0e6, 100.0, 0.0, 0.0, 0), 20_000.0, 1.0e6);
        assert_eq!(phase_mdeg(tone, other), None, "two tones");
    }

    /// The tone floor sits at |X| = 4096 (Q15 codes per sample, `MIN_MAG2`; a tone of one code
    /// reads 16411): a bin just under it on either lane reads no gain or phase, one just over it on
    /// both does (a lower floor would show a value from noise).
    #[test]
    fn the_tone_floor_is_4096() {
        let step = core::num::NonZeroU32::new(1000).unwrap();
        let at = |re: i32| Some(Bin { re, im: 0, step });
        let (lo, hi) = (at(4095), at(4097));
        for (a, b, some) in [(lo, lo, false), (hi, lo, false), (lo, hi, false), (hi, hi, true)] {
            assert_eq!(gain_mdb(a, b, [1, 1]).is_some(), some, "{a:?} {b:?}");
            assert_eq!(phase_mdeg(a, b).is_some(), some, "{a:?} {b:?}");
        }
    }

    /// CH1 at 30 codes and CH2 at 0.1 code: the gain is at most that of a CH2 of 1/4 code, 20
    /// log10(0.25 / 30) = -41.6 dB, moved by the channel scales as a gain is; no bound without a
    /// tone on CH1.
    #[test]
    fn a_ch2_below_the_tone_floor_bounds_the_gain() {
        let step = core::num::NonZeroU32::new(1000).unwrap();
        let codes = |a: f64| Some(Bin { re: (a * 16384.0) as i32, im: 0, step });
        let at_most = |ch1, ch2, scale| match gain(ch1, ch2, scale) {
            Some(Gain::AtMost(mdb)) => mdb,
            other => panic!("{other:?}"),
        };
        let bound = at_most(codes(30.0), codes(0.1), [1, 1]);
        assert!((bound + 41_584).abs() <= 100, "{bound}");
        assert_eq!(at_most(codes(30.0), codes(0.0), [1, 1]), bound, "whatever CH2 reads");
        let bound = at_most(codes(30.0), codes(0.1), [10, 1]);
        assert!((bound + 61_584).abs() <= 100, "CH2 at a tenth of the volts per code: {bound}");
        assert_eq!(gain(codes(0.1), codes(0.1), [1, 1]), None);
        assert_eq!(gain(codes(30.0), None, [1, 1]), None);
    }

    /// A tone of one code on a DC level of 75 codes reads the gain and phase it has without the DC.
    #[test]
    fn a_small_tone_on_a_large_dc_keeps_gain_and_phase() {
        let rate = 1.0e6;
        for (n, f) in [
            (600usize, 10_100.0),
            (1500, 1_340.0),
            (1500, 2_345.0),
            (1500, 10_030.0),
            (1500, 97_300.0),
            (1500, 301_000.0),
            (4096, 1_234.5),
            (16384, 1_234.5),
        ] {
            for dc in [75.0, -75.0] {
                for amp in [1.0, 4.0, 25.0] {
                    let zero = bin(&sine(n, f, rate, amp, 20.0, 0.0, 0), f, rate);
                    let level = bin(&sine(n, f, rate, amp, 20.0, dc, 0), f, rate);
                    let g = gain_mdb(zero, level, [1, 1]).unwrap();
                    let p = phase_mdeg(zero, level).unwrap();
                    assert!(
                        g.abs() <= 20 && p.abs() <= 100,
                        "n {n} f {f} dc {dc} amp {amp}: {g} mdB {p} mdeg"
                    );
                }
            }
        }
    }
}
