//! The bus sequences of `scope_core::refwave`; the model and the pure parts are in that module.
use scope_core::refwave::*;

use crate::{Bus, regs, spans::push_lanes};

/// The span_ptr lane of slot 0: slots 0..3 = lanes 3..6 of the trace port (one buffer each, no
/// swap).
pub const LANE0: usize = 3;

/// Upload slot `slot` (0..3) and show it: ref_show with the slot's bit cleared (the layer never
/// shows a half-written slot), the 300 words to lane 3 + slot (`spans::push_lanes`; `words` are
/// record words, `port_word` converts each to the layer's signed span word; missing ones
/// EMPTY_RECORD_WORD, which never shows: a wave narrower than the plot has empty words left and
/// right of it), ref_show with the bit set. `shown` = the mask before; returns the new mask. A
/// pending span swap does not matter here: it concerns the live lanes only. The layer has no slot
/// from SLOTS on: nothing is written, `shown` stays.
pub fn upload<B: Bus>(
    bus: &mut B,
    shown: u8,
    slot: usize,
    words: impl IntoIterator<Item = u16>,
) -> u8 {
    if slot >= SLOTS {
        return shown;
    }
    let bit = 1u8 << slot;
    bus.set(regs::REF_SHOW, u16::from(shown & !bit));
    push_lanes(
        bus,
        LANE0 + slot,
        words.into_iter().chain(core::iter::repeat(EMPTY_RECORD_WORD)).take(COLS).map(port_word),
    );
    let mask = shown | bit;
    bus.set(regs::REF_SHOW, u16::from(mask));
    mask
}

/// All slots hidden: ref_show = 0 (after an FPGA image load / at boot,
/// `files::refs::ShownWrite::image_loaded`).
pub fn clear<B: Bus>(bus: &mut B) {
    show_only(bus, 0);
}

/// Show exactly the slots of `mask`, each with the words of its last `upload`.
pub fn show_only<B: Bus>(bus: &mut B, mask: u8) {
    bus.set(regs::REF_SHOW, u16::from(mask));
}

