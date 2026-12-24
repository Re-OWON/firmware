//! The butterfly stages of the FFT: the fused radix-4 passes over 64 points, the Q31 twiddles and
//! the per-column block shifts.

use super::{LOG2_M, M, QN, QUARTER, SIN_Q, sin_table};
#[cfg(test)]
use super::{cos_q, sin_q};

/// v / 2^sh rounded, halves away from zero (sign-symmetric: round-half-up would add a DC bias per
/// shift that the stages carry into bins 0, M/2, M/4, ...).
pub(super) fn shr(v: i32, sh: u32) -> i32 {
    if sh == 0 {
        return v;
    }
    (v + (1 << (sh - 1)) - i32::from(v < 0)) >> sh
}

#[cfg(test)]
pub(super) fn shr64(v: i64, sh: u32) -> i64 {
    if sh == 0 {
        return v;
    }
    (v + (1 << (sh - 1)) - i64::from(v < 0)) >> sh
}

/// Stages per fused pass (two passes = the LOG2_M stages); a pass works on 64 = GROUP points in
/// i32.
pub(super) const FUSED: u32 = 6;
pub(super) const GROUP: usize = 1 << FUSED;
const _: () = assert!(2 * FUSED == LOG2_M);
/// Fraction bits of the fused scratch: |component| <= 32767 sqrt 2 2^FUSED 2^FRAC < 2^30 (pass 2
/// input = full i16; pass 1 input = the pre arena, <= 16384 sqrt 2).
pub(super) const FRAC: u32 = 8;
// Twiddle::mul doubles z, so |z| < 2^30; 46341 = ceil(32767 sqrt 2) (pass 2 full-i16 input).
const _: () = assert!(46341u64 << (FUSED + FRAC) < 1 << 30);

/// Six DIF stages s0..s0 + FUSED on the 64 points j_off + stride m (m = 0..63) held in `g` (same
/// butterflies and twiddles as the full-arena stage s: pair distance M >> (s + 1), twiddle index j
/// << s for the j-th point of a block). Pass 1: column j (stride 64, s0 = 0, j_off = j: every block
/// spans >= 128 points, so j is its offset); pass 2: a row (stride 1, s0 = FUSED, j_off = 0: the
/// row start is a multiple of every block). Twiddle products = `Twiddle::mul` (two roundings per
/// component, within 1 of the exact product). The generic reference of `fused_stages_column` (pass
/// 1) and `fused_stages_row` (pass 2): any twiddle index.
#[cfg(test)]
pub(super) fn fused_stages(g: &mut [[i32; 2]; GROUP], s0: u32, stride: usize, j_off: usize) {
    let tw = |s: u32| {
        move |m: usize| {
            let ta = ((j_off + stride * m) << s) * (QN / M) % QN;
            // Always Some: the product with W^0 is exact (Twiddle::mul), so the W^0 butterfly takes
            // the general path.
            Some([Twiddle::of(ta), Twiddle::of(2 * ta % QN), Twiddle::of(3 * ta % QN)])
        }
    };
    radix4_layer::<{ GROUP / 2 }>(g, tw(s0));
    radix4_layer::<{ GROUP / 8 }>(g, tw(s0 + 2));
    radix4_layer::<{ GROUP / 32 }>(g, tw(s0 + 4));
}

