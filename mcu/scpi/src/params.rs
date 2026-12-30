//! Program data (IEEE 488.2 7.7) of one message unit: the text after the header, items separated by
//! ','.
//!
//! `Params::parse` checks the syntax of the whole list before a handler runs (a malformed list
//! never executes); handlers then take items in order with the typed accessors and call `done()`
//! before acting (items left over = -108 before any effect); the engine calls `done()` afterwards
//! as the backstop for handlers that do not. Only leading whitespace is trimmed outside items: a
//! definite block's payload may end in whitespace.

use core::cmp::Ordering;

use crate::{Error, keyword_matches};

/// Decimal numeric value `(-1)^neg x mant x 10^exp`, exact: the parameter path has no binary
/// floating point (the f64 soft-float routines it pulled in cost 3.5 KB of flash). Up to 19
/// significant digits (`decimal_value`). Compared by value: 1e1 = 10, -0 = 0.
#[derive(Debug, Clone, Copy)]
pub struct Dec {
    pub neg: bool,
    pub mant: u64,
    pub exp: i32,
}

/// Compares `a x 10^e` with `b` exactly.
pub fn cmp_pow10(mut a: u128, e: i32, mut b: u128) -> Ordering {
    // Scale the side the exponent belongs to; stop once that side is past the other (a 0 never
    // grows).
    let up = e >= 0;
    let (x, y) = if up { (&mut a, &mut b) } else { (&mut b, &mut a) };
    let mut n = e.unsigned_abs();
    while n > 0 && *x != 0 && *x <= *y {
        match x.checked_mul(10) {
            Some(v) => *x = v,
            None => return if up { Ordering::Greater } else { Ordering::Less },
        }
        n -= 1;
    }
    a.cmp(&b)
}

impl Ord for Dec {
    #[inline]
    fn cmp(&self, o: &Dec) -> Ordering {
        self.order(o)
    }
}

