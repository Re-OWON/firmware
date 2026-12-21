//! Integer helpers shared across the crates (rounding division).
//!
//! The i32 `div_round` of chan_math stays private there: its Math hot loop is tuned (one unsigned division, inlined).

/// `n / d` rounded half away from zero, any sign of `d` (`d` != 0).
/// Inlined: the callers (self-cal, the generator maths) are cold and an out-of-line copy would be placed by the
/// default section rule, not with them.
#[inline(always)]
pub fn div_round(n: i64, d: i64) -> i64 {
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    if n >= 0 {
        (n + d / 2) / d
    } else {
        -((-n + d / 2) / d)
    }
}

/// `n / d` rounded half up (`d` != 0).
#[inline(always)]
pub fn div_round_u(n: u64, d: u64) -> u64 {
    (n + d / 2) / d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div_round_halves_go_away_from_zero_for_either_sign_of_d() {
        assert_eq!(div_round(-7, 2), -4);
        assert_eq!(div_round(7, -2), -4);
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(4, 2), 2);
        assert_eq!(div_round(-5, -2), 3);
        assert_eq!(div_round(0, 5), 0);
        assert_eq!(div_round(-1, 3), 0);
    }

    /// Equal to the form `(2|n| + |d|) / (2|d|) * sign` (the selfcal copy it replaces) over a sweep.
    #[test]
    fn div_round_equals_the_double_numerator_form() {
        for n in -200i64..=200 {
            for d in (-12i64..=12).filter(|&d| d != 0) {
                let old = (2 * n.abs() + d.abs()) / (2 * d.abs()) * n.signum() * d.signum();
                assert_eq!(div_round(n, d), old, "n {n} d {d}");
            }
        }
    }

    #[test]
    fn div_round_u_rounds_half_up() {
        assert_eq!(div_round_u(5, 2), 3);
        assert_eq!(div_round_u(4, 3), 1);
        assert_eq!(div_round_u(1, 3), 0);
    }
}
