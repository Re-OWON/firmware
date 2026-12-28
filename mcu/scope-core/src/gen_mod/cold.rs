//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// log2(f) in Q16 (f >= 1): integer part from the leading bit, fraction by the inverse of the
/// 16-segment table.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn log2_q16(f: u64) -> i64 {
    #[cfg(test)]
    crate::num::div_hit(1);
    let f = f.max(1);
    let int = 63 - f.leading_zeros();
    let mant = if int >= 16 { f >> (int - 16) } else { f << (16 - int) } as u32;
    let k = (0..16).rev().find(|&k| POW2_Q16[k] <= mant).unwrap_or(0);
    let (lo, hi) = (POW2_Q16[k], POW2_Q16[k + 1]);
    let part = u64::from(mant - lo) * 4096 / u64::from(hi - lo);
    (i64::from(int) << 16) + (k as i64) * 4096 + part as i64
}

/// Phase step and gain of the modulation at the position `frac` of its period (0 ..= 1 <<
/// `FRAC_BITS`). Off and Burst return the carrier values of `regs`. Sweep: g.f_uhz -> m.stop_hz
/// (linear or log), gain from the flatness line at the instantaneous frequency. AM: gain =
/// carrier x (1 + d s) / (1 + d), the peak is the set amplitude. FM: phase = carrier + deviation
/// x s (m.dev_hz, kept inside the shape's range). `amp_mv` = `mod_amplitude` of the
/// same settings.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_step(cal: &GenCal, g: &Gen, m: &GenMod, amp_mv: NonZeroU16, frac: u32) -> ModStep {
    let max = g.shape.max_uhz();
    let fc = g.f_clamped();
    let a = u32::from(amp_mv.get());
    let carrier = ModStep { phase: phase_step(fc), gain: cal.gain(a, fc) };
    match m.mode {
        ModMode::Off | ModMode::Burst => carrier,
        ModMode::Sweep => {
            let f2 = sweep_stop(m, max);
            let f = sweep_f(m, fc, f2, frac);
            if m.log() {
                ModStep { phase: phase_step(f), gain: cal.gain(a, f) }
            } else {
                let (p1, p2) = (phase_step(fc) as i64, phase_step(f2) as i64);
                let p = p1 + (((p2 - p1) * i64::from(frac)) >> FRAC_BITS);
                ModStep { phase: p as u64, gain: cal.gain(a, f) }
            }
        }
        ModMode::Am => {
            let s = mod_wave(frac);
            let d = i64::from(m.depth.min(DEPTH_MAX));
            #[cfg(test)]
            crate::num::div_hit(1);
            let den = (1000 + d) * S_ONE;
            let num = i64::from(carrier.gain) * (1000 * S_ONE + d * s);
            ModStep { phase: carrier.phase, gain: ((num + den / 2) / den).clamp(0, 0xFFFF) as u16 }
        }
        ModMode::Fm => {
            let s = mod_wave(frac);
            let dev = fm_deviation(m.dev_hz, fc, max);
            #[cfg(test)]
            crate::num::div_hit(2);
            let p = phase_step(fc) as i64 + phase_step(dev) as i64 * s / S_ONE;
            let p = p.clamp(phase_step(MIN_UHZ) as i64, phase_step(max) as i64);
            let f = (fc as i64 + dev as i64 * s / S_ONE) as u64;
            ModStep { phase: p as u64, gain: cal.gain(a, f) }
        }
    }
}

/// The modulating wave s in -S_ONE..=S_ONE at the position `frac`.
pub(super) fn mod_wave(frac: u32) -> i64 {
    let idx = (frac >> (FRAC_BITS - TABLE_LEN.ilog2())) as usize % TABLE_LEN;
    (i64::from(sample(Shape::Sine, 0, idx)) - i64::from(MID)).clamp(-S_ONE, S_ONE)
}

/// The frequencies (uHz, lo..=hi) the modulation reaches around the (clamped) carrier fc of a
/// shape with `max_uhz`: Sweep fc..f2, FM fc -/+ deviation, the other modes the carrier only (AM
/// scales the carrier gain down).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_reach(fc_uhz: u64, max_uhz: u64, m: &GenMod) -> (u64, u64) {
    let fc = fc_uhz.clamp(MIN_UHZ, max_uhz);
    match m.mode {
        ModMode::Sweep => {
            let f2 = sweep_stop(m, max_uhz);
            (fc.min(f2), fc.max(f2))
        }
        ModMode::Fm => {
            let dev = fm_deviation(m.dev_hz, fc, max_uhz);
            (fc - dev, fc + dev)
        }
        ModMode::Off | ModMode::Burst | ModMode::Am => (fc, fc),
    }
}

