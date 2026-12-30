//! The windowing of the FFT pre step: rectangular, Hann and FlatTop weights, folded into the arena
//! by quarter (`QuarterTerms`).

use core::ops::Range;

use super::stages::shr;
use super::{QN, QUARTER, SIN_Q, cos_q, sin_q};
use crate::fft::Window;
use crate::meas_stream::code;

const fn q16(a: f64) -> i64 {
    (a * 65536.0 + 0.5) as i64
}

/// The five flat-top coefficients (D'Antona and Ferrero 2006, as in `scipy.signal.windows.flattop`;
/// the reference model FLATTOP) in Q16.
pub(super) const FLATTOP_Q16: [i64; 5] =
    [q16(0.21557895), q16(0.41663158), q16(0.277263158), q16(0.083578947), q16(0.006947368)];
/// `flattop_weight` sums its terms in i32: sum |a_k| x 32768 (|cos_q| <= 32768) must stay below
/// 2^31.
const _: () = assert!(
    // FLATTOP_FITS_I32
    (FLATTOP_Q16[0] + FLATTOP_Q16[1] + FLATTOP_Q16[2] + FLATTOP_Q16[3] + FLATTOP_Q16[4]) * 32768
        < 1 << 31
);

/// The FlatTop weight at the table angle j.
#[inline(always)]
pub(super) fn flattop_weight(j: usize) -> i32 {
    // Unrolled i32 sum (an i64 loop with a quadrant jump per term costs ~250 cycles per weight).
    // Exact: |acc| <= sum a_k x 32768 < 2^31 (FLATTOP_FITS_I32); round(acc / 2^16) as floor(acc /
    // 2^16) + bit 15, because acc + 2^15 overflows i32 at the window centre.
    let a = |k: usize| FLATTOP_Q16[k] as i32;
    let acc = a(0) * cos_q(0) - a(1) * cos_q(j) + a(2) * cos_q(2 * j) - a(3) * cos_q(3 * j)
        + a(4) * cos_q(4 * j);
    (acc >> 16) + ((acc >> 15) & 1)
}

/// The mean sum / sum_w of a record in 1/128 code, rounded (`sum` in 1/128 code).
fn mean_of(sum: i64, sum_w: i64) -> i32 {
    (sum + sum_w / 2).div_euclid(sum_w).clamp(-128 << 7, 127 << 7) as i32
}

/// The 8K record `x` of i8 codes -> 128 (code - mean): the mean as the window over `n` points
/// weighs the record, in 1/128 code. The plain mean of a record that ends inside a period of the
/// signal is not what the window sees, and a mean rounded to a code leaves up to 1/2 code: both
/// draw a line at 0 Hz. |128 (code - mean)| <= 32640.
#[inline(never)]
pub(super) fn less_mean(x: &mut [i16], n: usize, win: Window) {
    let dj = QN / n;
    let (mut sum, mut sum_w) = (0i64, 0i32);
    let mut buf = [32768i32; FLATTOP_BLOCK];
    for (b, block) in x.chunks(FLATTOP_BLOCK).enumerate() {
        let j = b * FLATTOP_BLOCK * dj;
        match win {
            Window::Rect => {}
            Window::Hann => {
                buf.iter_mut().enumerate().for_each(|(i, w)| *w = (32768 - cos_q(j + i * dj)) >> 1);
            }
            Window::FlatTop => flattop_weights(j, dj, &mut buf),
        }
        for (&v, &w) in block.iter().zip(&buf) {
            // the weights at their full Q15: cut to fewer bits they let a strong signal into the mean
            sum += i64::from(w * i32::from(v));
            sum_w += w;
        }
    }
    let mean = mean_of(sum << 7, i64::from(sum_w));
    x.iter_mut().for_each(|v| *v = ((i32::from(*v) << 7) - mean) as i16);
}

