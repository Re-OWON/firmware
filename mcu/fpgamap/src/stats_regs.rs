//! The FPGA reciprocal-counter stats rows (the register map 0xF0-0xF9, the stats notes) behind the
//! `Bus`: snap, read the events / ticks pair of a channel. Split from `measure` so that module
//! (pure measurement math) names no bus; it re-exports `snap_stats`, `read_freq_pair`,
//! `read_stats`.
use crate::Bus;
use crate::measure::{COUNTER_CLOCK_HZ, StatsRaw};
use crate::regs;

// Interface v3 stats rows of one channel (the register map, 0xF2-0xF5 CH1, 0xF6-0xF9 CH2): the
// counter pair (events, ticks), each a generated `Read32` (regs::EVENTS_CH / TICKS_CH, low row
// first, masked to its generated width). The record extremes come from the take (LevelResult::min /
// max).

// counter_milli_hz multiplies the events by the clock in mHz: the widest count of the register table must fit u64
const _: () =
    assert!((regs::EVENTS_CH[0].mask() as u64).checked_mul(COUNTER_CLOCK_HZ * 1000).is_some());

/// Latch every stats row of both channels at once: events and ticks of one read belong
/// to one counter window (two rows read apart could otherwise pair two windows).
pub fn snap_stats<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_STATS_SNAP);
}

/// Reciprocal-counter pair (events, ticks) of channel `ch` from the last snap_stats.
pub fn read_freq_pair<B: Bus>(bus: &mut B, ch: usize) -> (u32, u32) {
    (bus.read32(regs::EVENTS_CH[ch & 1]), bus.read32(regs::TICKS_CH[ch & 1]))
}

/// Counter of channel `ch` from the last snap_stats.
pub fn read_stats<B: Bus>(bus: &mut B, ch: usize) -> StatsRaw {
    let (events, ticks) = read_freq_pair(bus, ch);
    StatsRaw { events, ticks }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use fpga_model::{Answers, RegFile};
    use std::vec::Vec;

    /// Snap first, then the counter rows of the asked channel only (low word first, bits above the row width masked); no other row.
    #[test]
    fn stats_snap_then_counter_rows_of_the_channel() {
        // reads return the rows below, every other row 0; every access logged
        let mut b = RegFile::with(Answers::new(&[
            (regs::addr::EVENTS_HI_CH2, 0xFFFF), // bits above the row width ignored
            (regs::addr::EVENTS_LO_CH2, 0x0042),
            (regs::addr::TICKS_HI_CH2, 0xFFFF),
            (regs::addr::TICKS_LO_CH2, 0xFFFF),
        ]));
        snap_stats(&mut b);
        let s = read_stats(&mut b, 1);
        assert_eq!(b.log()[0], ('w', regs::addr::CMD_STATS_SNAP, 0), "snap before any stats read");
        let reads: Vec<u8> = b.log().iter().filter(|e| e.0 == 'r').map(|e| e.1).collect();
        assert_eq!(
            reads,
            [
                regs::addr::EVENTS_LO_CH2,
                regs::addr::EVENTS_HI_CH2,
                regs::addr::TICKS_LO_CH2,
                regs::addr::TICKS_HI_CH2
            ]
        );
        assert_eq!(
            (s.events, s.ticks),
            (regs::EVENTS_CH2.mask() & 0xFFFF_0042, regs::TICKS_CH2.mask())
        );
    }
}
