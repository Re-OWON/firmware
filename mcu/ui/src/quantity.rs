//! The status-cell values of the main screen: a number and its unit, kept apart from the format on
//! (the chrome draws them in two sizes).

/// A status-cell value as the formatter made it: the number (sign, digits, point) and the SI prefix
/// + unit apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantity<'a> {
    pub number: &'a str,
    pub unit: &'a str,
}

/// The text of a `Quantity` and the length of its number part.
pub struct QuantityBuf {
    text: crate::text::Text24,
    split: u8,
}

impl QuantityBuf {
    pub const fn new() -> QuantityBuf {
        QuantityBuf { text: crate::text::Text24::new(), split: 0 }
    }

    /// The number and the prefix + unit, apart.
    pub fn view(&self) -> Quantity<'_> {
        let (number, unit) = self.text.as_str().split_at(usize::from(self.split));
        Quantity { number, unit }
    }
}

impl Default for QuantityBuf {
    fn default() -> Self {
        QuantityBuf::new()
    }
}

/// A live() chrome text (rate, V/div scale, trigger level, Math scale): the prefix table is the
/// look's `main_chrome::CHROME_PREFIX` ("250kSa/s"). 3 digits truncated, kilo group allowed (not
/// for seconds, see `chrome`). A zero value prints as the look's `CHROME_ZERO`.
pub fn chrome3(
    w: &mut crate::text::Text24,
    v: i64,
    base_exp: i32,
    unit: &str,
) -> core::fmt::Result {
    chrome(w, v, base_exp, unit, 3).map(drop)
}

/// `chrome` with 4 significant digits: the live trigger delay ("0.000s" / "500.0μs").
pub(crate) fn look_eng4(
    w: &mut crate::text::Text24,
    v: i64,
    base_exp: i32,
    unit: &str,
) -> core::fmt::Result {
    chrome(w, v, base_exp, unit, 4).map(drop)
}

/// `v` x 10^`base_exp` `unit` truncated to `digits` with the look's prefix table and zero text
/// (`main_chrome::CHROME_PREFIX`, `CHROME_ZERO`); the kilo group is allowed, except for seconds
/// (hi 0). Returns the length of the number part (the text before the prefix).
fn chrome(
    w: &mut crate::text::Text24,
    v: i64,
    base_exp: i32,
    unit: &str,
    digits: u8,
) -> Result<usize, core::fmt::Error> {
    use crate::text::{SiStyle, si_number};
    use core::fmt::Write;
    use fpgamap::numfmt::Cut;
    let cut =
        Cut { digits, round: false, full_int: None, lo: -4, hi: if unit == "s" { 0 } else { 3 } };
    let prefix = si_number(
        w,
        v,
        base_exp,
        &SiStyle {
            cut,
            prefix: &crate::main_chrome::CHROME_PREFIX,
            zero: crate::main_chrome::CHROME_ZERO,
        },
    )?;
    let number_len = w.as_str().len();
    w.write_str(prefix)?;
    w.write_str(unit)?;
    Ok(number_len)
}

/// `chrome` into a status-cell value: the length of the number part is kept with the text.
pub(crate) fn chrome_quantity(
    q: &mut QuantityBuf,
    v: i64,
    base_exp: i32,
    unit: &str,
    digits: u8,
) -> core::fmt::Result {
    q.split = chrome(&mut q.text, v, base_exp, unit, digits)? as u8;
    Ok(())
}

/// `timebase_text` into a status-cell value: the number is the digits and point the label starts
/// with.
pub(crate) fn timebase_quantity(q: &mut QuantityBuf, label: &str) -> core::fmt::Result {
    // the micro swap leaves the number's bytes as they are
    q.split =
        label.bytes().position(|b| !(b.is_ascii_digit() || b == b'.')).unwrap_or(label.len()) as u8;
    timebase_text(&mut q.text, label)
}

/// The time/div label of the look: `label` (`fpgamap::acq::TB_LABEL`, "500us") with its micro "u"
/// written as the look's micro (`main_chrome::CHROME_PREFIX`: "500μs"). Plain writes, no write!
/// (core::fmt::write sits in slow flash).
pub(crate) fn timebase_text<W: core::fmt::Write>(w: &mut W, label: &str) -> core::fmt::Result {
    let micro = crate::main_chrome::CHROME_PREFIX[2];
    let mut start = 0;
    for (i, b) in label.bytes().enumerate() {
        if b == b'u' {
            w.write_str(&label[start..i])?;
            w.write_str(micro)?;
            start = i + 1;
        }
    }
    w.write_str(&label[start..])
}
