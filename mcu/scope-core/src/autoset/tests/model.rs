//! The inputs AUTO is tested on: what a pass measures on them, and AUTO run to its end.

use super::*;

pub(super) fn sine(p2p: u8, mean_mc: i32, period_ps: Option<u64>) -> ChMeas {
    let half = (p2p / 2) as i8;
    ChMeas {
        level: LevelSample { p2p, top: half, base: -half, mean_milli_code: mean_mc },
        min: -half,
        period_ps,
        record_ps: period_ps,
        hidden: false,
    }
}

/// A clipping ADC view of a sine of `vpp_uv` around `dc_uv` at Setup `s` channel 0 (measure
/// levels saturate at the ADC rails, +119 / -120).
pub(super) fn adc_view(s: &Setup, dc_uv: i64, vpp_uv: i64, period_ps: u64) -> ChMeas {
    adc_view_rails(s, dc_uv, vpp_uv, period_ps, (-120, 119))
}

/// `adc_view` with the measure levels saturating at `rails` (low, high).
pub(super) fn adc_view_rails(
    s: &Setup,
    dc_uv: i64,
    vpp_uv: i64,
    period_ps: u64,
    rails: (i64, i64),
) -> ChMeas {
    let vdiv = i64::from(VDIV_UV[s.ch[0].range as usize]);
    let pos = i64::from(s.ch[0].pos);
    let raw = |uv: i64| (uv * i64::from(PX_PER_DIV) / vdiv + pos).clamp(rails.0, rails.1);
    let (top, base) = (raw(dc_uv + vpp_uv / 2), raw(dc_uv - vpp_uv / 2));
    let mean_raw = (top + base) / 2;
    let period_ps = (top - base >= i64::from(FLAT_CODES)).then_some(period_ps);
    ChMeas {
        level: LevelSample {
            p2p: (top - base) as u8,
            top: top as i8,
            base: base as i8,
            mean_milli_code: ((mean_raw - pos) * 1000) as i32,
        },
        min: base as i8,
        period_ps,
        record_ps: period_ps,
        hidden: false,
    }
}

/// The measure of a sine of `f_hz` and `vpp_uv` around GND on channel `ch` at Setup `s`.
pub(super) fn sine_meas(s: &Setup, ch: ChannelId, f_hz: f64, vpp_uv: f64) -> ChMeas {
    Input::sine(f_hz, vpp_uv).meas(s, ch)
}

/// Sigma in codes of the noise of the scope at `range`: the amplifier's at the small ranges, that
/// of the ADC at the others.
pub(super) fn noise_sigma(range: u8) -> f64 {
    const FROM_10_MV_DIV: [f64; 5] = [3.35, 1.7, 0.665, 0.38, 0.37];
    FROM_10_MV_DIV[usize::from(range.saturating_sub(RANGE_MIN)).min(FROM_10_MV_DIV.len() - 1)]
}

/// The next number of a xorshift generator.
pub(super) fn next(random: &mut u32) -> u32 {
    *random ^= *random << 13;
    *random ^= *random >> 17;
    *random ^= *random << 5;
    *random
}

/// Gaussian noise of sigma 1, cut off at 4.9: the sum of 8 even ones.
pub(super) fn gauss(random: &mut u32) -> f64 {
    let sum: u32 =
        [next(random), next(random)].iter().flat_map(|n| n.to_le_bytes()).map(u32::from).sum();
    (f64::from(sum) / 255.0 - 4.0) * 1.5f64.sqrt()
}

/// The noise on an input.
#[derive(Clone, Copy, Debug)]
pub(super) enum InputNoise {
    /// That of the scope, `noise_sigma` at each range.
    Scope,
    /// Codes peak to peak, the same at every range.
    Codes(u8),
}

/// What a channel's BNC carries.
#[derive(Clone, Copy, Debug)]
pub(super) struct Input {
    pub(super) hz: f64,
    pub(super) vpp_uv: f64,
    /// Pulses between GND and `vpp_uv`, else a sine around GND.
    pub(super) logic: bool,
    /// Part of the period a pulse is high.
    pub(super) duty: f64,
    pub(super) noise: InputNoise,
    /// Offset error in codes, above GND at every second range and below it at the others.
    pub(super) offset_codes: f64,
    /// Cycles before the first pass.
    pub(super) phase: f64,
    /// DC the signal rides on.
    pub(super) dc_uv: f64,
}

impl Input {
    pub(super) fn sine(hz: f64, vpp_uv: f64) -> Input {
        let (noise, offset_codes, dc_uv) = (InputNoise::Scope, 0.0, 0.0);
        let (logic, duty, phase) = (false, 0.5, 0.05);
        Input { hz, vpp_uv, logic, duty, noise, offset_codes, phase, dc_uv }
    }

