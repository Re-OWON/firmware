//! NEC infrared remote decode of a held record: pure, `no_std`, no heap, fixed RAM. One lane (the
//! `Input` channel: the demodulated output of an IR receiver module, idle high, the burst = low);
//! the API the job calls (decode::job module doc "Decoder API"): `new` once the input lane's
//! threshold is known, then `feed_pops`.
//!
//! Timing (read from the level runs, nominal in us, accepted band in brackets): leader burst low
//! 9000 [7000, 11000], then high 4500 [3500, 5500] = a frame, or high 2250 [1500, 3000] = a repeat
//! code; then 32 bits, each a low burst of 562 [300, 900] followed by a high of 562 [300, 1125] = 0
//! or 1687 [1125, 2500] = 1; the frame's 33rd burst (stop) is the end. Bits LSB first: address,
//! inverted address, command, inverted command (the 16-bit extended address replaces the first two
//! bytes when the second is not the inverse of the first). A repeat code is the leader, the short
//! high and a stop burst.
//!
//! Entries (start / end = first / last sample): `Start` (the leader and its high), `Device` (value
//! = the address: 8 bits, or 16 bits (high byte = the second byte) for an extended address),
//! `Command` (value = the command byte; fault `Checksum` = the second command byte is not the
//! inverse), `Repeat` (the repeat code, leader through its stop burst). A run outside its band ends
//! the frame: a `Error` entry (fault `Framing`) from the leader to the sample before that run's
//! end. The frame is listed when its last bit has been read (at the stop burst's start); a record
//! that ends earlier lists nothing of it. The sample rate must be at least 20 kS/s (`CfgError`
//! below: no list).
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::meas_stream::{code, v2};

/// Leader burst band, us.
pub const LEADER_US: (u64, u64) = (7000, 11000);
/// High after the leader: a frame, a repeat code (us).
pub const SPACE_US: (u64, u64) = (3500, 5500);
pub const REPEAT_US: (u64, u64) = (1500, 3000);
/// The low burst of each bit and of the stop, us.
pub const BURST_US: (u64, u64) = (300, 900);
/// The high of a bit: a 0 is shorter than `ONE_US.0`, a 1 inside `ONE_US` (us); anything else ends
/// the frame.
pub const ZERO_MIN_US: u64 = 300;
pub const ONE_US: (u64, u64) = (1125, 2500);
/// Least sample rate, samples/s.
pub const MIN_RATE: u32 = 20_000;

