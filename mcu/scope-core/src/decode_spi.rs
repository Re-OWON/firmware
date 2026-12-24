//! SPI (clock / data, no chip select) decode of a held record. Lane A = CLK (CH1), lane B = DATA (CH2), swapped by the options' lane swap bit.
//!
//! Rules:
//! - a word is 8 bits; each bit is the DATA level at the sample *before* the selected CLK edge (Rising / Falling,
//!   `decode_menu::spi_edge`), MSB or LSB first (`decode_menu::spi_order`);
//! - the clock period is measured from the CLK edges seen last: the median of the last 3 intervals between consecutive
//!   selected edges (with fewer than 3 intervals seen, the shortest of them; none = no period yet), so one glitch edge
//!   or one fast burst does not fix the period for the rest of the record, and a clock that really changes speed is
//!   followed after 2 intervals. A pause between two selected edges longer than
//!   4 clock periods (the period before that interval) restarts the word: the bits shifted in before it become a `Fault::Partial` entry (value = the bits
//!   so far, right-aligned in the order's shift direction), the edge after the pause is bit 0 of a new word;
//! - the first interval has no period to be judged by: when the second one shows it was a pause (longer than 4 of it: the
//!   samples start at a word's last bit), the word restarts at the edge after it in the same way;
//! - words follow each other with no pause needed (no CS): the 8th selected edge closes a word, the next edge opens one;
//! - a word still open at the record's end is not listed (no pause seen).
//!
//! Entry: `Kind::Data`, start = the first selected edge's sample, end = the last (8th) one's; value = the word.
//! The job API is decode_job module doc "Decoder API".
use crate::decode_list::{Entry, EntryList, Fault, Kind};
use crate::decode_menu::{self, DecodeOptions, SpiEdge, SpiOrder};
use crate::decode_uart::{CfgError, Threshold};
use crate::meas_stream::code;

/// Word length, bits.
const WORD_BITS: u8 = 8;
/// A pause of more than this many clock periods between two selected edges restarts the word.
const GAP_PERIODS: u32 = 4;

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget `decode_job::DECODER_MAX`, test `ram_size`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spi {
    th: [Threshold; 2],
    /// CLK is lane B (CH2), DATA lane A.
    swapped: bool,
    /// Samples fed so far (= the next sample's index).
    idx: u32,
    /// The previous selected edge's sample index.
    last_edge: u32,
    /// The open word's first edge.
    word_start: u32,
    /// The last intervals between two selected edges, samples, oldest first; only the last `intervals` entries count.
    recent: [u32; 3],
    /// How many entries of `recent` are valid (0..=3).
    intervals: u8,
    /// Levels of the previous sample (CLK, DATA); None before the first sample.
    clk: Option<bool>,
    data: Option<bool>,
    /// The CLK level after the selected edge.
    edge_level: bool,
    lsb_first: bool,
    /// Bits of the open word shifted in so far.
    count: u8,
    /// An edge was seen (`last_edge` valid).
    seen_edge: bool,
    value: u8,
}

impl Spi {
    /// The decoder for options `o` at `sample_rate` samples/s, thresholds `th` = [lane A, lane B]; Err = not decodable
    /// (the job ends with no list): a sample rate of 0.
    pub fn new(o: DecodeOptions, sample_rate: u32, th: [Threshold; 2]) -> Result<Spi, CfgError> {
        if sample_rate == 0 {
            return Err(CfgError::Zero);
        }
        Ok(Spi {
            th,
            swapped: decode_menu::lanes_swapped(o),
            idx: 0,
            last_edge: 0,
            word_start: 0,
            recent: [0; 3],
            intervals: 0,
            clk: None,
            data: None,
            edge_level: decode_menu::spi_edge(o) == SpiEdge::Rising,
            lsb_first: decode_menu::spi_order(o) == SpiOrder::LsbFirst,
            count: 0,
            seen_edge: false,
            value: 0,
        })
    }

    /// The next sample pairs `[a, b]` (FIFO pops, meas_stream::code) of the window, in order, any number per call.
    pub fn feed_pairs(&mut self, list: &mut EntryList, pairs: &[[u16; 2]]) {
        for &pair in pairs {
            let (clk_lane, data_lane) = if self.swapped { (1, 0) } else { (0, 1) };
            let clk = self.th[clk_lane].level(code(pair[clk_lane]) as i16 * 2, self.clk);
            let data = self.th[data_lane].level(code(pair[data_lane]) as i16 * 2, self.data);
            if let (Some(prev_clk), Some(prev_data)) = (self.clk, self.data) {
                if prev_clk != clk && clk == self.edge_level {
                    self.edge(list, prev_data);
                }
            }
            self.clk = Some(clk);
            self.data = Some(data);
            self.idx += 1;
        }
    }

