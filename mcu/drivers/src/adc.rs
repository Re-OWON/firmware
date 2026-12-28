//! Battery monitor ADC. ADC0 channel 15 = PC5 = battery divider; channel 17 = VREFINT (1.20 V
//! nominal) -> VDDA_mV = 1200 * 4095 / raw17; battery_mV = raw15 * VDDA_mV / 4095 * k, k = 1.459
//! (`millivolts` below). HYPOTHESIS: k is the divider ratio; a calibration against the cell would
//! prove it. PB0 = external power sense, input with pull-up: 0 = USB/charger power present.
//! Regular group, software trigger (ETERC + ETSRC = SWRCST), longest sample time (239.5 cycles),
//! ADC clock = APB2 / 16 = 7.5 MHz: 239.5 cycles = 32 us >= the 17.1 us minimum sample time of
//! VREFINT. TSVREN is set before calibration and left to settle (start-up time at most 10 us;
//! 100 us here); the first conversion after a channel switch is discarded; every wait is bounded.

use crate::gpio::PinMode;
use crate::ports::{PortB, PortC};
use gd32f3::gd32f303 as pac;

const CHANNEL_BATTERY: u8 = 15;
const CHANNEL_VREFINT: u8 = 17;
/// SPT = 0b111: 239.5 ADC cycles (~32 us at 7.5 MHz).
const SAMPLE_239_5: u8 = 0b111;
/// ETSRC = 0b111: software trigger SWRCST for the regular group.
const ETSRC_SWRCST: u8 = 0b111;
/// ADCPSC[2] = 1 with ADCPSC[1:0] = 0b11 (CFG1 ADCPSC[3] = 0, set explicitly): CK_APB2 / 16
/// (GD32F30x RCU_CKADC_CKAPB2_DIV16).
const ADCPSC_LOW_DIV16: u8 = 0b11;
/// Bound for every wait (passes of the polling loop; a conversion takes 252 ADC cycles = 33.6 us at
/// 7.5 MHz = ~4000 CPU cycles).
/// A pass of `wait` is at least 3 CPU cycles (a register read and a test), so the bound is at least
/// 5 ms at 120 MHz (200 000 passes of 3 cycles; computed, not measured) = 150 conversion times; a
/// failing ADC blocks one wait for at most about that order, not for good.
const WAIT_LOOPS: u32 = 200_000;
/// Samples averaged per reading.
pub const AVERAGE: u32 = 16;

/// Internal reference voltage (nominal, mV).
const VREFINT_MV: u32 = 1200;
/// Battery divider ratio in per mille (see the module header).
const DIVIDER_PERMILLE: u32 = 1459;
/// Highest 12-bit conversion result.
const FULL_SCALE: u32 = 4095;
/// Supply range of the MCU (GD32F303 operating conditions, mV). A reference conversion that gives a
/// supply outside it is a failed conversion: the MCU would not run.
const SUPPLY_MV: core::ops::RangeInclusive<u32> = 2600..=3600;

