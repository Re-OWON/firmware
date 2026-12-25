//! The host side of the SCREENSHOT stream (fpgamap glass::shot_stream): the decoders of the P /
//! end / abort
//! lines and the `Collector` that checks a whole stream (rows, payload sum).

use crate::{Tally, abort_words, end_words, hex_value, parse_dec3, trim_end};
use alloc::{vec, vec::Vec};
use fpgamap::glass::readback::PIXELS;
use fpgamap::glass::shot_stream::{Abort, End, PAIR};
use fpgamap::glass::{HEIGHT, WIDTH};

/// Length of the `P yyy ` prefix.
const PREFIX: usize = 6;

/// Decode a P line (CR / LF optional) into the colours of its row; returns y, None = not a
/// well-formed P line (the
/// runs must add up to exactly WIDTH).
pub fn decode_row(line: &[u8], out: &mut [u16; WIDTH]) -> Option<usize> {
    let line = trim_end(line);
    if line.len() < PREFIX + PAIR
        || !line.starts_with(b"P ")
        || line[5] != b' '
        || !(line.len() - PREFIX).is_multiple_of(PAIR)
    {
        return None;
    }
    let y = parse_dec3(&line[2..5]).filter(|&y| y < HEIGHT)?;
    let mut x = 0;
    for p in line[PREFIX..].as_chunks::<PAIR>().0 {
        let mut v = 0u32;
        for &d in p {
            v = v << 4 | u32::from(hex_value(d)?);
        }
        let (colour, run) = ((v >> 8) as u16, (v & 0xff) as usize);
        if run == 0 || x + run > WIDTH {
            return None;
        }
        out[x..x + run].fill(colour);
        x += run;
    }
    (x == WIDTH).then_some(y)
}

/// The sum contribution of one P line: its payload digit values; 0 for any other line.
pub fn line_sum(line: &[u8]) -> u32 {
    let line = trim_end(line);
    if !line.starts_with(b"P ") || line.len() <= PREFIX {
        return 0;
    }
    line[PREFIX..].iter().filter_map(|&d| hex_value(d)).map(u32::from).fold(0u32, u32::wrapping_add)
}

/// Parse an end line; None = not a well-formed end line.
pub fn parse_end(line: &[u8]) -> Option<End> {
    let (mut w, rows, sum) = end_words(line, b"SHOT")?;
    w.next().is_none().then_some(End { rows, sum })
}

/// Parse an abort line; returns its row and reason.
pub fn parse_abort(line: &[u8]) -> Option<(u32, Abort)> {
    let (mut w, row) = abort_words(line, b"SHOT")?;
    let name = w.next()?;
    let why = [Abort::Host, Abort::Ready].into_iter().find(|a| a.name() == name)?;
    w.next().is_none().then_some((row, why))
}

/// Why a collected stream is not a whole picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No end line (stream ended).
    NoEnd,
    /// The fw sent `SHOT abort <row> <why>`.
    Abort(u32, Abort),
    /// Distinct P rows received, the end line's row count, malformed P lines.
    Rows { rows: u32, end_rows: u32, bad: u32 },
    /// The payload sum differs from the end line's.
    Sum { got: u32, want: u32 },
}

/// Host side of a stream: feed it every received line; the picture (RGB565, row-major) and the end
/// line collect
/// here.
pub struct Collector {
    pub pixels: Vec<u16>,
    pub end: Option<End>,
    pub abort: Option<(u32, Abort)>,
    tally: Tally,
}

impl Default for Collector {
    fn default() -> Self {
        Collector::new()
    }
}

impl Collector {
    pub fn new() -> Collector {
        Collector { pixels: vec![0; PIXELS], end: None, abort: None, tally: Tally::new() }
    }

    /// One received line; true = the stream ended (end or abort line).
    pub fn line(&mut self, line: &[u8]) -> bool {
        let t = trim_end(line);
        if t.starts_with(b"P ") {
            let mut row = [0u16; WIDTH];
            match decode_row(t, &mut row) {
                Some(y) => {
                    self.pixels[y * WIDTH..(y + 1) * WIDTH].copy_from_slice(&row);
                    self.tally.seen(y);
                }
                None => self.tally.bad += 1,
            }
            self.tally.add_sum(line_sum(t));
            false
        } else if let Some(e) = parse_end(t) {
            self.end = Some(e);
            true
        } else if let Some(a) = parse_abort(t) {
            self.abort = Some(a);
            true
        } else {
            false // another reply: not part of the stream
        }
    }

    /// The end line when the stream is whole: every row once, well formed, the sum equal.
    pub fn verdict(&self) -> Result<End, Error> {
        if let Some((row, why)) = self.abort {
            return Err(Error::Abort(row, why));
        }
        let end = self.end.ok_or(Error::NoEnd)?;
        let rows = self.tally.distinct();
        if rows != HEIGHT as u32 || end.rows != rows || self.tally.bad != 0 {
            return Err(Error::Rows { rows, end_rows: end.rows, bad: self.tally.bad });
        }
        if self.tally.sum != end.sum {
            return Err(Error::Sum { got: self.tally.sum, want: end.sum });
        }
        Ok(end)
    }
}
