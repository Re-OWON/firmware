//! WS2812 / SK6812 (RGB) LED strip decode of a held record: pure, `no_std`, no heap, fixed RAM. One
//! lane (the `Input` channel: the strip's data line, idle low); the API the job calls (decode::job
//! module doc "Decoder API"): `new` once the input lane's threshold is known, then `feed_pops`.
//!
//! Timing (read from the level runs): a bit is a high pulse, shorter than `ONE_NS` = 0, longer = 1
//! (nominal 0.4 us / 0.8 us); the low between the pulses is not measured; a low of `RESET_US` or
//! more ends the frame (the strip latches). 24 bits per LED, MSB first, in the order G, R, B.
//!
//! Entries (start / end = first sample of the LED's first pulse / last sample of its last pulse):
//! `Led` (value = the LED's number in the frame, counted from 0 modulo 256, in bits 24..31, and its
//! colour 0xRRGGBB below), listed when its 24th bit has been read. A frame ends at a reset low; the
//! bits of a last LED that are fewer than 24 are one `Error` entry (fault `Framing`), and so is a
//! high pulse of `RESET_US` or more (no strip sends it): the frame is lost, the decoder waits for the
//! next reset. A frame starts at a reset low, or at the first sample of the record when the line is
//! low there; a record that starts inside a pulse waits for the first reset. The sample rate must be
//! at least 5 MS/s (`CfgError` below: no list).
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::meas_stream::{code, v2};

/// A high pulse shorter than this is a 0, ns.
pub const ONE_NS: u64 = 550;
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
        Ok(Ws2812 { e: Edges::new(sample_rate, MIN_RATE, th)?, ..Ws2812::empty() })
    }

    /// A decoder with no config (a static's initial value: decode::job::DecodeJob::new; `new`
    /// replaces it).
    pub(super) const fn empty() -> Ws2812 {
        Ws2812 { e: Edges::empty(), led_at: 0, word: 0, n: 0, led: 0, in_frame: false }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            if let Some(edge) = self.e.step(v2(code(p))) {
                self.edge(list, edge);
            }
        }
    }

    fn edge(&mut self, list: &mut EntryList, Edge { rising, at, from }: Edge) {
        if rising {
            // a low run ended: a reset starts a frame (the first run of the record too)
            if from == 0 || self.e.us(at - from) >= RESET_US {
                self.cut(list, from);
                (self.in_frame, self.led) = (true, 0);
            }
        } else if self.in_frame {
            // a high run ended: one bit
            if self.e.us(at - from) >= RESET_US {
                self.cut(list, at);
                self.in_frame = false;
                return;
            }
            if self.n == 0 {
                self.led_at = from;
            }
            self.word = self.word << 1 | u32::from(self.e.ns(at - from) >= ONE_NS);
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

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 10_000_000; // 100 ns per sample

    /// Level runs in ns -> pops (a run of `ns` ns is `ns / 100` samples).
    fn pops(runs: &[(bool, u32)]) -> Vec<u16> {
        let mut out = Vec::new();
        for &(lvl, ns) in runs {
            for _ in 0..ns / 100 {
                let noise = ((out.len() * 7919) % 7) as i8 - 3;
                out.push(i16::from(if lvl { HI } else { LO } + noise) as u16);
            }
        }
        out
    }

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

    fn run(runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        let p = pops(runs);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Ws2812::new(RATE, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for c in p.chunks(chunk) {
            d.feed_pops(&mut l, c);
        }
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
