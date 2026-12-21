//! The host side of the FRAME? dump (feature `host-collect`, never in the fw): the decoders of the F / S / end / abort lines
//! and the `Collector` that checks a whole dump (rows, span lines, payload sum).

use super::{End, SPAN_LINES, SPAN_LINE_COLS, ROW_MAX, SPAN_MAX, line_sum};
use crate::glass::lines::{abort_words, end_words, hex_value, parse_dec3, parse_num, trim_end, Tally};
use crate::glass::{FRAME_BYTES, HEIGHT, WIDTH};
use crate::spans::{Span, SPAN_COLS};

/// Decode an `F` line (CR / LF optional) into the codes of its row; returns y, None = not a well-formed F line.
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

/// Decode an `S` line into `spans` (`S 1` / `S 2`: lanes 0 / 1) or `lane2` (`S 3`: span lane 2, caps span3 only); returns
/// (lane 0..=2, col0), None = not a well-formed S line (spans and lane2 untouched).
pub fn decode_span_line(
    line: &[u8],
    spans: &mut [[Span; SPAN_COLS]; 2],
    lane2: &mut [Span; SPAN_COLS],
) -> Option<(usize, usize)> {
    let line = trim_end(line);
    if line.len() != SPAN_MAX - 2 || !line.starts_with(b"S ") || line[3] != b' ' || line[7] != b' ' {
        return None;
    }
    let ch = match line[2] {
        b'1' => 0,
        b'2' => 1,
        b'3' => 2,
        _ => return None,
    };
    let col0 = parse_dec3(&line[4..7]).filter(|c| c % SPAN_LINE_COLS == 0 && c + SPAN_LINE_COLS <= SPAN_COLS)?;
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
}

/// The overlay codes of a whole screen, two pixels per byte in upload order (low nibble = even pixel; the layout of
/// `ui::Image`, which the host renderers convert from / to): 38,400 B, host use only.
pub struct CodeImage {
    bytes: [u8; FRAME_BYTES],
}

impl CodeImage {
    pub const fn new() -> CodeImage {
        CodeImage { bytes: [0; FRAME_BYTES] }
    }

    /// Code (0..=15) of pixel (x, y); the key (0) outside the screen.
    pub fn get(&self, x: usize, y: usize) -> u8 {
        if x >= WIDTH || y >= HEIGHT {
            return 0;
        }
        let p = y * WIDTH + x;
        let b = self.bytes[p / 2];
        if p % 2 == 0 { b & 0x0F } else { b >> 4 }
    }

    /// Out-of-range coordinates are ignored.
    pub fn set(&mut self, x: usize, y: usize, code: u8) {
        if x >= WIDTH || y >= HEIGHT {
            return;
        }
        let p = y * WIDTH + x;
        let code = code & 0x0F;
        let b = &mut self.bytes[p / 2];
        *b = if p % 2 == 0 { (*b & 0xF0) | code } else { (*b & 0x0F) | code << 4 };
    }
}

impl Default for CodeImage {
    fn default() -> Self {
        CodeImage::new()
    }
}

/// Host side of a dump: feed it every received line; the image, spans and end line collect here (38 KB + 1.2 KB:
/// host use only, put it in a Box).
pub struct Collector {
    pub image: CodeImage,
    pub spans: [[Span; SPAN_COLS]; 2],
    /// Span lane 2 (`S 3` lines); EMPTY until received, see `has_lane2`.
    pub lane2: [Span; SPAN_COLS],
    pub end: Option<End>,
    pub abort: Option<u32>,
    tally: Tally,
    span_seen: [[bool; SPAN_LINES]; 3],
}

impl Collector {
    pub fn new() -> Collector {
        Collector {
            image: CodeImage::new(),
            spans: [[crate::spans::EMPTY; SPAN_COLS]; 2],
            lane2: [crate::spans::EMPTY; SPAN_COLS],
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
                    for (x, c) in codes.iter().enumerate() {
                        self.image.set(x, y, *c);
                    }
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

    /// The dump carries span lane 2 (all six `S 3` lines; the fw sends them only with caps span3).
    pub fn has_lane2(&self) -> bool {
        self.span_seen[2].iter().all(|&s| s)
    }

    /// The end line when the dump is whole: every row and the span lines once (lanes 1 and 2, plus all of lane 3 or none
    /// of it: a two-lane image sends no `S 3`), well formed, the sum equal.
    pub fn verdict(&self) -> Result<End, Error> {
        if let Some(r) = self.abort {
            return Err(Error::Abort(r));
        }
        let end = self.end.ok_or(Error::NoEnd)?;
        let rows = self.tally.distinct();
        let span_lines = self.span_seen.iter().flatten().filter(|&&s| s).count() as u32;
        let lane2_lines = self.span_seen[2].iter().filter(|&&s| s).count();
        let lines_ok = span_lines == (2 * SPAN_LINES + lane2_lines) as u32 && (lane2_lines == 0 || self.has_lane2());
        if rows != HEIGHT as u32 || end.rows != rows || !lines_ok || self.tally.bad != 0 {
            return Err(Error::Rows { rows, span_lines, end_rows: end.rows, bad: self.tally.bad });
        }
        if self.tally.sum != end.sum {
            return Err(Error::Sum { got: self.tally.sum, want: end.sum });
        }
        Ok(end)
    }
}

impl Default for Collector {
    fn default() -> Self {
        Collector::new()
    }
}