/// Pass 1 column j = fused_stages(g, 0, GROUP, j) bit for bit (test column_equals_generic). Stage
/// pairs (s, s + 1) as one radix-4 DIF butterfly on the 4 points o + m + {0, h/2, h, 3h/2} (radix-4
/// stage pairs). Radix-2 pair: stage s twiddles wa = W^ta (points 0/2) and wb (points 1/3), stage s
/// + 1 twiddle wc; here wb = wa (-j) and wc = wa^2 (the index of point m + h/2 is ta + QN/4 since
/// stride h/2 << s = M/4, and stage s + 1 doubles the index), so with A = a0 + a2, B = a1 + a3, C =
/// a0 - a2, D = (a1 - a3)(-j): y0 = A + B, y1 = (A - B) wa^2, y2 = (C + D) wa, y3 = (C - D) wa^3 =
/// 3 twiddle products instead of 4, each output through at most one product (the radix-2 pair took
/// y3 through two). Twiddle index of stage s, point m: (j + 64 m) << s, x QN / M; for stages 0, 2,
/// 4 it stays below QUARTER (W^ta, W^2ta, W^3ta from `Twiddle::below_three_quarters`).
/// One const-generic call per stage pair (block width 2H constant: no index checks in the
/// butterfly). The first stage pair reads its points from column j of the arena (the points j +
/// GROUP m, one per row, x 2^FRAC = `column_load`) and writes the scratch: no load pass of its own
/// (cycle proxy: 16 cycles per point).
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn fused_stages_column(arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], j: usize) {
    let j = j % GROUP;
    let tw = |s: u32| {
        #[inline(always)]
        move |m: usize| {
            let ta = ((j + GROUP * m) << s) * (QN / M);
            debug_assert!(ta < QUARTER);
            [
                Twiddle::first_quadrant(ta),
                Twiddle::below_half(2 * ta),
                Twiddle::below_three_quarters(3 * ta),
            ]
        }
    };
    // stage pair 0/1 = radix4_layer::<{ GROUP / 2 }> (one block of GROUP points) on the arena
    // column: the sums of every butterfly first, then one loop per twiddle power (all in one loop:
    // 8 points + 6 twiddle parts, the device build kept ~30 values on the stack; cycle proxy 223
    // cycles per butterfly)
    const Q: usize = GROUP / 4;
    for m in 0..Q {
        let point = |q: usize| {
            let a = arena[GROUP * (m + Q * q) + j];
            [i32::from(a[0]) << FRAC, i32::from(a[1]) << FRAC]
        };
        let (y0, [y1, y2, y3]) = radix4_point_sums(point(0), point(1), point(2), point(3));
        (g[m], g[m + Q], g[m + 2 * Q], g[m + 3 * Q]) = (y0, y1, y2, y3);
    }
    let ta = |m: usize| (j + GROUP * m) * (QN / M);
    for m in 0..Q {
        g[m + Q] = Twiddle::below_half(2 * ta(m)).mul(g[m + Q]);
    }
    for m in 0..Q {
        g[m + 2 * Q] = Twiddle::first_quadrant(ta(m)).mul(g[m + 2 * Q]);
    }
    for m in 0..Q {
        g[m + 3 * Q] = Twiddle::below_three_quarters(3 * ta(m)).mul(g[m + 3 * Q]);
    }
    let (wb, wc) = (tw(2), tw(4));
    radix4_layer::<{ GROUP / 8 }>(
        g,
        #[inline(always)]
        |m: usize| Some(wb(m)),
    );
    radix4_layer::<{ GROUP / 32 }>(
        g,
        #[inline(always)]
        |m: usize| Some(wc(m)),
    );
}

const _: () = assert!(FUSED == 6); // = the three radix4_layer calls in fused_stages_column / fused_stages_row

/// Pass-2 Q31 twiddles [W^ta, W^2ta, W^3ta] (s0 = FUSED, stride 1, j_off 0: the same for every
/// row): [0..16] stage pair 6/7 (ta = 256 m, m = 0..16), [16..20] stage pair 8/9 (ta = 1024 m, m =
/// 0..4); entries 0 and 16 (ta = 0, W^0) are never read (radix4_layer skips W^0). Stage pair 10/11
/// has m = 0 only (no table).
pub(super) static ROW_TW: [[Twiddle; 3]; 20] = row_twiddles();

