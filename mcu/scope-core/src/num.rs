//! Integer helpers shared across the crates (rounding division, integer square root).
//!
//! The i32 `div_round` of chan_math stays private there: its Math hot loop is tuned (one unsigned
//! division, inlined).

/// `v` limited to the i32 range.
pub fn sat_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// Run-time divisions of the generator maths, counted per test thread by `div_hit` at each division
// of `phase_step`, `mod_step`, `RampTiming::of` and the slopes (tests only).
#[cfg(test)]
std::thread_local!(static DIVISIONS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });

/// `n` more divisions executed.
#[cfg(test)]
pub(crate) fn div_hit(n: u32) {
    DIVISIONS.with(|c| c.set(c.get() + n));
}

/// Divisions counted on this thread since the last call.
#[cfg(test)]
pub(crate) fn div_take() -> u32 {
    DIVISIONS.with(|c| c.replace(0))
}

/// `n / d` rounded half away from zero, any sign of `d` (`d` != 0).
/// Inlined, for the callers that run in a pass or whose change would shift hot code (the front end,
/// the half-gain run, the half measure). The callers that run only on an event (the generator's
/// gain maths, the arrow-key step, the SCPI tree's number text and screen reply) or once per
/// self-cal step call `cold::div_round`, one out-of-line copy in the slow flash.
#[inline(always)]
pub fn div_round(n: i64, d: i64) -> i64 {
    #[cfg(test)]
    div_hit(1);
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    if n >= 0 { (n + d / 2) / d } else { -((-n + d / 2) / d) }
}

/// 10^`e`; `u64::MAX` from 10^20 on. One out-of-line copy for every power of ten with an exponent
/// known only at run time: the loop of the inlined `pow` costs 50 to 200 B at each call.
#[inline(never)]
pub fn pow10(e: u32) -> u64 {
    (0..e.min(20)).fold(1, |p: u64, _| p.saturating_mul(10))
}

/// Out-of-line copies for code that runs only on an event (the module name places them in the slow
/// flash).
pub mod cold {
    /// `super::div_round` as one function. Only for callers in the slow flash that run in no pass
    /// (the generator's gain maths in `gen`, the arrow-key step in `controls`, the SCPI tree's
    /// `numfmt` and `screen`) or that judge one self-cal step (`selfcal`, `selfcal::halves`); a
    /// caller that also runs in a pass uses the inline `super::div_round`.
    #[inline(never)]
    pub fn div_round(n: i64, d: i64) -> i64 {
        super::div_round(n, d)
    }

    /// `a * b`, held at the ends of i64, as one function: a `saturating_mul` in place is a 128-bit
    /// product and its checks. Same callers as `div_round`, and the log's row.
    #[inline(never)]
    pub fn mul_sat(a: i64, b: i64) -> i64 {
        a.saturating_mul(b)
    }

    /// `v` limited to `lo`..=`hi` (`lo` <= `hi`), as one function: an `i64::clamp` in place is six
    /// instructions and its limits.
    #[inline(never)]
    pub fn limit(v: i64, lo: i32, hi: i32) -> i32 {
        v.clamp(i64::from(lo), i64::from(hi)) as i32
    }
}

/// `n / d` rounded half up (`d` != 0).
#[inline(always)]
pub fn div_round_u(n: u64, d: u64) -> u64 {
    (n + d / 2) / d
}

/// `n / d` (panics with `d` = 0). The only 128-bit division of the fw: this core has no library
/// routine for it, every `/` on 128 bits becomes a loop of about 700 B in place (128-bit `/`
/// elsewhere = call this). Shift and subtract, one step per quotient bit.
#[cfg_attr(target_os = "none", optimize(size))]
#[inline(never)]
pub fn div_u128(n: u128, d: u128) -> u128 {
    assert!(d != 0);
    let mut rest = n;
    let mut part = d;
    let mut bit = 1u128;
    // part = d * bit: up to the last multiple that does not lose its top bit and is not above n
    while part <= n >> 1 {
        part <<= 1;
        bit <<= 1;
    }
    let mut quotient = 0;
    while bit != 0 {
        if rest >= part {
            rest -= part;
            quotient |= bit;
        }
        part >>= 1;
        bit >>= 1;
    }
    quotient
}

/// `n / d` rounded toward 0 (`d` > 0).
#[inline(never)]
pub fn div_i128(n: i128, d: i128) -> i128 {
    let q = div_u128(n.unsigned_abs(), d as u128) as i128;
    if n < 0 { -q } else { q }
}