impl PartialOrd for Dec {
    #[inline]
    fn partial_cmp(&self, o: &Dec) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl PartialEq for Dec {
    fn eq(&self, o: &Dec) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for Dec {}

/// What a parameter is multiplied by to give counts: `num x 10^pow10 / den`. Without their trailing
/// zeros num and den are the short numbers of a 1-2-5 table and a probe factor (`Dec::ratio`).
#[derive(Debug, Clone, Copy)]
pub struct Scale {
    pub num: u64,
    pub pow10: i32,
    /// Never 0 (0 counts as 1): the callers' V/div table and probe factors have no 0.
    pub den: u64,
}

impl Scale {
    /// The value itself.
    pub const ONE: Scale = Scale::pow10(0);

    /// `10^k`.
    pub const fn pow10(k: i32) -> Scale {
        Scale { num: 1, pow10: k, den: 1 }
    }
}

impl Dec {
    /// The integer `v`.
    pub const fn int(v: i64) -> Dec {
        Dec { neg: v < 0, mant: v.unsigned_abs(), exp: 0 }
    }

    /// `cmp`: exact numeric order (-0 = 0). Inherent, so that the fw links it with the other cold
    /// code.
    fn order(&self, o: &Dec) -> Ordering {
        let sign = |d: &Dec| {
            if d.mant == 0 {
                0
            } else if d.neg {
                -1
            } else {
                1
            }
        };
        let (sa, sb) = (sign(self), sign(o));
        if sa != sb || sa == 0 {
            return sa.cmp(&sb);
        }
        let m = if self.exp >= o.exp {
            cmp_pow10(self.mant.into(), self.exp.saturating_sub(o.exp), o.mant.into())
        } else {
            cmp_pow10(o.mant.into(), o.exp.saturating_sub(self.exp), self.mant.into()).reverse()
        };
        if sa < 0 { m.reverse() } else { m }
    }

    /// `self x scale` rounded half away from zero (488.2 7.7.2.4), saturated to +-`cap` (cap <=
    /// i64::MAX). With num and den taken without their trailing zeros: exact while mant x num <
    /// 2^64 (up to 17 digits for num <= 100; beyond that the last digits of mant are dropped); cap
    /// x den <= 2^64, else the result saturates too early.
    pub fn ratio(self, scale: Scale, cap: u64) -> i64 {
        let mut e = self.exp.saturating_add(scale.pow10);
        let mut num = scale.num;
        while num != 0 && num.is_multiple_of(10) {
            num /= 10;
            e = e.saturating_add(1);
        }
        let mut mant = self.mant;
        let mut n = loop {
            if let Some(product) = mant.checked_mul(num) {
                break product;
            }
            mant /= 10;
            e = e.saturating_add(1);
        };
        // 10^e goes into d or n, whichever has room; n = 0 ends an exponent of any size
        let mut d = scale.den.max(1);
        while e < 0 && n != 0 {
            match d.checked_mul(10) {
                Some(v) => d = v,
                // d x 10 is even, so no half count lies between n / 10 and its integer part
                None => n /= 10,
            }
            e += 1;
        }
        while e > 0 && n != 0 {
            if d.is_multiple_of(10) {
                d /= 10;
            } else if let Some(v) = n.checked_mul(10) {
                n = v;
            } else {
                // n x 10 / d is above 2^64 / d: past the cap
                (n, d) = (cap, 1);
                break;
            }
            e -= 1;
        }
        let rest = n % d;
        let q = (n / d + u64::from(rest >= d - rest)).min(cap);
        if self.neg { -(q as i64) } else { q as i64 }
    }

    /// Decimal exponent of the leading digit plus one (`10^(m-1) <= |v| < 10^m`); i32::MIN for 0.
    pub fn magnitude(self) -> i32 {
        if self.mant == 0 {
            return i32::MIN;
        }
        let mut m = self.mant;
        let mut n = 0;
        while m > 0 {
            m /= 10;
            n += 1;
        }
        self.exp.saturating_add(n)
    }

    /// Exact binary value through core's parser (host tests).
    #[cfg(test)]
    pub fn to_f64(self) -> f64 {
        let t = std::format!("{}{}e{}", if self.neg { "-" } else { "" }, self.mant, self.exp);
        t.parse().unwrap()
    }
}

/// One parameter item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Param<'a> {
    /// Decimal numeric data (7.7.2) with an optional suffix (7.7.3, e.g. "mV"; empty when absent),
    /// or non-decimal numeric data `#H`/`#Q`/`#B` (7.7.4, suffix always empty).
    Number { value: Dec, suffix: &'a str },
    /// Character data (7.7.1): a mnemonic such as `ON`, `MAXimum`, `CH1`.
    Mnemonic(&'a str),
    /// String data (7.7.5) as written, without the outer quotes; a doubled quote inside is still
    /// doubled (`Param::string_into` undoes it).
    Str { raw: &'a [u8], quote: u8 },
    /// Definite-length arbitrary block data (7.7.6): the payload bytes.
    Block(&'a [u8]),
}

impl<'a> Param<'a> {
    /// The string value with doubled quotes collapsed, copied into `buf` (host tests).
    #[cfg(test)]
    pub fn string_into<'b>(&self, buf: &'b mut [u8]) -> Result<&'b str, Error> {
        let Param::Str { raw, quote } = *self else { return Err(Error::DATA_TYPE) };
        let mut n = 0;
        let mut i = 0;
        while i < raw.len() {
            let b = raw[i];
            // A quote inside the raw text is always doubled (parse checked it): keep one, skip the
            // other.
            i += if b == quote { 2 } else { 1 };
            *buf.get_mut(n).ok_or(Error::STRING_DATA)? = b;
            n += 1;
        }
        core::str::from_utf8(&buf[..n]).map_err(|_| Error::STRING_DATA)
    }
}

#[derive(Clone, Copy)]
pub struct Params<'a> {
    rest: &'a [u8],
}

impl<'a> Params<'a> {
    /// Checks the syntax of the whole list (whitespace around items and commas allowed).
    pub fn parse(text: &'a [u8]) -> Result<Self, Error> {
        let text = text.trim_ascii_start();
        let mut rest = text;
        while !rest.is_empty() {
            let (_, _, after) = item(rest)?;
            rest = after;
        }
        Ok(Params { rest: text })
    }

    /// Next item, or None at the end of the list.
    pub fn next_param(&mut self) -> Option<Param<'a>> {
        if self.rest.is_empty() {
            return None;
        }
        self.next_with_text().map(|(p, _)| p)
    }

    /// Next item and its source text (e.g. `4K` for Number { 4, "K" }).
    fn next_with_text(&mut self) -> Option<(Param<'a>, &'a str)> {
        if self.rest.is_empty() {
            return None;
        }
        // parse() already accepted every item.
        let (p, used, after) = item(self.rest).ok()?;
        let text = core::str::from_utf8(&self.rest[..used]).unwrap_or("");
        self.rest = after;
        Some((p, text))
    }

    /// Next item; -109 when the list is exhausted.
    pub fn required(&mut self) -> Result<Param<'a>, Error> {
        self.next_param().ok_or(Error::MISSING_PARAMETER)
    }

