//! The host side of the FRAME? dump (fpgamap glass::frame_dump): the decoders of the F / S / end /
//! abort lines
//! and the `Collector` that checks a whole dump (rows, span lines, payload sum).

use crate::{Tally, abort_words, end_words, hex_value, parse_dec3, parse_num, trim_end};
use alloc::{vec, vec::Vec};
use fpgamap::glass::frame_dump::{End, ROW_MAX, SPAN_LINE_COLS, SPAN_LINES, SPAN_MAX};
use fpgamap::glass::{HEIGHT, WIDTH};
use scope_core::spans::{EMPTY, SPAN_COLS, Span};

/// Decode an `F` line (CR / LF optional) into the codes of its row; returns y, None = not a
/// well-formed F line.
pub fn decode_row(line: &[u8], out: &mut [u8; WIDTH]) -> Option<usize> {
    let line = trim_end(line);
    if line.len() != ROW_MAX - 2 || !line.starts_with(b"F ") || line[5] != b' ' {
        return None;
    }
    let y = parse_dec3(&line[2..5]).filter(|&y| y < HEIGHT)?;
    for (o, &d) in out.iter_mut().zip(&line[6..]) {
        *o = hex_value(d)?;
    }
    Some(y)
}

/// Decode an `S` line into `spans` (`S 1` / `S 2`: lanes 0 / 1) or `lane2` (`S 3`: span lane 2);
/// returns
/// (lane 0..=2, col0), None = not a well-formed S line (spans and lane2 untouched).
pub fn decode_span_line(
    line: &[u8],
    spans: &mut [[Span; SPAN_COLS]; 2],
    lane2: &mut [Span; SPAN_COLS],
) -> Option<(usize, usize)> {
    let line = trim_end(line);
    if line.len() != SPAN_MAX - 2 || !line.starts_with(b"S ") || line[3] != b' ' || line[7] != b' '
    {
        return None;
    }
    let ch = match line[2] {
        b'1' => 0,
        b'2' => 1,
        b'3' => 2,
        _ => return None,
    };
    let col0 = parse_dec3(&line[4..7])
        .filter(|c| c % SPAN_LINE_COLS == 0 && c + SPAN_LINE_COLS <= SPAN_COLS)?;
    let mut got = [Span { top: 0, bottom: 0 }; SPAN_LINE_COLS];
    for (k, g) in got.iter_mut().enumerate() {
        let d = &line[8 + 4 * k..12 + 4 * k];
        let byte = |i: usize| Some(hex_value(d[i])? << 4 | hex_value(d[i + 1])?);
        *g = Span { top: byte(0)? as i8, bottom: byte(2)? as i8 };
    }
    let lane = if ch == 2 { lane2 } else { &mut spans[ch] };
    lane[col0..col0 + SPAN_LINE_COLS].copy_from_slice(&got);
    Some((ch, col0))
}

/// The sum contribution of one F or S line: F = its payload nibbles, S = its payload bytes; 0 for
/// any other line. The text side of the sums
/// `frame_dump::row` and `lane_line` return.
pub fn line_sum(line: &[u8]) -> u32 {
    let line = trim_end(line);
    if line.starts_with(b"F ") && line.len() > 6 {
        line[6..].iter().filter_map(|&d| hex_value(d)).map(u32::from).fold(0u32, u32::wrapping_add)
    } else if line.starts_with(b"S ") && line.len() > 8 {
        line[8..]
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|p| Some(hex_value(p[0])? << 4 | hex_value(p[1])?))
            .map(u32::from)
            .fold(0u32, u32::wrapping_add)
    } else {
        0
    }
}

/// Parse an end line; None = not a well-formed end line.
pub fn parse_end(line: &[u8]) -> Option<End> {
    let (mut w, rows, sum) = end_words(line, b"FRAME")?;
    (w.next()? == b"progress").then_some(())?;
    let progress = match w.next()? {
        b"-" => None,
        p => Some(parse_num(p, 10).filter(|&p| p <= 100)? as u8),
    };
    (w.next()? == b"refs").then_some(())?;
    let refs = parse_num(w.next()?, 16).filter(|&m| m < 256)? as u8;
    (w.next()? == b"lanes").then_some(())?;
    let lanes_valid = match w.next()? {
        b"1" => true,
        b"0" => false,
        _ => return None,
    };
    w.next().is_none().then_some(End { rows, sum, progress, refs, lanes_valid })
}

/// Parse an abort line; returns its row.
pub fn parse_abort(line: &[u8]) -> Option<u32> {
    let (mut w, row) = abort_words(line, b"FRAME")?;
    w.next().is_none().then_some(row)
}

/// Why a collected dump is not a whole picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No end line (stream ended).
    NoEnd,
    /// The fw sent `FRAME abort <row>`.
    Abort(u32),
    /// Distinct F rows / S lines received, the end line's row count, malformed F or S lines.
    Rows { rows: u32, span_lines: u32, end_rows: u32, bad: u32 },
    /// The payload sum differs from the end line's.
    Sum { got: u32, want: u32 },
    /// The end line says `lanes 0`: the fw sent the S lines while a run filled them, they are
    /// partial (fpgamap glass::frame_dump head comment: take FRAME? again).
    PartialLanes,
}

/// Host side of a dump: feed it every received line; the picture, spans and end line collect here.
pub struct Collector {
    /// The overlay code (0..=15) of every pixel, `codes[y][x]`; the key (0) until received.
    pub codes: Vec<[u8; WIDTH]>,
    pub spans: [[Span; SPAN_COLS]; 2],
    /// Span lane 2 (`S 3` lines); EMPTY until received.
    pub lane2: [Span; SPAN_COLS],
    pub end: Option<End>,
    pub abort: Option<u32>,
    tally: Tally,
    span_seen: [[bool; SPAN_LINES]; 3],
}

