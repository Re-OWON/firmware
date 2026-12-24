//! MCU FFT shadow: the spectrum of a held record computed on the MCU in the 16 KB arena (take.rs
//! ARENA_POINTS = 4096 complex points of i16), one compute step per main-loop pass
//! (`take::Step::Compute`, FFT_COMPUTE_STEPS per read).
//!
//! Core: 4096-point complex radix-2 DIF FFT, natural order in, bit-reversed out, twiddles from one
//! Q15 quarter-wave sine table (period 16384, serves 8K, 16K and the 4096-point core by stride),
//! used as Q31 (q31) in the products. The 12 stages run as two fused passes of six (radix-4 pairs;
//! 64 = 2^FUSED points each, i32 scratch with FRAC = 8 fraction bits, each twiddle product within 1
//! scratch LSB = 2^-FRAC of an arena step of exact, Twiddle::mul): pass 1 = stages 0-5 on each
//! column j + 64 m (the DIF sub-FFTs of the first six stages), stored rounded ONCE to that column's
//! full i16 range (per-column shift k_j; the read's exponent = max k_j); pass 2 = stages 6-11 on
//! each row of 64 (each element aligned to the read's exponent at load) and, still in i32, the bin
//! powers (8K: the real split pairs row b with the row of the conjugate bins), written back into
//! the bins' own arena slots as monotone u32 pseudo-floats (`pf_enc`, 2^-25 relative). Post folds
//! them in bin order.
//! Why i32: an i16 path (block-shifted i16 stages 0-5 + one full-scale i16 store of the output)
//! loses the 8K FFT's ~90 dB tone-to-floor range: floor bins at -82..-90 dBFS under a -6.6 dBFS
//! tone came out 0.08 dB high on average, valley columns up to 0.56 dB (12 codes) above an f64
//! reference. With i32 throughout and no output store the error is at most 2.8 codes (tests
//! small_tone_floor, ramp_floor_exact).
//! - 8K (one read): the DMA puts sample 2k / 2k+1 into re / im of point k; pre = window x code >> 8
//!   (arena = 128 w code); 12 stages; post = bit-reversed read + real split X[k] = E[k] + W_8192^k
//!   O[k] (bins 0..4095, Nyquist dropped). Each conjugate pair (k, M - k) shares one twiddle
//!   product T = W_8192^k O in the i32 scratch (`pair_pf`): X[k] = E + T, X[M - k] = conj(E - T),
//!   within ~2.5 scratch LSB of exact (the FFT need not be bit-exact to a 64-bit pair power).
//! - 16K (reads 0, 1): read 0 folds z[m] = (w code >> 8)[m] + (w code >> 8)[m + 8192] into the 8K
//!   layout (`fold2_add`, arena = 128 w code) and runs the 8K real path without its window step:
//!   X[2k] = Z_8192[k], the even bins. Read 1: the pops accumulate y[m] = sum_q (-j)^q (w code >>
//!   10)[m + 4096 q] (`dif4_add`, arena = 32 w code); pre = twiddle W_16384^m; 12 stages; post =
//!   bins 4k + 1 for k < 2048 and the bins 4k + 3 (real record: X[N - n] = conj X[n]), so two reads
//!   cover the bins.
//!
//! Post converts the bins to power codes (1/64 octave of power, 0 = full-scale sine on a bin centre
//! = 0 dBFS as the float reference model, FLOOR_CODE = its -200 dB floor) and folds them into the
//! 300 view columns (column c = max of bins floor(c B / 300) .. floor((c + 1) B / 300) - 1, as the
//! reference model) and the peak (bins >= 1). Only the column / peak maxima take a logarithm
//! (monotone), so post costs one log2 per column per read.
//! The compute functions carry `#[optimize(speed)]` on the device build (`target_os = "none"`; the
//! crate builds with opt-level "s", and the attribute is only stable from rustc 1.101, the host
//! tests also build on older stable).

use crate::fft::Window;
use crate::meas_stream::code;
use crate::take::{ARENA_POINTS, FftSize};

/// Complex points of the core FFT (= the arena).
pub const M: usize = ARENA_POINTS;
const LOG2_M: u32 = 12;
/// View columns (c < 300).
pub const COLUMNS: usize = 300;
/// Power code of an empty bin: -200 dB (ref_fft FLOOR_DB) in 1/64 octave = -200 / (10 log10 2) x 64.
pub const FLOOR_CODE: i16 = -4252;
/// Displayed span of the view (the FPGA fold's rule): span = B >> zoom bins (B = N / 2), zoom
/// clamped so a column covers >= 1 bin (span >= 512), start clamped to B - span; column of bin k =
/// ((k - start) x 300) >> log2 span, bins below start or at column >= 300 ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fold {
    pub start: u16,
    pub zoom: u8,
}

impl Fold {
    /// log2 of the span (bins across the 300 columns) of a spectrum of 2^log2_b bins: B >> zoom, zoom clamped so a
    /// column covers >= 1 bin.
    #[inline(always)]
    pub fn log2_span(self, log2_b: u32) -> u32 {
        log2_b - u32::from(self.zoom).min(log2_b - 9)
    }

    /// (start, log2 span) for a spectrum of 2^log2_b bins.
    fn span(self, log2_b: u32) -> (usize, u32) {
        let l = self.log2_span(log2_b);
        (self.start.min(((1u32 << log2_b) - (1 << l)) as u16) as usize, l)
    }

    /// The start bin the view shows for an `n`-point FFT (n = 2^k >= 1024): `start` clamped to B - span.
    pub fn clamped_start(self, n: u32) -> u16 {
        self.span(n.trailing_zeros() - 1).0 as u16
    }
}

/// Bins of the DC main lobe left out of the peak search: rect 0, Hann 0-1, flat-top 0-4.
pub fn dc_bins(win: Window) -> usize {
    match win {
        Window::Rect => 1,
        Window::Hann => 2,
        Window::FlatTop => 5,
    }
}

/// Period of the sine table in index units (2 pi = QN).
pub(crate) const QN: usize = 16384;
const QUARTER: usize = QN / 4;

const fn sin_table() -> [u16; QUARTER + 1] {
    let mut t = [0u16; QUARTER + 1];
    let mut i = 0;
    while i <= QUARTER {
        let x = core::f64::consts::PI / 2.0 * i as f64 / QUARTER as f64;
        // Taylor series of sin on [0, pi/2]: term 25 < 1e-17.
        let (mut sum, mut term, mut k) = (0.0, x, 1);
        while k < 30 {
            sum += term;
            term = -term * x * x / ((k + 1) * (k + 2)) as f64;
            k += 2;
        }
        t[i] = (sum * 32768.0 + 0.5) as u16;
        i += 1;
    }
    t
}

/// sin(2 pi i / 16384) in Q15 (32768 = 1), i = 0..=4096 (flash, 8 KB).
static SIN_Q: [u16; QUARTER + 1] = sin_table();

/// sin(2 pi j / QN) in Q15, any j. Inlined: an out-of-line call per butterfly / window sample cost ~70 cycles
/// on the device.
#[inline(always)]
pub(crate) fn sin_q(j: usize) -> i32 {
    // Branch-free (a quadrant match compiles to a jump table per lookup): odd quadrants mirror the
    // index (QUARTER - i, 1..=QUARTER), quadrants 2 / 3 negate.
    let (q, i) = ((j / QUARTER) & 3, j % QUARTER);
    let v = i32::from(SIN_Q[if q & 1 == 0 { i } else { QUARTER - i }]);
    let neg = -((q >> 1) as i32); // 0 or -1
    (v ^ neg) - neg
}

#[inline(always)]
pub(crate) fn cos_q(j: usize) -> i32 {
    sin_q(j + QUARTER)
}

/// y (cos - j sin) for a point y = [re, im] and Q15 c, s (|c|, |s| <= 32768): [shr(re c + im s, 15), shr(im c - re s, 15)].
/// Both sums are one packed 16-bit dot product (re / im and c / s as the halfwords of a word) when c and s fit i16;
/// +32768 does not (W^0 and W^-j: the plain products).
#[inline(always)]
fn rotate(y: [i16; 2], c: i32, s: i32) -> [i16; 2] {
    let (yr, yi) = (i32::from(y[0]), i32::from(y[1]));
    let (tr, ti) = if c == 32768 || s == 32768 {
        (yr * c + yi * s, yi * c - yr * s)
    } else {
        let pack = |lo: i32, hi: i32| u32::from(lo as u16) | u32::from(hi as u16) << 16;
        let (yw, ww) = (pack(yr, yi), pack(c, s));
        (smuad(yw, ww), smusdx(ww, yw))
    };
    [shr(tr, 15) as i16, shr(ti, 15) as i16]
}

/// Arm SMUAD: a.lo b.lo + a.hi b.hi (signed halfwords).
#[cfg(target_arch = "arm")]
#[inline(always)]
fn smuad(a: u32, b: u32) -> i32 {
    // SAFETY: a register-only DSP instruction (Cortex-M4).
    unsafe { core::arch::arm::__smuad(a as i32, b as i32) }
}

/// Arm SMUSDX: a.lo b.hi - a.hi b.lo (signed halfwords).
#[cfg(target_arch = "arm")]
#[inline(always)]
fn smusdx(a: u32, b: u32) -> i32 {
    // SAFETY: as smuad.
    unsafe { core::arch::arm::__smusdx(a as i32, b as i32) }
}

/// Host models of the two instructions (same sums; the sums here stay below 2^31).
#[cfg(not(target_arch = "arm"))]
fn smuad(a: u32, b: u32) -> i32 {
    let h = |v: u32| (i32::from(v as u16 as i16), i32::from((v >> 16) as u16 as i16));
    let ((al, ah), (bl, bh)) = (h(a), h(b));
    al * bl + ah * bh
}

#[cfg(not(target_arch = "arm"))]
fn smusdx(a: u32, b: u32) -> i32 {
    let h = |v: u32| (i32::from(v as u16 as i16), i32::from((v >> 16) as u16 as i16));
    let ((al, ah), (bl, bh)) = (h(a), h(b));
    al * bh - ah * bl
}

const fn q16(a: f64) -> i64 {
    (a * 65536.0 + 0.5) as i64
}