    /// Required plain numeric item: a suffix is -138, nothing is taken from it (`LOAD 1k` is not 1
    /// ohm); -104 for another type. Items with a unit use `number_unit` or `scaled`.
    pub fn number(&mut self) -> Result<Dec, Error> {
        self.number_unit("")
    }

    /// Required numeric item that takes the one unit `unit` without a multiplier (`%`, `DIV`;
    /// case-insensitive, whitespace before it allowed) or no suffix; any other suffix = -131. `""`
    /// = no unit (`number`).
    pub fn number_unit(&mut self, unit: &str) -> Result<Dec, Error> {
        match self.required()? {
            Param::Number { value, suffix }
                if suffix.is_empty() || suffix.eq_ignore_ascii_case(unit) =>
            {
                Ok(value)
            }
            Param::Number { .. } if unit.is_empty() => Err(Error::SUFFIX_NOT_ALLOWED),
            Param::Number { .. } => Err(Error::INVALID_SUFFIX),
            _ => Err(Error::DATA_TYPE),
        }
    }

    /// Required numeric item in one of `units` (e.g. `&["V"]`, `&["S"]`, `&["HZ"]`), the suffix's
    /// multiplier applied (IEEE 488.2 7.7.3, case-insensitive: EX PE T G MA K M U N P F A; "MHZ" /
    /// "MOHM" = mega; a bare "A" / "MA" is an ampere, refused unless `units` has it). No suffix =
    /// the base unit; a multiplier without a unit is allowed (`1m`); another unit = -131. -104 for
    /// another type.
    pub fn scaled(&mut self, units: &[&str]) -> Result<Dec, Error> {
        let (value, suffix) = match self.required()? {
            Param::Number { value, suffix } => (value, suffix),
            _ => return Err(Error::DATA_TYPE),
        };
        if suffix.is_empty() {
            return Ok(value);
        }
        let s = suffix.as_bytes();
        let ends = |u: &str| {
            s.len() >= u.len() && s[s.len() - u.len()..].eq_ignore_ascii_case(u.as_bytes())
        };
        let unit_len = units.iter().filter(|u| ends(u)).map(|u| u.len()).max().unwrap_or(0);
        let prefix = suffix.get(..s.len() - unit_len).unwrap_or(suffix);
        let mega_exception = unit_len > 0
            && prefix.eq_ignore_ascii_case("M")
            && (suffix.eq_ignore_ascii_case("MHZ") || suffix.eq_ignore_ascii_case("MOHM"));
        // `A` / `MA` is the ampere (milliampere): a list without it refuses it rather than read
        // atto / mega
        if unit_len == 0
            && !units.is_empty()
            && (prefix.eq_ignore_ascii_case("A") || prefix.eq_ignore_ascii_case("MA"))
        {
            return Err(Error::INVALID_SUFFIX);
        }
        // power-of-ten exponent of each multiplier
        const MULT: [(&str, i8); 12] = [
            ("EX", 18),
            ("PE", 15),
            ("T", 12),
            ("G", 9),
            ("MA", 6),
            ("K", 3),
            ("M", -3),
            ("U", -6),
            ("N", -9),
            ("P", -12),
            ("F", -15),
            ("A", -18),
        ];
        let shift = if prefix.is_empty() {
            0
        } else if mega_exception {
            6
        } else {
            MULT.iter()
                .find(|(p, _)| prefix.eq_ignore_ascii_case(p))
                .map(|m| m.1)
                .ok_or(Error::INVALID_SUFFIX)?
        };
        Ok(Dec { exp: value.exp.saturating_add(i32::from(shift)), ..value })
    }

    /// Required numeric item without suffix rounded to the nearest integer (488.2 7.7.2.4
    /// rounding); -222 outside i32.
    pub fn integer(&mut self) -> Result<i32, Error> {
        // the 2^32 cap is outside i32 on both sides
        i32::try_from(self.number()?.ratio(Scale::ONE, 1 << 32))
            .map_err(|_| Error::DATA_OUT_OF_RANGE)
    }

    /// Required item that must be one of `choices` (SCPI notation, short or long form; one space
    /// between two words): its index;
    /// -224 otherwise. Numbers with a suffix match by their text too (values like `4K`, `10X`);
    /// strings/blocks = -104.
    pub fn choice(&mut self, choices: &str) -> Result<usize, Error> {
        self.pick(choices, keyword_matches)
    }

    /// As `choice`, but whole words only (case-insensitive, no short form): for value tables whose
    /// words are not SCPI keywords ('2.4V' would have the short form '2').
    pub fn choice_exact(&mut self, choices: &str) -> Result<usize, Error> {
        self.pick(choices, str::eq_ignore_ascii_case)
    }