    /// The clock period, samples: the median of the last 3 intervals (the shortest of fewer); 0 = no interval seen yet.
    fn period(&self) -> u32 {
        let [a, b, c] = self.recent;
        match self.intervals {
            0 => 0,
            1 => c,
            2 => b.min(c),
            _ => a.max(b).min(c).max(a.min(b)),
        }
    }

    /// A selected CLK edge at the current sample; `bit` = DATA at the sample before it.
    fn edge(&mut self, list: &mut EntryList, bit: bool) {
        let i = self.idx;
        let mut gap = false;
        if self.seen_edge {
            let interval = i - self.last_edge;
            let period = self.period();
            gap = period != 0 && interval > GAP_PERIODS * period;
            if self.intervals == 1 && period > GAP_PERIODS * interval {
                // two bits are in: the first is the rest of a word before the pause, the second opens this word
                let (first, second) = if self.lsb_first { (self.value & 1, self.value >> 1) } else { (self.value >> 1, self.value & 1) };
                list.push(Entry::new(Kind::Data, self.word_start, self.word_start, first as u32, Fault::Partial));
                (self.word_start, self.value, self.count) = (self.last_edge, second, 1);
            }
            self.recent = [self.recent[1], self.recent[2], interval];
            self.intervals = (self.intervals + 1).min(3);
        }
        if gap && self.count > 0 {
            let e = Entry::new(Kind::Data, self.word_start, self.last_edge, self.value as u32, Fault::Partial);
            list.push(e);
            self.count = 0;
        }
        if self.count == 0 {
            self.word_start = i;
            self.value = 0;
        }
        if self.lsb_first {
            self.value |= (bit as u8) << self.count;
        } else {
            self.value = (self.value << 1) | bit as u8;
        }
        self.count += 1;
        self.last_edge = i;
        self.seen_edge = true;
        if self.count == WORD_BITS {
            let e = Entry::new(Kind::Data, self.word_start, i, self.value as u32, Fault::None);
            list.push(e);
            self.count = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_menu::{with_spi_edge, with_spi_order, DEFAULT};
    extern crate std;
    use std::vec::Vec;

    /// Samples per clock half period (period 8 samples).
    const H: usize = 4;
    const TH: Threshold = Threshold { lo2: -20, hi2: 20 };

    fn pop(high: bool) -> u16 {
        (if high { 40i8 } else { -40i8 }) as u8 as u16
    }

    /// The wave of `bits`: per bit the clock rests at the non-edge level with DATA = the bit for H samples, then at the
    /// edge level for H samples with DATA inverted (so it changes on the edge sample itself: only the sample before the
    /// edge holds the bit).
    fn wave(pairs: &mut Vec<[u16; 2]>, bits: &[bool], rising: bool) {
        for &b in bits {
            for _ in 0..H {
                pairs.push([pop(!rising), pop(b)]);
            }
            for _ in 0..H {
                pairs.push([pop(rising), pop(!b)]);
            }
        }
    }

    fn idle(pairs: &mut Vec<[u16; 2]>, n: usize, rising: bool) {
        for _ in 0..n {
            pairs.push([pop(!rising), pop(false)]);
        }
    }

    fn msb(v: u8) -> Vec<bool> {
        (0..8).rev().map(|k| v >> k & 1 == 1).collect()
    }

    fn lsb(v: u8) -> Vec<bool> {
        (0..8).map(|k| v >> k & 1 == 1).collect()
    }

    fn opts(edge: SpiEdge, order: SpiOrder) -> DecodeOptions {
        with_spi_order(with_spi_edge(DEFAULT, edge), order)
    }

    fn run(o: DecodeOptions, pairs: &[[u16; 2]], chunk: usize) -> (Vec<Entry>, bool) {
        let mut spi = Spi::new(o, 1_000_000, [TH, TH]).unwrap();
        let mut list = EntryList::new();
        for c in pairs.chunks(chunk) {
            spi.feed_pairs(&mut list, c);
        }
        (list.entries().to_vec(), list.is_full())
    }

    fn words(e: &[Entry]) -> Vec<(u8, Fault)> {
        e.iter().map(|e| (e.byte(), e.fault)).collect()
    }

    #[test]
    fn ram_size() {
        assert_eq!(core::mem::size_of::<Spi>(), 44, "3 recent intervals (12 B) instead of the one period (4 B); Decoder bound DECODER_MAX");
    }

    #[test]
    fn rising_edge_msb_first() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        for v in [0xA5, 0x3C, 0x01] {
            wave(&mut p, &msb(v), true);
        }
        let (e, ov) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 1000);
        assert!(!ov);
        assert_eq!(words(&e), [(0xA5, Fault::None), (0x3C, Fault::None), (0x01, Fault::None)]);
        // first word: its first edge at 5 + H, its 8th at 5 + H + 7 * 2H
        assert_eq!((e[0].start, e[0].end()), (5 + H as u32, 5 + H as u32 + 7 * 2 * H as u32));
        assert_eq!(e[1].start, e[0].start + 8 * 2 * H as u32);
        assert!(e.iter().all(|e| e.kind == Kind::Data));
    }