const fn within(v: u64, b: (u64, u64)) -> bool {
    v >= b.0 && v <= b.1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// Waiting for a leader burst.
    Idle,
    /// The leader burst ended: its high (frame or repeat) is next.
    Space,
    /// Reading the 32 bits: the burst of the bit `n` / its high.
    Bits,
    /// A repeat code: its stop burst is next.
    Repeat,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nec {
    e: Edges,
    /// First sample of the leader burst, and of the first bit's burst.
    lead: u32,
    bits_at: u32,
    cmd_at: u32,
    /// The bits read so far, LSB first.
    word: u32,
    n: u8,
    st: St,
}

impl Nec {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<Nec, CfgError> {
        Ok(Nec { e: Edges::new(sample_rate, MIN_RATE, th)?, ..Nec::empty() })
    }

    /// A decoder with no config (a static's initial value: decode::job::DecodeJob::new; `new`
    /// replaces it).
    const fn empty() -> Nec {
        Nec { e: Edges::empty(), lead: 0, bits_at: 0, cmd_at: 0, word: 0, n: 0, st: St::Idle }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow flash: rule at `job::Decoder::feed`
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            if let Some(edge) = self.e.step(v2(code(p))) {
                self.edge(list, edge);
            }
        }
    }

    fn edge(&mut self, list: &mut EntryList, Edge { rising, at, from }: Edge) {
        let run_us = self.e.us(at - from);
        if rising {
            // a low run ended: the leader (any state) or a burst
            if within(run_us, LEADER_US) {
                if matches!(self.st, St::Bits | St::Repeat) {
                    // the frame in progress never came to its end
                    self.abort(list, from);
                }
                self.lead = from;
                self.st = St::Space;
            } else if self.st == St::Repeat {
                if within(run_us, BURST_US) {
                    list.push(Entry::new(Kind::Repeat, self.lead, at - 1, 0, Fault::None));
                    self.st = St::Idle;
                } else {
                    self.abort(list, at);
                }
            } else if self.st == St::Bits && !within(run_us, BURST_US) {
                self.abort(list, at);
            }
            return;
        }
        // a high run ended at a falling edge
        match self.st {
            St::Space if within(run_us, SPACE_US) => {
                list.push(Entry::new(Kind::Start, self.lead, at - 1, 0, Fault::None));
                self.st = St::Bits;
                self.n = 0;
                self.word = 0;
                self.bits_at = at;
            }
            St::Space if within(run_us, REPEAT_US) => self.st = St::Repeat,
            St::Space => self.abort(list, at),
            St::Bits => self.bit(list, run_us, at),
            _ => {}
        }
    }

    /// The high that ended at `at` was the high of bit `n` (counting from 0) after its burst.
    fn bit(&mut self, list: &mut EntryList, high_us: u64, at: u32) {
        let one = within(high_us, ONE_US);
        if !one && !(ZERO_MIN_US..ONE_US.0).contains(&high_us) {
            return self.abort(list, at);
        }
        self.word |= u32::from(one) << self.n;
        self.n += 1;
        if self.n == 16 {
            self.cmd_at = at;
        }
        if self.n < 32 {
            return;
        }
        let w = self.word;
        let (a, ai, c, ci) = (w as u8, (w >> 8) as u8, (w >> 16) as u8, (w >> 24) as u8);
        let addr = if ai == !a { u32::from(a) } else { w & 0xFFFF };
        list.push(Entry::new(Kind::Device, self.bits_at, self.cmd_at - 1, addr, Fault::None));
        list.push(Entry::new(
            Kind::Command,
            self.cmd_at,
            at - 1,
            u32::from(c),
            if ci == !c { Fault::None } else { Fault::Checksum },
        ));
        self.st = St::Idle;
    }

    /// A run outside its band: the frame is lost, `Error` from the leader to just before `at`.
    fn abort(&mut self, list: &mut EntryList, at: u32) {
        list.push(Entry::new(Kind::Error, self.lead, at - 1, 0, Fault::Framing));
        self.st = St::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 200_000; // 5 us per sample

    fn pops(runs: &[(bool, u32)]) -> Vec<u16> {
        let mut out = Vec::new();
        for &(lvl, us) in runs {
            for _ in 0..us / 5 {
                let noise = ((out.len() * 7919) % 7) as i8 - 3;
                out.push(i16::from(if lvl { HI } else { LO } + noise) as u16);
            }
        }
        out
    }

    /// A frame: leader, space, 32 bits LSB first of `word`, stop burst, then `tail` us idle.
    fn frame(out: &mut Vec<(bool, u32)>, word: u32, tail: u32) {
        out.push((false, 9000));
        out.push((true, 4500));
        for k in 0..32 {
            out.push((false, 560));
            out.push((true, if word >> k & 1 != 0 { 1690 } else { 560 }));
        }
        out.push((false, 560));
        out.push((true, tail));
    }

    fn std_word(a: u8, c: u8) -> u32 {
        u32::from(a) | u32::from(!a) << 8 | u32::from(c) << 16 | u32::from(!c) << 24
    }

    fn run(runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        let p = pops(runs);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Nec::new(RATE, r.threshold().unwrap()).unwrap();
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
    fn frame_address_command() {
        let mut r = vec![(true, 20_000)];
        frame(&mut r, std_word(0x00, 0x45), 20_000);
        let e = run(&r, 100_000);
        assert_eq!(
            vals(&e),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Device, 0x00, Fault::None),
                (Kind::Command, 0x45, Fault::None)
            ]
        );
        // leader + space = 13.5 ms = 2700 samples from the first low sample (4000)
        assert_eq!((e[0].start, e[0].end()), (4000, 4000 + 2700 - 1));
        assert_eq!(e[1].start, 4000 + 2700);
    }

    #[test]
    fn extended_address_and_bad_inverse() {
        // extended: the second byte is not the inverse of the first -> 16-bit address 0x1234,
        // command 0x0F ok
        let w = 0x34u32 | 0x12 << 8 | 0x0F << 16 | 0xF0 << 24;
        let mut r = vec![(true, 5000)];
        frame(&mut r, w, 10_000);
        // a standard address with a wrong inverted command
        frame(&mut r, std_word(0x7F, 0x20) ^ 1 << 24, 10_000);
        let e = run(&r, 777);
        assert_eq!(
            vals(&e),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Device, 0x1234, Fault::None),
                (Kind::Command, 0x0F, Fault::None),
                (Kind::Start, 0, Fault::None),
                (Kind::Device, 0x7F, Fault::None),
                (Kind::Command, 0x20, Fault::Checksum),
            ]
        );
    }

    #[test]
    fn repeat_code() {
        let mut r = vec![(true, 5000)];
        frame(&mut r, std_word(0x04, 0x08), 40_000);
        for _ in 0..2 {
            r.push((false, 9000));
            r.push((true, 2250));
            r.push((false, 560));
            r.push((true, 95_000));
        }
        let e = run(&r, 1000);
        assert_eq!(
            e.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![Kind::Start, Kind::Device, Kind::Command, Kind::Repeat, Kind::Repeat]
        );
        // the repeat spans leader + short high + stop burst = 11.81 ms
        assert_eq!(e[3].end() - e[3].start + 1, (9000 + 2250 + 560) / 5);
    }

    #[test]
    fn broken_timing_is_one_error_then_a_new_frame_decodes() {
        let mut r = vec![(true, 5000)];
        // a leader with a 7 ms space: outside the bands
        r.push((false, 9000));
        r.push((true, 7000));
        r.push((false, 560));
        r.push((true, 10_000));
        frame(&mut r, std_word(0x10, 0x20), 10_000);
        // a bit with a 5 ms high
        r.push((false, 9000));
        r.push((true, 4500));
        r.push((false, 560));
        r.push((true, 5000));
        r.push((false, 560));
        r.push((true, 10_000));
        let e = run(&r, 123);
        assert_eq!(
            e.iter().map(|e| (e.kind, e.fault)).collect::<Vec<_>>(),
            vec![
                (Kind::Error, Fault::Framing),
                (Kind::Start, Fault::None),
                (Kind::Device, Fault::None),
                (Kind::Command, Fault::None),
                (Kind::Start, Fault::None),
                (Kind::Error, Fault::Framing)
            ]
        );
    }

    /// A leader burst inside a frame or in place of a repeat code's stop burst ends that frame with
    /// an error up to the new leader, and the new frame decodes.
    #[test]
    fn a_frame_cut_by_a_new_leader_is_one_error() {
        for (space, bits) in [(4500, 0), (4500, 10), (4500, 31), (2250, 0)] {
            let mut r = vec![(true, 5000), (false, 9000), (true, space)];
            for _ in 0..bits {
                r.extend([(false, 560), (true, 560)]);
            }
            let cut = r.iter().map(|x| x.1 / 5).sum::<u32>();
            frame(&mut r, std_word(0x10, 0x20), 10_000);
            let e = run(&r, 123);
            let at = e.iter().position(|e| e.kind == Kind::Error).expect("an error entry");
            assert_eq!(e[at].fault, Fault::Framing);
            assert_eq!((e[at].start, e[at].end()), (1000, cut - 1), "{space} {bits}");
            assert_eq!(
                vals(&e[at + 1..]),
                [
                    (Kind::Start, 0, Fault::None),
                    (Kind::Device, 0x10, Fault::None),
                    (Kind::Command, 0x20, Fault::None)
                ]
            );
        }
    }

    /// Complete frames and repeat codes with every leader the band accepts, each right after the
    /// last stop burst: no error.
    #[test]
    fn complete_frames_with_leaders_at_the_band_edges_are_no_error() {
        let mut r = vec![(true, 5000)];
        for leader in [LEADER_US.0 as u32, LEADER_US.1 as u32] {
            let at = r.len();
            frame(&mut r, std_word(0x10, 0x20), 600);
            r[at].1 = leader;
            r.extend([(false, leader), (true, 2250), (false, 560), (true, 600)]);
        }
        let e = run(&r, 123);
        let kinds: Vec<Kind> = e.iter().map(|e| e.kind).collect();
        let one = [Kind::Start, Kind::Device, Kind::Command, Kind::Repeat];
        assert_eq!(kinds, [one, one].concat());
        assert!(e.iter().all(|e| e.fault == Fault::None));
    }

    #[test]
    fn chunking_does_not_matter() {
        let mut r = vec![(true, 3000)];
        frame(&mut r, std_word(0xA5, 0x5A), 8000);
        frame(&mut r, std_word(0x01, 0xFE), 8000);
        let whole = run(&r, 1 << 20);
        assert_eq!(whole.len(), 6);
        for c in [1, 17, 999] {
            assert_eq!(run(&r, c), whole, "chunk {c}");
        }
    }

    #[test]
    fn slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert!(Nec::new(10_000, th).is_err());
        assert!(Nec::new(20_000, th).is_ok());
    }
}