    /// The item of `choice` / `choice_exact`; `same(choice, item text)` is their one difference.
    fn pick(&mut self, choices: &str, same: fn(&str, &str) -> bool) -> Result<usize, Error> {
        let (p, text) = self.next_with_text().ok_or(Error::MISSING_PARAMETER)?;
        if matches!(p, Param::Str { .. } | Param::Block(_)) {
            return Err(Error::DATA_TYPE);
        }
        choices.split(' ').position(|c| same(c, text)).ok_or(Error::ILLEGAL_PARAMETER_VALUE)
    }

    /// Required boolean (SCPI 1999 7.3): ON / OFF or a number without suffix (non-zero after
    /// rounding = true).
    pub fn boolean(&mut self) -> Result<bool, Error> {
        match self.required()? {
            Param::Mnemonic(m) if m.eq_ignore_ascii_case("ON") => Ok(true),
            Param::Mnemonic(m) if m.eq_ignore_ascii_case("OFF") => Ok(false),
            Param::Mnemonic(_) => Err(Error::ILLEGAL_PARAMETER_VALUE),
            Param::Number { value, suffix: "" } => Ok(value.ratio(Scale::ONE, 1) != 0),
            Param::Number { .. } => Err(Error::SUFFIX_NOT_ALLOWED),
            _ => Err(Error::DATA_TYPE),
        }
    }

    /// Required block item; -104 for another type. Test helper (the product reads `next_param`).
    #[cfg(test)]
    pub fn block(&mut self) -> Result<&'a [u8], Error> {
        match self.required()? {
            Param::Block(b) => Ok(b),
            _ => Err(Error::DATA_TYPE),
        }
    }

    /// Handlers call this after taking their items and before acting: items left over = -108.
    pub fn done(&self) -> Result<(), Error> {
        if self.rest.is_empty() { Ok(()) } else { Err(Error::PARAMETER_NOT_ALLOWED) }
    }
}

/// Total length of a definite block `#<n><len><payload>` starting at `s[0] == b'#'`; None if `s`
/// does not hold a complete one (`#0` indefinite, `#` alone, non-digits, payload shorter than
/// announced).
pub fn definite_block_len(s: &[u8]) -> Option<usize> {
    if s.first() != Some(&b'#') {
        return None;
    }
    let n = match s.get(1) {
        Some(d @ b'1'..=b'9') => (d - b'0') as usize,
        _ => return None,
    };
    let digits = s.get(2..2 + n)?;
    let mut len: usize = 0;
    for &d in digits {
        if !d.is_ascii_digit() {
            return None;
        }
        len = len.checked_mul(10)?.checked_add((d - b'0') as usize)?;
    }
    let total = (2 + n).checked_add(len)?;
    (total <= s.len()).then_some(total)
}

/// Parses one item at the start of `s` (no leading whitespace) and the separator after it.
/// Returns the item, its length in `s`, and the text after the ',' (leading whitespace removed), or
/// an empty slice at the end.
fn item(s: &[u8]) -> Result<(Param<'_>, usize, &[u8]), Error> {
    let (p, used) = match s[0] {
        b'"' | b'\'' => string(s)?,
        b'#' => hash(s)?,
        b'0'..=b'9' | b'+' | b'-' | b'.' => decimal(s)?,
        b if b.is_ascii_alphabetic() => {
            let end = s
                .iter()
                .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
                .unwrap_or(s.len());
            (Param::Mnemonic(ascii(&s[..end])), end)
        }
        _ => return Err(Error::SYNTAX),
    };
    let after = s[used..].trim_ascii_start();
    match after.split_first() {
        None => Ok((p, used, after)),
        Some((b',', more)) => {
            let more = more.trim_ascii_start();
            // "1," and "1,,2": an empty item is a syntax error.
            if more.is_empty() || more[0] == b',' {
                return Err(Error::SYNTAX);
            }
            Ok((p, used, more))
        }
        Some(_) => Err(Error::SYNTAX),
    }
}