/// Burst registers: count (1..=`burst_max_count`), period register = period in DAC clocks - 1
/// (the period is >= N cycles + 1 clock, <= 2^32 clocks), mode word. Burst mode: BURST (+ MANUAL
/// when the manual flag is set). Every other mode: 0. Every mode carries the noise level
/// `m.noise`.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn burst_regs(g: &Gen, m: &GenMod) -> BurstRegs {
    let count = m.count.clamp(1, burst_max_count(g.f_clamped()));
    let min = burst_min_clocks(count, g.f_clamped());
    let clocks = (u64::from(m.burst_us) * (DAC_HZ / 1_000_000)).max(min).min(1 << 32);
    // The register holds period - 1 (a burst starts every value + 1 clocks)
    let period = (clocks - 1) as u32;
    let n = u16::from(m.noise());
    let mode = match m.mode {
        ModMode::Off | ModMode::Sweep | ModMode::Am | ModMode::Fm => {
            regs::gen_mode::pack(0, 0, n, 0)
        }
        ModMode::Burst => regs::gen_mode::pack(1, u16::from(m.manual()), n, 0),
    };
    BurstRegs { mode, count, period }
}

/// Open-circuit amplitude (mV) of the setting for the modulation `m` (`gen::regs` takes the
/// carrier only): the limit is the minimum over the frequencies the mode reaches (`mod_reach`),
/// so the Sweep / FM gain never clamps at the far end and the amplitude stays constant for the
/// whole mode. `GenSettings` applies the same limit to the level when the mode, f2 or the carrier
/// changes, so `regs` of its `gen()` is already inside it. It depends on the settings and the
/// record only, not on the time: `mod_step` takes it as `amp_mv`.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn mod_amplitude(cal: &GenCal, g: &Gen, m: &GenMod) -> NonZeroU16 {
    let (lo, hi) = mod_reach(g.f_uhz, g.shape.max_uhz(), m);
    let limit = cal.flat_limit().max_mv_in(lo, hi); // the range holds the carrier
    let mv = g.load.open_circuit(i64::from(g.ampl_mv)).min(i64::from(limit));
    // the limit is at most the record's, a u16
    NonZeroU16::new(mv.max(1) as u16).unwrap_or(NonZeroU16::MIN)
}

/// Largest burst count (1..=65535) whose period, `burst_min_clocks`, fits `BURST_US_MAX` at
/// `f_uhz`: the period register holds 32 bits, so more cycles would cut the period below the
/// burst and the repeat would not be the one shown. One cycle is always allowed (below about 0.03
/// Hz even it is longer than the register).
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

/// `DAC_HZ` in uHz.
const DAC_UHZ: u64 = DAC_HZ * 1_000_000;
// `burst_min_clocks` multiplies the largest count by both without leaving 64 bits.
const _: () = {
    let n = u16::MAX as u64;
    assert!(n.checked_mul(DAC_UHZ).is_some() && n.leading_zeros() >= PHASE_BITS);
};

/// Shortest burst period in DAC clocks for `count` cycles at f_uhz, plus one clock.
#[inline(never)] // a copy in a caller would lie in the fast flash
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn burst_min_clocks(count: u16, f_uhz: u64) -> u64 {
    let f = f_uhz.clamp(MIN_UHZ, MAX_UHZ);
    let n = u64::from(count.max(1));
    let step = phase_step(f).max(1);
    // The larger of the nominal N x 125 MHz / f and the count at the rounded phase step.
    (n << PHASE_BITS).div_ceil(step).max((n * DAC_UHZ).div_ceil(f)) + 1
}

/// 2^(k/16) in Q16, k = 0..=16.
pub(super) static POW2_Q16: [u32; 17] = [
    65536, 68438, 71468, 74632, 77936, 81386, 84990, 88752, 92682, 96785, 101070, 105545, 110218,
    115098, 120194, 125515, 131072,
];

impl GenMod {
    /// Burst cycles 1..=`burst_max_count(f_uhz)`; the burst period follows UP to the new minimum
    /// at `f_uhz` (more cycles need a longer period; as a Cycles step on the screen does), in
    /// every mode (the period is its own field).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set_count(&mut self, n: u32, f_uhz: u64) {
        self.count = n.clamp(1, u32::from(burst_max_count(f_uhz))) as u16;
        self.set_burst_period_us(self.burst_us, f_uhz);
    }

    /// Burst period in us, clamped to [shortest for `count` cycles at `f_uhz` (+1 clock),
    /// BURST_US_MAX].
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set_burst_period_us(&mut self, us: u32, f_uhz: u64) {
        self.burst_us = us.max(self.burst_min_us(f_uhz)).min(BURST_US_MAX);
    }
}
