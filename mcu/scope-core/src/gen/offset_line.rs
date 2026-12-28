//! The offset line of the generator record: open-circuit mV x0 -> GEN_BAND_REF code y0, x1 -> y1
//! (`GenCal::line`).

use super::BAND_PWM_PERIOD;
use crate::num::cold::div_round;

/// TABLE.BIN offset of the line: x0, y0, x1, y1 as i32.
pub(crate) const OFS_LINE: usize = 0x690;

/// The line of a record whose i32 at a TABLE.BIN offset is `i`; None if a code is no PWM high count
/// of `BAND_PWM_PERIOD` (erased or damaged record).
pub(crate) fn parse(i: impl Fn(usize) -> i32) -> Option<[i32; 4]> {
    let line @ [_, y0, _, y1] = [0, 4, 8, 12].map(|o| i(OFS_LINE + o));
    let pwm = 0..i32::from(BAND_PWM_PERIOD);
    (pwm.contains(&y0) && pwm.contains(&y1)).then_some(line)
}

/// GEN_BAND_REF code for an open-circuit offset, clamped to the PWM range. The code at 0 mV is also
/// the one with the generator off (`fe::GenOff`). A line whose points share one voltage has the
/// first one's code everywhere: `GenCal` refuses such a record, the front end, which needs only the
/// code at 0 mV, takes it.
pub(crate) fn code(line: [i32; 4], o_mv: i32) -> u16 {
    let [x0, y0, x1, y1] = line.map(i64::from);
    let rise = if x0 == x1 { 0 } else { div_round((i64::from(o_mv) - x0) * (y1 - y0), x1 - x0) };
    (y0 + rise).clamp(0, i64::from(BAND_PWM_PERIOD) - 1) as u16
}
