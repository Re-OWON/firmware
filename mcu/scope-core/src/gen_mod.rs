//! Generator modulation: the settings (`GenMod`, `ModMode`, their limits) and their pure integer maths: sweep / AM / FM steps
//! from the time position (`mod_step`), the frequencies a mode reaches (`mod_reach`, the amplitude limit of `gen_settings`),
//! the burst register values (`burst_regs`). Their bus writes are `fpgamap::gen`; the carrier model (record, tables) is `gen`.

use core::num::NonZeroU16;

use crate::gen::{
    DAC_HZ, Gen, GenCal, MAX_UHZ, MID, MIN_UHZ, PHASE_BITS, Shape, TABLE_LEN, phase_step, sample,
};

/// Modulation mode of the generator (MCU-side sweep / AM / FM, FPGA-side burst).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ModMode {
    Off = 0,
    Sweep = 1,
    Am = 2,
    Fm = 3,
    Burst = 4,
}

impl ModMode {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// The firmware moves the gain or the phase step while the generator runs (Sweep, AM, FM).
    pub fn stepped(self) -> bool {
        matches!(self, ModMode::Sweep | ModMode::Am | ModMode::Fm)
    }

    pub const ALL: [ModMode; 5] =
        [ModMode::Off, ModMode::Sweep, ModMode::Am, ModMode::Fm, ModMode::Burst];
    pub fn name(self) -> &'static str {
        match self {
            ModMode::Off => "Off",
            ModMode::Sweep => "Sweep",
            ModMode::Am => "AM",
            ModMode::Fm => "FM",
            ModMode::Burst => "Burst",
        }
    }
}

/// `GenMod::flags` bit 0: logarithmic sweep spacing (clear = linear).
const MOD_LOG: u8 = 1;
/// `GenMod::flags` bit 1: burst is started by hand (`*TRG`), not by the period timer.
const MOD_MANUAL: u8 = 2;

/// Modulating frequency limits for AM / FM in 0.1 Hz (0.1 Hz .. 10.0 Hz: the pass rate is the limit).
pub const RATE_DHZ_MIN: u16 = 1;
pub const RATE_DHZ_MAX: u16 = 100;
/// AM depth in 0.1 % (0 ..= 1000 = 0.0 % ..= 100.0 %).
pub const DEPTH_MAX: u16 = 1000;
/// Sweep time limits in ms (>= 100 ms: the pass rate is the limit).
pub const SWEEP_MS_MIN: u32 = 100;
pub const SWEEP_MS_MAX: u32 = 100_000;
/// Longest burst period (us): 2^32 - 1 DAC clocks at 125 MHz.
pub const BURST_US_MAX: u32 = (u32::MAX as u64 / (DAC_HZ / 1_000_000)) as u32;
/// Highest sweep stop / FM deviation frequency (Hz): the sine maximum.
pub const F2_HZ_MAX: u32 = 30_000_000;

/// Modulation settings (20 B, volatile like the other generator settings: RAM only, in no settings file).
/// Every field is written only by its clamping setter (`mod_step` / `burst_regs` clamp no more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenMod {
    mode: ModMode,
    /// `MOD_LOG`, `MOD_MANUAL` and the noise level (`noise`).
    flags: u8,
    /// AM depth, 0.1 % steps (500 = 50.0 %).
    depth: u16,
    /// Burst cycles per burst.
    count: u16,
    /// AM / FM modulating rate, 0.1 Hz steps (10 = 1.0 Hz).
    rate_dhz: u16,
    /// Sweep time in ms (the sweep engine input, `mod_step`).
    sweep_ms: u32,
    /// Burst period in us (the FPGA burst period register, `burst_regs`).
    burst_us: u32,
    /// Sweep stop frequency, or the FM peak deviation (Hz).
    f2_hz: u32,
}

/// Highest noise level (gen_mode [5:3]).
pub const NOISE_MAX: u8 = 7;
const NOISE_SHIFT: u32 = 2;

