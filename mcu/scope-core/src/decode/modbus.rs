//! Modbus RTU decode of a held record, a view on the UART: pure, `no_std`, no heap, fixed RAM. One
//! lane (the `Input` channel, the TTL line of the RS-485 transceiver: idle high); the API the job
//! calls (decode::job module doc "Decoder API"): `new` once the input lane's threshold is known,
//! then `feed_pops`.
//!
//! The bytes are the UART's (`decode::byte::ByteSampler`, shared) at the Baud and Parity items, 8
//! data bits, 1 stop bit. A frame is the bytes between two silences of at least
//! max(`SILENCE_BITS_X2` / 2 bit times (38.5 = 3.5 characters of 11 bits), `SILENCE_MIN_US`) on the
//! line (the line standard fixes this time t3.5 at 1.75 ms above 19200 Bd). Silence is an idle
//! (high) line: a line held low starts it anew. station address, function code, data, CRC-16 (poly
//! 0xA001, init 0xFFFF, low byte first). The frame has no length field the decoder could use: the
//! last two bytes are held back; when the silence ends the frame they are its CRC, the one `Check`
//! entry, and a byte that follows them makes the older one data. A running CRC over the whole frame
//! is 0 when the received CRC is right. The first frame of a record is only taken after a silence
//! of that length inside the record (a record that starts inside a frame lists nothing of it); a
//! record that ends inside a frame lists the held bytes as data (`finish`).
//!
//! Entries (start / end = first / last sample): `Device` (the station address), `Command` (the
//! function code; 0x80 or more = an exception response: shown as is), `Data` (each byte between
//! function and CRC), `Check` (value = the received CRC as the 16-bit word low byte first; fault
//! `Crc` = it differs from the computed one). A byte with the stop bit low or a wrong parity gets
//! `Framing` / `Parity`. A frame shorter than 4 bytes has no CRC: all data.
use crate::decode::byte::{ByteSampler, RawFrame};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::decode::uart::{Bits, Config, Parity};
use crate::meas_stream::{code, v2};

/// Silence that separates two frames, in bit times x 2 (3.5 characters of 11 bits = 38.5 bits).
pub const SILENCE_BITS_X2: u64 = 77;

/// Floor of the frame-end silence, us: the standard's fixed t3.5 above 19200 Bd (up to there 38.5
/// bit times are longer).
pub const SILENCE_MIN_US: u64 = 1750;

/// CRC-16/MODBUS of `bytes` on top of `crc` (init 0xFFFF).
pub const fn crc16(mut crc: u16, bytes: &[u8]) -> u16 {
    let mut i = 0;
    while i < bytes.len() {
        crc ^= bytes[i] as u16;
        let mut k = 0;
        while k < 8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
            k += 1;
        }
        i += 1;
    }
    crc
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// No silence seen yet: bytes are ignored.
    Wait,
    /// Silent: the next byte starts a frame.
    Ready,
    /// In a frame.
    Frame,
}

/// The last two bytes of a frame, held back until it is known whether they are the CRC: [older,
/// last] (of a frame with one byte only the last). A byte's last sample follows from its first
/// (`ByteSampler::frame_end`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    start: [u32; 2],
    byte: [u8; 2],
    fault: [Fault; 2],
}

impl Held {
    const NONE: Held = Held { start: [0; 2], byte: [0; 2], fault: [Fault::None; 2] };

    fn push(&mut self, f: &RawFrame, fault: Fault) {
        self.start = [self.start[1], f.start];
        self.byte = [self.byte[1], f.byte];
        self.fault = [self.fault[1], fault];
    }
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job, <= 64 B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modbus {
    s: ByteSampler,
    /// Samples of silence that end a frame (max of 38.5 bit times and `SILENCE_MIN_US`), computed
    /// once in `new`.
    silence_samples: u32,
    /// Last sample of the last byte, or of the low line that follows its low stop bit (or sample
    /// 0): the silence counts from here.
    quiet_from: u32,
    /// CRC of every byte of the frame so far (address through the last byte): 0 once the received
    /// CRC is in.
    crc: u16,
    /// Bytes of the frame so far (saturating).
    n: u8,
    st: St,
    /// The bytes of the frame not listed yet.
    held: Held,
}

impl Modbus {
    /// The decoder for a record at `sample_rate` samples/s: `baud` and `parity` of the Decode menu;
    /// Err = not decodable.
    pub fn new(
        baud: u32,
        parity: Parity,
        sample_rate: u32,
        th: Threshold,
    ) -> Result<Modbus, CfgError> {
        let cfg = Config { baud, bits: Bits::Eight, parity, sample_rate };
        let s = ByteSampler::new(cfg, th)?;
        // samples x 256 >= period_q8 x 77 / 2 (whole division as before), rounded up to whole
        // samples
        let bits = (s.bits_q8(SILENCE_BITS_X2) / 2).div_ceil(256);
        let floor = (u64::from(sample_rate) * SILENCE_MIN_US).div_ceil(1_000_000);
        Ok(Modbus {
            s,
            silence_samples: bits.max(floor).min(u64::from(u32::MAX)) as u32,
            ..Modbus::empty()
        })
    }

