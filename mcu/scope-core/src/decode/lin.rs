//! LIN decode of a held record: pure, `no_std`, no heap, fixed RAM. The API the job calls
//! (decode::job module doc "Decoder API"): `new` once the input lane's threshold is known, then
//! `feed_pops` with the window's samples of the `Input` channel in order, entries into the job's
//! list.
//!
//! Bytes: 8N1 at the Baud item (decode::menu), read by the UART's byte sampler
//! (`decode::byte::ByteSampler`, shared, not copied). The break is told by the line's own level
//! run: a low run of at least `BREAK_BITS` (11) bit times, closed by the rising edge; the sampler
//! meanwhile reads its first 9.5 bit times as a byte 0x00 with the stop bit low, which is dropped
//! (a 0x00 byte with a framing error is never listed: it cannot be told from a break before the
//! line rises).
//!
//! Frame = break, sync 0x55, protected identifier, up to 8 data bytes, checksum. The record has no
//! header giving the data length, so the checksum is the LAST byte of the frame: the end of a frame
//! is the 9th byte after the PID, the next break or an idle line (`IDLE_BITS` bit times after the
//! end of the last byte). The last byte is held back until the end is known; a record that ends
//! before that lists the frame without its checksum. A response may start any time after the PID:
//! with no byte held back an idle line ends nothing. Bytes after the end are ignored up to the next
//! break.
//!
//! Entries (start / end = first / last sample): `Break`, `Sync` (value = the byte; fault `Sync` =
//! not 0x55, or no byte before the next break / idle: value 0, one sample), `Id` (value = the 6-bit
//! identifier; fault `PidParity`), `Data` (up to 8), `Check` (value = the received byte; fault
//! `Checksum` unless it equals the classic OR the enhanced checksum). A byte whose stop bit is low
//! gets `Framing` (the byte as sampled is kept). Bytes before the first break are ignored.
//!
//! RAM: `size_of::<Lin>()` in the job's `DECODER_MAX` (const assert in decode::job and test
//! `ram_size`).
use crate::decode::byte::{ByteSampler, RawFrame};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::decode::uart::{Bits, Config, Parity};
use crate::decode::{self, menu::DecodeOptions};
use crate::meas_stream::{code, v2};

/// Shortest low run that is a break, in bit times (LIN 2.x: 13 nominal, a slave accepts 11).
pub const BREAK_BITS: u64 = 11;
/// A frame ends when no byte starts this many bit times after the end of the last one. LIN 2.x lets
/// a response take 1.4 times its nominal length: 36 bit times of space in the longest one (8 data
/// bytes and the checksum, 90 bit times).
pub const IDLE_BITS: u64 = 36;
/// Most data bytes of a frame.
pub const MAX_DATA: u8 = 8;
const SYNC_BYTE: u8 = 0x55;

/// The protected identifier of the 6-bit `id`: parity bits P0 (bit 6) = ID0^ID1^ID2^ID4, P1 (bit 7)
/// = !(ID1^ID3^ID4^ID5).
pub const fn protected_id(id: u8) -> u8 {
    let id = id & 0x3F;
    let p0 = (id ^ id >> 1 ^ id >> 2 ^ id >> 4) & 1;
    let p1 = (id >> 1 ^ id >> 3 ^ id >> 4 ^ id >> 5) & 1 ^ 1;
    id | p0 << 6 | p1 << 7
}

/// 8-bit sum with end-around carry of `sum` and `byte`.
const fn add_carry(sum: u8, byte: u8) -> u8 {
    let s = sum as u16 + byte as u16;
    ((s & 0xFF) + (s >> 8)) as u8
}

/// The checksum (inverted carry sum) of `data` on top of `init`: classic init 0, enhanced init =
/// the protected identifier.
pub const fn checksum(init: u8, data: &[u8]) -> u8 {
    let mut sum = init;
    let mut k = 0;
    while k < data.len() {
        sum = add_carry(sum, data[k]);
        k += 1;
    }
    !sum
}