const fn row_twiddles() -> [[Twiddle; 3]; 20] {
    const T: [u16; QUARTER + 1] = sin_table();
    // = sin_q / cos_q at compile time (test row_twiddles_equal_runtime)
    const fn sq(j: usize) -> i32 {
        let (q, i) = ((j / QUARTER) & 3, j % QUARTER);
        let v = T[if q & 1 == 0 { i } else { QUARTER - i }] as i32;
        if q >> 1 == 0 { v } else { -v }
    }
    const fn of(t: usize) -> Twiddle {
        Twiddle { c: q31(sq(t + QUARTER)), sn: q31(sq(t)) }
    }
    let mut w = [[Twiddle { c: 0, sn: 0 }; 3]; 20];
    let mut k = 0;
    while k < 20 {
        let ta =
            if k < 16 { (k << FUSED) * (QN / M) } else { ((k - 16) << (FUSED + 2)) * (QN / M) };
        w[k] = [of(ta), of(2 * ta % QN), of(3 * ta % QN)];
        k += 1;
    }
    w
}

/// Pass 2 row: = fused_stages(g, FUSED, 1, 0) bit for bit (test fused_row_equals_generic), twiddles
/// from ROW_TW. The reference of `Run::row_stages` (which fuses the row load into the first stage
/// pair) and its path for a row that needs right shifts at the load.
pub(super) fn fused_stages_row(g: &mut [[i32; 2]; GROUP]) {
    radix4_layer::<{ GROUP / 2 }>(g, |m: usize| (m != 0).then(|| ROW_TW[m]));
    row_stages_tail(g);
}

/// Stage pairs 8/9 and 10/11 of a pass 2 row (`fused_stages_row`). One copy for both forms of the
/// first stage pair.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn row_stages_tail(g: &mut [[i32; 2]; GROUP]) {
    radix4_layer::<{ GROUP / 8 }>(g, |m: usize| (m != 0).then(|| ROW_TW[16 + m]));
    radix4_layer::<{ GROUP / 32 }>(g, |_: usize| None);
}

/// Stage pair (s, s + 1) on blocks of 2H points: butterfly m of a block on points m + {0, H/2, H,
/// 3H/2}; w(m) = its twiddles W^ta, W^2ta, W^3ta, ta = (j_off + stride m) << s
/// (fused_stages_column), None = ta 0. W^0 runs without products (bit-exact: its general product is
/// exact too) so the general loop has no per-butterfly branch.
#[inline(always)]
fn radix4_layer<const H: usize>(
    g: &mut [[i32; 2]; GROUP],
    w: impl Fn(usize) -> Option<[Twiddle; 3]>,
) {
    for m in 0..H / 2 {
        match w(m) {
            None => {
                for blk in g.chunks_exact_mut(2 * H) {
                    radix4::<H, false>(blk, m, &[Twiddle { c: 0, sn: 0 }; 3]);
                }
            }
            Some(w) => {
                for blk in g.chunks_exact_mut(2 * H) {
                    radix4::<H, true>(blk, m, &w);
                }
            }
        }
    }
}

/// The radix-4 DIF butterfly (derivation at fused_stages_column) on blk[m + {0, H/2, H, 3H/2}]
/// before the twiddle products: y0 = A + B (stored to its point), returns [y1, y2, y3] = [A - B, C
/// + D, C - D] for the products with W^2ta, W^ta, W^3ta.
#[inline(always)]
fn radix4_sums<const H: usize>(blk: &mut [[i32; 2]], m: usize) -> ([usize; 3], [[i32; 2]; 3]) {
    let h2 = H / 2;
    let (p0, p1, p2, p3) = (m, m + h2, m + H, m + H + h2);
    let (y0, y) = radix4_point_sums(blk[p0], blk[p1], blk[p2], blk[p3]);
    blk[p0] = y0;
    ([p1, p2, p3], y)
}