impl Collector {
    pub fn new() -> Collector {
        Collector {
            codes: vec![[0; WIDTH]; HEIGHT],
            spans: [[EMPTY; SPAN_COLS]; 2],
            lane2: [EMPTY; SPAN_COLS],
            end: None,
            abort: None,
            tally: Tally::new(),
            span_seen: [[false; SPAN_LINES]; 3],
        }
    }

    /// One received line; true = the dump ended (end or abort line).
    pub fn line(&mut self, line: &[u8]) -> bool {
        let t = trim_end(line);
        if t.starts_with(b"F ") {
            let mut codes = [0u8; WIDTH];
            match decode_row(t, &mut codes) {
                Some(y) => {
                    self.codes[y] = codes;
                    self.tally.seen(y);
                }
                None => self.tally.bad += 1,
            }
        } else if t.starts_with(b"S ") {
            match decode_span_line(t, &mut self.spans, &mut self.lane2) {
                Some((ch, col0)) => self.span_seen[ch][col0 / SPAN_LINE_COLS] = true,
                None => self.tally.bad += 1,
            }
        } else if let Some(e) = parse_end(t) {
            self.end = Some(e);
            return true;
        } else if let Some(r) = parse_abort(t) {
            self.abort = Some(r);
            return true;
        } else {
            return false; // another reply: not part of the dump
        }
        self.tally.add_sum(line_sum(t));
        false
    }

    /// The end line when the dump is whole: every row and all 18 span lines (`S 1`, `S 2`, `S 3`),
    /// well formed, the sum equal, the end line's `lanes` flag 1 (`lanes 0` = partial S lines).
    pub fn verdict(&self) -> Result<End, Error> {
        if let Some(r) = self.abort {
            return Err(Error::Abort(r));
        }
        let end = self.end.ok_or(Error::NoEnd)?;
        let rows = self.tally.distinct();
        let span_lines = self.span_seen.iter().flatten().filter(|&&s| s).count() as u32;
        if rows != HEIGHT as u32
            || end.rows != rows
            || span_lines != 3 * SPAN_LINES as u32
            || self.tally.bad != 0
        {
            return Err(Error::Rows { rows, span_lines, end_rows: end.rows, bad: self.tally.bad });
        }
        if self.tally.sum != end.sum {
            return Err(Error::Sum { got: self.tally.sum, want: end.sum });
        }
        if !end.lanes_valid {
            return Err(Error::PartialLanes);
        }
        Ok(end)
    }
}

impl Default for Collector {
    fn default() -> Self {
        Collector::new()
    }
}

/// FRAME? `S 3` lines (span lane 2).
#[cfg(test)]
mod lane2_line_tests {
    extern crate std;
    use super::*;
    use fpgamap::glass::frame_dump::lane_line;

    #[test]
    fn lane_line_prints_lane_2_as_s_3() {
        let mut l = [EMPTY; SPAN_COLS];
        l[SPAN_LINE_COLS] = Span { top: 0x12, bottom: -2 };
        let mut out = [0u8; SPAN_MAX];
        let sum = lane_line(&l, 2, 1, &mut out);
        assert_eq!(sum, line_sum(&out));
        let line = core::str::from_utf8(&out).unwrap();
        assert!(line.starts_with("S 3 ") && line.ends_with("\r\n"), "{line}");
        assert_eq!(&line[4..16], &std::format!("{SPAN_LINE_COLS:03} 12fe807f"));
        // lanes 0 / 1 differ only in the lane digit
        let mut o2 = [0u8; SPAN_MAX];
        lane_line(&l, 1, 1, &mut o2);
        assert_eq!(&o2[..2], b"S ");
        assert_eq!(o2[2], b'2');
        assert_eq!(&o2[3..], &out[3..]);
    }
}

/// The verdict of a whole dump by its end line's `lanes` flag.
#[cfg(test)]
mod lanes_flag_tests {
    extern crate std;
    use super::*;
    use core::ops::Range;
    use fpgamap::glass::frame_dump::{Dump, send_lines};
    use std::{string::String, vec::Vec};

    /// The fw side of FRAME?: one band of row code 3, the lines kept.
    struct Lines(Vec<String>);
    impl Dump for Lines {
        fn band(&mut self, band: usize) -> Option<Range<usize>> {
            (band == 0).then_some(0..HEIGHT)
        }
        fn code(&self, _x: usize, _y: usize) -> u8 {
            3
        }
        fn put(&mut self, line: &[u8]) -> bool {
            self.0.push(String::from_utf8(line.to_vec()).unwrap());
            true
        }
    }

    fn verdict_of(lanes_valid: bool) -> Result<End, Error> {
        let mut d = Lines(Vec::new());
        let lane = [EMPTY; SPAN_COLS];
        let end = End { rows: 0, sum: 0, progress: None, refs: 0, lanes_valid };
        send_lines(&mut d, [&lane, &lane, &lane], end).unwrap();
        let mut c = Collector::new();
        assert_eq!(d.0.iter().filter(|l| c.line(l.as_bytes())).count(), 1);
        c.verdict()
    }

    #[test]
    fn lanes_1_is_a_whole_dump_and_lanes_0_is_partial() {
        assert!(verdict_of(true).unwrap().lanes_valid);
        assert_eq!(verdict_of(false), Err(Error::PartialLanes));
    }
}
