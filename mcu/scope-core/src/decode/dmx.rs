//! DMX512 decode of a held record: pure, `no_std`, no heap, fixed RAM. One lane (the `Input`
//! channel, the line as a single-ended level: idle high); the API the job calls (decode::job module
//! doc "Decoder API"): `new` once the input lane's threshold is known, then `feed_pops`.
//!
//! The line is 250 kbit/s, 8 data bits LSB first, 2 stop bits, read by the UART's byte sampler
//! (`decode::byte::ByteSampler`, shared: the second stop bit is idle high and costs nothing). Frame
//! = BREAK (line low >= `BREAK_BITS` = 22 bit times = 88 us), MAB (mark after break, high >=
//! `MAB_BITS` = 2 bit times = 8 us), the start code (one byte, 0x00 = dimmer data) and up to
//! `MAX_SLOTS` (512) slot bytes. The break is told by the line's own low run (a break is longer
//! than any byte); the sampler meanwhile reads its first 9.5 bit times as a byte 0x00 with the stop
//! bit low, which is dropped (as in decode::lin: a 0x00 slot with a framing error is not listed). A
//! frame ends at the next break; a record needs >= 3 samples per bit = 750 kS/s (`CfgError` below:
//! no list).
//!
//! Entries (start / end = first / last sample): `Break` (value 0; fault `Form` = the break is
//! shorter than 22 bit times or the MAB shorter than 2, by more than the one sample a run may lack:
//! the entry is listed when the MAB ends, i.e. at the start bit of the start code), `Code` (the
//! start code), `Data` (one per slot, slot 1 first; fault `Framing` = stop bit low). Bytes before
//! the first break are ignored.
use crate::decode::byte::{ByteSampler, RawFrame};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::decode::uart::{Bits, Config, Parity};
use crate::meas_stream::{code, v2};

/// DMX512 bit rate, bit/s.
pub const BAUD: u32 = 250_000;
/// Shortest low run listed as a break, in bit times (DMX512-A: break >= 88 us = 22 bits; a run of
/// >= 20 is still taken as a break, shorter than 22 is flagged).
pub const BREAK_MIN_BITS: u64 = 20;
/// Break length the standard asks for, in bit times.
pub const BREAK_BITS: u64 = 22;
/// Mark-after-break length the standard asks for, in bit times (8 us).
pub const MAB_BITS: u64 = 2;
/// Most slots after the start code.
pub const MAX_SLOTS: u16 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// No break seen: bytes are ignored.
    NoBreak,
    /// The break's rising edge was seen; the MAB runs until the next falling edge.
    Mab,
    /// The start code is next.
    Code,
    /// Slot bytes.
    Slots,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dmx {
    s: ByteSampler,
    /// Sample of the last level change; 0 = none yet (the first sample has no level before it).
    since: u32,
    /// The break in progress (listed when the MAB ends): first / last sample, low run too short.
    brk_start: u32,
    brk_end: u32,
    short_break: bool,
    slots: u16,
    st: St,
}

