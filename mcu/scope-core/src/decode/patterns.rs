//! Bit patterns of the decode test stimulus: ONE constant table used by BOTH the generator's
//! test-only "bit pattern" table shape (console `GEN BITS<p> ...`, fpgamap gen `Shape::Bits`) and
//! the host decoder tests, so the decoder is checked against exactly what the generator plays.
//!
//! Every pattern is a line-level bit sequence of exactly `nbits` bits (`Pattern`, the firmware's
//! table: levels, bit rate, bit count); its decoded meaning as plain fields (`Meaning`,
//! `MEANINGS[p]`: name, data, ID, CRC ...) is read by the host tests and the dump example only, no
//! firmware code names it, so the image holds none of it. The
//! generator renders table word i = level of bit floor(i * nbits / 8192) (high = table max, low =
//! table min), played at `table_hz` = bit rate / nbits (UART / LIN: 96 bits x 100 Hz = 9600 baud;
//! CAN: 125 bits x 1000 Hz = 125 kbit/s). The pattern repeats; the idle padding at both ends makes
//! the wrap-around idle.
//!
//! Line levels (`Pattern::level`): UART / LIN idle = high, start bit low, data LSB first, stop bit
//! high. CAN: the level is CAN_H, HIGH = DOMINANT (logical 0), LOW = recessive (logical 1, idle);
//! the stuffing, CRC-15 (polynomial 0x4599) and field order are the logical bits (SOF 0, ID 11 bit
//! MSB first, RTR 0, IDE 0, r0 0, DLC 4, data MSB first, CRC 15, delimiter 1, ACK slot 0
//! (acknowledged), ACK delimiter 1, EOF 7 x 1, intermission 3 x 1). A stuff bit (opposite of 5
//! equal bits) is inserted from SOF to the end of the CRC sequence. LIN uses the ENHANCED checksum
//! (LIN 2.x: PID + data with end-around carry, inverted); the classic checksum of the chosen data
//! differs (test `lin_classic_differs`), so a decoder using the wrong one fails.
//!
//! `Bits` is built by const fns from the meaning fields; the host tests re-derive stuffing / CRC /
//! parity / checksum with a separate implementation, and `examples/decode_patterns_dump.rs` prints
//! the constants as JSON for the independent Python check.

/// Protocol of a pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Uart,
    Lin,
    Can,
}

/// One test pattern's line levels (the generator's table shape).
#[derive(Clone, Copy, Debug)]
pub struct Pattern {
    pub protocol: Protocol,
    /// Bit rate on the line (baud / bit/s).
    pub bit_rate: u32,
    /// Number of bits (96 UART / LIN, 125 CAN), idle padding included.
    pub nbits: u16,
    /// Line level of bit i = `levels[i / 8] >> (i % 8) & 1`.
    pub levels: [u8; 16],
}

/// The decoded meaning of `PATTERNS[p]` (`MEANINGS[p]`): what a decoder must read from its levels.
#[derive(Clone, Copy, Debug)]
pub struct Meaning {
    pub name: &'static str,
    /// Index of the first non-idle bit (UART first start bit, LIN break start, CAN SOF).
    pub start_bit: u16,
    /// UART bytes / LIN data bytes / CAN data bytes (in transmit order).
    pub data: &'static [u8],
    /// LIN 6-bit frame ID / CAN 11-bit ID (0 for UART).
    pub id: u16,
    /// LIN protected ID (ID + parity bits 6, 7), 0 otherwise.
    pub pid: u8,
    /// CAN data length code, 0 otherwise.
    pub dlc: u8,
    /// LIN checksum byte as transmitted (enhanced), 0 otherwise.
    pub checksum: u8,
    /// LIN: the transmitted checksum is the correct one.
    pub checksum_ok: bool,
    /// CAN CRC-15 as transmitted, 0 otherwise.
    pub crc: u16,
    /// CAN: the transmitted CRC is the correct one.
    pub crc_ok: bool,
    /// CAN: number of stuff bits in the frame.
    pub stuff_bits: u8,
}

/// A pattern as the const builders make it: the levels and their meaning.
struct Built {
    pat: Pattern,
    meaning: Meaning,
}

