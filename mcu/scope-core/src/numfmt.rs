//! The digit engine of every SI-prefix number text: ui `text::si` (screen
//! labels, hot) and app `scpi_tree::numfmt::eng_sig` (SCPI replies, cold) print what `si_split`
//! computes. Non-generic and no `core::fmt`: it only does the integer maths; each crate keeps its
//! own writer, prefix table and zero text.

/// How `si_split` cuts a number.
#[derive(Clone, Copy)]
pub struct Cut {
    /// Significant digits.
    pub digits: u8,
    /// Round half up at the last digit; false = truncate.
    pub round: bool,
    /// None: integer digits past `digits` (only at the top group) print as zeros ("1970 s").
    /// Some(k): the integer part always prints in full and the decimals are `digits` - min(integer
    /// digits, k) ("1234.5MHz" for k = 3, digits 4; "87965s" for k = 4).
    pub full_int: Option<u8>,
    /// Lowest and highest SI group (decimal exponent / 3) the text may use: -5 = f .. 3 = G.
    pub lo: i8,
    pub hi: i8,
    /// A number with 3 integer digits goes to the next group ("0.88V" for 888 mV): one digit less.
    pub raise: bool,
}

/// A number ready to print: `-`? `q` with `decimals` of its digits after the point, then the prefix
/// of `group`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Si {
    pub neg: bool,
    pub q: u64,
    pub decimals: u32,
    pub group: i32,
}

/// `v` x 10^`base_exp` cut to `c.digits` significant digits in SI group form: group = the leading
/// digit's exponent / 3 (floored) kept in `c.lo..=c.hi`; 1 to 3 integer digits inside the range (at
/// least 1 below it: "0.005us"). 0 prints in group `c.lo` with `digits - 1` decimals ("0.00pV"); a
/// caller with another zero text checks for 0 first.
pub fn si_split(v: i64, base_exp: i32, c: Cut) -> Si {
    let a = v.unsigned_abs();
    let lead = if a == 0 { 3 * i32::from(c.lo) } else { base_exp + a.ilog10() as i32 };
    let s = cut_at(a, base_exp, lead, c);
    // half-up rounding can carry into one more digit (999.6m -> 1000m): cut again one exponent up
    // (1.00)
    let s = if s.1 { cut_at(a, base_exp, lead + 1, c) } else { s };
    Si { neg: v < 0, q: s.0.q, decimals: s.0.decimals, group: s.0.group }
}

/// One cut with the leading digit at exponent `lead`; the flag = rounding carried into one more
/// digit.
fn cut_at(a: u64, base_exp: i32, lead: i32, c: Cut) -> (Si, bool) {
    let group = (lead + i32::from(c.raise)).div_euclid(3).clamp(i32::from(c.lo), i32::from(c.hi));
    let int_digits = (lead - 3 * group + 1).max(1) as u32;
    let digits = u32::from(c.digits);
    let (keep, decimals) = if let Some(k) = c.full_int {
        let decimals = digits.saturating_sub(int_digits.min(u32::from(k)));
        (int_digits + decimals, decimals)
    } else {
        (digits, digits.saturating_sub(int_digits))
    };
    // q = a x 10^shift cut to an integer: the last kept digit is the unit digit of q
    let shift = base_exp - 3 * group + keep as i32 - int_digits as i32;
    let q = if shift >= 0 {
        10u64.checked_pow(shift as u32).map_or(u64::MAX, |p| a.saturating_mul(p))
    } else {
        match 10u64.checked_pow(shift.unsigned_abs()) {
            Some(p) => a / p + u64::from(c.round && a % p >= p - p / 2),
            None => 0,
        }
    };
    let carry = c.round && 10u64.checked_pow(keep).is_some_and(|top| q >= top);
    // integer digits past `keep` (full_int None): zeros
    let q = q.saturating_mul(10u64.saturating_pow(int_digits.saturating_sub(keep)));
    (Si { neg: false, q, decimals, group }, carry)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRUNC4: Cut =
        Cut { digits: 4, round: false, full_int: None, lo: -4, hi: 3, raise: false };
    const ROUND3: Cut = Cut { digits: 3, round: true, full_int: None, lo: -5, hi: 3, raise: false };

    fn si(neg: bool, q: u64, decimals: u32, group: i32) -> Si {
        Si { neg, q, decimals, group }
    }

    #[test]
    fn raise_moves_only_a_number_with_three_integer_digits() {
        let raised = Cut { digits: 3, raise: true, ..TRUNC4 };
        assert_eq!(si_split(-888_000, -6, raised), si(true, 88, 2, 0)); // -0.88
        assert_eq!(si_split(88_800, -6, raised), si(false, 888, 1, -1)); // 88.8m
        assert_eq!(si_split(8_880, -6, raised), si(false, 888, 2, -1)); // 8.88m
        // the highest group stays
        assert_eq!(si_split(888_000_000_000, 0, raised), si(false, 888, 0, 3));
    }

    #[test]
    fn truncates_to_the_digits_in_the_group_of_the_leading_digit() {
        assert_eq!(si_split(1_500_000, -12, TRUNC4), si(false, 1500, 3, -2)); // 1.500u
        assert_eq!(si_split(-123_456, -12, TRUNC4), si(true, 1234, 1, -3)); // -123.4n
        assert_eq!(si_split(999, -12, TRUNC4), si(false, 9990, 1, -4)); // 999.0p
        assert_eq!(si_split(0, -12, TRUNC4), si(false, 0, 3, -4)); // 0.000p
    }

    #[test]
    fn rounding_carries_into_the_next_group() {
        assert_eq!(si_split(9996, -4, ROUND3), si(false, 100, 2, 0)); // 1.00
        assert_eq!(si_split(999_500, -9, ROUND3), si(false, 100, 2, -1)); // 1.00m
        assert_eq!(si_split(-999_400, -9, ROUND3), si(true, 999, 0, -2)); // -999u
    }

    #[test]
    fn top_group_pads_or_keeps_the_integer() {
        let pad = Cut { digits: 3, round: false, full_int: None, lo: -4, hi: 0, raise: false };
        assert_eq!(si_split(1_972_000_000_000_000, -12, pad), si(false, 1970, 0, 0));
        let whole = Cut { full_int: Some(4), ..pad };
        assert_eq!(si_split(1_972_000_000_000_000, -12, whole), si(false, 1972, 0, 0));
        let mhz = Cut { digits: 4, round: false, full_int: Some(3), lo: -1, hi: 2, raise: false };
        assert_eq!(si_split(1_234_567_890_123, -3, mhz), si(false, 12345, 1, 2)); // 1234.5M
        assert_eq!(si_split(i64::MIN, 0, pad), si(true, 9_220_000_000_000_000_000, 0, 0));
    }

    #[test]
    fn below_the_lowest_group_one_integer_digit() {
        let us = Cut { digits: 4, round: false, full_int: Some(4), lo: -2, hi: 0, raise: false };
        assert_eq!(si_split(5, -9, us), si(false, 5, 3, -2)); // 0.005u
    }
}
