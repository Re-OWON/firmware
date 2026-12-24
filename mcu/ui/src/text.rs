//! The text buffer and the digit writer every readout formats through.
use core::fmt::Write;
use fpgamap::numfmt::Cut;
pub use fpgamap::text::{Text, Text24, Text32, fixed, write_dec};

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

/// The number of `si` (sign, digits, point; "0" for a bare zero) written to `w`, apart from the
/// prefix and the unit.
/// Returns the prefix that goes between the number and the unit ("" when the value has none);
/// digits by
/// `fpgamap::numfmt::si_split`.
pub fn si_number<W: Write>(
    w: &mut W,
    v: i64,
    base_exp: i32,
    s: &SiStyle,
) -> Result<&'static str, core::fmt::Error> {
    #[cfg(test)]
    eng_count::bump();
    if v == 0 && s.zero == ZeroStyle::Bare {
        w.write_char('0')?;
        return Ok("");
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
    Ok(s.prefix[(group + 4) as usize])
}

/// `v` x 10^`base_exp` `unit` with an SI prefix: `si_number`, the prefix, the unit; no
/// `core::fmt::write`
/// (statsband2).
pub fn si<W: Write>(
    w: &mut W,
    v: i64,
    base_exp: i32,
    unit: &str,
    s: &SiStyle,
) -> core::fmt::Result {
    let prefix = si_number(w, v, base_exp, s)?;
    w.write_str(prefix)?;
    w.write_str(unit)
}

/// `v` x 10^`base_exp` `unit` with 4 significant digits (truncated) and an SI prefix, e.g.
/// (1_500_000, -12, "s") -> "1.500us"; 0 -> "0<unit>". `base_exp` is a multiple of 3 in -12..=0.
pub fn eng<W: Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    si(w, v, base_exp, unit, &ENG)
}

/// The cursor / measure readout style of `eng`: the look's micro.
const ENG: SiStyle = SiStyle {
    cut: Cut { digits: 4, round: false, full_int: Some(3), lo: -4, hi: 3 },
    prefix: &PREFIX_READOUT,
    zero: ZeroStyle::Bare,
};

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