/// 16K read 0: the mean of the record as its window sees it, taken off the folded record `z`
/// (`fold2_add`, 128 w code). The pops stream through the window, so the plain mean is not known;
/// this one differs from it only by tones inside the DC main lobe. The mean's own share of z[m] is
/// mean (w[m] + w[m + 8192]): Rect 2, Hann 1, FlatTop 2 (a0 + a2 cos 2t + a4 cos 4t), t = 2 pi m /
/// 16384. Returns the mean (1/128 code) and the block exponent of z: the Rect fold is halved (its
/// elements are even), or two full weights less the mean leave i16.
pub(super) fn less_windowed_mean(z: &mut [i16], win: Window) -> (i16, i32) {
    let sum: i32 = z.iter().map(|&v| i32::from(v)).sum();
    let mean = |sum_w: i64| mean_of(i64::from(sum), sum_w);
    // sum w = 16384, 8192 and 16384 a0
    match win {
        Window::Rect => {
            let mean = mean(16384);
            z.iter_mut().for_each(|v| *v = ((i32::from(*v) >> 1) - mean) as i16);
            (mean as i16, 1)
        }
        Window::Hann => {
            let mean = mean(8192);
            z.iter_mut().for_each(|v| *v = (i32::from(*v) - mean) as i16);
            (mean as i16, 0)
        }
        Window::FlatTop => {
            let mean = mean(FLATTOP_Q16[0] >> 2);
            let a = |k: usize| FLATTOP_Q16[k] as i32;
            for (m, v) in z.iter_mut().enumerate() {
                // Q15 of half the weight pair, rounded: inside FLATTOP_FITS_I32
                let pair = a(0) * 32768 + a(2) * cos_q(2 * m) + a(4) * cos_q(4 * m);
                let w = shr(pair, 16);
                *v = (i32::from(*v) - shr(w * mean, 14)) as i16;
            }
            (mean as i16, 0)
        }
    }
}

/// What takes the mean off the points of the 16K read 1 (`dif4_add`, 32 w code) once they are
/// rotated by e^(-jt), t = 2 pi m / 16384, in Q15. Of a constant the quarters' sum leaves only the
/// window's terms cos t and cos 3t: Hann -1, FlatTop -2 a1 - 2 a3 e^(-4jt), Rect nothing.
#[derive(Clone, Copy)]
pub(super) struct ReadOneDc {
    constant: i32,
    /// The amplitude of e^(-4jt), 0 without that term.
    fourth: i32,
}

impl ReadOneDc {
    pub(super) fn new(mean_q7: i16, win: Window) -> Self {
        let mean = i32::from(mean_q7);
        let (constant, fourth) = match win {
            Window::Rect => (0, 0),
            Window::Hann => (mean << 13, 0),
            Window::FlatTop => (
                (FLATTOP_Q16[1] as i32 * mean) >> 2,
                // Q2: with the cosine's Q15 and shr 2 it is Q15
                shr(FLATTOP_Q16[3] as i32 * mean, 15),
            ),
        };
        Self { constant, fourth }
    }

    /// [re, im] for the point `m`.
    #[inline(always)]
    pub(super) fn at(self, m: usize) -> [i32; 2] {
        if self.fourth == 0 {
            return [self.constant, 0];
        }
        let term = |v: i32| (self.fourth * v) >> 2;
        [self.constant + term(cos_q(4 * m)), -term(sin_q(4 * m))]
    }
}

/// The 8K window step in place: x[n] = shr(w[n] x[n], 15) over the whole record (N = x.len() >= 2, a
/// power of two, w[N - n] == w[n]); returns sum w as an i32 (N <= 16384 weights of |w| <= 32768 +
/// 1). n = 0 and n = N / 2 (weights `w0`, `wh`) have no mirror partner; `pairs` gets the two halves
/// of x and runs the pairs n, N - n (n = 1..N / 2) with `window_pairs`: one weight serves two
/// samples, which the loads cannot do (their pops come in stream order).
#[inline(always)]
pub(super) fn window_in_place(
    x: &mut [i16],
    w0: i32,
    wh: i32,
    pairs: impl FnOnce(&mut [i16], &mut [i16]) -> i32,
) -> i64 {
    let (lo, hi) = x.split_at_mut(x.len() / 2);
    lo[0] = shr(w0 * i32::from(lo[0]), 15) as i16;
    hi[0] = shr(wh * i32::from(hi[0]), 15) as i16;
    i64::from(w0 + wh + pairs(lo, hi))
}

