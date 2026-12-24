//! Line framing shared by the two console dumps (`frame_dump` FRAME?, `shot_stream` SCREENSHOT): the hex digits, the CR LF
//! line writer without core::fmt (the fw handlers stay small, their code in slow flash), the `<head> end rows <n> sum <hex>`
//! and `<head> abort <row>` lines, and, for the host collectors only (feature `host-collect`, never in the fw), the
//! number / word parsers and the row tally. The payload formats stay in the two modules.

use crate::glass::shot_stream::Abort;

/// Bytes of the end / abort line buffer.
pub const END_MAX: usize = 80;

pub(crate) const HEX: &[u8; 16] = b"0123456789abcdef";

pub(crate) fn dec3(out: &mut [u8], v: usize) {
    out[0] = b'0' + (v / 100 % 10) as u8;
    out[1] = b'0' + (v / 10 % 10) as u8;
    out[2] = b'0' + (v % 10) as u8;
}

/// Line writer into an end / abort line buffer.
pub(crate) struct Out<'a> {
    pub(crate) out: &'a mut [u8; END_MAX],
    pub(crate) len: usize,
}

impl<'a> Out<'a> {
    pub(crate) fn new(out: &'a mut [u8; END_MAX]) -> Self {
        Out { out, len: 0 }
    }

    pub(crate) fn bytes(&mut self, b: &[u8]) {
        let end = (self.len + b.len()).min(END_MAX);
        self.out[self.len..end].copy_from_slice(&b[..end - self.len]);
        self.len = end;
    }

    pub(crate) fn num(&mut self, mut v: u32, radix: u32) {
        let mut d = [0u8; 10];
        let mut i = d.len();
        loop {
            i -= 1;
            d[i] = HEX[(v % radix) as usize];
            v /= radix;
            if v == 0 {
                break;
            }
        }
        self.bytes(&d[i..]);
    }

    /// `<head> end rows <rows> sum <sum hex>`, the start of both end lines.
    pub(crate) fn end_start(&mut self, head: &[u8], rows: u32, sum: u32) {
        self.bytes(head);
        self.bytes(b" end rows ");
        self.num(rows, 10);
        self.bytes(b" sum ");
        self.num(sum, 16);
    }

    /// CR LF; the line length.
    pub(crate) fn finish(&mut self) -> usize {
        self.bytes(b"\r\n");
        self.len
    }
}

/// A console dump that ended before its end line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutDump {
    /// FRAME?: the F row being sent when the host stopped taking bytes.
    Frame { row: usize },
    /// SCREENSHOT: the P row being sent, and why.
    Shot { row: usize, why: Abort },
}

impl CutDump {
    /// `FRAME abort <row>` or `SHOT abort <row> <why>` + CR LF into `out`; returns its length.
    #[inline(never)]
    pub fn abort_line(self, out: &mut [u8; END_MAX]) -> usize {
        let (head, row, why): (&[u8], _, _) = match self {
            CutDump::Frame { row } => (b"FRAME", row, None),
            CutDump::Shot { row, why } => (b"SHOT", row, Some(why.name())),
        };
        let mut o = Out::new(out);
        o.bytes(head);
        o.bytes(b" abort ");
        o.num(row as u32, 10);
        if let Some(why) = why {
            o.bytes(b" ");
            o.bytes(why);
        }
        o.finish()
    }
}

#[cfg(any(test, feature = "host-collect"))]
pub(crate) use collect::*;

/// Host side of the framing: the parsers of the lines above and the tally the two collectors share.
#[cfg(any(test, feature = "host-collect"))]
mod collect {
    use crate::glass::HEIGHT;

    pub(crate) fn hex_value(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }

    pub(crate) fn trim_end(line: &[u8]) -> &[u8] {
        let mut n = line.len();
        while n > 0 && matches!(line[n - 1], b'\r' | b'\n') {
            n -= 1;
        }
        &line[..n]
    }

    pub(crate) fn parse_dec3(b: &[u8]) -> Option<usize> {
        if b.len() != 3 || !b.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(b.iter().fold(0, |a, &d| a * 10 + (d - b'0') as usize))
    }

    pub(crate) fn parse_num(b: &[u8], radix: u32) -> Option<u32> {
        u32::from_str_radix(core::str::from_utf8(b).ok()?, radix).ok()
    }

    /// An end line `<head> end rows <rows> sum <sum hex> ...`: (the words after the sum, rows, sum); None = not that line.
    pub(crate) fn end_words<'a>(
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
    pub(crate) fn abort_words<'a>(
        line: &'a [u8],
        head: &[u8],
    ) -> Option<(impl Iterator<Item = &'a [u8]>, u32)> {
        let mut w =
            trim_end(line).strip_prefix(head)?.strip_prefix(b" abort ")?.split(|&b| b == b' ');
        let row = parse_num(w.next()?, 10)?;
        Some((w, row))
    }

    /// What both collectors count: the distinct rows seen, the payload sum, the malformed lines.
    pub(crate) struct Tally {
        rows: [bool; HEIGHT],
        pub(crate) sum: u32,
        pub(crate) bad: u32,
    }

    impl Tally {
        pub(crate) const fn new() -> Tally {
            Tally { rows: [false; HEIGHT], sum: 0, bad: 0 }
        }

        pub(crate) fn seen(&mut self, y: usize) {
            self.rows[y] = true;
        }

        pub(crate) fn distinct(&self) -> u32 {
            self.rows.iter().filter(|&&r| r).count() as u32
        }

        pub(crate) fn add_sum(&mut self, line_sum: u32) {
            self.sum = self.sum.wrapping_add(line_sum);
        }
    }
}
