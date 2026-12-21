//! The FPGA reciprocal-counter stats rows (docs/46 0xEF-0xFF, docs/37 'counter') behind the `Bus`: snap, read the
//! events / ticks pair of a channel. Split from `measure` so that module (pure measurement math) names no bus; it
//! re-exports `snap_stats`, `read_freq_pair`, `read_stats`.
use crate::measure::StatsRaw;
use crate::regs;
use crate::Bus;

// Interface v3 stats rows of one channel (docs/46, 0xF0-0xF7 CH1, 0xF8-0xFF CH2): the counter pair (events, ticks),
// each a generated `Read32` (regs::EVENTS_CH / TICKS_CH, high row first, masked to its width: events 26 bit, ticks
// 27 bit). The extremes rows +0..+3 (win_max/min, ext_max/min) have no reader: the record extremes come from the take
// (LevelResult::min / max; the FPGA win rows follow the scan/roll tick copy only).

/// Latch every stats row of both channels at once (docs/46 CMD_STATS_SNAP): events and ticks of one read belong
/// to one counter window (two rows read apart could otherwise pair two windows).
pub fn snap_stats<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_STATS_SNAP);
}

/// Reciprocal-counter pair (events 26 bit, ticks 27 bit) of channel `ch` from the last snap_stats.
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

    /// Snap first, then the counter rows of the asked channel only (hi word first, 26/27-bit masks); no other row.
    #[test]
    fn stats_snap_then_counter_rows_of_the_channel() {
        // reads return the rows below, every other row 0; every access logged
        let mut b = RegFile::with(Answers::new(&[
            (regs::addr::EVENTS_HI_CH2, 0xFC01), // bits above 26 ignored
            (regs::addr::EVENTS_LO_CH2, 0x0042),
            (regs::addr::TICKS_HI_CH2, 0xFFFF),
            (regs::addr::TICKS_LO_CH2, 0xFFFF),
        ]));
        snap_stats(&mut b);
        let s = read_stats(&mut b, 1);
        assert_eq!(b.log()[0], ('w', regs::addr::CMD_STATS_SNAP, 0), "snap before any stats read");
        let reads: Vec<u8> = b.log().iter().filter(|e| e.0 == 'r').map(|e| e.1).collect();
        assert_eq!(reads, [regs::addr::EVENTS_HI_CH2, regs::addr::EVENTS_LO_CH2, regs::addr::TICKS_HI_CH2, regs::addr::TICKS_LO_CH2]);
        assert_eq!((s.events, s.ticks), (0x1_0042, 0x7FF_FFFF));
    }
}