impl Dmx {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<Dmx, CfgError> {
        let cfg = Config { baud: BAUD, bits: Bits::Eight, parity: Parity::None, sample_rate };
        Ok(Dmx {
            s: ByteSampler::new(cfg, th)?,
            since: 0,
            brk_start: 0,
            brk_end: 0,
            short_break: false,
            slots: 0,
            st: St::NoBreak,
        })
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.s.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow flash: rule at `job::Decoder::feed`
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            self.step(list, v2(code(p)));
        }
    }

    /// A run of `samples` is shorter than `bits`: its true length may be up to one sample more.
    fn short(&self, samples: u32, bits: u64) -> bool {
        !self.s.lasts(samples + 1, bits)
    }

    fn step(&mut self, list: &mut EntryList, v: i16) {
        let (edge, frame) = self.s.step_breaks(&mut self.since, v, !list.is_full());
        if let Some(e) = edge {
            let run = e.at - e.from;
            if e.rising {
                if self.s.lasts(run, BREAK_MIN_BITS) {
                    self.brk_start = e.from;
                    self.brk_end = e.at - 1;
                    // a break the record starts in is longer than its visible part
                    self.short_break = e.from != 0 && self.short(run, BREAK_BITS);
                    self.slots = 0;
                    self.st = St::Mab;
                }
            } else if self.st == St::Mab {
                let fault = if self.short_break || self.short(run, MAB_BITS) {
                    Fault::Form
                } else {
                    Fault::None
                };
                list.push(Entry::new(Kind::Break, self.brk_start, self.brk_end, 0, fault));
                self.st = St::Code;
            }
        }
        if let Some(f) = frame {
            self.byte(list, f);
        }
    }

    /// A byte the sampler finished.
    fn byte(&mut self, list: &mut EntryList, f: RawFrame) {
        let fault = if f.stop { Fault::None } else { Fault::Framing };
        match self.st {
            St::NoBreak | St::Mab => {}
            St::Code => {
                list.push(Entry::new(Kind::Code, f.start, f.end, u32::from(f.byte), fault));
                self.st = St::Slots;
            }
            St::Slots => {
                list.push(Entry::new(Kind::Data, f.start, f.end, u32::from(f.byte), fault));
                self.slots += 1;
                if self.slots >= MAX_SLOTS {
                    self.st = St::NoBreak;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 2_000_000; // 8 samples per bit
    const SPB: usize = 8;

    /// A DMX frame as bits: `brk` low bits, `mab` high bits, then each byte as start + 8 data (LSB
    /// first) + 2 stop.
    fn frame(brk: usize, mab: usize, bytes: &[u8]) -> Vec<bool> {
        let mut b = vec![false; brk];
        b.extend(vec![true; mab]);
        for &x in bytes {
            b.push(false);
            b.extend((0..8).map(|k| x >> k & 1 != 0));
            b.extend([true, true]);
        }
        b
    }

    fn pops(bits: &[bool]) -> Vec<u16> {
        (0..bits.len() * SPB)
            .map(|i| {
                let noise = ((i * 7919) % 7) as i8 - 3;
                i16::from(if bits[i / SPB] { HI } else { LO } + noise) as u16
            })
            .collect()
    }

    fn run(bits: &[bool], chunk: usize) -> Vec<Entry> {
        let p = pops(bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Dmx::new(RATE, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for c in p.chunks(chunk) {
            d.feed_pops(&mut l, c);
        }
        assert_eq!(d.samples(), p.len() as u32);
        l.entries().to_vec()
    }

    fn idle(n: usize) -> Vec<bool> {
        vec![true; n]
    }

    #[test]
    fn frame_break_code_slots() {
        let mut bits = idle(20);
        bits.extend(frame(24, 4, &[0x00, 0x12, 0xFF, 0x00, 0x80]));
        bits.extend(idle(8));
        let e = run(&bits, 1000);
        let kinds: Vec<(Kind, u32, Fault)> = e.iter().map(|e| (e.kind, e.value, e.fault)).collect();
        assert_eq!(
            kinds,
            vec![
                (Kind::Break, 0, Fault::None),
                (Kind::Code, 0x00, Fault::None),
                (Kind::Data, 0x12, Fault::None),
                (Kind::Data, 0xFF, Fault::None),
                // a 0x00 slot with its stop bits high is listed (only the framing-error one is
                // dropped)
                (Kind::Data, 0x00, Fault::None),
                (Kind::Data, 0x80, Fault::None),
            ]
        );
        // the break spans 24 bits from the falling edge at bit 20 (sample 160 .. 160 + 192 - 1)
        assert_eq!((e[0].start, e[0].end()), (160, 160 + 24 * SPB as u32 - 1));
        // the start code's start bit follows the 4-bit MAB
        assert_eq!(e[1].start, 160 + (24 + 4) as u32 * SPB as u32);
        assert_eq!(e[2].start - e[1].start, 11 * SPB as u32);
    }

    #[test]
    fn short_break_and_mab_flagged() {
        let mut bits = idle(10);
        bits.extend(frame(21, 4, &[0x00, 0x01])); // 21 bits: taken as a break, flagged
        bits.extend(frame(24, 1, &[0x00, 0x02])); // MAB 1 bit < 2
        bits.extend(frame(24, 2, &[0x00, 0x03])); // good
        let e = run(&bits, 64);
        let brk: Vec<Fault> = e.iter().filter(|e| e.kind == Kind::Break).map(|e| e.fault).collect();
        assert_eq!(brk, vec![Fault::Form, Fault::Form, Fault::None]);
        assert_eq!(
            e.iter().filter(|e| e.kind == Kind::Data).map(|e| e.value).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    /// A record that starts inside a break shows a part of it: its length is not known, so only the
    /// mark after it can be a form fault.
    #[test]
    fn a_break_cut_by_the_record_start_is_not_short() {
        let breaks = |bits: &[bool]| -> Vec<Fault> {
            run(bits, 64).iter().filter(|e| e.kind == Kind::Break).map(|e| e.fault).collect()
        };
        for visible in 20..=24 {
            let mut bits = frame(visible, 2, &[0x00, 0x01]);
            bits.extend(frame(22, 2, &[0x00, 0x02]));
            assert_eq!(breaks(&bits), [Fault::None, Fault::None], "{visible} bits visible");
        }
        // the mark after the cut break is too short
        assert_eq!(breaks(&frame(20, 1, &[0x00, 0x01])), [Fault::Form]);
        // the whole break is in the record and is too short
        let bits = [idle(1), frame(21, 2, &[0x00, 0x01])].concat();
        assert_eq!(breaks(&bits), [Fault::Form]);
    }

    /// The two edges of a pulse fall anywhere between two samples, so a break of 88 us or a mark of
    /// 8 us may show one sample less than its length: that is no form fault.
    #[test]
    fn a_break_or_mark_of_the_shortest_length_is_good_one_sample_short() {
        const SPB_1M: usize = 4; // 1 MSa/s: 88 samples of break, 8 of mark
        let break_fault = |low: usize, mark: usize| {
            let mut levels = vec![true; 20];
            levels.extend(vec![false; low]);
            levels.extend(vec![true; mark]);
            levels.extend(frame(0, 0, &[0x00, 0x01]).iter().flat_map(|&bit| [bit; SPB_1M]));
            let p: Vec<u16> =
                levels.iter().map(|&l| i16::from(if l { HI } else { LO }) as u16).collect();
            let mut r = Range::new();
            r.add_pops(&p);
            let mut d = Dmx::new(1_000_000, r.threshold().unwrap()).unwrap();
            let mut l = EntryList::new();
            d.feed_pops(&mut l, &p);
            l.entries()[0].fault
        };
        for (low, mark, fault) in [
            (88, 8, Fault::None),
            (87, 8, Fault::None),
            (88, 7, Fault::None),
            (87, 7, Fault::None),
            (86, 8, Fault::Form),
            (88, 6, Fault::Form),
        ] {
            assert_eq!(break_fault(low, mark), fault, "break {low} us, mark {mark} us");
        }
    }

    #[test]
    fn no_break_no_entries_and_stop_bit_fault() {
        // bytes with no break before are ignored
        let mut bits = idle(8);
        for b in [0x11u8, 0x22] {
            bits.extend(frame(0, 0, &[b]));
        }
        assert!(run(&bits, 100).is_empty());
        // a slot with the first stop bit low (and nonzero data) is Framing
        let mut bits = idle(8);
        bits.extend(frame(24, 4, &[0x00]));
        bits.extend([
            false, true, false, false, false, false, false, false, false, false, true, true,
        ]);
        bits.extend(idle(8));
        let e = run(&bits, 100);
        assert_eq!(e.last().map(|e| (e.value, e.fault)), Some((1, Fault::Framing)));
    }

    #[test]
    fn chunking_does_not_matter() {
        let mut bits = idle(5);
        for n in 0..3 {
            bits.extend(frame(23, 3, &[0x00, n, 0xA5, 0x5A]));
        }
        let whole = run(&bits, 100_000);
        assert_eq!(whole.len(), 3 * 5);
        for c in [1, 7, 333] {
            assert_eq!(run(&bits, c), whole, "chunk {c}");
        }
    }

    #[test]
    fn slots_capped_at_512() {
        let mut bits = idle(5);
        let data: Vec<u8> = (0..520).map(|i| i as u8 | 1).collect();
        bits.extend(frame(24, 4, &data));
        let p = pops(&bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Dmx::new(RATE, r.threshold().unwrap()).unwrap();
        let mut n = 0usize;
        // a list too small for 513 entries: count through repeated clears
        let mut l = EntryList::new();
        for c in p.chunks(4096) {
            d.feed_pops(&mut l, c);
            n += l.entries().len();
            l.clear();
        }
        assert_eq!(n, 1 + 1 + 512); // break + code + 512 slots, the rest ignored
    }

    #[test]
    fn too_slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert!(Dmx::new(500_000, th).is_err());
        assert!(Dmx::new(750_000, th).is_ok());
    }
}