/// Value and used length of the decimal at the start of `s` (`[+-]digits[.digits][ws E[+-]digits]`;
/// no mantissa digit = `NUMERIC_DATA`; an `E` without exponent digits is not part of the number).
/// Own scanner: core's f64 parse has a 1652 B frame, over the stack guard's 1 KB limit
/// (fw/src/stack_guard.rs). Up to 19 significant digits are kept (more = truncated); the exponent
/// saturates.
pub(crate) fn decimal_value(s: &[u8]) -> Result<(Dec, usize), Error> {
    let (neg, mut i) = match s.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    let (mut mant, mut digits, mut exp10) = (0u64, 0u32, 0i32);
    let mut frac = false;
    let mut mantissa_digits = false;
    while let Some(&b) = s.get(i) {
        match b {
            b'0'..=b'9' => {
                mantissa_digits = true;
                if mant == 0 && b == b'0' {
                    // leading zero: no significant digit
                    if frac {
                        exp10 -= 1;
                    }
                } else if digits < 19 {
                    mant = mant * 10 + u64::from(b - b'0');
                    digits += 1;
                    if frac {
                        exp10 -= 1;
                    }
                } else if !frac {
                    exp10 += 1; // dropped integer digit
                }
            }
            b'.' if !frac => frac = true,
            _ => break,
        }
        i += 1;
    }
    if !mantissa_digits {
        return Err(Error::NUMERIC_DATA);
    }
    // 488.2 7.7.2.1: whitespace may stand before the E (`1 E3`)
    let e_at = i + s[i..].iter().take_while(|b| b.is_ascii_whitespace()).count();
    if matches!(s.get(e_at), Some(b'E' | b'e')) {
        let mut j = e_at + 1;
        let eneg = matches!(s.get(j), Some(b'-'));
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let mut e = 0i32;
        let exp_start = j;
        while let Some(&b @ b'0'..=b'9') = s.get(j) {
            e = (e * 10 + i32::from(b - b'0')).min(100_000);
            j += 1;
        }
        if j > exp_start {
            i = j;
            exp10 = exp10.saturating_add(if eneg { -e } else { e });
        }
    }
    let exp = if mant == 0 { 0 } else { exp10 };
    Ok((Dec { neg, mant, exp }, i))
}

fn ascii(s: &[u8]) -> &str {
    // Callers pass ASCII-only slices.
    core::str::from_utf8(s).unwrap_or("")
}

fn string(s: &[u8]) -> Result<(Param<'_>, usize), Error> {
    let quote = s[0];
    let mut i = 1;
    while i < s.len() {
        if s[i] == quote {
            if s.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return Ok((Param::Str { raw: &s[1..i], quote }, i + 1));
        }
        i += 1;
    }
    Err(Error::STRING_DATA)
}

/// '#' starts a definite block (`#1`..`#9`) or non-decimal numeric data (`#H`, `#Q`, `#B`).
/// `#` alone, `#0` (indefinite block: it would swallow the rest of the message) and a truncated
/// block = -161.
fn hash(s: &[u8]) -> Result<(Param<'_>, usize), Error> {
    let radix = match s.get(1) {
        Some(b'H' | b'h') => 16,
        Some(b'Q' | b'q') => 8,
        Some(b'B' | b'b') => 2,
        _ => {
            let total = definite_block_len(s).ok_or(Error::INVALID_BLOCK_DATA)?;
            let n = (s[1] - b'0') as usize;
            return Ok((Param::Block(&s[2 + n..total]), total));
        }
    };
    let end = 2 + s[2..].iter().take_while(|b| b.is_ascii_alphanumeric()).count();
    let value = u64::from_str_radix(ascii(&s[2..end]), radix).map_err(|_| Error::NUMERIC_DATA)?;
    Ok((Param::Number { value: Dec { neg: false, mant: value, exp: 0 }, suffix: "" }, end))
}

/// `[+-] digits [. digits] [E [+-] digits]`, then optional whitespace + suffix (letters, '/',
/// digits after a letter; or a lone '%').
fn decimal(s: &[u8]) -> Result<(Param<'_>, usize), Error> {
    let (value, i) = decimal_value(s)?;
    let ws = s[i..].iter().take_while(|b| b.is_ascii_whitespace()).count();
    let start = i + ws;
    let suffix_len = s[start..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'/' || **b == b'%')
        .count();
    if suffix_len > 0 {
        // '%' = a percent suffix (`:DISPlay:BRIGhtness 60%`, the form its query returns)
        if !(s[start].is_ascii_alphabetic() || s[start..start + suffix_len] == *b"%") {
            return Err(Error::SYNTAX);
        }
        let suffix = ascii(&s[start..start + suffix_len]);
        return Ok((Param::Number { value, suffix }, start + suffix_len));
    }
    if ws == 0 && i < s.len() && !matches!(s[i], b',') {
        // A character glued to the number that is neither a suffix nor a comma, e.g. the ".3" of
        // "1.2.3" (a suffix such as the V of "5V" returned above)
        return Err(Error::NUMERIC_DATA);
    }
    Ok((Param::Number { value, suffix: "" }, i))
}
