//! Modbus RTU decode of a held record, a view on the UART: pure, `no_std`, no heap, fixed RAM. One lane (the `Input`
//! channel, the TTL line of the RS-485 transceiver: idle high); the API the job calls (decode_job module doc "Decoder
//! API"): `new` once the input lane's threshold is known, then `feed_pops`.
//!
//! The bytes are the UART's (`decode_uart::ByteSampler`, shared) at the Baud and Parity items, 8 data bits, 1 stop bit.
//! A frame is the bytes between two silences of at least `SILENCE_BITS_X2` / 2 (38.5 = 3.5 characters of 11 bits) on the line:
//! station address, function code, data, CRC-16 (poly 0xA001, init 0xFFFF, low byte first). The frame has no length
//! field the decoder could use: every byte is listed as data, and when the silence ends the frame its last two bytes are
//! folded into the one `Check` entry (the list's `pop`): the CRC shows when its silence has been seen. A running CRC over
//! the whole frame is 0 when the received CRC is right. The first frame of a record is only taken after a silence of that
//! length inside the record (a record that starts inside a frame lists nothing of it); a record that ends inside a frame
//! lists its bytes as data, without the CRC fold.
//!
//! Entries (start / end = first / last sample): `Device` (the station address), `Command` (the function code; 0x80 or
//! more = an exception response: shown as is), `Data` (each byte between function and CRC), `Check` (value = the received
//! CRC as the 16-bit word low byte first; fault `Crc` = it differs from the computed one). A byte with the stop bit low
//! or a wrong parity gets `Framing` / `Parity`. A frame shorter than 4 bytes has no CRC and stays as listed; a full list (64 entries)
//! stops the fold (the CRC byte entries stay `Data`).
use crate::decode_list::{Entry, EntryList, Fault, Kind};
use crate::decode_uart::{Bits, ByteSampler, CfgError, Config, Parity, RawFrame, Threshold};
use crate::meas_stream::Sample;

/// Silence that separates two frames, in bit times x 2 (3.5 characters of 11 bits = 38.5 bits).
pub const SILENCE_BITS_X2: u64 = 77;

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

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode_job, <= 64 B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modbus {
    s: ByteSampler,
    /// Last sample of the last byte (or sample 0): the silence counts from here while the line is idle.
    quiet_from: u32,
    /// CRC of every byte of the frame so far (address through the last byte): 0 once the received CRC is in.
    crc: u16,
    /// Bytes of the frame so far (saturating).
    n: u8,
    st: St,
}

impl Modbus {
    /// The decoder for a record at `sample_rate` samples/s: `baud` and `parity` of the Decode menu; Err = not decodable.
    pub fn new(baud: u32, parity: Parity, sample_rate: u32, th: Threshold) -> Result<Modbus, CfgError> {
        let cfg = Config { baud, bits: Bits::Eight, parity, sample_rate };
        Ok(Modbus { s: ByteSampler::new(cfg, th)?, ..Modbus::empty() })
    }

