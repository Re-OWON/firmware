//! The FPGA stats rows (the register map 0xF0-0xFB, the stats notes) behind the `Bus`: snap, read
//! the events / ticks pair of a channel and the extremes of its level block. Split from `measure`
//! so that module (pure measurement math) names no bus.
use crate::Bus;
use crate::image::Loaded;
use crate::regs;
use scope_core::acq::AcqRegs;
use scope_core::channel::ChannelId;
use scope_core::measure::{CLOCK_HZ, Extremes, StatsRaw};

// Interface v3 stats rows of one channel (the register map): the counter pair (events, ticks) in
// 0xF2-0xF5 CH1, 0xF6-0xF9 CH2, each a generated `ReadWide<2>` (regs::EVENTS_CH / TICKS_CH, low row
// first, masked to its generated width); the extremes of the level block in 0xFA CH1, 0xFB CH2. The
// extremes of the record come from the take (SignalLevels::min / max).

// counter_milli_hz multiplies the events by the clock in mHz: the widest count of the register
// table must fit u64
const _: () = assert!(regs::EVENTS_CH[0].mask().checked_mul(CLOCK_HZ as u64 * 1000).is_some());

/// Latch every stats row of both channels at once: events and ticks of one read belong to one
/// counter window (two rows read apart could otherwise pair two windows).
pub fn snap_stats<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_STATS_SNAP);
}

/// The channel whose rows hold the signal of `ch` in the acquisition `acq`; None = `ch` is off.
/// With both ADC lanes on one channel the FPGA counts them in the CH1 rows, for CH2 too.
pub fn rows_of(acq: &AcqRegs, ch: ChannelId) -> Option<ChannelId> {
    let on = acq.ch_enable & 1 << ch.index() != 0;
    on.then_some(if acq.interleave { ChannelId::Ch1 } else { ch })
}

/// Reciprocal-counter pair (events, ticks) in the rows of channel `ch` (`rows_of`) from the last
/// snap_stats, without the extremes (`read_extremes`) and the count (`read_latches`).
pub fn read_stats<B: Bus>(bus: &mut B, ch: ChannelId) -> StatsRaw {
    StatsRaw {
        events: bus.read_wide(regs::EVENTS_CH[ch.index()]) as u32,
        ticks: bus.read_wide(regs::TICKS_CH[ch.index()]) as u32,
        extremes: None,
    }
}

/// The count of the pairs that the counter of the rows `ch` (`rows_of`) has latched, of the same
/// snap_stats as the pair of `read_stats`; None and no read on an `image` that does not count them.
pub fn read_latches<B: Bus>(bus: &mut B, image: &Loaded, ch: ChannelId) -> Option<u8> {
    image.has_latches().then(|| bus.read_wide(regs::LATCHES_CH[ch.index()]) as u8)
}

/// Extremes of the last finished level block in the row of channel `ch` (`rows_of`) from the last
/// snap_stats; None and no read on an `image` without the rows.
pub fn read_extremes<B: Bus>(bus: &mut B, image: &Loaded, ch: ChannelId) -> Option<Extremes> {
    image.has_extremes().then(|| {
        // [15:8] maximum, [7:0] minimum
        let [max, min] = bus.read_row(regs::EXTREMES_CH[ch.index()]).to_be_bytes();
        Extremes { min: min.cast_signed(), max: max.cast_signed() }
    })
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

    /// Each channel has its own signed pair; an image of map 4.3 has none (its 0 would be a signal
    /// of no height).
    #[test]
    fn extremes_are_signed_and_none_on_an_image_without_the_rows() {
        let read = |map_rev, ch| {
            let v3 = Some((map_rev, 0));
            let image =
                Loaded::judge(1, regs::IMAGE_ID_V3, v3, Some(regs::image_kind::PRODUCT_WORD));
            assert!(image.is_match());
            let mut b = RegFile::with(Answers::new(&[
                (regs::addr::EXTREMES_CH1, 0x64F6),
                (regs::addr::EXTREMES_CH2, 0xFF80),
            ]));
            read_extremes(&mut b, &image, ch)
        };
        assert_eq!(read(0x0404, ChannelId::Ch1), Some(Extremes { min: -10, max: 100 }));
        assert_eq!(read(0x0404, ChannelId::Ch2), Some(Extremes { min: -128, max: -1 }));
        assert_eq!(read(0x0403, ChannelId::Ch1), None);
    }

    /// The count of latched pairs stands above the clocks in their high row; an image of map 4.4
    /// has none (its 0 would be a pair that never changes).
    #[test]
    fn latches_are_the_bits_above_the_ticks_and_none_on_an_image_without_them() {
        let read = |map_rev, ch| {
            let v3 = Some((map_rev, 0));
            let image =
                Loaded::judge(1, regs::IMAGE_ID_V3, v3, Some(regs::image_kind::PRODUCT_WORD));
            assert!(image.is_match());
            let mut b = RegFile::with(Answers::new(&[
                (regs::addr::TICKS_HI_CH1, 0x4FFF),
                (regs::addr::TICKS_HI_CH2, 0xF800),
            ]));
            read_latches(&mut b, &image, ch)
        };
        assert_eq!(read(0x0405, ChannelId::Ch1), Some(9));
        assert_eq!(read(0x0405, ChannelId::Ch2), Some(15));
        assert_eq!(read(0x0404, ChannelId::Ch1), None);
    }
}
