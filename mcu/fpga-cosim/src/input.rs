//! The board between the connectors and the ADC: signals in volts become ADC codes by the relays,
//! the gain and the offset DAC that the firmware wrote. The relays and the DAC follow a write at
//! once, and both halves of a single channel sample at the same instant.
use regs::fe_ch;
use std::format;
use std::string::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Dc = 0,
    Sine = 1,
    Square = 2,
}

/// A signal at a connector: `volts` = the level of a DC signal, else peak to peak around 0 V. A
/// frequency whose period is no whole number of 8 ns is not locked to the core clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signal {
    pub shape: Shape,
    pub volts: f64,
    pub hz: f64,
}

/// Standard deviations in ADC codes: a part that is new at every core clock, and one that stays
/// for 64 of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputNoise {
    pub white: f64,
    pub slow: f64,
}

/// The way of a channel to its ADC at one setting of attenuator and gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputRange {
    pub codes_per_volt: f64,
    /// ADC code of 0 V at the offset DAC word 0, and what each step of the word adds.
    pub dac_zero_code: f64,
    pub codes_per_dac_step: f64,
    /// With the bandwidth limit off, on.
    pub noise: [InputNoise; 2],
}

/// Attenuator bit (8) + gain code (0 to 7).
const RANGE_SETTINGS: usize = 16;

/// What the board has at each setting; None = a setting that no range uses.
#[derive(Clone, Debug, Default)]
pub struct InputBoard([[Option<InputRange>; RANGE_SETTINGS]; 2]);

impl InputBoard {
    pub fn set(&mut self, channel: usize, atten: u8, gain_code: u8, range: InputRange) {
        self.0[channel][usize::from(atten) * 8 + usize::from(gain_code)] = Some(range);
    }
}

/// One ADC input as the model takes it.
#[derive(Debug)]
pub(crate) struct AdcInput {
    pub(crate) signal: Signal,
    pub(crate) codes_per_volt: f64,
    pub(crate) zero_code: f64,
    pub(crate) noise: InputNoise,
}

/// The rows of the front end as last written.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FrontEndRows {
    fe: [u16; 2],
    offset: [u16; 2],
    ch_enable: u16,
}

impl FrontEndRows {
    /// Takes a bus write; true = it changed the way of a signal to the ADC.
    pub(crate) fn written(&mut self, reg: u8, value: u16) -> bool {
        let rows = [regs::FE_CH[0], regs::FE_CH[1], regs::OFFSET_CH[0], regs::OFFSET_CH[1]];
        let row = match rows.iter().position(|row| row.addr() == reg) {
            Some(k @ 0..2) => &mut self.fe[k],
            Some(k) => &mut self.offset[k - 2],
            None if reg == regs::CH_ENABLE.addr() => &mut self.ch_enable,
            None => return false,
        };
        core::mem::replace(row, value) != value
    }

    /// What ADC inputs a and b carry. With one channel on, both sample that one.
    pub(crate) fn inputs(
        &self,
        board: &InputBoard,
        signals: &[Signal; 2],
    ) -> Result<[AdcInput; 2], String> {
        let input = |c: usize| -> Result<AdcInput, String> {
            let fe = self.fe[c];
            let (atten, gain) = (fe_ch::ATTEN.get(fe), fe_ch::GAIN.get(fe));
            let range = board.0[c][usize::from(atten * 8 + gain)].ok_or_else(|| {
                format!("CH{}: the board has no range with attenuator {atten}, gain {gain}", c + 1)
            })?;
            let dc_coupled = fe_ch::COUPLING.get(fe) & 1 == 1;
            let passes = dc_coupled || signals[c].shape != Shape::Dc;
            Ok(AdcInput {
                signal: signals[c],
                codes_per_volt: if passes { range.codes_per_volt } else { 0.0 },
                zero_code: range.dac_zero_code
                    + range.codes_per_dac_step * f64::from(self.offset[c]),
                noise: range.noise[usize::from(fe_ch::BW_LIMIT.get(fe))],
            })
        };
        let [a, b] = match self.ch_enable & 3 {
            1 => [0, 0],
            2 => [1, 1],
            _ => [0, 1],
        };
        Ok([input(a)?, input(b)?])
    }
}