impl Pattern {
    /// Line level of bit i (i < nbits).
    pub const fn level(&self, i: usize) -> bool {
        self.levels[i / 8] >> (i % 8) & 1 != 0
    }

    /// Level at generator table word i (0..8192): bit floor(i x nbits / 8192).
    pub const fn table_level(&self, i: usize) -> bool {
        self.level(i % 8192 * self.nbits as usize / 8192)
    }

    /// Table repeat rate (Hz) that plays the pattern at its bit rate.
    pub const fn table_hz(&self) -> u32 {
        self.bit_rate / self.nbits as u32
    }
}

/// UART test bytes (0x55 plus three others).
pub const UART_BYTES: [u8; 4] = [0x55, 0xA7, 0x3C, 0xE1];
/// LIN test frame: ID, data.
pub const LIN_ID: u8 = 0x2A;
pub const LIN_DATA: [u8; 3] = [0x11, 0x22, 0x80];
/// CAN test frame: standard ID, data, and which CRC bit (0 = LSB) the bad frame flips.
pub const CAN_ID: u16 = 0x100;
pub const CAN_DATA: [u8; 4] = [0xA5, 0x00, 0xFF, 0x3C];
pub const CAN_BAD_CRC_BIT: u8 = 3;

/// The patterns with their meaning, in the order of the console's `BITS<p>`.
const BUILT: [Built; 5] = [
    uart_pattern(),
    lin_pattern("lin_good", true),
    lin_pattern("lin_bad_checksum", false),
    can_pattern("can_good", true),
    can_pattern("can_bad_crc", false),
];

/// The patterns (index p = console `BITS<p>`).
pub const PATTERNS: [Pattern; BUILT.len()] = {
    let mut out = [BUILT[0].pat; BUILT.len()];
    let mut p = 1;
    while p < BUILT.len() {
        out[p] = BUILT[p].pat;
        p += 1;
    }
    out
};

/// The meaning of each `PATTERNS` entry (host tests, dump example; not in the image).
pub const MEANINGS: [Meaning; BUILT.len()] = {
    let mut out = [BUILT[0].meaning; BUILT.len()];
    let mut p = 1;
    while p < BUILT.len() {
        out[p] = BUILT[p].meaning;
        p += 1;
    }
    out
};

// ---- construction (const) ----

/// The one builder of the pattern lines (the host test builders of `decode::can` and
/// `serial_rows` call it too).
#[derive(Clone, Copy)]
pub(crate) struct Bits {
    pub(crate) n: u16,
    w: [u8; 16],
}

impl Bits {
    pub(crate) const fn new() -> Self {
        Bits { n: 0, w: [0; 16] }
    }
    /// Append one bit (a line level, or a logical value in the CAN head / CRC part).
    pub(crate) const fn push(mut self, level: bool) -> Self {
        if level {
            self.w[(self.n / 8) as usize] |= 1 << (self.n % 8);
        }
        self.n += 1;
        self
    }
    pub(crate) const fn get(&self, i: u16) -> bool {
        self.w[(i / 8) as usize] >> (i % 8) & 1 != 0
    }
    pub(crate) const fn repeat(mut self, level: bool, count: u16) -> Self {
        let mut k = 0;
        while k < count {
            self = self.push(level);
            k += 1;
        }
        self
    }
    /// UART / LIN byte frame: start 0, 8 data bits LSB first, stop 1.
    const fn byte_frame(mut self, b: u8) -> Self {
        self = self.push(false);
        let mut k = 0;
        while k < 8 {
            self = self.push(b >> k & 1 != 0);
            k += 1;
        }
        self.push(true)
    }
    /// `count` bits of `value`, MSB first.
    pub(crate) const fn msb_first(mut self, value: u16, count: u16) -> Self {
        let mut k = count;
        while k > 0 {
            k -= 1;
            self = self.push(value >> k & 1 != 0);
        }
        self
    }
    /// Pad with `level` to `n` bits.
    const fn pad_to(self, level: bool, n: u16) -> Self {
        let missing = n - self.n;
        self.repeat(level, missing)
    }
}

/// The meaning fields a protocol leaves at their zero / true defaults (each ctor sets its own).
const BLANK: Meaning = Meaning {
    name: "",
    start_bit: 0,
    data: &[],
    id: 0,
    pid: 0,
    dlc: 0,
    checksum: 0,
    checksum_ok: true,
    crc: 0,
    crc_ok: true,
    stuff_bits: 0,
};

