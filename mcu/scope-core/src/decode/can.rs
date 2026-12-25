//! CAN decode of a held record, single-ended CAN_H: high = dominant (logical 0), low = recessive
//! (logical 1, idle). One lane (the `Input` channel); the job calls `new` once (thresholds known),
//! then `feed_pops` (decode::job module doc "Decoder API"). The bit rate is the 3-bit Baud field
//! read as `decode::menu::CAN_RATES` (10k .. 1M).
//!
//! Frame start: a recessive-to-dominant edge after 9.5 recessive bit times (the run is counted from
//! the last dominant-to-recessive edge inside the window, or from the window's first sample: a
//! record starting inside a frame gives no SOF until a real idle). Timing: the SOF edge sets the
//! bit clock (sample point = half a bit later); EVERY later recessive-to-dominant edge re-sets it
//! (the edge starts the bit whose sample point is pending), so a bit rate off by a few % keeps in
//! step (host tests +-1 %). Bits are read at the first sample at or after their centre. A level
//! counts from its second sample on, so a glitch of one sample is no edge and no bit.
//!
//! Frame: SOF, ID 11, RTR / SRR, IDE, (extended: ID 18, RTR), FDF (r0 / r1 of classic frames),
//! (extended: r0), DLC 4, data 8 x min(DLC, 8) (none when RTR), CRC 15, CRC delimiter, ACK slot,
//! ACK delimiter. Stuffing (a bit of the opposite level after 5 equal) runs from SOF to the end of
//! the CRC sequence (including a stuff bit after the last CRC bit); six equal bits are a stuff
//! error. The CRC-15 (polynomial 0x4599) over SOF .. data is a running register: no frame buffer.
//! The frame ends after the ACK delimiter; the 10 recessive bits of the next SOF count from the ACK
//! slot's trailing edge, so the ACK delimiter + EOF (7) + intermission (3) satisfy them.
//!
//! Entries (decode::list): `Id` (value = the 11 / 29-bit identifier, spans the ID bits), `Control`
//! (spans the DLC bits; value = DLC | RTR << 4 | IDE << 5), `Data` per byte, `Check` (the received
//! CRC, `Fault::Crc` when it differs from the computed one), `Ack` (value 1 = dominant slot; 0 +
//! `Fault::NoAck`). A failed frame is ONE `Error` entry on the offending bit (`Fault::Stuff`,
//! `Fault::Form` = CRC / ACK delimiter dominant, `Fault::Fd` = FDF recessive: an FD frame is not
//! decoded) and the decoder waits for the next idle. A frame cut by the record end lists only its
//! completed fields. Once the list is full, `feed_pops` ignores the rest.
//!
//! RAM: `size_of::<Can>()` = 48 B (test `ram_size`); no heap, no `core::fmt`.
use crate::decode::level::{CfgError, Threshold, bit_period_q8};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::decode::{self, menu::DecodeOptions};
use crate::meas_stream::{code, v2};

/// CRC-15 generator polynomial (x^15 + x^14 + x^10 + x^8 + x^7 + x^4 + x^3 + 1; the pattern
/// generator shares it).
pub const POLY: u16 = 0x4599;
/// Recessive half bit times before a SOF edge: 9.5 bits. A frame may start after 10 (ACK delimiter,
/// EOF, two intermission bits), an overload flag after 9; the half bit takes the sampling error.
const IDLE_HALF_BITS: u64 = 19;
/// `fstart` while the next field's first bit is not read yet.
const NONE: u32 = u32::MAX;
const RTR: u8 = 1;
const IDE: u8 = 2;

