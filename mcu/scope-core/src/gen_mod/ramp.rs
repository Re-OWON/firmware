//! The slope table of the generator's ramp (`Ramp` in the FPGA) for Sweep, AM and FM: one
//! modulation period cut into segments, each a straight line between two values of `mod_step`.
//! The FPGA plays the table without the MCU; the bus writes are `fpgamap::gen::ModRun`.
use super::*;

/// Fraction bits of the step slope and of the gain slope.
const STEP_FRACTION: u32 = 8;
const GAIN_FRACTION: u32 = 12;
/// Width of the two slopes in the table, sign included.
const STEP_SLOPE_BITS: u32 = 40;
const GAIN_SLOPE_BITS: u32 = 24;
/// Segments of one period: the table holds 128; 64 meet a sine within 0.13 % between their ends.
const SEGMENTS: core::ops::RangeInclusive<u32> = 64..=128;
/// DAC clocks of one tick: the ramp needs 8 to prepare the next one, the row holds 16 bits.
const TICK_CLOCKS_MIN: u32 = 8;
const TICK_CLOCKS_MAX: u32 = 1 << 16;
/// Fewest ticks in a period: with fewer than 390 the step slope of FM with 15 MHz deviation leaves
/// its word.
const PERIOD_TICKS_MIN: u32 = 500;
/// Ticks per segment of a slow modulation; twice as many above `LONG_PERIOD`, where the tick would
/// leave its 16 bits. More ticks add rounding error to a segment end (half a slope unit per tick).
const TICKS: u32 = 1000;
const LONG_PERIOD: u64 = 6_400_000_000;
/// Tick counts tried per segment count.
const TICKS_TRIED: u32 = 32;

/// How the ramp divides one modulation period; every field is a count (the rows hold count - 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RampTiming {
    pub segments: u32,
    /// Ticks per segment.
    pub ticks: u32,
    /// DAC clocks per tick.
    pub clocks: u32,
}

impl RampTiming {
    /// The division closest to a period of `period` DAC clocks (`GenMod::period_clocks`).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn of(period: u64) -> RampTiming {
        let most = if period > LONG_PERIOD { 2 * TICKS } else { TICKS };
        let mut best = RampTiming { segments: 0, ticks: 0, clocks: 0 };
        let mut best_error = u64::MAX;
        for segments in SEGMENTS.rev() {
            #[cfg(test)]
            crate::num::div_hit(2);
            // at most 1.25e10 clocks / 64
            let clocks = (period / u64::from(segments)) as u32;
            let top = (clocks / TICK_CLOCKS_MIN).min(most);
            let least = PERIOD_TICKS_MIN
                .div_ceil(segments)
                .max(clocks.div_ceil(TICK_CLOCKS_MAX))
                .max((top + 1).saturating_sub(TICKS_TRIED));
            for ticks in (least..=top).rev() {
                #[cfg(test)]
                crate::num::div_hit(1);
                let t = RampTiming { segments, ticks, clocks: (clocks + ticks / 2) / ticks };
                let error = t.period().abs_diff(period);
                if error < best_error {
                    (best, best_error) = (t, error);
                }
            }
            if best_error == 0 {
                break;
            }
        }
        best
    }

    /// DAC clocks of one period.
    pub(super) fn period(&self) -> u64 {
        u64::from(self.segments) * u64::from(self.ticks) * u64::from(self.clocks)
    }
}

impl GenMod {
    /// Modulation period in DAC clocks (Sweep, AM, FM; the others have none).
    pub(super) fn period_clocks(&self) -> u64 {
        match self.mode() {
            ModMode::Sweep => u64::from(self.sweep_ms.get()) * (DAC_HZ / 1000),
            _ => {
                let rate = u64::from(self.rate_dhz.get());
                #[cfg(test)]
                crate::num::div_hit(1);
                (DAC_HZ * 10 + rate / 2) / rate
            }
        }
    }
}

/// The table of one setting, built segment by segment (`segment`), so the caller spreads it over
/// its passes. The settings must be the same for every segment.
#[derive(Clone, Copy, Debug)]
pub struct RampTable {
    pub timing: RampTiming,
    amp_mv: NonZeroU16,
    /// Segments built.
    built: u32,
    /// Step and gain at the end of the last built segment as the ramp reaches them, with their
    /// fraction bits.
    step: i64,
    /// 16 bits and `GAIN_FRACTION`.
    gain: i32,
}

impl RampTable {
    /// `m` = Sweep, AM or FM.
    pub fn new(cal: &GenCal, g: &Gen, m: &GenMod) -> RampTable {
        RampTable::with_timing(cal, g, m, RampTiming::of(m.period_clocks()))
    }

    pub(super) fn with_timing(cal: &GenCal, g: &Gen, m: &GenMod, timing: RampTiming) -> RampTable {
        let amp_mv = mod_amplitude(cal, g, m);
        let start = mod_step(cal, g, m, amp_mv, 0);
        RampTable {
            timing,
            amp_mv,
            built: 0,
            step: (start.phase as i64) << STEP_FRACTION,
            gain: i32::from(start.gain) << GAIN_FRACTION,
        }
    }

    /// Phase step and gain after the segments built: before the first one the values the period
    /// starts with (the rows gen_phase and gen_gain).
    pub fn reached(&self) -> ModStep {
        ModStep {
            phase: (self.step >> STEP_FRACTION) as u64,
            gain: (self.gain >> GAIN_FRACTION) as u16,
        }
    }

    /// The four gen_slope words of the next segment; None = the table is complete.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn segment(&mut self, cal: &GenCal, g: &Gen, m: &GenMod) -> Option<[u16; 4]> {
        let RampTiming { segments, ticks, .. } = self.timing;
        if self.built >= segments {
            return None;
        }
        self.built += 1;
        #[cfg(test)]
        crate::num::div_hit(1);
        let end = mod_step(cal, g, m, self.amp_mv, (self.built << FRAC_BITS) / segments);
        let step =
            slope(&mut self.step, (end.phase as i64) << STEP_FRACTION, ticks, STEP_SLOPE_BITS);
        let mut reached = i64::from(self.gain);
        let gain =
            slope(&mut reached, i64::from(end.gain) << GAIN_FRACTION, ticks, GAIN_SLOPE_BITS);
        // between two gains, or past one by half the ticks: 29 bits
        self.gain = reached as i32;
        let mid = (step >> 32 & 0xFF) as u16 | ((gain & 0xFF) as u16) << 8;
        Some([step as u16, (step >> 16) as u16, mid, (gain >> 8) as u16])
    }
}

/// The slope per tick that brings `value` to `target` in `ticks` ticks, held inside a signed word
/// of `bits` bits. What rounding or the word leaves over stays in `value` and so goes into the next
/// slope.
#[cfg_attr(target_os = "none", optimize(size))] // as `segment`
fn slope(value: &mut i64, target: i64, ticks: u32, bits: u32) -> i64 {
    #[cfg(test)]
    crate::num::div_hit(1);
    let ticks = i64::from(ticks);
    let limit = 1i64 << (bits - 1);
    let slope = (2 * (target - *value) + ticks).div_euclid(2 * ticks).clamp(-limit, limit - 1);
    *value += slope * ticks;
    slope
}