/// Matlab flattopwin coefficients (as the reference model FLATTOP) in Q16.
const FLATTOP_Q16: [i64; 5] =
    [q16(0.21557895), q16(0.41663158), q16(0.277263158), q16(0.083578947), q16(0.006947368)];
/// `weight` sums the FlatTop terms in i32: sum |a_k| x 32768 (|cos_q| <= 32768) must stay below 2^31.
const _: () = assert!(
    // FLATTOP_FITS_I32
    (FLATTOP_Q16[0] + FLATTOP_Q16[1] + FLATTOP_Q16[2] + FLATTOP_Q16[3] + FLATTOP_Q16[4]) * 32768
        < 1 << 31
);

/// Window weight of sample n of an N-point record in Q15 (32768 = 1; FlatTop dips slightly below 0), periodic form as
/// ref_fft `window` (w[n] of cos(2 pi n / N)). N = a power of two, 4..=16384. Symmetric: w[N - n] == w[n] exactly
/// (the table is mirrored per quadrant; test window_symmetric), `pre` computes each pair once.
#[inline(always)]
fn weight(win: Window, n: usize, n_len: usize) -> i32 {
    let j = n * (QN / n_len);
    match win {
        Window::Rect => 32768,
        Window::Hann => (32768 - cos_q(j)) >> 1,
        Window::FlatTop => flattop_weight(j),
    }
}

/// The FlatTop weight at the table angle j.
#[inline(always)]
fn flattop_weight(j: usize) -> i32 {
    // Unrolled i32 sum (measured: the i64 loop with a quadrant jump per term cost
    // ~250 cycles per weight on the unit). Exact: |acc| <= sum a_k x 32768 < 2^31 (FLATTOP_FITS_I32);
    // round(acc / 2^16) as floor(acc / 2^16) + bit 15, because acc + 2^15 overflows i32 at the window centre.
    let a = |k: usize| FLATTOP_Q16[k] as i32;
    let acc = a(0) * cos_q(0) - a(1) * cos_q(j) + a(2) * cos_q(2 * j) - a(3) * cos_q(3 * j)
        + a(4) * cos_q(4 * j);
    (acc >> 16) + ((acc >> 15) & 1)
}

/// x[n] = (w[n] x[n]) >> 8 over the whole record (N = x.len() >= 2, weight `w` symmetric: w[N - n] == w[n]); returns
/// sum w. |w code| <= 32768 x 128: x <= 16384. n = 0 and n = N / 2 have no mirror partner; the pairs n, N - n (n =
/// 1..N / 2) walk the two halves towards the centre (no edge test per sample). The sum is an i32 (N <= 16384 weights
/// of |w| <= 32768 + 1 < 2^30).
#[cfg(test)]
fn apply_window(x: &mut [i16], w: impl Fn(usize) -> i32) -> i64 {
    let half = x.len() / 2;
    let (w0, wh) = (w(0), w(half));
    x[0] = shr(w0 * i32::from(x[0]), 8) as i16;
    x[half] = shr(wh * i32::from(x[half]), 8) as i16;
    let mut sum = w0 + wh;
    // x[N - n] = hi[half - n]. Plain index loops: a zip with a reversed iterator compiled to a per-sample iterator
    // state machine on the device build (cycle proxy: +50 % for this loop).
    let (lo, hi) = x.split_at_mut(half);
    let hi = &mut hi[..half];
    for n in 1..half {
        let wn = w(n);
        lo[n] = shr(wn * i32::from(lo[n]), 8) as i16;
        hi[half - n] = shr(wn * i32::from(hi[half - n]), 8) as i16;
        sum += 2 * wn;
    }
    i64::from(sum)
}

/// `apply_window` with the Rect weight 32768: shr(32768 x, 8) = 128 x exactly, for every sample. Two samples per 32-bit
/// word, four words per step: the low 16 bits of x << 7 are the sample's bits 8..0 at 15..7, so both halves of the
/// word take one mask and one shift (bit for bit the per-sample form; test rect_window_words_equal_samples).
#[inline(always)]
fn apply_window_rect(x: &mut [i16]) -> i64 {
    let n = x.len();
    let (blocks, rest) = x.as_chunks_mut::<8>();
    for b in blocks {
        let word = b.as_mut_ptr().cast::<u32>();
        let scale = |i: usize| {
            // SAFETY: `b` is 16 bytes of plain integers, word i < 4 of them read and written as one unaligned u32
            // (the same mask and shift on either half: no byte order in it). A safe form from the two halves is
            // compiled back to halfword loads and stores (cycle proxy: 10 instead of 6 cycles per sample pair).
            unsafe {
                word.add(i).write_unaligned((word.add(i).read_unaligned() & 0x01ff_01ff) << 7);
            }
        };
        scale(0);
        scale(1);
        scale(2);
        scale(3);
    }
    for v in rest {
        *v = (i32::from(*v) << 7) as i16;
    }
    32768 * n as i64
}

/// `apply_window` with the Hann weights w[n] = (32768 - cos(2 pi n / N)) >> 1 = weight(Hann, n, N); N = x.len() a
/// power of two, 2..=QN. The pairs n, N - n in two runs, one per table quadrant of the cosine (n <= N / 4: T[QUARTER -
/// j], above: -T[j - QUARTER], j = n QN / N), so no quadrant test per pair; the table index is in 0..QUARTER in both
/// runs (masked: no bound test either).
#[inline(always)]
fn apply_window_hann(x: &mut [i16]) -> i64 {
    let half = x.len() / 2;
    let st = QN / x.len();
    let (w0, wh) = ((32768 - cos_first_half(0)) >> 1, (32768 - cos_first_half(half * st)) >> 1);
    x[0] = shr(w0 * i32::from(x[0]), 8) as i16;
    x[half] = shr(wh * i32::from(x[half]), 8) as i16;
    let (lo, hi) = x.split_at_mut(half);
    let hi = &mut hi[..half];
    let t = |j: usize| i32::from(SIN_Q[..QUARTER][j & (QUARTER - 1)]);
    let quarter = half / 2;
    let sum = w0
        + wh
        + window_pairs(lo, hi, 1, quarter + 1, |n| (32768 - t(QUARTER - n * st)) >> 1)
        + window_pairs(lo, hi, quarter + 1, half, |n| (32768 + t(n * st - QUARTER)) >> 1);
    i64::from(sum)
}

/// The mirror pairs n, N - n of `apply_window` for n in `from..to` (inside 1..N / 2; lo = x[..N / 2], hi = x[N / 2..],
/// x[N - n] = hi[N / 2 - n]); returns the sum of their weights.
#[inline(always)]
fn window_pairs(
    lo: &mut [i16],
    hi: &mut [i16],
    from: usize,
    to: usize,
    w: impl Fn(usize) -> i32,
) -> i32 {
    let half = lo.len().min(hi.len());
    let (lo, hi) = (&mut lo[..half], &mut hi[..half]);
    let mut sum = 0;
    for n in from.max(1)..to.min(half) {
        let wn = w(n);
        lo[n] = shr(wn * i32::from(lo[n]), 8) as i16;
        hi[half - n] = shr(wn * i32::from(hi[half - n]), 8) as i16;
        sum += 2 * wn;
    }
    sum
}

/// cos(2 pi j / QN) in Q15 for j <= 2 QUARTER (the first half period: one table read, the sign from the quadrant),
/// = cos_q(j) (test cos_first_half_equals_cos_q).
#[inline(always)]
fn cos_first_half(j: usize) -> i32 {
    debug_assert!(j <= 2 * QUARTER);
    // min: the table bound for the compiler (j - QUARTER <= QUARTER by the contract)
    if j <= QUARTER {
        i32::from(SIN_Q[QUARTER - j])
    } else {
        -i32::from(SIN_Q[(j - QUARTER).min(QUARTER)])
    }
}

/// 4-way first stage, read `r` of 4 (N = 4 x M points of a real record x, M = `y.len()`): y_r[m] +=
/// sum_q (-j)^(q r) (w[n] x[n] >> 10), n = m + q M; then X[4k + r] = DFT_M(y_r[m] W_N^(m r))[k] /
/// 32 (Rect: exactly 32 x code).
/// `x` = FIFO pops (meas_stream::code: low byte = signed code) of elements `first..first + x.len()`
/// of the read (stream order n = q M + m), in stream order: the pop of q = 0 sets its point (`y`
/// needs no zeroing before read r), the pops of q = 1..3 add to it. |terms| <= 4096, at most 4 per
/// point: no overflow in i16. Returns the sum of the weights used, Q15.
#[cfg_attr(target_os = "none", optimize(speed))]
fn dif4_add(r: u8, first: usize, x: &[u16], y: &mut [[i16; 2]], win: Window) -> i64 {
    let m_len = y.len();
    let end = first + x.len();
    let mut sum_w = 0i64;
    let mut n = first;
    while n < end {
        // One segment = the pops of one q (n = q M + m): (q r) mod 4 fixes the component and the sign for all of it.
        let (q, m0) = (n / m_len, n % m_len);
        let len = (m_len - m0).min(end - n);
        // the sign as a factor +-1: -shr(v, 10) = shr(-v, 10) (shr is sign-symmetric), so it rides on the product
        // (one multiply per pop; as a flag the out-of-line loops tested it per pop: +2 cycles)
        let (component, sign) = match (q * r as usize) % 4 {
            0 => (0, 1),
            1 => (1, -1),
            2 => (0, -1),
            _ => (1, 1),
        };
        let (xs, ys) = (&x[n - first..][..len], &mut y[m0..m0 + len]);
        // One function per window (no window test per pop; each with its own registers and frame: inlined here,
        // a change of one window's loop cost the Hann loop 2 cycles per pop in the cycle proxy). On the 16K record
        // (N = QN: the table angle of sample n = q QUARTER + m is n itself) the Hann cosine is a walk along the
        // table (`hann_segment`).
        let table_walk = 4 * m_len == QN;
        let seg = match win {
            Window::Rect => rect_segment(xs, ys, component, sign, q == 0),
            Window::Hann if table_walk => hann_segment(xs, ys, component, sign, q, m0),
            Window::Hann => dif4_first_or_add(q == 0, xs, ys, component, sign, |i| {
                weight(Window::Hann, n + i, 4 * m_len)
            }),
            Window::FlatTop => flattop_segment(
                xs,
                ys,
                component,
                sign,
                q == 0,
                n * (QN / (4 * m_len)),
                QN / (4 * m_len),
            ),
        };
        sum_w += i64::from(seg);
        n += len;
    }
    sum_w
}