/// Where in the frame the next sampled bit belongs. Order matters: the CRC register runs up to
/// `Data`, stuffing up to `Crc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum Phase {
    /// Waiting for a SOF edge (also after a fault: the next idle).
    Idle,
    Sof,
    /// 11-bit identifier.
    Id,
    /// RTR (standard) / SRR (extended).
    Rtr,
    Ide,
    /// 18 extended identifier bits.
    Id18,
    /// RTR of an extended frame.
    RtrExt,
    /// FDF (classic r0 of a standard / r1 of an extended frame): recessive = FD.
    Fdf,
    /// r0 of an extended frame.
    R0,
    Dlc,
    Data,
    Crc,
    CrcDelim,
    Ack,
    AckDelim,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Can {
    th: Threshold,
    /// One bit in samples x 256.
    period_q8: u32,
    /// Sample point of the pending bit, samples x 256.
    next_q8: u32,
    /// Samples fed.
    idx: u32,
    /// First sample of the current recessive run (last dominant-to-recessive edge).
    rec_start: u32,
    /// First sample of the field in progress (`NONE` = not read yet).
    fstart: u32,
    /// Last sample of the last identifier bit of the 11-bit field (for the standard `Id` entry).
    fend: u32,
    /// The field's value so far.
    acc: u32,
    /// The identifier (11 bits; extended: 29).
    id: u32,
    crc: u16,
    /// The level of the last sample fed (true = high = dominant).
    raw: bool,
    /// The bus level at the sample before it: `raw` without glitches of one sample.
    level: bool,
    phase: Phase,
    /// Bits left in the field.
    left: u8,
    /// Equal-bit run of the stuffed part, and the logical value of the run.
    run: u8,
    last: bool,
    /// `RTR` | `IDE`.
    flags: u8,
    /// Data bytes left.
    bytes: u8,
}

impl Can {
    /// The decoder for options `o` at `sample_rate` samples/s, threshold `th` of the input lane;
    /// Err = not decodable (the job ends with no list).
    pub fn new(o: DecodeOptions, sample_rate: u32, th: Threshold) -> Result<Can, CfgError> {
        Ok(Can {
            th,
            period_q8: bit_period_q8(sample_rate, decode::menu::can_bit_rate(o))?,
            next_q8: 0,
            idx: 0,
            rec_start: 0,
            fstart: NONE,
            fend: 0,
            acc: 0,
            id: 0,
            crc: 0,
            raw: false,
            level: false,
            phase: Phase::Idle,
            left: 0,
            run: 0,
            last: false,
            flags: 0,
            bytes: 0,
        })
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.idx
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &s in pops {
            if list.is_full() {
                return;
            }
            self.sample(list, v2(code(s)));
        }
    }

    fn sample(&mut self, list: &mut EntryList, v: i16) {
        let i = self.idx;
        self.idx = i + 1;
        let raw = self.raw;
        self.raw = self.th.level(v, (i > 0).then_some(raw));
        if i == 0 {
            self.level = self.raw;
            return;
        }
        // the sample just fed confirms the one before it: that one is decoded here
        let i = i - 1;
        let prev = self.level;
        let high = if self.raw == raw { raw } else { prev };
        self.level = high;
        let i_q8 = u64::from(i) << 8;
        let mut read = false;
        if self.phase != Phase::Idle && i_q8 >= u64::from(self.next_q8) {
            read = true;
            self.bit(list, !high);
        }
        let centre = (i_q8 + u64::from(self.period_q8 / 2)).min(u64::from(u32::MAX)) as u32;
        if !prev && high {
            // recessive -> dominant
            if self.phase == Phase::Idle {
                if (u64::from(i - self.rec_start) << 9)
                    >= IDLE_HALF_BITS * u64::from(self.period_q8)
                {
                    self.phase = Phase::Sof;
                    self.next_q8 = centre;
                    self.crc = 0;
                    self.run = 0;
                    self.flags = 0;
                    self.fstart = NONE;
                }
            } else if !read {
                self.next_q8 = centre;
            }
        } else if prev && !high {
            self.rec_start = i;
        }
    }

    /// The stuffing rule of the bits SOF .. CRC sequence (and the stuff bit after the last CRC
    /// bit): true = this bit was a stuff bit (or a stuff error, the decode ends in Idle) and is
    /// spent.
    fn stuffed(&mut self, list: &mut EntryList, ph: Phase, b: bool, bs: u32, be: u32) -> bool {
        if (Phase::Sof..=Phase::Crc).contains(&ph) || (ph == Phase::CrcDelim && self.run == 5) {
            if self.run == 5 {
                if b == self.last {
                    list.push(Entry::new(Kind::Error, bs, be, 0, Fault::Stuff));
                    self.phase = Phase::Idle;
                } else {
                    self.last = b;
                    self.run = 1;
                }
                return true;
            }
            if self.run > 0 && b == self.last {
                self.run += 1;
            } else {
                self.run = 1;
                self.last = b;
            }
        }
        false
    }

