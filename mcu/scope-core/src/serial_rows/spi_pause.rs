//! The SPI trigger starts at the words the decoder lists as the first after a pause: one set of
//! clock edges goes through `decode_spi` here and, as testdata/trigger_spi.txt, through the trigger
//! in `fpga/verify/trigger/tb_trigger_spi.v`, which requires the hits written by this test.
use super::{SerialValue, trigger_rows};
use crate::decode_level::Threshold;
use crate::decode_list::{EntryList, Fault};
use crate::decode_menu::{self as menu, SpiEdge};
use crate::decode_spi::Spi;
extern crate std;
use std::{format, string::String, vec::Vec};

/// (clock period in 8 ns clocks, samples per period for the decoder): 16 clocks, 1 us .. 1 ms.
const PERIODS: [(u32, u32); 4] = [(16, 16), (125, 125), (12_500, 125), (125_000, 125)];
/// The word the trigger looks for, and the one it does not.
const WORD: u8 = 0xA7;
const OTHER: u8 = 0x3C;
/// (periods from the last edge before the word to its first one, word, its clock pulses).
const WORDS: [(u32, u8, u32); 12] = [
    (6, WORD, 8), // the first edges of the line: no pause before them
    (3, WORD, 8),
    (5, WORD, 8),
    (3, WORD, 8),
    (50, WORD, 8),
    (5, OTHER, 8),
    (5, WORD, 3), // cut
    (5, WORD, 8),
    (50, WORD, 3), // cut
    (50, WORD, 8),
    (1, WORD, 8), // no gap at all
    (5, WORD, 8),
];

/// Runs of (data, clock, samples) and the sample of every selected edge.
struct Line {
    runs: Vec<(bool, bool, u32)>,
    edges: Vec<u32>,
}

fn line(per: u32, falling: bool) -> Line {
    let (mut runs, mut edges, mut at) = (Vec::new(), Vec::new(), 0);
    let high = per / 2;
    for (gap, word, pulses) in WORDS {
        for k in 0..pulses {
            let bit = word >> (7 - k) & 1 != 0;
            let rest = if k == 0 { gap * per } else { per } - high;
            // data changes on the edge that is not taken
            runs.push((bit, falling, rest));
            edges.push(at + rest);
            runs.push((bit, !falling, high));
            at += rest + high;
        }
    }
    runs.push((false, falling, 6 * per));
    Line { runs, edges }
}

/// The 8th edge of every full word `WORD` the decoder lists that starts after a pause.
fn decoder_hits(o: menu::DecodeOptions, l: &Line, per: u32) -> Vec<u32> {
    let th = Threshold { lo2: -20, hi2: 20 };
    let mut spi = Spi::new(o, 1_000_000, [th; 2]).unwrap();
    let mut list = EntryList::new();
    let pop = |high: bool| u16::from((if high { 40i8 } else { -40 }) as u8);
    for &(d, c, n) in &l.runs {
        for _ in 0..n {
            spi.feed_pairs(&mut list, &[[pop(c), pop(d)]]);
        }
    }
    assert!(!list.is_full());
    let words = list.entries().iter().filter(|e| e.fault == Fault::None);
    words
        .filter(|e| {
            let first = l.edges.iter().position(|&x| x == e.start).unwrap();
            first > 0 && l.edges[first] - l.edges[first - 1] > 4 * per && e.value == u32::from(WORD)
        })
        .map(|e| e.end())
        .collect()
}

#[test]
fn spi_trigger_fires_on_the_decoders_first_word_after_a_pause() {
    let mut out = String::from(
        "# SPI trigger vectors, written by mcu/scope-core/src/serial_rows/spi_pause.rs; read by\n\
         # fpga/verify/trigger/tb_trigger_spi.v. V clock_period time pattern mask cfg, then the hits\n\
         # H beat (beat of the last sample in the vector), then the line R data clock clocks; E = end\n",
    );
    for (period, per) in PERIODS {
        for edge in [SpiEdge::Rising, SpiEdge::Falling] {
            let o =
                menu::with_spi_edge(menu::with_protocol(menu::DEFAULT, menu::Protocol::Spi), edge);
            let l = line(per, edge == SpiEdge::Falling);
            let scale = period / per;
            let hits = decoder_hits(o, &l, per);
            // the words 3, 5, 8, 10 and 12 of the list, by their pauses
            assert_eq!(hits.len(), 5, "period {period}: {hits:?}");
            let r = trigger_rows(o, SerialValue { id: u32::from(WORD), ..SerialValue::default() });
            out += &format!("V {period} {} {:x} {:x} {:x}\n", r.period, r.pattern, r.mask, r.cfg);
            for h in hits {
                out += &format!("H {} 0 0\n", h * scale);
            }
            for (d, c, n) in l.runs {
                out += &format!("R {} {} {}\n", u8::from(d), u8::from(c), n * scale);
            }
        }
    }
    out += "E 0 0 0\n";
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/trigger_spi.txt");
    if std::env::var_os("TRIGGER_SERIAL_WRITE").is_some() {
        std::fs::write(path, &out).expect("testdata/trigger_spi.txt");
    } else {
        assert!(
            std::fs::read_to_string(path).unwrap_or_default() == out,
            "testdata/trigger_spi.txt is out of date: TRIGGER_SERIAL_WRITE=1 rewrites"
        );
    }
}
