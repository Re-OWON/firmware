//! Reference waveforms (slots 1 to 4): the FPGA REF layer word of a trace span, the saved slot
//! record (one 4096 B cluster of SYSTEM/NREF.BIN, crate settings::nref) and the upload into the
//! FPGA REF RAM.
//!
//! FPGA REF layer: 4 slots (span_ptr lanes 3..6) x 300 columns of one
//! 16-bit word each; the layer holds the signed span words of the live lanes (`spans::Span::port_word`). A pixel of
//! plot column c, trace row y (+y up, -100..=99) shows the REF colour when the slot's ref_show bit is set and the
//! column's bottom <= y <= top. A column without a trace holds the empty span, which never hits; the upload always
//! writes all 300 columns. Below the CH spans, above the graticule; one colour for all slots. Write-only: the MCU keeps
//! no copy (the file is the copy).
//!
//! The saved record keeps its own word, the span biased by 128 (`word`: `top + 128`, `bottom + 128` as unsigned
//! bytes), so records saved before the layer took signed words still load; `port_word` converts at the upload
//! (`fpgamap::refwave::upload`).
//!
//! Slot record (one cluster, `CLUSTER` bytes; all multi-byte fields LE):
//!   0..4 magic "NREF", 4..6 version, 6 source channel (0 = CH1), 7 V/div index (fe range), 8 time/div index
//!   (acq timebase), 9 probe index (menu option: 0 = 1X, 1 = 10X, 2..5 = 1 / 10 / 100 / 1000 mV/A), 10..610 the 300 column words, 610..614 CRC-32
//!   (IEEE, = crc::crc32) of bytes 0..610; the rest of the cluster 0xFF. Anything else is a `Stale` slot: no
//!   magic (erased, zeroed) = Empty, another version = OtherFormat, a torn or damaged record = Lost.

use crate::fe::{RANGE_MAX, RANGE_MIN};

use crate::spans::{Span, Y_BOTTOM, Y_TOP};

/// REF slots R1..R4.
pub const SLOTS: usize = 4;

/// Columns per slot (the plot width; span_ptr = {lane 3 + slot, column}).
pub const COLS: usize = crate::spans::SPAN_COLS;

/// The record's cluster (= fat::SECTOR; settings tests check it).
pub const CLUSTER: usize = 4096;

/// The record word of an undrawn column (spans::EMPTY, biased): bottom byte 255 > top byte 0, never hit.
pub const EMPTY_RECORD_WORD: u16 = 0x00FF;

const MAGIC: [u8; 4] = *b"NREF";

/// Bump on any layout change (an old record then reads as `Stale::OtherFormat`).
const VERSION: u16 = 1;

const SOURCE_AT: usize = 6;

const RANGE_AT: usize = 7;

const TB_AT: usize = 8;

const PROBE_AT: usize = 9;

const WORDS_AT: usize = 10;

const CRC_AT: usize = WORDS_AT + 2 * COLS;

/// Record length with its CRC.
pub const RECORD_LEN: usize = CRC_AT + 4;

/// Probe options (menu PROBE 1X / 10X / four current scales: user::PROBE_FACTOR).
const PROBES: u8 = crate::user::PROBE_FACTOR.len() as u8;

/// What a saved slot shows besides its words: the scales of the source at the save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// 0 = CH1, 1 = CH2.
    pub source: u8,
    /// V/div index (fe::VDIV_UV, RANGE_MIN..=RANGE_MAX), at the BNC.
    pub range: u8,
    /// Time/div index (acq::TB_LABEL).
    pub tb: u8,
    /// Menu probe option (user::PROBE_FACTOR index).
    pub probe: u8,
}

impl Info {
    #[inline(always)] // a part of its two cold callers, not a symbol in the fast flash
    fn valid(&self) -> bool {
        self.source <= 1
            && (RANGE_MIN..=RANGE_MAX).contains(&self.range)
            && (self.tb as usize) < crate::acq::TIMEBASES
            && self.probe < PROBES
    }
}

/// The record word of a span: `((top + 128) << 8) | (bottom + 128)`; EMPTY -> EMPTY_RECORD_WORD.
pub const fn word(s: Span) -> u16 {
    (((s.top as i16 + 128) as u16) << 8) | (s.bottom as i16 + 128) as u16
}

/// The hit rule on a record word: trace row `y` (+y up) lies in the word's rows
/// (`word[7:0] <= y + 128 <= word[15:8]`); the same hit as the layer's signed compare on
/// `port_word(word)`. A row outside -128..=127 is in no word.
pub const fn word_hit(word: u16, y: i32) -> bool {
    let (bottom, top) = ((word & 0xFF) as i32 - 128, (word >> 8) as i32 - 128);
    bottom <= y && y <= top
}

