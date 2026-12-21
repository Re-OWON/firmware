//! The bus sequences of `scope_core::refwave` (the model and the pure parts are there; re-exported here).
pub use scope_core::refwave::*;

use crate::{regs, Bus};

/// ref_first_n / ref_last_n per slot (generated arrays).
const FIRST: [regs::Setting; SLOTS] = regs::REF_FIRST;
const LAST: [regs::Setting; SLOTS] = regs::REF_LAST;

/// Upload slot `slot` (0..3) and show it: ref_show with the slot's bit cleared (the layer never shows a half-written
/// slot), ref_ptr = slot x 300, the 300 words (missing ones EMPTY_WORD), ref_first_n = 0, ref_last_n = 299, ref_show
/// with the bit set. `shown` = the mask before; returns the new mask.
// Cold (key / console path): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
pub fn upload<B: Bus>(bus: &mut B, shown: u8, slot: usize, words: impl IntoIterator<Item = u16>) -> u8 {
    let slot = slot % SLOTS;
    let bit = 1u8 << slot;
    bus.set(regs::REF_SHOW, (shown & !bit) as u16);
    bus.set_ptr(regs::REF_PTR, (slot * COLS) as u16);
    for w in words.into_iter().chain(core::iter::repeat(EMPTY_WORD)).take(COLS) {
        bus.push(regs::REF_DATA, w);
    }
    bus.set(FIRST[slot], 0);
    bus.set(LAST[slot], (COLS - 1) as u16);
    let mask = shown | bit;
    bus.set(regs::REF_SHOW, mask as u16);
    mask
}

/// All slots hidden: ref_show = 0 (after an FPGA image load / at boot, `files::refs::ShownWrite::image_loaded`).
pub fn clear<B: Bus>(bus: &mut B) {
    bus.set(regs::REF_SHOW, 0);
}

/// Hide slot `slot`: one ref_show write with its bit cleared; returns the new mask.
// Cold (key / console path): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
pub fn hide<B: Bus>(bus: &mut B, shown: u8, slot: usize) -> u8 {
    let mask = shown & !(1u8 << (slot % SLOTS));
    bus.set(regs::REF_SHOW, mask as u16);
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    use fpga_model::RegFile;
    use std::vec::Vec;

    #[test]
    fn upload_write_order() {
        let ws: Vec<u16> = (0..COLS as u16).map(|c| 0x1000 + c).collect();
        for (slot, first, last, shown) in [(0usize, regs::addr::REF_FIRST_0, regs::addr::REF_LAST_0, 0b1010u8), (3, regs::addr::REF_FIRST_3, regs::addr::REF_LAST_3, 0b1001)] {
            let mut bus = RegFile::default();
            let mask = upload(&mut bus, shown, slot, ws.iter().copied());
            assert_eq!(mask, shown | 1 << slot);
            let mut want = vec![(regs::addr::REF_SHOW, (shown & !(1 << slot)) as u16), (regs::addr::REF_PTR, (slot * COLS) as u16)];
            want.extend(ws.iter().map(|&w| (regs::addr::REF_DATA, w)));
            want.extend([(first, 0), (last, 299), (regs::addr::REF_SHOW, mask as u16)]);
            assert_eq!(bus.writes(), want, "slot {slot}");
            assert!(bus.writes().iter().filter(|w| w.0 == regs::addr::REF_PTR).all(|w| w.1 <= 1199), "no ref_ptr > 1199 (stream_overrun)");
        }
        // fewer words: padded with EMPTY to 300, more: cut at 300
        let mut bus = RegFile::default();
        upload(&mut bus, 0, 1, [0x8080u16; 3]);
        let data: Vec<u16> = bus.writes().iter().filter(|w| w.0 == regs::addr::REF_DATA).map(|w| w.1).collect();
        assert_eq!((data.len(), &data[..4]), (COLS, &[0x8080, 0x8080, 0x8080, EMPTY_WORD][..]));
        let mut bus = RegFile::default();
        upload(&mut bus, 0, 2, core::iter::repeat(0x8080u16));
        assert_eq!(bus.writes().iter().filter(|w| w.0 == regs::addr::REF_DATA).count(), COLS);
        let mut bus = RegFile::default();
        assert_eq!(hide(&mut bus, 0b1111, 2), 0b1011);
        assert_eq!(bus.writes(), vec![(regs::addr::REF_SHOW, 0b1011)]);
    }
}