impl GenMod {
    pub const fn new() -> GenMod {
        GenMod {
            mode: ModMode::Off,
            flags: 0,
            depth: 500,
            count: 1,
            rate_dhz: 10,
            sweep_ms: 1000,
            burst_us: 1_000_000,
            f2_hz: 10_000,
        }
    }
    pub fn mode(&self) -> ModMode {
        self.mode
    }
    /// The mode alone (the settings' own way in is `GenSettings::set_mod_mode`: DC, the level
    /// limit).
    pub fn set_mode(&mut self, mode: ModMode) {
        self.mode = mode;
    }
    pub fn depth(&self) -> u16 {
        self.depth
    }
    pub fn count(&self) -> u16 {
        self.count
    }
    pub fn f2_hz(&self) -> u32 {
        self.f2_hz
    }
    /// Generator noise level 0..=`NOISE_MAX` (0 = off; gen_mode noise_lvl), kept in `flags` bits 2..=4 (no new field in
    /// the settings). Rides on every gen_mode write (`burst_regs`, `fpgamap::gen::mod_hw`), any modulation mode;
    /// runtime only, like the other generator settings.
    #[inline(always)]
    pub fn noise(&self) -> u8 {
        (self.flags >> NOISE_SHIFT) & NOISE_MAX
    }
    #[inline(always)]
    pub fn set_noise(&mut self, k: i32) {
        self.flags = self.flags & !(NOISE_MAX << NOISE_SHIFT)
            | (k.clamp(0, i32::from(NOISE_MAX)) as u8) << NOISE_SHIFT;
    }
    pub fn log(&self) -> bool {
        self.flags & MOD_LOG != 0
    }
    pub fn manual(&self) -> bool {
        self.flags & MOD_MANUAL != 0
    }
    pub fn set_log(&mut self, on: bool) {
        self.flags = if on { self.flags | MOD_LOG } else { self.flags & !MOD_LOG };
    }
    pub fn set_manual(&mut self, on: bool) {
        self.flags = if on { self.flags | MOD_MANUAL } else { self.flags & !MOD_MANUAL };
    }
    pub fn set_depth(&mut self, permille: u32) {
        self.depth = permille.min(u32::from(DEPTH_MAX)) as u16;
    }
    pub fn rate_dhz(&self) -> u16 {
        self.rate_dhz
    }
    pub fn set_rate_dhz(&mut self, dhz: u32) {
        self.rate_dhz = dhz.clamp(u32::from(RATE_DHZ_MIN), u32::from(RATE_DHZ_MAX)) as u16;
    }
    /// Burst cycles 1..=`burst_max_count(f_uhz)`; the burst period follows UP to the new minimum at `f_uhz` (more cycles need
    /// a longer period; as a Cycles step on the screen does), in every mode (the period is its own field).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set_count(&mut self, n: u32, f_uhz: u64) {
        self.count = n.clamp(1, u32::from(burst_max_count(f_uhz))) as u16;
        self.set_burst_period_us(self.burst_us, f_uhz);
    }
    /// Cuts the count to what the carrier `f_uhz` allows, then lifts the period to the new minimum.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn fit_to_carrier(&mut self, f_uhz: u64) {
        self.set_count(u32::from(self.count), f_uhz);
    }
    /// Sweep stop frequency / FM deviation, 1 Hz ..= 30 MHz (mod_step clamps again to the carrier's range).
    pub fn set_f2_hz(&mut self, hz: u32) {
        self.f2_hz = hz.clamp(1, F2_HZ_MAX);
    }
    pub fn sweep_time_ms(&self) -> u32 {
        self.sweep_ms
    }
    pub fn set_sweep_time_ms(&mut self, ms: u32) {
        self.sweep_ms = ms.clamp(SWEEP_MS_MIN, SWEEP_MS_MAX);
    }
    pub fn burst_period_us(&self) -> u32 {
        self.burst_us
    }
    /// Burst period in us, clamped to [shortest for `count` cycles at `f_uhz` (+1 clock), BURST_US_MAX].
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set_burst_period_us(&mut self, us: u32, f_uhz: u64) {
        self.burst_us = us.max(self.burst_min_us(f_uhz)).min(BURST_US_MAX);
    }
    /// Shortest period (us, rounded up) that holds `count` cycles at `f_uhz` plus one clock.
    pub fn burst_min_us(&self, f_uhz: u64) -> u32 {
        let clocks = burst_min_clocks(self.count, f_uhz);
        let per_us = DAC_HZ / 1_000_000;
        (clocks.div_ceil(per_us)).min(u64::from(u32::MAX)) as u32
    }
    /// Largest FM deviation (Hz) that keeps fc - dev >= MIN_UHZ and fc + dev <= max_uhz (`fm_deviation` of F2_HZ_MAX).
    pub fn dev_limit_hz(fc_uhz: u64, max_uhz: u64) -> u32 {
        (fm_deviation(F2_HZ_MAX, fc_uhz.clamp(MIN_UHZ, max_uhz), max_uhz) / 1_000_000) as u32
    }
}

impl Default for GenMod {
    fn default() -> Self {
        GenMod::new()
    }
}

/// One value of the modulation (a screen row edits it, a SCPI node addresses it); `Field` is the
/// carrier's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModField {
    /// Sweep stop frequency (Hz).
    Stop,
    /// Sweep time (ms).
    Time,
    /// AM depth (0.1 %).
    Depth,
    /// AM / FM rate (0.1 Hz).
    Rate,
    /// FM peak deviation (Hz).
    Dev,
    /// Burst cycles.
    Cycles,
    /// Burst period (us).
    Period,
}

impl ModField {
    pub fn label(self) -> &'static str {
        match self {
            ModField::Stop => "Stop",
            ModField::Time => "Time",
            ModField::Depth => "Depth",
            ModField::Rate => "Rate",
            ModField::Dev => "Deviation",
            ModField::Cycles => "Cycles",
            ModField::Period => "Period",
        }
    }
}

impl GenMod {
    /// Field value in its unit.
    pub fn get(&self, f: ModField) -> i64 {
        i64::from(match f {
            ModField::Stop | ModField::Dev => self.f2_hz,
            ModField::Time => self.sweep_ms,
            ModField::Depth => u32::from(self.depth),
            ModField::Rate => u32::from(self.rate_dhz),
            ModField::Cycles => u32::from(self.count),
            ModField::Period => self.burst_us,
        })
    }

    /// Set a field, clamped to its limits at the carrier `f_uhz`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set(&mut self, f: ModField, v: i64, f_uhz: u64) {
        // no field reaches below 0 or past 32 bits
        let v = v.clamp(0, i64::from(u32::MAX)) as u32;
        match f {
            ModField::Stop | ModField::Dev => self.set_f2_hz(v),
            ModField::Time => self.set_sweep_time_ms(v),
            ModField::Depth => self.set_depth(v),
            ModField::Rate => self.set_rate_dhz(v),
            // More cycles lengthen the shortest period (the count setter reclamps it).
            ModField::Cycles => self.set_count(v, f_uhz),
            ModField::Period => self.set_burst_period_us(v, f_uhz),
        }
    }
}

