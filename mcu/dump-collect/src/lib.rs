//! The host side of the two console dumps, `frame` (FRAME?) and `shot` (SCREENSHOT): the decoders
//! of the lines that
//! fpgamap glass::frame_dump and glass::shot_stream write, and a `Collector` each that checks a
//! whole dump. Here: the
//! parsers of the shared line framing (fpgamap glass::lines) and the tally of both collectors.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod frame;
pub mod shot;

use fpgamap::glass::HEIGHT;

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn trim_end(line: &[u8]) -> &[u8] {
    let mut n = line.len();
    while n > 0 && matches!(line[n - 1], b'\r' | b'\n') {
        n -= 1;
    }
    &line[..n]
}

fn parse_dec3(b: &[u8]) -> Option<usize> {
    if b.len() != 3 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(b.iter().fold(0, |a, &d| a * 10 + (d - b'0') as usize))
}

fn parse_num(b: &[u8], radix: u32) -> Option<u32> {
    u32::from_str_radix(core::str::from_utf8(b).ok()?, radix).ok()
}

/// An end line `<head> end rows <rows> sum <sum hex> ...`: (the words after the sum, rows, sum);
/// None = not that line.
fn end_words<'a>(
    line: &'a [u8],
    head: &[u8],
) -> Option<(impl Iterator<Item = &'a [u8]>, u32, u32)> {
    let mut w = trim_end(line).split(|&b| b == b' ');
    for want in [head, b"end", b"rows"] {
        (w.next()? == want).then_some(())?;
    }
    let rows = parse_num(w.next()?, 10)?;
    (w.next()? == b"sum").then_some(())?;
    let sum = parse_num(w.next()?, 16)?;
    Some((w, rows, sum))
}

/// An abort line `<head> abort <row> ...`: (the words after the row, row); None = not that line.
fn abort_words<'a>(line: &'a [u8], head: &[u8]) -> Option<(impl Iterator<Item = &'a [u8]>, u32)> {
    let mut w = trim_end(line).strip_prefix(head)?.strip_prefix(b" abort ")?.split(|&b| b == b' ');
    let row = parse_num(w.next()?, 10)?;
    Some((w, row))
}

/// What both collectors count: the distinct rows seen, the payload sum, the malformed lines.
struct Tally {
    rows: [bool; HEIGHT],
    sum: u32,
    bad: u32,
}

impl Tally {
    const fn new() -> Tally {
        Tally { rows: [false; HEIGHT], sum: 0, bad: 0 }
    }

    fn seen(&mut self, y: usize) {
        self.rows[y] = true;
    }

    fn distinct(&self) -> u32 {
        self.rows.iter().filter(|&&r| r).count() as u32
    }

    fn add_sum(&mut self, line_sum: u32) {
        self.sum = self.sum.wrapping_add(line_sum);
    }
}
