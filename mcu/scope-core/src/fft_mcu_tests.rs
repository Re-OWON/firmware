//! Host tests of the MCU FFT (scope-core/src/fft_mcu.rs; a child module of it: the private items
//! are in reach).

use super::*;
use crate::fft_ref::{self, DB_PER_CODE, bin_db};
use crate::take::ComputeStep;
use std::f64::consts::PI;

/// The take plan's order: per read the pops in chunks of 2048, then the compute steps.
fn run(size: FftSize, win: Window, codes: &[i8]) -> Spectrum {
    run_pops(size, win, &codes.iter().map(|&c| i16::from(c) as u16).collect::<Vec<_>>())
}

fn run_pops(size: FftSize, win: Window, pops: &[u16]) -> Spectrum {
    dbfs(run_view(size, win, Fold::default(), pops))
}

/// `s` with dBFS codes (0 = 0 dBFS) in place of the column codes.
pub(crate) fn dbfs(mut s: Spectrum) -> Spectrum {
    for c in s.cols.iter_mut().chain([&mut s.peak_code]) {
        *c = (*c - crate::fft::ZERO_DBFS_CODE as i16).max(FLOOR_CODE);
    }
    s
}

fn run_view(size: FftSize, win: Window, fold: Fold, pops: &[u16]) -> Spectrum {
    assert_eq!(pops.len(), size.n() as usize);
    let mut arena = Box::new([[0i16; 2]; M]);
    let mut r = Run::view(size, win, fold);
    for read in 0..size.reads() {
        for (i, chunk) in pops.chunks(2048).enumerate() {
            r.load(read, i * 2048, chunk, &mut arena);
        }
        for step in ComputeStep::ALL {
            r.compute(read, step, &mut arena, &mut [0; COLUMNS]);
        }
    }
    r.spectrum()
}

fn sine(n: usize, amp: f64, bins: &[(f64, f64)]) -> Vec<i8> {
    (0..n)
        .map(|i| {
            let v: f64 =
                bins.iter().map(|&(b, a)| a * (2.0 * PI * b * i as f64 / n as f64).sin()).sum();
            (amp * v).round().clamp(-128.0, 127.0) as i8
        })
        .collect()
}

fn noise(n: usize, seed: u64, spread: i64) -> Vec<i8> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 33) as i64 % (2 * spread + 1) - spread) as i8
        })
        .collect()
}

const SIZES: [FftSize; 2] = [FftSize::K8, FftSize::K16];
const WINDOWS: [Window; 3] = [Window::Rect, Window::Hann, Window::FlatTop];

/// Computational floor bound (dBFS; sine_on_bin asserts the mean column <= this).
const FLOOR_DBFS: f64 = -73.5;

/// Tolerance at reference level `w` dB from the floor: half a code (rounding) + the floor added as
/// a vector (-36 dB: 0.16 dB; -60 dB: 1.9 dB).
fn floor_tol(w: f64) -> f64 {
    DB_PER_CODE / 2.0 + 20.0 * (1.0 + 10f64.powf((FLOOR_DBFS - w) / 20.0)).log10()
}

/// Columns within `tol` dB of the f64 reference wherever the reference is above `above` dB.
fn check_columns(size: FftSize, win: Window, codes: &[i8], above: f64, tol: f64) -> Spectrum {
    check_columns_by(size, win, codes, above, |_| tol)
}

fn check_columns_by(
    size: FftSize,
    win: Window,
    codes: &[i8],
    above: f64,
    tol: impl Fn(f64) -> f64,
) -> Spectrum {
    let got = run(size, win, codes);
    let want = fft_ref::fold(&bin_db(codes, win), 0, 0);
    assert_eq!((want.len(), got.cols.len()), (COLUMNS, COLUMNS), "the zip judges every column");
    let mut judged = 0;
    for (c, (&g, &w)) in got.cols.iter().zip(&want).enumerate() {
        if w > above {
            judged += 1;
            let d = f64::from(g) * DB_PER_CODE - w;
            assert!(
                d.abs() <= tol(w),
                "{size:?} {win:?} col {c}: got {:.2} want {w:.2}",
                f64::from(g) * DB_PER_CODE
            );
        }
    }
    assert!(judged > 0, "{size:?} {win:?}: no column above {above} dB, nothing judged");
    got
}

/// The FIFO word's upper byte is not part of the code (meas_stream::code): pops with it zeroed or
/// set give the spectrum of the sign-extended pops, both sizes.
#[test]
fn pops_low_byte_only() {
    for size in [FftSize::K8, FftSize::K16] {
        let codes = sine(size.n() as usize, 100.0, &[(301.0, 1.0)]);
        let ext = run(size, Window::Hann, &codes);
        let low: Vec<u16> = codes.iter().map(|&c| u16::from(c as u8)).collect();
        let high: Vec<u16> = codes.iter().map(|&c| 0xAB00 | u16::from(c as u8)).collect();
        assert_eq!(run_pops(size, Window::Hann, &low), ext);
        assert_eq!(run_pops(size, Window::Hann, &high), ext);
    }
}

/// The Q31 product is within 1 code of the reference exact Q15 product per component.
#[test]
fn q31_mul_within_one_of_exact() {
    // every twiddle index x random z up to the headroom bound + the edges; W^0 and W^QUARTER stay
    // exact (their products would round away nothing).
    let mut s: u64 = 1;
    let mut next = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 32) as u32 as i32) % (1 << 30)
    };
    let edge = (1 << 30) - 1;
    for t in 0..QN {
        let w = Twiddle::of(t);
        let mut zs =
            vec![[edge, edge], [-edge, edge], [edge, -edge], [-edge, -edge], [0, 0], [1, -1]];
        zs.extend((0..40).map(|_| [next(), next()]));
        for z in zs {
            let (q, e) = (w.mul(z), w.mul_exact(z));
            for k in 0..2 {
                assert!((q[k] - e[k]).abs() <= 1, "t {t} z {z:?}: q31 {q:?} exact {e:?}");
                if t == 0 || t == QN / 4 {
                    assert_eq!(q, e, "t {t} z {z:?}: W^0 / W^-j must stay exact");
                }
            }
        }
    }
}

/// The compile-time pass-2 table = the runtime twiddles.
#[test]
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn row_twiddles_equal_runtime() {
    for m in 1..16 {
        let ta = (m << FUSED) * (QN / M);
        assert_eq!(
            ROW_TW[m],
            [Twiddle::of(ta), Twiddle::of(2 * ta % QN), Twiddle::of(3 * ta % QN)],
            "m {m}"
        );
    }
    for m in 1..4 {
        let ta = (m << (FUSED + 2)) * (QN / M);
        assert_eq!(
            ROW_TW[16 + m],
            [Twiddle::of(ta), Twiddle::of(2 * ta % QN), Twiddle::of(3 * ta % QN)],
            "m {m}"
        );
    }
}

/// The Q31 twiddle scale, independent of the product test (which derives its reference from the
/// same Twiddle): q31 spot values, Twiddle::of == q31 of the Q15 table, and every component within
/// half a Q15 step (2^15 in Q31; table rounded, sin_table_exact) + the saturation 1 of cos / sin 2
/// pi t / QN in f64.
#[test]
fn twiddle_q31_scale() {
    assert_eq!(q31(32768), i32::MAX);
    assert_eq!(q31(-32768), i32::MIN);
    assert_eq!(q31(1), 65536);
    assert_eq!(q31(0), 0);
    for t in 0..QN {
        let w = Twiddle::of(t);
        assert_eq!((w.c, w.sn), (q31(cos_q(t)), q31(sin_q(t))), "t {t}");
        let a = 2.0 * std::f64::consts::PI * t as f64 / QN as f64;
        for (got, want) in [(w.c, a.cos()), (w.sn, a.sin())] {
            let err = (f64::from(got) - want * 2f64.powi(31)).abs();
            assert!(err <= 32768.0 + 1.0, "t {t}: q31 {got} vs f64 {want} err {err}");
        }
    }
}

/// Pass-2 row stages (table twiddles) = the generic fused stages, bit for bit, on random full-range
/// rows.
#[test]
fn fused_row_equals_generic() {
    let mut x = 0x1234_5678u32;
    for _ in 0..200 {
        let mut g = [[0i32; 2]; GROUP];
        for z in g.iter_mut() {
            for v in z.iter_mut() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *v = i32::from(x as i16) << FRAC;
            }
        }
        let mut h = g;
        fused_stages(&mut g, FUSED, 1, 0);
        fused_stages_row(&mut h);
        assert_eq!(g, h);
    }
}

/// row_load with the per-column load shifts == the reference per-element form (d = kmax - k_m: left
/// by FRAC - d for d <= FRAC, else rounded right by d - FRAC), random full-range arenas and column
/// shifts, spreads below and above FRAC; and `row_stages` == row_load + fused_stages_row on the
/// same rows (both of its paths).
#[test]
fn row_load_equals_per_element_shift() {
    let mut next = rng(0xabcd_ef01_2345_6789);
    for t in 0..400 {
        let mut arena = Box::new([[0i16; 2]; M]);
        for p in arena.iter_mut() {
            let v = next();
            *p = [v as i16, (v >> 16) as i16];
        }
        let spread = [0u64, 3, 8, 9, 12, 16][t % 6];
        let ks: [u8; GROUP] = core::array::from_fn(|_| (next() % (spread + 1)) as u8);
        let mut run = Run::view(FftSize::K8, Window::Rect, Fold::default());
        run.col_k = ks;
        run.kmax = ks.iter().copied().max().unwrap();
        run.align_columns();
        assert_eq!(run.align_left, u32::from(run.kmax - ks.iter().min().unwrap()) <= FRAC);
        let b = (next() % GROUP as u64) as usize;
        let mut got = [[0i32; 2]; GROUP];
        run.row_load(&arena, &mut got, b);
        for m in 0..GROUP {
            let a = arena[GROUP * b + m];
            let d = u32::from(run.kmax - ks[m]);
            let want = if d <= FRAC {
                [i32::from(a[0]) << (FRAC - d), i32::from(a[1]) << (FRAC - d)]
            } else {
                [shr(i32::from(a[0]), d - FRAC), shr(i32::from(a[1]), d - FRAC)]
            };
            assert_eq!(got[m], want, "t {t} m {m} d {d}");
        }
        // row_stages (align_left: the load fused into the first stage pair) == row_load +
        // fused_stages_row
        let mut want = got;
        fused_stages_row(&mut want);
        let mut fused = [[-1i32; 2]; GROUP];
        run.row_stages(&arena, &mut fused, b);
        assert_eq!(fused, want, "t {t} row_stages (align_left {})", run.align_left);
    }
}

/// The reference post: one pass over all bins with the column / DC-lobe tests per bin. 16K read 0:
/// the bins 2k of the folded 8K real path; read 1 also folds the bins 4k + 3 from its outputs 4095
/// - k (conjugate symmetry of the real record), a second ascending pass.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn post_per_bin(run: &mut Run, read: u8, arena: &[[i16; 2]; M], zero_q16: i32) {
    // (off, log2_b) of the level base: the arena scale of the read
    let (scale, bins, bin_of): ((i32, u32), usize, fn(usize, u8) -> usize) = match (run.size, read)
    {
        (FftSize::K8, _) => ((level_offset(LOAD_SHIFT_8K), 12), M, |k, _| k),
        (FftSize::K16, 0) => ((level_offset(LOAD_SHIFT_8K), 13), M, |k, _| 2 * k),
        (FftSize::K16, _) => {
            ((level_offset(LOAD_SHIFT_16K_READ1), 13), M / 2, |k, r| 4 * k + r as usize)
        }
    };
    let straight: Vec<(usize, usize)> = (0..bins).map(|k| (bin_of(k, read), k)).collect();
    post_per_bin_bins(run, arena, &straight, scale, zero_q16);
    if run.size == FftSize::K16 && read == 1 {
        let mirrored: Vec<(usize, usize)> = (0..bins).map(|k| (4 * k + 3, M - 1 - k)).collect();
        post_per_bin_bins(run, arena, &mirrored, scale, zero_q16);
    }
}

/// The reference flush: the column's code from the full 16-bit log2 of the decoded power.
fn flush_full(run: &mut Run, col: usize, p: u64, level: &impl Fn(u64) -> Option<i32>) {
    if let Some(l) = level(p) {
        let c = &mut run.cols[col];
        *c = (*c).max(code_of(l));
    }
}

