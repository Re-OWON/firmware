//! WS2812 / SK6812 (RGB, RGBW) LED strip decode of a record: pure, `no_std`, no heap, fixed RAM.
//! One lane (the `Input` channel: the strip's data line, idle low). A bit is a high pulse and the
//! low after it, 1 or 0 by their ratio; a low of `RESET_US` or more ends the frame. 24 bits per LED
//! (G, R, B), 32 with RGBW LEDs, MSB first. Entries: `Led`, `LedRgbw`, or `Error`. The decoder
//! accepts rates from 5 MS/s; which pulse widths read right at which rate is listed in the README.
//! Full rules: `mcu/scope-core/src/decode/README.md`, section "ws2812".
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{EntryList, Fault, Kind, led_value};
use crate::decode::menu::LedType;

/// Before a pause a high pulse shorter than this is a 0, ns.
pub const ONE_NS: u64 = 550;
/// A low shorter than this is not the one of a 0 (0.85 - 0.15 us), ns.
const ZERO_LOW_NS: u64 = 700;
/// The least high a low under `ZERO_LOW_NS` makes a 1, ns: the shortest 1 (0.6 - 0.15 us) as 25
/// MS/s shows it (11 samples). Below it, at 12.5 MS/s, a 0 of 0.4 / 0.7 us would be a 1.
const ONE_HIGH_NS: u64 = 440;
/// A low longer than this is a pause between two bits, not a part of the bit, ns.
const PAUSE_NS: u64 = 1200;
/// A low of at least this ends the frame, us.
pub const RESET_US: u64 = 50;
/// Least sample rate, samples/s.
pub const MIN_RATE: u32 = 5_000_000;
/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ws2812 {
    e: Edges,
    /// First sample of the LED being read.
    led_at: u32,
    /// The last high pulse, samples.
    high: u32,
    /// The bits of that LED so far, first bit highest.
    word: u32,
    /// Bits read of it.
    n: u8,
    /// The LEDs of the frame before it; stays at 255, from where on an LED has no number.
    led: u8,
    /// In a frame (else waiting for a reset).
    in_frame: bool,
    led_type: LedType,
}

impl Ws2812 {
    /// The decoder of RGB LEDs for a record at `sample_rate` samples/s with the input lane's
    /// threshold; Err = not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<Ws2812, CfgError> {
        let e = Edges::new(sample_rate, MIN_RATE, th)?;
        let led_type = LedType::Rgb;
        Ok(Ws2812 { e, led_at: 0, high: 0, word: 0, n: 0, led: 0, in_frame: false, led_type })
    }

    /// This decoder, for LEDs of type `led_type`.
    pub const fn with_led(self, led_type: LedType) -> Ws2812 {
        Ws2812 { led_type, ..self }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        let mut pops = pops.iter();
        while let Some(edge) = self.e.next_edge(&mut pops) {
            self.edge(list, edge);
        }
    }

    /// The read is over: the pulse before its last low is a bit if that low is a pause already.
    /// A shorter one can still grow, so it tells no bit and the LED stays unlisted.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn finish(&mut self, list: &mut EntryList) {
        let low = self.e.run();
        if self.in_frame && self.e.level() == Some(false) && self.e.ns(low) > PAUSE_NS {
            self.bit(list, self.e.since(), low);
        }
    }

    fn edge(&mut self, list: &mut EntryList, Edge { rising, at, from }: Edge) {
        let run = at - from;
        let long = self.e.us(run) >= RESET_US;
        if rising {
            if self.in_frame {
                self.bit(list, from, run);
            }
            if long {
                self.cut(list, from);
                (self.in_frame, self.led) = (true, 0);
            }
        } else if long {
            self.cut(list, at);
            self.in_frame = false;
        } else {
            if self.n == 0 {
                self.led_at = from;
            }
            self.high = run;
        }
    }

    /// One bit: the last high pulse, which ended before sample `at`, and `low` samples after it.
    #[cfg_attr(target_os = "none", optimize(size))]
    fn bit(&mut self, list: &mut EntryList, at: u32, low: u32) {
        let (high_ns, low_ns) = (self.e.ns(self.high), self.e.ns(low));
        let one = if low_ns > PAUSE_NS {
            high_ns >= ONE_NS
        } else {
            is_one(self.high, low) || (high_ns >= ONE_HIGH_NS && low_ns < ZERO_LOW_NS)
        };
        self.word = self.word << 1 | u32::from(one);
        self.n += 1;
        let led_bits = match self.led_type {
            LedType::Rgb => 24,
            LedType::Rgbw => 32,
        };
        if self.n == led_bits {
            // wire order G, R, B, W -> R, G, B, W; the bits of an RGB LED start at bit 23
            let [w, b, r, g] = (self.word << (32 - led_bits)).to_le_bytes();
            let (kind, value) = match self.led_type {
                LedType::Rgb => {
                    let number = (self.led < u8::MAX).then_some(self.led);
                    (Kind::Led, led_value(number, u32::from_be_bytes([0, r, g, b])))
                }
                LedType::Rgbw => (Kind::LedRgbw, u32::from_be_bytes([r, g, b, w])),
            };
            list.add(kind, self.led_at, at - 1, value, Fault::None);
            self.led = self.led.saturating_add(1);
            self.n = 0;
        }
    }

    /// The frame ends before sample `at`: the bits of an unfinished LED are one `Error`.
    #[cfg_attr(target_os = "none", optimize(size))]
    fn cut(&mut self, list: &mut EntryList, at: u32) {
        if self.in_frame && self.n != 0 {
            list.add(Kind::Error, self.led_at, at - 1, 0, Fault::Framing);
        }
        self.n = 0;
        self.word = 0;
    }
}