    /// One bit into the CRC register.
    fn crc_step(&mut self, b: bool) {
        let fb = u16::from(b) ^ (self.crc >> 14 & 1);
        self.crc = (self.crc << 1) & 0x7FFF;
        if fb != 0 {
            self.crc ^= POLY;
        }
    }

    /// One bit (logical value `b`, true = recessive) at the pending sample point.
    fn bit(&mut self, list: &mut EntryList, b: bool) {
        let half = self.period_q8 / 2;
        let bs = self.next_q8.saturating_sub(half) >> 8;
        let be = (self.next_q8.saturating_add(half) >> 8).saturating_sub(1).max(bs);
        self.next_q8 = self.next_q8.saturating_add(self.period_q8);
        let ph = self.phase;
        if self.stuffed(list, ph, b, bs, be) {
            return;
        }
        if self.fstart == NONE {
            self.fstart = bs;
        }
        if (Phase::Sof..=Phase::Data).contains(&ph) {
            self.crc_step(b);
        }
        // the multi-bit fields shift the bit in here; their arms act once the field is `full`
        let full = matches!(ph, Phase::Id | Phase::Id18 | Phase::Dlc | Phase::Data | Phase::Crc)
            && {
                self.acc = self.acc << 1 | u32::from(b);
                self.left -= 1;
                self.left == 0
            };
        match ph {
            Phase::Idle => {}
            Phase::Sof => {
                if b {
                    // a glitch, not a start of frame
                    self.phase = Phase::Idle;
                } else {
                    self.field(Phase::Id, 11);
                }
            }
            Phase::Id if full => {
                self.id = self.acc;
                self.fend = be;
                self.phase = Phase::Rtr;
            }
            Phase::Rtr | Phase::RtrExt => {
                if b {
                    self.flags |= RTR;
                }
                self.phase = if ph == Phase::Rtr { Phase::Ide } else { Phase::Fdf };
            }
            Phase::Ide => {
                if b {
                    // extended: the bit before was the SRR
                    self.flags = IDE;
                    self.acc = 0;
                    self.left = 18;
                    self.phase = Phase::Id18;
                } else {
                    list.push(Entry::new(Kind::Id, self.fstart, self.fend, self.id, Fault::None));
                    self.fstart = NONE;
                    self.phase = Phase::Fdf;
                }
            }
            Phase::Id18 if full => {
                self.id = self.id << 18 | self.acc;
                list.push(Entry::new(Kind::Id, self.fstart, be, self.id, Fault::None));
                self.fstart = NONE;
                self.phase = Phase::RtrExt;
            }
            Phase::Fdf => {
                if b {
                    list.push(Entry::new(Kind::Error, bs, be, 0, Fault::Fd));
                    self.phase = Phase::Idle;
                } else if self.flags & IDE != 0 {
                    self.phase = Phase::R0;
                    self.fstart = NONE;
                } else {
                    self.field(Phase::Dlc, 4);
                }
            }
            Phase::R0 => self.field(Phase::Dlc, 4),
            _ => self.bit_tail(list, ph, b, bs, be, full),
        }
    }

    /// The arms of `bit` for the control field to the end of the frame (`full`: the field just got
    /// its last bit; `bs` .. `be`: the samples of this bit).
    fn bit_tail(&mut self, list: &mut EntryList, ph: Phase, b: bool, bs: u32, be: u32, full: bool) {
        match ph {
            Phase::Dlc if full => {
                let dlc = self.acc as u8;
                // control word: the DLC, RTR at bit 4, IDE at bit 5 (`RTR`, `IDE` are bits 0, 1)
                let ctrl = self.acc | u32::from(self.flags) << 4;
                list.push(Entry::new(Kind::Control, self.fstart, be, ctrl, Fault::None));
                self.bytes = if self.flags & RTR != 0 { 0 } else { dlc.min(8) };
                self.after_data();
            }
            Phase::Data if full => {
                list.push(Entry::new(Kind::Data, self.fstart, be, self.acc, Fault::None));
                self.bytes -= 1;
                self.after_data();
            }
            Phase::Crc if full => {
                let fault = if self.acc as u16 == self.crc { Fault::None } else { Fault::Crc };
                list.push(Entry::new(Kind::Check, self.fstart, be, self.acc, fault));
                self.fstart = NONE;
                self.phase = Phase::CrcDelim;
            }
            Phase::CrcDelim => {
                if b {
                    self.phase = Phase::Ack;
                } else {
                    list.push(Entry::new(Kind::Error, bs, be, 0, Fault::Form));
                    self.phase = Phase::Idle;
                }
            }
            Phase::Ack => {
                let fault = if b { Fault::NoAck } else { Fault::None };
                list.push(Entry::new(Kind::Ack, bs, be, u32::from(!b), fault));
                self.phase = Phase::AckDelim;
            }
            Phase::AckDelim => {
                if !b {
                    list.push(Entry::new(Kind::Error, bs, be, 0, Fault::Form));
                }
                self.phase = Phase::Idle;
            }
            // the head phases are handled in `bit`; a multi-bit field with bits left
            _ => {}
        }
    }

