//! The Trend lane's value and row scales, and what its owner does to a Mask test.
use super::{Hold, HoldMode};
use crate::measure::Kind;

/// The trace rows of the Trend lane (inside the frame's Y_BOTTOM..=Y_TOP, leaving the label rows'
/// margin).
pub const TREND_ROW_LOW: i32 = -90;
pub const TREND_ROW_HIGH: i32 = 90;

/// The row of `v` on the scale lo..=hi (a value outside is clamped; lo == hi = the middle row 0).
pub fn trend_row(v: i32, lo: i32, hi: i32) -> i8 {
    if hi <= lo {
        return 0;
    }
    let (v, span) = (i64::from(v.clamp(lo, hi)) - i64::from(lo), i64::from(hi) - i64::from(lo));
    let rows = i64::from(TREND_ROW_HIGH - TREND_ROW_LOW);
    (i64::from(TREND_ROW_LOW) + (v * rows + span / 2) / span) as i8
}

/// The raw statistics number of measurement type `kind` (measure::raw: uV / ps / mHz / nano-units)
/// as a Trend
/// ring value (i32): levels stay uV, frequencies are Hz and times ns (rounded), so the ring spans
/// +-2147 V, 2.1 GHz and 2.1 s; beyond that it saturates. A level of AxB and the apparent power
/// count in the milli-codes of `math_unit`, the Math unit while the Source is Math (a change of it
/// restarts the ring).
/// HYPOTHESIS: the Trend trace needs no resolution below 1 Hz / 1 ns; a signal below ~1 Hz drawing
/// as steps of 1 Hz shows it wrong (the labels show the statistics' exact values).
pub fn trend_scaled(kind: Kind, raw: i64, math_unit: Option<crate::chan_math::Unit>) -> i32 {
    use crate::chan_math::Unit;
    use Kind::{Delay, Fall, Freq, NegWidth, Period, PosWidth, Rise};
    let v = match kind {
        _ if kind.is_level() || kind == Kind::Apparent => match math_unit {
            Some(Unit::Product(v)) => raw / crate::measure::product_step(v).max(1),
            _ => raw,
        },
        Freq | Period | Rise | Fall | PosWidth | NegWidth => {
            (raw.saturating_add(500) / 1000).max(0)
        }
        // ps -> ns, signed, rounded half away from zero
        Delay => raw.saturating_add(if raw < 0 { -500 } else { 500 }) / 1000,
        _ => raw,
    };
    crate::num::sat_i32(v)
}

impl Hold {
    /// Channel 2 came on beside Trend, which ends Mask (`UserSettings::normalize`): noted as a
    /// Setup change is. Trend that was not on in the last run is a key press with its own note.
    pub fn trend_ends_mask(&mut self) {
        if self.tags.mode == HoldMode::Mask && self.trend_owner() {
            self.leave_mask();
        }
    }

    /// Mask ends without a Hold key: the mode is Normal, `take_mask_off` says so.
    pub(super) fn leave_mask(&mut self) {
        self.tags.mode = HoldMode::Normal;
        self.tags.mask_off = true;
        self.reset();
    }
}
