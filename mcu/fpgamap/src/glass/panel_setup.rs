//! The setup of the LCD's controller (ST7272A) after every load of the FPGA image: the controller
//! loses it with its supply. One write of the row `display_word` is one frame on the controller's
//! serial bus: address << 8 | value.
use crate::Bus;
use crate::image::Loaded;
use crate::regs::DISPLAY_WORD;
use scope_core::display_id::{DisplayId, DisplayKind};

/// The controller takes frames this long after the FPGA drives its pins.
const FIRST_FRAME_MS: u32 = 100;
/// From frame to frame. The FPGA drops a frame that is written while one runs (55 us) and has no
/// busy bit.
const FRAME_SPACING_MS: u32 = 5;
/// From this address on the controller's one-time memory answers: a write there is permanent.
const ONE_TIME_MEMORY: u8 = 0x60;

/// The panel of kind `Type1`: display on, contrast and brightness (0x11 to 0x16), porches, sync
/// polarity, test pattern off, voltages, grey steps (0x20 to 0x39), interface.
const TYPE_1: [u16; 46] = [
    0x1009, 0x1140, 0x1240, 0x137F, 0x1441, 0x1540, 0x1640, 0x172B, 0x180C, 0x19E0, 0x1B0C, 0x1C38,
    0x1C38, 0x4041, 0x4100, 0x4440, 0x4500, 0x4600, 0x4700, 0x4904, 0x4A00, 0x2000, 0x2100, 0x2200,
    0x2300, 0x2400, 0x2500, 0x2600, 0x2700, 0x2800, 0x2900, 0x3000, 0x3100, 0x3200, 0x3300, 0x3400,
    0x3500, 0x3600, 0x3700, 0x3800, 0x3900, 0x0100, 0x0200, 0x0300, 0x0478, 0x0564,
];

/// Kind `Type2` differs from `TYPE_1` in contrast, red and blue brightness.
fn type_2(word: u16) -> u16 {
    match word >> 8 {
        0x11 => 0x1160,
        0x15 => 0x1520,
        0x16 => 0x1630,
        _ => word,
    }
}

/// Kind `U`: the register of the panel voltage, its value is `DisplayId::voltage`.
const PANEL_VOLTAGE: u8 = 0x3A;

/// Sends the setup of `display` and returns the number of frames sent: 0 for a kind without a setup
/// and on an FPGA image without the row. Call it before the backlight goes on. `wait_ms` waits
/// 1 ms (and kicks the watchdog).
#[inline(never)]
pub fn send(
    bus: &mut impl Bus,
    image: &Loaded,
    display: &DisplayId,
    wait_ms: &mut dyn FnMut(),
) -> u8 {
    if !image.has_display_word() {
        return 0;
    }
    let voltage = [u16::from_be_bytes([PANEL_VOLTAGE, display.voltage])];
    let words: &[u16] = match display.kind {
        DisplayKind::Type1 | DisplayKind::Type2 => &TYPE_1,
        DisplayKind::U => &voltage,
        DisplayKind::Z | DisplayKind::Unnamed => return 0,
    };
    (0..FIRST_FRAME_MS).for_each(|_| wait_ms());
    let mut sent = 0;
    for &word in words {
        let word = if display.kind == DisplayKind::Type2 { type_2(word) } else { word };
        sent += u8::from(send_frame(bus, word));
        (0..FRAME_SPACING_MS).for_each(|_| wait_ms());
    }
    sent
}