    /// A decoder with no config (a static's initial value: decode_job::DecodeJob::new; `new` replaces it).
    pub const fn empty() -> Modbus {
        Modbus { s: ByteSampler::empty(), quiet_from: 0, crc: 0xFFFF, n: 0, st: St::Wait }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.s.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per call.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // FB2-MARK2: slow zone = cold, size
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            let idx = self.s.samples();
            let frame = self.s.step(p.v2(), !list.is_full());
            if let Some(f) = frame {
                self.quiet_from = f.end;
                self.byte(list, f);
            } else if !self.s.in_frame()
                && self.st != St::Ready
                && (idx.saturating_sub(self.quiet_from) as u64) << 8 >= self.s.period_q8() as u64 * SILENCE_BITS_X2 / 2
            {
                self.silence(list);
            }
        }
    }

    /// The line has been silent for 3.5 characters: a frame ends, the next byte starts one.
    fn silence(&mut self, list: &mut EntryList) {
        if self.st == St::Frame {
            self.end_frame(list);
        }
        self.st = St::Ready;
    }

    fn byte(&mut self, list: &mut EntryList, f: RawFrame) {
        let fault = Fault::of(f.stop, f.parity_ok, Fault::Parity);
        let kind = match (self.st, self.n) {
            (St::Wait, _) => return,
            (St::Ready, _) => {
                self.crc = 0xFFFF;
                self.n = 0;
                self.st = St::Frame;
                Kind::Device
            }
            (St::Frame, 1) => Kind::Command,
            (St::Frame, _) => Kind::Data,
        };
        list.push(Entry::new(kind, f.start, f.end, f.byte as u32, fault));
        self.crc = crc16(self.crc, &[f.byte]);
        self.n = self.n.saturating_add(1);
    }

    /// The frame is over: its last two bytes (listed as data) are the CRC, folded into one `Check` entry. With the list
    /// full some bytes may not be listed: no fold then. A frame under 4 bytes has no CRC and stays as it is.
    fn end_frame(&mut self, list: &mut EntryList) {
        if self.n < 4 || list.is_full() {
            return;
        }
        // A CRC pair across a pre-roll floor (decode_list `EntryList::set_floor`: the window's left edge) lost its low
        // byte at `push`: the high one goes too (the Check entry starts before the window, as a whole frame would)
        if let (Some(b), Some(a)) = (list.pop(), list.pop()) {
            let fault = if a.fault != Fault::None {
                a.fault
            } else if b.fault != Fault::None {
                b.fault
            } else if self.crc != 0 {
                Fault::Crc
            } else {
                Fault::None
            };
            list.push(Entry::new(Kind::Check, a.start, b.end(), a.byte() as u32 | (b.byte() as u32) << 8, fault));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_uart::Range;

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
                (if bits[i / SPB] { HI } else { LO } + noise) as i8 as i16 as u16
            })
            .collect()
    }

    fn run(bits: &[bool], chunk: usize) -> Vec<Entry> {
        let p = pops(bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = Modbus::new(BAUD, Parity::Even, RATE, r.threshold().unwrap()).unwrap();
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
    fn crc_check_values() {
        assert_eq!(crc16(0xFFFF, b"123456789"), 0x4B37);
        // the textbook request: read 10 holding registers of station 1 from address 0
        let c = crc16(0xFFFF, &[0x01, 0x03, 0x00, 0x00, 0x00, 0x0A]);
        assert_eq!((c as u8, (c >> 8) as u8), (0xC5, 0xCD));
    }

    /// DECODE-LIVE-PREROLL: a window's left edge (the list's pre-roll floor) between the two CRC bytes drops the
    /// Check entry whole (never one CRC byte as Data); an edge before the CRC keeps both bytes in it.
    #[test]
    fn crc_pair_on_the_left_edge() {
        let mut bits = vec![true; 50];
        let body = [0x01, 0x03, 0x00, 0x00, 0x00, 0x0A];
        frame(&mut bits, &body, 60);
        let p = pops(&bits);
        let mut r = Range::new();
        r.add_pops(&p);
        let crc_lo = (50 + 11 * body.len()) * SPB; // the CRC low byte's start bit
        for (floor, want) in [(crc_lo + SPB, vec![]), (crc_lo + 11 * SPB - 1, vec![]), (crc_lo - SPB, vec![(Kind::Check, 0xCDC5, Fault::None)])] {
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
                (Kind::Check, crc16(0xFFFF, &[1, 3, 2, 0x12, 0x34]) as u32, Fault::None),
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
        assert_eq!(e.iter().filter(|e| e.kind == Kind::Device).map(|e| e.value).collect::<Vec<_>>(), vec![2, 3]);
        assert!(e.iter().filter(|e| e.kind == Kind::Check).all(|e| e.fault == Fault::None));
    }

    #[test]
    fn first_bytes_without_a_silence_and_short_frames() {
        // bytes right from the record's start (no silence seen yet): skipped up to the first silence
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
}