    /// No signal.
    pub(super) fn open() -> Input {
        Input::sine(0.0, 0.0)
    }

    /// The input `ms` later.
    pub(super) fn after(self, ms: u32) -> Input {
        Input { phase: (self.phase + self.hz * f64::from(ms) / 1000.0).fract(), ..self }
    }

    /// Its measure on channel `ch` at Setup `s`: the record sampled at the rate of `s`, and the
    /// FPGA counter (full-rate edges in a 2^23-clock window, none below 16 codes or for a
    /// period above 2^26 clocks). Noise alone from 16 codes on counts as 20 MHz. On a signal,
    /// noise taller than the counter's thresholds are apart (p2p / 4) adds edges: at 10 mV/div
    /// a 1 kHz sine of 10 mVpp reads 28 to 42 us with 22 codes of noise and 217 us with 15, one
    /// of 15 mVpp 282 us to 1 ms.
    pub(super) fn meas(&self, s: &Setup, ch: ChannelId) -> ChMeas {
        use crate::meas_stream::{LevelHistogram, Thresholds, Timing};
        let c = s.ch[ch.index()];
        let code_uv = f64::from(VDIV_UV[c.range as usize]) / f64::from(PX_PER_DIV);
        let amp = self.vpp_uv / 2.0 / code_uv;
        let side = if c.range % 2 == 0 { 1.0 } else { -1.0 };
        let gnd = side * self.offset_codes + f64::from(c.pos) + self.dc_uv / code_uv;
        let step = self.hz * 1000.0 / s.acq().derive().rate_milli_sps() as f64;
        // other noise in every record
        let place = s.tb.ns() as u32 ^ (u32::from(c.range) << 8) ^ (ch.index() as u32 + 1);
        let mut random = (0x2F6E_2B1D ^ place ^ (self.phase.to_bits() >> 20) as u32).max(1);
        let mut noise = || match self.noise {
            InputNoise::Scope => noise_sigma(c.range) * gauss(&mut random),
            InputNoise::Codes(n) => {
                f64::from(next(&mut random) % (u32::from(n) + 1)) - f64::from(n / 2)
            }
        };
        let low = (core::f64::consts::PI * self.duty).cos();
        let mut code = |n: u32| {
            let sine = (core::f64::consts::TAU * (step * f64::from(n) + self.phase)).sin();
            let wave = if self.logic { 1.0 + (sine - low).signum() } else { sine };
            (amp * wave + gnd + noise()).round().clamp(-120.0, 119.0)
        };
        let pops: std::vec::Vec<u16> =
            (0..s.depth.samples()).map(|n| code(n) as i16 as u16).collect();
        let mut l = LevelHistogram::default();
        l.add(&pops);
        let l = l.finish().unwrap();
        let t = Thresholds::of(&l).map(|lv| {
            let mut t = Timing::new(lv);
            t.add(&crate::meas_stream::kept_codes(&pops));
            t.finish()
        });
        // peak to peak in a record
        let noise = match self.noise {
            InputNoise::Scope => 6.8 * noise_sigma(c.range),
            InputNoise::Codes(n) => f64::from(n),
        };
        let beyond = (noise / ((2.0 * amp + noise) / 4.0) - 1.0).max(0.0);
        let (swing, hz) =
            if amp == 0.0 { (noise, 20e6) } else { (2.0 * amp, self.hz + 45e3 * beyond.powi(4)) };
        let events = if swing >= 16.0 && hz * f64::from(1u32 << 26) >= 125e6 {
            (f64::from(1u32 << 23) / 125e6 * hz).max(1.0) as u32
        } else {
            0
        };
        let ticks = if events > 0 { (f64::from(events) * 125e6 / hz) as u32 } else { 0 };
        let stats = crate::measure::StatsRaw { events, ticks };
        ch_meas(&crate::measure::Update::of(Some(l), t, None, stats).unwrap(), s, ch)
    }
}

/// AUTO on sines (Hz, uVpp per channel; 0 Hz = channel off) from timebase `tb`: the final Setup
/// and the passes.
pub(super) fn auto_on(tb: Tb, sig: [(f64, f64); 2]) -> (Setup, u8) {
    let mut user = Setup { tb, ..Setup::default() };
    for c in 0..2 {
        user.ch[c].on = sig[c].0 > 0.0;
    }
    let (n, passes, _) = auto_from(&user, sig);
    (n, passes)
}