/// cos_q(k (j + dj i)) as a table walk: (sign, first index, index step per i) with cos = sign x SIN_Q[first + step i]
/// while k (j + dj i) stays in the table quadrant of k j (quadrant Q of the angle: +T[QUARTER - off], -T[off],
/// -T[QUARTER - off], +T[off] for Q = 0..3, off = angle mod QUARTER).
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
const FLATTOP_BLOCK: usize = 64;

/// w[i] = the FlatTop weight at the table angle j0 + dj i (dj >= 1): = weight(FlatTop, n, N) for j0 = n QN / N, dj =
/// QN / N, the same i32 sum and rounding (test flattop_weights_equal_weight). The block is cut where the angle of a
/// term k = 1..4 enters its next table quadrant; inside a piece each cosine is a walk along the table (`cos_walk`)
/// with its sign folded into the coefficient, two terms per loop (four walks in one loop ran out of registers on the
/// device build: the per-sample form cost ~75 cycles per weight in the cycle proxy, this one ~30).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn flattop_weights(j0: usize, dj: usize, w: &mut [i32]) {
    let a = |k: usize| FLATTOP_Q16[k] as i32;
    let mut done = 0;
    while done < w.len() {
        let j = j0 + dj * done;
        // A term on the start of a table quadrant (the first weight of a record, the piece after a cut at an exact
        // quadrant end) would start a descending walk on T[QUARTER]: that one weight in the per-sample form, so
        // every walk stays inside T[..QUARTER] and `flattop_terms` needs no table bound test.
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
        // the terms of `weight`: a0 cos 0 - a1 cos j + a2 cos 2j - a3 cos 3j + a4 cos 4j (partial sums inside
        // FLATTOP_FITS_I32)
        let (c1, c2, c3, c4) = (-a(1) * w1.0, a(2) * w2.0, -a(3) * w3.0, a(4) * w4.0);
        flattop_terms(piece, false, c1, (w1.1, w1.2), c2, (w2.1, w2.2));
        flattop_terms(piece, true, c3, (w3.1, w3.2), c4, (w4.1, w4.2));
        done += len;
    }
}

/// Two terms of `flattop_weights` on a piece: out[i] = a0 cos 0 + ca T[ia] + cb T[ib] (first pair), or out[i] =
/// round(out[i] + ca T[ia] + cb T[ib]) (`last` pair; `weight`'s rounding), the table indices walking by their steps.
/// A function of its own: its loops hold two walks (index, step, coefficient) in registers; inlined into
/// `flattop_weights` the device build kept them on the stack (cycle proxy: 73 cycles per weight).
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
    // The walks stay inside T[..QUARTER] (`flattop_weights`). Index and step in the top 12 bits of a word (the add
    // wraps for a descending step): the table index is word >> 20 < QUARTER, so the compiler needs no bound test (2
    // cycles per read) and no mask (which it applied in place, with a copy of the index per read).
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

/// `apply_window` with the FlatTop weights (`flattop_weights`, a block of FLATTOP_BLOCK pairs n, N - n at a time);
/// N = x.len() a power of two, 2..=QN. A function of its own: the weight block stays out of `compute`'s frame.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn apply_window_flattop(x: &mut [i16]) -> i64 {
    let half = x.len() / 2;
    let dj = QN / x.len();
    let mut buf = [0i32; FLATTOP_BLOCK];
    let (lo, hi) = x.split_at_mut(half);
    let hi = &mut hi[..half];
    let (mut sum, mut n0) = (0i32, 0);
    while n0 <= half {
        let l = (half + 1 - n0).min(FLATTOP_BLOCK);
        flattop_weights(n0 * dj, dj, &mut buf[..l]);
        for (i, &wn) in buf[..l].iter().enumerate() {
            let n = n0 + i;
            if n == 0 || n == half {
                // x[0] = lo[0], x[N / 2] = hi[0]: no mirror partner
                let p = if n == 0 { &mut lo[0] } else { &mut hi[0] };
                *p = shr(wn * i32::from(*p), 8) as i16;
                sum += wn;
            } else {
                lo[n] = shr(wn * i32::from(lo[n]), 8) as i16;
                hi[half - n] = shr(wn * i32::from(hi[half - n]), 8) as i16;
                sum += 2 * wn;
            }
        }
        n0 += l;
    }
    i64::from(sum)
}

/// `dif4_segment` with the Hann weights of the 16K record, points m0.. of quarter q: = weight(Hann, q M + m, QN)
/// (test dif4_add_segments_equal_per_sample), the cosine read along the table (`cos_walk`, k = 1: one quadrant per
/// quarter, so no cut inside a segment). The walk is a slice of the table as long as the segment (read forwards or
/// backwards: no table bound test per pop), one loop per sign and direction = per quarter of the record.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn hann_segment(
    x: &[u16],
    y: &mut [[i16; 2]],
    component: usize,
    sign: i32,
    q: usize,
    m0: usize,
) -> i32 {
    debug_assert!(q < 4);
    let n = x.len().min(y.len());
    let (x, y) = (&x[..n], &mut y[..n]);
    let (cos_sign, first, step) = cos_walk(1, q * QUARTER + m0, 1);
    let first = first as usize;
    // one loop per sign of the cosine (as a factor in the loop it cost a multiply and a stack slot on the device build)
    if step < 0 {
        // T[first - i] = down[n - 1 - i]
        let down = &SIN_Q[first + 1 - n..][..n];
        if cos_sign > 0 {
            // quadrant 0 = quarter 0 of the record: the first pops of each point
            dif4_segment::<true>(x, y, 0, 1, |i| (32768 - i32::from(down[n - 1 - i])) >> 1)
        } else {
            dif4_segment::<false>(x, y, component, sign, |i| {
                (32768 + i32::from(down[n - 1 - i])) >> 1
            })
        }
    } else {
        let up = &SIN_Q[first..][..n];
        if cos_sign > 0 {
            dif4_segment::<false>(x, y, component, sign, |i| (32768 - i32::from(up[i])) >> 1)
        } else {
            dif4_segment::<false>(x, y, component, sign, |i| (32768 + i32::from(up[i])) >> 1)
        }
    }
}

/// `dif4_segment` with the Rect weight 32768: shr(32768 code, 10) = 32 code exactly (no rounding step per pop);
/// `first` = the segment of q = 0 (SET).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn rect_segment(x: &[u16], y: &mut [[i16; 2]], component: usize, sign: i32, first: bool) -> i32 {
    let n = x.len().min(y.len());
    let pops = x[..n].iter().zip(&mut y[..n]);
    if first {
        for (&v, acc) in pops {
            *acc = [i16::from(code(v)) * 32, 0];
        }
    } else {
        let scale = 32 * sign as i16;
        for (&v, acc) in pops {
            acc[component] += i16::from(code(v)) * scale;
        }
    }
    32768 * n as i32
}

/// `dif4_segment` with the FlatTop weights of the table angles j0 + dj i: the weights of a block from
/// `flattop_weights`, then the block's pops. A function of its own: the weight block stays out of `load`'s frame.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn flattop_segment(
    x: &[u16],
    y: &mut [[i16; 2]],
    component: usize,
    sign: i32,
    first: bool,
    j0: usize,
    dj: usize,
) -> i32 {
    let len = x.len().min(y.len());
    let mut buf = [0i32; FLATTOP_BLOCK];
    let (mut sum, mut done) = (0, 0);
    while done < len {
        let l = (len - done).min(FLATTOP_BLOCK);
        flattop_weights(j0 + done * dj, dj, &mut buf[..l]);
        sum += dif4_first_or_add(
            first,
            &x[done..done + l],
            &mut y[done..done + l],
            component,
            sign,
            |i| buf[i % FLATTOP_BLOCK],
        );
        done += l;
    }
    sum
}

/// `dif4_segment` of a segment of q = 0 (`first`: component 0, not negated) or of a later q.
#[inline(always)]
fn dif4_first_or_add(
    first: bool,
    x: &[u16],
    y: &mut [[i16; 2]],
    component: usize,
    sign: i32,
    w: impl Fn(usize) -> i32,
) -> i32 {
    if first {
        dif4_segment::<true>(x, y, 0, 1, &w)
    } else {
        dif4_segment::<false>(x, y, component, sign, &w)
    }
}

/// One segment of `dif4_add` (the pops `x` of one q onto their points `y`, weight of pop i = `w(i)`, `sign` = +-1):
/// acc[component] += shr(sign w code, 10); returns the sum of the weights (i32: at most M = 4096 weights of |w| <=
/// 32768 + 1). SET = the segment of q = 0 (the first pops of its points; component 0, sign 1): the point becomes
/// [term, 0], whatever it held.
#[inline(always)]
fn dif4_segment<const SET: bool>(
    x: &[u16],
    y: &mut [[i16; 2]],
    component: usize,
    sign: i32,
    w: impl Fn(usize) -> i32,
) -> i32 {
    let mut sum = 0i32;
    // index loop over the common length: a weight read from a slice of that length (`hann_segment`) needs no bound
    // test (the zip + enumerate form kept one per pop for the forward table walk)
    let n = x.len().min(y.len());
    let (x, y) = (&x[..n], &mut y[..n]);
    for i in 0..n {
        let w = w(i);
        sum += w;
        let term = shr(w * i32::from(code(x[i])) * sign, 10) as i16;
        if SET {
            y[i] = [term, 0];
        } else {
            y[i][component] += term;
        }
    }
    sum
}

