//! The text buffer and the digit writer every readout formats through.
use core::fmt::Write;

/// Fixed text buffer of `N` bytes for one readout line; a piece that does not fit is dropped whole (Err).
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
    // Always inline, down to one `append` call: as symbols of their own the trait functions would be
    // placed in slow flash (their `core::fmt` path matches the cold section of fw/memory.x), and the
    // readouts write per character.
    #[inline(always)]
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        append(&mut self.buf, &mut self.len, s)
    }

    /// As the default `write_char` (one `write_str` of the UTF-8 bytes), spelled out so it inlines with `write_str`.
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

/// `v` in decimal, left-padded with zeros to at least `width` digits; digits by `write_char`, no `core::fmt::write`
/// (of the statsband2 review: the formatting machinery and u128 `Display` live in slow flash).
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

/// Style of an `si` text: the engine's cut, the prefix table (index = group + 4, p .. G) and the zero text.
#[derive(Clone, Copy)]
pub struct SiStyle {
    pub cut: fpgamap::numfmt::Cut,
    pub prefix: &'static [&'static str; 8],
    /// What a value of 0 prints.
    pub zero: ZeroStyle,
}

/// The text of a zero value of an `si` text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ZeroStyle {
    /// "0<unit>" (cursor, FFT readouts).
    Bare,
    /// The engine's zero in the lowest prefix group ("0.00pV", "0.000ps").
    Engine,
    /// The engine's digits in the no-prefix group, written with the table's no-prefix entry (the chrome: "0.00V",
    /// "0.000s", as "1.00V").
    NoPrefix,
}

/// Lower-case prefixes, "" for none (cursor, measure, FFT, segment texts).
pub const PREFIX_LOWER: [&str; 8] = ["p", "n", "u", "m", "", "k", "M", "G"];
/// The prefixes of the readouts on the screen (cursor, measure, segment texts, GEN values): `PREFIX_LOWER` with the
/// look's micro (`main_chrome::CHROME_PREFIX`: "μ"). Text that leaves the screen (the log CSV) keeps
/// `PREFIX_LOWER`.
pub const PREFIX_READOUT: [&str; 8] =
    ["p", "n", crate::main_chrome::CHROME_PREFIX[2], "m", "", "k", "M", "G"];

/// `v` x 10^`base_exp` `unit` with an SI prefix, digits by `fpgamap::numfmt::si_split` (the one digit engine of the
/// screen texts and the SCPI replies); no `core::fmt::write` (statsband2).
pub fn si<W: Write>(
    w: &mut W,
    v: i64,
    base_exp: i32,
    unit: &str,
    s: &SiStyle,
) -> core::fmt::Result {
    #[cfg(test)]
    eng_count::bump();
    if v == 0 && s.zero == ZeroStyle::Bare {
        w.write_char('0')?;
        return w.write_str(unit);
    }
    let n = fpgamap::numfmt::si_split(v, base_exp, s.cut);
    if n.decimals == 0 {
        if n.neg {
            w.write_char('-')?;
        }
        write_dec(w, n.q, 0)?;
    } else {
        fixed(w, n.neg, n.q, n.decimals)?;
    }
    let group = if v == 0 && s.zero == ZeroStyle::NoPrefix { 0 } else { n.group };
    w.write_str(s.prefix[(group + 4) as usize])?;
    w.write_str(unit)
}

/// `-`? `a` / 10^`decimals` with exactly `decimals` digits after the point ("1.234", "-6.0"; 0 decimals: "9999.0").
pub fn fixed<W: Write>(w: &mut W, neg: bool, a: u64, decimals: u32) -> core::fmt::Result {
    if neg {
        w.write_char('-')?;
    }
    let p = 10u64.pow(decimals);
    write_dec(w, a / p, 0)?;
    w.write_char('.')?;
    write_dec(w, a % p, decimals as usize)
}

/// Test-only count of the `si` format calls (cursor `eng`, main_screen `chrome3`/`look_eng4`, fft_label `freq`, `seg_time`) on this thread:
/// Shows a band that hits no text row formats nothing.
#[cfg(test)]
pub(crate) mod eng_count {
    extern crate std;
    use std::cell::Cell;
    std::thread_local! { static CALLS: Cell<usize> = const { Cell::new(0) }; }
    pub fn bump() {
        CALLS.with(|c| c.set(c.get() + 1));
    }
    pub fn reset() {
        CALLS.with(|c| c.set(0));
    }
    pub fn get() -> usize {
        CALLS.with(|c| c.get())
    }
}
