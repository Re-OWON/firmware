//! The FPGA reciprocal-counter stats rows (the register map 0xF0-0xF9, the stats notes) behind the
//! `Bus`: snap, read the events / ticks pair of a channel. Split from `measure` so that module
//! (pure measurement math) names no bus.
use crate::Bus;
use crate::regs;
use scope_core::channel::ChannelId;
use scope_core::measure::{CLOCK_HZ, StatsRaw};

// Interface v3 stats rows of one channel (the register map, 0xF2-0xF5 CH1, 0xF6-0xF9 CH2): the
// counter pair (events, ticks), each a generated `ReadWide<2>` (regs::EVENTS_CH / TICKS_CH, low row
// first, masked to its generated width). The record extremes come from the take (SignalLevels::min
// / max).

// counter_milli_hz multiplies the events by the clock in mHz: the widest count of the register
// table must fit u64
const _: () = assert!(regs::EVENTS_CH[0].mask().checked_mul(CLOCK_HZ as u64 * 1000).is_some());

/// Latch every stats row of both channels at once: events and ticks of one read belong
/// to one counter window (two rows read apart could otherwise pair two windows).
pub fn snap_stats<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_STATS_SNAP);
}

/// Reciprocal-counter pair (events, ticks) of channel `ch` from the last snap_stats.
pub fn read_stats<B: Bus>(bus: &mut B, ch: ChannelId) -> StatsRaw {
    StatsRaw {
        events: bus.read_wide(regs::EVENTS_CH[ch.index()]) as u32,
        ticks: bus.read_wide(regs::TICKS_CH[ch.index()]) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use fpga_model::{Answers, RegFile};
    use std::vec::Vec;

    /// Snap first, then the counter rows of the asked channel only (low word first, bits above the
    /// row width masked); no other row.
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
        let s = read_stats(&mut b, ChannelId::Ch2);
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
            ((regs::EVENTS_CH2.mask() & 0xFFFF_0042) as u32, regs::TICKS_CH2.mask() as u32)
        );
        // channel 0 reads the CH1 rows, not CH2's
        let mut b = RegFile::with(Answers::new(&[
            (regs::addr::EVENTS_LO_CH1, 0x0007),
            (regs::addr::TICKS_LO_CH1, 0x0009),
            (regs::addr::EVENTS_LO_CH2, 0x0042),
        ]));
        let s = read_stats(&mut b, ChannelId::Ch1);
        assert_eq!((s.events, s.ticks), (7, 9));
    }
}