/// A bit of `high` and `low` samples is a 1 by its ratio: the high is longer than 3/4 of the low.
/// A pulse is up to one sample longer or shorter than its time, so from 4 samples of high on the
/// low counts one less: an SK6812 1 of 0.6 / 0.75 us is a 1 at 10 MS/s (6 / 8 samples). At 3 or
/// less (5 MS/s) that sample is too much: a WS2812 0 of 0.42 / 0.83 us (3 / 4 samples) would be a
/// 1.
fn is_one(high: u32, low: u32) -> bool {
    4 * high + 3 * u32::from(high > 3) > 3 * low
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ops::RangeInclusive;

    use super::*;
    use crate::decode::level::Range;
    use crate::decode::list::Entry;
    use crate::decode::menu::Format;
    use crate::decode::test_support::pops;
    use crate::decode::text::entry_text;

    /// The LEDs' colours as 0xRRGGBB, sent as G, R, B MSB first; then a reset low of `reset_us`.
    fn frame(out: &mut Vec<(bool, u32)>, leds: &[u32], reset_us: u32) {
        for &c in leds {
            let grb = (c >> 8 & 0xFF) << 16 | (c >> 16 & 0xFF) << 8 | (c & 0xFF);
            for k in (0..24).rev() {
                let one = grb >> k & 1 != 0;
                out.push((true, if one { 800 } else { 400 }));
                out.push((false, if one { 400 } else { 800 }));
            }
        }
        out.push((false, reset_us * 1000));
    }

    /// The entries of `runs` at 10 MS/s, fed in chunks of `chunk`.
    fn run(runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        run_at(10_000_000, runs, chunk)
    }

    fn run_at(rate: u32, runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        run_led(LedType::Rgb, rate, runs, chunk)
    }

    fn run_led(led: LedType, rate: u32, runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        let p = pops(runs, 1_000_000_000 / rate);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Ws2812::new(rate, r.threshold().unwrap()).unwrap().with_led(led);
        let mut l = EntryList::new();
        for c in p.chunks(chunk) {
            d.feed_pops(&mut l, c);
        }
        d.finish(&mut l);
        assert_eq!(d.samples(), p.len() as u32);
        l.entries().to_vec()
    }

    fn vals(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    #[test]
    fn three_leds_decode_to_their_colours() {
        let mut r = vec![(false, 60_000)];
        frame(&mut r, &[0xFF0000, 0x00FF80, 0x1234AB], 60);
        let e = run(&r, 100_000);
        assert_eq!(
            vals(&e),
            vec![
                (Kind::Led, 0xFF0000, Fault::None),
                (Kind::Led, 1 << 24 | 0x00FF80, Fault::None),
                (Kind::Led, 2 << 24 | 0x1234AB, Fault::None)
            ]
        );
        // 600 samples of reset low, then 24 bits of 1.2 us (12 samples); the last bit is a 0: its
        // low of 8 samples is not part of the LED
        assert_eq!((e[0].start, e[0].end()), (600, 600 + 24 * 12 - 8 - 1));
        assert_eq!(e[1].start, 600 + 24 * 12);
    }

    /// The first `n` bits of an RGBW LED of colour 0xRRGGBBWW: G, R, B, W, MSB first, with the
    /// pulses of an SK6812.
    fn rgbw_bits(out: &mut Vec<(bool, u32)>, colour: u32, n: u32) {
        let [r, g, b, w] = colour.to_be_bytes();
        let wire = u32::from_be_bytes([g, r, b, w]);
        for k in (32 - n..32).rev() {
            let (high, low) = if wire >> k & 1 != 0 { (600, 600) } else { (300, 900) };
            out.extend([(true, high), (false, low)]);
        }
    }

    #[test]
    fn three_rgbw_leds_decode_to_their_colours() {
        let leds = [0x1234_5678, 0xFF80_0AC3, 0x0000_0001];
        let mut r = vec![(false, 60_000)];
        for c in leds {
            rgbw_bits(&mut r, c, 32);
        }
        r.push((false, 60_000));
        let e = run_led(LedType::Rgbw, 10_000_000, &r, 77);
        assert_eq!(vals(&e), leds.map(|c| (Kind::LedRgbw, c, Fault::None)));
        // 600 samples of reset low, then 32 bits of 1.2 us (12 samples); the last bit of the first
        // LED is a 0: its low of 9 samples is not part of the LED
        assert_eq!((e[0].start, e[0].end()), (600, 600 + 32 * 12 - 9 - 1));
        assert_eq!(e[1].start, 600 + 32 * 12);
    }

    /// The bits of an LED that the reset cuts off are one `Error`, 24 of them too (an RGB LED is
    /// whole with these), and the next frame reads from its first bit.
    #[test]
    fn a_frame_that_ends_inside_an_rgbw_led_is_one_error() {
        for n in [1, 24, 31] {
            let mut r = vec![(false, 60_000)];
            rgbw_bits(&mut r, 0x1234_5678, 32);
            rgbw_bits(&mut r, 0xFFFF_FFFF, n);
            r.push((false, 60_000));
            rgbw_bits(&mut r, 0x9ABC_DEF0, 32);
            r.push((false, 60_000));
            assert_eq!(
                vals(&run_led(LedType::Rgbw, 10_000_000, &r, 123)),
                [
                    (Kind::LedRgbw, 0x1234_5678, Fault::None),
                    (Kind::Error, 0, Fault::Framing),
                    (Kind::LedRgbw, 0x9ABC_DEF0, Fault::None)
                ],
                "{n} bits"
            );
        }
    }

    /// A low that the end of the read cuts short does not tell a 0 from a 1: its LED would show
    /// a wrong colour (blue off by one) and no fault. After a low over `PAUSE_NS` it is listed.
    #[test]
    fn an_led_whose_last_low_the_read_cuts_short_is_not_listed() {
        for last in [0x123456, 0x123457] {
            for (low, listed) in [(300, 1), (1200, 1), (1300, 2)] {
                let mut r = vec![(false, 60_000)];
                frame(&mut r, &[0xABCDEF, last], 0);
                r.truncate(r.len() - 2);
                r.push((false, low));
                let want = [0xABCDEF, 1 << 24 | last];
                let got: Vec<u32> = run(&r, 100).iter().map(|e| e.value).collect();
                assert_eq!(got, want[..listed], "{last:06X}, last low {low} ns");
            }
        }
    }

    /// The number of an LED has 8 bits: past them the text would name another LED of the strip. The
    /// bus row, the event list and DECODE.CSV all show `entry_text`.
    #[test]
    fn leds_from_255_on_show_their_colour_without_a_number() {
        let mut r = vec![(false, 60_000)];
        frame(&mut r, &[0x00FF80; 258], 60);
        let p = pops(&r, 100);
        let mut range = Range::new();
        range.add_pops(&p);
        let mut d = Ws2812::new(10_000_000, range.threshold().unwrap()).unwrap();
        // a list holds 64 entries: the last LEDs go to one of their own
        let (first, last) = p.split_at(p.len() - 600 - 5 * 288);
        d.feed_pops(&mut EntryList::new(), first);
        let mut l = EntryList::new();
        d.feed_pops(&mut l, last);
        d.finish(&mut l);
        let texts: Vec<String> = l.entries().iter().map(text).collect();
        let want = ["253:00FF80", "254:00FF80", "00FF80", "00FF80", "00FF80"];
        assert_eq!(texts[texts.len() - 5..], want);
    }

    fn text(e: &Entry) -> String {
        let mut s = String::new();
        entry_text(&mut s, e, Format::Hex).unwrap();
        s
    }

    #[test]
    fn frames_and_the_led_number_restart_at_a_reset() {
        let mut r = vec![(false, 60_000)];
        frame(&mut r, &[0x010203, 0x040506], 55);
        frame(&mut r, &[0x0A0B0C], 55);
        let e = run(&r, 777);
        let v: Vec<u32> = e.iter().map(|e| e.value).collect();
        assert_eq!(v, [0x010203, 1 << 24 | 0x040506, 0x0A0B0C]);
    }

    #[test]
    fn a_short_low_does_not_end_the_frame_and_a_cut_led_is_one_error() {
        let mut r = vec![(false, 60_000)];
        frame(&mut r, &[0xFFFFFF], 49);
        frame(&mut r, &[0x000001], 60);
        // 10 bits, then the reset
        r.truncate(r.len() - 1);
        for _ in 0..10 {
            r.extend([(true, 800), (false, 400)]);
        }
        r.extend([(false, 60_000), (true, 400), (false, 60_000)]);
        let e = run(&r, 123);
        assert_eq!(
            vals(&e),
            vec![
                (Kind::Led, 0xFFFFFF, Fault::None),
                (Kind::Led, 1 << 24 | 0x000001, Fault::None),
                (Kind::Error, 0, Fault::Framing)
            ]
        );
    }

    #[test]
    fn a_record_starting_in_a_pulse_waits_for_the_reset() {
        let mut r = vec![(true, 800), (false, 400), (true, 400), (false, 400)];
        r.push((false, 60_000));
        frame(&mut r, &[0x112233], 60);
        let e = run(&r, 50);
        assert_eq!(vals(&e), vec![(Kind::Led, 0x112233, Fault::None)]);
    }

    #[test]
    fn a_record_starting_in_a_bit_gap_waits_for_the_reset() {
        let mut r = vec![(false, 400)];
        for _ in 0..10 {
            r.extend([(true, 800), (false, 400)]);
        }
        frame(&mut r, &[0x112233, 0x778899], 60);
        frame(&mut r, &[0x445566], 60);
        assert_eq!(vals(&run(&r, 50)), vec![(Kind::Led, 0x445566, Fault::None)]);
    }

    /// The least rate takes 2 or 3 samples of a 420 ns pulse, by its phase: the low after it tells
    /// the bit. The 1 of an SK6812 is as long as its low.
    #[test]
    fn pulses_off_the_sample_grid_decode_at_the_least_rate() {
        let leds = [0x000001, 0x123457, 0xFF00A5, 0x5A5A5B];
        for (zero, one) in [((420, 830), (810, 440)), ((310, 890), (600, 600))] {
            let mut r = vec![(false, 60_190)];
            for bit in leds.iter().flat_map(|c| {
                let grb = (c >> 8 & 0xFF) << 16 | (c >> 16 & 0xFF) << 8 | (c & 0xFF);
                (0..24).rev().map(move |k| grb >> k & 1 != 0)
            }) {
                let (high, low) = if bit { one } else { zero };
                r.extend([(true, high), (false, low)]);
            }
            r.push((false, 60_000));
            let got: Vec<u32> = run_at(MIN_RATE, &r, 64).iter().map(|e| e.value).collect();
            let want: Vec<u32> = (0..).zip(leds).map(|(n, c)| n << 24 | c).collect();
            assert_eq!(got, want, "zero {zero:?} one {one:?}");
        }
    }

    /// The limit of the least rate: a WS2812 0 (420 / 830 ns) and an SK6812 1 (600 / 700 ns) can
    /// give the same samples, so no rule tells them apart. Inside a frame both read 0, before a
    /// pause both read 1.
    #[test]
    fn a_long_0_and_a_long_low_1_give_the_same_samples_at_the_least_rate() {
        let zeros = [(true, 400), (false, 800)].repeat(23);
        // the first bit of an LED (bit 7 of G), its high pulse seen in 3 samples
        let first = |lead, high, low| {
            [&[(false, lead), (true, high), (false, low)], &zeros[..], &[(false, 60_000)]].concat()
        };
        // the last bit of an LED (bit 0 of B), then a pause of 10 us and one more LED
        let last = |lead, high| {
            let bit = [(true, high), (false, 10_000)];
            [&[(false, lead)], &zeros[..], &bit, &zeros, &bit, &[(false, 60_000)]].concat()
        };
        let show = |runs: &[_]| -> Vec<u32> {
            run_at(MIN_RATE, runs, 64).iter().map(|e| e.value).collect()
        };
        let (ws_0, sk_1) = (first(60_190, 420, 830), first(60_150, 600, 700));
        assert_eq!(pops(&ws_0, 200)[..400], pops(&sk_1, 200)[..400]);
        assert_eq!((show(&ws_0), show(&sk_1)), (vec![0], vec![0]));
        // a low of 600 ns: the 1 is a 1
        assert_eq!(show(&first(60_150, 600, 600)), [0x00_8000]);

        let (ws_0, sk_1) = (last(60_190, 420), last(60_150, 600));
        assert_eq!(pops(&ws_0, 200)[..480], pops(&sk_1, 200)[..480]);
        assert_eq!((show(&ws_0)[0], show(&sk_1)[0]), (1, 1));
        // a high of 400 ns: the 0 is a 0
        assert_eq!(show(&last(60_190, 400))[0], 0);
    }

    /// A bit on the wire: is it a 1, its high and its low in ns.
    type Bit = (bool, u32, u32);

    /// The bits of a WS2812 and of an SK6812; the high and the low may each be 150 ns off.
    const NOMINAL: [Bit; 4] =
        [(false, 400, 850), (true, 800, 450), (false, 300, 900), (true, 600, 600)];

    /// `high` / `low` ns lie inside the +-150 ns of a 0 (`one` false) or of a 1 of either LED type.
    fn is_allowed(one: bool, high: u32, low: u32) -> bool {
        NOMINAL
            .iter()
            .any(|&(o, h, l)| o == one && high.abs_diff(h) <= 150 && low.abs_diff(l) <= 150)
    }

    /// The first bit of an LED, `high` / `low` ns, that starts `phase` ns after a sample: how many
    /// samples its pulse and its low take, and what it reads; None: the pulse lies between two
    /// samples and the LED is one bit short.
    fn read_first(sample: u32, phase: u32, high: u32, low: u32) -> ((u32, u32), Option<bool>) {
        let start = 60_000 + phase;
        let zeros = [(true, 400), (false, 800)].repeat(23);
        let runs = [&[(false, start), (true, high), (false, low)], &zeros[..], &[(false, 60_000)]]
            .concat();
        let at = [start, start + high, start + high + low].map(|t| t.div_ceil(sample));
        let e = run_at(1_000_000_000 / sample, &runs, 1 << 20);
        let got = match e[..] {
            [e] if e.kind == Kind::Led && e.value & !0x8000 == 0 => Some(e.value != 0),
            [] => None,
            _ => panic!("{e:?}"),
        };
        ((at[1] - at[0], at[2] - at[1]), got)
    }

    /// Both LED types, each pulse nominal and at the ends of its tolerance, at every phase to the
    /// samples. `UNREADABLE` names what reads wrong in some phases: there the samples are the ones
    /// of a bit of the other value, or none, so no rule reads both.
    #[test]
    fn both_led_types_read_right_at_every_sample_phase() {
        // allowed as a 0 and as a 1 at any rate: WS2812 0; SK6812 0 and 1
        const EITHER: [Bit; 3] = [(false, 550, 700), (false, 450, 750), (true, 450, 750)];
        // the sample time in ns, and the bits it cannot read in every phase
        const UNREADABLE: [(u32, &[Bit]); 9] = [
            // SK6812 0 with a pulse shorter than the sample time: it can lie between two samples;
            // SK6812 1, as WS2812 0 of 400 / 700 (the first two) and 550 / 850 ns
            (
                200,
                &[
                    (false, 150, 750),
                    (false, 150, 900),
                    (false, 150, 1050),
                    (true, 450, 450),
                    (true, 450, 600),
                    (true, 600, 750),
                    (true, 750, 750),
                ],
            ),
            // WS2812 0, as SK6812 1 of 600 / 750 ns
            (100, &[(false, 550, 850)]),
            // the same, and SK6812 1 as WS2812 0 of 400 / 700 ns
            (80, &[(false, 550, 850), (true, 450, 600)]),
            (40, &[]),
            (20, &[]),
            (10, &[]),
            (8, &[]),
            (4, &[]),
            (2, &[]),
        ];
        let ends = NOMINAL.iter().flat_map(|&(one, h, l)| {
            [0, 150, 300]
                .into_iter()
                .flat_map(move |dh| [0, 150, 300].map(|dl| (one, h - 150 + dh, l - 150 + dl)))
        });
        let (either, bits): (Vec<_>, Vec<_>) =
            ends.partition(|&(one, h, l)| is_allowed(!one, h, l));
        assert_eq!(either, EITHER);
        let mut wrong_bits = Vec::new();
        for (sample, _) in UNREADABLE {
            // every length is a multiple of 2 ns, so these are all phases that differ
            let read: Vec<_> = bits
                .iter()
                .flat_map(|&bit| (0..sample).step_by(2).map(move |phase| (bit, phase)))
                .map(|(bit, phase)| (bit, read_first(sample, phase, bit.1, bit.2)))
                .collect();
            let mut wrong: Vec<_> =
                read.iter().filter(|(bit, (_, got))| *got != Some(bit.0)).collect();
            for (bit, (samples, _)) in &wrong {
                let twin =
                    samples.0 == 0 || read.iter().any(|(b, (s, _))| b.0 != bit.0 && s == samples);
                assert!(twin, "{sample} ns/sample: {bit:?} reads wrong, only it gives {samples:?}");
            }
            wrong.dedup_by_key(|(bit, _)| *bit);
            let mut wrong: Vec<_> = wrong.iter().map(|(bit, _)| *bit).collect();
            wrong.sort_unstable();
            wrong_bits.push((sample, wrong));
        }
        assert_eq!(wrong_bits, UNREADABLE.map(|(sample, bits)| (sample, bits.to_vec())));
    }

    /// The widths of `bits` that read as `read` in some sample phase, though they are allowed only
    /// as the bit `one`; None: the pulse can lie between two samples.
    struct Misread {
        one: bool,
        read: Option<bool>,
        highs: RangeInclusive<u32>,
        lows: RangeInclusive<u32>,
    }

    /// What one rate reads wrong, all widths in ns.
    struct RateLimits {
        sample: u32,
        misread: &'static [Misread],
        /// Before a pause: the longest high that reads 1 in no phase, and the shortest that reads
        /// 0 in no phase.
        pause: (u32, u32),
    }

    const fn misread(
        one: bool,
        read: Option<bool>,
        highs: RangeInclusive<u32>,
        lows: RangeInclusive<u32>,
    ) -> Misread {
        Misread { one, read, highs, lows }
    }

    /// The widths in steps of 10 ns that can read wrong; the list of the decode README is this
    /// table. 100 MS/s is in it because only its samples show a change of `ONE_NS` by 10 ns up.
    const RATE_LIMITS: [RateLimits; 6] = [
        RateLimits {
            sample: 200,
            misread: &[
                misread(false, None, 150..=190, 750..=1050),
                misread(false, Some(true), 410..=550, 700..=790),
                misread(true, Some(false), 450..=590, 450..=750),
                misread(true, Some(false), 600..=750, 610..=750),
            ],
            pause: (400, 600),
        },
        RateLimits {
            sample: 100,
            misread: &[
                misread(false, Some(true), 410..=550, 700..=790),
                misread(false, Some(true), 510..=550, 760..=890),
                misread(true, Some(false), 450..=490, 610..=690),
                misread(true, Some(false), 560..=590, 710..=750),
            ],
            pause: (500, 600),
        },
        RateLimits {
            sample: 80,
            misread: &[
                misread(false, Some(true), 410..=440, 700..=710),
                misread(false, Some(true), 490..=550, 760..=870),
                misread(true, Some(false), 450..=470, 570..=690),
                misread(true, Some(false), 480..=550, 650..=690),
            ],
            pause: (480, 560),
        },
        RateLimits {
            sample: 40,
            misread: &[
                misread(false, Some(true), 410..=440, 700..=710),
                misread(false, Some(true), 530..=550, 760..=790),
                misread(true, Some(false), 450..=510, 690..=690),
            ],
            pause: (520, 560),
        },
        RateLimits {
            sample: 20,
            misread: &[
                misread(false, Some(true), 550..=550, 760..=770),
                misread(true, Some(false), 450..=510, 690..=690),
            ],
            pause: (540, 560),
        },
        RateLimits { sample: 10, misread: &[], pause: (540, 550) },
    ];

    /// Every high and low in steps of 10 ns over the +-150 ns of the nominal bits, and every high
    /// before a pause, at every sample phase: what reads wrong is `RATE_LIMITS`, no width more and
    /// none less. Widths allowed as a 0 and as a 1 are not judged. Up to 25 MS/s a misread bit
    /// gives the samples of an allowed bit of the other value, so no rule reads both.
    #[test]
    fn the_widths_that_read_wrong_are_the_table_of_rate_limits() {
        for RateLimits { sample, misread, pause } in RATE_LIMITS {
            // the samples of a bit are all the decoder sees of its widths and its phase; widths and
            // sample times are multiples of 10 ns, so are the phases that differ
            let mut seen = BTreeMap::new();
            let mut read = |high: u32, low: u32| -> Vec<((u32, u32), Option<bool>)> {
                (0..sample)
                    .step_by(10)
                    .map(|phase| {
                        let at = [phase, phase + high, phase + high + low];
                        let at = at.map(|t| t.div_ceil(sample));
                        let samples = (at[1] - at[0], at[2] - at[1]);
                        let got = *seen.entry(samples).or_insert_with(|| {
                            let (fed, got) = read_first(sample, phase, high, low);
                            assert_eq!(fed, samples);
                            got
                        });
                        (samples, got)
                    })
                    .collect()
            };
            let widths = |one| {
                (150..=950)
                    .step_by(10)
                    .flat_map(|high| (300..=1050).step_by(10).map(move |low| (high, low)))
                    .filter(move |&(high, low)| is_allowed(one, high, low))
            };
            let mut wrong = BTreeSet::new();
            let mut wrong_samples = BTreeSet::new();
            let mut allowed_samples = BTreeSet::new();
            for one in [false, true] {
                for (high, low) in widths(one) {
                    let judged = !is_allowed(!one, high, low);
                    for (samples, got) in read(high, low) {
                        allowed_samples.insert((one, samples));
                        if judged && got != Some(one) {
                            wrong.insert((one, got, high, low));
                            wrong_samples.insert((one, samples));
                        }
                    }
                }
            }
            let listed: BTreeSet<_> = misread
                .iter()
                .flat_map(|m| {
                    widths(m.one)
                        .filter(|(high, low)| m.highs.contains(high) && m.lows.contains(low))
                        .filter(|&(high, low)| !is_allowed(!m.one, high, low))
                        .map(|(high, low)| (m.one, m.read, high, low))
                })
                .collect();
            let differ: Vec<_> = wrong.symmetric_difference(&listed).collect();
            assert!(
                differ.is_empty(),
                "{sample} ns/sample: {} widths differ from the table, the first is {:?}",
                differ.len(),
                differ[0]
            );
            if sample >= 40 {
                for (one, samples) in wrong_samples {
                    let twin = samples.0 == 0 || allowed_samples.contains(&(!one, samples));
                    assert!(twin, "{sample} ns/sample: only a {one} gives {samples:?}");
                }
            }
            let mut reads = |one: bool| -> Vec<u32> {
                let always = |high: &u32| read(*high, 10_000).iter().all(|r| r.1 != Some(!one));
                (150..=950).step_by(10).filter(always).collect()
            };
            let (zeros, ones) = (reads(false), reads(true));
            let steps = |range: RangeInclusive<u32>| range.step_by(10).collect::<Vec<_>>();
            let want = (steps(150..=pause.0), steps(pause.1..=950));
            assert_eq!((zeros, ones), want, "{sample} ns/sample, before a pause");
        }
    }

    /// A short 1 of an SK6812 with a low longer than its nominal one: 3/4 of that low is more than
    /// the high, and no 0 has a low this short.
    #[test]
    fn a_short_1_with_a_long_low_reads_1_from_25_ms_per_s_on() {
        for sample in [40, 20, 10, 8, 4, 2] {
            for phase in 0..sample {
                let (samples, one) = read_first(sample, phase, 460, 680);
                assert_eq!(one, Some(true), "{sample} ns/sample, phase {phase}: {samples:?}");
            }
        }
        // the price at 25 MS/s: a WS2812 0 at the ends of its tolerance can give the same samples
        let (zero, one) = (read_first(40, 10, 440, 710), read_first(40, 20, 460, 680));
        assert_eq!(zero.0, one.0);
        assert_eq!(zero.1, Some(true));
    }

    /// Below 25 MS/s the time limit changes no bit.
    #[test]
    fn the_ratio_alone_tells_the_bit_at_5_and_10_and_12_5_ms_per_s() {
        for sample in [200, 100, 80] {
            for (high, low) in (1..=15).flat_map(|h| (1..=15).map(move |l| (h, l))) {
                if u64::from(low * sample) <= PAUSE_NS {
                    let got = read_first(sample, 0, high * sample, low * sample);
                    let want = ((high, low), Some(is_one(high, low)));
                    assert_eq!(got, want, "{sample} ns/sample");
                }
            }
        }
    }

    /// Before a pause the low says nothing: the high alone is read. 450 ns (SK6812) and 550 ns
    /// (WS2812) are allowed as a 0 and as a 1, so they have no answer. A pulse of 150 ns can lie
    /// between two samples at 5 MS/s.
    #[test]
    fn before_a_pause_both_led_types_read_right_at_every_sample_phase() {
        for sample in [200, 100, 80, 40] {
            for high in [150, 250, 300, 400, 600, 650, 750, 800, 950] {
                for phase in (0..sample).step_by(2) {
                    let ((seen, _), one) = read_first(sample, phase, high, 10_000);
                    let want = (seen != 0).then_some(high >= 600);
                    assert_eq!(one, want, "{sample} ns/sample, {high} ns, phase {phase}");
                    assert!(seen != 0 || (sample, high) == (200, 150));
                }
            }
        }
    }

    #[test]
    fn a_long_high_is_an_error_not_a_bit() {
        let mut r = vec![(false, 60_000)];
        r.extend([(true, 800), (false, 400), (true, 100_000), (false, 60_000)]);
        frame(&mut r, &[0x445566], 60);
        let e = run(&r, 1000);
        assert_eq!(
            vals(&e),
            vec![(Kind::Error, 0, Fault::Framing), (Kind::Led, 0x445566, Fault::None)]
        );
    }

    #[test]
    fn chunking_does_not_matter() {
        let mut r = vec![(false, 60_000)];
        frame(&mut r, &[0xA5A5A5, 0x5A5A5A], 60);
        let whole = run(&r, 1 << 20);
        assert_eq!(whole.len(), 2);
        for c in [1, 17, 999] {
            assert_eq!(run(&r, c), whole, "chunk {c}");
        }
    }

    #[test]
    fn slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert!(Ws2812::new(4_999_999, th).is_err());
        assert!(Ws2812::new(5_000_000, th).is_ok());
    }
}