/// `Run::flush` (log2 of the pseudo-float's own parts) == the reference flush on the decoded power
/// for random pseudo-floats (every exponent, mantissas with low bits a real pf_enc never sets for
/// small powers too), level offsets (also near the +-2^26 bound of `fold_bins`) and column values
/// around the new code.
#[test]
fn flush_equals_full_log2() {
    let mut next = rng(0xf1a5);
    let mut run = Run::view(FftSize::K16, Window::Hann, Fold::default());
    let mut not_raised = 0;
    for i in 0..400_000u32 {
        let msb = (next() % 64) as u32;
        let mant = match i % 4 {
            0 => 0,
            1 => (1 << PF_MANT) - 1,
            _ => next() as u32 & ((1 << PF_MANT) - 1),
        };
        let e = if i % 97 == 0 { 0 } else { ((msb + 1) << PF_MANT) | mant };
        let p = if e == 0 { 0 } else { pf_dec(e) };
        let base: i32 = match i % 11 {
            0 => ((next() as i64 >> 30) % (1 << 26)) as i32,
            1 => [-(1 << 26), -(1 << 26) + 1, 1 << 26, (1 << 26) - 1][(next() % 4) as usize],
            _ => (next() % (120 << 16)) as i32 - (90 << 16),
        };
        let level = |p: u64| if p == 0 { None } else { Some(log2_q16(p) + base) };
        let code = level(p).map_or(FLOOR_CODE, code_of);
        // the column before: around the new code (ties and one-code steps), far off, the floor,
        // below the floor
        let before = match i % 7 {
            0 => FLOOR_CODE,
            1 => i16::MIN,
            2 => (next() % 65536) as u16 as i16,
            _ => code.saturating_add((next() % 5) as i16 - 2),
        };
        let mut want = run.clone();
        want.cols[7] = before;
        flush_full(&mut want, 7, p, &level);
        run.cols[7] = before;
        run.flush(7, e, base);
        assert_eq!(run.cols[7], want.cols[7], "e {e:#x} base {base} before {before}");
        not_raised += u32::from(before >= code);
    }
    assert!(not_raised > 100_000);
    // the parts of a real pseudo-float = log2_q16's of the decoded power
    for p in (1..1u64 << 26)
        .step_by(977)
        .chain((26..64).flat_map(|b| [1u64 << b, (1u64 << b) + 12345, u64::MAX >> (63 - b)]))
    {
        let (msb, m) = pf_log2_parts(pf_enc(p));
        let q = pf_dec(pf_enc(p));
        assert_eq!(msb, 63 - q.leading_zeros());
        assert_eq!(m, (if msb >= 30 { q >> (msb - 30) } else { q << (30 - msb) }) as u32);
    }
}

/// A 16K load needs no zeroed arena: the pops of the first quarters set their points
/// (`QuarterTerms::SET_QUARTERS`), for every window, read and piece length (the fw's 64, the tests'
/// 2048, one that cuts the quarters).
#[test]
fn load_16k_overwrites_the_arena() {
    let pops = pops_of(&noise(16384, 77, 100));
    for win in [Window::Rect, Window::Hann, Window::FlatTop] {
        for read in 0..FftSize::K16.reads() {
            for piece in [64usize, 2048, 1000] {
                let mut clean = Box::new([[0i16; 2]; M]);
                let mut dirty = Box::new([[0x5a5ai16, -1234]; M]);
                let mut a = Run::view(FftSize::K16, win, Fold::default());
                let mut b = a.clone();
                for (i, chunk) in pops.chunks(piece).enumerate() {
                    a.load(read, i * piece, chunk, &mut clean);
                    b.load(read, i * piece, chunk, &mut dirty);
                }
                assert!(clean[..] == dirty[..], "{win:?} read {read} piece {piece}");
                assert_eq!(a.sum_w, b.sum_w);
            }
        }
    }
}

/// One ascending pass over (bin, output index) pairs.
fn post_per_bin_bins(
    run: &mut Run,
    arena: &[[i16; 2]; M],
    bins: &[(usize, usize)],
    (off, log2_b): (i32, u32),
    zero_q16: i32,
) {
    let rev = |k: usize| (k as u16).reverse_bits() as usize >> (16 - LOG2_M);
    let view = run.fold.columns(log2_b);
    let dc = dc_bins(run.win, 0);
    let log2_sum_w = log2_q16(run.sum_w.max(1) as u64);
    let base = ((2 * i32::from(run.exp) + off) << 16) - 2 * log2_sum_w + zero_q16;
    let level = |p: u64| if p == 0 { None } else { Some(log2_q16(p) + base) };
    let (mut col, mut col_max) = (usize::MAX, 0u32);
    // the strongest bin outside the DC lobe; p = 0: none yet
    let (mut best_bin, mut best_p) = (0u16, 0u32);
    for &(bin, k) in bins {
        // pass 2 left the bin power (8K: |2X|^2, 16K: |Z|^2) as a pseudo-float in the output's own
        // slot.
        let p = slot_get(&arena[rev(k)]);
        let Some(c) = view.column(bin as u16) else { continue };
        if c != col {
            flush_full(run, col, pf_dec(col_max), &level);
            (col, col_max) = (c, 0);
        }
        col_max = col_max.max(p);
        if bin >= dc && p > best_p {
            (best_bin, best_p) = (bin as u16, p);
        }
    }
    flush_full(run, col, pf_dec(col_max), &level);
    if let Some(l) = level(pf_dec(best_p)) {
        let better = match run.peak {
            None => true,
            Some(p) => l > p.level || (l == p.level && best_bin < p.bin),
        };
        if better {
            run.peak = Some(Strongest { bin: best_bin, fine: 0, level: l });
        }
    }
}

/// The per-column post == the reference per-bin post: columns and peak of random records over
/// random folds (start, zoom including clamped ones), both sizes, all windows, every read (the
/// reads accumulate into one run).
#[test]
fn post_equals_per_bin_post() {
    let mut next = rng(0x0f0f_1234_9999_aaaa);
    for t in 0..180 {
        let size = SIZES[t % 2];
        let win = WINDOWS[(t / 2) % 3];
        let fold = Fold { start: (next() % 9000) as u16, zoom: (next() % 6) as u8 };
        let n = size.n() as usize;
        // noise, plus (so the DC lobe decides the peak) a DC offset or a tone in the lowest bins
        let (offset, tone_bin) =
            (if t % 3 == 0 { 60.0 } else { 0.0 }, if t % 3 == 1 { 1 + (t / 3) % 6 } else { 0 });
        let pops: Vec<u16> = (0..n)
            .map(|i| {
                let tone = if tone_bin == 0 {
                    0.0
                } else {
                    50.0 * (2.0 * PI * tone_bin as f64 * i as f64 / n as f64).sin()
                };
                i16::from(
                    (f64::from(next() as i8) / 8.0 + offset + tone).round().clamp(-128.0, 127.0)
                        as i8,
                ) as u16
            })
            .collect();
        let mut arena = Box::new([[0i16; 2]; M]);
        let mut run = Run::view(size, win, fold);
        for read in 0..size.reads() {
            for (i, chunk) in pops.chunks(2048).enumerate() {
                run.load(read, i * 2048, chunk, &mut arena);
            }
            for &step in &ComputeStep::ALL[..7] {
                run.compute(read, step, &mut arena, &mut [0; COLUMNS]);
            }
            let mut reference = run.clone();
            post_per_bin(&mut reference, read, &arena, ZERO_DBFS_Q16);
            run.compute(read, ComputeStep::Post, &mut arena, &mut [0; COLUMNS]);
            assert_eq!(
                run.spectrum(),
                reference.spectrum(),
                "t {t} {size:?} {win:?} {fold:?} read {read}"
            );
        }
    }
}

/// The reference pair_powers (general cos_q / sin_q).
fn pair_powers_ref(z: [i32; 2], zm: [i32; 2], k: usize) -> (u64, u64) {
    let ([zr, zi], [mr, mi]) = (z, zm);
    let (er, ei, or, oi) = (zr + mr, zi - mi, zi + mi, mr - zr);
    let (c, s) = (cos_q(2 * k), sin_q(2 * k));
    let p = |a: i32, b: i32| i64::from(a) * i64::from(b);
    let (tr, ti) = (p(or, c) + p(oi, s), p(oi, c) - p(or, s));
    let (er, ei) = (i64::from(er) << 15, i64::from(ei) << 15);
    let power = |xr: i64, xi: i64| {
        let (xr, xi) = (shr64(xr, 15).unsigned_abs(), shr64(xi, 15).unsigned_abs());
        let (xr, xi) = (xr as u32, xi as u32);
        u64::from(xr) * u64::from(xr) + u64::from(xi) * u64::from(xi)
    };
    (power(er + tr, ei + ti), power(er - tr, ei - ti))
}

/// |X| of `pair_pf` (i32, pseudo-float of |X|^2) against the reference exact pair power |2X|^2
/// (64-bit products, one rounding): |2 sqrt(got) - sqrt(want)| <= PAIR_LSB scratch LSB (of 2X) for
/// both bins of the pair.
fn assert_pair_close(z: [i32; 2], zm: [i32; 2], k: usize) {
    let (got_k, got_mirror) = pair_pf(z, zm, Twiddle::below_half(2 * k));
    let (want_k, want_mirror) = pair_powers_ref(z, zm, k);
    for (got, want) in [(got_k, want_k), (got_mirror, want_mirror)] {
        let (got_2x, want_2x) = (2.0 * (pf_dec(got) as f64).sqrt(), (want as f64).sqrt());
        // the pseudo-float keeps 25 mantissa bits of the power: 2^-26 relative on the amplitude
        assert!(
            (got_2x - want_2x).abs() <= PAIR_LSB + want_2x / (1u64 << 25) as f64,
            "z {z:?} zm {zm:?} k {k}: |2X| {got_2x} vs {want_2x}"
        );
    }
}
/// Bound of `pair_pf` in scratch LSB of 2X: two floor halvings (E, O: <= 1 each on 2X per
/// component), the twiddle product (two roundings, on X: <= 2 on 2X) and the halved O's error
/// through the product; as a vector length.
const PAIR_LSB: f64 = 8.0;

/// i32 pair power within PAIR_LSB scratch LSB of the reference exact one: 10^5 random (z, zm, k)
/// over the whole scratch bound |component| <= 46341 2^14 (pass 2 full-i16 input), every k with
/// edge values.
#[test]
fn pair_pf_within_lsbs_of_exact() {
    let mut next = rng(0x2468_ace0_1357_9bdf);
    let bound = 46341i64 << 14;
    let comp = |next: &mut dyn FnMut() -> u64| -> i32 {
        let v = (next() as i64).rem_euclid(2 * bound + 1) - bound;
        (v >> (next() % 3 * 8)) as i32
    };
    for t in 0..100_000 {
        let z = [comp(&mut next), comp(&mut next)];
        let zm = [comp(&mut next), comp(&mut next)];
        let k = if t % 2 == 0 { (next() % M as u64) as usize } else { (t / 2) % M };
        assert_pair_close(z, zm, k);
    }
    for k in 0..M {
        for z in [[0, 0], [1, -1], [16384, 16383], [-16384, -16385], [bound as i32, -bound as i32]]
        {
            for zm in [[0, 0], [-1, 1], [16383, 16384], [-bound as i32, bound as i32]] {
                assert_pair_close(z, zm, k);
            }
        }
    }
    // an empty pair stays empty (flat input: every bin but DC is exactly 0)
    assert_eq!(pair_pf([0, 0], [0, 0], Twiddle::below_half(2 * 77)), (0, 0));
}

/// The Rect window = (x << 7) as i16 per sample, for every i16 and an odd tail.
#[test]
fn rect_window_equals_samples() {
    let mut x: Vec<i16> = (i16::MIN..=i16::MAX).chain([-256, 255, 1, -1, 300]).collect();
    let want: Vec<i16> = x.iter().map(|&v| (i32::from(v) << 7) as i16).collect();
    assert_eq!(apply_window_rect(&mut x), 32768 * want.len() as i64);
    assert_eq!(x, want);
}

/// pair_rows = pair_pf with the reference twiddle of each bin, for every row r = 1..GROUP (random
/// scratch rows).
#[test]
fn pair_rows_equals_pair_pf() {
    let mut next = rng(0x0f1e_2d3c_4b5a_6978);
    let bound = 46341i64 << 14;
    for r in 1..GROUP {
        let mut row = || -> [[i32; 2]; GROUP] {
            core::array::from_fn(|_| {
                let mut comp = || {
                    (((next() as i64).rem_euclid(2 * bound + 1) - bound) >> (next() % 3 * 8)) as i32
                };
                [comp(), comp()]
            })
        };
        let (g, gc) = (row(), row());
        let (mut out, mut out_c) = ([[0i16; 2]; GROUP], [[0i16; 2]; GROUP]);
        pair_rows(&g, &gc, r, &mut out, &mut out_c);
        for m in 0..GROUP {
            let k = GROUP * rev6(m) + r;
            let (p, pc) = pair_pf(g[m], gc[GROUP - 1 - m], Twiddle::of(2 * k));
            assert_eq!(
                (slot_get(&out[m]), slot_get(&out_c[GROUP - 1 - m])),
                (p, pc),
                "r {r} m {m}"
            );
        }
    }
}

/// The first-quadrant twiddles = Twiddle::of for every pass 1 index (multiples of QN / M below
/// QUARTER), and for every ta below QUARTER.
#[test]
fn pass1_twiddle_equals_of() {
    for ta in 0..QUARTER {
        assert_eq!(Twiddle::first_quadrant(ta), Twiddle::of(ta), "ta {ta}");
        assert_eq!(Twiddle::below_half(2 * ta), Twiddle::of(2 * ta), "2 ta {ta}");
        assert_eq!(Twiddle::below_three_quarters(3 * ta), Twiddle::of(3 * ta), "3 ta {ta}");
    }
    assert_eq!((0..QUARTER).step_by(QN / M).count(), 1024);
}

/// Pass 1 column stages (first-quadrant twiddles) = the generic fused stages, bit for bit, every
/// column j on random pass 1 input (the pre arena: |component| <= 16384 sqrt 2).
#[test]
fn column_equals_generic() {
    let mut next = rng(0x7777_1234_5678_9abc);
    for j in 0..GROUP {
        for _ in 0..4 {
            // the column's points in the arena (the other columns: values the column must not read)
            let mut arena = Box::new([[0x5a5ai16; 2]; M]);
            for row in arena.as_chunks_mut::<GROUP>().0 {
                for v in row[j].iter_mut() {
                    *v = (next() as i16) % 23170;
                }
            }
            let mut g = [[0i32; 2]; GROUP];
            column_load(&arena, &mut g, j);
            let mut h = [[-1i32; 2]; GROUP];
            fused_stages(&mut g, 0, GROUP, j);
            fused_stages_column(&arena, &mut h, j);
            assert_eq!(g, h, "column {j}");
        }
    }
}