/// AUTO on sines (Hz, uVpp per channel) from the user's setup: the final Setup, the passes and
/// the ms they wait for their measures.
pub(super) fn auto_from(user: &Setup, sig: [(f64, f64); 2]) -> (Setup, u8, u32) {
    auto_with(user, sig.map(|(hz, vpp_uv)| Input::sine(hz, vpp_uv)))
}

/// AUTO on `inputs` from the user's setup, as `auto_from`.
pub(super) fn auto_with(user: &Setup, inputs: [Input; 2]) -> (Setup, u8, u32) {
    auto_run(user, |s, ms| {
        ChannelId::each(|ch| {
            let c = ch.index();
            s.ch[c].on.then(|| inputs[c].after(ms).meas(s, ch))
        })
    })
}

/// AUTO from the user's setup on what `meas` gives for a Setup and the ms since the start: the
/// final Setup, the passes and the ms.
pub(super) fn auto_run(
    user: &Setup,
    mut meas: impl FnMut(&Setup, u32) -> [Option<ChMeas>; 2],
) -> (Setup, u8, u32) {
    let mut a = Autoset::new();
    let mut s = Autoset::begin(user);
    let mut ms = 0;
    loop {
        ms += a.pass_ms(&s);
        let m = meas(&s, ms);
        match a.step(&s, m) {
            Step::Again(n) => s = n,
            Step::Done(n) => return (n, a.pass, ms),
        }
    }
}

/// Range index of a V/div in uV.
pub(super) fn range_of(uv: u32) -> u8 {
    VDIV_UV.iter().position(|&v| v == uv).expect("a V/div of the table") as u8
}

/// Whether `n` shows signals between the levels `uv` (lowest, highest) complete, CH1 1 division
/// or more above CH2, with the trigger level on the source.
pub(super) fn shown_apart(n: &Setup, uv: [(f64, f64); 2]) -> bool {
    let [ch1, ch2] = [0, 1].map(|c| {
        let code_uv = f64::from(vdiv_uv(n.ch[c].range)) / f64::from(PX_PER_DIV);
        [uv[c].0, uv[c].1].map(|v| v / code_uv + f64::from(n.ch[c].pos))
    });
    let c = n.trig_source.index();
    let level = f64::from(n.ch[c].pos + n.trig_level_px);
    let on_source = [ch1, ch2][c][0] < level && level < [ch1, ch2][c][1];
    ch1[1] <= 100.0 && ch1[0] - ch2[1] >= 25.0 && ch2[0] >= -100.0 && on_source
}

/// How far (codes) both thresholds of the edge trigger of `s` lie inside a signal between the
/// levels `uv` (lowest, highest): the nearer one. Negative: no edge of it passes both.
pub(super) fn trigger_margin(s: &Setup, uv: (f64, f64)) -> f64 {
    let c = s.ch[s.trig_source.index()];
    let code = |v: f64| v * f64::from(PX_PER_DIV) / f64::from(vdiv_uv(c.range)) + f64::from(c.pos);
    let [hi, lo] = s.trig().levels_within(s.trig_source, 127, 0).map(f64::from);
    (code(uv.1) - hi).min(lo - code(uv.0))
}

/// Whether the edge trigger of `s` fires on a signal between the levels `uv` (lowest, highest); the
/// rounding of the level may take a code, less than the noise adds.
pub(super) fn triggers(s: &Setup, uv: (f64, f64)) -> bool {
    trigger_margin(s, uv) > -1.0
}

/// Whether the edge trigger of `s`, that follows the height of the records, fires on `inputs`: both
/// thresholds are levels that the record of the source shows, its noise included.
pub(super) fn fires_in_record(s: &Setup, inputs: [Input; 2]) -> bool {
    let src = s.trig_source;
    let cm = inputs[src.index()].meas(s, src);
    let range = s.ch[src.index()].range;
    let seen = crate::acq::RecordHeight { range, codes: cm.level.p2p, clipped: false };
    let height = crate::acq::Height::after(None, seen, false);
    let [hi, lo] = s.trig_at([height; 2]).levels_within(src, 127, 0);
    let min = i16::from(cm.min);
    min <= lo && hi <= min + i16::from(cm.level.p2p)
}

/// The user's setup with the channels of `on` at `uv` V/div and timebase `tb`.
pub(super) fn user_at(uv: u32, tb: Tb, on: [bool; 2]) -> Setup {
    let mut user = Setup { tb, ..Setup::default() };
    for c in 0..2 {
        (user.ch[c].on, user.ch[c].range) = (on[c], range_of(uv));
    }
    user
}
