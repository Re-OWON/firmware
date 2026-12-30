//! The text buffer and the digit writer every readout and export row formats through.
use core::fmt::Write;

mod cold;
pub use cold::rounded;

/// Fixed text buffer of `N` bytes for one readout line; a piece that does not fit is dropped whole
/// (Err).
#[derive(Clone, Copy)]
pub struct Text<const N: usize>(Buf<[u8; N]>);

/// The parts of a `Text`: `&mut Buf<[u8]>` is any `Text`, whatever its size (one pointer and the
/// size, so `append` takes four words, all in registers).
#[derive(Clone, Copy)]
struct Buf<B: ?Sized> {
    len: u8,
    bytes: B,
}

/// The readout line buffer (24 bytes); `Text32` for the FFT title.
pub type Text24 = Text<24>;
pub type Text32 = Text<32>;

impl<const N: usize> Text<N> {
    pub const fn new() -> Text<N> {
        const { assert!(N <= u8::MAX as usize, "Text::len is a u8") };
        Text(Buf { len: 0, bytes: [0; N] })
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0.bytes[..usize::from(self.0.len)]).unwrap_or("")
    }
}

/// The result of a write into a `Text`: `Err` = the piece did not fit and was dropped whole.
pub trait CutText {
    /// Ignores a cut text by design: the line shows what fitted (a readout cannot report it).
    fn ignore_cut(self);
}

impl CutText for core::fmt::Result {
    #[inline(always)]
    fn ignore_cut(self) {}
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Write for Text<N> {
    // Always inline, down to one `append` call: as symbols of their own the trait functions would
    // be placed in slow flash (their `core::fmt` path matches the cold list of mcu/README.md), and
    // the readouts write per character.
    #[inline(always)]
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        append(&mut self.0, s)
    }

    /// As the default `write_char`: one `write_str` of the UTF8 bytes.
    #[inline(always)]
    fn write_char(&mut self, c: char) -> core::fmt::Result {
        append_char(&mut self.0, c)
    }
}

/// `Text::write_str` for every buffer size: one copy of the code, not one per call site.
#[inline(never)]
fn append(buf: &mut Buf<[u8]>, s: &str) -> core::fmt::Result {
    let (from, end) = (usize::from(buf.len), usize::from(buf.len) + s.len());
    let free = buf.bytes.get_mut(from..end).ok_or(core::fmt::Error)?;
    free.copy_from_slice(s.as_bytes());
    buf.len = end as u8; // end <= buf.bytes.len() <= 255 (`Text::new`)
    Ok(())
}

/// `Text::write_char` for every buffer size, one copy as `append`.
#[inline(never)]
fn append_char(buf: &mut Buf<[u8]>, c: char) -> core::fmt::Result {
    append(buf, c.encode_utf8(&mut [0; 4]))
}

/// `v` in decimal, left-padded with zeros to at least `width` digits (at most 20, the digits of
/// `u64::MAX`), written as one piece; no `core::fmt::write` (the formatting machinery and u128
/// `Display` live in slow flash).
#[inline(never)]
pub fn write_dec<W: Write>(w: &mut W, v: u64, width: usize) -> core::fmt::Result {
    w.write_str(digits(&mut [b'0'; 20], v, width))
}

/// The digits of `write_dec` in `buf` (all `'0'`): one copy of the code for every writer.
#[inline(never)]
fn digits(buf: &mut [u8; 20], v: u64, width: usize) -> &str {
    let (mut rest, mut from) = (v, buf.len());
    // soft u64 divisions only for the digits above u32::MAX, the rest in u32
    while rest > u64::from(u32::MAX) {
        from -= 1;
        buf[from] = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
    let mut small = rest as u32;
    loop {
        from -= 1;
        buf[from] = b'0' + (small % 10) as u8;
        small /= 10;
        if small == 0 {
            break;
        }
    }
    let from = from.min(buf.len().saturating_sub(width));
    core::str::from_utf8(&buf[from..]).unwrap_or("")
}

/// `v` in upper-case hex with at least `min` digits (at most 8); no `core::fmt::write`.
pub fn hex<W: Write>(w: &mut W, v: u32, min: u32) -> core::fmt::Result {
    let mut d = 1;
    while d < 8 && v >> (4 * d) != 0 {
        d += 1;
    }
    for i in (0..d.max(min)).rev() {
        w.write_char(b"0123456789ABCDEF"[((v >> (4 * i)) & 15) as usize] as char)?;
    }
    Ok(())
}

/// `{}` of a signed number with the digits of `write_dec`, without the i32 `Display` of `core`.
pub struct Signed(pub i32);

impl core::fmt::Display for Signed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 < 0 {
            f.write_str("-")?;
        }
        f.write_str(digits(&mut [b'0'; 20], self.0.unsigned_abs().into(), 0))
    }
}

