//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl DecodeItem {
    /// `o` with this item's option set to `v` (clamped to the last option).
    pub const fn put(self, mut o: DecodeOptions, v: u8) -> DecodeOptions {
        let last = self.options_in(o) - 1;
        let v = if v < last { v } else { last };
        match self {
            DecodeItem::Decode => {
                o.on = v != 0;
                if o.on {
                    o = with_protocol(o, Protocol::ALL[v as usize - 1]);
                }
            }
            DecodeItem::Input if o.protocol.two_lanes() => o.lanes_swapped = v == 1,
            DecodeItem::Input => o.input_ch2 = v == 1,
            DecodeItem::Baud => o.baud = v,
            DecodeItem::Bits => o.bits = Bits::of(v),
            DecodeItem::Parity => o.parity = Parity::of(v),
            DecodeItem::Format => o.format = Format::of(v),
            DecodeItem::SpiEdge => o.spi_edge = SpiEdge::of(v),
            DecodeItem::SpiOrder => o.spi_order = SpiOrder::of(v),
            DecodeItem::Led => o.led = LedType::of(v),
            DecodeItem::Protocol => o = with_protocol(o, Protocol::TRIGGER[v as usize]),
        }
        o
    }
}
