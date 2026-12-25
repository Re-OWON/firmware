//! The text buffer and the digit writer every readout and export row formats through.
use core::fmt::Write;

/// Fixed text buffer of `N` bytes for one readout line; a piece that does not fit is dropped whole
/// (Err).
#[derive(Clone, Copy)]
pub struct Text<const N: usize> {
    buf: [u8; N],
    len: u8,
}

/// The readout line buffer (24 bytes); `Text32` for the FFT title.
pub type Text24 = Text<24>;
pub type Text32 = Text<32>;

impl<const N: usize> Text<N> {
    pub const fn new() -> Text<N> {
        const { assert!(N <= u8::MAX as usize, "Text::len is a u8") };
        Text { buf: [0; N], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or("")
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
fn append(buf: &mut [u8], len: &mut u8, s: &str) -> core::fmt::Result {
    let (from, end) = (usize::from(*len), usize::from(*len) + s.len());
    let free = buf.get_mut(from..end).ok_or(core::fmt::Error)?;
    free.copy_from_slice(s.as_bytes());
    *len = end as u8; // end <= buf.len() <= 255 (`Text::new`)
    Ok(())
}

/// `v` in decimal, left-padded with zeros to at least `width` digits; digits by `write_char`, no
/// `core::fmt::write` (of the statsband2 review: the formatting machinery and u128 `Display` live
/// in slow flash).
pub fn write_dec<W: Write>(w: &mut W, v: u64, width: usize) -> core::fmt::Result {
    let mut digits = [0u8; 20]; // u64::MAX has 20 digits, least significant first
    let (mut rest, mut n) = (v, 0);
    // soft u64 divisions only for the digits above u32::MAX, the rest in u32
    while rest > u64::from(u32::MAX) {
        digits[n] = (rest % 10) as u8;
        rest /= 10;
        n += 1;
    }
    let mut small = rest as u32;
    loop {
        digits[n] = (small % 10) as u8;
        small /= 10;
        n += 1;
        if small == 0 {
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

/// `v` in units of 10^-`scale` with `dec` decimals (rounded half away from zero, no sign at 0, no
/// point at 0 decimals). Every caller keeps `dec` <= `scale` <= 19: beyond it the divisor is wrong.
/// The writer is `dyn`: one copy for all cold writers (CSV files, SCPI);
/// placed by fw/memory.x in the slow region.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn rounded(w: &mut dyn Write, v: i64, scale: u32, dec: u32) -> core::fmt::Result {
    let div = 10u64.pow(scale - dec);
    let q = (v.unsigned_abs() + div / 2) / div;
    let neg = v < 0 && q != 0;
    let mut t = Text24::new(); // a sign, the 20 digits of a u64 and a point
    if dec > 0 {
        fixed(&mut t, neg, q, dec)?;
    } else {
        if neg {
            t.write_char('-')?;
        }
        write_dec(&mut t, q, 0)?;
    }
    w.write_str(t.as_str())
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
}
