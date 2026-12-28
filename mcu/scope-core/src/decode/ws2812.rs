//! WS2812 / SK6812 (RGB) LED strip decode of a held record: pure, `no_std`, no heap, fixed RAM. One
//! lane (the `Input` channel: the strip's data line, idle low): `new` once the input lane's
//! threshold is known, then `feed_pops`, and `finish` at the end of the read.
//!
//! Timing (read from the level runs): a bit is a high pulse and the low after it, the high longer
//! than 3/4 of the low = 1, else 0 (nominal WS2812 0.8 / 0.45 us and 0.4 / 0.85 us, SK6812 0.6 /
//! 0.6 us and 0.3 / 0.9 us); before a low over `PAUSE_NS` the high alone counts, 1 from `ONE_NS`
//! on. A low of `RESET_US` or more ends the frame (the strip latches). 24 bits per LED, MSB first,
//! in the order G, R, B.
//!
//! Entries (start / end = first sample of the LED's first pulse / last sample of its last pulse):
//! `Led` (value = the LED's number in the frame, counted from 0 modulo 256, in bits 24..31, and its
//! colour 0xRRGGBB below), listed when the low after its last pulse or the read ends. The bits of a
//! last LED that are fewer than 24 are one `Error` entry (fault `Framing`), and so is a high pulse
//! of `RESET_US` or more (no strip sends it): the frame is lost. A frame starts only after a reset
//! low: a record that starts inside a frame shows nothing of it. The sample rate must be at least
//! 5 MS/s (`CfgError` below: no list). There a pulse is 2 to 4 samples, and a WS2812 0 of more than
//! 0.4 us can give the same samples as an SK6812 1, so one of the two reads wrong: before a pause
//! the 0 (as 1), else a 1 with a low of more than 0.6 us (as 0).
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};

/// Before a pause a high pulse shorter than this is a 0, ns.
pub const ONE_NS: u64 = 550;
/// A low longer than this is a pause between two bits, not a part of the bit, ns.
const PAUSE_NS: u64 = 1200;
/// A low of at least this ends the frame, us.
pub const RESET_US: u64 = 50;
/// Least sample rate, samples/s.
pub const MIN_RATE: u32 = 5_000_000;
/// Bits of one LED.
const LED_BITS: u8 = 24;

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
    /// Number of that LED in the frame, modulo 256.
    led: u8,
    /// In a frame (else waiting for a reset).
    in_frame: bool,
}

impl Ws2812 {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<Ws2812, CfgError> {
        let e = Edges::new(sample_rate, MIN_RATE, th)?;
        Ok(Ws2812 { e, led_at: 0, high: 0, word: 0, n: 0, led: 0, in_frame: false })
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        // the tracker runs beside `self`: `edge` reads only its rate
        let mut e = self.e;
        e.feed(pops, |edge| self.edge(list, edge));
        self.e = e;
    }

    /// The read is over: the pulse before its last low is a bit.
    pub fn finish(&mut self, list: &mut EntryList) {
        if self.in_frame && self.e.level() == Some(false) {
            self.bit(list, self.e.since(), self.e.run());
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
    fn bit(&mut self, list: &mut EntryList, at: u32, low: u32) {
        let one = if self.e.ns(low) > PAUSE_NS {
            self.e.ns(self.high) >= ONE_NS
        } else {
            4 * self.high > 3 * low
        };
        self.word = self.word << 1 | u32::from(one);
        self.n += 1;
        if self.n == LED_BITS {
            // wire order G, R, B -> 0xRRGGBB
            let w = self.word;
            let rgb = (w >> 8 & 0xFF) << 16 | (w >> 16 & 0xFF) << 8 | (w & 0xFF);
            let value = u32::from(self.led) << 24 | rgb;
            list.push(Entry::new(Kind::Led, self.led_at, at - 1, value, Fault::None));
            self.led = self.led.wrapping_add(1);
            self.n = 0;
        }
    }

    /// The frame ends before sample `at`: the bits of an unfinished LED are one `Error`.
    fn cut(&mut self, list: &mut EntryList, at: u32) {
        if self.in_frame && self.n != 0 {
            list.push(Entry::new(Kind::Error, self.led_at, at - 1, 0, Fault::Framing));
        }
        self.n = 0;
        self.word = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;
    use crate::decode::test_support::pops;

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
        let p = pops(runs, 1_000_000_000 / rate);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Ws2812::new(rate, r.threshold().unwrap()).unwrap();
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