/// Sweep stop frequency (uHz) of a setting: `m.f2_hz` kept inside the shape's range.
fn sweep_stop(m: &GenMod, max_uhz: u64) -> u64 {
    (u64::from(m.f2_hz) * 1_000_000).clamp(MIN_UHZ, max_uhz)
}

/// FM peak deviation (uHz) at the carrier fc (inside the shape's range): `dev_hz` kept inside that range around fc.
fn fm_deviation(dev_hz: u32, fc_uhz: u64, max_uhz: u64) -> u64 {
    (u64::from(dev_hz) * 1_000_000).min((fc_uhz - MIN_UHZ).min(max_uhz - fc_uhz))
}

/// The frequencies (uHz, lo..=hi) the modulation reaches around the (clamped) carrier fc of a shape with `max_uhz`:
/// Sweep fc..f2, FM fc -/+ deviation, the other modes the carrier only (AM scales the carrier gain down).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_reach(fc_uhz: u64, max_uhz: u64, m: &GenMod) -> (u64, u64) {
    let fc = fc_uhz.clamp(MIN_UHZ, max_uhz);
    match m.mode {
        ModMode::Sweep => {
            let f2 = sweep_stop(m, max_uhz);
            (fc.min(f2), fc.max(f2))
        }
        ModMode::Fm => {
            let dev = fm_deviation(m.f2_hz, fc, max_uhz);
            (fc - dev, fc + dev)
        }
        ModMode::Off | ModMode::Burst | ModMode::Am => (fc, fc),
    }
}

/// Open-circuit amplitude (mV) of the setting for the modulation `m` (`gen::regs` takes the carrier only): the limit is
/// the minimum over the frequencies the mode reaches (`mod_reach`), so the Sweep / FM gain never clamps at the far end and
/// the amplitude stays constant for the whole mode. `GenSettings` applies the same limit to the level when the mode, f2 or
/// the carrier changes, so `regs` of its `gen()` is already inside it.
/// It depends on the settings and the record only, not on the time: `mod_step` takes it as `amp_mv`.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_amplitude(cal: &GenCal, g: &Gen, m: &GenMod) -> NonZeroU16 {
    let (lo, hi) = mod_reach(g.f_uhz, g.shape.max_uhz(), m);
    let limit = cal.flat_limit().max_mv_in(lo, hi); // the range holds the carrier
    let mv = g.load.open_circuit(i64::from(g.ampl_mv)).min(i64::from(limit));
    // the limit is at most the record's, a u16
    NonZeroU16::new(mv.max(1) as u16).unwrap_or(NonZeroU16::MIN)
}

/// Shortest burst period in DAC clocks for `count` cycles at f_uhz, plus one clock.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn burst_min_clocks(count: u16, f_uhz: u64) -> u64 {
    let f = f_uhz.clamp(MIN_UHZ, MAX_UHZ);
    let n = u64::from(count.max(1));
    let step = phase_step(f).max(1);
    // The larger of the nominal N x 125 MHz / f and the count at the rounded phase step.
    ((n << PHASE_BITS).div_ceil(step))
        .max((u128::from(n) * u128::from(DAC_HZ) * 1_000_000).div_ceil(u128::from(f)) as u64)
        + 1
}

/// Largest burst count (1..=65535) whose period, `burst_min_clocks`, fits `BURST_US_MAX` at `f_uhz`: the period register
/// holds 32 bits, so more cycles would cut the period below the burst and the repeat would not be the one shown. One cycle
/// is always allowed (below about 0.03 Hz even it is longer than the register).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn burst_max_count(f_uhz: u64) -> u16 {
    let max_clocks = u64::from(BURST_US_MAX) * (DAC_HZ / 1_000_000);
    let (mut lo, mut hi) = (1u16, u16::MAX);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if burst_min_clocks(mid, f_uhz) <= max_clocks {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// gen_mode bits: burst on, manual trigger.
pub const GEN_MODE_BURST: u16 = regs::gen_mode::pack(1, 0, 0);
pub const GEN_MODE_MANUAL: u16 = regs::gen_mode::pack(0, 1, 0);

/// One modulation step: the phase step (GEN_PHASE value) and the gain word to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModStep {
    pub phase: u64,
    pub gain: u16,
}

/// Burst register values (gen_mode, gen_burst_count, gen_burst_period lo / hi).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstRegs {
    pub mode: u16,
    pub count: u16,
    /// The register value: the burst period in DAC clocks minus 1 (the only place that subtracts is
    /// `burst_regs`, the bus writes of `fpgamap::gen` take it as it is).
    pub period: u32,
}

/// Position in a repeating period (ms): (now - t0) mod period; the wrapping difference survives a wrap of now_ms.
pub fn mod_pos(now_ms: u32, t0_ms: u32, period_ms: u32) -> u32 {
    now_ms.wrapping_sub(t0_ms).checked_rem(period_ms).unwrap_or(0)
}

/// Period (ms) of the modulating wave of AM / FM at `rate_dhz` (0.1 Hz units, 1..=100 as `GenMod::set_rate_dhz` stores it).
pub fn mod_rate_period_ms(rate_dhz: u16) -> u32 {
    10_000 / u32::from(rate_dhz)
}

/// Fixed-point one of the modulating wave s: sample(Sine) - MID spans -8191..=8191.
const S_ONE: i64 = 8191;
const FRAC_BITS: u32 = 24;