/// The fewest right shifts k that bring `peak` within i16::MAX, one by one.
fn fewest_shifts(peak: i32) -> u32 {
    (0..).find(|&k| shr(peak, k) <= i32::from(i16::MAX)).unwrap()
}

/// The shift worked out in one step == the search: random scratches whose peak sits on the rounding
/// thresholds 65535 x 2^(k-1) (either sign) and at every bit length.
#[test]
fn column_shifts_equal_exact() {
    let mut next = rng(0x1357_9bdf_2468_ace0);
    for t in 0..20_000 {
        let mut g = [[0i32; 2]; GROUP];
        for z in g.iter_mut() {
            for v in z.iter_mut() {
                *v = ((next() as i32) >> (2 + next() % 29)) % (1 << 30);
            }
        }
        if t % 2 == 0 {
            // one component on a threshold +- 1 (65535 x 2^(k-1) for k >= 1, 32768 for k = 0),
            // either sign
            let k = (next() % 15) as u32;
            let edge = if k == 0 { 32768 } else { 65535 << (k - 1) } + (next() % 3) as i32 - 1;
            let v = &mut g[(next() % 64) as usize][(next() % 2) as usize];
            *v = if next() % 2 == 0 { edge } else { -edge };
        }
        assert_eq!(column_shifts(&g), fewest_shifts(column_peak(&g)), "t {t}");
    }
}

#[test]
fn sin_table_exact() {
    for i in (0..=QUARTER).step_by(7) {
        let want = ((2.0 * PI * i as f64 / QN as f64).sin() * 32768.0).round() as i32;
        assert_eq!(sin_q(i), want, "i {i}");
    }
    assert_eq!((cos_q(0), sin_q(QN / 2), cos_q(QN / 2)), (32768, 0, -32768));
}

/// Every table entry, the points between them and the ends of the u64 range.
#[test]
fn log2_accuracy() {
    let exact = |p: u64| (p as f64).log2() * 65536.0;
    let mantissas = (0..1u64 << 16).map(|m| (1 << 30) + (m << 14) + (m & 1));
    for p in (1..5000).chain(mantissas).chain([65535, 1 << 40, 123_456_789_012, u64::MAX]) {
        assert!((f64::from(log2_q16(p)) - exact(p)).abs() <= 2.0, "p {p}");
    }
}

/// Read 0 of a 16K take loaded twice gives the spectrum of one load (its window weights count
/// once).
#[test]
fn read_0_loaded_again_keeps_the_level() {
    let pops = pops_of(&noise(16384, 91, 100));
    let spectrum = |loads: usize| {
        let mut arena = Box::new([[0i16; 2]; M]);
        let mut run = Run::view(FftSize::K16, Window::Hann, Fold::default());
        for read in 0..FftSize::K16.reads() {
            for _ in 0..if read == 0 { loads } else { 1 } {
                for (i, chunk) in pops.chunks(64).enumerate() {
                    run.load(read, i * 64, chunk, &mut arena);
                }
            }
            for step in ComputeStep::ALL {
                run.compute(read, step, &mut arena, &mut [0; COLUMNS]);
            }
        }
        run.spectrum()
    };
    assert_eq!(spectrum(2), spectrum(1));
}

/// A sine on a bin centre (amplitude 127 = -0.07 dBFS), all sizes and windows: peak bin exact, peak
/// level within 0.05 dB of the f64 reference, every column above -60 dB within floor_tol of it (the
/// tolerance grows toward the computational floor); mean column level <= -73.5 dBFS.
#[test]
fn sine_on_bin() {
    for size in SIZES {
        for win in WINDOWS {
            let n = size.n() as usize;
            let codes = sine(n, 127.0, &[(1000.0, 1.0)]);
            let s = check_columns_by(size, win, &codes, -60.0, floor_tol);
            assert_eq!(s.peak_bin, 1000, "{size:?} {win:?}");
            let floor =
                s.cols.iter().map(|&c| f64::from(c) * DB_PER_CODE).sum::<f64>() / COLUMNS as f64;
            assert!(floor <= -73.5, "{size:?} {win:?} floor {floor:.2}");
            let want = bin_db(&codes, win)[1000];
            assert!(
                (f64::from(s.peak_code) * DB_PER_CODE - want).abs() <= 0.05,
                "{size:?} {win:?} peak"
            );
        }
    }
}

/// Two tones off the bin grid (leakage skirts) + a -60.6 dBFS tone: columns vs f64 within 0.1 dB
/// above -40 dB, within 1 dB above -60 dB (the computational floor, ~-75 dBFS per column, adds as a
/// vector: -15 dB = +-1.4 dB).
#[test]
fn two_tones_columns() {
    for size in SIZES {
        for win in WINDOWS {
            let n = size.n() as usize;
            let codes = sine(n, 120.0, &[(300.5, 0.9), (2345.25, 0.001)]);
            check_columns(size, win, &codes, -40.0, 0.1);
            let s = check_columns(size, win, &codes, -60.0, 1.0);
            assert!(s.peak_bin == 300 || s.peak_bin == 301, "{size:?} {win:?} peak {}", s.peak_bin);
        }
    }
}

/// Full-scale stress (block exponent, i16 bounds): a clipped square wave, the codes -128 / 127 in
/// turn at a half and a quarter of the sample rate (the largest coherent sums a record without its
/// mean has; the overflow checks of a host test catch a sum that wraps), and a constant -128, which
/// has no line at all.
#[test]
fn full_scale() {
    for size in SIZES {
        let n = size.n() as usize;
        let square: Vec<i8> = (0..n).map(|i| if (i / 64) % 2 == 0 { 127 } else { -128 }).collect();
        check_columns(size, Window::Rect, &square, -60.0, 0.2);
        check_columns(size, Window::Hann, &square, -60.0, 0.2);
        for win in WINDOWS {
            let quarter: Vec<i8> = (0..n).map(|i| if i & 2 == 0 { 127 } else { -128 }).collect();
            check_columns(size, win, &quarter, -60.0, 0.05);
            let half: Vec<i8> = (0..n).map(|i| if i & 1 == 0 { 127 } else { -128 }).collect();
            run(size, win, &half);
            let flat = run(size, win, &vec![-128i8; n]);
            let top = flat.cols.iter().max().map(|&c| f64::from(c) * DB_PER_CODE);
            // the lowest row of the default view
            assert!(top < Some(-79.6), "{size:?} {win:?}: {top:?} dBFS of a constant");
        }
    }
}

/// GND (codes -1..1 noise) floor at most 3 dB above the f64 floor (mean column level), and no lower
/// than 1 dB below it; an all-zero record = FLOOR_CODE everywhere.
/// The columns with a bin at zoom x1: half the sample rate is at the tenth division.
const WHOLE: usize = 250;

#[test]
fn gnd_floor() {
    for size in SIZES {
        for win in WINDOWS {
            let n = size.n() as usize;
            let codes = noise(n, 7, 1);
            let got = run(size, win, &codes);
            let want = fft_ref::fold(&bin_db(&codes, win), 0, 0);
            let g = got.cols[..WHOLE].iter().map(|&c| f64::from(c) * DB_PER_CODE).sum::<f64>()
                / WHOLE as f64;
            let w = want[..WHOLE].iter().sum::<f64>() / WHOLE as f64;
            assert!(g - w <= 3.0 && g - w >= -1.0, "{size:?} {win:?}: floor {g:.2} vs f64 {w:.2}");
        }
        let zero = run(size, Window::Hann, &vec![0i8; n_of(size)]);
        assert!(zero.cols.iter().all(|&c| c == FLOOR_CODE));
        assert_eq!((zero.peak_bin, zero.peak_code), (0, FLOOR_CODE));
        // `dbfs` clamps every raw column up to FLOOR_CODE + ZERO_DBFS_CODE to FLOOR_CODE: the
        // view's own columns must sit at the raw floor itself
        let raw = run_view(size, Window::Hann, Fold::default(), &vec![0u16; n_of(size)]);
        assert!(raw.cols.iter().all(|&c| c == FLOOR_CODE) && raw.peak_code == FLOOR_CODE);
    }
}

/// A device record (SHADOWR? dump in testdata/ramp_1210.hex: ramp, tone bin 33 at
/// -6.6 dBFS, floor bins -82..-90 dBFS). Every column vs f64 within Rect 0.2 / Hann 0.25 / FlatTop
/// 0.45 dB, mean bias <= 0.03 dB (stages in i16 with a full-scale i16 store of the output fail
/// these limits). A synthetic ramp does not reproduce it (its floor is the added noise).
#[recorded::recorded("scope-core/src/testdata/ramp_1210.hex")]
#[test]
fn ramp_floor_exact() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/testdata/ramp_1210.hex");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let h = text.trim();
    let codes: Vec<i8> = (0..h.len() / 2)
        .map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap() as i8)
        .collect();
    assert_eq!(codes.len(), 8192);
    for (win, lim) in [(Window::Rect, 0.2), (Window::Hann, 0.25), (Window::FlatTop, 0.45)] {
        let got = run(FftSize::K8, win, &codes);
        let want = fft_ref::fold(&bin_db(&codes, win), 0, 0);
        let d: Vec<f64> =
            (0..WHOLE).map(|c| f64::from(got.cols[c]) * DB_PER_CODE - want[c]).collect();
        let mean = d.iter().sum::<f64>() / d.len() as f64;
        let max = d.iter().fold(0f64, |m, v| m.max(v.abs()));
        assert!(mean.abs() <= 0.03 && max <= lim, "{win:?}: mean {mean:.3} max {max:.3}");
    }
}

/// Bin power pseudo-float: exact below 2^26, monotone, 2^-25 relative above.
#[test]
fn pf_round_trip() {
    let mut last = 0u32;
    for p in (0..1u64 << 26)
        .step_by(997)
        .chain((26..64).flat_map(|b| [1u64 << b, (1u64 << b) + 12345, u64::MAX >> (63 - b)]))
    {
        let e = pf_enc(p);
        assert!(e >= last, "monotone at {p}");
        last = e;
        let back = pf_dec(e);
        if p < 1 << 26 {
            assert_eq!(back, p);
        } else {
            assert!(p - back <= p >> PF_MANT, "{p} -> {back}");
        }
    }
}

/// The 16K pass 2 encoder (normalised 32-bit form) == pf_enc of the 64-bit sum of the squares:
/// points of every magnitude and sign, with the powers of two and their neighbours.
#[test]
#[expect(
    clippy::unusual_byte_groupings,
    reason = "the literal is an arbitrary test seed; its digit grouping carries no meaning"
)]
fn pf_enc_point_equals_pf_enc() {
    let mut next = rng(0x9f0e_17);
    let part = |r: u64, bits: u32| -> i32 {
        let top = 1i64 << bits;
        let v = match r % 6 {
            0 => 0,
            1 => top,
            2 => top - 1,
            3 => top + 1,
            _ => (r >> 8) as i64 % (2 * top),
        };
        (if r & 64 != 0 { -v } else { v }).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    let power = |z: [i32; 2]| {
        (i64::from(z[0]) * i64::from(z[0])) as u64 + (i64::from(z[1]) * i64::from(z[1])) as u64
    };
    for _ in 0..400_000 {
        let z = [part(next(), (next() % 32) as u32), part(next(), (next() % 32) as u32)];
        assert_eq!(pf_enc_point(z), pf_enc(power(z)), "point {z:?}");
    }
    for z in [
        [0, 0],
        [-1, 0],
        [0, -1],
        [-1, -1],
        [1, -1],
        [i32::MIN, i32::MIN],
        [i32::MIN, 0],
        [i32::MAX, i32::MIN],
    ] {
        assert_eq!(pf_enc_point(z), pf_enc(power(z)), "point {z:?}");
    }
}

/// A -7 dBFS tone off the bin grid + sparse +-1 noise: the noise columns (20..300) within 0.3 dB of
/// the f64 reference on average and no column above it by > 2 dB, both sizes, all windows. Stages
/// that round to i16 would raise this floor.
#[test]
fn small_tone_floor() {
    for size in SIZES {
        for win in WINDOWS {
            let n = size.n() as usize;
            let s = sine(n, 60.0, &[(41.3 * (n / 8192) as f64, 1.0)]);
            let z = noise(n, 11, 1);
            let codes: Vec<i8> = s
                .iter()
                .zip(&z)
                .enumerate()
                .map(|(i, (&a, &b))| if i % 3 == 0 { a.saturating_add(b) } else { a })
                .collect();
            let got = run(size, win, &codes);
            let want = fft_ref::fold(&bin_db(&codes, win), 0, 0);
            let d: Vec<f64> =
                (20..WHOLE).map(|c| f64::from(got.cols[c]) * DB_PER_CODE - want[c]).collect();
            let mean = d.iter().sum::<f64>() / d.len() as f64;
            let max = d.iter().cloned().fold(f64::MIN, f64::max);
            assert!(
                mean.abs() <= 0.3 && max <= 2.0,
                "{size:?} {win:?}: mean {mean:.2} max {max:.2}"
            );
        }
    }
}

fn n_of(size: FftSize) -> usize {
    size.n() as usize
}

/// dif4_add (Rect = 32 x code) + twiddle + an M-point DFT give the N-point DFT bins 4k + r (f64
/// reference, N = 64, chunks of 5 to cross the quarter boundaries); r = 1, the fw's 16K read 1
/// (read 0 = `fold2_add`).
#[test]
fn dif4_matches_dft() {
    const N: usize = 64;
    const MM: usize = N / 4;
    let x: [u16; N] = core::array::from_fn(|n| (((n * 37 + 11) % 256) as i32 - 128) as i16 as u16);
    let dft = |k: usize| -> (f64, f64) {
        x.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, &v)| {
            let a = -2.0 * PI * (k * n) as f64 / N as f64;
            (re + 32.0 * f64::from(v as i16) * a.cos(), im + 32.0 * f64::from(v as i16) * a.sin())
        })
    };
    for r in [1u8] {
        let mut y = [[0i16; 2]; MM];
        let mut sum_w = 0;
        for (c, chunk) in x.chunks(5).enumerate() {
            sum_w += dif4_add(c * 5, chunk, &mut y, Window::Rect);
        }
        assert_eq!(sum_w, 32768 * N as i64);
        for k in 0..MM {
            let (mut re, mut im) = (0.0, 0.0);
            for (m, v) in y.iter().enumerate() {
                let a = -2.0 * PI * (m * r as usize) as f64 / N as f64
                    - 2.0 * PI * (m * k) as f64 / MM as f64;
                re += f64::from(v[0]) * a.cos() - f64::from(v[1]) * a.sin();
                im += f64::from(v[0]) * a.sin() + f64::from(v[1]) * a.cos();
            }
            let (wr, wi) = dft(4 * k + r as usize);
            assert!((re - wr).abs() < 1e-6 && (im - wi).abs() < 1e-6, "r {r} k {k}");
        }
    }
}