/// `radix4_sums` of the four points a0..a3: (y0, [y1, y2, y3]) = (A + B, [A - B, C + D, C - D]).
#[inline(always)]
pub(super) fn radix4_point_sums(
    a0: [i32; 2],
    a1: [i32; 2],
    a2: [i32; 2],
    a3: [i32; 2],
) -> ([i32; 2], [[i32; 2]; 3]) {
    let (sa, sb) = ([a0[0] + a2[0], a0[1] + a2[1]], [a1[0] + a3[0], a1[1] + a3[1]]);
    // C = a0 - a2, D = (a1 - a3)(-j) = [im, -re] of a1 - a3
    let (c, d) = ([a0[0] - a2[0], a0[1] - a2[1]], [a1[1] - a3[1], a3[0] - a1[0]]);
    (
        [sa[0] + sb[0], sa[1] + sb[1]],
        [[sa[0] - sb[0], sa[1] - sb[1]], [c[0] + d[0], c[1] + d[1]], [c[0] - d[0], c[1] - d[1]]],
    )
}

/// One radix-4 DIF butterfly with the twiddles w = [W^ta, W^2ta, W^3ta]: y1 = (A - B) w[1], y2 = (C
/// + D) w[0], y3 = (C - D) w[2]; MUL = false: all twiddles W^0.
#[inline(always)]
fn radix4<const H: usize, const MUL: bool>(blk: &mut [[i32; 2]], m: usize, w: &[Twiddle; 3]) {
    let ([p1, p2, p3], [y1, y2, y3]) = radix4_sums::<H>(blk, m);
    if MUL {
        blk[p1] = w[1].mul(y1);
        blk[p2] = w[0].mul(y2);
        blk[p3] = w[2].mul(y3);
    } else {
        blk[p1] = y1;
        blk[p2] = y2;
        blk[p3] = y3;
    }
}

/// Q15 table value (|v| <= 2^15) -> the Q31 twiddle component: v << 16, +1 (2^31) saturated to
/// i32::MAX. Same twiddle values as the Q15 table (no new precision): the Q31 form only feeds the
/// 32 x 32 -> high-32 products.
pub(super) const fn q31(v: i32) -> i32 {
    let w = (v as i64) << 16;
    if w > i32::MAX as i64 { i32::MAX } else { w as i32 }
}

/// q31(+-v) for a table value v <= 32768 (the u32 shift wraps 32768 to 2^31: minus 1 = i32::MAX,
/// negated = i32::MIN).
#[inline(always)]
pub(super) fn q31_signed(v: u16, neg: bool) -> i32 {
    let w = u32::from(v) << 16;
    (if neg { w.wrapping_neg() } else { w.wrapping_sub(u32::from(v >> 15)) }) as i32
}

/// A Q31 twiddle W^t: cos / sin of the Q15 table, << 16 (q31). Butterflies with W^0 skip the
/// products (radix4_layer; about half of pass 2's butterflies).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Twiddle {
    pub(super) c: i32,
    pub(super) sn: i32,
}

/// Arm SMMULR: high 32 bits of a b, rounded (the plain i64 form below compiles to one SMMULR).
#[inline(always)]
fn smmulr(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b) + 0x8000_0000) >> 32) as i32
}

/// Arm SMMLAR: high 32 bits of (acc << 32) + a b, rounded (one SMMLAR). wrapping_add mirrors the
/// instruction; inside the FFT domain (|acc|, |a| < 2^31, |b| <= 2^31) the sum stays < 2^62.5, so
/// it never wraps.
#[inline(always)]
fn smmlar(acc: i32, a: i32, b: i32) -> i32 {
    (((i64::from(acc) << 32).wrapping_add(i64::from(a) * i64::from(b)) + 0x8000_0000) >> 32) as i32
}

impl Twiddle {
    /// The reference twiddle of angle `t` (the host tests compare the table forms below to it; the
    /// firmware uses those).
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn of(t: usize) -> Twiddle {
        Twiddle { c: q31(cos_q(t)), sn: q31(sin_q(t)) }
    }