/// 2^(k/16) in Q16, k = 0..=16.
/// `static` for the same reason as `gen` FLAT_HZ (cold-zone placement by the scope_core7gen_mod8POW2_Q16 rodata glob).
static POW2_Q16: [u32; 17] = [
    65536, 68438, 71468, 74632, 77936, 81386, 84990, 88752, 92682, 96785, 101070, 105545, 110218,
    115098, 120194, 125515, 131072,
];

/// The modulating wave s in -S_ONE..=S_ONE at pos of period.
fn mod_wave(pos: u32, period: u32) -> i64 {
    let idx = (u64::from(pos) * TABLE_LEN as u64 / u64::from(period.max(1))) as usize;
    (i64::from(sample(Shape::Sine, 0, idx)) - i64::from(MID)).clamp(-S_ONE, S_ONE)
}

/// log2(f) in Q16 (f >= 1): integer part from the leading bit, fraction by the inverse of the 16-segment table.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn log2_q16(f: u64) -> i64 {
    let f = f.max(1);
    let int = 63 - f.leading_zeros();
    let mant = if int >= 16 { f >> (int - 16) } else { f << (16 - int) } as u32;
    let k = (0..16).rev().find(|&k| POW2_Q16[k] <= mant).unwrap_or(0);
    let (lo, hi) = (POW2_Q16[k], POW2_Q16[k + 1]);
    let part = u64::from(mant - lo) * 4096 / u64::from(hi - lo);
    (i64::from(int) << 16) + (k as i64) * 4096 + part as i64
}

/// f1 x 2^(y / 65536) with the 16-entry table and linear interpolation (y signed Q16).
fn mul_pow2_q16(f1: u64, y: i64) -> u64 {
    let int = (y >> 16).clamp(-62, 62);
    let fr = (y & 0xFFFF) as u32;
    let (k, w) = ((fr >> 12) as usize, fr & 0xFFF);
    let (lo, hi) = (POW2_Q16[k], POW2_Q16[k + 1]);
    let t = u64::from(lo) + ((u64::from(hi - lo) * u64::from(w)) >> 12);
    let f = (f1 * t) >> 16;
    if int >= 0 { f << int } else { f >> -int }
}

/// Frequency (uHz) of a sweep at fraction frac (Q24 format) of its period, between the clamped ends
/// f1 and f2.
fn sweep_f(m: &GenMod, f1: u64, f2: u64, frac: u64) -> u64 {
    let f = if m.log() {
        let r = log2_q16(f2) - log2_q16(f1);
        mul_pow2_q16(f1, (r * frac as i64) >> FRAC_BITS)
    } else {
        let d = f2 as i64 - f1 as i64;
        (f1 as i64 + ((d * (frac >> 8) as i64) >> (FRAC_BITS - 8))) as u64
    };
    f.clamp(f1.min(f2), f1.max(f2))
}

/// Phase step and gain for the modulation at time now (pure function of the position in the period).
/// Off and Burst return the carrier values of `regs`. Sweep: g.f_uhz -> m.f2_hz (linear or log), gain from the flatness
/// line at the instantaneous frequency. AM: gain = carrier x (1 + d s) / (1 + d), the peak is the set amplitude.
/// FM: phase = carrier + deviation x s (m.f2_hz = deviation, kept inside the shape's range).
/// `amp_mv` = `mod_amplitude` of the same settings.
// Out of line: one call per pass from the fw modulation step (inlined there it cost about 5 KB of flash).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_step(
    cal: &GenCal,
    g: &Gen,
    m: &GenMod,
    amp_mv: NonZeroU16,
    now_ms: u32,
    t0_ms: u32,
) -> ModStep {
    let max = g.shape.max_uhz();
    let fc = g.f_clamped();
    let a = u32::from(amp_mv.get());
    let carrier = ModStep { phase: phase_step(fc), gain: cal.gain(a, fc) };
    match m.mode {
        ModMode::Off | ModMode::Burst => carrier,
        ModMode::Sweep => {
            let period = m.sweep_ms;
            let pos = mod_pos(now_ms, t0_ms, period);
            let frac = (u64::from(pos) << FRAC_BITS) / u64::from(period);
            let f2 = sweep_stop(m, max);
            let f = sweep_f(m, fc, f2, frac);
            if m.log() {
                ModStep { phase: phase_step(f), gain: cal.gain(a, f) }
            } else {
                let (p1, p2) = (phase_step(fc) as i64, phase_step(f2) as i64);
                let p = p1 + (((p2 - p1) * frac as i64) >> FRAC_BITS);
                ModStep { phase: p as u64, gain: cal.gain(a, f) }
            }
        }
        ModMode::Am => {
            let period = mod_rate_period_ms(m.rate_dhz());
            let s = mod_wave(mod_pos(now_ms, t0_ms, period), period);
            let d = i64::from(m.depth.min(DEPTH_MAX));
            let den = (1000 + d) * S_ONE;
            let num = i64::from(carrier.gain) * (1000 * S_ONE + d * s);
            ModStep { phase: carrier.phase, gain: ((num + den / 2) / den).clamp(0, 0xFFFF) as u16 }
        }
        ModMode::Fm => {
            let period = mod_rate_period_ms(m.rate_dhz());
            let s = mod_wave(mod_pos(now_ms, t0_ms, period), period);
            let dev = fm_deviation(m.f2_hz, fc, max);
            let p = phase_step(fc) as i64 + phase_step(dev) as i64 * s / S_ONE;
            let p = p.clamp(phase_step(MIN_UHZ) as i64, phase_step(max) as i64);
            let f = (fc as i64 + dev as i64 * s / S_ONE) as u64;
            ModStep { phase: p as u64, gain: cal.gain(a, f) }
        }
    }
}