    /// The first interval of a window that starts at a word's last bit is the pause, not the clock period.
    #[test]
    fn window_starting_at_the_last_bit() {
        for (order, f) in [(SpiOrder::MsbFirst, msb as fn(u8) -> Vec<bool>), (SpiOrder::LsbFirst, lsb)] {
            for last in [false, true] {
                let mut p = Vec::new();
                wave(&mut p, &[last], true);
                idle(&mut p, 100, true);
                let second = p.len() + H;
                wave(&mut p, &f(0xA5), true);
                wave(&mut p, &f(0x3C), true);
                let (e, _) = run(opts(SpiEdge::Rising, order), &p, 7);
                assert_eq!(words(&e), [(last as u8, Fault::Partial), (0xA5, Fault::None), (0x3C, Fault::None)], "{order:?}");
                assert_eq!((e[0].start, e[0].end(), e[1].start), (H as u32, H as u32, second as u32));
            }
        }
    }

    #[test]
    fn falling_edge_both_orders() {
        for (order, f) in [(SpiOrder::MsbFirst, msb as fn(u8) -> Vec<bool>), (SpiOrder::LsbFirst, lsb)] {
            let mut p = Vec::new();
            idle(&mut p, 5, false);
            for v in [0xA5, 0x3C] {
                wave(&mut p, &f(v), false);
            }
            let (e, _) = run(opts(SpiEdge::Falling, order), &p, 7);
            assert_eq!(words(&e), [(0xA5, Fault::None), (0x3C, Fault::None)], "{order:?}");
        }
    }