/// `n / d` rounded half away from zero (`d` > 0).
#[inline(never)]
pub fn div_round_i128(n: i128, d: i128) -> i128 {
    div_i128(if n < 0 { n - d / 2 } else { n + d / 2 }, d)
}

/// Floor square root, digit by digit (exact for all u64; no float, no table: `u64::isqrt` and
/// libm::sqrt each pull a 256 B table into the hot region).
#[inline(never)]
pub fn isqrt(mut v: u64) -> u64 {
    let mut root = 0u64;
    let mut bit = 1u64 << 62;
    while bit > v {
        bit >>= 2;
    }
    while bit != 0 {
        if v >= root + bit {
            v -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::garbage_tests::garbage;
    extern crate std;

    #[test]
    fn isqrt_is_floor_sqrt() {
        for v in (0..70_000u64).chain([
            u64::MAX,
            u64::MAX - 1,
            1 << 62,
            (1 << 62) - 1,
            4_294_967_295u64.pow(2),
            4_294_967_295u64.pow(2) - 1,
        ]) {
            assert_eq!(isqrt(v), v.isqrt(), "v={v}");
        }
    }

    #[test]
    fn div_u128_equals_the_operator_at_the_edges() {
        let powers = (0..128).map(|b| 1u128 << b);
        let edges: std::vec::Vec<u128> =
            powers.flat_map(|p| [p - 1, p, p + 1]).chain([u128::MAX - 1, u128::MAX]).collect();
        for &n in &edges {
            for &d in edges.iter().filter(|&&d| d != 0) {
                assert_eq!(div_u128(n, d), n / d, "{n} / {d}");
            }
        }
    }

    #[test]
    fn div_u128_equals_the_operator_on_random_pairs() {
        let mut rng = garbage::Lcg::new(0x5EED_0128);
        for _ in 0..100_000 {
            // any width of 1 to 128 bits on both sides
            let mut value = || {
                let bits = (0..16).fold(0u128, |v, _| v << 8 | u128::from(rng.byte()));
                bits >> rng.below(128)
            };
            let (n, d) = (value(), value().max(1));
            assert_eq!(div_u128(n, d), n / d, "{n} / {d}");
        }
    }

    #[test]
    #[should_panic]
    fn div_u128_by_zero_panics() {
        div_u128(1, 0);
    }

    #[test]
    fn wide_divisions_equal_the_operators() {
        let ns = [
            0i128,
            1,
            2,
            499,
            500,
            501,
            999,
            1000,
            1500,
            12_345_678_901_234_567_890_123,
            i128::from(i64::MAX) * 1_000_000_007,
        ];
        for d in [1i128, 2, 3, 1000, 999_999_999_989, 1_000_000_000_000_000] {
            for n in ns.into_iter().flat_map(|n| [n, -n]) {
                assert_eq!(div_i128(n, d), n / d, "{n} / {d}");
                let half = if n >= 0 { (n + d / 2) / d } else { -((-n + d / 2) / d) };
                assert_eq!(div_round_i128(n, d), half, "{n} / {d} rounded");
                assert_eq!(div_u128(n.unsigned_abs(), d as u128), n.unsigned_abs() / d as u128);
            }
        }
    }

    #[test]
    fn div_round_halves_go_away_from_zero_for_either_sign_of_d() {
        assert_eq!(div_round(-7, 2), -4);
        assert_eq!(div_round(7, -2), -4);
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(4, 2), 2);
        assert_eq!(div_round(-5, -2), 3);
        assert_eq!(div_round(0, 5), 0);
        assert_eq!(div_round(-1, 3), 0);
        assert_eq!(cold::div_round(-7, 2), -4);
        assert_eq!(cold::div_round(7, -2), -4);
        assert_eq!(cold::div_round(5, 2), 3);
        assert_eq!(cold::div_round(-5, -2), 3);
        assert_eq!(cold::div_round(-1, 3), 0);
    }

    /// Equal to the form `(2|n| + |d|) / (2|d|) * sign` over a sweep.
    #[test]
    fn div_round_equals_the_double_numerator_form() {
        for n in -200i64..=200 {
            for d in (-12i64..=12).filter(|&d| d != 0) {
                let old = (2 * n.abs() + d.abs()) / (2 * d.abs()) * n.signum() * d.signum();
                assert_eq!(div_round(n, d), old, "n {n} d {d}");
                assert_eq!(cold::div_round(n, d), old, "n {n} d {d}");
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
