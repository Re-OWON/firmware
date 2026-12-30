//! The option values a program decision hangs on, read by name: a method of `UserSettings`, or a
//! constant for an option that a caller compares with.

use super::values::{COUPLING_AC, OPTION_ON};
use super::{Probe, Setting, UserSettings};
use crate::acq::TrigKind;
use crate::channel::ChannelId;
use crate::measure::{self, LevelUnit};

/// Save > File > Type, in the order of its options.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum FileKind {
    /// The record as CSV.
    Wave,
    /// The screen as BMP.
    Image,
    /// The data log as CSV.
    Log,
    /// The decoded frames as CSV, while the scope runs.
    DecodeLog,
}

/// Backlight time (30s, 60s, 120s, Unlimited): Unlimited.
pub const BACKLIGHT_UNLIMITED: u8 = 3;
/// Shutdown time (10min, 30min, 60min, Unlimited): Unlimited.
pub const SHUTDOWN_UNLIMITED: u8 = 3;
/// Auto dim (Off, ...): Off.
pub const AUTO_DIM_OFF: u8 = 0;
/// Cursor Type (None, ...): no cursor line.
pub const CURSOR_NONE: u8 = 0;

impl UserSettings {
    pub fn file_kind(&self) -> FileKind {
        match self.get(Setting::FileKind) {
            1 => FileKind::Image,
            2 => FileKind::Log,
            3 => FileKind::DecodeLog,
            _ => FileKind::Wave,
        }
    }

    pub fn trigger_kind(&self) -> TrigKind {
        TrigKind::from_index(self.get(Setting::TriggerType))
    }

    /// Trigger Coupling AC.
    pub fn trigger_ac(&self) -> bool {
        self.get(Setting::TriggerCoupling) == COUPLING_AC
    }

    /// TRIG > Serial ID Ext.
    pub fn trigger_id_ext(&self) -> bool {
        self.get(Setting::TriggerIdExt) == OPTION_ON
    }

    /// TRIG > Serial Data On.
    pub fn trigger_data_on(&self) -> bool {
        self.get(Setting::TriggerDataOn) == OPTION_ON
    }

    /// The frequency counter readout is on.
    pub fn counter_on(&self) -> bool {
        self.get(Setting::Counter) == OPTION_ON
    }

    /// The Cursor menu has a line to move (Type is not None).
    pub fn cursor_type_on(&self) -> bool {
        self.get(Setting::CursorType) != CURSOR_NONE
    }

    /// The unit of the Source's levels in the readouts.
    pub fn level_unit(&self) -> LevelUnit {
        match self.measure_source() {
            measure::Source::Math => self.math_level_unit(),
            measure::Source::Channel(ch) => LevelUnit::Probe(self.probe(ch)),
        }
    }

    /// The unit of the Math values, which count at the probe tip: AxB by the two probes, a low-pass
    /// that of its channel, A+B and A-B amperes with two current probes.
    pub fn math_level_unit(&self) -> LevelUnit {
        use crate::chan_math::Op;
        let amp = ChannelId::each(|c| self.probe(c).amp());
        let amp = match (crate::chan_math::op_of(self.math()), amp) {
            (Some(Op::Mul), [false, false]) => return LevelUnit::SquareVolt,
            (Some(Op::Mul), [true, true]) => return LevelUnit::SquareAmpere,
            (Some(Op::Mul), _) => return LevelUnit::Watt,
            (Some(Op::Lpf1), [a, _]) | (Some(Op::Lpf2), [_, a]) => a,
            (_, [a, b]) => a && b,
        };
        LevelUnit::Probe(if amp { Probe::A1 } else { Probe::X1 })
    }
}