/// Burst registers: count (1..=`burst_max_count`), period register = period in DAC clocks - 1 (the period is >= N cycles +
/// 1 clock, <= 2^32 clocks), mode word.
/// Burst mode: BURST (+ MANUAL when the manual flag is set). Every other mode: 0. Every mode carries the noise level `m.noise`.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn burst_regs(g: &Gen, m: &GenMod) -> BurstRegs {
    let count = m.count.clamp(1, burst_max_count(g.f_clamped()));
    let min = burst_min_clocks(count, g.f_clamped());
    let clocks = (u64::from(m.burst_us) * (DAC_HZ / 1_000_000)).max(min).min(1 << 32);
    let period = (clocks - 1) as u32; // the register holds period - 1 (a burst starts every value + 1 clocks)
    let n = u16::from(m.noise());
    let mode = match m.mode {
        ModMode::Off | ModMode::Sweep | ModMode::Am | ModMode::Fm => regs::gen_mode::pack(0, 0, n),
        ModMode::Burst => regs::gen_mode::pack(1, u16::from(m.manual()), n),
    };
    BurstRegs { mode, count, period }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::tests::cal;
    use crate::gen::{Load, band_gain, regs};
    use recorded::recorded;

    fn amp_oc_mod(cal: &GenCal, g: &Gen, m: &GenMod) -> u32 {
        u32::from(mod_amplitude(cal, g, m).get())
    }

    /// One step with the amplitude of its own settings.
    fn one_step(cal: &GenCal, g: &Gen, m: &GenMod, now_ms: u32, t0_ms: u32) -> ModStep {
        mod_step(cal, g, m, mod_amplitude(cal, g, m), now_ms, t0_ms)
    }

    #[test]
    fn noise_level_lives_in_flags_and_burst_regs_carry_it() {
        let mut m = GenMod::new();
        m.set_log(true);
        m.set_manual(true);
        m.set_noise(5);
        assert_eq!((m.noise(), m.log(), m.manual()), (5, true, true));
        m.set_noise(99);
        assert_eq!(m.noise(), 7);
        m.set_noise(-4);
        assert_eq!((m.noise(), m.log(), m.manual()), (0, true, true));
        m.set_noise(6);
        m.set_log(false);
        assert_eq!(m.noise(), 6);
        let g = Gen {
            shape: Shape::Sine,
            f_uhz: 10_000_000_000,
            ampl_mv: 1000,
            offset_mv: 0,
            load: Load::HighZ,
        };
        for mode in ModMode::ALL {
            m.mode = mode;
            assert_eq!(burst_regs(&g, &m).mode >> 2 & 7, 6, "{mode:?}");
        }
        assert_eq!(burst_regs(&g, &GenMod::new()).mode, 0);
    }

    #[test]
    fn gen_mod_clamps() {
        let mut m = GenMod::new();
        m.set_rate_dhz(0);
        assert_eq!(m.rate_dhz(), 1);
        m.set_rate_dhz(5000);
        assert_eq!(m.rate_dhz(), 100);
        m.set_sweep_time_ms(5);
        assert_eq!((m.sweep_time_ms(), m.sweep_ms), (100, 100));
        m.set_sweep_time_ms(10_000_000);
        assert_eq!(m.sweep_time_ms(), 100_000);
        m.set_count(0, 10_000_000_000);
        assert_eq!(m.count, 1);
        m.set_count(1_000_000, 10_000_000_000);
        assert_eq!(m.count, 65535);
        // 65535 cycles of 100 us: the burst period follows up (6.5535 s + 1 clock)
        assert_eq!(m.burst_period_us(), 6_553_501);
        m.set(ModField::Depth, -5, MIN_UHZ);
        assert_eq!(m.depth, 0);
        m.set_depth(5000);
        assert_eq!(m.depth, 1000);
        m.set_f2_hz(0);
        assert_eq!(m.f2_hz, 1);
        m.set(ModField::Stop, 1 << 40, MIN_UHZ);
        assert_eq!(m.f2_hz, 30_000_000);
        // burst period: at least N cycles + 1 clock (10 kHz: 100 us per cycle, +1 clock rounds up to 301 us)
        m.set_count(3, 10_000_000_000);
        m.set_burst_period_us(1, 10_000_000_000);
        assert_eq!(m.burst_period_us(), 301);
        m.set_burst_period_us(1_000_000, 10_000_000_000);
        assert_eq!(m.burst_period_us(), 1_000_000);
        m.set(ModField::Period, i64::MAX, 10_000_000_000);
        assert_eq!(m.burst_period_us(), BURST_US_MAX);
        assert_eq!(BURST_US_MAX, 34_359_738);
        m.set_log(true);
        m.set_manual(true);
        assert_eq!((m.flags, m.log(), m.manual()), (3, true, true));
        m.set_log(false);
        assert_eq!((m.flags, m.log(), m.manual()), (2, false, true));
        assert_eq!(GenMod::dev_limit_hz(29_000_000_000_000, 30_000_000_000_000), 1_000_000);
        assert_eq!(GenMod::dev_limit_hz(1_000_000, 30_000_000_000_000), 0);
    }

    #[test]
    fn burst_min_clocks_matches_cycles() {
        for f in [1_000_000u64, 10_000_000_000, 30_000_000_000_000] {
            let want = (u128::from(DAC_HZ) * 1_000_000 * 3).div_ceil(u128::from(f)) as u64;
            let got = burst_min_clocks(3, f);
            assert!(got > want && got <= want + want / 50_000 + 3, "f={f} {got} {want}");
        }
    }

    fn mg(g_f_hz: u64) -> Gen {
        Gen {
            shape: Shape::Sine,
            f_uhz: g_f_hz * 1_000_000,
            ampl_mv: 1000,
            offset_mv: 0,
            load: Load::HighZ,
        }
    }

    fn sweep(f2_hz: u32, ms: u32, log: bool) -> GenMod {
        let mut m = GenMod::new();
        m.mode = ModMode::Sweep;
        m.f2_hz = f2_hz;
        m.set_sweep_time_ms(ms);
        m.set_log(log);
        m
    }

    /// Instantaneous frequency (uHz) from a phase step.
    fn f_of(step: u64) -> f64 {
        step as f64 * DAC_HZ as f64 * 1e6 / (1u64 << PHASE_BITS) as f64
    }

    #[test]
    fn mod_pos_wraps() {
        assert_eq!(mod_pos(1500, 1000, 400), 100);
        assert_eq!(mod_pos(5, 0, 0), 0);
        // now_ms wraps u32::MAX -> 0: position keeps counting
        assert_eq!(mod_pos(9, u32::MAX - 10, 1000), 20);
        assert_eq!(mod_pos(0, u32::MAX, 1000), 1);
        assert_eq!(mod_pos(u32::MAX, u32::MAX, 1000), 0);
    }

    #[test]
    fn mod_step_wrap_matches_unwrapped() {
        let (c, g, m) = (cal(), mg(1000), sweep(100_000, 1000, false));
        let t0 = u32::MAX - 300;
        assert_eq!(one_step(&c, &g, &m, t0.wrapping_add(500), t0), one_step(&c, &g, &m, 500, 0));
    }

    #[test]
    fn linear_sweep_up_and_down() {
        let c = cal();
        for (f1, f2) in [(1000u64, 100_000u32), (100_000, 1000)] {
            let (g, m) = (mg(f1), sweep(f2, 1000, false));
            assert_eq!(one_step(&c, &g, &m, 0, 0).phase, phase_step(f1 * 1_000_000));
            let mid = one_step(&c, &g, &m, 500, 0).phase;
            let want = phase_step((f1 + u64::from(f2)) / 2 * 1_000_000);
            assert!(mid.abs_diff(want) <= 1, "{mid} {want}");
            let end = one_step(&c, &g, &m, 999, 0).phase;
            assert!(
                (f_of(end) - f64::from(f2) * 1e6).abs()
                    < 0.002 * (f1 as f64 - f64::from(f2)).abs() * 1e6
            );
            let mut prev = one_step(&c, &g, &m, 0, 0).phase;
            for t in 1..1000 {
                let p = one_step(&c, &g, &m, t, 0).phase;
                assert!(if u64::from(f2) > f1 { p >= prev } else { p <= prev }, "t={t}");
                prev = p;
            }
            // the sweep repeats
            assert_eq!(one_step(&c, &g, &m, 1000, 0), one_step(&c, &g, &m, 0, 0));
        }
    }

    #[test]
    fn sweep_gain_follows_flatness() {
        let c = cal();
        let (g, m) = (mg(1_000_000), sweep(25_000_000, 1000, false));
        let s0 = one_step(&c, &g, &m, 0, 0);
        let s1 = one_step(&c, &g, &m, 900, 0);
        assert_eq!(s0.gain, regs(&c, &g).gain);
        assert!(s1.gain > s0.gain);
    }

    #[test]
    fn log_sweep_error_below_0_1_percent() {
        let c = cal();
        for (f1, f2) in [
            (10u64, 10_000_000u32),
            (1000, 10_000),
            (100_000, 1000),
            (1, 25_000_000),
            (25_000_000, 1),
        ] {
            let (g, m) = (mg(f1), sweep(f2, 10_000, true));
            assert_eq!(one_step(&c, &g, &m, 0, 0).phase, phase_step(f1 * 1_000_000));
            let mut worst = 0f64;
            let mut prev = one_step(&c, &g, &m, 0, 0).phase;
            for t in 0..10_000u32 {
                let p = one_step(&c, &g, &m, t, 0).phase;
                assert!(if u64::from(f2) > f1 { p >= prev } else { p <= prev }, "{f1}->{f2} t={t}");
                prev = p;
                let want =
                    f1 as f64 * 1e6 * (f64::from(f2) / f1 as f64).powf(f64::from(t) / 10_000.0);
                // phase_step rounds to 1 LSB: compare in frequency with that slack
                let got = f_of(p);
                let slack = f_of(1);
                worst = worst.max(((got - want).abs() - slack).max(0.0) / want);
            }
            assert!(worst < 0.001, "{f1}->{f2}: {worst}");
            let mid = f_of(one_step(&c, &g, &m, 5000, 0).phase);
            let geo = (f1 as f64 * f64::from(f2)).sqrt() * 1e6;
            assert!((mid - geo).abs() <= 0.001 * geo + f_of(1), "{f1}->{f2} mid {mid} {geo}");
            let end = f_of(one_step(&c, &g, &m, 9999, 0).phase);
            let hi = f64::from(f2).max(f1 as f64) * 1e6;
            assert!((end - f64::from(f2) * 1e6).abs() < 0.002 * hi + f_of(1));
        }
    }

    /// The gain of every step of one period of `m` at the settings amplitude `ampl`, unclamped (`band_gain` at the
    /// frequency the phase step plays): all must fit the word, and `mod_step` writes it unclamped.
    fn assert_mod_unclamped(c: &GenCal, g: &Gen, m: &GenMod, period_ms: u32) {
        let a = amp_oc_mod(c, g, m);
        for t in (0..period_ms).step_by(7).chain([period_ms - 1]) {
            let st = one_step(c, g, m, t, 0);
            let f = f_of(st.phase) as u64;
            let raw = band_gain(&c.bands[c.band(a)], c.flat_mode, c.flat_corr(f), a);
            assert!((0..=0xFFFF).contains(&raw), "t={t} f={f} raw {raw}");
            // a linear sweep interpolates the phase, the gain the frequency: the two differ by rounding only
            assert!(
                (i64::from(st.gain) - raw).abs() <= 16 && st.gain < 0xFFFF,
                "t={t}: gain {} vs {raw}",
                st.gain
            );
        }
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn sweep_and_fm_limit_covers_the_reach() {
        sweep_and_fm_limit(crate::gen::tests::device_cal(), 4948);
    }

    /// The same with the made-up record; its limit at 30 MHz is worked out in the test `made_up_record` of gen.rs.
    #[test]
    fn sweep_and_fm_limit_made_up_record() {
        sweep_and_fm_limit(cal(), 4955);
    }

    /// `m30` = the largest amplitude (mVpp) of the record `c` at 30 MHz.
    fn sweep_and_fm_limit(c: GenCal, m30: u32) {
        let hz = |m: u64| m * 1_000_000_000_000;
        let g = Gen {
            shape: Shape::Sine,
            f_uhz: 1_000_000_000,
            ampl_mv: 5000,
            offset_mv: 0,
            load: Load::HighZ,
        };
        // sweep 1 kHz -> 40 MHz (clamped to the shape's 30 MHz): the flat end limits the whole sweep
        for log in [false, true] {
            let m = sweep(40_000_000, 1000, log);
            assert_eq!(amp_oc_mod(&c, &g, &m), c.max_mv_at(hz(30)));
            assert_eq!(amp_oc_mod(&c, &g, &m), m30);
            assert_mod_unclamped(&c, &g, &m, 1000);
            // the carrier-only amp_oc (the old limit) would clamp at the far end
            let f30 = c.flat_corr(hz(30));
            assert!(band_gain(&c.bands[c.band(5000)], c.flat_mode, f30, 5000) > 0xFFFF);
        }
        // a ramp stops at 1 MHz: a carrier asked at 30 MHz has the amplitude 1 MHz allows
        let ramp = Gen { shape: Shape::Ramp { symmetry: 500 }, f_uhz: hz(30), ..g };
        let am = GenMod { mode: ModMode::Am, ..GenMod::new() };
        assert_eq!(amp_oc_mod(&c, &ramp, &am), amp_oc_mod(&c, &Gen { f_uhz: hz(1), ..ramp }, &am));
        // sweep 1 kHz -> 10 MHz keeps 5000
        let m = sweep(10_000_000, 1000, false);
        assert_eq!(amp_oc_mod(&c, &g, &m), 5000);
        assert_mod_unclamped(&c, &g, &m, 1000);
        // a sweep downwards from the flat end is limited by its start too
        let gh = Gen { f_uhz: hz(30), ..g };
        assert_eq!(amp_oc_mod(&c, &gh, &sweep(1000, 1000, false)), m30);
        // FM at 29 MHz +/- 2 MHz (the deviation is cut to the 1 MHz room below the 30 MHz shape limit)
        let gf = Gen { f_uhz: hz(29), ..g };
        let m = fm(2_000_000, 10);
        assert_eq!(amp_oc_mod(&c, &gf, &m), m30);
        assert_mod_unclamped(&c, &gf, &m, 10_000);
        // FM well below the flat end keeps 5000
        let gl = Gen { f_uhz: hz(10), ..g };
        assert_eq!(amp_oc_mod(&c, &gl, &fm(1_000_000, 10)), 5000);
        // the range limit is the minimum of the limits at the ends and the knots (the end is not the minimum alone)
        let r = |lo, hi| c.flat_limit().max_mv_in(lo, hi);
        assert_eq!(r(hz(1), hz(30)), c.max_mv_at(hz(30)));
        assert_eq!(r(hz(30), hz(1)), r(hz(1), hz(30)));
        assert_eq!(r(hz(5), hz(5)), c.max_mv_at(hz(5)));
        let knots = (0..=60).map(|k| c.max_mv_at(hz(1) + k * 500_000_000_000)).min().unwrap();
        assert_eq!(r(hz(1), hz(31)), knots.min(c.max_mv_at(hz(31))));
    }

    fn am(depth: u16, rate_dhz: u16) -> GenMod {
        let mut m = GenMod::new();
        m.mode = ModMode::Am;
        m.set_depth(u32::from(depth));
        m.set_rate_dhz(u32::from(rate_dhz));
        m
    }

    #[test]
    fn am_peak_trough_and_constant() {
        let c = cal();
        let g = mg(1000);
        let cg = u64::from(regs(&c, &g).gain);
        // 1.0 Hz = 1000 ms: s = +1 at 250 ms, -1 at 750 ms, 0 at 0
        for d in [0u16, 250, 500, 1000] {
            let m = am(d, 10);
            let peak = one_step(&c, &g, &m, 250, 0);
            let trough = one_step(&c, &g, &m, 750, 0);
            assert_eq!(u64::from(peak.gain), cg, "d={d}");
            let want = cg * (1000 - u64::from(d)) / (1000 + u64::from(d));
            assert!(u64::from(trough.gain).abs_diff(want) <= 1, "d={d} {} {want}", trough.gain);
            assert_eq!(peak.phase, regs(&c, &g).phase);
            for t in 0..1000 {
                assert!(one_step(&c, &g, &m, t, 0).gain <= peak.gain);
                assert!(one_step(&c, &g, &m, t, 0).gain >= trough.gain);
            }
        }
        let flat = am(0, 10);
        assert!((0..1000).all(|t| u64::from(one_step(&c, &g, &flat, t, 0).gain) == cg));
        assert_eq!(one_step(&c, &g, &am(1000, 10), 750, 0).gain, 0);
    }

    #[test]
    fn am_no_overflow_near_full_gain() {
        let mut c = cal();
        c.bands[1].hi_gain = 0xFFFF;
        let g = Gen { ampl_mv: 5000, ..mg(1000) };
        let cg = regs(&c, &g).gain;
        assert!(cg >= 0xFFF0);
        for d in [0u16, 1, 500, 1000] {
            let m = am(d, 100);
            for t in 0..100 {
                assert!(one_step(&c, &g, &m, t, 0).gain <= cg);
            }
        }
    }

    fn fm(dev_hz: u32, rate_dhz: u16) -> GenMod {
        let mut m = GenMod::new();
        m.mode = ModMode::Fm;
        m.set_f2_hz(dev_hz);
        m.set_rate_dhz(u32::from(rate_dhz));
        m
    }

    #[test]
    fn fm_peaks_and_zero_crossing() {
        let c = cal();
        let g = mg(100_000);
        let m = fm(10_000, 10);
        let cs = phase_step(g.f_uhz);
        let ds = phase_step(10_000 * 1_000_000);
        assert_eq!(one_step(&c, &g, &m, 0, 0).phase, cs);
        assert_eq!(one_step(&c, &g, &m, 500, 0).phase, cs);
        assert_eq!(one_step(&c, &g, &m, 250, 0).phase, cs + ds);
        assert_eq!(one_step(&c, &g, &m, 750, 0).phase, cs - ds);
        for t in 0..1000 {
            let p = one_step(&c, &g, &m, t, 0).phase;
            assert!(p >= cs - ds && p <= cs + ds);
        }
    }

    #[test]
    fn fm_clamps_at_shape_limits() {
        let c = cal();
        // sine max 30 MHz: carrier 29 MHz + 5 MHz deviation is held to the 1 MHz room
        let g = mg(29_000_000);
        let m = fm(5_000_000, 10);
        let hi = one_step(&c, &g, &m, 250, 0).phase;
        assert!(hi <= phase_step(MAX_UHZ) && hi >= phase_step(30_000_000_000_000) - 1);
        let lo = one_step(&c, &g, &m, 750, 0).phase;
        assert!(f_of(lo) > 27.99e12 && f_of(lo) < 28.01e12);
        // carrier 1 Hz, deviation 10 Hz: lower end stays at MIN_UHZ
        let g = mg(1);
        let m = fm(10, 10);
        assert_eq!(
            one_step(&c, &g, &m, 750, 0).phase,
            phase_step(MIN_UHZ).max(phase_step(1_000_000 - 900_000))
        );
        // ramp max 1 MHz
        let g = Gen { shape: Shape::Ramp { symmetry: 500 }, ..mg(900_000) };
        let m = fm(500_000, 10);
        assert!(one_step(&c, &g, &m, 250, 0).phase <= phase_step(1_000_000_000_000));
    }

    #[test]
    fn burst_register_values() {
        let g = mg(10_000);
        let mut m = GenMod::new();
        m.mode = ModMode::Burst;
        // 10 kHz: 12500 clocks per cycle
        for n in [1u16, 3, 65535] {
            m.count = n;
            m.burst_us = 0;
            let b = burst_regs(&g, &m);
            let p = b.period;
            let min = u64::from(n) * 12_500 + 1;
            assert_eq!(b.count, n);
            // the register holds period - 1; the phase step is rounded: up to 1e-8 of the clocks above the nominal count
            assert!(
                u64::from(p) + 1 >= min && u64::from(p) < min + min / 100_000_000 + 2,
                "n={n} p={p}"
            );
            assert_eq!(b.mode, GEN_MODE_BURST);
        }
        // a long period is kept, split lo / hi
        m.count = 3;
        m.burst_us = 1_000_000;
        let b = burst_regs(&g, &m);
        assert_eq!(b.period, 125_000_000 - 1);
        // 10 kHz 3-cycle burst, 1 ms period
        m.burst_us = 1000;
        let b = burst_regs(&g, &m);
        assert_eq!(b.period, 125_000 - 1);
        // count 0 -> 1; manual flag
        m.count = 0;
        m.set_manual(true);
        let b = burst_regs(&g, &m);
        assert_eq!((b.count, b.mode), (1, GEN_MODE_BURST | GEN_MODE_MANUAL));
        // the register never exceeds u32 (0.1 Hz, 65535 cycles: 2^32 clocks at most)
        let slow = Gen { f_uhz: MIN_UHZ, ..g };
        m.count = 65535;
        m.burst_us = u32::MAX;
        let b = burst_regs(&slow, &m);
        assert_eq!(b.period, u32::MAX);
        // other modes: 0
        m.mode = ModMode::Sweep;
        assert_eq!(burst_regs(&g, &m).mode, 0);
        m.mode = ModMode::Off;
        assert_eq!(burst_regs(&g, &m).mode, 0);
    }
}