    /// The next data byte, or the CRC field when no byte is left.
    fn after_data(&mut self) {
        if self.bytes > 0 {
            self.field(Phase::Data, 8);
        } else {
            self.field(Phase::Crc, 15);
        }
    }

    /// Start a field of `n` bits in phase `p`.
    fn field(&mut self, p: Phase, n: u8) {
        self.phase = p;
        self.left = n;
        self.acc = 0;
        self.fstart = NONE;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::decode::level::Range;
    use crate::decode::menu::{DEFAULT, DecodeItem, Protocol, with_protocol};
    use crate::decode::patterns::{
        Bits, CAN_DATA, CAN_ID, MEANINGS, PATTERNS, can_crc, stuff_line,
    };
    use std::vec;
    use std::vec::Vec;

    /// A frame to build: the head bits are the test's own; CRC and stuffing come from the
    /// const builder of decode::patterns.
    #[derive(Clone)]
    struct Frame {
        id: u32,
        ext: bool,
        rtr: bool,
        fdf: bool,
        dlc: u8,
        data: Vec<u8>,
        crc_xor: u16,
        ack: bool,
        delim: bool,
    }

    impl Frame {
        fn std(id: u32, data: &[u8]) -> Frame {
            Frame {
                id,
                ext: false,
                rtr: false,
                fdf: false,
                dlc: data.len() as u8,
                data: data.to_vec(),
                crc_xor: 0,
                ack: true,
                delim: true,
            }
        }
        fn ext(id: u32, data: &[u8]) -> Frame {
            Frame { ext: true, ..Frame::std(id, data) }
        }
    }

    fn push_bits(v: &mut Vec<bool>, x: u32, n: u32) {
        for k in (0..n).rev() {
            v.push(x >> k & 1 != 0);
        }
    }

    /// Logical bits SOF .. data end (true = recessive).
    fn head(f: &Frame) -> Vec<bool> {
        let mut v = vec![false];
        if f.ext {
            push_bits(&mut v, f.id >> 18, 11);
            v.extend([true, true]); // SRR, IDE
            push_bits(&mut v, f.id & 0x3FFFF, 18);
            v.extend([f.rtr, f.fdf, false]); // RTR, r1 / FDF, r0
        } else {
            push_bits(&mut v, f.id, 11);
            v.extend([f.rtr, false, f.fdf]); // RTR, IDE, r0 / FDF
        }
        push_bits(&mut v, u32::from(f.dlc), 4);
        if !f.rtr {
            for &b in &f.data {
                push_bits(&mut v, u32::from(b), 8);
            }
        }
        v
    }

    /// The frame on the bus (logical bits, stuffed, up to the ACK delimiter), the index of each
    /// stuff bit, the CRC. CRC and stuffing come from the const builder of the pattern table
    /// (`decode::patterns::can_crc` / `stuff_line`; its tests re-derive both independently). The
    /// stuff indices are read back from the stuffed bits.
    fn frame(f: &Frame) -> (Vec<bool>, Vec<usize>, u16) {
        let mut logical = Bits::new();
        for b in head(f) {
            logical = logical.push(b);
        }
        let crc = can_crc(&logical);
        logical = logical.msb_first(crc ^ f.crc_xor, 15);
        let (line, n_stuff) = stuff_line(Bits::new(), &logical, logical.n);
        // the line holds CAN_H levels: dominant (high) = logical 0
        let mut out: Vec<bool> = (0..line.n).map(|i| !line.get(i)).collect();
        // a stuff bit is the one after 5 equal bits (it starts the next run)
        let (mut stuff, mut run) = (Vec::new(), 1);
        for i in 1..out.len() {
            if run == 5 {
                stuff.push(i);
                run = 1;
            } else if out[i] == out[i - 1] {
                run += 1;
            } else {
                run = 1;
            }
        }
        assert_eq!(stuff.len(), usize::from(n_stuff), "stuff bits read back");
        out.extend([f.delim, !f.ack, true]);
        (out, stuff, crc)
    }

    /// `lead` idle bits, the frames each followed by EOF + intermission (10 recessive), then 2
    /// more.
    fn bus(lead: usize, frames: &[Vec<bool>]) -> Vec<bool> {
        let mut v = vec![true; lead];
        for f in frames {
            v.extend(f);
            v.extend([true; 10]);
        }
        v.extend([true; 2]);
        v
    }

    /// CAN_H samples: dominant = +50 codes, recessive = -50; `scale` stretches the bit time (1.01 =
    /// a slow bus).
    fn pops(bits: &[bool], rate: u32, sr: u32, scale: f64) -> Vec<u16> {
        let spb = f64::from(sr) / f64::from(rate) * scale;
        let n = (bits.len() as f64 * spb) as usize;
        (0..n)
            .map(|j| {
                let k = ((j as f64 / spb) as usize).min(bits.len() - 1);
                let c: i8 = if bits[k] { -50 } else { 50 };
                i16::from(c) as u16
            })
            .collect()
    }

    fn opts(code: u8) -> DecodeOptions {
        with_protocol(DecodeItem::Baud.put(DEFAULT, code), Protocol::Can)
    }

    fn decode(p: &[u16], code: u8, sr: u32, chunk: usize) -> Vec<Entry> {
        let mut r = Range::new();
        r.add_pops(p);
        let mut c = Can::new(opts(code), sr, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for ch in p.chunks(chunk) {
            c.feed_pops(&mut l, ch);
        }
        assert_eq!(c.samples(), p.len() as u32);
        l.entries().to_vec()
    }

    fn summary(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    /// The entries of one good frame.
    fn good(id: u32, ctrl: u32, data: &[u8], crc: u32) -> Vec<(Kind, u32, Fault)> {
        let mut v = vec![(Kind::Id, id, Fault::None), (Kind::Control, ctrl, Fault::None)];
        v.extend(data.iter().map(|&b| (Kind::Data, u32::from(b), Fault::None)));
        v.push((Kind::Check, crc, Fault::None));
        v.push((Kind::Ack, 1, Fault::None));
        v
    }

    const SR: u32 = 4_000_000;
    /// Baud field code of 125 kbit/s.
    const C125: u8 = 4;
    const R125: u32 = 125_000;

    fn pattern_bits(i: usize, extra_idle: usize) -> Vec<bool> {
        let p = &PATTERNS[i];
        let mut v = vec![true; extra_idle];
        v.extend((0..p.nbits as usize).map(|k| !p.level(k)));
        v
    }

    #[test]
    fn ram_size() {
        assert_eq!(core::mem::size_of::<Can>(), 48);
        assert!(
            core::mem::size_of::<Can>() <= 56,
            "the Decoder enum with its tag stays <= DECODER_MAX"
        );
    }

    #[test]
    fn builder_matches_pattern_p3() {
        let m = &MEANINGS[3];
        let (bits, stuff, crc) = frame(&Frame::std(u32::from(CAN_ID), &CAN_DATA));
        assert_eq!((crc, stuff.len() as u8), (m.crc, m.stuff_bits));
        let mut mine = vec![true; 8];
        mine.extend(bits);
        mine.resize(125, true);
        assert_eq!(mine, pattern_bits(3, 0), "own builder = the generator pattern, bit for bit");
    }

    #[test]
    fn standard_frame_p3() {
        let m = &MEANINGS[3];
        assert_eq!((m.crc, m.stuff_bits), (7583, 5));
        let e = decode(&pops(&pattern_bits(3, 4), R125, SR, 1.0), C125, SR, 4096);
        assert_eq!(summary(&e), good(0x100, 4, &CAN_DATA, 7583));
        // 12 idle bits + SOF, 32 samples per bit: the ID starts at bit 13
        assert!((e[0].start as i32 - 13 * 32).abs() <= 2, "{}", e[0].start);
        assert!(e.windows(2).all(|w| w[0].end() < w[1].start));
    }

    #[test]
    fn a_glitch_of_one_sample_changes_nothing() {
        // 8.33 samples per bit; the inverted sample walks over the idle, the frame and its end
        let sr = 1_041_667;
        let clean = pops(&pattern_bits(3, 4), R125, sr, 1.0);
        let want = summary(&decode(&clean, C125, sr, 4096));
        assert_eq!(want, good(0x100, 4, &CAN_DATA, 7583));
        for at in 0..clean.len() {
            let is_edge = |k: usize| k > 0 && k < clean.len() && clean[k] != clean[k - 1];
            if is_edge(at) || is_edge(at + 1) {
                // beside an edge the sample moves that edge by one sample: no glitch
                continue;
            }
            let mut p = clean.clone();
            p[at] = if p[at] == 50 { -50i16 as u16 } else { 50 };
            assert_eq!(summary(&decode(&p, C125, sr, 4096)), want, "sample {at}");
        }
    }

    #[test]
    fn crc_error_p4() {
        let m = &MEANINGS[4];
        assert_eq!((m.crc, m.crc_ok), (7575, false));
        let e = decode(&pops(&pattern_bits(4, 4), R125, SR, 1.0), C125, SR, 4096);
        let mut want = good(0x100, 4, &CAN_DATA, 7575);
        want[6].2 = Fault::Crc;
        assert_eq!(summary(&e), want);
    }

    #[test]
    fn extended_frame() {
        let f = Frame::ext(0x1ABC_DEF0, &[0x12, 0x34]);
        let (bits, _, crc) = frame(&f);
        let e = decode(&pops(&bus(12, &[bits]), R125, SR, 1.0), C125, SR, 4096);
        assert_eq!(summary(&e), good(0x1ABC_DEF0, 2 | 1 << 5, &[0x12, 0x34], u32::from(crc)));
    }

    #[test]
    fn remote_frames() {
        let mut f = Frame::std(0x123, &[]);
        f.rtr = true;
        f.dlc = 3;
        let mut g = Frame::ext(0x0000_0055, &[]);
        g.rtr = true;
        g.dlc = 8;
        let (a, _, ca) = frame(&f);
        let (b, _, cb) = frame(&g);
        let e = decode(&pops(&bus(12, &[a, b]), R125, SR, 1.0), C125, SR, 4096);
        let mut want = good(0x123, 3 | 1 << 4, &[], u32::from(ca));
        want.extend(good(0x55, 8 | 1 << 4 | 1 << 5, &[], u32::from(cb)));
        assert_eq!(summary(&e), want, "no data bytes of a remote frame, whatever its DLC");
    }

    #[test]
    fn many_stuff_bits() {
        let f = Frame::std(0x000, &[0; 8]);
        let g = Frame::std(0x7FF, &[0xFF; 8]);
        let (a, sa, ca) = frame(&f);
        let (b, sb, cb) = frame(&g);
        assert!(sa.len() >= 12 && sb.len() >= 12, "{} {}", sa.len(), sb.len());
        let e = decode(&pops(&bus(12, &[a, b]), R125, SR, 1.0), C125, SR, 4096);
        let mut want = good(0, 8, &[0; 8], u32::from(ca));
        want.extend(good(0x7FF, 8, &[0xFF; 8], u32::from(cb)));
        assert_eq!(summary(&e), want);
    }

    #[test]
    fn bit_rate_off_one_percent() {
        let a = frame(&Frame::std(u32::from(CAN_ID), &CAN_DATA)).0;
        let (b, _, cb) = frame(&Frame::ext(0x1555_AAAA, &[0xA5, 0x5A, 0x00, 0xFF, 0x80]));
        let line = bus(12, &[a, b]);
        for scale in [1.01, 0.99] {
            let e = decode(&pops(&line, R125, SR, scale), C125, SR, 4096);
            let mut want = good(0x100, 4, &CAN_DATA, 7583);
            want.extend(good(
                0x1555_AAAA,
                5 | 1 << 5,
                &[0xA5, 0x5A, 0x00, 0xFF, 0x80],
                u32::from(cb),
            ));
            assert_eq!(summary(&e), want, "scale {scale}");
        }
    }

    #[test]
    fn all_eight_rates() {
        let (bits, _, crc) = frame(&Frame::std(0x2A5, &[0xC3, 0x3C]));
        for (code, &rate) in decode::menu::CAN_RATES.iter().enumerate() {
            let sr = rate * 8;
            let e = decode(
                &pops(&bus(12, std::slice::from_ref(&bits)), rate, sr, 1.0),
                code as u8,
                sr,
                1000,
            );
            assert_eq!(summary(&e), good(0x2A5, 2, &[0xC3, 0x3C], u32::from(crc)), "{rate} bit/s");
        }
    }

    #[test]
    fn stuff_error_then_next_frame() {
        let (mut a, stuff, _) = frame(&Frame::std(0x155, &[1, 2]));
        a[stuff[0]] = !a[stuff[0]]; // six equal bits
        let (b, _, cb) = frame(&Frame::std(0x2AA, &[9]));
        let e = decode(&pops(&bus(12, &[a, b]), R125, SR, 1.0), C125, SR, 4096);
        let mut want = vec![(Kind::Id, 0x155, Fault::None), (Kind::Error, 0, Fault::Stuff)];
        want.extend(good(0x2AA, 1, &[9], u32::from(cb)));
        assert_eq!(summary(&e), want);
    }

    #[test]
    fn fd_frame_is_one_fault_then_idle() {
        let mut f = Frame::std(0x100, &[1, 2, 3, 4]);
        f.fdf = true;
        let mut g = Frame::ext(0x1234_5678, &[7]);
        g.fdf = true;
        let (a, _, _) = frame(&f);
        let (b, _, _) = frame(&g);
        let (c, _, cc) = frame(&Frame::std(0x7, &[0x77]));
        let e = decode(&pops(&bus(12, &[a, b, c]), R125, SR, 1.0), C125, SR, 4096);
        // standard FD: ID entry, then the FD fault; extended FD likewise; then the classic frame
        // decodes
        let mut want = vec![(Kind::Id, 0x100, Fault::None), (Kind::Error, 0, Fault::Fd)];
        want.extend([(Kind::Id, 0x1234_5678, Fault::None), (Kind::Error, 0, Fault::Fd)]);
        want.extend(good(7, 1, &[0x77], u32::from(cc)));
        assert_eq!(summary(&e), want);
    }

    #[test]
    fn missing_ack_and_form_error() {
        let mut f = Frame::std(0x321, &[5]);
        f.ack = false;
        let mut g = Frame::std(0x322, &[6]);
        g.delim = false;
        let (a, _, ca) = frame(&f);
        let (b, _, cb) = frame(&g);
        let (c, _, cc) = frame(&Frame::std(0x323, &[7]));
        let e = decode(&pops(&bus(12, &[a, b, c]), R125, SR, 1.0), C125, SR, 4096);
        let mut want = good(0x321, 1, &[5], u32::from(ca));
        *want.last_mut().unwrap() = (Kind::Ack, 0, Fault::NoAck);
        want.extend([
            (Kind::Id, 0x322, Fault::None),
            (Kind::Control, 1, Fault::None),
            (Kind::Data, 6, Fault::None),
        ]);
        want.extend([(Kind::Check, u32::from(cb), Fault::None), (Kind::Error, 0, Fault::Form)]);
        want.extend(good(0x323, 1, &[7], u32::from(cc)));
        assert_eq!(summary(&e), want);
    }

    /// The next frame may start in the third intermission bit: 10 recessive bits after the ACK slot
    /// (ACK delimiter, EOF, 2), of which the sampling can lose one sample. At 9 bits a dominant
    /// level is an overload flag, one sample more does not make it a frame.
    #[test]
    fn a_frame_in_the_third_intermission_bit_is_listed() {
        let first = Frame::std(0x100, &[1]);
        let (a, _, _) = frame(&first);
        let (b, _, _) = frame(&Frame::std(0x123, &[2]));
        for spb in [3, 4, 32] {
            let sr = R125 * spb;
            // `recessive` bits after the ACK slot (the frame holds the first), `more` samples
            let ids = |recessive: usize, more: i32| {
                let mut p = pops(&[&[true; 12][..], &a].concat(), R125, sr, 1.0);
                let gap = (recessive as i32 - 1) * spb as i32 + more;
                p.extend(std::iter::repeat_n(i16::from(-50i8) as u16, gap as usize));
                p.extend(pops(&[&b[..], &[true; 12]].concat(), R125, sr, 1.0));
                let e = decode(&p, C125, sr, 4096);
                assert!(e.iter().all(|e| e.fault == Fault::None), "{spb} {recessive} {more}");
                e.iter().filter(|e| e.kind == Kind::Id).map(|e| e.value).collect::<Vec<_>>()
            };
            for more in [-1, 0, 1] {
                assert_eq!(ids(10, more), [0x100, 0x123], "{spb} samples per bit, {more}");
                assert_eq!(ids(9, more), [0x100], "{spb} samples per bit, {more}: no frame start");
            }
        }
    }

    #[test]
    fn needs_ten_recessive_bits() {
        let (bits, _, _) = frame(&Frame::std(0x100, &[1]));
        let none =
            decode(&pops(&bus(9, std::slice::from_ref(&bits)), R125, SR, 1.0), C125, SR, 4096);
        assert!(none.is_empty(), "9 idle bits are no frame start");
        let some = decode(&pops(&bus(11, &[bits]), R125, SR, 1.0), C125, SR, 4096);
        assert_eq!(some.len(), 5);
    }

    #[test]
    fn result_independent_of_chunking() {
        let (a, _, _) = frame(&Frame::ext(0x1F0F_0F0F, &[0xDE, 0xAD, 0xBE]));
        let (b, _, _) = frame(&Frame::std(0x100, &CAN_DATA));
        let p = pops(&bus(12, &[a, b]), R125, SR, 0.995);
        let whole = decode(&p, C125, SR, p.len());
        assert_eq!(whole.len(), 15);
        for chunk in [1, 7, 333] {
            assert_eq!(decode(&p, C125, SR, chunk), whole, "chunk {chunk}");
        }
    }

    #[test]
    fn config_errors() {
        let t = Threshold { lo2: -10, hi2: 10 };
        assert!(matches!(Can::new(opts(4), 0, t), Err(CfgError::Zero)));
        // 1 Mbit/s (code 7) at 2 MS/s: 2 samples per bit
        assert!(matches!(Can::new(opts(7), 2_000_000, t), Err(CfgError::TooFewSamplesPerBit)));
        assert!(Can::new(opts(7), 3_000_000, t).is_ok());
    }

    /// FNV-1a over the `Debug` text of every entry: kind, start, end, value and fault of each.
    fn entries_hash(e: &[Entry]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for b in std::format!("{e:?}").bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// OM-40: pins the whole result (positions included, not only kind / value / fault) of `bit`
    /// over every frame kind and fault of the table, so a restructuring cannot move one.
    #[test]
    fn entries_of_every_case_are_pinned() {
        let mut crc_bad = Frame::std(0x2A5, &[0xC3, 0x3C]);
        crc_bad.crc_xor = 0x0101;
        let mut no_ack = Frame::std(0x321, &[5]);
        no_ack.ack = false;
        let mut no_delim = Frame::std(0x322, &[6]);
        no_delim.delim = false;
        let mut rtr = Frame::ext(0x0000_0055, &[]);
        rtr.rtr = true;
        rtr.dlc = 8;
        let mut fd = Frame::std(0x100, &[1, 2, 3, 4]);
        fd.fdf = true;
        let mut fd_ext = Frame::ext(0x1234_5678, &[7]);
        fd_ext.fdf = true;
        let (mut stuffed, stuff, _) = frame(&Frame::std(0x155, &[1, 2]));
        stuffed[stuff[0]] = !stuffed[stuff[0]];
        let frames = [
            frame(&Frame::std(0x000, &[0; 8])).0,
            frame(&Frame::std(0x7FF, &[0xFF; 8])).0,
            frame(&Frame::ext(0x1ABC_DEF0, &[0x12, 0x34])).0,
            frame(&crc_bad).0,
            frame(&no_ack).0,
            frame(&no_delim).0,
            frame(&rtr).0,
            frame(&fd).0,
            frame(&fd_ext).0,
            stuffed,
            frame(&Frame::std(0x7, &[0x77])).0,
        ];
        let want = [
            (1.0, 4096, 0x8a4f_ea96_123d_b33a_u64),
            (0.99, 4096, 0x2567_0bf8_d1d9_73b8),
            (1.01, 333, 0x88b4_241e_42c2_1097),
        ];
        for (i, (scale, chunk, hash)) in want.into_iter().enumerate() {
            let e = decode(&pops(&bus(12, &frames), R125, SR, scale), C125, SR, chunk);
            let h = entries_hash(&e);
            assert_eq!((e.len(), h), (61, hash), "run {i}");
        }
    }
}
