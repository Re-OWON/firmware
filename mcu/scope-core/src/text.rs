//! The text buffer and the digit writer every readout and export row formats through.
use core::fmt::Write;

/// Fixed text buffer of `N` bytes for one readout line; a piece that does not fit is dropped whole
/// (Err).
#[derive(Clone, Copy)]
pub struct Text<const N: usize> {
    buf: [u8; N],
    len: usize,
}

/// The readout line buffer (24 bytes); `Text32` for the FFT title.
pub type Text24 = Text<24>;
pub type Text32 = Text<32>;

impl<const N: usize> Text<N> {
    pub const fn new() -> Text<N> {
        Text { buf: [0; N], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Write for Text<N> {
    // Always inline, down to one `append` call: as symbols of their own the trait functions would
    // be placed in slow flash (their `core::fmt` path matches the cold section of fw/memory.x), and
    // the readouts write per character.
    #[inline(always)]
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        append(&mut self.buf, &mut self.len, s)
    }

    /// As the default `write_char` (one `write_str` of the UTF-8 bytes), spelled out so it inlines
    /// with `write_str`.
    #[inline(always)]
    fn write_char(&mut self, c: char) -> core::fmt::Result {
        self.write_str(c.encode_utf8(&mut [0; 4]))
    }
}

/// `Text::write_str` for every buffer size: one copy of the code, not one per call site.
#[inline(never)]
fn append(buf: &mut [u8], len: &mut usize, s: &str) -> core::fmt::Result {
    let end = *len + s.len();
    let free = buf.get_mut(*len..end).ok_or(core::fmt::Error)?;
    free.copy_from_slice(s.as_bytes());
    *len = end;
    Ok(())
}

/// `v` in decimal, left-padded with zeros to at least `width` digits; digits by `write_char`, no
/// `core::fmt::write` (of the statsband2 review: the formatting machinery and u128 `Display` live
/// in slow flash).
pub fn write_dec<W: Write>(w: &mut W, v: u64, width: usize) -> core::fmt::Result {
    let mut digits = [0u8; 20]; // u64::MAX has 20 digits, least significant first
    let (mut rest, mut n) = (v, 0);
    loop {
        digits[n] = (rest % 10) as u8;
        rest /= 10;
        n += 1;
        if rest == 0 {
            break;
        }
    }
    for _ in n..width {
        w.write_char('0')?;
    }
    digits[..n].iter().rev().try_for_each(|&d| w.write_char((b'0' + d) as char))
}

/// `-`? `a` / 10^`decimals` with exactly `decimals` digits after the point ("1.234", "-6.0"; 0
/// decimals: "9999.0").
pub fn fixed<W: Write>(w: &mut W, neg: bool, a: u64, decimals: u32) -> core::fmt::Result {
    if neg {
        w.write_char('-')?;
    }
    let p = 10u64.pow(decimals);
    write_dec(w, a / p, 0)?;
    w.write_char('.')?;
    write_dec(w, a % p, decimals as usize)
}
