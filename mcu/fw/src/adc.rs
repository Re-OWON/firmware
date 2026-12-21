//! Battery monitor ADC (docs/16-usb-scpi 'Self power-offs ... power diagnostics'; ../docs/10 pin table):
//!   ADC0 channel 15 = PC5 = battery divider (the stock monitor's inserted conversion, 0x080401D8, average of 200),
//!   ADC0 channel 17 = VREFINT (1.20 V nominal) -> VDDA_mV = 1200 * 4095 / raw17,
//!   battery_mV = raw15 * VDDA_mV / 4095 * k, k = 1.459 (permille 1459: INFERRED, sr-line calibration against the cell,
//!   docs/16-usb-scpi 'k 1459'; one meter reading refines it: k_new = k * meter_mV / battery_mV).
//!   PB0 = external power sense, input with pull-up: 0 = USB/charger power present (../docs/10 pin table, docs/16-usb-scpi).
//! Regular group, one channel per conversion, software trigger (ETERC + ETSRC = SWRCST), longest sample time
//! (239.5 cycles), ADC clock = APB2 / 16 = 7.5 MHz: 239.5 cycles = 32 us >= the 17.1 us minimum sample time of VREFINT
//! (measured: raw 1462 vs 1597 at APB2/8 = 16 us; cause HYPOTHESIS: short sample, ch15 carry-over or TSVREN
//! settling - all three fixes went in together). TSVREN is set before calibration and left to settle
//! (>= 10 us startup; 100 us here); the first conversion after a channel switch is discarded (sample cap carries the
//! previous channel). Every wait is bounded: a stuck ADC returns an error.

use crate::ports::{PortB, PortC};
use gd32f3::gd32f303 as pac;

const CHANNEL_BATTERY: u8 = 15;
const CHANNEL_VREFINT: u8 = 17;
const VREFINT_MV: u32 = 1200;
/// Divider ratio x1000 (INFERRED, see module doc).
pub const BATTERY_K_PERMILLE: u32 = 1459;
const FULL_SCALE: u32 = 4095;
/// SPT = 0b111: 239.5 ADC cycles (~32 us at 7.5 MHz).
const SAMPLE_239_5: u8 = 0b111;
/// ETSRC = 0b111: software trigger SWRCST for the regular group.
const ETSRC_SWRCST: u8 = 0b111;
/// ADCPSC[2] = 1 with ADCPSC[1:0] = 0b11 (CFG1 ADCPSC[3] = 0, set explicitly): CK_APB2 / 16 (GD32F30x RCU_CKADC_CKAPB2_DIV16).
const ADCPSC_LOW_DIV16: u8 = 0b11;
/// Bound for every wait (cycles of the polling loop; a conversion takes ~34 us = ~4000 CPU cycles).
const WAIT_LOOPS: u32 = 200_000;
/// Samples averaged per reading.
pub const AVERAGE: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdcError {
    Calibration,
    Conversion,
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
    pub fn new(adc: pac::ADC0, rcu: &pac::RCU, gpiob: &PortB, gpioc: &PortC) -> Result<Self, AdcError> {
        rcu.apb2en.modify(|_, w| w.pben().set_bit().pcen().set_bit().adc0en().set_bit());
        rcu.cfg1.modify(|_, w| w.adcpsc_3().clear_bit());
        rcu.cfg0.modify(|_, w| unsafe { w.adcpsc_2().set_bit().adcpsc_1_0().bits(ADCPSC_LOW_DIV16) });
        // PC5 analog input (CTL0 nibble 5 = 0b0000; PC3, the removed drift sensor, stays at its reset mode).
        gpioc.set_pin_config(5, 0b0000);
        // PB0 input with pull-up: nibble 0 = 0b1000, OCTL bit 0 = 1 (pull-up) via BOP (atomic, PB1 = USB pull-up untouched).
        gpiob.set_pins(1);
        gpiob.set_pin_config(0, 0b1000);

        adc.ctl1.modify(|_, w| unsafe { w.tsvren().set_bit().eterc().set_bit().etsrc().bits(ETSRC_SWRCST) });
        adc.sampt0.modify(|_, w| unsafe { w.spt15().bits(SAMPLE_239_5).spt17().bits(SAMPLE_239_5) });
        adc.rsq0.modify(|_, w| unsafe { w.rl().bits(0) });
        adc.ctl1.modify(|_, w| w.adcon().set_bit());
        // >= 14 ADC clocks after ADCON before calibration (~2 us) and VREFINT startup after TSVREN (<= 10 us): 100 us here.
        cortex_m::asm::delay(12_000);
        adc.ctl1.modify(|_, w| w.rstclb().set_bit());
        wait(|| adc.ctl1.read().rstclb().bit_is_clear()).map_err(|_| AdcError::Calibration)?;
        adc.ctl1.modify(|_, w| w.clb().set_bit());
        wait(|| adc.ctl1.read().clb().bit_is_clear()).map_err(|_| AdcError::Calibration)?;
        Ok(BatteryAdc { adc })
    }

    fn convert(&self, channel: u8) -> Result<u32, AdcError> {
        self.adc.rsq2.modify(|_, w| unsafe { w.rsq0().bits(channel) });
        self.adc.stat.modify(|_, w| w.eoc().clear_bit());
        self.adc.ctl1.modify(|_, w| w.swrcst().set_bit());
        wait(|| self.adc.stat.read().eoc().bit_is_set()).map_err(|_| AdcError::Conversion)?;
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
    #[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
    pub fn read(&self, gpiob: &PortB) -> Result<Reading, AdcError> {
        let (vrefint_raw, vrefint_min, vrefint_max) = self.average(CHANNEL_VREFINT)?;
        let (battery_raw, _, _) = self.average(CHANNEL_BATTERY)?;
        let vdda_mv = if vrefint_raw < 256 { 0 } else { VREFINT_MV * FULL_SCALE / vrefint_raw };
        let battery_mv = battery_raw * vdda_mv / FULL_SCALE * BATTERY_K_PERMILLE / 1000;
        let external_power = gpiob.levels() & 1 == 0;
        Ok(Reading { battery_raw, vrefint_raw, vrefint_min, vrefint_max, vdda_mv, battery_mv, external_power })
    }

}

fn wait(done: impl Fn() -> bool) -> Result<(), ()> {
    for _ in 0..WAIT_LOOPS {
        if done() {
            return Ok(());
        }
    }
    Err(())
}
