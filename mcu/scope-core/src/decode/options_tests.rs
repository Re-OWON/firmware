//! The Measure > Decode options against their stored word: what each word means, and which word
//! each menu change of it gives. The digests are over every word the menu can make, so a moved bit
//! or a changed rule changes them.
extern crate std;

use crate::decode::list::{Entry, Fault};
use crate::decode::menu::{self as dm, DecodeItem, DecodeOptions, Protocol};
use crate::decode::text as dt;
use crate::decode::uart::{Bits, Parity};
use std::string::String;
use std::vec::Vec;

fn of(word: u16) -> DecodeOptions {
    DecodeOptions::unpack(word)
}

fn word(o: DecodeOptions) -> u16 {
    o.pack()
}

/// Every word the menu can make: parity and format index 0..=2; bits 13 and 14 are the SPI edge and
/// order, the Modbus view and the high Baud bit of UART, bit 13 the WS2812 and bit 14 the DALI view
/// of NEC, both WS2812 with RGBW LEDs, and 0 for every other protocol.
pub(crate) fn menu_words() -> Vec<u16> {
    (0..=u16::MAX)
        .filter(|w| {
            let field = w >> 10 & 7;
            w >> 6 & 3 < 3 && w >> 8 & 3 < 3 && (matches!(field, 0 | 2 | 7) || w >> 13 & 3 == 0)
        })
        .collect()
}

/// The field and the bits 13 and 14 of WS2812 with RGBW LEDs.
const RGBW: u16 = 0x7C00;

/// The words without those of RGBW LEDs: the digests are over these.
fn words_without_rgbw() -> Vec<u16> {
    menu_words().into_iter().filter(|w| w & RGBW != RGBW).collect()
}

struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }

    fn add(&mut self, v: u32) {
        for b in v.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01B3);
        }
    }

    fn text(&mut self, s: &str) {
        s.bytes().for_each(|b| self.add(b.into()));
        self.add(0x100);
    }
}

#[test]
fn every_menu_word_reads_as_the_same_choices() {
    let words = words_without_rgbw();
    let mut d = Digest::new();
    for &w in &words {
        let o = of(w);
        d.text(o.protocol.name());
        d.text(dm::input_name(o));
        let c = dm::config(o, 1_000_000);
        let parity = [Parity::None, Parity::Even, Parity::Odd].iter().position(|&p| p == c.parity);
        for v in [
            u32::from(o.on),
            u32::from(o.input_ch2),
            u32::from(o.lanes_swapped),
            dm::bus_rate(o),
            dm::baud(o),
            dm::can_bit_rate(o),
            u32::from(c.bits == Bits::Seven),
            parity.unwrap() as u32,
        ] {
            d.add(v);
        }
        if o.protocol == Protocol::Spi {
            d.add(u32::from(o.spi_edge == dm::SpiEdge::Falling));
            d.add(u32::from(o.spi_order == dm::SpiOrder::LsbFirst));
        }
        let mut s = String::new();
        dt::label(&mut s, o).unwrap();
        let e = Entry::uart(0, 1, 65, Fault::None);
        dt::entry_text(&mut s, &e, o.format).unwrap();
        d.text(&s);
        for item in items(o) {
            d.add(u32::from(item.get(o)) << 8 | u32::from(item.options_in(o)));
        }
    }
    assert_eq!((words.len(), d.0), (18_432, 2_806_823_632_710_393_061));
}

/// The items the menu offers for `o`, without the LED type:
/// `an_rgbw_word_is_its_ws2812_word_with_another_led_type` has it.
fn items(o: DecodeOptions) -> impl Iterator<Item = DecodeItem> {
    let spi = o.protocol == Protocol::Spi;
    DecodeItem::ALL.into_iter().filter(move |i| match i {
        DecodeItem::SpiEdge | DecodeItem::SpiOrder => spi,
        DecodeItem::Led => false,
        _ => true,
    })
}

/// The LED item turns the word of a WS2812 decode into its RGBW word and back; every other choice
/// of the two reads the same.
#[test]
fn an_rgbw_word_is_its_ws2812_word_with_another_led_type() {
    let words: Vec<u16> = menu_words().into_iter().filter(|w| w & RGBW == RGBW).collect();
    assert_eq!(words.len(), 1152);
    for w in words {
        let (rgbw, rgb) = (of(w), of(w & !(1 << 14)));
        assert_eq!((rgbw.protocol, rgbw.led), (Protocol::Ws2812, dm::LedType::Rgbw));
        assert_eq!(rgb, DecodeOptions { led: dm::LedType::Rgb, ..rgbw });
        assert_eq!((DecodeItem::Led.put(rgb, 1), DecodeItem::Led.put(rgbw, 0)), (rgbw, rgb));
    }
}

#[test]
fn every_menu_change_stores_the_same_word() {
    let words = words_without_rgbw();
    let mut d = Digest::new();
    for &w in &words {
        let o = of(w);
        for item in items(o) {
            for v in 0..=item.options_in(o) {
                d.add(word(item.put(o, v)).into());
            }
        }
        for &p in Protocol::ALL {
            d.add(word(dm::with_protocol(o, p)).into());
        }
        d.add(word(dm::with_lanes_swapped(o, true)).into());
    }
    assert_eq!(d.0, 17_635_146_778_624_107_813);
}

#[test]
fn every_menu_word_survives_the_round_trip() {
    for w in menu_words() {
        assert_eq!(word(of(w)), w);
    }
    assert_eq!(word(dm::DEFAULT), 0x000C);
}