/// The span word the REF layer holds for a record word: both bytes signed instead of biased by 128, so the top bit of
/// each byte flips (EMPTY_RECORD_WORD -> `spans::EMPTY_WORD`).
pub const fn port_word(word: u16) -> u16 {
    word ^ 0x8080
}

/// A word a saved record may hold: EMPTY_RECORD_WORD or a span inside the plot rows (bottom <= top,
/// both -100..=99).
fn word_ok(w: u16) -> bool {
    let (bottom, top) = (i32::from(w & 0xFF) - 128, i32::from(w >> 8) - 128);
    w == EMPTY_RECORD_WORD || (Y_BOTTOM <= bottom && bottom <= top && top <= Y_TOP)
}

fn crc(b: &[u8]) -> u32 {
    crate::crc::crc32(0, b)
}

/// Encode the record of `info` + the words of `spans` (columns 0..COLS; missing columns = EMPTY) into `out` (the
/// whole cluster). false = a field or a span is out of range: `out` is as it was.
// Cold (key / console path): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
#[inline(never)] // stays its own cold symbol (memory.x cold block) at opt-level z
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn encode(info: &Info, spans: &[Span], out: &mut [u8; CLUSTER]) -> bool {
    if !info.valid() || !spans.iter().take(COLS).all(|&s| word_ok(word(s))) {
        return false;
    }
    out.fill(0xFF);
    out[0..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    (out[SOURCE_AT], out[RANGE_AT], out[TB_AT], out[PROBE_AT]) =
        (info.source, info.range, info.tb, info.probe);
    for c in 0..COLS {
        let w = spans.get(c).map_or(EMPTY_RECORD_WORD, |&s| word(s));
        out[WORDS_AT + 2 * c..WORDS_AT + 2 * c + 2].copy_from_slice(&w.to_le_bytes());
    }
    let crc = crc(&out[..CRC_AT]);
    out[CRC_AT..RECORD_LEN].copy_from_slice(&crc.to_le_bytes());
    true
}

/// Why a cluster is not a valid record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stale {
    /// No magic: never saved, erased, zeroed or foreign.
    Empty,
    /// Magic, but another version: a record of another fw layout.
    OtherFormat,
    /// Magic and version, but the CRC, a field or a word fails: a saved record that was damaged.
    Lost,
}

/// The record's Info when the cluster holds a valid record (magic, version, CRC, every field and word in range); the
/// words stay in the cluster (`words`): no 600 B copy on the stack.
pub fn decode(b: &[u8; CLUSTER]) -> Option<Info> {
    classify(b).ok()
}

/// `decode` with the reason: the magic tells a slot never saved from one that was saved and does
/// not read.
// Cold (key / console path): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
#[inline(never)] // stays its own cold symbol (memory.x cold block), not a part of its caller
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn classify(b: &[u8; CLUSTER]) -> Result<Info, Stale> {
    if b[0..4] != MAGIC {
        return Err(Stale::Empty);
    }
    if u16::from_le_bytes([b[4], b[5]]) != VERSION {
        return Err(Stale::OtherFormat);
    }
    let info = Info { source: b[SOURCE_AT], range: b[RANGE_AT], tb: b[TB_AT], probe: b[PROBE_AT] };
    let ok = u32::from_le_bytes([b[CRC_AT], b[CRC_AT + 1], b[CRC_AT + 2], b[CRC_AT + 3]])
        == crc(&b[..CRC_AT])
        && info.valid()
        && words(b).all(word_ok);
    if ok { Ok(info) } else { Err(Stale::Lost) }
}

/// The 300 column words of a record (valid after `decode`).
pub fn words(b: &[u8; CLUSTER]) -> impl Iterator<Item = u16> + '_ {
    b[WORDS_AT..CRC_AT].as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes([p[0], p[1]]))
}