fn pops_of(codes: &[i8]) -> Vec<u16> {
    codes.iter().map(|&c| u16::from(c as u8)).collect()
}

/// A bin drawn in a column whose frequency is not its own, or in none: over every FFT size, zoom
/// and start. The rule is computed here on its own: bin k is at k / N of the sample rate, a column
/// is 1 / (500 z) of it; so the rate itself is in neither.
#[test]
fn every_shown_bin_is_in_the_one_column_of_its_frequency() {
    for (n, zooms) in [(1024u32, 2), (2048, 2), (4096, 3), (8192, 4), (16384, 4)] {
        for (zoom, z) in [1u32, 2, 5, 10].into_iter().take(zooms).enumerate() {
            for m in (0..=(10 * z).saturating_sub(12)).step_by(2) {
                let fold = Fold { start: (m * n).div_ceil(20 * z) as u16, zoom: zoom as u8 };
                let v = fold.columns_of(n);
                assert_eq!((v.first_div(), fold.clamped_start(n)), (m, fold.start), "N {n} x{z}");
                let mut next = v.first_bin(0);
                for c in 0..COLUMNS {
                    let bins = v.bins(c);
                    assert_eq!(bins.start, next.min(n as usize / 2), "N {n} x{z} m {m} c {c}");
                    assert_eq!(bins.is_empty(), c as u32 + 25 * m >= 250 * z, "m {m} c {c}");
                    for k in bins.clone() {
                        assert_eq!(v.column(k as u16), Some(c), "N {n} x{z} m {m} bin {k}");
                        let at = k as u32 * 500 * z / n;
                        assert_eq!(at, 25 * m + c as u32, "N {n} x{z} m {m} bin {k}");
                    }
                    next = bins.end;
                }
            }
        }
    }
}

/// The left edge: the even division nearest to the start bin, at most where half the sample rate
/// reaches the right edge; the zoom limited to one bin per column.
#[test]
fn the_left_edge_is_an_even_division_inside_the_spectrum() {
    let first = |start, zoom, n| Fold { start, zoom }.columns_of(n).first_div();
    // 16K, x5: one division is 163.84 bins
    assert_eq!([0, 163, 164, 491, 492].map(|k| first(k, 2, 16384)), [0, 0, 2, 2, 4]);
    assert_eq!([0, 1, 2, 3].map(|zoom| first(u16::MAX, zoom, 16384)), [0, 8, 38, 88]);
    let (k1, k4) = (Fold { start: 0, zoom: 9 }.columns_of(1024), Fold { start: 0, zoom: 9 });
    assert_eq!((k1.half_rate_div(), k4.columns_of(4096).half_rate_div()), (20, 50));
}

/// Fold: zoomed / shifted views incl. the start limit and the zoom limit: columns vs fft_ref::fold
/// within floor_tol above -60 dB, peak = the f64 strongest bin of the span outside the DC lobe
/// (within floor_tol).
#[test]
fn fold_columns_and_peak() {
    for size in SIZES {
        let n = size.n() as usize;
        let b = n / 2;
        // a tone in every tested span (the top one at B - 300 for the clamped start), else the peak
        // is floor noise
        let codes = sine(
            n,
            120.0,
            &[
                (300.5, 0.9),
                (2345.25, 0.001),
                (1700.0, 0.05),
                (3001.0, 0.02),
                ((b - 300) as f64, 0.01),
            ],
        );
        for win in WINDOWS {
            let db = bin_db(&codes, win);
            for (start, zoom) in [(0u16, 1u8), (1000, 2), (2900, 3), (60000, 3), (0, 9), (1650, 15)]
            {
                let fold = Fold { start, zoom };
                let got = dbfs(run_view(size, win, fold, &pops_of(&codes)));
                let want = fft_ref::fold(&db, start as usize, u32::from(zoom));
                for (c, (&g, &w)) in got.cols.iter().zip(&want).enumerate() {
                    if w > -60.0 {
                        let d = f64::from(g) * DB_PER_CODE - w;
                        assert!(
                            d.abs() <= floor_tol(w),
                            "{size:?} {win:?} {fold:?} col {c}: {d:.2}"
                        );
                    }
                }
                let view = fold.columns_of(n as u32);
                let (s0, end) = (view.first_bin(0), view.first_bin(COLUMNS).min(b));
                let lo = s0.max(dc_bins(win, 0));
                let pk = (lo..end).fold(lo, |p, k| if db[k] > db[p] { k } else { p });
                // near-ties (300.5 between bins 300 / 301) resolve by the computation: the chosen
                // bin is in the search range and within floor_tol of the f64 maximum
                let g = got.peak_bin as usize;
                assert!(
                    g >= lo && g < end && db[pk] - db[g] <= floor_tol(db[pk]),
                    "{size:?} {win:?} {fold:?} peak {g} vs {pk}"
                );
            }
        }
    }
}

/// Peak search skips the DC main lobe (rect 0, Hann 0-1, flat-top 0-4): a large DC offset + a
/// smaller on-bin tone just outside the lobe -> peak = the tone.
#[test]
fn peak_skips_dc_lobe() {
    for size in SIZES {
        let n = size.n() as usize;
        // first bin past the lobe from the spec, not from dc_bins
        for (win, k) in [(Window::Rect, 1usize), (Window::Hann, 2), (Window::FlatTop, 5)] {
            let codes: Vec<i8> = (0..n)
                .map(|i| {
                    (60.0 + 30.0 * (i as f64 * core::f64::consts::TAU * k as f64 / n as f64).sin())
                        .round() as i8
                })
                .collect();
            let s = run(size, win, &codes);
            assert_eq!(s.peak_bin as usize, k, "{size:?} {win:?}");
        }
    }
}

/// A shorter view of the 8K take leaves out the view bins the DC lobe of the 8K spectrum reaches
/// into, not as many view bins as the lobe has 8K bins: a tone in the next view bin is the peak.
#[test]
fn a_low_tone_of_a_short_view_is_the_peak() {
    for shift in 1u8..=3 {
        // the last 8K bin of the lobe: rect 0, Hann 1, flat-top 4
        for (win, lobe_end) in [(Window::Rect, 0usize), (Window::Hann, 1), (Window::FlatTop, 4)] {
            let v = (lobe_end >> shift) + 1;
            let bin = (v << shift) as f64;
            let codes: Vec<i8> = (0..8192)
                .map(|i| {
                    (60.0 + 30.0 * (f64::from(i) * core::f64::consts::TAU * bin / 8192.0).sin())
                        .round() as i8
                })
                .collect();
            let shown = Size::from_code(shift).unwrap();
            let mut r = Run::view_shifted(FftSize::K8, win, Fold::default(), shown, 8192);
            let mut arena = Box::new([[0i16; 2]; M]);
            r.load(0, 0, &pops_of(&codes), &mut arena);
            for step in ComputeStep::ALL {
                r.compute(0, step, &mut arena, &mut [0; COLUMNS]);
            }
            assert_eq!(usize::from(r.peak().bin), v, "{shown:?} {win:?}");
        }
    }
}

/// The 8K take shown as an N = 4096 / 2048 / 1024 view (`view_shifted`): a sine at view bin v (8K
/// bin v 2^shift, and an off-bin tone half a view bin up) peaks at view bin v, with the 8K level;
/// its column is the one of view bin v in the N / 2-bin span (column = ((v - start) 300) >> log2
/// span) and is the highest column; zoom / start count view bins.
#[test]
fn small_n_view_peak_bin() {
    let n = 8192usize;
    for shift in 1u8..=3 {
        let b = (n >> shift) / 2; // view bins
        let shown = Size::from_code(shift).unwrap();
        for win in WINDOWS {
            for v in [60usize, 150, 333, b - 40] {
                // tone half-way into view bin v: 8K bin v 2^shift + 2^(shift-1) (on the 8K bin
                // grid)
                for off in [0usize, 1 << (shift - 1)] {
                    let codes = sine(n, 120.0, &[(((v << shift) + off) as f64, 1.0)]);
                    let pops = pops_of(&codes);
                    let full = run_view(FftSize::K8, win, Fold::default(), &pops);
                    let mut arena = Box::new([[0i16; 2]; M]);
                    let mut r = Run::view_shifted(FftSize::K8, win, Fold::default(), shown, 8192);
                    for (i, chunk) in pops.chunks(2048).enumerate() {
                        r.load(0, i * 2048, chunk, &mut arena);
                    }
                    for step in ComputeStep::ALL {
                        r.compute(0, step, &mut arena, &mut [0; COLUMNS]);
                    }
                    let s = r.spectrum();
                    assert_eq!(s.peak_bin as usize, v, "{shift} {win:?} v {v} off {off}");
                    assert_eq!(s.peak_bin as usize, full.peak_bin as usize >> shift);
                    assert_eq!(s.peak_code, full.peak_code, "level is the 8K one");
                    let col = v * 250 / b;
                    let top =
                        (0..COLUMNS).fold(0, |m, c| if s.cols[c] > s.cols[m] { c } else { m });
                    assert!(top.abs_diff(col) <= 1, "{shift} {win:?} v {v}: column {top} vs {col}");
                    // zoomed around the tone
                    let start = v.saturating_sub(100);
                    let fold = Fold { start: start as u16, zoom: 3 };
                    let mut r = Run::view_shifted(FftSize::K8, win, fold, shown, 8192);
                    for (i, chunk) in pops.chunks(2048).enumerate() {
                        r.load(0, i * 2048, chunk, &mut arena);
                    }
                    for step in ComputeStep::ALL {
                        r.compute(0, step, &mut arena, &mut [0; COLUMNS]);
                    }
                    let z = r.spectrum();
                    let zcol = fold.columns_of(2 * b as u32).column(v as u16).unwrap();
                    let ztop =
                        (0..COLUMNS).fold(0, |m, c| if z.cols[c] > z.cols[m] { c } else { m });
                    assert_eq!(z.peak_bin as usize, v);
                    assert!(
                        ztop.abs_diff(zcol) <= 1,
                        "{shift} {win:?} v {v} zoomed: column {ztop} vs {zcol}"
                    );
                }
            }
        }
    }
}

/// The spectrum in dBFS codes by the reference post (level offset 0), one whole run.
fn run_reference_dbfs(size: FftSize, win: Window, pops: &[u16]) -> Spectrum {
    let mut arena = Box::new([[0i16; 2]; M]);
    let mut r = Run::view(size, win, Fold::default());
    for read in 0..size.reads() {
        r.load(read, 0, pops, &mut arena);
        for &step in &ComputeStep::ALL[..7] {
            r.compute(read, step, &mut arena, &mut [0; COLUMNS]);
        }
        post_per_bin(&mut r, read, &arena, 0);
    }
    r.spectrum()
}

/// Every column code = dBFS code + ZERO_DBFS_CODE (the same for every window), within 1 code.
#[test]
fn column_codes_are_dbfs_codes_plus_the_zero_code() {
    for size in SIZES {
        let n = size.n() as usize;
        let codes = sine(n, 100.0, &[(301.0, 1.0), (2000.25, 0.01)]);
        for win in [Window::Rect, Window::Hann, Window::FlatTop] {
            let k = f64::from(crate::fft::ZERO_DBFS_CODE);
            let db = run_reference_dbfs(size, win, &pops_of(&codes));
            let fp = run_view(size, win, Fold::default(), &pops_of(&codes));
            for (c, (&d, &f)) in db.cols.iter().zip(&fp.cols).enumerate() {
                if d > FLOOR_CODE {
                    assert!(
                        (f64::from(f) - f64::from(d) - k).abs() <= 1.0,
                        "{size:?} {win:?} col {c}: {} vs {k}",
                        f - d
                    );
                }
            }
            assert_eq!(db.peak_bin, fp.peak_bin);
        }
    }
}

/// One whole run of `pops` (every read and compute step), the Run itself (peak_dbfs).
fn run_whole(size: FftSize, win: Window, fold: Fold, pops: &[u16]) -> Run {
    run_and_lines(size, win, fold, pops).0
}

/// `run_whole` with the line of each column.
fn run_and_lines(size: FftSize, win: Window, fold: Fold, pops: &[u16]) -> (Run, Lines) {
    let mut arena = Box::new([[0i16; 2]; M]);
    let (mut r, mut lines) = (Run::view(size, win, fold), [0; COLUMNS]);
    for read in 0..size.reads() {
        for (i, chunk) in pops.chunks(2048).enumerate() {
            r.load(read, i * 2048, chunk, &mut arena);
        }
        for step in ComputeStep::ALL {
            r.compute(read, step, &mut arena, &mut lines);
        }
    }
    (r, lines)
}

