//! The Measure > Decode options against their stored word: what each word means, and which word
//! each menu change of it gives. The digests are over every word the menu can make, so a moved
//! bit or a changed rule changes them.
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

/// Every word the menu can make: parity and format index 0..=2; bits 13 and 14 are the SPI edge
/// and order, the Modbus view and the high Baud bit of UART, bit 13 the WS2812 view of NEC (bit 14
/// stays 0), and 0 for every other protocol.
pub(crate) fn menu_words() -> Vec<u16> {
    (0..=u16::MAX)
        .filter(|w| {
            let field = w >> 10 & 7;
            w >> 6 & 3 < 3
                && w >> 8 & 3 < 3
                && (matches!(field, 0 | 2) || w >> 13 & 3 == 0 || field == 7 && w >> 14 & 1 == 0)
        })
        .collect()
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
    let words = menu_words();
    let mut d = Digest::new();
    for &w in &words {
        let o = of(w);
        d.text(dm::protocol(o).name());
        d.text(dm::input_name(o));
        let c = dm::config(o, 1_000_000);
        let parity = [Parity::None, Parity::Even, Parity::Odd].iter().position(|&p| p == c.parity);
        for v in [
            u32::from(dm::is_on(o)),
            u32::from(dm::input_ch2(o)),
            u32::from(dm::lanes_swapped(o)),
            dm::bus_rate(o),
            dm::baud(o),
            dm::can_bit_rate(o),
            u32::from(c.bits == Bits::Seven),
            parity.unwrap() as u32,
        ] {
            d.add(v);
        }
        if dm::protocol(o) == Protocol::Spi {
            d.add(u32::from(dm::spi_edge(o) == dm::SpiEdge::Falling));
            d.add(u32::from(dm::spi_order(o) == dm::SpiOrder::LsbFirst));
        }
        let mut s = String::new();
        dt::label(&mut s, o).unwrap();
        let e = Entry::uart(0, 1, 65, Fault::None);
        dt::entry_text(&mut s, &e, dm::format(o)).unwrap();
        d.text(&s);
        for item in items(o) {
            d.add(u32::from(item.get(o)) << 8 | u32::from(item.options_in(o)));
        }
    }
    assert_eq!((words.len(), d.0), (17_280, 11_709_162_884_789_040_773));
}

/// The items the menu offers for `o`.
fn items(o: DecodeOptions) -> impl Iterator<Item = DecodeItem> {
    let spi = dm::protocol(o) == Protocol::Spi;
    DecodeItem::ALL
        .into_iter()
        .filter(move |i| spi || !matches!(i, DecodeItem::SpiEdge | DecodeItem::SpiOrder))
}

#[test]
fn every_menu_change_stores_the_same_word() {
    let words = menu_words();
    let mut d = Digest::new();
    for &w in &words {
        let o = of(w);
        for item in items(o) {
            for v in 0..=item.options_in(o) {
                d.add(word(item.put(o, v)).into());
            }
        }
        for p in Protocol::DECODE {
            d.add(word(dm::with_protocol(o, p)).into());
        }
        d.add(word(dm::with_lanes_swapped(o, true)).into());
    }
    assert_eq!(d.0, 17_782_247_288_950_968_869);
}

#[test]
fn every_menu_word_survives_the_round_trip() {
    for w in menu_words() {
        assert_eq!(word(of(w)), w);
    }
    assert_eq!(word(dm::DEFAULT), 0x000C);
}
