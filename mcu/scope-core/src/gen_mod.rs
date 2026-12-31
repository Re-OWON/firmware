//! Generator modulation: the settings (`GenMod`, `ModMode`, their limits) and their pure integer
//! maths: sweep / AM / FM steps from the position in the period (`mod_step`), their slope table for
//! the FPGA (`ramp`), the frequencies a mode reaches (`mod_reach`, the amplitude limit of
//! `gen_settings`), the burst register values (`burst_regs`). Their bus writes are `fpgamap::gen`;
//! the carrier model (record, tables) is `gen`.

use core::num::NonZeroU16;

use crate::gen::{
    DAC_HZ, Gen, GenCal, MAX_UHZ, MID, MIN_UHZ, PHASE_BITS, Shape, TABLE_LEN, phase_step, sample,
};

mod ramp;
pub use ramp::{RampTable, RampTiming};

mod cold;
use cold::{POW2_Q16, log2_q16};
pub use cold::{burst_max_count, burst_min_clocks, burst_regs, mod_amplitude, mod_reach, mod_step};

/// Modulation mode of the generator (sweep / AM / FM = the FPGA's ramp, burst = its burst gate).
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

    /// The gain or the phase step moves while the generator runs (Sweep, AM, FM).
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
/// `GenMod::flags` bit 5: the mode and the noise level wait (`GenMod::hold`).
const MOD_HELD: u8 = 32;

/// Modulating frequency limits for AM / FM in 0.1 Hz (0.1 Hz .. 20 kHz). Above 31 kHz a period is
/// shorter than the 500 ticks of 8 DAC clocks that the slope table needs (`ramp`).
pub const RATE_DHZ_MIN: u32 = 1;
pub const RATE_DHZ_MAX: u32 = 200_000;
/// AM depth in 0.1 % (0 ..= 1000 = 0.0 % ..= 100.0 %).
pub const DEPTH_MAX: u16 = 1000;
/// Sweep time limits in ms.
pub const SWEEP_MS_MIN: u32 = 1;
pub const SWEEP_MS_MAX: u32 = 100_000;
/// Longest burst period (us): 2^32 - 1 DAC clocks at 125 MHz.
pub const BURST_US_MAX: u32 = (u32::MAX as u64 / (DAC_HZ / 1_000_000)) as u32;
/// Highest sweep stop / FM deviation frequency (Hz): the sine maximum.
pub const F2_HZ_MAX: u32 = 30_000_000;

/// A value below 2^24 in 3 bytes without alignment: the screen copies and the SCPI queue hold the
/// modulation several times.
#[derive(Clone, Copy, PartialEq, Eq)]
struct U24([u8; 3]);

impl U24 {
    const MAX: u32 = 0xFF_FFFF;

    /// `v` cut to `MAX`.
    const fn new(v: u32) -> U24 {
        let [a, b, c, _] = if v > U24::MAX { U24::MAX } else { v }.to_le_bytes();
        U24([a, b, c])
    }
    const fn get(self) -> u32 {
        let [a, b, c] = self.0;
        u32::from_le_bytes([a, b, c, 0])
    }
}

impl core::fmt::Debug for U24 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.get().fmt(f)
    }
}

const _: () = assert!(RATE_DHZ_MAX <= U24::MAX && SWEEP_MS_MAX <= U24::MAX);

/// Modulation settings (24 B, volatile like the other generator settings: RAM only, in no settings
/// file). Every field is written only by its clamping setter (`mod_step` / `burst_regs` clamp no
/// more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenMod {
    mode: ModMode,
    /// `MOD_LOG`, `MOD_MANUAL`, `MOD_HELD` and the noise level (`noise`).
    flags: u8,
    /// AM depth, 0.1 % steps (500 = 50.0 %).
    depth: u16,
    /// Burst cycles per burst.
    count: u16,
    /// AM / FM modulating rate, 0.1 Hz steps (10 = 1.0 Hz).
    rate_dhz: U24,
    /// Sweep time in ms (the sweep engine input, `mod_step`).
    sweep_ms: U24,
    /// Burst period in us (the FPGA burst period register, `burst_regs`).
    burst_us: u32,
    /// Sweep stop frequency (Hz).
    stop_hz: u32,
    /// FM peak deviation (Hz).
    dev_hz: u32,
}

/// Highest noise level (gen_mode [4:2]).
pub const NOISE_MAX: u8 = 7;
const NOISE_SHIFT: u32 = 2;

