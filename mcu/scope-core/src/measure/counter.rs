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

    /// This pair, latched after a read `before_ms` after a change of the front end, has its first
    /// event later than every false one, a steady pair later than all but a single one: its last
    /// event is in the counter window (2 ticks) of the latch.
    pub fn counter_replaced(&self, before_ms: u32) -> bool {
        let span_ms = self.ticks.div_ceil(super::CLOCK_HZ / 1000);
        let false_ms = if self.counter_steady() { MANY_FALSE_EVENTS_MS } else { FALSE_EVENTS_MS };
        self.events != 0 && before_ms >= false_ms + 2 * COUNTER_TICK_MS + span_ms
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
/// A load of new edge levels can give a false event, up to the third one after a change (24 ticks):
/// the second level block can still hold the settling of the front end. One tick more for the start
/// of the FPGA with the new front end.
const FALSE_EVENTS_MS: u32 = 25 * COUNTER_TICK_MS;
/// The switching itself, and the new signal at edge levels that a block of the old one is in (up to
/// 16 ticks), can give any number of false events: they can look like a steady reading.
const MANY_FALSE_EVENTS_MS: u32 = 16 * COUNTER_TICK_MS;
/// One tick of the FPGA stats block (2^22 clocks): a signal with a longer period replaces a wrong
/// pair later, after up to 3 periods more.
const COUNTER_TICK_MS: u32 = 34;
/// The longest period the FPGA pairs (2^26 clocks); a slower signal has no reading.
const LONGEST_PERIOD_MS: u32 = 537;
/// Events of a steady reading in the counter window of 2 ticks.
const STEADY_EVENTS: u32 = 8;
/// A level block, 8 ticks.
pub const LEVEL_BLOCK_MS: u32 = 8 * COUNTER_TICK_MS;
/// A channel less tall (codes) in a level block has no edge levels, so no events.
pub const COUNTED_CODES: i32 = 16;
/// From this long after a change of the front end on a channel of `COUNTED_CODES` without a reading
/// has none to come: 2 of the longest periods after the last false event, and the window end.
pub const COUNTER_EMPTY_MS: u32 = FALSE_EVENTS_MS + 2 * LONGEST_PERIOD_MS + 2 * COUNTER_TICK_MS;

/// From this long after a change of the front end on a pair with a false event is replaced:
/// `period_ms` = the period of the last reading before the change (0 = none), taken for the one
/// still at the input.
pub const fn counter_passed_ms(period_ms: u32) -> u32 {
    let period_ms = if period_ms > LONGEST_PERIOD_MS { LONGEST_PERIOD_MS } else { period_ms };
    COUNTER_HOLD_MS + if period_ms > COUNTER_TICK_MS { 3 * period_ms } else { 0 }
}

/// From this long after a change of the front end on a pair counts that was not seen to replace
/// another. `period_ms` as for `counter_passed_ms`: when it is known a wrong pair is gone by
/// then. 0 = not known: 4 ticks and 3 of the longest periods after the last false event, because a
/// false event and the next real one read as any shorter period.
pub const fn counter_settled_ms(period_ms: u32) -> u32 {
    if period_ms == 0 {
        return FALSE_EVENTS_MS + 4 * COUNTER_TICK_MS + 3 * LONGEST_PERIOD_MS;
    }
    let passed_ms = counter_passed_ms(period_ms);
    if passed_ms > COUNTER_CLEAR_MS { passed_ms } else { COUNTER_CLEAR_MS }
}

/// The time from a change of the front end to a counter reading that counts, the wait of the last
/// look of the AUTO key: `before_ms` = the period of the last reading before the change,
/// `period_ms` = that of the signal the counter reads after it (0 = none). Too slow for a steady
/// reading, it counts once its pair is replaced (`StatsRaw::counter_replaced`), with a period below
/// 50 ms before `COUNTER_CLEAR_MS`.
pub fn counter_wait_ms(before_ms: u32, period_ms: u32) -> u32 {
    let passed_ms = counter_passed_ms(before_ms);
    let slow = period_ms >= 2 * COUNTER_TICK_MS / STEADY_EVENTS;
    if slow { passed_ms.max(COUNTER_CLEAR_MS) } else { passed_ms }
}