/// `window_in_place` with the Hann weights w[n] = (32768 - cos(2 pi n / N)) >> 1; N = x.len() a
/// power of two, 2..=QN. The pairs in two runs, one per table quadrant of the cosine (n <= N / 4:
/// T[QUARTER - j], above: -T[j - QUARTER], j = n QN / N), so no quadrant test per pair; the table
/// index is in 0..QUARTER in both runs (masked: no bound test either).
#[inline(always)]
pub(super) fn apply_window_hann(x: &mut [i16]) -> i64 {
    let half = x.len() / 2;
    let st = QN / x.len();
    let t = |j: usize| i32::from(SIN_Q[..QUARTER][j & (QUARTER - 1)]);
    let quarter = half / 2;
    let (w0, wh) = ((32768 - cos_first_half(0)) >> 1, (32768 - cos_first_half(half * st)) >> 1);
    window_in_place(x, w0, wh, |lo, hi| {
        window_pairs(lo, hi, 1..quarter + 1, |n| (32768 - t(QUARTER - n * st)) >> 1)
            + window_pairs(lo, hi, quarter + 1..half, |n| (32768 + t(n * st - QUARTER)) >> 1)
    })
}

/// The mirror pairs n, N - n of `window_in_place` for n in `run` (inside 1..N / 2; lo = x[..N / 2],
/// hi = x[N / 2..], x[N - n] = hi[N / 2 - n]); returns the sum of their weights. A plain index
/// loop: a zip with a reversed iterator compiles to an iterator state machine per sample on the
/// device build (cycle proxy: +50 % for this loop).
#[inline(always)]
pub(super) fn window_pairs(
    lo: &mut [i16],
    hi: &mut [i16],
    run: Range<usize>,
    w: impl Fn(usize) -> i32,
) -> i32 {
    let half = lo.len().min(hi.len());
    let (lo, hi) = (&mut lo[..half], &mut hi[..half]);
    let mut sum = 0;
    for n in run.start.max(1)..run.end.min(half) {
        let wn = w(n);
        lo[n] = shr(wn * i32::from(lo[n]), 15) as i16;
        hi[half - n] = shr(wn * i32::from(hi[half - n]), 15) as i16;
        sum += 2 * wn;
    }
    sum
}

/// cos(2 pi j / QN) in Q15 for j <= 2 QUARTER (the first half period: one table read, the sign from
/// the quadrant), = cos_q(j) (test pre_twiddles_equal_cos_sin).
#[inline(always)]
pub(super) fn cos_first_half(j: usize) -> i32 {
    debug_assert!(j <= 2 * QUARTER);
    // min: the table bound for the compiler (j - QUARTER <= QUARTER by the contract)
    if j <= QUARTER {
        i32::from(SIN_Q[QUARTER - j])
    } else {
        -i32::from(SIN_Q[(j - QUARTER).min(QUARTER)])
    }
}

/// What one 16K read makes of the pops of one quarter of the record: pop n goes to point n mod
/// y.len() of the arena as the term shr(w[n] code, SHIFT).
trait QuarterTerms: Copy {
    type Point;
    const SHIFT: u32;
    /// The pops of the first SET_QUARTERS quarters set their points (y.len() pops: the arena needs
    /// no zeroing), the later ones add to them.
    const SET_QUARTERS: usize;
    /// +1 or -1. It rides on the product (shr is sign-symmetric): as a flag it is a test per pop.
    fn sign(self) -> i32;
    fn set(point: &mut Self::Point, term: i16);
    fn add(self, point: &mut Self::Point, term: i16);
}