/// A 10.00 kHz tone between two lines reads its own frequency, not that of a line: the peak and its
/// offset are at the tone in every window, low and high in the band, for a large and a small tone.
#[test]
fn the_peak_of_a_tone_between_two_lines_is_at_the_tone() {
    let n = FftSize::K16.n() as usize;
    let mut over = Vec::new();
    for (win, limit) in [(Window::Rect, 0.02), (Window::Hann, 0.02), (Window::FlatTop, 0.05)] {
        for line in [65, 656, 4001] {
            for amp in [0.4, 0.02] {
                let error = |step: i32| {
                    let tone = f64::from(line) + 0.15 * f64::from(step);
                    let pops: Vec<u16> = sine(n, 128.0 * amp, &[(tone, 1.0)])
                        .iter()
                        .map(|&c| i16::from(c) as u16)
                        .collect();
                    let peak = run_whole(FftSize::K16, win, Fold::default(), &pops).peak_dbfs();
                    let at = f64::from(peak.bin)
                        + f64::from(peak.fine) / f64::from(crate::fft::FINE_PER_LINE);
                    (at - tone).abs()
                };
                let largest = (-3..=3).map(error).fold(0.0, f64::max);
                println!("{win:?} line {line} amplitude {amp}: {largest:.4} line");
                if largest > limit {
                    over.push((win, line, amp, largest));
                }
            }
        }
    }
    assert!(over.is_empty(), "{over:?}");
}

/// The pops of `tones` (line, amplitude in codes, phase).
fn pops_of_tones(n: usize, tones: &[(f64, f64, f64)]) -> Vec<u16> {
    let sample = |i: usize| {
        let turn = 2.0 * PI * i as f64 / n as f64;
        tones.iter().map(|&(line, amp, phase)| amp * (turn * line + phase).sin()).sum::<f64>()
    };
    (0..n).map(|i| sample(i).round().clamp(-128.0, 127.0) as i8 as i16 as u16).collect()
}

/// A tone between two lines reads its own level in the label and in the peak table, not that of the
/// line, which is up to 1.4 dB (Hann) or 3.9 dB (Rect) lower; a held maximum of a tone that moved
/// never reads more than the tone.
#[test]
fn the_level_of_a_tone_between_two_lines_is_that_of_the_tone() {
    use crate::fft::{Fft, Mode, Size, code_db_tenths};
    use crate::{fft_peaks, fft_view::Trace};
    const RATE_MILLI_SPS: u64 = 1_000_000_000;
    let amp: f64 = 50.0;
    let true_db = 20.0 * (amp / 128.0).log10();
    let mut over = Vec::new();
    for (take, size) in [(FftSize::K8, Size::K8), (FftSize::K16, Size::K16)] {
        for window in WINDOWS {
            for mode in [Mode::Normal, Mode::Average, Mode::MaxHold] {
                let f = Fft { on: true, window, size, mode, ..Fft::default() };
                let mut trace = Trace::new();
                for tenth in 0..=5 {
                    let pops = pops_of_tones(
                        usize::from(take.n()),
                        &[(1001.0 + f64::from(tenth) / 10.0, amp, 0.0)],
                    );
                    let (run, lines) = run_and_lines(take, window, Fold::default(), &pops);
                    // the held maximum goes on over the moves of the tone
                    if mode != Mode::MaxHold {
                        trace.restart();
                    }
                    trace.update_from(&run, &lines, &f);
                    let (start, stop) = crate::fft::range_milli_hz(&f, RATE_MILLI_SPS);
                    let table = fft_peaks::build(&trace, &f, RATE_MILLI_SPS);
                    let row = table.row(0, start, stop).expect("a peak").tenth_db;
                    let label = code_db_tenths(run.peak_dbfs().code);
                    let error = [label, row].map(|t| f64::from(t) / 10.0 - true_db);
                    println!(
                        "{take:?} {window:?} {mode:?} +0.{tenth} line: label {:+.2} table {:+.2} dB",
                        error[0], error[1]
                    );
                    if error.iter().any(|e| e.abs() > 0.15) {
                        over.push((take, window, mode, tenth, error));
                    }
                }
            }
        }
    }
    assert!(over.is_empty(), "{over:#?}");
}

/// Two tones too close for the window, and a square clipped at full scale: the level of the peak is
/// not further from its tone than that of its line, neither the largest error over the phases and
/// offsets nor their mean square.
#[test]
fn the_level_of_a_peak_beside_other_lines_is_not_worse_than_its_line() {
    const N: usize = FftSize::K8.n() as usize;
    // the errors of the level of the line and of the level shown
    let errors = |win: Window, pops: &[u16], true_db: f64| {
        let run = run_whole(FftSize::K8, win, Fold::default(), pops);
        let line = run.peak().code - crate::fft::ZERO_DBFS_CODE as i16;
        [line, run.peak_dbfs().code].map(|code| f64::from(code) * DB_PER_CODE - true_db)
    };
    let largest = |e: &[[f64; 2]], i: usize| e.iter().map(|e| e[i].abs()).fold(0.0, f64::max);
    let square_sum = |e: &[[f64; 2]], i: usize| e.iter().map(|e| e[i] * e[i]).sum::<f64>();
    let mut worse = Vec::new();
    for win in [Window::Rect, Window::Hann] {
        for (apart, second) in [1.5, 2.5, 4.5].into_iter().flat_map(|a| [(a, 0.9), (a, 0.5)]) {
            let mut e = Vec::new();
            for offset in [-0.4, -0.2, 0.0, 0.2, 0.4] {
                for phase in 0..8 {
                    let phase = f64::from(phase) * PI / 4.0;
                    let line = 1001.0 + offset;
                    let tones = [(line, 60.0, 0.0), (line + apart, 60.0 * second, phase)];
                    e.push(errors(
                        win,
                        &pops_of_tones(N, &tones),
                        20.0 * (60.0f64 / 128.0).log10(),
                    ));
                }
            }
            let (line, shown) = (largest(&e, 0), largest(&e, 1));
            let rms = [0, 1].map(|i| (square_sum(&e, i) / e.len() as f64).sqrt());
            println!(
                "{win:?} {apart} lines apart, {second}: largest {line:.2} -> {shown:.2} dB, rms {:.2} -> {:.2} dB",
                rms[0], rms[1]
            );
            if shown > line + 0.05 || rms[1] > rms[0] + 0.05 {
                worse.push((win, apart, second));
            }
        }
        for tenth in 0..=5 {
            // clipped to -128 / 127 but for the few samples of its edges
            let square = pops_of_tones(N, &[(101.0 + f64::from(tenth) / 10.0, 1e6, 0.0)]);
            let e = errors(win, &square, 20.0 * (4.0 / PI * 127.5 / 128.0).log10());
            println!("{win:?} square +0.{tenth} line: {:+.2} -> {:+.2} dB", e[0], e[1]);
            assert!(e[1].abs() < 0.15, "{win:?} square +0.{tenth} line: {e:?}");
        }
    }
    assert!(worse.is_empty(), "{worse:?}");
}

/// With a strong tone on an even line elsewhere, the lines kept from read 0 are not beside the
/// peak: it reads its line, not an offset from the lines of the other tone.
#[test]
fn the_peak_away_from_the_strongest_even_line_reads_its_line() {
    let n = FftSize::K16.n() as usize;
    let pops: Vec<u16> = sine(n, 128.0, &[(1001.2, 0.4), (2000.0, 0.3)])
        .iter()
        .map(|&c| i16::from(c) as u16)
        .collect();
    let peak = run_whole(FftSize::K16, Window::Rect, Fold::default(), &pops).peak_dbfs();
    assert_eq!((peak.bin, peak.fine), (1001, 0));
}

/// fft::ZERO_DBFS_CODE (the linear default reference) is the offset peak_dbfs removes from the
/// spectrum's peak code, within the 0.5 code rounding, every window and size.
#[test]
fn zero_dbfs_code_is_the_peak_dbfs_offset() {
    for size in SIZES {
        let codes = sine(size.n() as usize, 100.0, &[(301.0, 1.0)]);
        for win in [Window::Rect, Window::Hann, Window::FlatTop] {
            let r = run_whole(size, win, Fold::default(), &pops_of(&codes));
            let off = f64::from(r.spectrum().peak_code) - f64::from(r.peak_dbfs().code);
            let zero = f64::from(crate::fft::ZERO_DBFS_CODE);
            assert!(
                (off - zero).abs() <= 0.5,
                "{size:?} {win:?}: offset {off} vs zero_dbfs_code {zero}"
            );
        }
    }
}

/// In the linear unit at its default reference (`Fft::with_unit(Unit::Linear)`) a tone of X dBFS
/// (Run::peak_dbfs = the FFT label / `FFT?` level) draws its top at 199 x 10^(X / 20) rows above
/// the bottom, within 2 rows: every window and size, zoom x1 Normal and zoom x2 Average (5 runs, k
/// = 2). Bin-centred tones: the scalloping of an off-bin tone is in both the label and the column
/// (same peak bin power), so the rule holds there too. The zoom x2 peak column code equals the zoom
/// x1 one (the fold is a per-column maximum of the same bin powers).
#[test]
fn linear_row_is_the_dbfs_amplitude() {
    use crate::fft::{Fft, Mode, Unit};
    use crate::fft_view::Trace;
    for size in SIZES {
        for win in [Window::Rect, Window::Hann, Window::FlatTop] {
            let f = Fft { on: true, window: win, ..Fft::default() }.with_unit(Unit::Linear);
            for amp in [127.0, 90.0, 45.0, 20.0, 8.0, 3.0] {
                let pops = pops_of(&sine(size.n() as usize, amp, &[(301.0, 1.0)]));
                let mut top_code = None;
                for (fold, mode, runs) in [
                    (Fold::default(), Mode::Normal, 1),
                    (Fold { start: 0, zoom: 1 }, Mode::Average, 5),
                ] {
                    let r = run_whole(size, win, fold, &pops);
                    let x_db = f64::from(r.peak_dbfs().code) * DB_PER_CODE;
                    let mut t = Trace::new();
                    for _ in 0..runs {
                        t.update(r.cols(), mode, 2, r.peak_dbfs());
                    }
                    let rows = t.rows(&f);
                    let mut c = 0;
                    for (i, &y) in rows.iter().enumerate() {
                        if y > rows[c] {
                            c = i;
                        }
                    }
                    let want = 199.0 * 10f64.powf(x_db / 20.0);
                    let got = f64::from(rows[c]) + 100.0;
                    assert!(
                        (got - want).abs() <= 2.0,
                        "{size:?} {win:?} amp {amp} zoom {}: {x_db:.2} dBFS row {got} vs {want:.1}",
                        fold.zoom
                    );
                    let code = t.code(c);
                    assert_eq!(
                        *top_code.get_or_insert(code),
                        code,
                        "{size:?} {win:?} amp {amp}: zoom x2 peak code"
                    );
                }
            }
        }
    }
}

/// In the dB unit at one reference (ref_code 1000, the default gain) the same sine, on a bin
/// centre, draws its peak at the same row in every window (tolerance 1 row: the coherent-gain
/// offsets agree within 0.5 code = 0.03 row, plus the row rounding), and the readout beside it
/// (Run::peak_dbfs, Trace::dbfs_code of the peak column) says the same dBFS. Every size, amplitudes
/// -0.1 .. -28 dBFS.
#[test]
fn db_row_of_the_same_dbfs_is_the_same_in_every_window() {
    use crate::fft::{Fft, Unit};
    use crate::fft_view::Trace;
    for size in SIZES {
        for amp in [127.0, 90.0, 45.0, 20.0, 8.0] {
            let pops = pops_of(&sine(size.n() as usize, amp, &[(301.0, 1.0)]));
            let mut seen = std::vec::Vec::new();
            for win in [Window::Rect, Window::Hann, Window::FlatTop] {
                let f =
                    Fft { on: true, window: win, unit: Unit::Db, ref_code: 1000, ..Fft::default() };
                let r = run_whole(size, win, Fold::default(), &pops);
                let mut t = Trace::new();
                t.update(r.cols(), crate::fft::Mode::Normal, 2, r.peak_dbfs());
                let rows = t.rows(&f);
                let c = (0..COLUMNS).max_by_key(|&c| (t.code(c), core::cmp::Reverse(c))).unwrap();
                let peak_dbfs = r.peak_dbfs().code;
                seen.push((win, t.code(c), rows[c], peak_dbfs, t.dbfs_code(c).unwrap()));
            }
            std::println!(
                "{size:?} amp {amp}: (window, column code, row, label code, cursor code) {seen:?}"
            );
            for w in &seen[1..] {
                assert!(
                    (i32::from(w.2) - i32::from(seen[0].2)).abs() <= 1,
                    "{size:?} amp {amp}: row {seen:?}"
                );
                assert!(
                    (i32::from(w.3) - i32::from(seen[0].3)).abs() <= 1,
                    "{size:?} amp {amp}: label {seen:?}"
                );
                assert!((w.4 - seen[0].4).abs() <= 1, "{size:?} amp {amp}: cursor {seen:?}");
            }
        }
    }
}