/// `text` before and from byte `at`; the whole text and "" where `at` is no character boundary of
/// it. The one place where a text is cut: a cut that can panic links the panic text of `core::str`.
pub fn split(text: &str, at: usize) -> (&str, &str) {
    text.split_at_checked(at).unwrap_or((text, ""))
}

/// `-`? `a` / 10^`decimals` with exactly `decimals` digits after the point ("1.234", "-6.0"; 0
/// decimals: "9999.0").
pub fn fixed<W: Write>(w: &mut W, neg: bool, a: u64, decimals: u32) -> core::fmt::Result {
    if neg {
        w.write_char('-')?;
    }
    let p = crate::num::pow10(decimals);
    write_dec(w, a / p, 0)?;
    w.write_char('.')?;
    write_dec(w, a % p, decimals as usize)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    /// What `rounded` does before `fixed` prints the digits: it rounds, prints no point at 0
    /// decimals, and a value that rounds to 0 has no sign. `fixed` does none of the three.
    #[test]
    fn rounded_rounds_and_drops_the_bare_point_and_the_sign_of_zero() {
        let export = |v, scale, dec| {
            let mut s = String::new();
            rounded(&mut s, v, scale, dec).unwrap();
            s
        };
        let label = |neg, a, decimals| {
            let mut s = String::new();
            fixed(&mut s, neg, a, decimals).unwrap();
            s
        };
        // the half away from zero
        assert_eq!([export(1_235, 3, 2), export(-1_235, 3, 2)], ["1.24", "-1.24"]);
        assert_eq!(export(1_234, 3, 2), "1.23");
        // the point at 0 decimals
        assert_eq!([export(1_500, 3, 0), export(-9_999, 0, 0)], ["2", "-9999"]);
        assert_eq!(label(false, 9_999, 0), "9999.0");
        // the sign of a value that rounds to 0
        assert_eq!([export(-4, 3, 2), export(-4, 3, 0), export(-5, 3, 2)], ["0.00", "0", "-0.01"]);
        assert_eq!(label(true, 0, 2), "-0.00");
        // the longest texts fit
        assert_eq!(export(i64::MIN, 0, 0), "-9223372036854775808");
        assert_eq!(export(i64::MIN, 18, 18), "-9.223372036854775808");
    }

    /// A signed number of a reply, the ends of its range too, reads as `{}` of an i32 prints it.
    #[test]
    fn signed_prints_the_digits_of_core() {
        for v in [0, 9, 10, -1, -9, -10, i32::MAX, i32::MIN + 1, i32::MIN] {
            assert_eq!(std::format!("{}", Signed(v)), std::format!("{v}"));
        }
    }

    /// An image id written with `hex` has the digits `{:0w$X}` prints.
    #[test]
    fn hex_prints_the_digits_of_core() {
        for v in [0, 9, 10, 15, 16, 0xFFF, 0x1000, 0xFFFF, 0x1_0000, u32::MAX] {
            for width in [1, 2, 4, 8] {
                let mut s = String::new();
                hex(&mut s, v, width).unwrap();
                assert_eq!(s, std::format!("{v:0w$X}", w = width as usize));
            }
        }
    }

    /// A reply or a file row written with `write_dec` has the digits `{}` and `{:0w$}` print.
    #[test]
    fn write_dec_prints_the_digits_of_core() {
        let max32 = u64::from(u32::MAX);
        for v in [0, 9, 10, 99, 100, max32, max32 + 1, u64::MAX - 1, u64::MAX] {
            for width in [0, 1, 2, 3, 20] {
                let mut s = String::new();
                write_dec(&mut s, v, width).unwrap();
                assert_eq!(s, std::format!("{v:0width$}"));
            }
        }
    }
}