/// 16K read 0: the even bins X[2k] = sum_m z[m] W_8192^(k m) of the 16K record are the 8K real FFT of the folded
/// record z[m] = (w x)[m] + (w x)[m + 8192], m < 8192. The pops accumulate z in the 8K layout (flat arena element m =
/// part m % 2 of point m / 2, arena = 128 w code as the 8K pre: one term = shr(w code, 8)); the 8K path then runs
/// without its window step. `x` = the pops `first..first + x.len()` of the record in stream order: those of n < 8192
/// set their element (no zeroing), the others add. |z| <= 32768 (code -128..=127): Rect 128 (code + code') in
/// -32768..=32512; Hann w + w' <= 32768 + 1; FlatTop |w| + |w'| <= 1.0012 x 32768. Returns the sum of the weights used
/// (Q15, the 16K sum_w).
#[cfg_attr(target_os = "none", optimize(speed))]
fn fold2_add(first: usize, x: &[u16], z: &mut [i16], win: Window) -> i64 {
    debug_assert!(z.len() == 2 * QUARTER);
    let half = 2 * QUARTER;
    let end = first + x.len();
    let mut sum_w = 0i64;
    let mut n = first;
    while n < end {
        // one segment per record quarter (N = QN: the table angle of sample n is n, one cosine quadrant per quarter)
        let len = (QUARTER - n % QUARTER).min(end - n);
        let set = n < half;
        let (xs, zs) = (&x[n - first..][..len], &mut z[n % half..][..len]);
        let seg = match win {
            Window::Rect => fold_rect(xs, zs, set),
            Window::Hann => fold_hann(xs, zs, n),
            Window::FlatTop => fold_flattop(xs, zs, set, n),
        };
        sum_w += i64::from(seg);
        n += len;
    }
    sum_w
}

/// `fold_segment` with the Rect weight 32768: shr(32768 code, 8) = 128 code exactly.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn fold_rect(x: &[u16], z: &mut [i16], set: bool) -> i32 {
    let n = x.len().min(z.len());
    let pops = x[..n].iter().zip(&mut z[..n]);
    if set {
        for (&v, acc) in pops {
            *acc = i16::from(code(v)) * 128;
        }
    } else {
        for (&v, acc) in pops {
            *acc += i16::from(code(v)) * 128;
        }
    }
    32768 * n as i32
}

/// `fold_segment` with the Hann weights of the 16K record from sample n0 on (inside one quarter): = weight(Hann, n,
/// QN) (test fold2_add_equals_per_sample), the cosine a walk along the table as `hann_segment` (quarter 0: +T
/// backwards, 1: -T forwards, 2: -T backwards, 3: +T forwards; quarters 0-1 set, 2-3 add).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn fold_hann(x: &[u16], z: &mut [i16], n0: usize) -> i32 {
    let n = x.len().min(z.len());
    let (x, z) = (&x[..n], &mut z[..n]);
    let (_, first, _) = cos_walk(1, n0, 1);
    let first = first as usize;
    match (n0 / QUARTER) & 3 {
        0 => {
            let down = &SIN_Q[first + 1 - n..][..n];
            fold_segment::<true>(x, z, |i| (32768 - i32::from(down[n - 1 - i])) >> 1)
        }
        1 => {
            let up = &SIN_Q[first..][..n];
            fold_segment::<true>(x, z, |i| (32768 + i32::from(up[i])) >> 1)
        }
        2 => {
            let down = &SIN_Q[first + 1 - n..][..n];
            fold_segment::<false>(x, z, |i| (32768 + i32::from(down[n - 1 - i])) >> 1)
        }
        _ => {
            let up = &SIN_Q[first..][..n];
            fold_segment::<false>(x, z, |i| (32768 - i32::from(up[i])) >> 1)
        }
    }
}

/// `fold_segment` with the FlatTop weights of the table angles j0.. (blocks of `flattop_weights`, as
/// `flattop_segment`).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn fold_flattop(x: &[u16], z: &mut [i16], set: bool, j0: usize) -> i32 {
    let len = x.len().min(z.len());
    let mut buf = [0i32; FLATTOP_BLOCK];
    let (mut sum, mut done) = (0, 0);
    while done < len {
        let l = (len - done).min(FLATTOP_BLOCK);
        flattop_weights(j0 + done, 1, &mut buf[..l]);
        let (xs, zs, w) =
            (&x[done..done + l], &mut z[done..done + l], |i: usize| buf[i % FLATTOP_BLOCK]);
        sum += if set { fold_segment::<true>(xs, zs, w) } else { fold_segment::<false>(xs, zs, w) };
        done += l;
    }
    sum
}

/// One segment of `fold2_add`: z[i] (SET: =, else +=) shr(w(i) code, 8); returns the sum of the weights (i32: at most
/// QUARTER weights of |w| <= 32768 + 1).
#[inline(always)]
fn fold_segment<const SET: bool>(x: &[u16], z: &mut [i16], w: impl Fn(usize) -> i32) -> i32 {
    let mut sum = 0i32;
    let n = x.len().min(z.len());
    let (x, z) = (&x[..n], &mut z[..n]);
    for i in 0..n {
        let w = w(i);
        sum += w;
        let term = shr(w * i32::from(code(x[i])), 8) as i16;
        if SET {
            z[i] = term;
        } else {
            z[i] += term;
        }
    }
    sum
}

/// v / 2^sh rounded, halves away from zero (sign-symmetric: round-half-up would add a DC bias per shift that the
/// stages carry into bins 0, M/2, M/4, ...).
fn shr(v: i32, sh: u32) -> i32 {
    if sh == 0 {
        return v;
    }
    (v + (1 << (sh - 1)) - i32::from(v < 0)) >> sh
}

#[cfg(test)]
fn shr64(v: i64, sh: u32) -> i64 {
    if sh == 0 {
        return v;
    }
    (v + (1 << (sh - 1)) - i64::from(v < 0)) >> sh
}

/// Stages per fused pass (two passes = the LOG2_M stages); a pass works on 64 = GROUP points in i32.
const FUSED: u32 = 6;
const GROUP: usize = 1 << FUSED;
const _: () = assert!(2 * FUSED == LOG2_M);
/// Fraction bits of the fused scratch: |component| <= 32767 sqrt 2 2^FUSED 2^FRAC < 2^30 (pass 2 input = full i16;
/// pass 1 input = the pre arena, <= 16384 sqrt 2).
const FRAC: u32 = 8;
// Twiddle::mul doubles z, so |z| < 2^30; 46341 = ceil(32767 sqrt 2) (pass 2 full-i16 input).
const _: () = assert!(46341u64 << (FUSED + FRAC) < 1 << 30);

/// Six DIF stages s0..s0 + FUSED on the 64 points j_off + stride m (m = 0..63) held in `g` (same butterflies and
/// twiddles as the full-arena stage s: pair distance M >> (s + 1), twiddle index j << s for the j-th point of a
/// block). Pass 1: column j (stride 64, s0 = 0, j_off = j: every block spans >= 128 points, so j is its offset);
/// pass 2: a row (stride 1, s0 = FUSED, j_off = 0: the row start is a multiple of every block). Twiddle products =
/// `Twiddle::mul` (two roundings per component, within 1 of the exact product).
/// The generic reference of `fused_stages_column` (pass 1) and `fused_stages_row` (pass 2): any twiddle index.
#[cfg(test)]
fn fused_stages(g: &mut [[i32; 2]; GROUP], s0: u32, stride: usize, j_off: usize) {
    let tw = |s: u32| {
        move |m: usize| {
            let ta = ((j_off + stride * m) << s) * (QN / M) % QN;
            // Always Some: the product with W^0 is exact (Twiddle::mul), so the W^0 butterfly takes the general path.
            Some([Twiddle::of(ta), Twiddle::of(2 * ta % QN), Twiddle::of(3 * ta % QN)])
        }
    };
    radix4_layer::<{ GROUP / 2 }>(g, tw(s0));
    radix4_layer::<{ GROUP / 8 }>(g, tw(s0 + 2));
    radix4_layer::<{ GROUP / 32 }>(g, tw(s0 + 4));
}

