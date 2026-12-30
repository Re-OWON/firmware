//! DALI lighting bus (IEC 62386) decode of a held record: pure, `no_std`, no heap, fixed RAM. One
//! lane (the `Input` channel: the bus, idle high, or a controller pin with the inverted level):
//! `new` once the input lane's threshold is known, then `feed_pops`, and `finish` at the end of the
//! read.
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{EntryList, Fault, Kind};

/// The shortest and the longest level run inside a frame, us.
pub const RUN_US: (u64, u64) = (300, 1050);
/// A run of at least this is two halves of a bit, us: the middle of 550 and 650, the inner ends of
/// the two bands.
pub const DOUBLE_US: u64 = 600;
/// Least sample rate, samples/s.
pub const MIN_RATE: u32 = 20_000;

/// Line code: Manchester, 1200 bit/s, a start bit 1, then 8, 16 or 24 bits, MSB first; a 1 ends its
/// bit at the idle level.
///
/// HYPOTHESIS: one half is a run of 333 to 500 us, two are 667 to 1000 us; IEC 62386-101 proves it.
/// Its receiver limits were not read: half a bit of 416.7 us and 1200 bit/s within 10 % are from
/// application notes of Microchip and Silicon Labs. `RUN_US` and `DOUBLE_US` are these bands and
/// one sample at `MIN_RATE` (50 us).
///
/// The idle level is that of a run longer than `RUN_US.1` (no frame holds one), so both polarities
/// read the same; such a run ends a frame, and the next edge starts one. A record that starts
/// inside a frame, or with a shorter idle, waits for the next such run; a frame without that run
/// after it (the record ends) lists nothing.
///
/// Entries, one per byte: `Data` = a backward frame (8 bits); `Device` (address byte), `Command` =
/// a forward frame of 16 bits; `Device`, `Data` (instance byte), `Command` = one of 24 bits. The
/// first starts at the start bit. A frame of another length is one `Error` (fault `Length`); a run
/// outside the bands, or an edge missing in mid-bit, ends the frame as an `Error` (`Framing`).
///
/// RAM: the job's `Decoder` enum holds it; budget in decode::job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dali {
    e: Edges,
    /// First sample of the frame's start bit.
    start: u32,
    /// The bits so far, the start bit first; past 32 bits the first ones are lost (`n` tells).
    word: u32,
    /// Bits read, the start bit included (saturating).
    n: u8,
    /// In a frame (else waiting for the end of an idle run).
    in_frame: bool,
    /// The idle level of that frame.
    idle: bool,
    /// The last edge was in the middle of a bit (else between two bits).
    mid: bool,
}

impl Dali {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<Dali, CfgError> {
        let e = Edges::new(sample_rate, MIN_RATE, th)?;
        Ok(Dali { e, start: 0, word: 0, n: 0, in_frame: false, idle: false, mid: false })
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

    /// The read is over: an idle run at its end closes the last frame.
    pub fn finish(&mut self, list: &mut EntryList) {
        if self.in_frame && self.e.us(self.e.run()) > RUN_US.1 {
            self.end(list, self.e.since(), self.e.level() == Some(true));
        }
    }

    fn edge(&mut self, list: &mut EntryList, Edge { rising, at, from }: Edge) {
        let us = self.e.us(at - from);
        if us > RUN_US.1 {
            if self.in_frame {
                self.end(list, from, !rising);
            }
            (self.start, self.word, self.n) = (at, 0, 0);
            (self.in_frame, self.idle, self.mid) = (true, !rising, false);
            return;
        }
        if !self.in_frame {
            return;
        }
        let double = us >= DOUBLE_US;
        if us < RUN_US.0 || double && !self.mid {
            return self.error(list, at, Fault::Framing);
        }
        // one half after a mid-bit edge leads to the edge between two bits
        self.mid = double || !self.mid;
        if self.mid {
            self.word = self.word << 1 | u32::from(rising == self.idle);
            self.n = self.n.saturating_add(1);
        }
    }