    /// = `of(t)` for t < QUARTER: sin = table[t], cos = table[QUARTER - t] (only t = 0 reaches the
    /// saturated 32768).
    #[inline(always)]
    pub(super) fn first_quadrant(t: usize) -> Twiddle {
        debug_assert!(t < QUARTER);
        let t = t & (QUARTER - 1);
        Twiddle { c: q31_signed(SIN_Q[QUARTER - t], false), sn: q31_signed(SIN_Q[t], false) }
    }

    /// = `of(t)` for t < 2 QUARTER: quadrant 1 = (sin b, cos -a) for y = t - QUARTER, a = sin y, b
    /// = cos y from the table (a negated 32768 does not occur: -a, a < 32768).
    #[inline(always)]
    pub(super) fn below_half(t: usize) -> Twiddle {
        debug_assert!(t < 2 * QUARTER);
        let (odd, y) = (t >> 12 & 1 != 0, t & (QUARTER - 1));
        let i_sin = if odd { QUARTER - y } else { y };
        Twiddle { c: q31_signed(SIN_Q[QUARTER - i_sin], odd), sn: q31_signed(SIN_Q[i_sin], false) }
    }

    /// = `of(t)` for t < 3 QUARTER (quadrant q = t / QUARTER, y = t mod QUARTER, a = sin y, b = cos
    /// y from the table: q 0 = (sin a, cos b), 1 = (b, -a), 2 = (-a, -b); q31 of the signed value:
    /// q31(32768) saturates, q31(-32768) = i32::MIN does not, and a negated 32768 never occurs
    /// below 3 QUARTER (the table's 32768 is cos 0: y = 0 and q = 2 would need t = 2 QUARTER; test
    /// pass1_twiddle_equals_of covers every t = k ta, ta < QUARTER, k = 1..=3).
    #[inline(always)]
    pub(super) fn below_three_quarters(t: usize) -> Twiddle {
        debug_assert!(t < 3 * QUARTER);
        const _: () = assert!(QUARTER == 1 << 12);
        let (q, y) = (t >> 12, t & (QUARTER - 1));
        // quadrant 1 swaps the roles of sin and cos: table index of the sine y (q even) or QUARTER
        // - y (q odd)
        let i_sin = if q == 1 { QUARTER - y } else { y };
        let (sin, cos) = (SIN_Q[i_sin], SIN_Q[QUARTER - i_sin]);
        Twiddle { c: q31_signed(cos, q != 0), sn: q31_signed(sin, q == 2) }
    }

    /// z W^t = (dr c + di sn, di c - dr sn) with Q31 twiddles: SMMULR + SMMLAR per component on 2z
    /// (2z x Q31 >> 32 = z x Q15 >> 15), two roundings per component; |re, im - the exact Q15
    /// product rounded once| <= 1 (test q31_mul_within_one_of_exact). Q31 products make the
    /// butterfly 65 instead of 118 instructions; accuracy vs the f64 reference is that of the exact
    /// path. Needs |z| < 2^30 (2z fits i32): fused scratch bound at FRAC. The im term uses -2dr
    /// with SMMLAR (an SMMLSR form compiles to SMMLS + SMULL). Not bit-exact to an exact-Q15
    /// product.
    /// Ties: each instruction rounds a tie toward +inf (+0x8000_0000 then >> 32); an exact product
    /// rounds the sum half away from zero. A tie hits ~1/128 of layer-1 products and moves that
    /// output by 1 scratch LSB (2^-FRAC of an arena step); no bias in a device dump.
    #[inline(always)]
    pub(super) fn mul(self, z: [i32; 2]) -> [i32; 2] {
        debug_assert!(
            z[0].unsigned_abs() < 1 << 30 && z[1].unsigned_abs() < 1 << 30,
            "fft scratch headroom {z:?}"
        );
        self.mul2([z[0] << 1, z[1] << 1])
    }

    /// `mul` of a point given doubled (`z2` = 2z, any i32): z W^t = `mul2(2z)`, with the same two
    /// roundings per component and no bit of z lost to a halving first (`pair_pf` hands in a sum of
    /// two points as it is).
    #[inline(always)]
    pub(super) fn mul2(self, z2: [i32; 2]) -> [i32; 2] {
        let [dr, di] = z2;
        [
            smmlar(smmulr(dr, self.c), di, self.sn),
            smmlar(smmulr(di, self.c), dr.wrapping_neg(), self.sn),
        ]
    }