/// Read 0 (`fold2_add`): a point is one sample of the folded record.
#[derive(Clone, Copy)]
struct Fold2;

impl QuarterTerms for Fold2 {
    type Point = i16;
    const SHIFT: u32 = 8;
    const SET_QUARTERS: usize = 2;
    #[inline(always)]
    fn sign(self) -> i32 {
        1
    }
    #[inline(always)]
    fn set(point: &mut i16, term: i16) {
        *point = term;
    }
    #[inline(always)]
    fn add(self, point: &mut i16, term: i16) {
        *point += term;
    }
}

/// Read 1 (`dif4_add`): quarter q adds (-j)^q times its term to a complex point.
#[derive(Clone, Copy)]
struct Dif4 {
    /// 0 = re, 1 = im
    component: usize,
    sign: i32,
}

impl Dif4 {
    #[inline(always)]
    fn of_quarter(q: usize) -> Dif4 {
        let (component, sign) = match q {
            0 => (0, 1),
            1 => (1, -1),
            2 => (0, -1),
            _ => (1, 1),
        };
        Dif4 { component, sign }
    }
}

impl QuarterTerms for Dif4 {
    type Point = [i16; 2];
    const SHIFT: u32 = 10;
    const SET_QUARTERS: usize = 1;
    #[inline(always)]
    fn sign(self) -> i32 {
        self.sign
    }
    #[inline(always)]
    fn set(point: &mut [i16; 2], term: i16) {
        *point = [term, 0];
    }
    #[inline(always)]
    fn add(self, point: &mut [i16; 2], term: i16) {
        point[self.component] += term;
    }
}

/// The pops `first..first + x.len()` of a 16K record in stream order (`x` = FIFO pops,
/// meas_stream::code: low byte = signed code) onto the points `y`, one piece per record quarter of
/// `quarter` samples with the terms of `terms(q)`. One function per window, so no window test per
/// pop and each loop with its own registers and frame. Hann and FlatTop: `quarter` = QUARTER, N =
/// QN, so the table angle of sample n is n and a quarter is one quadrant of the cosine. Returns the
/// sum of the weights used, Q15.
#[inline(always)]
fn load_quarters<T: QuarterTerms>(
    first: usize,
    x: &[u16],
    y: &mut [T::Point],
    quarter: usize,
    win: Window,
    terms: impl Fn(usize) -> T,
) -> i64 {
    debug_assert!(quarter == QUARTER || matches!(win, Window::Rect));
    let end = first + x.len();
    let mut sum_w = 0i64;
    let mut n = first;
    while n < end {
        let (q, m0) = (n / quarter, n % y.len());
        let len = (quarter - n % quarter).min(end - n);
        let (xs, ys) = (&x[n - first..][..len], &mut y[m0..][..len]);
        let t = terms(q);
        let seg = match win {
            Window::Rect => rect_segment(t, xs, ys, q < T::SET_QUARTERS),
            Window::Hann => hann_segment(t, xs, ys, n),
            Window::FlatTop => flattop_segment(t, xs, ys, n),
        };
        sum_w += i64::from(seg);
        n += len;
    }
    sum_w
}

/// 16K read 0: the even bins X[2k] = sum_m z[m] W_8192^(k m) of the 16K record are the 8K real FFT
/// of the folded record z[m] = (w x)[m] + (w x)[m + 8192], m < 8192. The pops accumulate z in the
/// 8K layout (flat arena element m = part m % 2 of point m / 2, arena = 128 w code as the 8K pre);
/// the 8K path then runs without its window step. |z| <= 32768 (code -128..=127): Rect 128 (code +
/// code') in -32768..=32512; Hann w + w' <= 32768 + 1; FlatTop |w| + |w'| <= 1.0012 x 32768.
/// Returns the 16K sum_w.
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn fold2_add(first: usize, x: &[u16], z: &mut [i16], win: Window) -> i64 {
    debug_assert!(z.len() == 2 * QUARTER);
    load_quarters(first, x, z, QUARTER, win, |_| Fold2)
}

