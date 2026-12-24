//! The bin powers of the FFT: the monotone u32 pseudo-float of a power and the row pairs of pass 2
//! that write it into the arena slots.

use super::stages::{GROUP, Twiddle, q31_signed};
use super::{FLOOR_CODE, QUARTER, SIN_Q};

/// Mantissa bits of the bin power pseudo-float.
pub(super) const PF_MANT: u32 = 25;
/// Bin power p -> u32, monotone in p: (msb + 1) << 25 | the 25 bits below the msb; 0 -> 0. Exact
/// for p < 2^26, else within 2^-25 relative (1.3e-7 dB). The firmware encodes scratch points
/// (`pf_enc_point`); this u64 form is its test reference.
#[cfg(test)]
pub(super) fn pf_enc(p: u64) -> u32 {
    if p == 0 {
        return 0;
    }
    // p << lz puts the msb at bit 63: the 25 bits below it are the mantissa (a left shift for msb <
    // 25 pads zeros).
    let lz = p.leading_zeros();
    ((64 - lz) << PF_MANT) | ((p << lz) >> (63 - PF_MANT)) as u32 & ((1 << PF_MANT) - 1)
}
/// (msb, Q30 mantissa) of pf_dec(e) as `log2_q16` forms them (e != 0), without the u64: the
/// mantissa is the pseudo-float's, less the bits pf_dec drops below bit 0 of p (msb < PF_MANT).
#[inline(always)]
pub(super) fn pf_log2_parts(e: u32) -> (u32, u32) {
    let msb = (e >> PF_MANT) - 1;
    let m = (1 << PF_MANT) | (e & ((1 << PF_MANT) - 1));
    let m = if msb < PF_MANT { m >> (PF_MANT - msb) << (PF_MANT - msb) } else { m };
    (msb, m << (30 - PF_MANT))
}
/// pf_enc(|z|^2) of a scratch point without 64-bit shifts or absolute values: both parts are
/// shifted left until the larger one is in 2^30..=2^31 in magnitude, so the top bit of the (signed)
/// squares' sum is in bits 28..31 of its high word and the mantissa (25 bits below it) lies in the
/// high word alone; the exponent takes the shift back (the sum x 2^(2 sh), exactly). The shift
/// comes from v ^ (v >> 31) = |v| - (v < 0): a negative power of two is shifted one further, to
/// -2^31 at most (it fits i32; the sum of the squares then reaches 2^63, an u64).
#[inline(always)]
pub(super) fn pf_enc_point(z: [i32; 2]) -> u32 {
    let below = |v: i32| (v ^ (v >> 31)) as u32;
    let sh = (below(z[0]) | below(z[1])).leading_zeros() - 1;
    // SAFETY: below(v) < 2^31 for every i32, so the count of leading zeros is 1..=32 and sh is
    // 0..=31 (tells the compiler that the shifts need no masking).
    unsafe { core::hint::assert_unchecked(sh < 32) };
    let (a, b) = (i64::from(z[0] << sh), i64::from(z[1] << sh));
    let hi = (((a * a) as u64).wrapping_add((b * b) as u64) >> 32) as u32;
    if hi == 0 {
        return 0;
    }
    let lz = hi.leading_zeros();
    ((64 - lz - 2 * sh) << PF_MANT) | ((hi << lz) >> (31 - PF_MANT)) & ((1 << PF_MANT) - 1)
}
pub(super) fn pf_dec(e: u32) -> u64 {
    if e == 0 {
        return 0;
    }
    let msb = (e >> PF_MANT) - 1;
    let m = (1u64 << PF_MANT) | u64::from(e & ((1 << PF_MANT) - 1));
    if msb >= PF_MANT { m << (msb - PF_MANT) } else { m >> (PF_MANT - msb) }
}
/// The pseudo-float in / out of an arena slot (after pass 2 the arena holds bin powers, not
/// points).
pub(super) fn slot_put(a: &mut [i16; 2], e: u32) {
    *a = [e as u16 as i16, (e >> 16) as u16 as i16];
}
pub(super) fn slot_get(a: &[i16; 2]) -> u32 {
    u32::from(a[0] as u16) | u32::from(a[1] as u16) << 16
}
/// 6-bit bit reversal (pass 2: row b holds the bins k = 64 q' + rev6(b)).
pub(super) fn rev6(v: usize) -> usize {
    (v as u8).reverse_bits() as usize >> 2
}

/// log2(p) in Q16 (p > 0): integer part from the top bit, 16 fraction bits by repeated squaring of
/// the Q30 mantissa (u32: m < 2^31 squares to < 2^62; after >> 30 the square is < 2^32, one UMULL
/// per bit).
pub(super) fn log2_q16(p: u64) -> i32 {
    let msb = 63 - p.leading_zeros();
    let mut m = (if msb >= 30 { p >> (msb - 30) } else { p << (30 - msb) }) as u32;
    let mut frac = 0i32;
    for b in (0..16).rev() {
        m = ((u64::from(m) * u64::from(m)) >> 30) as u32;
        if m >= 2 << 30 {
            m >>= 1;
            frac |= 1 << b;
        }
    }
    ((msb as i32) << 16) | frac
}

