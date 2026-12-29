//! When a reading of the FPGA frequency counter counts after a change of the front end (the FPGA
//! rules: docs/developer/37-stats.md).
use super::StatsRaw;

impl StatsRaw {
    /// The counter's clocks without its events: a reading that can be from a change of the input.
    pub fn counter_unsure(&self) -> bool {
        self.events == 0 && self.ticks != 0
    }

    /// The counter's events span its window (2^23 clocks) as steady ones do.
    pub fn counter_steady(&self) -> bool {
        self.events >= STEADY_EVENTS && self.ticks >= 3 << 21
    }
}

/// No counter value for this long after a change of the channel's front end: the FPGA edge levels
/// follow the new signal after at most 16 ticks and the last pair with a false event is replaced 4
/// ticks later (671 ms), if the new signal gives events. 3 level blocks (805 ms): the first one
/// after the change can hold the settling of the front end, so the extremes read then are of a
/// later one.
pub const COUNTER_HOLD_MS: u32 = 810;
/// Without events that pair stays until 16 whole ticks have none: up to 40 ticks (1343 ms).
pub const COUNTER_CLEAR_MS: u32 = 1400;
/// One tick of the FPGA stats block (2^22 clocks): a signal with a longer period replaces a wrong
/// pair later, after up to 3 periods more.
const COUNTER_TICK_MS: u32 = 33;
/// The longest period the FPGA pairs (2^26 clocks); a slower signal has no reading.
const LONGEST_PERIOD_MS: u32 = 537;
/// Events of a steady reading in the counter window of 2 ticks.
const STEADY_EVENTS: u32 = 8;

/// The hold of the counter reading after a change of the front end: `period_ms` = the period of the
/// last reading before it (0 = none), taken for the one still at the input.
pub const fn counter_hold_ms(period_ms: u32) -> u32 {
    let period_ms = if period_ms > LONGEST_PERIOD_MS { LONGEST_PERIOD_MS } else { period_ms };
    COUNTER_HOLD_MS + if period_ms > COUNTER_TICK_MS { 3 * period_ms } else { 0 }
}

/// The time from a change of the front end to a counter reading that counts, the wait of a pass of
/// the AUTO key: `before_ms` = the period of the last reading before the change, `period_ms` = that
/// of the signal the counter reads after it (0 = none). Too slow for a steady reading, it counts
/// from `COUNTER_CLEAR_MS` on.
pub fn counter_wait_ms(before_ms: u32, period_ms: u32) -> u32 {
    let hold_ms = counter_hold_ms(before_ms);
    let slow = period_ms >= 2 * COUNTER_TICK_MS / STEADY_EVENTS;
    if slow { hold_ms.max(COUNTER_CLEAR_MS) } else { hold_ms }
}