/// 16K read 1, the first stage of a 4-way split of a real record x of N = 4 POINTS samples: y[m] =
/// sum_q (-j)^q (w[n] x[n] >> 10), n = m + q POINTS; then X[4k + 1] = DFT(y[m] W_N^m)[k] / 32
/// (Rect: exactly 32 x code). The firmware's POINTS is M. |terms| <= 4096, at most 4 per point: no
/// overflow in i16.
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn dif4_add<const POINTS: usize>(
    first: usize,
    x: &[u16],
    y: &mut [[i16; 2]; POINTS],
    win: Window,
) -> i64 {
    load_quarters(first, x, y, POINTS, win, Dif4::of_quarter)
}

/// cos_q(k (j + dj i)) as a table walk: (sign, first index, index step per i) with cos = sign x
/// SIN_Q[first + step i] while k (j + dj i) stays in the table quadrant of k j (quadrant Q of the
/// angle: +T[QUARTER - off], -T[off], -T[QUARTER - off], +T[off] for Q = 0..3, off = angle mod
/// QUARTER).
#[inline(always)]
fn cos_walk(k: usize, j: usize, dj: usize) -> (i32, isize, isize) {
    let a = k * j;
    let (quad, off, step) = ((a / QUARTER) & 3, (a % QUARTER) as isize, (k * dj) as isize);
    match quad {
        0 => (1, QUARTER as isize - off, -step),
        1 => (-1, off, step),
        2 => (-1, QUARTER as isize - off, -step),
        _ => (1, off, step),
    }
}

/// Weights per `flattop_weights` call of the FlatTop loops (the fw's pop pieces are 64 long).
pub(super) const FLATTOP_BLOCK: usize = 64;

/// w[i] = flattop_weight(j0 + dj i), dj >= 1, the same i32 sum and rounding (test
/// flattop_weights_equal_weight); for an N-point record j0 = n QN / N, dj = QN / N. The block is
/// cut where the angle of a term k = 1..4 enters its next table quadrant; inside a piece each
/// cosine is a walk along the table (`cos_walk`) with its sign folded into the coefficient, two
/// terms per loop (four walks in one loop run out of registers on the device build: the per-sample
/// form costs ~75 cycles per weight in the cycle proxy, this one ~30).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn flattop_weights(j0: usize, dj: usize, w: &mut [i32]) {
    let a = |k: usize| FLATTOP_Q16[k] as i32;
    let mut done = 0;
    while done < w.len() {
        let j = j0 + dj * done;
        // A term on the start of a table quadrant (the first weight of a record, the piece after a
        // cut at an exact quadrant end) would start a descending walk on T[QUARTER]: that one
        // weight in the per-sample form, so every walk stays inside T[..QUARTER] and
        // `flattop_terms` needs no table bound test.
        if (1..=4).any(|k| (k * j).is_multiple_of(QUARTER)) {
            w[done] = flattop_weight(j);
            done += 1;
            continue;
        }
        let mut len = w.len() - done;
        for k in 1..=4 {
            // term k leaves its quadrant at the first i with k dj i >= QUARTER - (k j mod QUARTER)
            len = len.min((QUARTER - k * j % QUARTER).div_ceil(k * dj));
        }
        let piece = &mut w[done..done + len];
        let (w1, w2, w3, w4) =
            (cos_walk(1, j, dj), cos_walk(2, j, dj), cos_walk(3, j, dj), cos_walk(4, j, dj));
        // the terms of `flattop_weight`: a0 cos 0 - a1 cos j + a2 cos 2j - a3 cos 3j + a4 cos 4j
        // (partial sums inside FLATTOP_FITS_I32)
        let (c1, c2, c3, c4) = (-a(1) * w1.0, a(2) * w2.0, -a(3) * w3.0, a(4) * w4.0);
        flattop_terms(piece, false, c1, (w1.1, w1.2), c2, (w2.1, w2.2));
        flattop_terms(piece, true, c3, (w3.1, w3.2), c4, (w4.1, w4.2));
        done += len;
    }
}