    /// The frame is over: from sample `last` on the line kept `level` longer than any run inside a
    /// frame.
    fn end(&mut self, list: &mut EntryList, last: u32, level: bool) {
        if level != self.idle {
            return self.error(list, last, Fault::Framing);
        }
        let bytes = match self.n {
            9 => 1,
            17 => 2,
            25 => 3,
            _ => return self.error(list, last, Fault::Length),
        };
        self.in_frame = false;
        // the bit clock of this frame: `last` lies `halves` half bits after its start
        let halves = 2 * u32::from(self.n) - u32::from(self.mid);
        let bit = |k: u32| self.start + (last - self.start) * 2 * k / halves;
        let mut from = self.start;
        for k in 0..bytes {
            let kind = match (k, bytes) {
                (0, 1) | (1, 3) => Kind::Data,
                (0, _) => Kind::Device,
                _ => Kind::Command,
            };
            let to = bit(9 + 8 * k);
            let byte = self.word >> (8 * (bytes - 1 - k)) & 0xFF;
            list.add(kind, from, to - 1, byte, Fault::None);
            from = to;
        }
    }

    /// The frame is lost: one `Error` from its start bit to the sample before `at`.
    fn error(&mut self, list: &mut EntryList, at: u32, fault: Fault) {
        self.in_frame = false;
        list.add(Kind::Error, self.start, at - 1, 0, fault);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;
    use crate::decode::list::Entry;
    use crate::decode::test_support;

    const RATE: u32 = 1_000_000;
    /// Nominal half bit, ns.
    const HALF: u32 = 416_667;
    /// Idle before and after a frame, ns.
    const GAP: u32 = 5_500_000;

    /// Level runs (idle = true, ns).
    type Runs = Vec<(bool, u32)>;

    /// The `len` low bits of `bits` MSB first behind a start bit: a single half bit lasts `half`
    /// ns, two equal ones in a row `double` ns, the frame and its idle lie between two `GAP`s.
    fn frame(bits: u32, len: u32, half: u32, double: u32) -> Runs {
        let mut halves = vec![false, true];
        for k in (0..len).rev() {
            let one = bits >> k & 1 == 1;
            halves.extend([!one, one]);
        }
        let mut r = vec![(true, GAP)];
        let mut k = 0;
        while k < halves.len() {
            let two = halves.get(k + 1) == Some(&halves[k]);
            r.push((halves[k], if two { double } else { half }));
            k += 1 + usize::from(two);
        }
        // the half after a last 1 is part of the idle
        match r.last_mut() {
            Some((true, ns)) => *ns += GAP,
            _ => r.push((true, GAP)),
        }
        r
    }

    fn nominal(bits: u32, len: u32) -> Runs {
        frame(bits, len, HALF, 2 * HALF)
    }

    /// The runs as pops at `rate`.
    fn pops(runs: &[(bool, u32)], rate: u32, inverted: bool) -> Vec<u16> {
        let levels: Runs = runs.iter().map(|&(idle, ns)| (idle != inverted, ns)).collect();
        test_support::pops(&levels, 1_000_000_000 / rate)
    }

    fn decode(p: &[u16], rate: u32, chunk: usize) -> Vec<Entry> {
        let mut r = Range::new();
        r.add_pops(p);
        let mut d = Dali::new(rate, r.threshold().unwrap()).unwrap();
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

    /// The entries of the runs, the same for both polarities.
    fn run(runs: &[(bool, u32)], rate: u32) -> Vec<Entry> {
        let e = decode(&pops(runs, rate, false), rate, 512);
        assert_eq!(decode(&pops(runs, rate, true), rate, 512), e, "inverted");
        e
    }

    /// What a good frame of `len` bits lists.
    fn good(bits: u32, len: u32) -> Vec<(Kind, u32, Fault)> {
        let kinds: &[Kind] = match len {
            8 => &[Kind::Data],
            16 => &[Kind::Device, Kind::Command],
            _ => &[Kind::Device, Kind::Data, Kind::Command],
        };
        let byte = |k: usize| bits.to_be_bytes()[4 - kinds.len() + k];
        kinds.iter().enumerate().map(|(k, &kind)| (kind, byte(k).into(), Fault::None)).collect()
    }

    const FRAMES: [(u32, u32); 9] = [
        (0xFF, 8),
        (0x00, 8),
        (0xA5, 8),
        (0xFE80, 16),
        (0x0190, 16),
        (0x0000, 16),
        (0xFFFF, 16),
        (0xC1_FE_30, 24),
        (0x00_80_01, 24),
    ];

    #[test]
    fn every_frame_type_reads_in_both_polarities() {
        for (bits, len) in FRAMES {
            assert_eq!(vals(&run(&nominal(bits, len), RATE)), good(bits, len), "{bits:X} {len}");
        }
    }

    #[test]
    fn every_byte_value_reads() {
        for b in 0..=0xFF {
            assert_eq!(vals(&run(&nominal(b, 8), 100_000)), good(b, 8), "{b:X}");
        }
    }

    /// Each limit of a receiver's bands (333.3 to 500 us, 666.7 to 1000 us), at the least sample
    /// rate and at a fast one.
    #[test]
    fn halves_and_doubles_at_the_limits_read() {
        for rate in [MIN_RATE, 33_000, RATE] {
            for half in [333_400, HALF, 500_000] {
                for double in [666_700, 2 * HALF, 1_000_000] {
                    for (bits, len) in FRAMES {
                        let e = run(&frame(bits, len, half, double), rate);
                        assert_eq!(vals(&e), good(bits, len), "{rate} {half} {double} {bits:X}");
                    }
                }
            }
        }
    }

    /// The first entry starts at the start bit; each ends with its last bit, where the next starts.
    #[test]
    fn the_entries_cover_the_bits_of_their_byte() {
        let near = |a: u32, us: u32| assert!(a.abs_diff(us) <= 2, "{a} {us}");
        for (bits, len) in FRAMES {
            let e = run(&nominal(bits, len), RATE);
            near(e[0].start, GAP / 1000);
            for (k, x) in e.iter().enumerate() {
                near(x.end(), GAP / 1000 + (9 + 8 * k as u32) * 2 * HALF / 1000);
                assert!(k == 0 || x.start == e[k - 1].end() + 1);
            }
        }
    }

    #[test]
    fn a_query_and_its_answer_are_two_frames() {
        let mut r = nominal(0x03A0, 16);
        r.pop();
        // the shortest settling time before a backward frame
        r.push((true, 2_900_000));
        r.extend(&nominal(0xFE, 8)[1..]);
        let want = [good(0x03A0, 16), good(0xFE, 8)].concat();
        assert_eq!(vals(&run(&r, RATE)), want);
    }

    #[test]
    fn a_wrong_length_is_a_length_error() {
        for len in [0, 1, 7, 9, 15, 17, 20, 23, 25, 31, 32] {
            let e = run(&nominal(0x5A5A_5A5A, len), RATE);
            assert_eq!(vals(&e), [(Kind::Error, 0, Fault::Length)], "{len}");
            assert_eq!(e[0].start, GAP / 1000);
        }
    }

    /// Any one run of the frame out of its band breaks it, and the frame after it reads.
    #[test]
    fn a_broken_bit_is_a_framing_error() {
        for (bits, len) in FRAMES {
            let frame = nominal(bits, len);
            for k in 1..frame.len() - 1 {
                for ns in [250_000, 1_100_000] {
                    let mut r = frame.clone();
                    r[k].1 = ns;
                    // a long idle level ends the frame there: another number of bits
                    let ends = ns > HALF && r[k].0;
                    r.extend(&nominal(0xA5, 8)[1..]);
                    let e = vals(&run(&r, RATE));
                    if ends {
                        assert!(!e.starts_with(&good(bits, len)), "{bits:X} {len} run {k} {ns}");
                    } else {
                        let error = (Kind::Error, 0, Fault::Framing);
                        assert_eq!(e[0], error, "{bits:X} {len} run {k} {ns}");
                    }
                    assert_eq!(e[e.len() - 1], (Kind::Data, 0xA5, Fault::None));
                }
            }
        }
    }

    /// A start bit of two halves has no edge in its middle.
    #[test]
    fn a_missing_mid_bit_edge_is_a_framing_error() {
        let r = [(true, GAP), (false, 2 * HALF), (true, HALF), (false, HALF), (true, GAP)];
        assert_eq!(vals(&run(&r, RATE)), [(Kind::Error, 0, Fault::Framing)]);
    }

    /// The bus power fails and returns: an error, then the next frame reads.
    #[test]
    fn a_dead_bus_is_an_error_and_the_next_frame_reads() {
        let mut r = vec![(true, GAP), (false, 40_000_000)];
        r.extend(nominal(0xFE80, 16));
        let mut want = vec![(Kind::Error, 0, Fault::Framing); 2];
        want.extend(good(0xFE80, 16));
        assert_eq!(vals(&run(&r, RATE)), want);
    }

    #[test]
    fn noise_below_the_hysteresis_does_not_matter_and_a_spike_breaks_the_frame() {
        let r = nominal(0xC1FE30, 24);
        for inverted in [false, true] {
            let mut p = pops(&r, RATE, inverted);
            for (k, s) in p.iter_mut().enumerate() {
                *s = s.wrapping_add_signed((k * 31 % 19) as i16 - 9);
            }
            assert_eq!(vals(&decode(&p, RATE, 512)), good(0xC1FE30, 24));
            // 20 us of the other level in the third half bit
            let at = (GAP + 2 * HALF) as usize / 1000 + 100;
            for s in &mut p[at..at + 20] {
                *s = (10 - i32::from(*s as i16)) as i16 as u16;
            }
            let e = vals(&decode(&p, RATE, 512));
            assert_eq!(e, [(Kind::Error, 0, Fault::Framing)]);
        }
    }

    /// The record's first or last sample at every place of the first or second of two frames: the
    /// cut one lists nothing, the whole one reads.
    #[test]
    fn a_frame_cut_by_a_record_end_lists_nothing() {
        let rate = 50_000;
        let mut r = nominal(0x0190, 16);
        r.extend(&nominal(0xFE80, 16)[1..]);
        for inverted in [false, true] {
            let p = pops(&r, rate, inverted);
            let at = |ns: u32| (u64::from(ns) * u64::from(rate) / 1_000_000_000) as usize;
            let bits = 2 * 17 * HALF;
            let second = GAP + bits + GAP;
            for cut in (at(GAP - 900_000)..at(GAP + bits)).step_by(3) {
                assert_eq!(vals(&decode(&p[cut..], rate, 64)), good(0xFE80, 16), "start {cut}");
            }
            for cut in (at(second)..at(second + bits + 900_000)).step_by(3) {
                assert_eq!(vals(&decode(&p[..cut], rate, 64)), good(0x0190, 16), "end {cut}");
            }
        }
    }

    #[test]
    fn chunking_does_not_matter() {
        let p = pops(&nominal(0xFE80, 16), RATE, false);
        let whole = decode(&p, RATE, 1 << 20);
        assert_eq!(whole.len(), 2);
        for c in [1, 17, 999] {
            assert_eq!(decode(&p, RATE, c), whole, "chunk {c}");
        }
    }

    #[test]
    fn slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert!(Dali::new(MIN_RATE - 1, th).is_err());
        assert!(Dali::new(MIN_RATE, th).is_ok());
    }
}