impl GenMod {
    pub const fn new() -> GenMod {
        GenMod {
            mode: ModMode::Off,
            flags: 0,
            depth: 500,
            count: 1,
            rate_dhz: U24::new(10),
            sweep_ms: U24::new(1000),
            burst_us: 1_000_000,
            stop_hz: 10_000,
            dev_hz: 10_000,
        }
    }
    /// The mode of the output: Off while held.
    pub fn mode(&self) -> ModMode {
        if self.held() { ModMode::Off } else { self.mode }
    }
    fn held(&self) -> bool {
        self.flags & MOD_HELD != 0
    }
    /// A shape without modulation (DC) holds the mode and the noise level: they read as Off and 0,
    /// and are there again, or the ones set since, when the hold ends.
    pub fn hold(&mut self, on: bool) {
        self.flags = if on { self.flags | MOD_HELD } else { self.flags & !MOD_HELD };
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
    pub fn stop_hz(&self) -> u32 {
        self.stop_hz
    }
    pub fn dev_hz(&self) -> u32 {
        self.dev_hz
    }
    /// Generator noise level 0..=`NOISE_MAX` (0 = off; gen_mode noise_lvl), kept in `flags` bits
    /// 2..=4 (no new field in the settings). Rides on every gen_mode write (`burst_regs`,
    /// `fpgamap::gen::mod_hw`), any modulation mode; runtime only, like the other generator
    /// settings.
    #[inline(always)]
    pub fn noise(&self) -> u8 {
        if self.held() { 0 } else { (self.flags >> NOISE_SHIFT) & NOISE_MAX }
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
    pub fn rate_dhz(&self) -> u32 {
        self.rate_dhz.get()
    }
    pub fn set_rate_dhz(&mut self, dhz: u32) {
        self.rate_dhz = U24::new(dhz.clamp(RATE_DHZ_MIN, RATE_DHZ_MAX));
    }

    /// Cuts the count to what the carrier `f_uhz` allows, then lifts the period to the new minimum.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn fit_to_carrier(&mut self, f_uhz: u64) {
        self.set_count(u32::from(self.count), f_uhz);
    }
    /// Sweep stop frequency, 1 Hz ..= 30 MHz (`mod_step` clamps again to the shape's range).
    pub fn set_stop_hz(&mut self, hz: u32) {
        self.stop_hz = hz.clamp(1, F2_HZ_MAX);
    }
    /// FM peak deviation, 0 ..= 30 MHz (`mod_step` clamps again to the carrier's range: 0 at either
    /// end of the shape's range).
    pub fn set_dev_hz(&mut self, hz: u32) {
        self.dev_hz = hz.min(F2_HZ_MAX);
    }
    pub fn sweep_time_ms(&self) -> u32 {
        self.sweep_ms.get()
    }
    pub fn set_sweep_time_ms(&mut self, ms: u32) {
        self.sweep_ms = U24::new(ms.clamp(SWEEP_MS_MIN, SWEEP_MS_MAX));
    }
    pub fn burst_period_us(&self) -> u32 {
        self.burst_us
    }

    /// Shortest period (us, rounded up) that holds `count` cycles at `f_uhz` plus one clock.
    pub fn burst_min_us(&self, f_uhz: u64) -> u32 {
        let clocks = burst_min_clocks(self.count, f_uhz);
        let per_us = DAC_HZ / 1_000_000;
        (clocks.div_ceil(per_us)).min(u64::from(u32::MAX)) as u32
    }
    /// Largest FM deviation (Hz) that keeps fc - dev >= MIN_UHZ and fc + dev <= max_uhz
    /// (`fm_deviation` of F2_HZ_MAX).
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
            ModField::Stop => self.stop_hz,
            ModField::Dev => self.dev_hz,
            ModField::Time => self.sweep_ms.get(),
            ModField::Depth => u32::from(self.depth),
            ModField::Rate => self.rate_dhz.get(),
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
            ModField::Stop => self.set_stop_hz(v),
            ModField::Dev => self.set_dev_hz(v),
            ModField::Time => self.set_sweep_time_ms(v),
            ModField::Depth => self.set_depth(v),
            ModField::Rate => self.set_rate_dhz(v),
            // More cycles lengthen the shortest period (the count setter reclamps it).
            ModField::Cycles => self.set_count(v, f_uhz),
            ModField::Period => self.set_burst_period_us(v, f_uhz),
        }
    }
}

/// Sweep stop frequency (uHz) of a setting: `m.stop_hz` kept inside the shape's range.
fn sweep_stop(m: &GenMod, max_uhz: u64) -> u64 {
    (u64::from(m.stop_hz) * 1_000_000).clamp(MIN_UHZ, max_uhz)
}