/// Where the frame decode is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// No break seen (or the frame ended): bytes are ignored.
    NoBreak,
    /// Break seen, the sync byte is next.
    Sync,
    /// The protected identifier is next.
    Pid,
    /// Data bytes (the last one held back as the checksum candidate).
    Data,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lin {
    s: ByteSampler,
    /// Sample of the last level change (falling: the break / byte start; rising: the high run's
    /// start).
    since: u32,
    /// The held-back last byte (a `Data` entry, listed as data or as the checksum).
    pend: Entry,
    /// Running carry sums of the data bytes: classic (init 0) and enhanced (init PID).
    sum_classic: u8,
    sum_enhanced: u8,
    /// Data bytes listed so far.
    n: u8,
    st: St,
    have_pend: bool,
}

impl Lin {
    /// The decoder for options `o` at `sample_rate` samples/s, threshold `th` of the input lane;
    /// Err = not decodable (the job ends with no list).
    pub fn new(o: DecodeOptions, sample_rate: u32, th: Threshold) -> Result<Lin, CfgError> {
        let cfg = Config {
            baud: decode::menu::baud(o),
            bits: Bits::Eight,
            parity: Parity::None,
            sample_rate,
        };
        Ok(Lin {
            s: ByteSampler::new(cfg, th)?,
            since: 0,
            pend: Entry::new(Kind::Data, 0, 0, 0, Fault::None),
            sum_classic: 0,
            sum_enhanced: 0,
            n: 0,
            st: St::NoBreak,
            have_pend: false,
        })
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.s.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            self.step(list, v2(code(p)));
        }
    }

    fn step(&mut self, list: &mut EntryList, v: i16) {
        let idx = self.s.samples();
        let (edge, frame) = self.s.step_breaks(&mut self.since, v, !list.is_full());
        if let Some(e) = edge.filter(|e| e.rising && self.s.lasts(e.at - e.from + 1, BREAK_BITS)) {
            self.end_frame(list, e.from);
            list.push(Entry::new(Kind::Break, e.from, e.at - 1, 0, Fault::None));
            self.st = St::Sync;
        }
        if let Some(f) = frame {
            self.byte(list, f);
        }
        // idle ends a frame only with something to list: the held byte (the checksum) or the
        // missing sync
        if self.s.level() == Some(true)
            && (self.have_pend || self.st == St::Sync)
            && !self.s.in_frame()
        {
            let from = if self.have_pend { self.pend.end() } else { self.since };
            if self.s.lasts(idx.saturating_sub(from), IDLE_BITS) {
                self.end_frame(list, self.since);
            }
        }
    }

    /// A byte the sampler finished.
    fn byte(&mut self, list: &mut EntryList, f: RawFrame) {
        let framing = if f.stop { Fault::None } else { Fault::Framing };
        match self.st {
            St::NoBreak => {}
            St::Sync => {
                let fault = Fault::of(f.stop, f.byte == SYNC_BYTE, Fault::Sync);
                list.push(Entry::new(Kind::Sync, f.start, f.end, u32::from(f.byte), fault));
                self.st = St::Pid;
            }
            St::Pid => {
                let fault = Fault::of(f.stop, protected_id(f.byte) == f.byte, Fault::PidParity);
                list.push(Entry::new(Kind::Id, f.start, f.end, u32::from(f.byte & 0x3F), fault));
                self.sum_classic = 0;
                self.sum_enhanced = f.byte;
                self.n = 0;
                self.have_pend = false;
                self.st = St::Data;
            }
            St::Data => {
                if self.have_pend {
                    let b = self.pend.byte();
                    list.push(self.pend);
                    self.sum_classic = add_carry(self.sum_classic, b);
                    self.sum_enhanced = add_carry(self.sum_enhanced, b);
                    self.n += 1;
                }
                self.pend = Entry::new(Kind::Data, f.start, f.end, u32::from(f.byte), framing);
                self.have_pend = true;
                if self.n == MAX_DATA {
                    // the longest frame is complete: this byte is its checksum
                    self.end_frame(list, self.since);
                }
            }
        }
    }

    /// The frame is over (next break, idle line, the 9th byte): list the held byte as the checksum,
    /// or the missing sync at sample `at`.
    fn end_frame(&mut self, list: &mut EntryList, at: u32) {
        match self.st {
            St::Sync => {
                list.push(Entry::new(Kind::Sync, at, at, 0, Fault::Sync));
            }
            St::Data if self.have_pend => {
                let got = self.pend.byte();
                let ok = got == !self.sum_classic || got == !self.sum_enhanced;
                let fault = Fault::of(self.pend.fault == Fault::None, ok, Fault::Checksum);
                list.push(Entry::new(
                    Kind::Check,
                    self.pend.start,
                    self.pend.end(),
                    u32::from(got),
                    fault,
                ));
            }
            _ => {}
        }
        self.have_pend = false;
        self.st = St::NoBreak;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::list::MAX_ENTRIES;
    use crate::decode::menu::{DEFAULT, DecodeItem};
    use crate::decode::patterns::{LIN_DATA, LIN_ID, MEANINGS, PATTERNS};

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 96_000; // 10 samples per bit at 9600 baud
    const SPB: usize = 10;
    /// Idle bits after a test frame: enough to end it.
    const IDLE: usize = IDLE_BITS as usize + 4;
    const TH: Threshold = Threshold { lo2: 0, hi2: 20 };

    fn lin() -> Lin {
        Lin::new(DEFAULT, RATE, TH).unwrap()
    }

    /// Pops of a bit sequence, SPB samples per bit, +- 3 codes of deterministic noise.
    fn pops(bits: &[bool]) -> Vec<u16> {
        (0..bits.len() * SPB)
            .map(|i| {
                let noise = ((i * 7919) % 7) as i8 - 3;
                i16::from(if bits[i / SPB] { HI } else { LO } + noise) as u16
            })
            .collect()
    }

    /// 8N1 byte frame (start, 8 data LSB first, stop).
    fn byte_bits(out: &mut Vec<bool>, b: u8) {
        out.push(false);
        for k in 0..8 {
            out.push(b >> k & 1 != 0);
        }
        out.push(true);
    }

    /// idle, break of `brk` low bits + 1 delimiter, sync, then `bytes`, then idle.
    fn frame(brk: usize, bytes: &[u8]) -> Vec<bool> {
        let mut v = vec![true; 6];
        v.extend(std::iter::repeat_n(false, brk));
        v.push(true);
        for &b in bytes {
            byte_bits(&mut v, b);
        }
        v.extend(std::iter::repeat_n(true, IDLE));
        v
    }

    fn run(bits: &[bool]) -> (Vec<Entry>, bool) {
        let mut d = lin();
        let mut list = EntryList::new();
        d.feed_pops(&mut list, &pops(bits));
        (list.entries().to_vec(), list.is_full())
    }

    fn kinds(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    #[test]
    fn pid_and_checksum_vectors() {
        // LIN 2.x specification: frame IDs 0x3C / 0x3D carry the protected IDs 0x3C / 0x7D
        assert_eq!(protected_id(0x3C), 0x3C);
        assert_eq!(protected_id(0x3D), 0x7D);
        assert_eq!(protected_id(LIN_ID), 0x6A);
        // classic checksum example of the LIN specification
        assert_eq!(checksum(0, &[0x4A, 0x55, 0x93, 0xE5]), 0xE6);
        assert_eq!(checksum(0x6A, &LIN_DATA), 0xE1);
    }

    #[test]
    fn pattern_good_and_bad() {
        for (p, good) in [(1usize, true), (2, false)] {
            let pat = &PATTERNS[p];
            let bits: Vec<bool> =
                (0..pat.nbits as usize).map(|i| pat.level(i)).chain([true; IDLE]).collect();
            let (e, ov) = run(&bits);
            assert!(!ov);
            let want = [
                (Kind::Break, 0, Fault::None),
                (Kind::Sync, 0x55, Fault::None),
                (Kind::Id, u32::from(LIN_ID), Fault::None),
                (Kind::Data, 0x11, Fault::None),
                (Kind::Data, 0x22, Fault::None),
                (Kind::Data, 0x80, Fault::None),
                (
                    Kind::Check,
                    u32::from(MEANINGS[p].checksum),
                    if good { Fault::None } else { Fault::Checksum },
                ),
            ];
            assert_eq!(kinds(&e), want, "pattern {p}");
            assert_eq!(MEANINGS[p].checksum_ok, good);
            // break: bits 6..19 low, the sync byte starts at bit 20
            assert_eq!((e[0].start, e[0].end()), (6 * SPB as u32, 19 * SPB as u32 - 1));
            assert_eq!(e[1].start, 20 * SPB as u32);
            assert!(e.iter().all(|x| x.start <= x.end()));
            assert!(e.windows(2).all(|w| w[0].end() < w[1].start));
        }
    }

    #[test]
    fn two_frames_in_a_row_and_chunking() {
        let pat = &PATTERNS[1];
        let one: Vec<bool> = (0..pat.nbits as usize).map(|i| pat.level(i)).collect();
        let two = [one.clone(), one, vec![true; IDLE]].concat();
        let all = pops(&two);
        let mut a = lin();
        let mut la = EntryList::new();
        a.feed_pops(&mut la, &all);
        assert_eq!(la.entries().len(), 14);
        for chunk in [1usize, 7, 333] {
            let mut b = lin();
            let mut lb = EntryList::new();
            for c in all.chunks(chunk) {
                b.feed_pops(&mut lb, c);
            }
            assert_eq!(lb.entries(), la.entries(), "chunk {chunk}");
        }
    }

    #[test]
    fn classic_checksum_accepted_too() {
        let pid = protected_id(0x10);
        let data = [0x4A, 0x55, 0x93, 0xE5];
        for (cs, fault) in [
            (checksum(0, &data), Fault::None),
            (checksum(pid, &data), Fault::None),
            (checksum(0, &data) ^ 0x10, Fault::Checksum),
        ] {
            let mut bytes = vec![0x55, pid];
            bytes.extend(data);
            bytes.push(cs);
            let (e, _) = run(&frame(13, &bytes));
            assert_eq!(e.len(), 8);
            assert_eq!((e[7].kind, e[7].fault, e[7].byte()), (Kind::Check, fault, cs));
        }
    }

    /// Idle, break, sync, PID, `space` idle bits, then `response` with `gap` idle bits between its
    /// bytes, then idle.
    fn spaced(pid: u8, space: usize, response: &[u8], gap: usize) -> Vec<bool> {
        let mut v = frame(13, &[0x55, pid]);
        v.truncate(v.len() - IDLE);
        v.extend(vec![true; space]);
        for &b in response {
            byte_bits(&mut v, b);
            v.extend(vec![true; gap]);
        }
        v.extend(vec![true; 60]);
        v
    }

    #[test]
    fn late_response_is_listed() {
        // PID 0xF0 ends with 4 high data bits and the stop bit
        assert_eq!(protected_id(0x30), 0xF0);
        let data = [0x12u8, 0x34];
        let cs = checksum(0xF0, &data);
        for space in [0, 10, 36, 100] {
            let (e, _) = run(&spaced(0xF0, space, &[data[0], data[1], cs], 0));
            let want = [
                (Kind::Break, 0, Fault::None),
                (Kind::Sync, 0x55, Fault::None),
                (Kind::Id, 0x30, Fault::None),
                (Kind::Data, 0x12, Fault::None),
                (Kind::Data, 0x34, Fault::None),
                (Kind::Check, u32::from(cs), Fault::None),
            ];
            assert_eq!(kinds(&e), want, "response {space} bit times after the PID");
        }
    }

    #[test]
    fn gap_between_bytes_does_not_end_the_frame() {
        let pid = protected_id(0x10);
        let data = [0x01u8, 0xFF, 0x02];
        let cs = checksum(pid, &data);
        for gap in [6, 35] {
            let (e, _) = run(&spaced(pid, 0, &[data[0], data[1], data[2], cs], gap));
            let want = [
                (Kind::Data, 0x01, Fault::None),
                (Kind::Data, 0xFF, Fault::None),
                (Kind::Data, 0x02, Fault::None),
                (Kind::Check, u32::from(cs), Fault::None),
            ];
            assert_eq!(kinds(&e)[3..], want, "gap {gap}");
        }
    }

    #[test]
    fn pid_parity_fault() {
        let pid = protected_id(0x10) ^ 0x80;
        let (e, _) = run(&frame(13, &[0x55, pid, 0x01, !add_carry(pid, 1)]));
        assert_eq!(e[2].kind, Kind::Id);
        assert_eq!((e[2].value, e[2].fault), (0x10, Fault::PidParity));
    }

    #[test]
    fn sync_faults() {
        // wrong sync byte
        let pid = protected_id(0x21);
        let (e, _) = run(&frame(13, &[0x54, pid]));
        assert_eq!(
            kinds(&e),
            [
                (Kind::Break, 0, Fault::None),
                (Kind::Sync, 0x54, Fault::Sync),
                (Kind::Id, 0x21, Fault::None)
            ]
        );
        // break and nothing after it
        let (e, _) = run(&frame(13, &[]));
        assert_eq!(kinds(&e), [(Kind::Break, 0, Fault::None), (Kind::Sync, 0, Fault::Sync)]);
        // two breaks, the first without sync
        let mut bits = frame(13, &[]);
        bits.truncate(bits.len() - (IDLE - 2));
        bits.extend(frame(13, &[0x55, pid, 0x07, checksum(pid, &[7])]));
        let (e, _) = run(&bits);
        assert_eq!(e[1].fault, Fault::Sync);
        assert_eq!(e.last().unwrap().fault, Fault::None);
        assert_eq!(e.iter().filter(|x| x.kind == Kind::Break).count(), 2);
    }

    #[test]
    fn short_low_is_no_break() {
        // 10 bit times low is a 0x00 byte with a framing error, not a break; 11 is a break
        let (e, _) = run(&frame(10, &[0x55, protected_id(1)]));
        assert!(e.is_empty());
        let (e, _) = run(&frame(11, &[0x55, protected_id(1)]));
        assert_eq!(e[0].kind, Kind::Break);
    }

    /// The shortest break, one sample less than 11 bit times (an edge lies between samples): as
    /// decode::dmx it is a break, the frame is not ignored.
    #[test]
    fn shortest_break_may_lack_one_sample() {
        let mut p = pops(&frame(10, &[0x55, protected_id(1)]));
        let lo = p[6 * SPB];
        p.splice(6 * SPB..6 * SPB, std::iter::repeat_n(lo, SPB - 1)); // 109 low samples
        let mut d = lin();
        let mut list = EntryList::new();
        d.feed_pops(&mut list, &p);
        assert_eq!(list.entries()[0].kind, Kind::Break);
        // 108 samples is still a 0x00 byte with a framing error
        let mut p = pops(&frame(10, &[0x55, protected_id(1)]));
        p.splice(6 * SPB..6 * SPB, std::iter::repeat_n(lo, SPB - 2));
        let (mut d, mut list) = (lin(), EntryList::new());
        d.feed_pops(&mut list, &p);
        assert!(list.entries().iter().all(|e| e.kind != Kind::Break));
    }

    #[test]
    fn eight_data_bytes_and_a_tenth() {
        let pid = protected_id(0x2F);
        let data = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut bytes = vec![0x55, pid];
        bytes.extend(data);
        bytes.push(checksum(pid, &data));
        let (e, _) = run(&frame(13, &bytes));
        assert_eq!(e.len(), 12);
        assert_eq!((e[11].kind, e[11].fault), (Kind::Check, Fault::None));
        bytes.push(0x33);
        let (e, _) = run(&frame(13, &bytes));
        assert_eq!(e.len(), 12);
        assert_eq!((e[11].kind, e[11].fault), (Kind::Check, Fault::None));
    }

    #[test]
    fn framing_error_and_full_list() {
        // checksum byte with a low stop bit
        let pid = protected_id(5);
        let mut v = frame(13, &[0x55, pid, 0x20]);
        let n = v.len();
        // the data byte's stop bit is the 10th bit of the last frame: n - IDLE - 1
        v[n - IDLE - 1] = false;
        let (e, _) = run(&v);
        assert_eq!(e[3].kind, Kind::Check);
        assert_eq!(e[3].fault, Fault::Framing);
        // 20 frames of 2 entries each overflow the 64-entry list
        let mut bits = Vec::new();
        for _ in 0..30 {
            bits.extend(frame(13, &[0x55, pid, 0x20, checksum(pid, &[0x20])]));
        }
        let (e, ov) = run(&bits);
        assert_eq!(e.len(), MAX_ENTRIES);
        assert!(ov);
    }

    #[test]
    fn baud_item_and_ram() {
        // another baud: the same frame at 19200 baud read as 9600 is not a LIN frame
        let o = DecodeItem::Baud.put(DEFAULT, 4);
        let mut d = Lin::new(o, RATE, TH).unwrap();
        let mut l = EntryList::new();
        let pat = &PATTERNS[1];
        let bits: Vec<bool> = (0..pat.nbits as usize).map(|i| pat.level(i)).collect();
        d.feed_pops(&mut l, &pops(&bits));
        assert_ne!(l.entries().len(), 7);
        assert!(Lin::new(DEFAULT, 9600, TH).is_err());
        println!("Lin {} B", core::mem::size_of::<Lin>());
        assert!(core::mem::size_of::<Lin>() <= 56);
    }
}