/// Every row of the peak table has the frequency of its own FFT line, at every zoom, size and trace
/// mode: a tone in a wide column read up to half a column wrong.
#[test]
fn every_table_peak_is_its_own_line() {
    use crate::fft::{Fft, Mode, Size, bin_milli_hz, range_milli_hz};
    const RATE: u64 = 1_638_400_000;
    // even bins and both kinds of odd ones (the three folds of a 16K FFT), strongest first
    let tones = [(301.0, 0.4), (704.0, 0.2), (503.0, 0.1), (110.0, 0.05), (907.0, 0.03)];
    // the zooms whose span holds every tone
    for (take, size, zooms) in [(FftSize::K16, Size::K16, 4), (FftSize::K8, Size::K8, 3)] {
        let pops = pops_of(&sine(size.points() as usize, 127.0, &tones));
        for zoom in 0..zooms {
            for mode in [Mode::Normal, Mode::Average, Mode::MaxHold] {
                let f = Fft { on: true, size, zoom, mode, avg_k: 3, ..Fft::default() };
                let fold = Fold { start: 0, zoom };
                let (r, lines) = run_and_lines(take, Window::Hann, fold, &pops);
                let mut t = crate::fft_view::Trace::new();
                (0..2).for_each(|_| t.update_from(&r, &lines, &f));
                let table = crate::fft_peaks::build(&t, &f, RATE);
                let (a, b) = range_milli_hz(&f, RATE);
                for (n, (bin, _)) in tones.iter().enumerate() {
                    let hz = table.row(n, a, b).expect("a row for each tone").milli_hz;
                    let want = bin_milli_hz(*bin as u16, RATE, f.points());
                    assert!(hz.abs_diff(want) <= 1, "{size:?} zoom {zoom} {mode:?} row {n}: {hz}");
                }
            }
        }
    }
}

/// The default dB view shows a full-scale tone whole: a 0 dBFS sine peaks in rows 0..=99 without
/// the clamp (one step down moves it) in every window, and the 8 divisions show 79 dB below it.
#[test]
fn full_scale_tone_is_inside_the_default_view() {
    use crate::fft::Fft;
    use crate::fft_view::{Trace, row};
    for win in [Window::Hann, Window::Rect, Window::FlatTop] {
        let f = Fft { on: true, window: win, ..Fft::default() };
        let r = run_whole(
            FftSize::K16,
            win,
            Fold::default(),
            &pops_of(&sine(16384, 127.0, &[(301.0, 1.0)])),
        );
        let mut t = Trace::new();
        t.update(r.cols(), crate::fft::Mode::Normal, 0, r.peak_dbfs());
        let code = (0..COLUMNS).map(|c| t.code(c)).max().unwrap();
        assert!(
            (code - i32::from(crate::fft::ZERO_DBFS_CODE)).abs() <= 2,
            "premise: 0 dBFS, code {code}"
        );
        let unclamped = ((code - i32::from(f.ref_code)) * f.gain as i32) >> 16;
        assert!(
            (0..=99).contains(&unclamped),
            "{win:?}: a 0 dBFS tone is at row {unclamped}, drawn at {}",
            row(code, &f)
        );
        assert_eq!(
            i32::from(row(code, &f)),
            unclamped,
            "{win:?}: row() is the formula, unclamped here"
        );
        let low = i32::from(crate::fft::ZERO_DBFS_CODE) - (79.0 / DB_PER_CODE) as i32;
        assert_eq!(row(low, &f), -99, "{win:?}: 79 dB below full scale is still on the plot");
    }
}

/// The unrolled i32 FlatTop weight == the reference i64 loop, every n of every size (bit-exact).
#[test]
fn flattop_i32_matches_i64() {
    for n_len in [4usize, 64, 8192, 16384] {
        for n in 0..n_len {
            let j = n * (QN / n_len);
            let mut acc = 0i64;
            for (k, &a) in FLATTOP_Q16.iter().enumerate() {
                let t = a * i64::from(cos_q(k * j));
                acc += if k % 2 == 0 { t } else { -t };
            }
            assert_eq!(
                weight(Window::FlatTop, n, n_len),
                ((acc + (1 << 15)) >> 16) as i32,
                "{n_len} {n}"
            );
        }
    }
}

/// weight() is exactly symmetric (window_in_place relies on it), every window and size.
#[test]
fn window_symmetric() {
    for n_len in [4usize, 64, 8192, 16384] {
        for win in WINDOWS {
            for n in 1..n_len {
                assert_eq!(
                    weight(win, n, n_len),
                    weight(win, n_len - n, n_len),
                    "{win:?} {n_len} {n}"
                );
            }
        }
    }
}

/// xorshift64 stream for the equality tests below.
fn rng(mut x: u64) -> impl FnMut() -> u64 {
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    }
}

/// pf_enc by normalising shift == the reference msb / branch form, random u64 of every bit length.
#[test]
fn pf_enc_equals_branch_form() {
    let reference = |p: u64| {
        if p == 0 {
            return 0;
        }
        let msb = 63 - p.leading_zeros();
        let m = if msb >= PF_MANT { p >> (msb - PF_MANT) } else { p << (PF_MANT - msb) };
        ((msb + 1) << PF_MANT) | (m as u32 & ((1 << PF_MANT) - 1))
    };
    let mut next = rng(0x5555_aaaa_1234_9876);
    for _ in 0..100_000 {
        let p = next() >> (next() % 65 % 64);
        assert_eq!(pf_enc(p), reference(p), "p {p}");
    }
    for b in 0..64 {
        for p in [1u64 << b, (1u64 << b) + 1, (2u64 << b).wrapping_sub(1)] {
            assert_eq!(pf_enc(p), reference(p), "p {p}");
        }
    }
    assert_eq!(pf_enc(0), 0);
}

/// The reference pass 2 pair: one power per bin of both rows (8K: its own product set per bin).
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn pass2_pair_per_bin(
    run: &Run,
    g: &[[i32; 2]; GROUP],
    b: usize,
    bc: usize,
    real: bool,
    arena: &mut [[i16; 2]; M],
) {
    let rev = |k: usize| (k as u16).reverse_bits() as usize >> (16 - LOG2_M);
    let mut gc = [[0i32; 2]; GROUP];
    if bc != b {
        run.row_load(arena, &mut gc, bc);
        fused_stages_row(&mut gc);
    }
    let gc = &gc;
    let rows: &[(usize, &[[i32; 2]; GROUP], &[[i32; 2]; GROUP])] =
        if b == bc { &[(b, g, g)] } else { &[(b, g, gc), (bc, gc, g)] };
    for &(row, own, conj) in rows {
        let row_c = if row == b { bc } else { b };
        for (m, z) in own.iter().enumerate() {
            let p = match real {
                true => {
                    let k = rev(GROUP * row + m);
                    let zm = conj[rev((M - k) % M) - GROUP * row_c];
                    let ([zr, zi], [mr, mi]) = (*z, zm);
                    let (er, ei, or, oi) = (zr + mr, zi - mi, zi + mi, mr - zr);
                    let (c, s) = (cos_q(2 * k), sin_q(2 * k));
                    let p = |a: i32, b: i32| i64::from(a) * i64::from(b);
                    let xr = shr64((i64::from(er) << 15) + p(or, c) + p(oi, s), 15).unsigned_abs();
                    let xi = shr64((i64::from(ei) << 15) + p(oi, c) - p(or, s), 15).unsigned_abs();
                    let (xr, xi) = (xr as u32, xi as u32);
                    u64::from(xr) * u64::from(xr) + u64::from(xi) * u64::from(xi)
                }
                false => {
                    let (zr, zi) = (z[0].unsigned_abs(), z[1].unsigned_abs());
                    u64::from(zr) * u64::from(zr) + u64::from(zi) * u64::from(zi)
                }
            };
            slot_put(&mut arena[GROUP * row + m], pf_enc(p));
        }
    }
}