    #[test]
    fn rising_edge_lsb_first_and_wrong_edge_reads_other_bits() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &lsb(0xA5), true);
        wave(&mut p, &lsb(0x0F), true);
        let (e, _) = run(opts(SpiEdge::Rising, SpiOrder::LsbFirst), &p, 3);
        assert_eq!(words(&e), [(0xA5, Fault::None), (0x0F, Fault::None)]);
        // the same rising waveform read at the falling edge sees DATA inverted (it holds !bit at that edge)
        let (e, _) = run(opts(SpiEdge::Falling, SpiOrder::LsbFirst), &p, 3);
        assert_eq!(e[0].byte(), !0xA5);
    }

    #[test]
    fn result_does_not_depend_on_the_cut() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &msb(0x5A), true);
        wave(&mut p, &msb(0xFF)[..3], true);
        idle(&mut p, 50, true);
        wave(&mut p, &msb(0x81), true);
        let o = opts(SpiEdge::Rising, SpiOrder::MsbFirst);
        let one = run(o, &p, p.len());
        for n in [1, 2, 5, 13] {
            assert_eq!(run(o, &p, n), one, "chunk {n}");
        }
    }

    #[test]
    fn gap_over_four_periods_realigns_and_lists_the_partial_word() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &msb(0x5A), true);
        wave(&mut p, &msb(0b1010_0000)[..3], true); // 3 bits: 1, 0, 1
        idle(&mut p, 40, true); // 40 idle + 4 low samples of the next bit: 48 between edges > 4 * 8
        wave(&mut p, &msb(0xC3), true);
        let (e, _) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 11);
        assert_eq!(words(&e), [(0x5A, Fault::None), (0b101, Fault::Partial), (0xC3, Fault::None)]);
        let part = e[1];
        assert_eq!(part.end() - part.start, 2 * 2 * H as u32, "3 edges span 2 periods");
        assert!(part.end() < e[2].start);
    }

    /// A word at half period `h` samples (period 2h), rising edge, MSB first; `ring` = after the last bit's edge the clock
    /// falls after 1 sample and rises again 1 sample later (a ringing / glitch edge 2 samples after the real one).
    fn word_h(pairs: &mut Vec<[u16; 2]>, v: u8, h: usize, ring: bool) {
        let bits = msb(v);
        for (k, &b) in bits.iter().enumerate() {
            for _ in 0..h {
                pairs.push([pop(false), pop(b)]);
            }
            if ring && k == 7 {
                pairs.push([pop(true), pop(!b)]);
                pairs.push([pop(false), pop(b)]);
                for _ in 0..h {
                    pairs.push([pop(true), pop(!b)]);
                }
            } else {
                for _ in 0..h {
                    pairs.push([pop(true), pop(!b)]);
                }
            }
        }
    }

    #[test]
    fn one_short_interval_does_not_fix_the_period_for_the_rest_of_the_record() {
        // period 16; word 2 ends with a ring edge 2 samples after its 8th edge (interval 2 = period / 8): the ring is
        // a 9th edge (a 1-bit Partial after the pause, value = the last bit 0), the words after it still decode.
        let mut p = Vec::new();
        for (k, v) in [0xA5u8, 0x3C, 0x81, 0x5A, 0xE7].into_iter().enumerate() {
            idle(&mut p, 200, true);
            word_h(&mut p, v, 8, k == 1);
        }
        idle(&mut p, 200, true);
        let o = opts(SpiEdge::Rising, SpiOrder::MsbFirst);
        let one = run(o, &p, p.len());
        assert_eq!(
            words(&one.0),
            [(0xA5, Fault::None), (0x3C, Fault::None), (0, Fault::Partial), (0x81, Fault::None), (0x5A, Fault::None), (0xE7, Fault::None)]
        );
        for n in [1, 7] {
            assert_eq!(run(o, &p, n), one, "chunk {n}");
        }
    }

    #[test]
    fn a_clock_that_slows_down_is_followed() {
        // 3 words at period 4, then 3 words at period 40 (10 x), no pause between: the slow bits are no gaps once the
        // period follows (the old minimum rule listed every slow bit as a Partial).
        let mut p = Vec::new();
        idle(&mut p, 50, true);
        for v in [0x11, 0x22, 0x33] {
            word_h(&mut p, v, 2, false);
        }
        for v in [0x44, 0x55, 0x66] {
            word_h(&mut p, v, 20, false);
        }
        let (e, _) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 100);
        let w = words(&e);
        assert_eq!(&w[..3], [(0x11, Fault::None), (0x22, Fault::None), (0x33, Fault::None)]);
        // the first slow interval is a pause for the period still measured fast: its bit is one Partial, the word
        // frame stays one bit off (no pause to realign on), and the 2 words after it close at the slow rate
        assert_eq!(w.iter().filter(|w| w.1 == Fault::Partial).count(), 1, "{w:?}");
        assert_eq!(w.len(), 6, "{w:?}");
    }

    #[test]
    fn pause_of_four_periods_or_less_continues_the_word() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &msb(0xA5)[..4], true);
        idle(&mut p, 20, true); // interval 28 <= 32 = 4 periods
        wave(&mut p, &msb(0xA5)[4..], true);
        let (e, _) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 100);
        assert_eq!(words(&e), [(0xA5, Fault::None)]);
    }

    #[test]
    fn gap_after_a_whole_word_is_no_fault_and_the_word_end_is_not_listed() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &msb(0x42), true);
        idle(&mut p, 100, true);
        wave(&mut p, &msb(0x24), true);
        wave(&mut p, &msb(0xFF)[..5], true); // open word at the record's end
        let (e, _) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 100);
        assert_eq!(words(&e), [(0x42, Fault::None), (0x24, Fault::None)]);
    }

    #[test]
    fn full_list_sets_overflow_and_zero_rate_is_an_error() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        for v in 0..70u8 {
            wave(&mut p, &msb(v), true);
        }
        let (e, ov) = run(opts(SpiEdge::Rising, SpiOrder::MsbFirst), &p, 100);
        assert_eq!((e.len(), ov), (64, true));
        assert_eq!(e[63].byte(), 63);
        assert!(matches!(Spi::new(DEFAULT, 0, [TH, TH]), Err(CfgError::Zero)));
    }

    #[test]
    fn swapped_lanes_decode_the_same_bus() {
        let mut p = Vec::new();
        idle(&mut p, 5, true);
        wave(&mut p, &msb(0xA5), true);
        wave(&mut p, &msb(0x3C), true);
        let o = opts(SpiEdge::Rising, SpiOrder::MsbFirst);
        let (want, _) = run(o, &p, 7);
        assert_eq!(words(&want), [(0xA5, Fault::None), (0x3C, Fault::None)]);
        // CH1 = DATA, CH2 = CLK: every pair swapped, lane swap bit set
        let swapped: Vec<[u16; 2]> = p.iter().map(|q| [q[1], q[0]]).collect();
        let (got, _) = run(crate::decode_menu::with_lanes_swapped(o, true), &swapped, 7);
        assert_eq!(got, want);
    }
}