    /// A decoder with no config (a static's initial value: decode::job::DecodeJob::new; `new`
    /// replaces it).
    const fn empty() -> Modbus {
        Modbus {
            s: ByteSampler::empty(),
            silence_samples: 0,
            quiet_from: 0,
            crc: 0xFFFF,
            n: 0,
            st: St::Wait,
            held: Held::NONE,
        }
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
            let idx = self.s.samples();
            let frame = self.s.step(v2(code(p)), !list.is_full());
            if let Some(f) = frame {
                self.quiet_from = f.end;
                self.byte(list, f);
            } else if !self.s.in_frame() && self.s.level() == Some(false) {
                self.quiet_from = self.quiet_from.max(idx);
            } else if !self.s.in_frame()
                && self.st != St::Ready
                && idx.saturating_sub(self.quiet_from) >= self.silence_samples
            {
                self.silence(list);
            }
        }
    }

    /// The line has been silent for 3.5 characters: a frame ends, the next byte starts one.
    fn silence(&mut self, list: &mut EntryList) {
        if self.st == St::Frame && self.n >= 4 {
            self.list_check(list);
        } else {
            self.finish(list);
        }
        self.st = St::Ready;
    }

    /// The record is over: the held bytes are listed as they came (a frame cut by the record's end,
    /// or one under 4 bytes, has no CRC entry). Bytes after it wait for a silence.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn finish(&mut self, list: &mut EntryList) {
        if self.st == St::Frame {
            if self.n >= 2 {
                self.list_held(list, 0);
            }
            self.list_held(list, 1);
        }
        self.st = St::Wait;
    }

    fn byte(&mut self, list: &mut EntryList, f: RawFrame) {
        match self.st {
            St::Wait => return,
            St::Ready => (self.crc, self.n, self.st) = (0xFFFF, 0, St::Frame),
            St::Frame => {}
        }
        if self.n >= 2 {
            self.list_held(list, 0);
        }
        let fault = Fault::of(f.stop, f.parity_ok, Fault::Parity);
        self.held.push(&f, fault);
        self.crc = crc16(self.crc, &[f.byte]);
        // saturating keeps `n - 2` past the function code, where every byte is data
        self.n = self.n.saturating_add(1);
    }

    /// List held byte `k` (`Held`: 0 = the older one, 1 = the last) as it came.
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    fn list_held(&self, list: &mut EntryList, k: usize) {
        let kind = match self.n.saturating_add(k as u8) - 2 {
            0 => Kind::Device,
            1 => Kind::Command,
            _ => Kind::Data,
        };
        let (start, held) = (self.held.start[k], &self.held);
        let value = u32::from(held.byte[k]);
        list.push(Entry::new(kind, start, self.s.frame_end(start), value, held.fault[k]));
    }

    /// The frame is over: the held bytes are its CRC, one `Check` entry from the low byte's start
    /// to the end of the line's activity.
    fn list_check(&self, list: &mut EntryList) {
        let [low, high] = self.held.fault;
        let fault = if low != Fault::None {
            low
        } else if high != Fault::None {
            high
        } else if self.crc != 0 {
            Fault::Crc
        } else {
            Fault::None
        };
        let value = u32::from(u16::from_le_bytes(self.held.byte));
        list.push(Entry::new(Kind::Check, self.held.start[0], self.quiet_from, value, fault));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;

    const HI: i8 = 50;
    const LO: i8 = -40;
    const BAUD: u32 = 9600;
    const SPB: usize = 8; // samples per bit
    const RATE: u32 = BAUD * SPB as u32;

    /// 8E1 byte (start, 8 data LSB first, even parity, stop) as bits.
    fn byte_bits(out: &mut Vec<bool>, b: u8) {
        out.push(false);
        out.extend((0..8).map(|k| b >> k & 1 != 0));
        out.push(b.count_ones() % 2 == 1);
        out.push(true);
    }

    /// Frame bytes + the right CRC low byte first, `silence` idle bits after.
    fn frame(out: &mut Vec<bool>, body: &[u8], silence: usize) {
        for &b in body {
            byte_bits(out, b);
        }
        let c = crc16(0xFFFF, body);
        byte_bits(out, c as u8);
        byte_bits(out, (c >> 8) as u8);
        out.extend(vec![true; silence]);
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
        run_at(BAUD, bits, chunk)
    }

    /// `run` at `baud`, SPB samples per bit.
    fn run_at(baud: u32, bits: &[bool], chunk: usize) -> Vec<Entry> {
        let p = pops(bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d =
            Modbus::new(baud, Parity::Even, baud * SPB as u32, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for c in p.chunks(chunk) {
            d.feed_pops(&mut l, c);
        }
        assert_eq!(d.samples(), p.len() as u32);
        d.finish(&mut l);
        l.entries().to_vec()
    }

    fn vals(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    #[test]
    fn crc_check_values() {
        assert_eq!(crc16(0xFFFF, b"123456789"), 0x4B37);
        // the textbook request: read 10 holding registers of station 1 from address 0
        let c = crc16(0xFFFF, &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A]);
        assert_eq!((c as u8, (c >> 8) as u8), (0xC5, 0xCD));
    }

    /// A window's left edge (the list's pre-roll floor) between the two CRC bytes drops the
    /// Check entry whole (never one CRC byte as Data); an edge before the CRC keeps both bytes in
    /// it.
    #[test]
    fn crc_pair_on_the_left_edge() {
        let mut bits = vec![true; 50];
        let body = [0x01, 0x03, 0x00, 0x00, 0x00, 0x0A];
        frame(&mut bits, &body, 60);
        let p = pops(&bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let crc_lo = (50 + 11 * body.len()) * SPB; // the CRC low byte's start bit
        for (floor, want) in [
            (crc_lo + SPB, vec![]),
            (crc_lo + 11 * SPB - 1, vec![]),
            (crc_lo - SPB, vec![(Kind::Check, 0xCDC5, Fault::None)]),
        ] {
            let mut d = Modbus::new(BAUD, Parity::Even, RATE, r.threshold().unwrap()).unwrap();
            let mut l = EntryList::new();
            l.set_floor(floor as u32);
            d.feed_pops(&mut l, &p);
            assert_eq!(vals(l.entries()), want, "floor {floor}");
        }
    }

    #[test]
    fn request_and_response_frames() {
        let mut bits = vec![true; 50];
        frame(&mut bits, &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A], 60);
        frame(&mut bits, &[0x01, 0x03, 0x02, 0x12, 0x34], 60);
        let e = run(&bits, 100_000);
        assert_eq!(
            vals(&e),
            vec![
                (Kind::Device, 1, Fault::None),
                (Kind::Command, 3, Fault::None),
                (Kind::Data, 0, Fault::None),
                (Kind::Data, 0, Fault::None),
                (Kind::Data, 0, Fault::None),
                (Kind::Data, 0x0A, Fault::None),
                (Kind::Check, 0xCDC5, Fault::None),
                (Kind::Device, 1, Fault::None),
                (Kind::Command, 3, Fault::None),
                (Kind::Data, 2, Fault::None),
                (Kind::Data, 0x12, Fault::None),
                (Kind::Data, 0x34, Fault::None),
                (Kind::Check, u32::from(crc16(0xFFFF, &[1, 3, 2, 0x12, 0x34])), Fault::None),
            ]
        );
        // the check entry spans both CRC bytes (2 x 11 bits)
        let chk = e.iter().find(|e| e.kind == Kind::Check).unwrap();
        assert!((chk.end() - chk.start + 1).abs_diff(22 * SPB as u32) <= 1);
    }

    #[test]
    fn bad_crc_exception_and_parity_are_flagged() {
        let mut bits = vec![true; 50];
        // a wrong CRC: send the body with its CRC xor 1
        for &b in &[0x11u8, 0x06, 0x00, 0x01, 0x00, 0x03] {
            byte_bits(&mut bits, b);
        }
        let c = crc16(0xFFFF, &[0x11, 0x06, 0x00, 0x01, 0x00, 0x03]) ^ 1;
        byte_bits(&mut bits, c as u8);
        byte_bits(&mut bits, (c >> 8) as u8);
        bits.extend(vec![true; 60]);
        // an exception response 0x83 / 0x02 with a good CRC
        frame(&mut bits, &[0x11, 0x83, 0x02], 60);
        let e = run(&bits, 333);
        let chk: Vec<Fault> = e.iter().filter(|e| e.kind == Kind::Check).map(|e| e.fault).collect();
        assert_eq!(chk, vec![Fault::Crc, Fault::None]);
        assert!(e.iter().any(|e| e.kind == Kind::Command && e.value == 0x83));
    }

    #[test]
    fn short_gap_stays_in_the_frame_and_long_silence_splits() {
        let mut bits = vec![true; 50];
        // one frame whose bytes have a 20-bit gap inside (< 38.5): stays one frame
        let body = [0x02u8, 0x04, 0x00, 0x08];
        for &b in &body {
            byte_bits(&mut bits, b);
            bits.extend(vec![true; 20]);
        }
        let c = crc16(0xFFFF, &body);
        byte_bits(&mut bits, c as u8);
        bits.extend(vec![true; 20]);
        byte_bits(&mut bits, (c >> 8) as u8);
        bits.extend(vec![true; 45]); // > 38.5: frame ends
        frame(&mut bits, &[0x03, 0x01], 45);
        let e = run(&bits, 64);
        assert_eq!(
            e.iter().filter(|e| e.kind == Kind::Device).map(|e| e.value).collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert!(e.iter().filter(|e| e.kind == Kind::Check).all(|e| e.fault == Fault::None));
    }

    /// Two frames `gap_bits` idle bits apart (the second one is followed by a long silence): the
    /// Device entries.
    fn devices(baud: u32, gap_bits: usize) -> Vec<u32> {
        let mut bits = vec![true; 400];
        frame(&mut bits, &[0x02, 0x04, 0x00, 0x08], gap_bits);
        frame(&mut bits, &[0x03, 0x01], 400);
        let e = run_at(baud, &bits, 64);
        e.iter().filter(|e| e.kind == Kind::Device).map(|e| e.value).collect()
    }

    #[test]
    fn frame_end_silence_is_38_5_bits_but_at_least_1750_us() {
        // 115200 Bd: 1 bit = 8.68 us, 38.5 bits = 334 us; 1 ms = 115 bits, 1.75 ms = 201.6 bits
        assert_eq!(
            devices(115_200, 115),
            vec![2],
            "1 ms: one frame (the second frame's bytes belong to it)"
        );
        assert_eq!(devices(115_200, 202), vec![2, 3], "1.75 ms: two frames");
        // 9600 Bd: 38.5 bits = 4.01 ms, over the floor
        assert_eq!(devices(9600, 36), vec![2]);
        assert_eq!(devices(9600, 40), vec![2, 3]);
    }

    #[test]
    fn low_line_is_no_silence() {
        // low from the record's start (a released or broken line), then bytes with no idle line
        // before them: the bytes may be the middle of a frame, so nothing is listed until the first
        // real silence
        let mut bits = vec![false; 200];
        bits.push(true);
        frame(&mut bits, &[0x02, 0x04, 0x00, 0x08], 60);
        assert_eq!(vals(&run(&bits, 64)), vec![]);
        frame(&mut bits, &[0x03, 0x01], 60);
        assert_eq!(
            run(&bits, 64)
                .iter()
                .filter(|e| e.kind == Kind::Device)
                .map(|e| e.value)
                .collect::<Vec<_>>(),
            vec![3]
        );
        // low after a frame whose silence was not complete: the frame does not end while the line
        // is low, and its Check ends with the low line (its last byte is a break)
        let mut bits = vec![true; 50];
        frame(&mut bits, &[0x02, 0x04, 0x00, 0x08], 0);
        bits.extend(vec![false; 200]);
        let end = bits.len() * SPB;
        assert!(run(&bits, 64).iter().all(|e| e.kind != Kind::Check));
        bits.extend(vec![true; 60]);
        let e = run(&bits, 64);
        let check = e.last().unwrap();
        assert_eq!((check.kind, check.fault), (Kind::Check, Fault::Framing));
        assert!(check.end().abs_diff(end as u32) <= 1, "{} {end}", check.end());
    }

    #[test]
    fn silence_samples_computed_once() {
        let th = Threshold { lo2: -20, hi2: 20 };
        let m = |baud: u32, rate: u32| {
            Modbus::new(baud, Parity::Even, rate, th).unwrap().silence_samples
        };
        assert_eq!(m(115_200, 921_600), 1613, "1.75 ms at 921.6 kSa/s = 1612.8, rounded up");
        assert_eq!(m(9600, 76_800), 308, "38.5 bits x 8 samples");
    }

    #[test]
    fn first_bytes_without_a_silence_and_short_frames() {
        // bytes right from the record's start (no silence seen yet): skipped up to the first
        // silence
        let mut bits = vec![];
        frame(&mut bits, &[0x05, 0x03, 0x00], 50);
        frame(&mut bits, &[0x06, 0x03, 0x00], 50);
        // a 3-byte frame: no CRC, stays as listed data
        for &b in &[0x07u8, 0x01, 0x02] {
            byte_bits(&mut bits, b);
        }
        bits.extend(vec![true; 50]);
        let e = run(&bits, 1000);
        let dev: Vec<u32> = e.iter().filter(|e| e.kind == Kind::Device).map(|e| e.value).collect();
        assert_eq!(dev, vec![6, 7]);
        assert_eq!(vals(&e[e.len() - 1..]), vec![(Kind::Data, 2, Fault::None)]);
    }

    #[test]
    fn chunking_does_not_matter() {
        let mut bits = vec![true; 50];
        for n in 0..3u8 {
            frame(&mut bits, &[0x0A, 0x10, n, 0xFF], 50);
        }
        let whole = run(&bits, 1 << 20);
        assert_eq!(whole.len(), 3 * 5);
        for c in [1, 11, 997] {
            assert_eq!(run(&bits, c), whole, "chunk {c}");
        }
    }

    /// A frame whose CRC is the list's last entry (64) ends with its Check, as a shorter one does.
    #[test]
    fn a_frame_that_fills_the_list_ends_with_its_check() {
        for len in [61, 62, 63] {
            let body: Vec<u8> = (0..len).collect();
            let mut bits = vec![true; 50];
            frame(&mut bits, &body, 60);
            let e = run(&bits, 64);
            assert_eq!(e.len(), body.len() + 1);
            let crc = u32::from(crc16(0xFFFF, &body));
            assert_eq!(vals(&e[e.len() - 1..]), vec![(Kind::Check, crc, Fault::None)], "{len}");
        }
    }

    /// One frame stream decoded as event list page `page`: the stored rows are the stored
    /// rows of the whole-record decode (`want`), the count is its length, whatever page the CRC
    /// bytes land on.
    fn paged(bits: &[bool], page: u8) -> (Vec<Entry>, u16) {
        let p = pops(bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Modbus::new(BAUD, Parity::Even, RATE, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        l.clear_paged(Some(page));
        d.feed_pops(&mut l, &p);
        d.finish(&mut l);
        (l.entries().to_vec(), l.seen())
    }

    /// 260 body bytes, no silence before the record ends: `n` saturates at 255 and `finish` lists
    /// the held pair (a u8 sum of 255 + 1 overflowed: panic with overflow checks).
    #[test]
    fn body_longer_than_255_without_silence_lists_its_held_pair() {
        let body: Vec<u8> = (0..260).map(|i| i as u8).collect();
        let mut bits = vec![true; 50];
        frame(&mut bits, &body, 0);
        let (e, seen) = paged(&bits, 0);
        assert!(seen > 64 && e.len() <= 64);
    }

    #[test]
    fn crc_bytes_past_a_full_event_list_page() {
        let body = |len: usize, k: u8| {
            (0..len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(k)).collect::<Vec<u8>>()
        };
        // frame body lengths (first 0 = none; a frame lists body + 1 Check rows): the second puts
        // its CRC pair at rows 62/63 (both on the page), 63/64 (one past), 64/65 (both past) of
        // page 0 or of page 1
        for (first, second) in [
            (0, 62),
            (0, 63),
            (0, 64),
            (0, 65),
            (63, 62),
            (63, 63),
            (63, 64),
            (63, 65),
            (30, 40),
            (30, 33),
            (30, 34),
        ] {
            let mut bits = vec![true; 50];
            let mut want = vec![];
            for (n, len) in [first, second].into_iter().enumerate().filter(|&(_, l)| l > 0) {
                let b = body(len, n as u8);
                frame(&mut bits, &b, 60);
                let crc = u32::from(crc16(0xFFFF, &b));
                want.extend(b.iter().enumerate().map(|(i, &x)| {
                    (
                        if i == 0 {
                            Kind::Device
                        } else if i == 1 {
                            Kind::Command
                        } else {
                            Kind::Data
                        },
                        u32::from(x),
                        Fault::None,
                    )
                }));
                want.push((Kind::Check, crc, Fault::None));
            }
            for page in 0..(want.len() as u8).div_ceil(64) {
                let (got, seen) = paged(&bits, page);
                let rows = &want[page as usize * 64..want.len().min(page as usize * 64 + 64)];
                assert_eq!(
                    (vals(&got), seen),
                    (rows.to_vec(), want.len() as u16),
                    "frames {first}+{second} page {page}"
                );
            }
        }
    }
}