/// Hide slot `slot`: one ref_show write with its bit cleared; returns the new mask.
/// A slot from SLOTS on writes nothing, as in `upload`.
pub fn hide<B: Bus>(bus: &mut B, shown: u8, slot: usize) -> u8 {
    if slot >= SLOTS {
        return shown;
    }
    let mask = shown & !(1u8 << slot);
    bus.set(regs::REF_SHOW, u16::from(mask));
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::span_port::SpanPort;
    use fpga_model::RegFile;
    use std::vec::Vec;

    /// The layer's hit on a span word: bottom <= y <= top, both signed (compose, the same compare
    /// as a live lane).
    fn span_hit(w: u16, y: i32) -> bool {
        i32::from(w as u8 as i8) <= y && y <= i32::from((w >> 8) as u8 as i8)
    }

    /// A slot the layer does not have never lands on another one.
    #[test]
    fn a_slot_past_the_last_writes_nothing() {
        for slot in [SLOTS, SLOTS + 1, usize::MAX] {
            let mut bus = RegFile::default();
            assert_eq!(upload(&mut bus, 0b0101, slot, [0x1000]), 0b0101, "upload to {slot}");
            assert_eq!(hide(&mut bus, 0b0101, slot), 0b0101, "hide {slot}");
            assert_eq!(bus.writes(), [], "slot {slot}");
        }
    }

    #[test]
    fn upload_write_order() {
        let ws: Vec<u16> = (0..COLS as u16).map(|c| 0x1000 + c).collect();
        for (slot, ptr, shown) in [(0usize, 0x600u16, 0b1010u8), (3, 0xC00, 0b1001)] {
            let mut bus = RegFile::default();
            let mask = upload(&mut bus, shown, slot, ws.iter().copied());
            assert_eq!(mask, shown | 1 << slot);
            let mut want = vec![
                (regs::addr::REF_SHOW, u16::from(shown & !(1 << slot))),
                (regs::addr::SPAN_PTR, ptr),
            ];
            want.extend(ws.iter().map(|&w| (regs::addr::SPAN_DATA, port_word(w))));
            want.push((regs::addr::REF_SHOW, u16::from(mask)));
            assert_eq!(bus.writes(), want, "slot {slot}");
        }
        // fewer words: padded with EMPTY to 300, more: cut at 300
        let mut bus = RegFile::default();
        upload(&mut bus, 0, 1, [0x8080u16; 3]);
        let data: Vec<u16> =
            bus.writes().iter().filter(|w| w.0 == regs::addr::SPAN_DATA).map(|w| w.1).collect();
        assert_eq!(
            (data.len(), &data[..4]),
            (COLS, &[0x0000, 0x0000, 0x0000, scope_core::spans::EMPTY_WORD][..])
        );
        let mut bus = RegFile::default();
        upload(&mut bus, 0, 2, core::iter::repeat(0x8080u16));
        assert_eq!(bus.writes().iter().filter(|w| w.0 == regs::addr::SPAN_DATA).count(), COLS);
        let mut bus = RegFile::default();
        assert_eq!(hide(&mut bus, 0b1111, 2), 0b1011);
        assert_eq!(bus.writes(), vec![(regs::addr::REF_SHOW, 0b1011)]);
    }

    /// Each slot lands in its own lane, no overrun, the live lanes and the other slots stay; also
    /// while a swap is pending.
    #[test]
    fn upload_fills_only_its_lane() {
        let mut p = SpanPort::bus();
        p.strobe(regs::CMD_SPAN_SWAP);
        assert!(p.pending());
        let mut mask = 0;
        for slot in 0..SLOTS {
            mask = upload(&mut p, mask, slot, [0x9080 + slot as u16; COLS]);
        }
        assert_eq!((mask, p.overruns, p.pending_writes), (0b1111, 0, 0));
        for slot in 0..SLOTS {
            assert!(
                p.reference(slot).iter().all(|&w| w == port_word(0x9080 + slot as u16)),
                "slot {slot}"
            );
        }
        assert!((0..3).all(|l| {
            p.front(l).iter().chain(p.back(l)).all(|&w| w == scope_core::spans::EMPTY_WORD)
        }));
        // a slot switched off: one ref_show write, its words stay
        let n = p.writes().len();
        assert_eq!(hide(&mut p, mask, 1), 0b1101);
        assert_eq!(p.writes()[n..], [(regs::addr::REF_SHOW, 0b1101)]);
        assert!(p.reference(1).iter().all(|&w| w == port_word(0x9081)));
    }

    /// A wave on a part of the columns, at the left and at the right edge: every column outside it
    /// is written empty.
    #[test]
    fn window_at_the_edges() {
        for (first, last) in [(0usize, 0usize), (0, 9), (290, 299), (299, 299)] {
            let mut p = SpanPort::bus();
            upload(&mut p, 0, 2, [0x8080; COLS]); // an older full wave below
            upload(
                &mut p,
                0,
                2,
                (0..COLS)
                    .map(|c| if (first..=last).contains(&c) { 0x9088 } else { EMPTY_RECORD_WORD }),
            );
            for (c, &w) in p.reference(2).iter().enumerate() {
                let inside = first <= c && c <= last;
                assert_eq!(
                    w,
                    port_word(if inside { 0x9088 } else { EMPTY_RECORD_WORD }),
                    "{first}..{last} column {c}"
                );
                assert_eq!((-100..=99).any(|y| span_hit(w, y)), inside);
            }
        }
    }

    /// The port's overrun rule: a column above 299 or lane 7; the wrap by data words (lane 6 -> 3)
    /// is none.
    #[test]
    fn overrun_and_wrap() {
        for (ptr, over) in
            [(0x600u16, 0), (0xC00 | 299, 0), (0x600 | 300, 1), (0xC00 | 300, 1), (0xE00, 1)]
        {
            let mut p = SpanPort::bus();
            p.set_ptr(regs::SPAN_PTR, ptr);
            assert_eq!(p.overruns, over, "{ptr:#x}");
        }
        let mut p = SpanPort::bus();
        crate::spans::push_lanes(&mut p, LANE0 + 3, (0..COLS as u16 + 1).map(|c| c + 1));
        assert_eq!(
            (p.reference(3)[0], p.reference(3)[299], p.reference(0)[0], p.overruns),
            (1, 300, 301, 0)
        );
    }

    /// A bit in [15:12] of the pointer word counts as an overrun (compose span_beyond, tb_compose
    /// 4096 / 32768), the low 12 bits are still taken: the words land at lane 4 column 5.
    #[test]
    fn pointer_bits_above_the_register_overrun() {
        for hi in [0x1000u16, 0x8000, 0xF000] {
            let mut p = SpanPort::bus();
            p.set_ptr(regs::SPAN_PTR, hi | 0x800 | 5);
            assert_eq!(p.overruns, 1, "{hi:#x}");
            p.push(regs::SPAN_DATA, 0x1234);
            assert_eq!(
                (p.overruns, p.reference(1)[5], p.reference(1)[6]),
                (1, 0x1234, scope_core::spans::EMPTY_WORD),
                "{hi:#x}"
            );
        }
    }

    /// Lane 7 does not exist: the pointer is an overrun, its words reach no buffer (live, REF) and
    /// the lane register wraps 7 -> 0 after column 299 (compose next_lane), so the next word lands
    /// in lane 0 column 0.
    #[test]
    fn lane_7_drops_its_words() {
        let mut p = SpanPort::bus();
        p.set_ptr(regs::SPAN_PTR, 0xE00);
        for c in 0..COLS as u16 {
            p.push(regs::SPAN_DATA, 0x639C + c);
        }
        assert_eq!(p.overruns, 1);
        assert!((0..3).all(|l| {
            p.front(l).iter().chain(p.back(l)).all(|&w| w == scope_core::spans::EMPTY_WORD)
        }));
        assert!((0..4).all(|s| p.reference(s).iter().all(|&w| w == scope_core::spans::EMPTY_WORD)));
        p.push(regs::SPAN_DATA, 0x7777);
        assert_eq!((p.back(0)[0], p.overruns), (0x7777, 1));
    }
}