const fn uart_pattern() -> Built {
    let mut b = Bits::new().repeat(true, 16);
    let mut k = 0;
    while k < UART_BYTES.len() {
        b = b.byte_frame(UART_BYTES[k]);
        k += 1;
    }
    b = b.pad_to(true, 96);
    Built {
        pat: Pattern { protocol: Protocol::Uart, bit_rate: 9600, nbits: 96, levels: b.w },
        meaning: Meaning { name: "uart_4b", start_bit: 16, data: &UART_BYTES, ..BLANK },
    }
}

/// LIN protected ID (`decode::lin::protected_id`, the one definition; the host tests keep an
/// independent reference).
pub use crate::decode::lin::protected_id as lin_pid;

const fn lin_pattern(name: &'static str, good: bool) -> Built {
    let pid = lin_pid(LIN_ID);
    let ok = crate::decode::lin::checksum(pid, &LIN_DATA);
    let sent = if good { ok } else { ok ^ 0x01 };
    // 6 idle, break 13 low, delimiter 1 high, sync 0x55, PID, data, checksum, idle
    let mut b =
        Bits::new().repeat(true, 6).repeat(false, 13).push(true).byte_frame(0x55).byte_frame(pid);
    let mut k = 0;
    while k < LIN_DATA.len() {
        b = b.byte_frame(LIN_DATA[k]);
        k += 1;
    }
    b = b.byte_frame(sent).pad_to(true, 96);
    Built {
        pat: Pattern { protocol: Protocol::Lin, bit_rate: 9600, nbits: 96, levels: b.w },
        meaning: Meaning {
            name,
            start_bit: 6,
            data: &LIN_DATA,
            id: LIN_ID as u16,
            pid,
            checksum: sent,
            checksum_ok: good,
            ..BLANK
        },
    }
}

/// CAN CRC-15 of the logical bits (bit-serial shift register, polynomial 0x4599).
pub(crate) const fn can_crc(bits: &Bits) -> u16 {
    let mut crc: u16 = 0;
    let mut k = 0;
    while k < bits.n {
        let feedback = bits.get(k) as u16 ^ (crc >> 14 & 1);
        crc = (crc << 1) & 0x7FFF;
        if feedback != 0 {
            crc ^= crate::decode::can::POLY;
        }
        k += 1;
    }
    crc
}

/// Frame logical bits SOF .. data end (not stuffed; logical 1 = recessive).
const fn can_head(id: u16, data: &[u8]) -> Bits {
    // SOF, ID, RTR, IDE, r0, DLC
    let mut b =
        Bits::new().push(false).msb_first(id, 11).msb_first(0, 3).msb_first(data.len() as u16, 4);
    let mut i = 0;
    while i < data.len() {
        b = b.msb_first(data[i] as u16, 8);
        i += 1;
    }
    b
}

/// Append the first `count` logical bits of `logical` to `line` as CAN_H levels (dominant = high =
/// !logical) with the stuff bits (the opposite logical value after 5 equal bits, level = the run's
/// logical bit); returns the line and the number of stuff bits.
pub(crate) const fn stuff_line(mut line: Bits, logical: &Bits, count: u16) -> (Bits, u8) {
    let mut run = 0;
    let mut last = true;
    let mut stuff = 0;
    let mut i = 0;
    while i < count {
        let bit = logical.get(i);
        line = line.push(!bit);
        if run > 0 && bit == last {
            run += 1;
        } else {
            run = 1;
            last = bit;
        }
        if run == 5 {
            line = line.push(bit); // the stuff bit is the opposite logical value: level = bit
            stuff += 1;
            last = !bit;
            run = 1;
        }
        i += 1;
    }
    (line, stuff)
}