/// Supply and battery voltage (mV) of one reading. None = the reference conversion failed, so there
/// is no reading (a failed one must not count as an empty battery).
pub fn millivolts(battery_raw: u32, vrefint_raw: u32) -> Option<(u32, u32)> {
    let supply_mv = (VREFINT_MV * FULL_SCALE).checked_div(vrefint_raw)?;
    SUPPLY_MV
        .contains(&supply_mv)
        .then(|| (supply_mv, battery_raw * supply_mv / FULL_SCALE * DIVIDER_PERMILLE / 1000))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdcError {
    Calibration,
    Conversion,
    /// The reference conversion gives no possible supply voltage.
    Reference,
}

pub struct Reading {
    pub battery_raw: u32,
    pub vrefint_raw: u32,
    /// Lowest / highest single VREFINT conversion of the average (VREFINT spread check).
    pub vrefint_min: u32,
    pub vrefint_max: u32,
    pub vdda_mv: u32,
    pub battery_mv: u32,
    /// PB0 low = external power present.
    pub external_power: bool,
}

pub struct BatteryAdc {
    adc: pac::ADC0,
}

impl BatteryAdc {
    pub fn new(
        adc: pac::ADC0,
        rcu: &pac::RCU,
        gpiob: &PortB,
        gpioc: &PortC,
    ) -> Result<Self, AdcError> {
        rcu.apb2en.modify(|_, w| w.pben().set_bit().pcen().set_bit().adc0en().set_bit());
        rcu.cfg1.modify(|_, w| w.adcpsc_3().clear_bit());
        // SAFETY: `bits` writes a raw field value: ADCPSC_LOW_DIV16 = 0b11 is a constant of this
        // file and fits the 2-bit ADCPSC[1:0] field; the ADC is switched on only after this setup
        // (`adcon` below).
        rcu.cfg0
            .modify(|_, w| unsafe { w.adcpsc_2().set_bit().adcpsc_1_0().bits(ADCPSC_LOW_DIV16) });
        // PC5 analog input (PC3, the removed drift sensor, stays at its reset mode).
        gpioc.set_mode(5, PinMode::InputAnalog);
        // PB0 input with pull-up (level high selects it; atomic, PB1 = USB pull-up untouched).
        gpiob.set_pins(1);
        gpiob.set_mode(0, PinMode::InputPull);

        // SAFETY: ETSRC_SWRCST = 0b111 is a constant of this file and fits the 3-bit ETSRC field.
        adc.ctl1.modify(|_, w| unsafe {
            w.tsvren().set_bit().eterc().set_bit().etsrc().bits(ETSRC_SWRCST)
        });
        // SAFETY: SAMPLE_239_5 = 0b111 is a constant of this file and fits the 3-bit SPT15 / SPT17
        // fields.
        adc.sampt0
            .modify(|_, w| unsafe { w.spt15().bits(SAMPLE_239_5).spt17().bits(SAMPLE_239_5) });
        // SAFETY: RL = 0 (one conversion in the regular sequence) fits the 4-bit RL field.
        adc.rsq0.modify(|_, w| unsafe { w.rl().bits(0) });
        adc.ctl1.modify(|_, w| w.adcon().set_bit());
        // At least 14 ADC clocks after ADCON before calibration (~2 us) and VREFINT startup after
        // TSVREN (<= 10 us): 100 us here.
        cortex_m::asm::delay(12_000);
        adc.ctl1.modify(|_, w| w.rstclb().set_bit());
        wait(AdcError::Calibration, || adc.ctl1.read().rstclb().bit_is_clear())?;
        adc.ctl1.modify(|_, w| w.clb().set_bit());
        wait(AdcError::Calibration, || adc.ctl1.read().clb().bit_is_clear())?;
        Ok(BatteryAdc { adc })
    }

    fn convert(&self, channel: u8) -> Result<u32, AdcError> {
        // SAFETY: `channel` comes only from `average`, called with CHANNEL_BATTERY (15) or
        // CHANNEL_VREFINT (17), both below 32 = the 5-bit RSQ0 field.
        self.adc.rsq2.modify(|_, w| unsafe { w.rsq0().bits(channel) });
        self.adc.stat.modify(|_, w| w.eoc().clear_bit());
        self.adc.ctl1.modify(|_, w| w.swrcst().set_bit());
        wait(AdcError::Conversion, || self.adc.stat.read().eoc().bit_is_set())?;
        Ok(self.adc.rdata.read().bits() & 0xFFF)
    }

    /// Mean, min, max of AVERAGE conversions; one discarded conversion first (channel switch).
    fn average(&self, channel: u8) -> Result<(u32, u32, u32), AdcError> {
        self.convert(channel)?;
        let (mut sum, mut min, mut max) = (0, u32::MAX, 0);
        for _ in 0..AVERAGE {
            let v = self.convert(channel)?;
            sum += v;
            min = min.min(v);
            max = max.max(v);
        }
        Ok((sum / AVERAGE, min, max))
    }

    /// `gpiob`: PB0 low = external power present (input with pull-up since `new`; an ISTAT read).
    /// Blocking cost: two `average` runs of 1 + AVERAGE conversions = 34 conversions of 33.6 us =
    /// 1.1 ms (computed from the
    /// sample time above); callers: the 2 s poll and each battery rule check (pass/battery.rs
    /// `reading`), never per band.
    pub fn read(&self, gpiob: &PortB) -> Result<Reading, AdcError> {
        let (vrefint_raw, vrefint_min, vrefint_max) = self.average(CHANNEL_VREFINT)?;
        let (battery_raw, _, _) = self.average(CHANNEL_BATTERY)?;
        let (vdda_mv, battery_mv) =
            millivolts(battery_raw, vrefint_raw).ok_or(AdcError::Reference)?;
        let external_power = gpiob.levels() & 1 == 0;
        Ok(Reading {
            battery_raw,
            vrefint_raw,
            vrefint_min,
            vrefint_max,
            vdda_mv,
            battery_mv,
            external_power,
        })
    }
}

/// Polls `done` for at most `WAIT_LOOPS` passes; `late` is the error of a wait that ran out.
fn wait(late: AdcError, done: impl Fn() -> bool) -> Result<(), AdcError> {
    for _ in 0..WAIT_LOOPS {
        if done() {
            return Ok(());
        }
    }
    Err(late)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_reference_conversion_is_no_reading() {
        assert_eq!(millivolts(3150, 1462), Some((3361, 3771)));
        for vrefint_raw in [0, 1, 255, 256, 1364, 1891, 4095] {
            assert_eq!(millivolts(3150, vrefint_raw), None, "raw {vrefint_raw}");
        }
    }
}
