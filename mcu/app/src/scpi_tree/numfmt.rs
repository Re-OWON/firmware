//! Number formats of the SCPI replies (integer arithmetic: no float formatting code in the fw) and
//! the parameter helpers.

use core::cmp::Ordering;
use core::fmt::{self, Write};
use scope_core::num::cold::div_round;
use scope_core::num::pow10;
use scpi::{Dec, Error, cmp_pow10};

// ---- number formats (integer arithmetic: no float formatting code in the fw) ----

/// C '%.{d}e' of v x 10^exp10, rounded half up. Digits by `scope_core::numfmt::si_split` with no
/// group limit (groups of 3 up to 10^±381): the digits of `q`, the exponent is that of the leading
/// digit.
pub(crate) fn sci(out: &mut dyn Write, v: i64, exp10: i32, d: u32) -> fmt::Result {
    let cut = scope_core::numfmt::Cut {
        digits: (d + 1) as u8,
        round: true,
        full_int: None,
        lo: -127,
        hi: 127,
        raise: false,
    };
    let (neg, q, e) = if v == 0 {
        (false, 0, 0)
    } else {
        let n = scope_core::numfmt::si_split(v, exp10, cut);
        // `q` has d + 1 digits, or more integer digits as zeros: cut those off
        let (mut q, mut digits) = (n.q, 0u32);
        while q > 0 {
            q /= 10;
            digits += 1;
        }
        let int_digits = digits as i32 - n.decimals as i32;
        (n.neg, n.q / pow10(digits.saturating_sub(d + 1)), 3 * n.group + int_digits - 1)
    };
    scope_core::text::rounded(out, if neg { -(q as i64) } else { q as i64 }, d, d)?;
    write!(out, "e{}{:02}", if e < 0 { '-' } else { '+' }, e.unsigned_abs())
}

/// C '%.{d}f' of num / den (den > 0; a result that rounds to 0 prints unsigned).
pub(crate) fn fixed(out: &mut dyn Write, num: i64, den: i64, d: u32) -> fmt::Result {
    // the one fixed-point text of the fw's cold writers (a result that rounds to 0 prints unsigned
    // there too)
    scope_core::text::rounded(out, div_round(num.saturating_mul(pow10(d) as i64), den), d, d)
}

/// 3 significant digits + SI prefix + unit (trigger level: '12.3mV').
pub(crate) fn eng3(out: &mut dyn Write, v: i64, exp10: i32, unit: &str) -> fmt::Result {
    eng_sig(out, v, exp10, 3, "", unit)
}

/// `keep` (2 or 3) significant digits (rounded half up) + SI prefix + unit; `none` stands for the
/// empty prefix (HEAD JSON '1.00 V'). Digits by the shared engine `scope_core::numfmt::si_split`
/// (the screen labels use it too).
pub(crate) fn eng_sig(
    out: &mut dyn Write,
    v: i64,
    exp10: i32,
    keep: u32,
    none: &str,
    unit: &str,
) -> fmt::Result {
    if v == 0 {
        return write!(out, "0.{:0w$}{}", 0, unit, w = (keep - 1) as usize);
    }
    let cut = scope_core::numfmt::Cut {
        digits: keep as u8,
        round: true,
        full_int: None,
        lo: -5,
        hi: 3,
        raise: false,
    };
    let n = scope_core::numfmt::si_split(v, exp10, cut);
    let prefix = ["f", "p", "n", "u", "m", none, "k", "M", "G"][(n.group + 5) as usize];
    scope_core::text::rounded(
        out,
        if n.neg { -(n.q as i64) } else { n.q as i64 },
        n.decimals,
        n.decimals,
    )?;
    write!(out, "{prefix}{unit}")
}

/// Index of the candidate nearest to `target` (> 0) on a log scale; candidates are integers in
/// units of 10^`unit` (> 0). Exact (no f64): a tie keeps the earlier candidate.
pub(super) fn nearest(
    target: Dec,
    unit: i32,
    candidates: impl Iterator<Item = (usize, u64)>,
) -> usize {
    let mut best: Option<(usize, u64)> = None;
    for (i, c) in candidates {
        if best.is_none_or(|(_, b)| log_closer(target, unit, c, b)) {
            best = Some((i, c));
        }
    }
    best.map_or(0, |b| b.0)
}

/// `c` strictly nearer to `t` than `b` on a log scale: max(c, t) / min(c, t) < max(b, t) / min(b,
/// t).
fn log_closer(t: Dec, unit: i32, c: u64, b: u64) -> bool {
    let e = t.exp.saturating_sub(unit);
    let at_or_above = |x: u64| cmp_pow10(t.mant.into(), e, x.into()) != Ordering::Greater;
    // t^2 against c x b, both in units of 10^(2 unit)
    let sq = cmp_pow10(
        u128::from(t.mant) * u128::from(t.mant),
        e.saturating_mul(2),
        u128::from(c) * u128::from(b),
    );
    match (at_or_above(c), at_or_above(b)) {
        (true, true) => c < b,
        (false, false) => c > b,
        (true, false) => sq == Ordering::Greater, // c / t < t / b
        (false, true) => sq == Ordering::Less,    // t / c < b / t
    }
}

/// `v` if v > 0, else -222. Any size is taken: `nearest` compares exactly (saturating exponents),
/// so a value beyond the range of an f64 picks the largest / smallest entry instead of an error.
pub(super) fn positive(v: Dec) -> Result<Dec, Error> {
    if !v.neg && v.mant != 0 { Ok(v) } else { Err(Error::DATA_OUT_OF_RANGE) }
}