/// Q16 log2 power level (0 = full-scale sine on a bin) -> power code, Q6, FLOOR_CODE at the bottom.
pub(super) fn code_of(level_q16: i64) -> i16 {
    ((level_q16 + 512) >> 10).clamp(i64::from(FLOOR_CODE), i64::from(i16::MAX)) as i16
}

/// 8K real split of the bin pair (k, M - k) from z = Z[k] and zm = Z[M - k] (i32 scratch of the two
/// rows): the power |X|^2 of bin k and of bin M - k as pseudo-floats (`pf_enc_point`), X = E +
/// W_8192^k O, `w` = W_8192^k (table angle 2k). 2E = Z[k] + conj Z[M-k]; 2O = (Z[k] - conj Z[M-k])
/// / j; the bin M - k has the same E (re) and O, conjugated E im and O im, and W_8192^(M-k) =
/// (-cos, sin) of W_8192^k, so with T = W_8192^k O computed once its real part changes sign and its
/// imaginary part stays: X[k] = E + T, X[M-k] = conj(E - T).
/// All in i32 (the FFT need not be bit-exact): E and O are the sums halved (floor), T one
/// `Twiddle::mul`, so each X component is within ~2.5 scratch LSB (2^-FRAC of an arena step at the
/// read's exponent) of the exact value; exact 64-bit products with one rounding and 64-bit squares
/// would cost ~190 cycles per pair in the cycle proxy, this form ~95. Test
/// pair_pf_within_lsbs_of_exact.
/// Ranges: |Z| <= 2^29.5 (FRAC note) -> the sums |.| <= 2^30.5 fit i32, halved < 2^30
/// (Twiddle::mul's bound); |T| <= 2^30, |X| < 2^29.5 + 2^30 + 2 < 2^31.
/// For k = 0 and k = M / 2 (their own conjugate bins) only the first power is meaningful.
#[inline(always)]
pub(super) fn pair_pf(z: [i32; 2], zm: [i32; 2], w: Twiddle) -> (u32, u32) {
    let ([zr, zi], [mr, mi]) = (z, zm);
    let (er, ei) = ((zr + mr) >> 1, (zi - mi) >> 1);
    let [tr, ti] = w.mul2([zi + mi, mr - zr]);
    (pf_enc_point([er + tr, ei + ti]), pf_enc_point([er - tr, ei - ti]))
}

/// 8K pass 2 of two different rows: `g` = row b (bins k = 64 q + r, q = rev6(m) at position m, r =
/// rev6(b) in 1..GROUP) and `gc` = its conjugate row (bin M - k at position 63 - m); the bin powers
/// go to the rows' arena slots `out` / `out_c`. = `pair_pf` with `Twiddle::below_half(2 k)` per
/// position, two positions (m even: q < 32, and m + 1: q + 32) per step from one pair of table
/// values: the angle 2k = t + QUARTER [q >= 32], t = 128 q + 2r in 2..QUARTER, so W = (cos t, sin
/// t) = (T[QUARTER - t], T[t]) and, a quarter turn on, (-sin t, cos t), each in Q31 by `q31_signed`
/// (the table rounds to 32768 within 14 steps of a quarter turn). Test pair_rows_equals_pair_pf.
#[inline(always)]
pub(super) fn pair_rows(
    g: &[[i32; 2]; GROUP],
    gc: &[[i32; 2]; GROUP],
    r: usize,
    out: &mut [[i16; 2]; GROUP],
    out_c: &mut [[i16; 2]; GROUP],
) {
    debug_assert!((1..GROUP).contains(&r));
    let r = r & (GROUP - 1);
    for m in (0..GROUP).step_by(2) {
        let t = 2 * GROUP * rev6(m) + 2 * r;
        let (sin, cos) = (SIN_Q[t], SIN_Q[QUARTER - t]);
        let mc = GROUP - 1 - m;
        let (p, pc) = pair_pf(
            g[m],
            gc[mc],
            Twiddle { c: q31_signed(cos, false), sn: q31_signed(sin, false) },
        );
        slot_put(&mut out[m], p);
        slot_put(&mut out_c[mc], pc);
        let (p, pc) = pair_pf(
            g[m + 1],
            gc[mc - 1],
            Twiddle { c: q31_signed(sin, true), sn: q31_signed(cos, false) },
        );
        slot_put(&mut out[m + 1], p);
        slot_put(&mut out_c[mc - 1], pc);
    }
}
