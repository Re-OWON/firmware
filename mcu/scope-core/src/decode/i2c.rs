//! I2C decode of a held record (new decode code off the hot path). Pure, `no_std`, no heap.
//! The API the job calls is fixed in decode::job (module doc "Decoder API"): `new` once the two
//! lanes' thresholds are known, then `feed_pairs` with the window's (lane A, lane B) sample pairs
//! in order, entries into the job's list.
//!
//! Lanes: lane A (CH1) = SCL and lane B (CH2) = SDA, swapped when the options' lane swap bit is set
//! (`decode::menu::lanes_swapped`, read in `new`).
//!
//! Bus model (judged per sample pair on the two Schmitt levels, thresholds from the record's range
//! with hysteresis):
//!  - START = SDA falling while SCL is high (SCL high in the previous and the current sample), STOP
//!    = SDA rising while SCL is high; both are entries `Kind::Start` / `Kind::Stop` at that sample
//!    (a repeated START is a START while in a transfer);
//!  - a bit = SDA at the sample of SCL's rising edge; 8 bits MSB first, then the 9th = ACK (SDA low
//!    = ACK);
//!  - the first byte after a START is `Kind::Address` with value = the byte as sent (7-bit address
//!    << 1 | R/W: bit 0 = 1 reads), every later byte `Kind::Data`; a 10-bit address is shown as two
//!    bytes (the 11110xx R/W byte as the address, the second address byte as data);
//!  - a byte entry spans the sample of its first bit's SCL rising edge to the ACK bit's SCL rising
//!    edge;
//!  - NAK (9th bit high) flags the byte `Fault::Nak` (also a master's NAK that ends a read);
//!  - a START / STOP inside a byte (after its first rising edge, before the ACK bit's) lists the
//!    bits so far as an entry flagged `Fault::Misplaced` (value = those bits, last bit received =
//!    LSB), then the START / STOP entry. A STOP and a repeated START both raise SCL first, so the
//!    last rising edge before a condition is the condition's own clock, not a data bit: it is
//!    dropped from the value, and a condition after that one edge only is no fault;
//!  - clock edges before the first START of the window are ignored (a window starting inside a
//!    transfer), and a STOP outside a transfer is not listed.
//!
//! Once the list is full decoding goes on without storing (the entries past the list are dropped;
//! `EntryList::is_full`).
//!
//! RAM: `size_of::<I2c>()` (const assert below, test `ram_size`) fits `decode::job::DECODER_MAX`.
use crate::decode::level::{CfgError, LanePair, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::decode::menu::DecodeOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I2c {
    /// SCL is lane A (CH1) and SDA lane B, or swapped; the (SCL, SDA) levels after the last sample.
    lanes: LanePair,
    /// Index of the next sample pair.
    idx: u32,
    /// Sample of the current byte's first bit.
    byte_start: u32,
    /// Between a START and a STOP.
    in_xfer: bool,
    /// The next byte is the first after a START (the address).
    first: bool,
    /// Bits of the current byte taken so far (0..=8; 8 = the ACK bit is next; `ACK_HIGH` = the
    /// ACK bit's SCL is high and the byte waits for SCL to fall, `ack_at` / `ack_sda`).
    nbit: u8,
    /// Sample of the ACK bit's SCL rising edge while `nbit` = `ACK_HIGH`.
    ack_at: u32,
    /// SDA at that edge (high = NAK).
    ack_sda: bool,
    /// The bits so far, the last one in bit 0: the byte once nbit = 8.
    shift: u8,
}

/// `I2c::nbit` while the ACK bit's clock is high: a STOP or START now is not the ACK of this byte
/// but a condition after its 8th bit (a master cut after 8 clocks).
const ACK_HIGH: u8 = 9;

// RAM bound, checked for the build target too (fw build): decode::job::DECODER_MAX.
const _: () = assert!(core::mem::size_of::<I2c>() <= crate::decode::job::DECODER_MAX);

impl I2c {
    /// The decoder at `sample_rate` samples/s (any non-zero rate: I2C has no bit rate to configure,
    /// the clock is the record's SCL), thresholds `th` = [lane A = SCL, lane B = SDA]; Err = sample
    /// rate 0.
    pub fn new(o: DecodeOptions, sample_rate: u32, th: [Threshold; 2]) -> Result<I2c, CfgError> {
        if sample_rate == 0 {
            return Err(CfgError::Zero);
        }
        Ok(I2c {
            lanes: LanePair::new(th, crate::decode::menu::lanes_swapped(o)),
            idx: 0,
            byte_start: 0,
            in_xfer: false,
            first: false,
            nbit: 0,
            ack_at: 0,
            ack_sda: false,
            shift: 0,
        })
    }

    /// Sample pairs fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.idx
    }

    /// The next sample pairs `[a, b]` (FIFO pops, meas_stream::code) of the window, in order, any
    /// number per call.
    pub fn feed_pairs(&mut self, list: &mut EntryList, pairs: &[[u16; 2]]) {
        for p in pairs {
            let (old, (scl, sda)) = self.lanes.step(*p);
            if !scl && self.nbit == ACK_HIGH {
                self.list_acked_byte(list);
            }
            if let Some((was_scl, was_sda)) = old {
                if scl && was_scl && sda != was_sda {
                    self.condition(list, !sda);
                } else if scl && !was_scl {
                    self.clock_rise(sda);
                }
            }
            self.idx += 1;
        }
    }

    /// The read is over: a byte whose ACK clock is still high lists as it is (no condition came).
    pub fn finish(&mut self, list: &mut EntryList) {
        if self.nbit == ACK_HIGH {
            self.list_acked_byte(list);
        }
    }

    /// The ACK bit's clock ended without a condition: list the byte with its ACK (SDA low) or NAK.
    fn list_acked_byte(&mut self, list: &mut EntryList) {
        let kind = if self.first { Kind::Address } else { Kind::Data };
        let fault = if self.ack_sda { Fault::Nak } else { Fault::None };
        list.push(Entry::new(kind, self.byte_start, self.ack_at, u32::from(self.shift), fault));
        self.first = false;
        self.nbit = 0;
        self.shift = 0;
    }

    /// SDA changed while SCL stayed high: `start` = falling (START), else STOP.
    fn condition(&mut self, list: &mut EntryList, start: bool) {
        let i = self.idx;
        if self.in_xfer && self.nbit > 1 {
            let kind = if self.first { Kind::Address } else { Kind::Data };
            // after 8 clocks the 9th rise was the condition's own clock (`ACK_HIGH`): all 8 bits
            // are data; before, the last rising edge is the condition's clock and no data bit
            let value = if self.nbit == ACK_HIGH { self.shift } else { self.shift >> 1 };
            list.push(Entry::new(kind, self.byte_start, i, u32::from(value), Fault::Misplaced));
        }
        self.nbit = 0;
        self.shift = 0;
        if start {
            self.in_xfer = true;
            self.first = true;
            list.push(Entry::new(Kind::Start, i, i, 0, Fault::None));
        } else if self.in_xfer {
            self.in_xfer = false;
            list.push(Entry::new(Kind::Stop, i, i, 0, Fault::None));
        }
    }

    /// SCL rose at this sample with SDA = `sda`: the next bit of the byte.
    fn clock_rise(&mut self, sda: bool) {
        if !self.in_xfer {
            return;
        }
        if self.nbit == 0 {
            self.byte_start = self.idx;
        }
        if self.nbit < 8 {
            self.shift = (self.shift << 1) | u8::from(sda);
            self.nbit += 1;
        } else {
            // the byte is listed once SCL falls, or the condition shows this rise was no ACK
            (self.nbit, self.ack_at, self.ack_sda) = (ACK_HIGH, self.idx, sda);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HI: i8 = 50;
    const LO: i8 = -40;

    fn th() -> [Threshold; 2] {
        let t = Threshold { lo2: -10, hi2: 20 };
        [t, t]
    }

    /// A bus waveform: `n` = samples per SCL half-period.
    struct Bus {
        n: usize,
        pairs: Vec<[u16; 2]>,
        scl: bool,
        sda: bool,
    }

    impl Bus {
        /// Idle bus: both high.
        fn new(n: usize) -> Bus {
            let mut b = Bus { n, pairs: Vec::new(), scl: true, sda: true };
            b.hold(n);
            b
        }
        fn hold(&mut self, k: usize) {
            let pop = |l: bool| u16::from((if l { HI } else { LO }) as u8);
            for _ in 0..k {
                self.pairs.push([pop(self.scl), pop(self.sda)]);
            }
        }
        /// START: SDA falls while SCL high, then SCL falls.
        fn start(&mut self) {
            self.sda = true;
            self.scl = true;
            self.hold(self.n);
            self.sda = false;
            self.hold(self.n);
            self.scl = false;
            self.hold(self.n);
        }
        fn stop(&mut self) {
            self.sda = false;
            self.scl = false;
            self.hold(self.n);
            self.scl = true;
            self.hold(self.n);
            self.sda = true;
            self.hold(2 * self.n);
        }
        /// One clock: SDA set while SCL low, SCL high for a half-period, low again.
        fn bit(&mut self, v: bool) {
            self.sda = v;
            self.hold(self.n);
            self.scl = true;
            self.hold(self.n);
            self.scl = false;
        }
        fn byte(&mut self, b: u8, nak: bool) {
            for k in (0..8).rev() {
                self.bit(b >> k & 1 == 1);
            }
            self.bit(nak);
        }
        /// START inside a byte: `k` bits of `b`, then SDA falls while SCL high.
        fn cut_start(&mut self, b: u8, k: usize) {
            for i in 0..k {
                self.bit(b >> (7 - i) & 1 == 1);
            }
            self.sda = true;
            self.hold(self.n);
            self.scl = true;
            self.hold(self.n);
            self.sda = false;
            self.hold(self.n);
            self.scl = false;
            self.hold(self.n);
        }
    }

    fn decode_chunked(pairs: &[[u16; 2]], chunk: usize) -> (Vec<Entry>, bool) {
        let mut d = I2c::new(crate::decode::menu::DEFAULT, 1_000_000, th()).unwrap();
        let mut l = EntryList::new();
        for c in pairs.chunks(chunk) {
            d.feed_pairs(&mut l, c);
        }
        d.finish(&mut l);
        (l.entries().to_vec(), l.is_full())
    }

    fn decode(b: &Bus) -> Vec<Entry> {
        decode_chunked(&b.pairs, b.pairs.len()).0
    }

    fn summary(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    #[test]
    fn write_transfer() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1, false);
        b.byte(0xA5, false);
        b.byte(0x3C, false);
        b.stop();
        let e = decode(&b);
        assert_eq!(
            summary(&e),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0xA0, Fault::None),
                (Kind::Data, 0xA5, Fault::None),
                (Kind::Data, 0x3C, Fault::None),
                (Kind::Stop, 0, Fault::None),
            ]
        );
        // a byte spans its first rising edge to the ACK bit's: 8 clocks of 6 samples
        assert!(e[1].start < e[1].end() && e[1].end() < e[2].start && e[3].end() < e[4].start);
        assert_eq!(e[1].end() - e[1].start, 8 * 6);
    }

    #[test]
    fn read_transfer() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1 | 1, false);
        b.byte(0x11, false);
        b.byte(0x22, true); // the master's NAK ends a read
        b.stop();
        assert_eq!(
            summary(&decode(&b)),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0xA1, Fault::None),
                (Kind::Data, 0x11, Fault::None),
                (Kind::Data, 0x22, Fault::Nak),
                (Kind::Stop, 0, Fault::None),
            ]
        );
    }

    #[test]
    fn repeated_start() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x48 << 1, false);
        b.byte(0x00, false);
        // repeated START: SDA high while SCL low, SCL high, SDA falls
        b.sda = true;
        b.hold(3);
        b.scl = true;
        b.hold(3);
        b.sda = false;
        b.hold(3);
        b.scl = false;
        b.hold(3);
        b.byte(0x48 << 1 | 1, false);
        b.byte(0x7F, true);
        b.stop();
        assert_eq!(
            summary(&decode(&b)),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0x90, Fault::None),
                (Kind::Data, 0x00, Fault::None),
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0x91, Fault::None),
                (Kind::Data, 0x7F, Fault::Nak),
                (Kind::Stop, 0, Fault::None),
            ]
        );
    }

    #[test]
    fn nak_on_address() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x2A << 1, true);
        b.stop();
        let s = summary(&decode(&b));
        assert_eq!(s[1], (Kind::Address, 0x54, Fault::Nak));
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn start_inside_byte_is_misplaced() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1, false);
        b.cut_start(0b1011_0000, 3);
        b.byte(0x12, false);
        b.stop();
        assert_eq!(
            summary(&decode(&b)),
            vec![
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0xA0, Fault::None),
                (Kind::Data, 0b101, Fault::Misplaced),
                (Kind::Start, 0, Fault::None),
                (Kind::Address, 0x12, Fault::None),
                (Kind::Stop, 0, Fault::None),
            ]
        );
    }

    #[test]
    fn stop_inside_byte_is_misplaced() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1, false);
        for v in [true, false] {
            b.bit(v);
        }
        b.stop();
        let s = summary(&decode(&b));
        assert_eq!(s[2], (Kind::Data, 0b10, Fault::Misplaced));
        assert_eq!(s[3].0, Kind::Stop);
        assert_eq!(s.len(), 4);
    }

    /// 8 data clocks and no 9th: the SCL rise of the STOP / repeated START is the condition's own
    /// clock, not the ACK bit.
    fn byte_cut_after_eight_clocks() -> Bus {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1, false);
        for k in (0..8).rev() {
            b.bit(0xA5u8 >> k & 1 == 1);
        }
        b
    }

    #[test]
    fn stop_after_eight_clocks_is_misplaced() {
        let mut b = byte_cut_after_eight_clocks();
        b.stop();
        let s = summary(&decode(&b));
        assert_eq!(s[2], (Kind::Data, 0xA5, Fault::Misplaced));
        assert_eq!(s[3].0, Kind::Stop);
        assert_eq!(s.len(), 4);
    }

    #[test]
    fn repeated_start_after_eight_clocks_is_misplaced() {
        let mut b = byte_cut_after_eight_clocks();
        b.cut_start(0, 0);
        b.byte(0x12, false);
        b.stop();
        let s = summary(&decode(&b));
        assert_eq!(s[2], (Kind::Data, 0xA5, Fault::Misplaced));
        assert_eq!(s[3].0, Kind::Start);
        assert_eq!(s[4], (Kind::Address, 0x12, Fault::None));
        assert_eq!(s.len(), 6);
    }

    /// The record ends while the ACK bit's clock is high: the byte is listed at the read's end.
    #[test]
    fn record_end_inside_the_ack_clock_lists_the_byte() {
        let mut b = Bus::new(3);
        b.start();
        for k in (0..8).rev() {
            b.bit(0xA0u8 >> k & 1 == 1);
        }
        b.sda = false;
        b.hold(3);
        b.scl = true;
        b.hold(3);
        let (e, _) = decode_chunked(&b.pairs, 7);
        assert_eq!(summary(&e)[1], (Kind::Address, 0xA0, Fault::None));
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn ten_bit_address_is_two_bytes() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0b1111_0010, false); // 11110 A9 A8 W
        b.byte(0x34, false); // A7..A0
        b.byte(0x99, false);
        b.stop();
        let s = summary(&decode(&b));
        assert_eq!(s[1], (Kind::Address, 0xF2, Fault::None));
        assert_eq!(s[2], (Kind::Data, 0x34, Fault::None));
        assert_eq!(s[3], (Kind::Data, 0x99, Fault::None));
    }

    #[test]
    fn samples_per_half_period() {
        for n in [3usize, 4, 5, 17] {
            let mut b = Bus::new(n);
            b.start();
            b.byte(0xA6, false);
            b.byte(0x55, false);
            b.stop();
            let s = summary(&decode(&b));
            assert_eq!(s.len(), 4, "n = {n}");
            assert_eq!((s[1].1, s[2].1), (0xA6, 0x55), "n = {n}");
        }
    }

    #[test]
    fn chunk_sizes_equal() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0xA0, false);
        b.byte(0x5A, true);
        b.stop();
        let (all, _) = decode_chunked(&b.pairs, b.pairs.len());
        for c in [1usize, 2, 7, 64, 1000] {
            assert_eq!(decode_chunked(&b.pairs, c).0, all, "chunk {c}");
        }
    }

    #[test]
    fn window_inside_a_transfer_waits_for_start() {
        let mut b = Bus::new(3);
        b.scl = false;
        b.hold(3);
        b.byte(0x12, false); // no START in the window: ignored
        b.stop(); // stray STOP: not listed
        b.start();
        b.byte(0x34, false);
        let s = summary(&decode(&b));
        assert_eq!(s, vec![(Kind::Start, 0, Fault::None), (Kind::Address, 0x34, Fault::None)]);
    }

    #[test]
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn noise_inside_band_makes_no_edge() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x60, false);
        b.stop();
        // +- 3 codes of noise on every sample (the band is -5..10 codes)
        for (i, p) in b.pairs.iter_mut().enumerate() {
            for l in 0..2 {
                let n = (((i + l) * 7919) % 7) as i8 - 3;
                p[l] = u16::from((p[l] as u8 as i8 + n) as u8);
            }
        }
        assert_eq!(decode(&b).len(), 3);
    }

    /// Noise that sits inside the band (-5..10 codes) does not move a level either way: the high
    /// level dips to +2 and the low level rises to +8, a decoder with one plain threshold at the
    /// middle of the band (+2.5 .. +5) would list edges there.
    #[test]
    fn noise_on_a_level_inside_the_band_makes_no_edge() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x60, false);
        b.stop();
        let mut k = 0usize;
        for p in b.pairs.iter_mut() {
            for l in 0..2 {
                k += 1;
                if k % 3 != 0 {
                    continue;
                }
                let v = p[l] as u8 as i8;
                p[l] = u16::from(if v == HI { 2i8 } else { 8i8 } as u8);
            }
        }
        assert_eq!(decode(&b).len(), 3);
    }

    /// A record that ends after SCL fell (the last ACK clock low) lists what one that ends on the
    /// clock high lists (`window_inside_a_transfer_waits_for_start`).
    #[test]
    fn record_ending_after_scl_fell_lists_the_same() {
        let mut b = Bus::new(3);
        b.scl = false;
        b.hold(3);
        b.byte(0x12, false);
        b.stop();
        b.start();
        b.byte(0x34, false);
        b.scl = false;
        b.hold(3);
        let s = summary(&decode(&b));
        assert_eq!(s, vec![(Kind::Start, 0, Fault::None), (Kind::Address, 0x34, Fault::None)]);
    }

    #[test]
    fn list_full_overflow() {
        let mut b = Bus::new(3);
        b.start();
        for k in 0..70u8 {
            b.byte(k, false);
        }
        b.stop();
        let (e, over) = decode_chunked(&b.pairs, 100);
        assert_eq!(e.len(), crate::decode::list::MAX_ENTRIES);
        assert!(over);
    }

    #[test]
    fn config_errors() {
        assert_eq!(I2c::new(DecodeOptions::unpack(0), 0, th()), Err(CfgError::Zero));
    }

    #[test]
    fn ram_size() {
        println!("size_of I2c = {}", core::mem::size_of::<I2c>());
        assert!(core::mem::size_of::<I2c>() <= crate::decode::job::DECODER_MAX);
    }

    #[test]
    fn swapped_lanes_decode_the_same_bus() {
        let mut b = Bus::new(3);
        b.start();
        b.byte(0x50 << 1, false);
        b.byte(0xA5, false);
        b.stop();
        let want = decode(&b);
        assert_eq!(want.len(), 4);
        // CH1 = SDA, CH2 = SCL: every pair swapped, lane swap bit set
        let swapped: Vec<[u16; 2]> = b.pairs.iter().map(|p| [p[1], p[0]]).collect();
        let o = crate::decode::menu::with_lanes_swapped(crate::decode::menu::DEFAULT, true);
        let mut d = I2c::new(o, 1_000_000, th()).unwrap();
        let mut l = EntryList::new();
        d.feed_pairs(&mut l, &swapped);
        assert_eq!(l.entries(), &want[..]);
        // without the swap bit the swapped record is not that transfer
        let mut d = I2c::new(crate::decode::menu::DEFAULT, 1_000_000, th()).unwrap();
        let mut l = EntryList::new();
        d.feed_pairs(&mut l, &swapped);
        assert_ne!(l.entries(), &want[..]);
    }
}