/// CRC-32 of the 600 word bytes of a record (console REF?: the trace stored, scales excluded).
pub fn words_crc(b: &[u8; CLUSTER]) -> u32 {
    crc(&b[WORDS_AT..CRC_AT])
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::spans::EMPTY;

    use std::vec::Vec;

    fn info() -> Info {
        Info { source: 1, range: RANGE_MIN + 3, tb: 15, probe: 1 }
    }

    fn spans() -> Vec<Span> {
        (0..COLS)
            .map(|c| {
                if c % 7 == 0 {
                    EMPTY
                } else {
                    Span { top: (c % 100) as i8, bottom: (c % 100) as i8 - 100 }
                }
            })
            .collect()
    }

    #[test]
    fn word_layout() {
        assert_eq!(word(EMPTY), EMPTY_RECORD_WORD);
        assert_eq!(word(Span { top: 0, bottom: 0 }), 0x8080);
        assert_eq!(word(Span { top: 99, bottom: -100 }), (227 << 8) | 28);
        for y in -128..=127 {
            assert!(!word_hit(EMPTY_RECORD_WORD, y), "EMPTY never hits");
        }
        assert!(word_hit(0x8080, 0) && !word_hit(0x8080, 1) && !word_hit(0x8080, -1));
        // rows no signed byte holds: 0 +- 256 is not row 0
        assert!(!word_hit(0x8080, 256) && !word_hit(0x8080, -256));
        // the record word converts to the signed span word of the layer: the same hit for every row and span
        assert_eq!(port_word(EMPTY_RECORD_WORD), crate::spans::EMPTY_WORD);
        for (top, bottom) in [(0i8, 0i8), (99, -100), (5, -3), (-100, -100), (99, 99)] {
            let s = Span { top, bottom };
            assert_eq!(port_word(word(s)), s.port_word(), "top {top} bottom {bottom}");
        }
    }

    #[test]
    fn record_round_trip() {
        let mut b = [0u8; CLUSTER];
        let s = spans();
        assert!(encode(&info(), &s, &mut b));
        assert_eq!(decode(&b), Some(info()));
        assert!(words(&b).eq(s.iter().map(|&x| word(x))));
        assert!(b[RECORD_LEN..].iter().all(|&x| x == 0xFF));
        assert_eq!(words_crc(&b), crate::crc::crc32(0, &b[WORDS_AT..CRC_AT]));
        // short span list: the rest EMPTY
        assert!(encode(&info(), &s[..10], &mut b));
        assert!(words(&b).skip(10).all(|w| w == EMPTY_RECORD_WORD));
    }

    #[test]
    fn record_rejects() {
        let mut good = [0u8; CLUSTER];
        assert!(encode(&info(), &spans(), &mut good));
        assert_eq!(decode(&[0u8; CLUSTER]), None, "zero cluster");
        assert_eq!(decode(&[0xFFu8; CLUSTER]), None, "erased cluster");
        let resealed = |f: &dyn Fn(&mut [u8; CLUSTER])| {
            let mut b = good;
            f(&mut b);
            let c = crc(&b[..CRC_AT]);
            b[CRC_AT..RECORD_LEN].copy_from_slice(&c.to_le_bytes());
            decode(&b)
        };
        assert_eq!(resealed(&|b| b[0] = b'X'), None, "magic");
        assert_eq!(resealed(&|b| b[4] = 2), None, "version");
        assert_eq!(resealed(&|b| b[SOURCE_AT] = 2), None, "source");
        assert_eq!(resealed(&|b| b[RANGE_AT] = RANGE_MIN - 1), None, "range low");
        assert_eq!(resealed(&|b| b[RANGE_AT] = RANGE_MAX + 1), None, "range high");
        assert_eq!(resealed(&|b| b[TB_AT] = crate::acq::TIMEBASES as u8), None, "timebase");
        assert_eq!(resealed(&|b| b[PROBE_AT] = 6), None, "probe");
        // a word below the plot (bottom -101), above it (top 100), upside down (bottom > top, not EMPTY)
        for bad in [(27u16 << 8) | 27, (228 << 8) | 100, (100 << 8) | 101] {
            assert_eq!(
                resealed(&|b| b[WORDS_AT + 20..WORDS_AT + 22].copy_from_slice(&bad.to_le_bytes())),
                None,
                "word {bad:04x}"
            );
        }
        assert_eq!(resealed(&|_| {}), Some(info()), "resealing alone keeps it valid");
        let mut b = good;
        b[WORDS_AT + 5] ^= 1;
        assert_eq!(decode(&b), None, "CRC");
        // the reason: no magic = never saved, magic + another version, magic + version + any failure = lost
        assert_eq!(classify(&[0u8; CLUSTER]), Err(Stale::Empty));
        assert_eq!(classify(&[0xFFu8; CLUSTER]), Err(Stale::Empty));
        let mut b = good;
        b[4] = 2;
        assert_eq!(classify(&b), Err(Stale::OtherFormat));
        b = good;
        b[WORDS_AT + 5] ^= 1;
        assert_eq!(classify(&b), Err(Stale::Lost));
        b[SOURCE_AT] = 2;
        assert_eq!(classify(&b), Err(Stale::Lost));
        assert_eq!(classify(&good), Ok(info()));
    }

    #[test]
    fn encode_refuses_what_decode_would_reject_and_leaves_the_cluster() {
        let mut b = [0x5Au8; CLUSTER];
        assert!(!encode(&Info { tb: 200, ..info() }, &spans(), &mut b));
        assert!(!encode(&info(), &[Span { top: 100, bottom: 0 }], &mut b));
        assert_eq!(b, [0x5Au8; CLUSTER]);
    }
}