    /// Test reference: the exact Q15 product (one rounding per component), from the Q31 twiddle.
    #[cfg(test)]
    pub(super) fn mul_exact(self, z: [i32; 2]) -> [i32; 2] {
        let q15 = |v: i32| (i64::from(v) + (1 << 15)) >> 16;
        let (c, sn) = (q15(self.c), q15(self.sn));
        let [dr, di] = [i64::from(z[0]), i64::from(z[1])];
        [shr64(dr * c + di * sn, 15) as i32, shr64(di * c - dr * sn, 15) as i32]
    }
}

/// Column j of the arena (the points j + GROUP m, m = 0..GROUP: one per row of GROUP points) into
/// the scratch, x 2^FRAC. Test reference: `fused_stages_column` reads the arena column itself.
#[cfg(test)]
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
)]
pub(super) fn column_load(arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], j: usize) {
    for (z, row) in g.iter_mut().zip(arena.chunks_exact(GROUP)) {
        let a = row[j % GROUP];
        *z = [i32::from(a[0]) << FRAC, i32::from(a[1]) << FRAC];
    }
}

/// Column j of the arena <- the scratch rounded by `k` right shifts (k = 0: exact copy).
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
)]
pub(super) fn column_store(arena: &mut [[i16; 2]; M], g: &[[i32; 2]; GROUP], j: usize, k: u32) {
    let rows = arena.chunks_exact_mut(GROUP);
    if k == 0 {
        for (row, z) in rows.zip(g) {
            row[j % GROUP] = [z[0] as i16, z[1] as i16];
        }
    } else {
        // shr(z, k) with the rounding constant hoisted: (z + 2^(k-1) - (z < 0)) >> k
        let half = 1i32 << (k - 1);
        let round = |v: i32| ((v + half + (v >> 31)) >> k) as i16;
        for (row, z) in rows.zip(g) {
            row[j % GROUP] = [round(z[0]), round(z[1])];
        }
    }
}

/// The largest |component| of the scratch.
pub(super) fn column_peak(g: &[[i32; 2]; GROUP]) -> i32 {
    g.iter().fold(0u32, |a, z| a.max(z[0].unsigned_abs()).max(z[1].unsigned_abs())) as i32
}

/// The largest |component| - (component < 0) of the scratch (one instruction per component instead
/// of an absolute value): the peak or the peak - 1.
fn column_peak_floor(g: &[[i32; 2]; GROUP]) -> i32 {
    // eight components per step (the loop control and the running max spread over four points)
    let floor = |v: i32| v ^ (v >> 31);
    g.as_flattened().as_chunks::<8>().0.iter().fold(0, |a, c| {
        let m = a.max(floor(c[0])).max(floor(c[1])).max(floor(c[2])).max(floor(c[3]));
        m.max(floor(c[4])).max(floor(c[5])).max(floor(c[6])).max(floor(c[7]))
    })
}

/// The fewest right shifts k that bring `peak` (the largest |component|) within i16::MAX after the
/// rounding of `shr`.
pub(super) fn fewest_shifts(peak: i32) -> u32 {
    let mut k = 0;
    while shr(peak, k) > i32::from(i16::MAX) {
        k += 1;
    }
    k
}

/// `fewest_shifts` of the scratch's largest |component|, which `column_peak_floor` brackets (peak =
/// floor or floor + 1): the exact scan only when the two candidates need different shifts.
pub(super) fn column_shifts(g: &[[i32; 2]; GROUP]) -> u32 {
    let floor = column_peak_floor(g);
    let k = fewest_shifts(floor);
    if shr(floor + 1, k) > i32::from(i16::MAX) { fewest_shifts(column_peak(g)) } else { k }
}