/// Pass 1 column j = fused_stages(g, 0, GROUP, j) bit for bit (test column_equals_generic). Stage pairs (s, s + 1) as
/// one radix-4 DIF butterfly on the 4 points o + m + {0, h/2, h, 3h/2} (radix-4 stage pairs). Radix-2 pair: stage s
/// twiddles wa = W^ta (points 0/2) and wb (points 1/3), stage s + 1 twiddle wc; here wb = wa (-j) and wc = wa^2 (the
/// index of point m + h/2 is ta + QN/4 since stride h/2 << s = M/4, and stage s + 1 doubles the index), so with
/// A = a0 + a2, B = a1 + a3, C = a0 - a2, D = (a1 - a3)(-j):
/// y0 = A + B, y1 = (A - B) wa^2, y2 = (C + D) wa, y3 = (C - D) wa^3 = 3 twiddle products instead of 4, each output
/// through at most one product (the radix-2 pair took y3 through two). Twiddle index of stage s, point m:
/// (j + 64 m) << s, x QN / M; for stages 0, 2, 4 it stays below QUARTER (W^ta, W^2ta, W^3ta from
/// `Twiddle::below_three_quarters`).
/// One const-generic call per stage pair (block width 2H constant: no index checks in the butterfly).
/// The first stage pair reads its points from column j of the arena (the points j + GROUP m, one per row, x 2^FRAC =
/// `column_load`) and writes the scratch: no load pass of its own (cycle proxy: 16 cycles per point).
#[cfg_attr(target_os = "none", optimize(speed))]
fn fused_stages_column(arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], j: usize) {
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
    // stage pair 0/1 = radix4_layer::<{ GROUP / 2 }> (one block of GROUP points) on the arena column: the sums of
    // every butterfly first, then one loop per twiddle power (all in one loop: 8 points + 6 twiddle parts, the device
    // build kept ~30 values on the stack; cycle proxy 223 cycles per butterfly)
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

/// Pass-2 Q31 twiddles [W^ta, W^2ta, W^3ta] (s0 = FUSED, stride 1, j_off 0: the same for every row):
/// [0..16] stage pair 6/7 (ta = 256 m, m = 0..16), [16..20] stage pair 8/9 (ta = 1024 m, m = 0..4); entries 0 and 16
/// (ta = 0, W^0) are never read (radix4_layer skips W^0). Stage pair 10/11 has m = 0 only (no table).
static ROW_TW: [[Twiddle; 3]; 20] = row_twiddles();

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

/// Pass 2 row: = fused_stages(g, FUSED, 1, 0) bit for bit (test fused_row_equals_generic), twiddles from ROW_TW.
/// The reference of `Run::row_stages` (which fuses the row load into the first stage pair) and its path for a row
/// that needs right shifts at the load.
fn fused_stages_row(g: &mut [[i32; 2]; GROUP]) {
    radix4_layer::<{ GROUP / 2 }>(g, |m: usize| (m != 0).then(|| ROW_TW[m]));
    row_stages_tail(g);
}

/// Stage pairs 8/9 and 10/11 of a pass 2 row (`fused_stages_row`). One copy for both forms of the first stage pair.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))]
fn row_stages_tail(g: &mut [[i32; 2]; GROUP]) {
    radix4_layer::<{ GROUP / 8 }>(g, |m: usize| (m != 0).then(|| ROW_TW[16 + m]));
    radix4_layer::<{ GROUP / 32 }>(g, |_: usize| None);
}

/// Stage pair (s, s + 1) on blocks of 2H points: butterfly m of a block on points m + {0, H/2, H, 3H/2}; w(m) = its
/// twiddles W^ta, W^2ta, W^3ta, ta = (j_off + stride m) << s (fused_stages_column), None = ta 0. W^0 runs without products
/// (bit-exact: its general product is exact too) so the general loop has no per-butterfly branch.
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

/// The radix-4 DIF butterfly (derivation at fused_stages_column) on blk[m + {0, H/2, H, 3H/2}] before the twiddle
/// products: y0 = A + B (stored to its point), returns [y1, y2, y3] = [A - B, C + D, C - D] for the products with
/// W^2ta, W^ta, W^3ta.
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
fn radix4_point_sums(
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

/// One radix-4 DIF butterfly with the twiddles w = [W^ta, W^2ta, W^3ta]: y1 = (A - B) w[1], y2 = (C + D) w[0],
/// y3 = (C - D) w[2]; MUL = false: all twiddles W^0.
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

/// Q15 table value (|v| <= 2^15) -> the Q31 twiddle component: v << 16, +1 (2^31) saturated to i32::MAX. Same
/// twiddle values as the Q15 table (no new precision): the Q31 form only feeds the 32 x 32 -> high-32 products.
const fn q31(v: i32) -> i32 {
    let w = (v as i64) << 16;
    if w > i32::MAX as i64 { i32::MAX } else { w as i32 }
}

/// q31(+-v) for a table value v <= 32768 (the u32 shift wraps 32768 to 2^31: minus 1 = i32::MAX, negated = i32::MIN).
#[inline(always)]
fn q31_signed(v: u16, neg: bool) -> i32 {
    let w = u32::from(v) << 16;
    (if neg { w.wrapping_neg() } else { w.wrapping_sub(u32::from(v >> 15)) }) as i32
}

/// A Q31 twiddle W^t: cos / sin of the Q15 table, << 16 (q31). Butterflies with W^0 skip the
/// products (radix4_layer; about half of pass 2's butterflies).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Twiddle {
    c: i32,
    sn: i32,
}

/// Arm SMMULR: high 32 bits of a b, rounded (the plain i64 form below compiles to one SMMULR).
#[inline(always)]
fn smmulr(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b) + 0x8000_0000) >> 32) as i32
}

/// Arm SMMLAR: high 32 bits of (acc << 32) + a b, rounded (one SMMLAR). wrapping_add mirrors the instruction;
/// inside the FFT domain (|acc|, |a| < 2^31, |b| <= 2^31) the sum stays < 2^62.5, so it never wraps.
#[inline(always)]
fn smmlar(acc: i32, a: i32, b: i32) -> i32 {
    (((i64::from(acc) << 32).wrapping_add(i64::from(a) * i64::from(b)) + 0x8000_0000) >> 32) as i32
}

impl Twiddle {
    /// The reference twiddle of angle `t` (the host tests compare the table forms below to it; the firmware uses those).
    #[cfg(test)]
    #[inline(always)]
    fn of(t: usize) -> Twiddle {
        Twiddle { c: q31(cos_q(t)), sn: q31(sin_q(t)) }
    }

    /// = `of(t)` for t < QUARTER: sin = table[t], cos = table[QUARTER - t] (only t = 0 reaches the saturated 32768).
    #[inline(always)]
    fn first_quadrant(t: usize) -> Twiddle {
        debug_assert!(t < QUARTER);
        let t = t & (QUARTER - 1);
        Twiddle { c: q31_signed(SIN_Q[QUARTER - t], false), sn: q31_signed(SIN_Q[t], false) }
    }

    /// = `of(t)` for t < 2 QUARTER: quadrant 1 = (sin b, cos -a) for y = t - QUARTER, a = sin y, b = cos y from the
    /// table (a negated 32768 does not occur: -a, a < 32768).
    #[inline(always)]
    fn below_half(t: usize) -> Twiddle {
        debug_assert!(t < 2 * QUARTER);
        let (odd, y) = (t >> 12 & 1 != 0, t & (QUARTER - 1));
        let i_sin = if odd { QUARTER - y } else { y };
        Twiddle { c: q31_signed(SIN_Q[QUARTER - i_sin], odd), sn: q31_signed(SIN_Q[i_sin], false) }
    }