const fn can_pattern(name: &'static str, good: bool) -> Built {
    let head = can_head(CAN_ID, &CAN_DATA);
    let crc_ok = can_crc(&head);
    let crc = if good { crc_ok } else { crc_ok ^ (1 << CAN_BAD_CRC_BIT) };
    let mut logical = head;
    logical = logical.msb_first(crc, 15);
    // stuff, convert to CAN_H level (dominant = high = !logical), 8 idle bits (recessive = low) in
    // front
    let (mut line, stuff) = stuff_line(Bits::new().repeat(false, 8), &logical, logical.n);
    // CRC delimiter 1, ACK slot 0, ACK delimiter 1, then EOF 7 x 1 + intermission 3 x 1 + idle
    // (logical 1 = low)
    line = line.push(false).push(true).push(false).pad_to(false, 125);
    Built {
        pat: Pattern { protocol: Protocol::Can, bit_rate: 125_000, nbits: 125, levels: line.w },
        meaning: Meaning {
            name,
            start_bit: 8,
            data: &CAN_DATA,
            id: CAN_ID,
            dlc: CAN_DATA.len() as u8,
            crc,
            crc_ok: good,
            stuff_bits: stuff,
            ..BLANK
        },
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn levels(p: &Pattern) -> Vec<bool> {
        (0..p.nbits as usize).map(|i| p.level(i)).collect()
    }

    /// Independent LIN protected ID (parity by counting set bits).
    fn pid_ref(id: u8) -> u8 {
        let parity = |mask: u8| (id & mask).count_ones() as u8 & 1;
        id | parity(0b01_0111) << 6 | (parity(0b11_1010) ^ 1) << 7
    }

    /// Independent checksum: plain sum, fold the carries, invert.
    fn checksum_ref(seed: u8, data: &[u8]) -> u8 {
        let mut s: u32 = u32::from(seed) + data.iter().map(|&b| u32::from(b)).sum::<u32>();
        while s > 0xFF {
            s = (s & 0xFF) + (s >> 8);
        }
        !(s as u8)
    }

    /// Independent CRC-15: polynomial long division of (bits x^15) by the generator of ISO 11898
    /// (x^15 + x^14 + x^10 + x^8 + x^7 + x^4 + x^3 + 1 = 0xC599, written here as a literal, not
    /// `can::POLY`).
    fn crc_ref(bits: &[bool]) -> u16 {
        let mut v: Vec<bool> = bits.to_vec();
        v.extend([false; 15]);
        let g: Vec<bool> = (0..=15).rev().map(|k| 0xC599u32 >> k & 1 != 0).collect();
        for i in 0..bits.len() {
            if v[i] {
                for (j, &gj) in g.iter().enumerate() {
                    v[i + j] ^= gj;
                }
            }
        }
        v[bits.len()..].iter().fold(0u16, |a, &b| a << 1 | u16::from(b))
    }

    fn bits_of(value: u32, n: usize) -> Vec<bool> {
        (0..n).rev().map(|k| value >> k & 1 != 0).collect()
    }

    fn frame(bytes: &[u8]) -> Vec<bool> {
        let mut v = Vec::new();
        for &b in bytes {
            v.push(false);
            v.extend((0..8).map(|k| b >> k & 1 != 0));
            v.push(true);
        }
        v
    }

    #[test]
    fn lengths_and_rates() {
        for (p, m) in PATTERNS.iter().zip(&MEANINGS) {
            let n = if p.protocol == Protocol::Can { 125 } else { 96 };
            assert_eq!(p.nbits, n, "{}", m.name);
            assert_eq!(p.table_hz() * u32::from(p.nbits), p.bit_rate, "{}", m.name);
            assert_eq!(p.table_hz(), if p.protocol == Protocol::Can { 1000 } else { 100 });
            // the packed array is zero beyond the pattern
            for i in n as usize..128 {
                assert!(!p.level(i), "{} bit {i}", m.name);
            }
        }
    }

    #[test]
    fn uart_levels() {
        let p = &PATTERNS[0];
        assert!(
            UART_BYTES.iter().filter(|&&b| b != 0x55).count() == 3 && UART_BYTES.contains(&0x55)
        );
        let mut want = std::vec![true; 16];
        want.extend(frame(&UART_BYTES));
        want.resize(96, true);
        assert_eq!(levels(p), want);
    }

    #[test]
    fn lin_levels_parity_checksum() {
        for id in 0..64 {
            assert_eq!(pid_ref(id), lin_pid(id), "id {id}");
        }
        // LIN 2.x specification: frame IDs 0x3C / 0x3D carry the protected IDs 0x3C / 0x7D
        assert_eq!((pid_ref(0x3C), pid_ref(0x3D)), (0x3C, 0x7D));
        // classic checksum example of the LIN specification: data 4A 55 93 E5 -> E6
        assert_eq!(checksum_ref(0, &[0x4A, 0x55, 0x93, 0xE5]), 0xE6);
        assert_eq!(crate::decode::lin::checksum(0, &[0x4A, 0x55, 0x93, 0xE5]), 0xE6);
        let pid = pid_ref(LIN_ID);
        let ok = checksum_ref(pid, &LIN_DATA);
        for (i, good) in [(1, true), (2, false)] {
            let (p, m) = (&PATTERNS[i], &MEANINGS[i]);
            assert_eq!(
                (m.pid, m.id, m.data, m.checksum_ok),
                (pid, u16::from(LIN_ID), &LIN_DATA[..], good)
            );
            assert_eq!(m.checksum, if good { ok } else { ok ^ 1 });
            let mut want = std::vec![true; 6];
            want.extend([false; 13]); // break
            want.push(true); // delimiter
            want.extend(frame(&[0x55, pid]));
            want.extend(frame(&LIN_DATA));
            want.extend(frame(&[m.checksum]));
            want.resize(96, true);
            assert_eq!(levels(p), want, "{}", m.name);
            assert_eq!(m.start_bit, 6);
        }
    }

    #[test]
    fn lin_classic_differs() {
        assert_ne!(checksum_ref(0, &LIN_DATA), checksum_ref(pid_ref(LIN_ID), &LIN_DATA));
    }

    #[test]
    fn can_stuffing_and_crc() {
        let mut head = std::vec![false];
        head.extend(bits_of(u32::from(CAN_ID), 11));
        head.extend([false; 3]);
        head.extend(bits_of(CAN_DATA.len() as u32, 4));
        for &b in &CAN_DATA {
            head.extend(bits_of(u32::from(b), 8));
        }
        let crc = crc_ref(&head);
        for (i, good) in [(3, true), (4, false)] {
            let (p, m) = (&PATTERNS[i], &MEANINGS[i]);
            let sent = if good { crc } else { crc ^ 1 << CAN_BAD_CRC_BIT };
            assert_eq!(
                (m.crc, m.crc_ok, m.id, m.dlc, m.data),
                (sent, good, CAN_ID, 4, &CAN_DATA[..]),
                "{}",
                m.name
            );
            let mut logical = head.clone();
            logical.extend(bits_of(u32::from(sent), 15));
            // stuffing: after 5 equal bits insert the opposite (the stuff bit starts the next run)
            let mut stuffed = Vec::new();
            let (mut run, mut last, mut n) = (0, true, 0);
            for &b in &logical {
                stuffed.push(b);
                run = if run > 0 && b == last { run + 1 } else { 1 };
                last = b;
                if run == 5 {
                    stuffed.push(!b);
                    last = !b;
                    run = 1;
                    n += 1;
                }
            }
            assert!(n >= 1, "{} needs a stuff bit", m.name);
            assert_eq!(m.stuff_bits, n);
            assert!(
                !stuffed.windows(6).any(|w| w.iter().all(|&b| b == w[0])),
                "no 6 equal bits in the stuffed part"
            );
            let mut want = std::vec![false; 8]; // idle: recessive = CAN_H low
            want.extend(stuffed.iter().map(|&b| !b)); // dominant (logical 0) = high
            want.push(false); // CRC delimiter
            want.push(true); // ACK slot dominant
            want.push(false); // ACK delimiter
            want.resize(125, false); // EOF, intermission, idle
            assert_eq!(levels(p), want, "{}", m.name);
            assert_eq!(m.start_bit, 8);
        }
        assert_ne!(levels(&PATTERNS[3]), levels(&PATTERNS[4]));
    }

    #[test]
    fn table_word_maps_to_bit() {
        let p = &PATTERNS[3];
        for i in [0usize, 1, 65, 66, 8191] {
            assert_eq!(p.table_level(i), p.level(i * 125 / 8192));
        }
        // SOF (bit 8) is the first high bit: it starts at word ceil(8 x 8192 / 125) = 525
        assert!(!p.table_level(524) && p.table_level(525));
    }
}
