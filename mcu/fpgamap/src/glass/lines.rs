//! Line framing shared by the two console dumps (`frame_dump` FRAME?, `shot_stream` SCREENSHOT):
//! the hex digits, the CR LF line writer without core::fmt (the fw handlers stay small, their code
//! in slow flash), the `<head> end rows <n> sum <hex>` and `<head> abort <row>` lines. The payload
//! formats stay in the two modules; the parsers are the host crate `dump-collect`.

use crate::glass::shot_stream::Abort;

/// Bytes of the end / abort line buffer.
pub const END_MAX: usize = 80;

pub(crate) const HEX: &[u8; 16] = b"0123456789abcdef";

#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