/// Two terms of `flattop_weights` on a piece: out[i] = a0 cos 0 + ca T[ia] + cb T[ib] (first pair),
/// or out[i] = round(out[i] + ca T[ia] + cb T[ib]) (`last` pair; the rounding of `flattop_weight`),
/// the table indices walking by their steps. A function of its own: its loops hold two walks
/// (index, step, coefficient) in registers; inlined into `flattop_weights` the device build kept
/// them on the stack (cycle proxy: 73 cycles per weight).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn flattop_terms(
    out: &mut [i32],
    last: bool,
    ca: i32,
    (ia, sa): (isize, isize),
    cb: i32,
    (ib, sb): (isize, isize),
) {
    // The walks stay inside T[..QUARTER] (`flattop_weights`). Index and step in the top 12 bits of
    // a word (the add wraps for a descending step): the table index is word >> 20 < QUARTER, so the
    // compiler needs no bound test (2 cycles per read) and no mask (which it applied in place, with
    // a copy of the index per read).
    const TOP: u32 = 32 - QUARTER.trailing_zeros();
    let top = |v: isize| (v as u32) << TOP;
    let (mut ia, sa, mut ib, sb) = (top(ia), top(sa), top(ib), top(sb));
    let t = |i: u32| i32::from(SIN_Q[..QUARTER][(i >> TOP) as usize]);
    if !last {
        for o in out.iter_mut() {
            *o = FLATTOP_Q16[0] as i32 * 32768 + ca * t(ia) + cb * t(ib);
            (ia, ib) = (ia.wrapping_add(sa), ib.wrapping_add(sb));
        }
    } else {
        for o in out.iter_mut() {
            let acc = *o + ca * t(ia) + cb * t(ib);
            *o = (acc >> 16) + ((acc >> 15) & 1);
            (ia, ib) = (ia.wrapping_add(sa), ib.wrapping_add(sb));
        }
    }
}

/// `window_in_place` with the FlatTop weights (`flattop_weights`, a block of FLATTOP_BLOCK pairs at
/// a time); N = x.len() a power of two, 2..=QN. A function of its own: the weight block stays out
/// of `compute`'s frame.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn apply_window_flattop(x: &mut [i16]) -> i64 {
    let dj = QN / x.len();
    window_in_place(x, flattop_weight(0), flattop_weight(QN / 2), |lo, hi| {
        let half = lo.len();
        let mut buf = [0i32; FLATTOP_BLOCK];
        let (mut sum, mut n0) = (0, 1);
        while n0 < half {
            let l = (half - n0).min(FLATTOP_BLOCK);
            flattop_weights(n0 * dj, dj, &mut buf[..l]);
            sum += window_pairs(lo, hi, n0..n0 + l, |n| buf[(n - n0) % FLATTOP_BLOCK]);
            n0 += l;
        }
        sum
    })
}