/// Pair powers vs per-bin powers: the stored pseudo-floats of the pass-2 pair equal (16K) / are
/// within PAIR_LSB scratch LSB of (8K, `pair_pf`) the reference per-bin ones on 200 random
/// conjugate row pairs of random full-range i16 arenas (r = 0 and 32 are the single-row cases),
/// both sizes.
#[test]
fn pair_power_equals_per_bin_power() {
    let mut next = rng(0x1234_5678_9abc_def1);
    for size in SIZES {
        for t in 0..200 {
            let mut arena = Box::new([[0i16; 2]; M]);
            for p in arena.iter_mut() {
                let v = next();
                *p = [v as i16, (v >> 16) as i16];
            }
            let r = if t < 2 { 32 * t } else { (next() % 33) as usize };
            let (b, bc) = (rev6(r), rev6((GROUP - r) % GROUP));
            let mut run = Run::view(size, Window::Rect, Fold::default());
            run.col_k = [FRAC as u8; GROUP]; // every column at the read's exponent
            run.samples = FftSize::K8.n() / 2; // the mean stays in the lines (`less_mean`)
            let (mut tested, mut reference) = (arena.clone(), arena.clone());
            let mut g = [[0i32; 2]; GROUP];
            run.row_load(&arena, &mut g, b);
            fused_stages_row(&mut g);
            // the 8K real split (8K, 16K read 0) / the 16K read 1 powers
            let real = size == FftSize::K8;
            run.pass2_pair(&g, b, bc, real, &mut tested);
            pass2_pair_per_bin(&run, &g, b, bc, real, &mut reference);
            match size {
                FftSize::K16 => assert!(tested == reference, "{size:?} r {r}"),
                // 8K: the i32 pair power |X|^2 against the reference per-bin |2X|^2, the slots of
                // both rows
                FftSize::K8 => {
                    for row in [b, bc] {
                        for m in 0..GROUP {
                            let i = GROUP * row + m;
                            let (a_tested, a_reference) = (
                                2.0 * (pf_dec(slot_get(&tested[i])) as f64).sqrt(),
                                (pf_dec(slot_get(&reference[i])) as f64).sqrt(),
                            );
                            assert!(
                                (a_tested - a_reference).abs()
                                    <= PAIR_LSB + a_reference / (1u64 << 24) as f64,
                                "r {r} row {row} m {m}: |2X| {a_tested} vs {a_reference}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The packed-halfword rotation == the plain products, every twiddle angle j of the table (the
/// +32768 cases included) with y up to the |component| <= 16384 sqrt 2 bound.
#[test]
fn rotate_packed_equals_plain() {
    let mut next = rng(0xdead_beef_0bad_f00d);
    let edge = 23170i16; // 16384 sqrt 2
    for j in 0..QN {
        let (c, s) = (cos_q(j), sin_q(j));
        let mut ys =
            vec![[edge, edge], [-edge, edge], [edge, -edge], [-edge, -edge], [0, 0], [1, -1]];
        ys.extend((0..8).map(|_| [(next() as i16) % edge, (next() as i16) % edge]));
        for y in ys {
            let (yr, yi) = (i32::from(y[0]), i32::from(y[1]));
            let want = [shr(yr * c + yi * s, 15) as i16, shr(yi * c - yr * s, 15) as i16];
            assert_eq!(rotate(y, c, s), want, "j {j} y {y:?}");
        }
    }
}

/// The reference window weight of sample n of an N-point record in Q15 (32768 = 1; FlatTop dips
/// slightly below 0), periodic form as ref_fft `window` (w[n] of cos(2 pi n / N)). N = a power of
/// two, 4..=16384.
fn weight(win: Window, n: usize, n_len: usize) -> i32 {
    let j = n * (QN / n_len);
    match win {
        Window::Rect => 32768,
        Window::Hann => (32768 - cos_q(j)) >> 1,
        Window::FlatTop => flattop_weight(j),
    }
}

/// The reference per-sample dif4_add.
fn dif4_add_per_sample(r: u8, first: usize, x: &[u16], y: &mut [[i16; 2]], win: Window) -> i64 {
    let m_len = y.len();
    let mut sum_w = 0i64;
    for (i, &v) in x.iter().enumerate() {
        let n = first + i;
        let (q, m) = (n / m_len, n % m_len);
        let w = weight(win, n, 4 * m_len);
        sum_w += i64::from(w);
        let s = shr(w * i32::from(code(v)), 10) as i16;
        match (q * r as usize) % 4 {
            0 => y[m][0] += s,
            1 => y[m][1] -= s,
            2 => y[m][0] -= s,
            _ => y[m][1] += s,
        }
    }
    sum_w
}

/// The per-segment dif4_add == the per-sample form on random pop chunks (segments cross the q
/// boundaries), read 1 (the fw's only dif4 read), all windows.
#[test]
fn dif4_add_segments_equal_per_sample() {
    let mut next = rng(0x0123_4567_89ab_cdef);
    let pops: Vec<u16> = (0..4 * M).map(|_| u16::from(next() as u8)).collect();
    for win in WINDOWS {
        for r in [1u8] {
            let (mut tested, mut reference) = ([[0i16; 2]; M], [[0i16; 2]; M]);
            let (mut sw_tested, mut sw_reference) = (0i64, 0i64);
            let mut first = 0;
            while first < pops.len() {
                let len = (1 + next() as usize % 3000).min(pops.len() - first);
                let chunk = &pops[first..first + len];
                sw_tested += dif4_add(first, chunk, &mut tested, win);
                sw_reference += dif4_add_per_sample(r, first, chunk, &mut reference, win);
                first += len;
            }
            assert!(tested == reference && sw_tested == sw_reference, "{win:?} r {r}");
        }
    }
}

/// 16K read 0: `fold2_add` (segments, table walks, FlatTop blocks) == the per-sample fold z[n mod
/// 8192] (n < 8192: =, else +=) shr(weight(win, n, 16384) code, 8) on random pop chunks (crossing
/// the quarter and half boundaries), all windows, a full-range record (the |z| <= 32768 bound: no
/// i16 overflow in the debug build) and noise.
#[test]
fn fold2_add_equals_per_sample() {
    let mut next = rng(0x2468_ace0_1357_9bdf);
    let full: Vec<u16> = (0..4 * M).map(|n| if (n / 3) % 2 == 0 { 0x80 } else { 0x7f }).collect();
    let random: Vec<u16> = (0..4 * M).map(|_| next() as u16).collect();
    for (si, pops) in [full, random].iter().enumerate() {
        for win in WINDOWS {
            let (mut tested, mut reference) = (vec![0x5a5ai16; 2 * M], vec![0i16; 2 * M]);
            let (mut sw_tested, mut sw_reference) = (0i64, 0i64);
            let mut first = 0;
            while first < pops.len() {
                let len = (1 + next() as usize % 3000).min(pops.len() - first);
                sw_tested += fold2_add(first, &pops[first..first + len], &mut tested, win);
                first += len;
            }
            for (n, &v) in pops.iter().enumerate() {
                let w = weight(win, n, 4 * M);
                sw_reference += i64::from(w);
                let t = shr(w * i32::from(code(v)), 8);
                let z = &mut reference[n % (2 * M)];
                *z = if n < 2 * M { t } else { i32::from(*z) + t } as i16;
            }
            assert!(tested == reference && sw_tested == sw_reference, "{win:?} signal {si}");
        }
    }
}

/// The table walks of `pre` == the general cos_q / sin_q forms: Hann 8K weight (cos_first_half,
/// every n <= N / 2 and every j <= 2 QUARTER), the 16K read 1 twiddles for every point m.
#[test]
fn pre_twiddles_equal_cos_sin() {
    for j in 0..=2 * QUARTER {
        assert_eq!(cos_first_half(j), cos_q(j), "j {j}");
    }
    for n in 0..=M {
        assert_eq!(
            (32768 - cos_first_half(n * (QN / (2 * M)))) >> 1,
            weight(Window::Hann, n, 2 * M),
            "n {n}"
        );
    }
    for m in 0..M {
        assert_eq!(
            (i32::from(SIN_Q[QUARTER - m]), i32::from(SIN_Q[m])),
            (cos_q(m), sin_q(m)),
            "read 1 m {m}"
        );
    }
}

/// The reference window step (edge test per sample, i64 sum).
fn apply_window_per_sample(x: &mut [i16], w: impl Fn(usize) -> i32) -> i64 {
    let n_len = x.len();
    let mut sum = 0i64;
    for n in 0..=n_len / 2 {
        let wn = w(n);
        x[n] = shr(wn * i32::from(x[n]), 8) as i16;
        sum += i64::from(wn);
        if n != 0 && n != n_len / 2 {
            x[n_len - n] = shr(wn * i32::from(x[n_len - n]), 8) as i16;
            sum += i64::from(wn);
        }
    }
    sum
}

/// Apply_window (pair walk, i32 sum) == the reference per-sample form, every window, N = 4..16384,
/// codes over the full i8 range (the 8K arena holds codes).
#[test]
fn apply_window_equals_per_sample() {
    let mut next = rng(0x5eed_f00d_1234_5678);
    for win in WINDOWS {
        for log2_n in 2..=14 {
            let n_len = 1usize << log2_n;
            let mut tested: Vec<i16> = (0..n_len).map(|_| i16::from(next() as i8)).collect();
            let mut reference = tested.clone();
            let (sn, so) = (
                {
                    let w = |n: usize| weight(win, n, n_len);
                    window_in_place(&mut tested, w(0), w(n_len / 2), |lo, hi| {
                        window_pairs(lo, hi, 1..n_len / 2, w)
                    })
                },
                apply_window_per_sample(&mut reference, |n| weight(win, n, n_len)),
            );
            assert!(tested == reference && sn == so, "{win:?} N {n_len}");
            // the per-window forms of `pre` (FlatTop: flattop_weights_equal_weight), on any i16 too
            for any in [false, true] {
                let mut tested: Vec<i16> = (0..n_len)
                    .map(|_| if any { next() as i16 } else { i16::from(next() as i8) })
                    .collect();
                let mut reference = tested.clone();
                let sn = match win {
                    Window::Rect => apply_window_rect(&mut tested),
                    Window::Hann => apply_window_hann(&mut tested),
                    Window::FlatTop => continue,
                };
                let so = apply_window_per_sample(&mut reference, |n| weight(win, n, n_len));
                assert!(tested == reference && sn == so, "{win:?} N {n_len} own form");
            }
        }
    }
}

/// Flattop_weights (table walks, two terms per loop) == weight(FlatTop, n, N) for every n of N =
/// 8.. 16384 in random blocks (block starts on and off the quadrant cuts), and apply_window_flattop
/// == the reference per-sample window.
#[test]
fn flattop_weights_equal_weight() {
    let mut next = rng(0xf1a7_70b0_0000_0003);
    for log2_n in 3..=14 {
        let (n_len, dj) = (1usize << log2_n, QN >> log2_n);
        for _ in 0..4 {
            let mut n0 = 0;
            while n0 < n_len {
                let l = (1 + next() as usize % FLATTOP_BLOCK).min(n_len - n0);
                let mut buf = [0i32; FLATTOP_BLOCK];
                flattop_weights(n0 * dj, dj, &mut buf[..l]);
                for (i, &w) in buf[..l].iter().enumerate() {
                    assert_eq!(w, weight(Window::FlatTop, n0 + i, n_len), "N {n_len} n {}", n0 + i);
                }
                n0 += l;
            }
        }
        let mut tested: Vec<i16> = (0..n_len).map(|_| i16::from(next() as i8)).collect();
        let mut reference = tested.clone();
        let (sn, so) = (
            apply_window_flattop(&mut tested),
            apply_window_per_sample(&mut reference, |n| weight(Window::FlatTop, n, n_len)),
        );
        assert!(tested == reference && sn == so, "apply N {n_len}");
    }
}

/// The 8K load (flat copy) puts sample n into part n % 2 of point n / 2, any piece boundaries.
#[test]
fn load_8k_flat_equals_per_sample() {
    let mut next = rng(0x0bad_cafe_0000_0001);
    let pops: Vec<u16> = (0..2 * M).map(|_| next() as u16).collect();
    let mut arena = Box::new([[0i16; 2]; M]);
    let mut r = Run::view(FftSize::K8, Window::Hann, Fold::default());
    let mut first = 0;
    while first < pops.len() {
        let len = (1 + next() as usize % 200).min(pops.len() - first);
        r.load(0, first, &pops[first..first + len], &mut arena);
        first += len;
    }
    for (n, &v) in pops.iter().enumerate() {
        assert_eq!(arena[n / 2][n % 2], i16::from(code(v)), "n {n}");
    }
}

const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");

/// The 0 dBFS column code per window (Window discriminant: Rect, Hann, FlatTop) of the FPGA-unit
/// codes the golden vector recorded (1920 + 128 log2 cg); the view uses the one `ZERO_DBFS_CODE`,
/// and the vector is not regenerated.
const RECORDED_ZERO_DBFS: [i32; 3] = [1920, 1792, 1637];

/// The golden cases: both sizes x all windows x {sine on/off bin, two tones, noise, full-scale
/// square}, plain + FPGA view (odd signal index); `step` sees the arena after every compute step.
/// Per case: key, spectrum, the FPGA-unit offset in codes (0: dBFS), the f64 reference columns
/// (dBFS; 16K only, the arithmetic of the vector is not the 16K one).
fn golden_cases(mut step: impl FnMut(&[[i16; 2]; M])) -> Vec<(String, Spectrum, i32, Vec<f64>)> {
    let mut out = Vec::new();
    for size in SIZES {
        let n = size.n() as usize;
        let square: Vec<i8> = (0..n).map(|i| if (i / 37) % 2 == 0 { 127 } else { -128 }).collect();
        let signals = [
            sine(n, 127.0, &[(1000.0, 1.0)]),
            sine(n, 90.0, &[(333.3, 1.0), (2047.6, 0.01)]),
            noise(n, 7, 40),
            square,
        ];
        for win in WINDOWS {
            for (si, codes) in signals.iter().enumerate() {
                let pops: Vec<u16> = codes.iter().map(|&c| i16::from(c) as u16).collect();
                let fold = Fold::default();
                let mut arena = Box::new([[0i16; 2]; M]);
                // the odd cases recorded column codes of a per-window offset (RECORDED_ZERO_DBFS):
                // add that offset to the dBFS codes
                let mut r = Run::view(size, win, fold);
                for read in 0..size.reads() {
                    for (i, chunk) in pops.chunks(2048).enumerate() {
                        r.load(read, i * 2048, chunk, &mut arena);
                    }
                    for s in ComputeStep::ALL {
                        r.compute(read, s, &mut arena, &mut [0; COLUMNS]);
                        step(&arena);
                    }
                }
                let f64_cols = if size == FftSize::K16 {
                    fft_ref::fold(&bin_db(codes, win), 0, 0)
                } else {
                    Vec::new()
                };
                let mut sp = dbfs(r.spectrum());
                let offset = if si % 2 == 1 { RECORDED_ZERO_DBFS[win as usize] } else { 0 };
                if offset != 0 {
                    for c in sp.cols.iter_mut() {
                        *c += offset as i16;
                    }
                    sp.peak_code += offset as i16;
                }
                out.push((format!("{size:?} {win:?} {si}"), sp, offset, f64_cols));
            }
        }
    }
    out
}

/// Precision rule of the FFT (peak bin equal, power within `TOL_CODES`) of `got` against the
/// recorded vector line `want` (`<key> | <peak bin> <peak code> <the 300 column codes>` of the
/// reference arithmetic): panics on a key / peak bin mismatch or a peak / column code more than
/// TOL_CODES off. `visible` = the lowest reference code that is judged at TOL_CODES: a column below
/// it is the arithmetic's own rounding floor (a flat record under Hann: bins of 1-2 scratch LSB,
/// -126..-175 dBFS, where one LSB is an octave = 64 codes and no change of a rounding can hold 10
/// codes); such a column only has to stay below `visible` + TOL_CODES. FLOOR_CODE = every column
/// judged. Column 0 has no judge here: the recorded spectra hold the mean of the record
/// (`assert_close_to_f64` judges it). Returns the largest code deviation (peak code,
/// judged columns, columns below `visible`).
pub(crate) fn assert_close_to_vector(
    key: &str,
    got: &Spectrum,
    want: &str,
    visible: i16,
) -> (i32, i32, i32) {
    let (k, v) = want.split_once(" | ").unwrap_or_else(|| panic!("vector line of {key}"));
    assert_eq!(k, key, "vector key");
    let v: Vec<i32> = v.split_whitespace().map(|t| t.parse().unwrap()).collect();
    assert_eq!(v.len(), 2 + COLUMNS, "{key}: vector length");
    assert_eq!(i32::from(got.peak_bin), v[0], "{key}: peak bin");
    let d_peak = (i32::from(got.peak_code) - v[1]).abs();
    assert!(d_peak <= TOL_CODES, "{key}: peak code {d_peak} off (limit {TOL_CODES})");
    let (mut d_col, mut d_below) = (0, 0);
    for (c, (&g, &w)) in got.cols.iter().zip(&v[2..]).enumerate().skip(1) {
        let d = (i32::from(g) - w).abs();
        if w >= i32::from(visible) {
            assert!(
                d <= TOL_CODES,
                "{key}: column {c} {d} codes off: {g} vs {w} (limit {TOL_CODES})"
            );
            d_col = d_col.max(d);
        } else {
            assert!(
                i32::from(g) < i32::from(visible) + TOL_CODES,
                "{key}: column {c} rose into view: {g} vs {w}"
            );
            d_below = d_below.max(d);
        }
    }
    (d_peak, d_col, d_below)
}
pub(crate) const TOL_CODES: i32 = 10;

/// The column floor of the MCU FFT arithmetic (dBFS), from the K8 golden cases against f64
/// (`k8_spectra_within_the_arithmetic_floor_of_f64`): on noiseless synthetic records the rounding
/// of the i16 arena store and the twiddles leaves columns at ~-105 dBFS (the vector the golden K8
/// spectra recorded misses the rule against f64 by up to 75 codes at -99 dBFS, either way).
const ARITH_FLOOR_DBFS: f64 = -105.0;

/// Tolerance (codes) of a column whose f64 reference is `f` dBFS: TOL_CODES + the arithmetic floor
/// added as a vector of either phase (ARITH_FLOOR_DBFS; -80 dBFS: +10 codes, -90: +38, -99: +107).
fn f64_tol_codes(f: f64) -> i32 {
    let a = 10f64.powf((ARITH_FLOOR_DBFS - f) / 20.0).min(0.999);
    TOL_CODES
        + ((-(1.0 - a).log10() * 20.0).max((1.0 + a).log10() * 20.0) / DB_PER_CODE).ceil() as i32
}

/// Tolerance (codes) of column 0 of the golden case `key` against f64: `f64_tol_codes` of the
/// reference `f` dBFS alone, as the recorded column 0 holds the mean of the record. The clipped
/// square (signal 3) under FlatTop has a limit of its own: the window step rounds code -128 times
/// an odd weight away from zero, which leaves -87 dBFS on line 1 (default view: from -79.6 dBFS).
fn column0_tol_codes(key: &str, f: f64) -> i32 {
    const CLIPPED_SQUARE_FLATTOP: [(&str, i32); 2] =
        [("K8 FlatTop 3", 120), ("K16 FlatTop 3", 180)];
    let own = CLIPPED_SQUARE_FLATTOP.iter().find(|(k, _)| *k == key);
    own.map_or(f64_tol_codes(f), |&(_, limit)| limit)
}

/// The precision rule (`assert_close_to_vector`) of a spectrum against the f64 reference `f64_cols`
/// (dBFS; `offset` = the FPGA-unit offset of `got` in codes), the judge of the 16K spectra (its
/// even bins come from the folded 8K real path, not the arithmetic the vectors recorded): the peak
/// bin and code as the recorded vector line `want` (TOL_CODES); every column whose reference is at
/// or above `visible_db` within f64_tol_codes of it or no farther from it than the recorded
/// arithmetic (the 16K read 1 bins kept its arithmetic: its columns may sit where the recorded ones
/// did); a column below `visible_db` stays below it or no higher than the recorded arithmetic's own
/// floor (+ TOL_CODES). Returns the largest code deviation (peak code vs the vector, judged columns
/// vs f64).
pub(crate) fn assert_close_to_f64(
    key: &str,
    got: &Spectrum,
    offset: i32,
    want: &str,
    f64_cols: &[f64],
    visible_db: f64,
) -> (i32, i32) {
    let (k, v) = want.split_once(" | ").unwrap_or_else(|| panic!("vector line of {key}"));
    assert_eq!(k, key, "vector key");
    let v: Vec<i32> = v.split_whitespace().map(|t| t.parse().unwrap()).collect();
    assert_eq!(
        (v.len(), f64_cols.len()),
        (2 + COLUMNS, COLUMNS),
        "{key}: vector / reference length"
    );
    assert_eq!(i32::from(got.peak_bin), v[0], "{key}: peak bin");
    let d_peak = (i32::from(got.peak_code) - v[1]).abs();
    assert!(d_peak <= TOL_CODES, "{key}: peak code {d_peak} off (limit {TOL_CODES})");
    let visible = (visible_db / DB_PER_CODE).floor() as i32 + offset;
    let mut d_col = 0;
    for (c, ((&g, &o), &f)) in got.cols.iter().zip(&v[2..]).zip(f64_cols).enumerate() {
        let (g, f_code) = (i32::from(g), (f / DB_PER_CODE).round() as i32 + offset);
        if f >= visible_db {
            let d = (g - f_code).abs();
            let tol = match c {
                0 => column0_tol_codes(key, f),
                _ => f64_tol_codes(f).max((o - f_code).abs()),
            };
            assert!(
                d <= tol,
                "{key}: column {c} {d} codes off f64: {g} vs {f_code} (recorded {o}, tolerance {tol})"
            );
            d_col = d_col.max(d);
        } else {
            assert!(
                g < visible.max(o) + TOL_CODES,
                "{key}: column {c} rose into view: {g} vs f64 {f_code} (recorded {o})"
            );
        }
    }
    (d_peak, d_col)
}

/// Precision guard of the FFT numerics (the FFT need not be bit-exact, only correct = the peak
/// bin + 10 codes): every golden case against the golden spectra vector (`tests/vectors/`, not
/// published), the spectra that the bit-exact arithmetic gave on the same cases (a hash over the
/// arena after every step + the spectrum matched it when the vector was recorded). The hash itself
/// cannot hold once a step rounds differently, so the cases are judged on the spectrum; the vector
/// is never regenerated from a later arithmetic.
#[recorded::recorded("scope-core/tests/vectors/fft_golden_spectra.txt")]
#[test]
fn golden_spectra_within_the_code_tolerance() {
    let vec = std::fs::read_to_string(format!("{VECTORS}/fft_golden_spectra.txt")).unwrap();
    let cases = golden_cases(|_| {});
    assert_eq!(vec.lines().count(), cases.len(), "vector cases");
    let mut worst = (0, 0);
    for ((key, s, offset, f64_cols), want) in cases.iter().zip(vec.lines()) {
        // 16K: judged against the f64 reference on the columns >= -100 dBFS (assert_close_to_f64)
        let (dp, dc) = if f64_cols.is_empty() {
            let (dp, dc, _) = assert_close_to_vector(key, s, want, FLOOR_CODE);
            (dp, dc)
        } else {
            assert_close_to_f64(key, s, *offset, want, f64_cols, -100.0)
        };
        eprintln!(
            "golden spectra: {key}: peak bin equal, peak code {dp} off, columns max {dc} codes off"
        );
        worst = (worst.0.max(dp), worst.1.max(dc));
    }
    eprintln!(
        "golden spectra: worst peak code {} / column {} codes off the bit-exact reference",
        worst.0, worst.1
    );
}

/// ARITH_FLOOR_DBFS holds for the 8K spectra (the arithmetic the 16K read 0 shares): every K8
/// golden case passes assert_close_to_f64 at -100 dBFS.
#[recorded::recorded("scope-core/tests/vectors/fft_golden_spectra.txt")]
#[test]
fn k8_spectra_within_the_arithmetic_floor_of_f64() {
    let vec = std::fs::read_to_string(format!("{VECTORS}/fft_golden_spectra.txt")).unwrap();
    let mut worst = 0;
    for ((key, s, offset, _), want) in
        golden_cases(|_| {}).iter().zip(vec.lines()).filter(|((k, ..), _)| k.starts_with("K8"))
    {
        let n = FftSize::K8.n() as usize;
        let square: Vec<i8> = (0..n).map(|i| if (i / 37) % 2 == 0 { 127 } else { -128 }).collect();
        let signals = [
            sine(n, 127.0, &[(1000.0, 1.0)]),
            sine(n, 90.0, &[(333.3, 1.0), (2047.6, 0.01)]),
            noise(n, 7, 40),
            square,
        ];
        let (win, si) = (
            WINDOWS.iter().find(|w| key.contains(&format!(" {w:?} "))).unwrap(),
            key.rsplit(' ').next().unwrap().parse::<usize>().unwrap(),
        );
        let f64_cols = fft_ref::fold(&bin_db(&signals[si], *win), 0, 0);
        worst = worst.max(assert_close_to_f64(key, s, *offset, want, &f64_cols, -100.0).1);
    }
    eprintln!("golden spectra: worst K8 column {worst} codes off f64");
}

/// `Run::compute` is a safe pub fn: any step order (pass 2 before pass 1 is done, pass 1 halves
/// twice or swapped, steps repeated) stays defined behaviour (the debug build checks
/// `assert_unchecked`, shift amounts and i32 overflow). The results are garbage there; the fw
/// order's are the other tests'. Not covered (garbage in, no undefined behaviour, but a debug
/// overflow panic): a pass 2 quarter twice, or the post step before every pass 2 quarter ran (power
/// slots read as points).
#[test]
fn compute_any_step_order_is_defined() {
    let codes = sine(8192, 120.0, &[(333.0, 1.0), (1200.0, 0.7)]);
    let pops = pops_of(&codes);
    let mut orders: Vec<Vec<u8>> = vec![
        vec![1, 3],
        vec![3, 1],
        vec![2, 3],
        vec![1, 3, 4, 5, 6, 2],
        vec![6, 5, 4, 3, 2, 1, 0],
        vec![2, 1, 3, 4, 5, 6],
        vec![1, 1, 3, 2, 2, 4],
    ];
    let mut seed = 0x2545_f491u32;
    for _ in 0..12 {
        orders.push(
            (0..10)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8 % 7
                })
                .collect::<Vec<u8>>(),
        );
    }
    for size in [FftSize::K8, FftSize::K16] {
        for order in &orders {
            let mut arena = Box::new([[0i16; 2]; M]);
            let mut r = Run::view(size, Window::Hann, Fold::default());
            for (i, chunk) in pops.chunks(2048).enumerate() {
                r.load(0, i * 2048, chunk, &mut arena);
            }
            let mut done = [false; 7];
            for &step in order {
                if step >= 3 && std::mem::replace(&mut done[step as usize], true) {
                    continue;
                }
                r.compute(0, ComputeStep::at(u32::from(step)), &mut arena, &mut [0; COLUMNS]);
            }
        }
    }
}

/// FNV1a over `bytes`, continued from `h`.
fn fnv(h: u64, bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(h, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The arena and the weight sum after a load or a compute step, as one number.
fn digest(h: u64, run: &Run, arena: &[[i16; 2]; M]) -> u64 {
    let points = arena.as_flattened().iter().flat_map(|v| v.to_le_bytes());
    fnv(fnv(h, points), run.sum_w.to_le_bytes())
}

/// Digests of `load_and_window_bits_are_pinned`: per size (8K, 16K) and window (Rect, Hann,
/// FlatTop) the records random pops, full-scale square, all codes -128.
const PINNED_LOADS: [[[u64; 3]; 3]; 2] = [
    [
        [0x94ce_5951_dc4a_da1c, 0x630e_ac68_7ef2_936e, 0xc715_d6e5_4c5c_94cd],
        [0x1b78_0eed_0dc7_7ed9, 0xf163_1de6_9707_2cf4, 0x5253_ef05_bf46_d6ca],
        [0x1570_fac6_b047_4161, 0x3844_0f30_ee3f_a8bf, 0x9033_4fd9_b7f7_2002],
    ],
    [
        [0xa3d6_baa5_63f6_005f, 0xcd7e_1fc0_9dc1_b91e, 0x4196_6c43_9cbd_793d],
        [0xd25a_512b_58d6_de52, 0xee7b_ba19_35af_e195, 0x9e54_aa00_14c9_8468],
        [0xbaac_b42e_c0d3_d01c, 0x472e_b52e_a661_d017, 0x1fb2_fb98_fdf1_bbf5],
    ],
];

/// Every load the firmware runs (both record lengths, each read in its order, all windows), bit for
/// bit: the arena and the weight sum after the pops of a read and after its window / twiddle step,
/// and the spectrum with its peak at the end. The same bits for every way the pops are cut (64 =
/// the firmware's pieces, 1000 and random ones cross the quarters of the record, 8192 = whole
/// halves), on an arena that holds old data.
#[test]
fn load_and_window_bits_are_pinned() {
    let mut next = rng(0x3c6e_f372_fe94_f82b);
    let mut got = PINNED_LOADS;
    for (si, size) in [FftSize::K8, FftSize::K16].into_iter().enumerate() {
        let n = n_of(size);
        let records: [Vec<u16>; 3] = [
            (0..n).map(|_| next() as u16).collect(),
            (0..n).map(|i| if (i / 37) % 2 == 0 { 0x80 } else { 0x7f }).collect(),
            vec![0x80; n],
        ];
        for (wi, win) in WINDOWS.into_iter().enumerate() {
            for (ri, pops) in records.iter().enumerate() {
                let digests = [64usize, 1000, 8192, 0].map(|piece| {
                    let mut run = Run::view(size, win, Fold::default());
                    let mut arena = Box::new([[0x5a5ai16, -1234]; M]);
                    let mut h = 0xcbf2_9ce4_8422_2325;
                    for read in 0..size.reads() {
                        let mut first = 0;
                        while first < n {
                            let len = if piece == 0 { 1 + next() as usize % 3000 } else { piece };
                            let len = len.min(n - first);
                            run.load(read, first, &pops[first..first + len], &mut arena);
                            first += len;
                        }
                        h = digest(h, &run, &arena);
                        run.compute(read, ComputeStep::Pre, &mut arena, &mut [0; COLUMNS]);
                        h = digest(h, &run, &arena);
                        for &step in &ComputeStep::ALL[1..] {
                            run.compute(read, step, &mut arena, &mut [0; COLUMNS]);
                        }
                    }
                    let s = run.spectrum();
                    // column 0: the_position_of_a_trace_is_not_in_its_spectrum
                    let codes =
                        s.cols[1..].iter().chain([&s.peak_code]).flat_map(|v| v.to_le_bytes());
                    fnv(fnv(h, codes), s.peak_bin.to_le_bytes())
                });
                assert_eq!(digests, [digests[0]; 4], "{n} {win:?} record {ri}: a cut shows");
                got[si][wi][ri] = digests[0];
            }
        }
    }
    assert!(got == PINNED_LOADS, "{got:#018x?}");
}

/// A trace moved up or down keeps its spectrum: a square at 0 and 50 or 50.4 codes lower has the
/// same first column (the line at 0 Hz) and the same floor, within one row of the default view.
/// Else a position on the screen reads as a signal at 0 Hz.
#[test]
fn the_position_of_a_trace_is_not_in_its_spectrum() {
    const ROW_CODES: i32 = 9; // 10 dB per division of 25 rows
    const BOTTOM: i32 = -1692; // dBFS code of the lowest row
    for size in SIZES {
        for win in WINDOWS {
            let n = n_of(size);
            let at = |low_by: f64| {
                let mut next = rng(77);
                let codes: Vec<i8> = (0..n)
                    .map(|i| {
                        let square = if (i / 125) % 2 == 0 { 25.0 } else { -25.0 };
                        let noise = (next() >> 11) as f64 / (1u64 << 53) as f64 * 3.0 - 1.5;
                        (square + noise - low_by).round() as i8
                    })
                    .collect();
                let s = run(size, win, &codes);
                let row = |c: i32| c.max(BOTTOM);
                let mean = s.cols.iter().map(|&c| row(i32::from(c))).sum::<i32>() / COLUMNS as i32;
                let want = fft_ref::fold(&bin_db(&codes, win), 0, 0)[0] / DB_PER_CODE;
                (row(i32::from(s.cols[0])), mean, row(want.round() as i32))
            };
            let (first, floor, _) = at(0.0);
            let (f, m, _) = at(50.0);
            assert!(
                (f - first).abs() <= ROW_CODES && (m - floor).abs() <= ROW_CODES,
                "{size:?} {win:?}: column 0 {f} vs {first}, mean {m} vs {floor}"
            );
            // a part of a code changes the noise of the ADC steps: f64 says what is in the record
            let (f, _, want) = at(50.4);
            assert!((f - want).abs() <= ROW_CODES, "{size:?} {win:?}: column 0 {f} vs f64 {want}");
        }
    }
}