/// FM peak deviation (uHz) at the carrier fc (inside the shape's range): `dev_hz` kept inside that
/// range around fc.
fn fm_deviation(dev_hz: u32, fc_uhz: u64, max_uhz: u64) -> u64 {
    (u64::from(dev_hz) * 1_000_000).min((fc_uhz - MIN_UHZ).min(max_uhz - fc_uhz))
}

/// gen_mode bits: burst on, manual trigger, the ramp plays its slope table.
pub const GEN_MODE_BURST: u16 = regs::gen_mode::pack(1, 0, 0, 0);
pub const GEN_MODE_MANUAL: u16 = regs::gen_mode::pack(0, 1, 0, 0);
pub const GEN_MODE_RAMP: u16 = regs::gen_mode::pack(0, 0, 0, 1);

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

/// Fixed-point one of the modulating wave s: sample(Sine) - MID spans -8191..=8191.
const S_ONE: i64 = 8191;
/// Fraction bits of a position in the modulation period (`mod_step`): 1 << 24 = the end of the
/// period.
const FRAC_BITS: u32 = 24;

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
fn sweep_f(m: &GenMod, f1: u64, f2: u64, frac: u32) -> u64 {
    let f = if frac >> FRAC_BITS != 0 {
        f2 // the end exactly, without the error of the 2^x table
    } else if m.log() {
        let r = log2_q16(f2) - log2_q16(f1);
        mul_pow2_q16(f1, (r * i64::from(frac)) >> FRAC_BITS)
    } else {
        let d = f2 as i64 - f1 as i64;
        (f1 as i64 + ((d * i64::from(frac >> 8)) >> (FRAC_BITS - 8))) as u64
    };
    f.clamp(f1.min(f2), f1.max(f2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::tests::cal;
    use crate::gen::{Load, band_gain, regs};
    use recorded::recorded;
    mod ramp_table;

    fn amp_oc_mod(cal: &GenCal, g: &Gen, m: &GenMod) -> u32 {
        u32::from(mod_amplitude(cal, g, m).get())
    }

    /// The step `t_ms` after the start of a period, with the amplitude of its own settings.
    fn one_step(cal: &GenCal, g: &Gen, m: &GenMod, t_ms: u32) -> ModStep {
        let period_ms =
            if m.mode() == ModMode::Sweep { m.sweep_ms.get() } else { 10_000 / m.rate_dhz.get() };
        let frac = (u64::from(t_ms) << FRAC_BITS) / u64::from(period_ms);
        mod_step(cal, g, m, mod_amplitude(cal, g, m), frac as u32)
    }

    /// The FPGA plays the modulation: Time 1 ms .. 100 s, Rate 0.1 Hz .. 20 kHz. Each limit has its
    /// slope table, with the period inside 1 %.
    #[test]
    fn time_and_rate_reach_what_the_ramp_plays() {
        let mut m = GenMod::new();
        for (field, v, want) in [
            (ModField::Time, 0, 1),
            (ModField::Time, 1, 1),
            (ModField::Time, 100_000, 100_000),
            (ModField::Time, 100_001, 100_000),
            (ModField::Rate, 0, 1),
            (ModField::Rate, 1, 1),
            (ModField::Rate, 200_000, 200_000),
            (ModField::Rate, 200_001, 200_000),
        ] {
            m.set_mode(if field == ModField::Time { ModMode::Sweep } else { ModMode::Fm });
            m.set(field, v, 1_000_000_000);
            assert_eq!(m.get(field), want, "{field:?} {v}");
            let period = m.period_clocks();
            let error = RampTiming::of(period).period().abs_diff(period);
            assert!(error * 100 <= period, "{field:?} {v}: {error} of {period} clocks");
        }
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
        m.set_rate_dhz(5_000_000);
        assert_eq!(m.rate_dhz(), 200_000);
        m.set_sweep_time_ms(0);
        assert_eq!((m.sweep_time_ms(), m.sweep_ms.get()), (1, 1));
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
        m.set_stop_hz(0);
        m.set_dev_hz(0);
        assert_eq!((m.stop_hz, m.dev_hz), (1, 0));
        m.set(ModField::Stop, 1 << 40, MIN_UHZ);
        assert_eq!((m.stop_hz, m.dev_hz), (30_000_000, 0));
        m.set(ModField::Dev, 1 << 40, MIN_UHZ);
        assert_eq!(m.dev_hz, 30_000_000);
        // burst period: at least N cycles + 1 clock (10 kHz: 100 us per cycle, +1 clock rounds up
        // to 301 us)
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

    #[test]
    fn burst_min_clocks_is_exact_at_the_ends_of_count_and_frequency() {
        for count in [0, 1, 2, u16::MAX - 1, u16::MAX] {
            for f_uhz in [0, 1, MIN_UHZ - 1, MIN_UHZ, MIN_UHZ + 1, MAX_UHZ - 1, MAX_UHZ, u64::MAX] {
                let n = u128::from(count.max(1));
                let f = f_uhz.clamp(MIN_UHZ, MAX_UHZ);
                let nominal = (n * u128::from(DAC_HZ) * 1_000_000).div_ceil(u128::from(f));
                let stepped = (n << PHASE_BITS).div_ceil(u128::from(phase_step(f)));
                assert_eq!(
                    u128::from(burst_min_clocks(count, f_uhz)),
                    nominal.max(stepped) + 1,
                    "count {count} f {f_uhz}"
                );
            }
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
        m.stop_hz = f2_hz;
        m.set_sweep_time_ms(ms);
        m.set_log(log);
        m
    }

    /// Instantaneous frequency (uHz) from a phase step.
    fn f_of(step: u64) -> f64 {
        step as f64 * DAC_HZ as f64 * 1e6 / (1u64 << PHASE_BITS) as f64
    }

    #[test]
    fn linear_sweep_up_and_down() {
        let c = cal();
        for (f1, f2) in [(1000u64, 100_000u32), (100_000, 1000)] {
            let (g, m) = (mg(f1), sweep(f2, 1000, false));
            assert_eq!(one_step(&c, &g, &m, 0).phase, phase_step(f1 * 1_000_000));
            let mid = one_step(&c, &g, &m, 500).phase;
            let want = phase_step((f1 + u64::from(f2)) / 2 * 1_000_000);
            assert!(mid.abs_diff(want) <= 1, "{mid} {want}");
            let end = one_step(&c, &g, &m, 999).phase;
            assert!(
                (f_of(end) - f64::from(f2) * 1e6).abs()
                    < 0.002 * (f1 as f64 - f64::from(f2)).abs() * 1e6
            );
            let mut prev = one_step(&c, &g, &m, 0).phase;
            for t in 1..1000 {
                let p = one_step(&c, &g, &m, t).phase;
                assert!(if u64::from(f2) > f1 { p >= prev } else { p <= prev }, "t={t}");
                prev = p;
            }
            // the end of the period is the stop frequency itself
            assert_eq!(one_step(&c, &g, &m, 1000).phase, phase_step(u64::from(f2) * 1_000_000));
        }
    }

    #[test]
    fn sweep_gain_follows_flatness() {
        let c = cal();
        let (g, m) = (mg(1_000_000), sweep(25_000_000, 1000, false));
        let s0 = one_step(&c, &g, &m, 0);
        let s1 = one_step(&c, &g, &m, 900);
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
            assert_eq!(one_step(&c, &g, &m, 0).phase, phase_step(f1 * 1_000_000));
            let mut worst = 0f64;
            let mut prev = one_step(&c, &g, &m, 0).phase;
            for t in 0..10_000u32 {
                let p = one_step(&c, &g, &m, t).phase;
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
            let mid = f_of(one_step(&c, &g, &m, 5000).phase);
            let geo = (f1 as f64 * f64::from(f2)).sqrt() * 1e6;
            assert!((mid - geo).abs() <= 0.001 * geo + f_of(1), "{f1}->{f2} mid {mid} {geo}");
            let end = f_of(one_step(&c, &g, &m, 9999).phase);
            let hi = f64::from(f2).max(f1 as f64) * 1e6;
            assert!((end - f64::from(f2) * 1e6).abs() < 0.002 * hi + f_of(1));
        }
    }

    /// The gain of every step of one period of `m` at the settings amplitude `ampl`, unclamped
    /// (`band_gain` at the frequency the phase step plays): all must fit the word, and `mod_step`
    /// writes it unclamped.
    fn assert_mod_unclamped(c: &GenCal, g: &Gen, m: &GenMod, period_ms: u32) {
        let a = amp_oc_mod(c, g, m);
        for t in (0..period_ms).step_by(7).chain([period_ms - 1]) {
            let st = one_step(c, g, m, t);
            let f = f_of(st.phase) as u64;
            let raw = band_gain(&c.bands[c.band(a)], c.flat_mode, c.flat_corr(f), a);
            assert!((0..=0xFFFF).contains(&raw), "t={t} f={f} raw {raw}");
            // a linear sweep interpolates the phase, the gain the frequency: the two differ by
            // rounding only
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

    /// The same with the made-up record; its limit at 30 MHz is worked out in the test
    /// `made_up_record` of gen.rs.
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
        // sweep 1 kHz -> 40 MHz (clamped to the shape's 30 MHz): the flat end limits the whole
        // sweep
        for log in [false, true] {
            let m = sweep(40_000_000, 1000, log);
            assert_eq!(amp_oc_mod(&c, &g, &m), c.max_mv_at(hz(30)));
            assert_eq!(amp_oc_mod(&c, &g, &m), m30);
            assert_mod_unclamped(&c, &g, &m, 1000);
            // the limit at the carrier alone (`amp_oc`) would clamp at the far end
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
        // FM at 29 MHz +/- 2 MHz (the deviation is cut to the 1 MHz room below the 30 MHz shape
        // limit)
        let gf = Gen { f_uhz: hz(29), ..g };
        let m = fm(2_000_000, 10);
        assert_eq!(amp_oc_mod(&c, &gf, &m), m30);
        assert_mod_unclamped(&c, &gf, &m, 10_000);
        // FM well below the flat end keeps 5000
        let gl = Gen { f_uhz: hz(10), ..g };
        assert_eq!(amp_oc_mod(&c, &gl, &fm(1_000_000, 10)), 5000);
        // the range limit is the minimum of the limits at the ends and the knots (the end is not
        // the minimum alone)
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
            let peak = one_step(&c, &g, &m, 250);
            let trough = one_step(&c, &g, &m, 750);
            assert_eq!(u64::from(peak.gain), cg, "d={d}");
            let want = cg * (1000 - u64::from(d)) / (1000 + u64::from(d));
            assert!(u64::from(trough.gain).abs_diff(want) <= 1, "d={d} {} {want}", trough.gain);
            assert_eq!(peak.phase, regs(&c, &g).phase);
            for t in 0..1000 {
                assert!(one_step(&c, &g, &m, t).gain <= peak.gain);
                assert!(one_step(&c, &g, &m, t).gain >= trough.gain);
            }
        }
        let flat = am(0, 10);
        assert!((0..1000).all(|t| u64::from(one_step(&c, &g, &flat, t).gain) == cg));
        assert_eq!(one_step(&c, &g, &am(1000, 10), 750).gain, 0);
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
                assert!(one_step(&c, &g, &m, t).gain <= cg);
            }
        }
    }

    fn fm(dev_hz: u32, rate_dhz: u16) -> GenMod {
        let mut m = GenMod::new();
        m.mode = ModMode::Fm;
        m.set_dev_hz(dev_hz);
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
        assert_eq!(one_step(&c, &g, &m, 0).phase, cs);
        assert_eq!(one_step(&c, &g, &m, 500).phase, cs);
        assert_eq!(one_step(&c, &g, &m, 250).phase, cs + ds);
        assert_eq!(one_step(&c, &g, &m, 750).phase, cs - ds);
        for t in 0..1000 {
            let p = one_step(&c, &g, &m, t).phase;
            assert!(p >= cs - ds && p <= cs + ds);
        }
    }

    #[test]
    fn fm_clamps_at_shape_limits() {
        let c = cal();
        // sine max 30 MHz: carrier 29 MHz + 5 MHz deviation is held to the 1 MHz room
        let g = mg(29_000_000);
        let m = fm(5_000_000, 10);
        let hi = one_step(&c, &g, &m, 250).phase;
        assert!(hi <= phase_step(MAX_UHZ) && hi >= phase_step(30_000_000_000_000) - 1);
        let lo = one_step(&c, &g, &m, 750).phase;
        assert!(f_of(lo) > 27.99e12 && f_of(lo) < 28.01e12);
        // carrier 1 Hz, deviation 10 Hz: lower end stays at MIN_UHZ
        let g = mg(1);
        let m = fm(10, 10);
        assert_eq!(
            one_step(&c, &g, &m, 750).phase,
            phase_step(MIN_UHZ).max(phase_step(1_000_000 - 900_000))
        );
        // ramp max 1 MHz
        let g = Gen { shape: Shape::Ramp { symmetry: 500 }, ..mg(900_000) };
        let m = fm(500_000, 10);
        assert!(one_step(&c, &g, &m, 250).phase <= phase_step(1_000_000_000_000));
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
            // the register holds period - 1; the phase step is rounded: up to 1e-8 of the clocks
            // above the nominal count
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