/// One segment of `load_quarters`: the pops `x` onto their points `y`, weight of pop i = `w(i)`;
/// returns the sum of the weights (i32: at most QUARTER weights of |w| <= 32768 + 1). `set`: a
/// quarter below SET_QUARTERS (sign +1).
#[inline(always)]
fn add_segment<T: QuarterTerms>(
    t: T,
    x: &[u16],
    y: &mut [T::Point],
    set: bool,
    w: impl Fn(usize) -> i32,
) -> i32 {
    let mut sum = 0i32;
    // index loops over the common length: a weight read from a slice of that length
    // (`hann_segment`) needs no bound test
    let n = x.len().min(y.len());
    let (x, y) = (&x[..n], &mut y[..n]);
    if set {
        for i in 0..n {
            let w = w(i);
            sum += w;
            T::set(&mut y[i], shr(w * i32::from(code(x[i])), T::SHIFT) as i16);
        }
    } else {
        for i in 0..n {
            let w = w(i);
            sum += w;
            t.add(&mut y[i], shr(w * i32::from(code(x[i])) * t.sign(), T::SHIFT) as i16);
        }
    }
    sum
}

/// `add_segment` with the Rect weight 32768: shr(32768 code, SHIFT) = (32768 >> SHIFT) code exactly
/// (no rounding step per pop).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn rect_segment<T: QuarterTerms>(t: T, x: &[u16], y: &mut [T::Point], set: bool) -> i32 {
    let n = x.len().min(y.len());
    let pops = x[..n].iter().zip(&mut y[..n]);
    if set {
        for (&v, point) in pops {
            T::set(point, i16::from(code(v)) * (32768 >> T::SHIFT) as i16);
        }
    } else {
        let scale = ((32768 >> T::SHIFT) * t.sign()) as i16;
        for (&v, point) in pops {
            t.add(point, i16::from(code(v)) * scale);
        }
    }
    32768 * n as i32
}

/// `add_segment` with the Hann weights (32768 - cos(2 pi n / QN)) >> 1 from sample `n0` of the 16K
/// record on, inside one quarter. The cosine is a walk along the table (`cos_walk`) = a slice of it
/// as long as the segment, read forwards or backwards: no table bound test per pop. One loop per
/// quarter: as a factor in the loop the sign costs a multiply and a stack slot on the device build.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn hann_segment<T: QuarterTerms>(t: T, x: &[u16], y: &mut [T::Point], n0: usize) -> i32 {
    let n = x.len().min(y.len());
    let (x, y) = (&x[..n], &mut y[..n]);
    let (_, first, _) = cos_walk(1, n0, 1);
    let first = first as usize;
    let set = |q: usize| q < T::SET_QUARTERS;
    let up = || &SIN_Q[first..][..n];
    let down = || &SIN_Q[first + 1 - n..][..n]; // read from its end
    match (n0 / QUARTER) & 3 {
        0 => {
            let cos = down();
            add_segment(t, x, y, set(0), |i| (32768 - i32::from(cos[n - 1 - i])) >> 1)
        }
        1 => {
            let cos = up();
            add_segment(t, x, y, set(1), |i| (32768 + i32::from(cos[i])) >> 1)
        }
        2 => {
            let cos = down();
            add_segment(t, x, y, set(2), |i| (32768 + i32::from(cos[n - 1 - i])) >> 1)
        }
        _ => {
            let cos = up();
            add_segment(t, x, y, set(3), |i| (32768 - i32::from(cos[i])) >> 1)
        }
    }
}

/// `add_segment` with the FlatTop weights from sample `n0` of the 16K record on: the weights of a
/// block from `flattop_weights`, then the block's pops. A function of its own: the weight block
/// stays out of `load`'s frame.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn flattop_segment<T: QuarterTerms>(t: T, x: &[u16], y: &mut [T::Point], n0: usize) -> i32 {
    let len = x.len().min(y.len());
    let set = n0 / QUARTER < T::SET_QUARTERS;
    let mut buf = [0i32; FLATTOP_BLOCK];
    let (mut sum, mut done) = (0, 0);
    while done < len {
        let l = (len - done).min(FLATTOP_BLOCK);
        flattop_weights(n0 + done, 1, &mut buf[..l]);
        let (xs, ys) = (&x[done..done + l], &mut y[done..done + l]);
        sum += add_segment(t, xs, ys, set, |i| buf[i % FLATTOP_BLOCK]);
        done += l;
    }
    sum
}