/// The one writer of the row `display_word`. False = refused, nothing sent.
fn send_frame(bus: &mut impl Bus, word: u16) -> bool {
    let [address, _] = word.to_be_bytes();
    let allowed = address < ONE_TIME_MEMORY;
    if allowed {
        bus.set(DISPLAY_WORD, word);
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regs::{IMAGE_ID_V3, image_kind};
    use core::cell::Cell;

    /// The writes with the time of each in ms.
    struct Timed<'a> {
        now_ms: &'a Cell<u32>,
        writes: Vec<(u32, u8, u16)>,
    }

    impl Bus for Timed<'_> {
        fn write_raw(&mut self, reg: u8, value: u16) {
            self.writes.push((self.now_ms.get(), reg, value));
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            panic!("read of {reg:#04x}")
        }
    }

    /// The words a start sends on an image of `map_rev`; checks row, first wait and spacing.
    fn words(kind: DisplayKind, map_rev: u16) -> Vec<u16> {
        let lamp = scope_core::display_id::LampCurve::Even;
        words_of(&DisplayId { kind, voltage: 0x56, lamp }, map_rev)
    }

    fn words_of(display: &DisplayId, map_rev: u16) -> Vec<u16> {
        let image =
            Loaded::judge(1, IMAGE_ID_V3, Some((map_rev, 0)), Some(image_kind::PRODUCT_WORD));
        let now_ms = Cell::new(0);
        let mut bus = Timed { now_ms: &now_ms, writes: Vec::new() };
        let sent = send(&mut bus, &image, display, &mut || now_ms.set(now_ms.get() + 1));
        assert_eq!(usize::from(sent), bus.writes.len());
        assert!(bus.writes.iter().all(|w| w.1 == 0xFC));
        assert!(bus.writes.first().is_none_or(|w| w.0 >= 100), "wait before the first frame");
        assert!(bus.writes.windows(2).all(|w| w[1].0 - w[0].0 >= 5), "spacing");
        bus.writes.iter().map(|w| w.2).collect()
    }

    /// A wrong or missing word: wrong colours or no picture.
    #[test]
    fn each_display_kind_gets_its_setup() {
        let list = |contrast: u16, red: u16, blue: u16| {
            let mut w = vec![0x1009, contrast, 0x1240, 0x137F, 0x1441, red, blue, 0x172B, 0x180C];
            w.extend([0x19E0, 0x1B0C, 0x1C38, 0x1C38]);
            w.extend([0x4041, 0x4100, 0x4440, 0x4500, 0x4600, 0x4700, 0x4904, 0x4A00]);
            w.extend((0x20..=0x29).chain(0x30..=0x39).map(|address: u16| address << 8));
            w.extend([0x0100, 0x0200, 0x0300, 0x0478, 0x0564]);
            w
        };
        let type_1 = words(DisplayKind::Type1, 0x0403);
        assert_eq!(type_1.len(), 46);
        assert_eq!(type_1, list(0x1140, 0x1540, 0x1640));
        assert_eq!(words(DisplayKind::Type2, 0x0403), list(0x1160, 0x1520, 0x1630));
        assert_eq!(words(DisplayKind::U, 0x0403), [0x3A56]);
        assert_eq!(words(DisplayKind::Z, 0x0403), []);
        assert_eq!(words(DisplayKind::Unnamed, 0x0403), []);
    }

    /// Another voltage than the one in the identity area: a pale or too dark picture.
    #[test]
    fn a_display_named_by_the_letter_u_gets_its_stored_voltage() {
        for (voltage, word) in [(0x56, 0x3A56), (0x5F, 0x3A5F)] {
            let mut area = [0; 0x200];
            area[0x1E7..0x1E9].copy_from_slice(&[b'U', voltage]);
            assert_eq!(words_of(&DisplayId::of(&area), 0x0403), [word]);
        }
    }

    #[test]
    fn an_image_without_the_row_gets_no_frame() {
        assert_eq!(words(DisplayKind::Type1, 0x0402), []);
        assert_eq!(words(DisplayKind::U, 0x0401), []);
    }

    /// A frame to the one-time memory changes the display for good.
    #[test]
    fn a_frame_to_the_one_time_memory_is_refused() {
        let now_ms = Cell::new(0);
        let mut bus = Timed { now_ms: &now_ms, writes: Vec::new() };
        for word in [0x6000, 0x6044, 0x6500, 0x7FFF, 0x8000, 0xFFFF] {
            assert!(!send_frame(&mut bus, word), "{word:#06x}");
        }
        assert_eq!(bus.writes, []);
        assert!(send_frame(&mut bus, 0x5FFF));
    }
}