    /// = `of(t)` for t < 3 QUARTER (quadrant q = t / QUARTER, y = t mod QUARTER, a = sin y, b = cos y from the table:
    /// q 0 = (sin a, cos b), 1 = (b, -a), 2 = (-a, -b); q31 of the signed value: q31(32768) saturates, q31(-32768) =
    /// i32::MIN does not, and a negated 32768 never occurs below 3 QUARTER (the table's 32768 is cos 0: y = 0 and
    /// q = 2 would need t = 2 QUARTER; test pass1_twiddle_equals_of covers every t = k ta, ta < QUARTER, k = 1..=3).
    #[inline(always)]
    fn below_three_quarters(t: usize) -> Twiddle {
        debug_assert!(t < 3 * QUARTER);
        const _: () = assert!(QUARTER == 1 << 12);
        let (q, y) = (t >> 12, t & (QUARTER - 1));
        // quadrant 1 swaps the roles of sin and cos: table index of the sine y (q even) or QUARTER - y (q odd)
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
    fn mul(self, z: [i32; 2]) -> [i32; 2] {
        debug_assert!(
            z[0].unsigned_abs() < 1 << 30 && z[1].unsigned_abs() < 1 << 30,
            "fft scratch headroom {z:?}"
        );
        self.mul2([z[0] << 1, z[1] << 1])
    }

    /// `mul` of a point given doubled (`z2` = 2z, any i32): z W^t = `mul2(2z)`, with the same two roundings per
    /// component and no bit of z lost to a halving first (`pair_pf` hands in a sum of two points as it is).
    #[inline(always)]
    fn mul2(self, z2: [i32; 2]) -> [i32; 2] {
        let [dr, di] = z2;
        [
            smmlar(smmulr(dr, self.c), di, self.sn),
            smmlar(smmulr(di, self.c), dr.wrapping_neg(), self.sn),
        ]
    }

    /// Test reference: the exact Q15 product (one rounding per component), from the Q31 twiddle.
    #[cfg(test)]
    fn mul_exact(self, z: [i32; 2]) -> [i32; 2] {
        let q15 = |v: i32| ((i64::from(v) + (1 << 15)) >> 16);
        let (c, sn) = (q15(self.c), q15(self.sn));
        let [dr, di] = [i64::from(z[0]), i64::from(z[1])];
        [shr64(dr * c + di * sn, 15) as i32, shr64(di * c - dr * sn, 15) as i32]
    }
}

/// Column j of the arena (the points j + GROUP m, m = 0..GROUP: one per row of GROUP points) into the scratch, x 2^FRAC.
/// Test reference: `fused_stages_column` reads the arena column itself.
#[cfg(test)]
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
)]
fn column_load(arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], j: usize) {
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
fn column_store(arena: &mut [[i16; 2]; M], g: &[[i32; 2]; GROUP], j: usize, k: u32) {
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
fn column_peak(g: &[[i32; 2]; GROUP]) -> i32 {
    g.iter().fold(0u32, |a, z| a.max(z[0].unsigned_abs()).max(z[1].unsigned_abs())) as i32
}

/// The largest |component| - (component < 0) of the scratch (one instruction per component instead of an absolute
/// value): the peak or the peak - 1.
fn column_peak_floor(g: &[[i32; 2]; GROUP]) -> i32 {
    // eight components per step (the loop control and the running max spread over four points)
    let floor = |v: i32| v ^ (v >> 31);
    g.as_flattened().as_chunks::<8>().0.iter().fold(0, |a, c| {
        let m = a.max(floor(c[0])).max(floor(c[1])).max(floor(c[2])).max(floor(c[3]));
        m.max(floor(c[4])).max(floor(c[5])).max(floor(c[6])).max(floor(c[7]))
    })
}

/// The fewest right shifts k that bring `peak` (the largest |component|) within i16::MAX after the rounding of `shr`.
fn fewest_shifts(peak: i32) -> u32 {
    let mut k = 0;
    while shr(peak, k) > i32::from(i16::MAX) {
        k += 1;
    }
    k
}

/// `fewest_shifts` of the scratch's largest |component|, which `column_peak_floor` brackets (peak = floor or floor +
/// 1): the exact scan only when the two candidates need different shifts.
fn column_shifts(g: &[[i32; 2]; GROUP]) -> u32 {
    let floor = column_peak_floor(g);
    let k = fewest_shifts(floor);
    if shr(floor + 1, k) > i32::from(i16::MAX) { fewest_shifts(column_peak(g)) } else { k }
}

/// Mantissa bits of the bin power pseudo-float.
const PF_MANT: u32 = 25;
/// Bin power p -> u32, monotone in p: (msb + 1) << 25 | the 25 bits below the msb; 0 -> 0. Exact for p < 2^26,
/// else within 2^-25 relative (1.3e-7 dB). The firmware encodes scratch points (`pf_enc_point`); this u64 form is its
/// test reference.
#[cfg(test)]
fn pf_enc(p: u64) -> u32 {
    if p == 0 {
        return 0;
    }
    // p << lz puts the msb at bit 63: the 25 bits below it are the mantissa (a left shift for msb < 25 pads zeros).
    let lz = p.leading_zeros();
    ((64 - lz) << PF_MANT) | ((p << lz) >> (63 - PF_MANT)) as u32 & ((1 << PF_MANT) - 1)
}
/// (msb, Q30 mantissa) of pf_dec(e) as `log2_q16` forms them (e != 0), without the u64: the mantissa is the
/// pseudo-float's, less the bits pf_dec drops below bit 0 of p (msb < PF_MANT).
#[inline(always)]
fn pf_log2_parts(e: u32) -> (u32, u32) {
    let msb = (e >> PF_MANT) - 1;
    let m = (1 << PF_MANT) | (e & ((1 << PF_MANT) - 1));
    let m = if msb < PF_MANT { m >> (PF_MANT - msb) << (PF_MANT - msb) } else { m };
    (msb, m << (30 - PF_MANT))
}
/// pf_enc(|z|^2) of a scratch point without 64-bit shifts or absolute values: both parts are shifted left until the
/// larger one is in 2^30..=2^31 in magnitude, so the top bit of the (signed) squares' sum is in bits 28..31 of its
/// high word and the mantissa (25 bits below it) lies in the high word alone; the exponent takes the shift back
/// (the sum x 2^(2 sh), exactly). The shift comes from v ^ (v >> 31) = |v| - (v < 0): a negative power of two is
/// shifted one further, to -2^31 at most (it fits i32; the sum of the squares then reaches 2^63, an u64).
#[inline(always)]
fn pf_enc_point(z: [i32; 2]) -> u32 {
    let below = |v: i32| (v ^ (v >> 31)) as u32;
    let sh = (below(z[0]) | below(z[1])).leading_zeros() - 1;
    // SAFETY: below(v) < 2^31 for every i32, so the count of leading zeros is 1..=32 and sh is 0..=31 (tells the
    // compiler that the shifts need no masking).
    unsafe { core::hint::assert_unchecked(sh < 32) };
    let (a, b) = (i64::from(z[0] << sh), i64::from(z[1] << sh));
    let hi = (((a * a) as u64).wrapping_add((b * b) as u64) >> 32) as u32;
    if hi == 0 {
        return 0;
    }
    let lz = hi.leading_zeros();
    ((64 - lz - 2 * sh) << PF_MANT) | ((hi << lz) >> (31 - PF_MANT)) & ((1 << PF_MANT) - 1)
}
fn pf_dec(e: u32) -> u64 {
    if e == 0 {
        return 0;
    }
    let msb = (e >> PF_MANT) - 1;
    let m = (1u64 << PF_MANT) | u64::from(e & ((1 << PF_MANT) - 1));
    if msb >= PF_MANT { m << (msb - PF_MANT) } else { m >> (PF_MANT - msb) }
}
/// The pseudo-float in / out of an arena slot (after pass 2 the arena holds bin powers, not points).
fn slot_put(a: &mut [i16; 2], e: u32) {
    *a = [e as u16 as i16, (e >> 16) as u16 as i16];
}
fn slot_get(a: &[i16; 2]) -> u32 {
    u32::from(a[0] as u16) | u32::from(a[1] as u16) << 16
}
/// 6-bit bit reversal (pass 2: row b holds the bins k = 64 q' + rev6(b)).
fn rev6(v: usize) -> usize {
    (v as u8).reverse_bits() as usize >> 2
}

/// log2(p) in Q16 (p > 0): integer part from the top bit, 16 fraction bits by repeated squaring of the Q30 mantissa
/// (u32: m < 2^31 squares to < 2^62; after >> 30 the square is < 2^32, one UMULL per bit).
fn log2_q16(p: u64) -> i32 {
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
fn code_of(level_q16: i64) -> i16 {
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
fn pair_pf(z: [i32; 2], zm: [i32; 2], w: Twiddle) -> (u32, u32) {
    let ([zr, zi], [mr, mi]) = (z, zm);
    let (er, ei) = ((zr + mr) >> 1, (zi - mi) >> 1);
    let [tr, ti] = w.mul2([zi + mi, mr - zr]);
    (pf_enc_point([er + tr, ei + ti]), pf_enc_point([er - tr, ei - ti]))
}

/// 8K pass 2 of two different rows: `g` = row b (bins k = 64 q + r, q = rev6(m) at position m, r = rev6(b) in
/// 1..GROUP) and `gc` = its conjugate row (bin M - k at position 63 - m); the bin powers go to the rows' arena slots
/// `out` / `out_c`. = `pair_pf` with `Twiddle::below_half(2 k)` per position, two positions (m even: q < 32, and
/// m + 1: q + 32) per step from one pair of table values: the angle 2k = t + QUARTER [q >= 32], t = 128 q + 2r in
/// 2..QUARTER, so W = (cos t, sin t) = (T[QUARTER - t], T[t]) and, a quarter turn on, (-sin t, cos t), each in Q31
/// by `q31_signed` (the table rounds to 32768 within 14 steps of a quarter turn). Test pair_rows_equals_pair_pf.
#[inline(always)]
fn pair_rows(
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

/// Result of one shadow FFT: what the view draws and the peak read-out shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spectrum {
    /// Power code (1/64 octave; 0 = 0 dBFS, or FPGA units with `Run::view`) per view column.
    pub cols: [i16; COLUMNS],
    /// Strongest bin of the displayed span outside the DC main lobe (lowest bin on a tie) and its power code; bin 0 /
    /// FLOOR_CODE when every such bin is empty.
    pub peak_bin: u16,
    pub peak_code: i16,
}

/// View units: the Q16 log2 level offset of a `Run::view(.., fpga = true)` code over its dBFS code, the same constant
/// `ZERO_DBFS_CODE` for every window (1 code = 2^10 in the Q16 log2 level); the one offset the fold adds to the columns
/// and the peak and Run::peak_dbfs removes again (the FFT label / `FFT?` level).
#[inline(always)]
fn fpga_offset_q16() -> i64 {
    i64::from(crate::fft::ZERO_DBFS_CODE) << 10
}

/// One shadow FFT run on one held record: `load` the pops of each read, then `compute(read, 0..FFT_COMPUTE_STEPS)`.
#[cfg_attr(test, derive(Clone))]
pub struct Run {
    size: FftSize,
    win: Window,
    /// Sum of the window weights over the N samples, Q15.
    sum_w: i64,
    /// Block exponent of the current read (stage shifts so far; the fused store may make it negative).
    exp: i32,
    /// Pass 1: each column's store shift k_j (the fewest right shifts that fit its stage 0-5 output in i16). After
    /// pass 1 (`align_columns`): column j's load shift into the pass 2 scratch, FRAC - (kmax - k_j) as an i8 (negative
    /// = rounded right shift).
    col_k: [u8; GROUP],
    /// Pass 1: the largest column shift so far = the read's common exponent; pass 2 aligns each column to it.
    kmax: u32,
    /// After pass 1: every column aligns by a left shift (kmax - k_j <= FRAC for all j).
    align_left: bool,
    /// `col_k` holds the pass 2 load shifts (`align_columns` ran since the last pass 1 step): `compute` aligns first when a pass 2
    /// step comes before pass 1 finished (a safe pub fn: any step order), so `align_left` is never stale for `row_stages`.
    aligned: bool,
    cols: [i16; COLUMNS],
    /// Peak bin and its Q16 level; None until a non-empty bin of the search range.
    peak: Option<(u16, i64)>,
    fold: Fold,
    /// The view's N = 8192 >> fold_shift (8K take only): the fold merges 2^fold_shift adjacent 8K bins into
    /// one view bin (maximum power), so the columns and the peak bin are the view's N / 2 bins; 0 = N is the take's.
    fold_shift: u8,
    /// View units: dBFS code + `ZERO_DBFS_CODE`.
    fpga: bool,
    /// The Q16 level offset the last fold added to the codes (fpga_offset_q16 with `fpga`, else 0); spectrum() removes
    /// it for Run::peak_dbfs.
    /// i32 (|offset| < 2^23): the byte `fold_shift` took stays inside the Run's alignment (no RAM growth).
    fpga_offset: i32,
}

impl Run {
    /// The view run: `fold` span; `fpga` = codes in FPGA units (the FPGA's code with the exponent removed).
    pub fn view(size: FftSize, win: Window, fold: Fold, fpga: bool) -> Self {
        Run {
            size,
            win,
            sum_w: 0,
            exp: 0,
            col_k: [0; GROUP],
            kmax: 0,
            align_left: true,
            aligned: true,
            cols: [FLOOR_CODE; COLUMNS],
            peak: None,
            fold,
            fold_shift: 0,
            fpga,
            fpga_offset: 0,
        }
    }

    /// Show the 8K take as an N = 8192 >> `shift` (0..=3) view: view bin v = the 8K bins
    /// v 2^shift .. (v + 1) 2^shift - 1 (their strongest), `fold` and the peak bin count view bins. The FPGA level offset
    /// stays the 8K one (its coherent gain sum_w / N is the same at every N). No effect on a 16K take.
    pub fn with_size_shift(mut self, shift: u8) -> Self {
        if self.size == FftSize::K8 {
            self.fold_shift = shift.min(3);
        }
        self
    }

    /// Pops `first..first + pops.len()` of read `read`. 8K: what the DMA does (sample 2k / 2k + 1
    /// -> re / im of point k, codes of the FIFO pops as meas_stream::code); 16K: `dif4_add` (the
    /// pieces of a read in stream order: the first quarter's pops set their points, so the arena
    /// needs no zeroing; in the cycle proxy the 16 KB clear per read costs 1.3 % of a Hann 16K
    /// FFT).
    #[inline(never)] // this crate's code for the per-sample loop, not the size-first caller's (fpgamap shadow `poll`, in fw)
    pub fn load(&mut self, read: u8, first: usize, pops: &[u16], arena: &mut [[i16; 2]; M]) {
        match self.size {
            FftSize::K8 => {
                // sample n = part n % 2 of point n / 2 = element n of the flat arena
                for (a, &v) in
                    arena.as_flattened_mut()[first..first + pops.len()].iter_mut().zip(pops)
                {
                    *a = i16::from(code(v));
                }
            }
            // read 0: the folded record of the even bins (`fold2_add`), its weights = the 16K sum_w
            FftSize::K16 if read == 0 => {
                self.sum_w += fold2_add(first, pops, arena.as_flattened_mut(), self.win);
            }
            FftSize::K16 => {
                dif4_add(read, first, pops, arena, self.win);
            }
        }
    }

    /// Compute step `step` of read
    /// `read` (take::FFT_COMPUTE_STEPS = 8): 0 = pre, 1 / 2 = pass 1 (columns 0-31 / 32-63), 3..=6 = pass 2
    /// (conjugate row pairs r = 0-8, 9-16, 17-24, 25-32), 7 = post.
    #[cfg_attr(target_os = "none", optimize(speed))]
    pub fn compute(&mut self, read: u8, step: u8, arena: &mut [[i16; 2]; M]) {
        match step {
            0 => self.pre(read, arena),
            1 | 2 => self.pass1(step as usize - 1, arena),
            3..=6 => {
                if !self.aligned {
                    self.align_columns(); // a step order the take plan never runs: defined, the spectrum is garbage
                }
                self.pass2(step as usize - 3, self.size == FftSize::K8 || read == 0, arena);
            }
            _ => self.post(read, arena),
        }
    }

    /// The view columns of `spectrum` by reference (no Spectrum copy on a small stack frame).
    pub fn cols(&self) -> &[i16; COLUMNS] {
        &self.cols
    }

    pub fn spectrum(&self) -> Spectrum {
        let (peak_bin, peak_code) = match self.peak {
            Some((bin, level)) => (bin, code_of(level)),
            None => (0, FLOOR_CODE),
        };
        Spectrum { cols: self.cols, peak_bin, peak_code }
    }

    /// The peak (bin, power code in dBFS, 0 = 0 dBFS) also of a `Run::view(.., fpga = true)` run: Spectrum::peak_bin /
    /// peak_code without the FPGA-unit offset the fold added (fpga_offset_q16); (0, FLOOR_CODE) when every bin is empty.
    /// What the FFT label and `FFT?` show; Spectrum stays unchanged (SHADOWF? codes).
    #[inline(never)]
    pub fn peak_dbfs(&self) -> (u16, i16) {
        match self.peak {
            Some((bin, level)) => (bin, code_of(level - i64::from(self.fpga_offset))),
            None => (0, FLOOR_CODE),
        }
    }

    /// The level offset of a `view(.., fpga = true)` run's column codes over their dBFS codes, in codes (the rounded
    /// `fpga_offset`): dBFS code = column code - this; what the peak table (fft_peaks) removes from the trace.
    pub fn fpga_code_offset(&self) -> i16 {
        ((self.fpga_offset + 512) >> 10) as i16
    }

    fn pre(&mut self, read: u8, arena: &mut [[i16; 2]; M]) {
        self.exp = 0;
        match self.size {
            FftSize::K8 => {
                // One window per loop and each mirror pair n, N - n from one weight.
                let x = arena.as_flattened_mut();
                self.sum_w = match self.win {
                    Window::Rect => apply_window_rect(x),
                    Window::Hann => apply_window_hann(x),
                    Window::FlatTop => apply_window_flattop(x),
                };
            }
            // Read 0: the load windowed the folded record (`fold2_add`).
            FftSize::K16 if read == 0 => {}
            FftSize::K16 => {
                // Read 1: y W_16384^m, W = cos - j sin; |y| <= 16384 sqrt 2: rotated components fit i16. The angle m
                // stays in the first quadrant: cos = T[QUARTER - m], sin = T[m] (test pre_twiddles_equal_cos_sin).
                const _: () = assert!(M == QUARTER);
                for (m, p) in arena.iter_mut().enumerate() {
                    *p = rotate(*p, i32::from(SIN_Q[QUARTER - m]), i32::from(SIN_Q[m]));
                }
            }
        }
    }

    /// Pass 1, half `h`: stages 0-5 of each column, stored ONCE rounded by that column's fewest
    /// shifts k_j that fit i16 (one computation per column instead of a global max pass + a
    /// recompute). Pass 2 aligns column j to the read's exponent kmax = max k_j at its load
    /// (`row_load`), so every pass 2 input is within 2^(k_j - kmax - 1) + 2^-FRAC-1 of the exact
    /// value: never coarser than a global store (error 1/2). Exponent: + kmax - FRAC here, - FRAC
    /// for pass 2's scaling (a small arena gains bits).
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn pass1(&mut self, h: usize, arena: &mut [[i16; 2]; M]) {
        if h == 0 {
            self.kmax = 0;
        }
        self.aligned = false; // col_k is raw shifts again
        let mut g = [[0i32; 2]; GROUP];
        for j in 32 * h..32 * h + 32 {
            fused_stages_column(arena, &mut g, j);
            // i32 shifts: |z| < 2^30 and k <= 16, so z + 2^(k - 1) cannot overflow.
            let k = column_shifts(&g);
            column_store(arena, &g, j, k);
            self.col_k[j % GROUP] = k as u8;
            self.kmax = self.kmax.max(k);
        }
        if h == 1 {
            self.exp += self.kmax as i32 - 2 * FRAC as i32;
            self.align_columns();
        }
    }

    /// Column shifts k_j -> the pass 2 load shifts (`col_k`, `align_left`): column j is stored at k_j and the read's
    /// exponent is kmax, so its points load at FRAC - (kmax - k_j) (left while the scratch's fraction bits hold it).
    fn align_columns(&mut self) {
        // Every load shift is clamped to <= FRAC (only a step order the take plan never runs has a k_j above kmax) and align_left is
        // read off the shifts themselves: the unsafe hint in `row_stages` holds whatever col_k held.
        let mut left = true;
        for k in self.col_k.iter_mut() {
            let sh = (FRAC as i32 - (self.kmax as i32 - i32::from(*k))).min(FRAC as i32);
            left &= sh >= 0;
            *k = sh as i8 as u8;
        }
        self.align_left = left;
        self.aligned = true;
    }

    /// Pass 2 load of row b (element m = column m's point b) into the scratch at the common exponent kmax, x 2^FRAC:
    /// column m is shifted by its load shift `col_k[m]` (left, or rounded right when negative; kmax - k_m <= 16 - 1, so
    /// |a| << FRAC stays far below 2^30). The common case (`align_left`: left shifts only) is read by `row_stages`
    /// directly.
    fn row_load(&self, arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], b: usize) {
        let row: &[[i16; 2]; GROUP] = arena[GROUP * b..][..GROUP].try_into().unwrap();
        for ((z, a), &sh) in g.iter_mut().zip(row).zip(&self.col_k) {
            let sh = i32::from(sh as i8);
            *z = if sh >= 0 {
                [i32::from(a[0]) << sh, i32::from(a[1]) << sh]
            } else {
                [shr(i32::from(a[0]), -sh as u32), shr(i32::from(a[1]), -sh as u32)]
            };
        }
    }

    /// Pass 2 row b: `row_load` + `fused_stages_row`, bit for bit (test row_stages_equal_load_and_stages). The common
    /// case (`align_left`) reads the row in the first stage pair (no load pass: the load shifts on the points as the
    /// butterfly reads them), sums of every butterfly first, then one loop per twiddle power (as
    /// `fused_stages_column`; butterfly 0 has W^0: no products).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn row_stages(&self, arena: &[[i16; 2]; M], g: &mut [[i32; 2]; GROUP], b: usize) {
        if !self.align_left {
            self.row_load(arena, g, b);
            return fused_stages_row(g);
        }
        let row: &[[i16; 2]; GROUP] = arena[GROUP * b..][..GROUP].try_into().unwrap();
        const Q: usize = GROUP / 4;
        for m in 0..Q {
            let point = |q: usize| {
                let i = m + Q * q;
                let sh = u32::from(self.col_k[i]);
                // SAFETY: align_left = every load shift is in 0..=FRAC (align_columns); tells the compiler that the
                // shift needs no masking.
                unsafe { core::hint::assert_unchecked(sh <= FRAC) };
                [i32::from(row[i][0]) << sh, i32::from(row[i][1]) << sh]
            };
            let (y0, [y1, y2, y3]) = radix4_point_sums(point(0), point(1), point(2), point(3));
            (g[m], g[m + Q], g[m + 2 * Q], g[m + 3 * Q]) = (y0, y1, y2, y3);
        }
        for m in 1..Q {
            g[m + Q] = ROW_TW[m][1].mul(g[m + Q]);
        }
        for m in 1..Q {
            g[m + 2 * Q] = ROW_TW[m][0].mul(g[m + 2 * Q]);
        }
        for m in 1..Q {
            g[m + 3 * Q] = ROW_TW[m][2].mul(g[m + 3 * Q]);
        }
        row_stages_tail(g);
    }

    /// Pass 2, quarter `q`: for r in the quarter's range of 0..=32, rows b = rev6(r) and b' = rev6(-r mod 64) (bins
    /// k = r mod 64 and their conjugates M - k) get stages 6-11 in i32; each bin's power, from i32 (8K: 2X = Z[k] +
    /// conj Z[M-k] + W_8192^k (Z[k] - conj Z[M-k]) / j; 16K: |Z[k]|^2), replaces the bin's own arena slot as a
    /// pseudo-float (both rows are read before either is written).
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn pass2(&mut self, q: usize, real: bool, arena: &mut [[i16; 2]; M]) {
        const R: [(usize, usize); 4] = [(0, 8), (9, 16), (17, 24), (25, 32)];
        let mut g = [[0i32; 2]; GROUP];
        for r in R[q].0..=R[q].1 {
            let (b, bc) = (rev6(r), rev6((GROUP - r) % GROUP));
            self.row_stages(arena, &mut g, b);
            self.pass2_pair(&g, b, bc, real, arena);
        }
    }

    /// Pass 2 for row b (stages done, `g`) and its conjugate row bc: the conjugate's scratch lives
    /// in this frame, so no frame holds both (the MPU stack guard is 1 KB: frames <= 1 KB). 8K:
    /// each bin of row b and its conjugate bin M - k (in row bc) from one `pair_pf`; 16K: |Z|^2 of
    /// both rows. `real` = the 8K real split (8K and 16K read 0, the folded record).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn pass2_pair(
        &self,
        g: &[[i32; 2]; GROUP],
        b: usize,
        bc: usize,
        real: bool,
        arena: &mut [[i16; 2]; M],
    ) {
        let mut gc = [[0i32; 2]; GROUP];
        if bc != b {
            self.row_stages(arena, &mut gc, bc);
        }
        match real {
            true if b != bc => {
                let rows = arena.as_chunks_mut::<GROUP>().0;
                if let Ok([out, out_c]) = rows.get_disjoint_mut([b, bc]) {
                    pair_rows(g, &gc, rev6(b), out, out_c);
                }
            }
            // r = 0 and r = 32: the conjugate bin M - k = 64 ((64 - [r != 0] - q) mod 64) + r is in the row itself
            // (q = rev6(m)); each pair is handled at its lower position, k = 0 and k = M / 2 are their own conjugates.
            true => {
                let r = rev6(b);
                let borrow = usize::from(r != 0);
                for (m, &z) in g.iter().enumerate() {
                    let q = rev6(m);
                    let mc = rev6((GROUP - borrow - q) % GROUP);
                    if mc < m {
                        continue;
                    }
                    let (p, pc) = pair_pf(z, g[mc], Twiddle::below_half(2 * (GROUP * q + r)));
                    slot_put(&mut arena[GROUP * b + m], p);
                    if mc != m {
                        slot_put(&mut arena[GROUP * b + mc], pc);
                    }
                }
            }
            false => {
                for (row, own) in [(b, g), (bc, &gc)].into_iter().take(if b == bc { 1 } else { 2 })
                {
                    for (m, &z) in own.iter().enumerate() {
                        slot_put(&mut arena[GROUP * row + m], pf_enc_point(z));
                    }
                }
            }
        }
    }

    /// Fold the pass 2 bin powers of read `read` into the view columns and the peak. 8K: bins k; 16K read 0: bins 2k
    /// (`fold2_add`); read 1: bins 4k + 1 and the bins 4k + 3: the record is real, so X[N - n] = conj X[n] and the
    /// output k >= 2048 of read 1 (bin 4k + 1 >= N / 2) has the power of bin N - (4k + 1) = 4 (4095 - k) + 3.
    #[cfg_attr(target_os = "none", optimize(speed))]
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    fn post(&mut self, read: u8, arena: &[[i16; 2]; M]) {
        match (self.size, read) {
            (FftSize::K8, _) => self.fold_bins(arena, 0, 0),
            (FftSize::K16, 1) => {
                self.fold_bins(arena, 1, 0);
                self.fold_bins(arena, 3, M - 1);
            }
            (FftSize::K16, _) => self.fold_bins(arena, 0, 0),
        }
    }

    /// Fold the bins stride k + phase (8K stride 1, 16K read 0 (phase 0) stride 2, read 1 stride 4, k < bins) into the view columns and the peak. Column c
    /// covers the bins first_bin(c) .. first_bin(c + 1) - 1 (first_bin(c) = start + ceil(c 2^log2_span / COLUMNS)), so it
    /// is the k range [k_of(first_bin(c)), k_of(first_bin(c + 1))) and its inner loop is a plain maximum over the bins'
    /// slots; the peak search (bins outside the DC lobe) only runs on the k from k_dc on. Bin k's power sits in the
    /// slot of output k ^ slot_flip (flip = M - 1: the mirrored outputs, output M - 1 - k).
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn fold_bins(&mut self, arena: &[[i16; 2]; M], phase: usize, slot_flip: usize) {
        let rev = |k: usize| (k as u16).reverse_bits() as usize >> (16 - LOG2_M);
        let (bins, off, log2_b, stride_log2) = match (self.size, phase) {
            (FftSize::K8, _) => (M, 2 * (8 - 6), 12, 0),
            // read 0: the 8K real path on the folded record (arena = 128 w code as 8K), bins 2k of the 16K sum_w
            (FftSize::K16, 0) => (M, 2 * (8 - 6), 13, 1),
            (FftSize::K16, _) => (M / 2, 2 * (10 - 6), 13, 2),
        };
        let shift = u32::from(self.fold_shift);
        let (start, log2_span) = self.fold.span(log2_b - shift);
        let dc = dc_bins(self.win);
        let log2_sum_w = i64::from(log2_q16(self.sum_w.max(1) as u64));
        let k_fpga = if self.fpga { fpga_offset_q16() } else { 0 };
        self.fpga_offset = k_fpga as i32;
        let base = ((2 * i64::from(self.exp) + off) << 16) - 2 * log2_sum_w + k_fpga;
        let level = |p: u64| if p == 0 { None } else { Some(i64::from(log2_q16(p)) + base) };
        // the column codes in i32 (`flush`): |log2| < 2^22, so an offset beyond +-2^29 clamps the code as +-2^29 does
        let base_code = base.clamp(-(1 << 29), 1 << 29) as i32 + 512;
        let first_bin = |c: usize| start + (c << log2_span).div_ceil(COLUMNS);
        // first k at or above `bin` (stride 1 / 4: ceil((bin - phase) / stride)), at most `bins`
        // (a view bin is 2^shift 8K bins; shift 0 for 16K)
        let k_of = |bin: usize| {
            (((bin.saturating_sub(phase) + (1 << stride_log2) - 1) >> stride_log2) << shift)
                .min(bins)
        };
        // pass 2 left the bin power (8K: |X|^2, 16K: |Z|^2) as a pseudo-float in the bin's own slot; the maxima compare
        // the pseudo-floats themselves (pf_enc is strictly monotone; decoded once per column / peak, measured: the
        // per-bin u64 decode was most of post).
        let power = |k: usize| slot_get(&arena[rev(k) ^ slot_flip]);
        // the strongest bin power of the k range, four bins per step
        let strongest = |from: usize, to: usize| {
            let (mut k, mut max) = (from, 0u32);
            while k + 4 <= to {
                max = max.max(power(k)).max(power(k + 1)).max(power(k + 2)).max(power(k + 3));
                k += 4;
            }
            while k < to {
                max = max.max(power(k));
                k += 1;
            }
            max
        };
        let k_dc = k_of(dc);
        // The strongest bin outside the DC lobe (p = 0: none yet): the bin loop only keeps the maxima; the first
        // column part whose maximum beats every earlier one holds the bin (the first k of the largest power), found
        // by one more scan of that part after the loop.
        let (mut best_from, mut best_p) = (0usize, 0u32);
        let mut k0 = k_of(first_bin(0));
        for c in 0..COLUMNS {
            let k1 = k_of(first_bin(c + 1));
            let split = k_dc.clamp(k0, k1);
            let (lobe, open) = (strongest(k0, split), strongest(split, k1));
            if open > best_p {
                (best_from, best_p) = (split, open);
            }
            self.flush(c, lobe.max(open), base_code);
            k0 = k1;
        }
        let best_k = (best_from..bins).find(|&k| power(k) == best_p).unwrap_or(best_from);
        if let Some(l) = level(pf_dec(best_p)) {
            let best_bin = (((best_k << stride_log2) + phase) >> shift) as u16;
            let better = match self.peak {
                None => true,
                Some((b0, l0)) => l > l0 || (l == l0 && best_bin < b0),
            };
            if better {
                self.peak = Some((best_bin, l));
            }
        }
    }

    /// cols[col] = max(cols[col], code_of(log2_q16(pf_dec(e)) + level offset)) for the column's strongest bin power `e`
    /// (pseudo-float; 0 = no bin: unchanged); `base` = the level offset + 512 (the rounding of `code_of`), clamped to
    /// +-2^29 (`fold_bins`). The 16 fraction bits of the log2 come out top down (`log2_q16`'s squaring loop); with the
    /// bits b - 1..0 still open the level is t..t + 2^b - 1, and the loop ends as soon as that range cannot change
    /// the result: all of it rounds to one code (no carry out of the code's 10 fraction bits) or to no more than the
    /// column already holds (a 16K column gets four folds). Cycle proxy: the full 16 squarings per column were 47 % of
    /// post; in FPGA units the offset is a multiple of one code, so seven bits decide every column. Equal to the full computation for every e and base (test flush_equals_full_log2).
    #[inline(always)]
    fn flush(&mut self, col: usize, e: u32, base: i32) {
        if e == 0 {
            return;
        }
        let c = &mut self.cols[col];
        let (msb, m) = pf_log2_parts(e);
        let mut t = base + ((msb as i32) << 16);
        // code(t + 2^b - 1) <= *c  <=>  t + 2^b <= need
        let need = (i32::from(*c) + 1) << 10;
        if t + (1 << 16) > need {
            // `log2_q16`'s squaring on the mantissa x 2 (bit 31 set, bit 0 clear): the high word of the square is
            // its (m m) >> 30, the top bit the fraction bit, and its `m >>= 1` clears bit 0 here.
            let mut m = m << 1;
            let mut bit = || {
                let sq = ((u64::from(m) * u64::from(m)) >> 32) as u32;
                let one = sq >> 31 != 0;
                m = if one { sq & !1 } else { sq << 1 };
                one
            };
            // one code is 2^10: with more than ten bits open the range spans codes (the column's value is only
            // tested before the first bit and from here on)
            let mut top = 0;
            for _ in 10..16 {
                top = 2 * top + i32::from(bit());
            }
            t += top << 10;
            // 2^b of the b open bits; ends at b = 0 at the latest (one level left)
            let mut open = 1 << 10;
            while t + open > need && (t & 1023) + open > 1024 {
                open >>= 1;
                if bit() {
                    t += open;
                }
            }
        }
        // t >> 10 = the code, or (ended by the column's value) a code not above the exact one, which is <= *c
        *c = (*c).max((t >> 10).clamp(i32::from(FLOOR_CODE), i32::from(i16::MAX)) as i16);
    }
}

#[cfg(test)]
#[path = "fft_mcu_tests.rs"]
pub(crate) mod tests;
