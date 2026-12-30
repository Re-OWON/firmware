//! MCU run FFT: the spectrum of a held record computed on the MCU in the 16 KB arena (`take.rs`
//! ARENA_POINTS = 4096 complex points of i16), one compute step per main-loop pass
//! (`take::Step::Compute`). A 4096-point complex radix-2 DIF FFT in two fused passes of six stages
//! (i32 scratch, FRAC = 8), then `post`: power codes (1/64 octave of power, `fft::ZERO_DBFS_CODE` =
//! 0 dBFS = full-scale sine on a bin centre, FLOOR_CODE = no power) folded into 300 view columns.
//! 8K takes one read, 16K two. Stage layout, the 8K real split, the 16K reads and why the path is
//! i32: `mcu/scope-core/README.md`, section "fft_mcu".

use crate::fft::{Peak, Size, Window};
use crate::meas_stream::code;
use crate::take::{ARENA_POINTS, ComputeStep, FftSize};

/// Complex points of the core FFT (= the arena).
pub const M: usize = ARENA_POINTS;
const LOG2_M: u32 = 12;
/// View columns (c < 300).
pub const COLUMNS: usize = 300;
/// Power code of an empty bin: -200 dB (ref_fft FLOOR_DB) in 1/64 octave = -200 / (10 log10 2) x
/// 64.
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
    /// log2 of the span (bins across the 300 columns) of a spectrum of 2^log2_b bins: B >> zoom,
    /// zoom clamped so a column covers >= 1 bin.
    #[inline(always)]
    pub fn log2_span(self, log2_b: u32) -> u32 {
        log2_b - u32::from(self.zoom).min(log2_b - 9)
    }

    /// (start, log2 span) for a spectrum of 2^log2_b bins.
    pub(crate) fn span(self, log2_b: u32) -> (usize, u32) {
        let l = self.log2_span(log2_b);
        (self.start.min(((1u32 << log2_b) - (1 << l)) as u16) as usize, l)
    }

    /// The first bin of column `c`, counted from the start bin of a span of 2^log2_span bins.
    #[inline(always)]
    pub(crate) fn first_bin(c: usize, log2_span: u32) -> usize {
        (c << log2_span).div_ceil(COLUMNS)
    }

    /// The column of bin `bin`, counted as in `first_bin`.
    pub(crate) fn column(bin: u16, log2_span: u32) -> usize {
        (usize::from(bin) * COLUMNS) >> log2_span
    }

    /// The start bin the view shows for an `n`-point FFT (n = 2^k >= 1024): `start` clamped to B -
    /// span.
    pub fn clamped_start(self, n: u32) -> u16 {
        debug_assert!(n >= 1024 && n.is_power_of_two(), "no FFT size: {n}");
        self.span(n.trailing_zeros() - 1).0 as u16
    }
}

/// Bins of the DC main lobe left out of the peak search: rect 0, Hann 0-1, flat-top 0-4. In a view
/// of the 8K take at N = 8192 >> `shift` the lobe keeps its width in 8K bins: the view bins it
/// reaches into.
pub fn dc_bins(win: Window, shift: u8) -> usize {
    let bins = match win {
        Window::Rect => 1,
        Window::Hann => 2,
        Window::FlatTop => 5,
    };
    dc_view_bins(bins, shift)
}

/// The view bins (2^`shift` 8K bins each) that the first `bins` 8K bins reach into.
fn dc_view_bins(bins: usize, shift: u8) -> usize {
    ((bins - 1) >> shift) + 1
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

/// sin(2 pi j / QN) in Q15, any j. Inlined: it runs for every butterfly and window sample.
#[inline(always)]
pub(crate) const fn sin_q(j: usize) -> i32 {
    // Branch-free (a quadrant match compiles to a jump table per lookup): odd quadrants mirror the
    // index (QUARTER - i, 1..=QUARTER), quadrants 2 / 3 negate.
    let (q, i) = ((j / QUARTER) & 3, j % QUARTER);
    let v = SIN_Q[if q & 1 == 0 { i } else { QUARTER - i }] as i32; // Q15 <= 32768
    let neg = -((q >> 1) as i32); // 0 or -1
    (v ^ neg) - neg
}

#[inline(always)]
pub(crate) const fn cos_q(j: usize) -> i32 {
    sin_q(j + QUARTER)
}

/// y (cos - j sin) for a point y = [re, im] and Q15 c, s (|c|, |s| <= 32768): [shr(re c + im s,
/// 15), shr(im c - re s, 15)]. Both sums are one packed 16-bit dot product (re / im and c / s as
/// the halfwords of a word) when c and s fit i16; +32768 does not (W^0 and W^-j: the plain
/// products).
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

mod bins;
mod fine;
mod stages;
mod window;

use bins::{
    PF_MANT, code_of, line_slot, log2_of_parts, log2_q16, pair_pf, pair_point, pair_rows, pf_dec,
    pf_enc_point, pf_log2_parts, rev6, slot_get, slot_put,
};
use fine::EvenLines;
use stages::{
    FRAC, GROUP, ROW_TW, Twiddle, column_shifts, column_store, fused_stages_column,
    fused_stages_row, radix4_point_sums, row_stages_tail, shr,
};
use window::{
    MEAN_SHARE_FLATTOP, apply_window_flattop, apply_window_hann, apply_window_rect, dif4_add,
    fold2_add, mean_shares,
};

#[cfg(test)]
use bins::pf_enc;
#[cfg(test)]
use stages::{FUSED, column_load, column_peak, fused_stages, q31, shr64};
#[cfg(test)]
use window::{
    FLATTOP_BLOCK, FLATTOP_Q16, cos_first_half, flattop_weight, flattop_weights, window_in_place,
    window_pairs,
};

/// Result of one take-run FFT: what the view draws and the peak read-out shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spectrum {
    /// Power code (1/64 octave; `ZERO_DBFS_CODE` = 0 dBFS) per view column.
    pub cols: [i16; COLUMNS],
    /// Strongest bin of the displayed span outside the DC main lobe (lowest bin on a tie) and its
    /// power code; bin 0 / FLOOR_CODE when every such bin is empty.
    pub peak_bin: u16,
    pub peak_code: i16,
}

/// Left shift of the load into the scratch for the 8K path's bins (the 8K take, the 16K read 0).
const LOAD_SHIFT_8K: i32 = 8;
/// The same for the 16K read 1 (its y sums are 2 bits coarser, `dif4_add`).
const LOAD_SHIFT_16K_READ1: i32 = 10;
/// log2 of the half amplitude 64 of a full-scale sine in the loaded record (the 0 dBFS bin).
const HALF_AMPLITUDE_LOG2: i32 = 6;

/// Level offset (octaves of power) of a record loaded with `load_shift` left shift bits: the power
/// scales as the amplitude squared, and a full-scale sine's half amplitude is 2^6.
const fn level_offset(load_shift: i32) -> i32 {
    2 * (load_shift - HALF_AMPLITUDE_LOG2)
}

/// `ZERO_DBFS_CODE` as a Q16 log2 level (1 code = 2^10): the fold adds it to the columns and the
/// peak, `Run::peak_dbfs` removes it again.
const ZERO_DBFS_Q16: i32 = (crate::fft::ZERO_DBFS_CODE as i32) << 10;

/// The FFT line of each view column: the bin the column's level is of, counted from the column's
/// first (`Fold::first_bin`). Not in `Run`: two runs may be kept, one computes at a time.
pub type Lines = [u8; COLUMNS];

/// The strongest bin of a run: its number, the offset of its tone (`Peak::fine`) and its Q16 level.
#[derive(Clone, Copy)]
struct Strongest {
    bin: u16,
    fine: i8,
    level: i32,
}

/// One take-run FFT run on one held record: `load` the pops of each read, then
/// `compute(read, 0..FFT_COMPUTE_STEPS)`.
#[cfg_attr(test, derive(Clone))]
pub struct Run {
    size: FftSize,
    win: Window,
    /// Sum of the window weights over the N samples, Q15.
    sum_w: i64,
    /// Block exponent of the current read (stage shifts so far; the fused store may make it
    /// negative).
    exp: i16,
    /// Pass 1: each column's store shift k_j (the fewest right shifts that fit its stage 0-5 output
    /// in i16). After pass 1 (`align_columns`): column j's load shift into the pass 2 scratch,
    /// FRAC - (kmax - k_j) as an i8 (negative = rounded right shift).
    col_k: [u8; GROUP],
    /// Pass 1: the largest column shift so far = the read's common exponent; pass 2 aligns each
    /// column to it.
    kmax: u8,
    /// The windowed sum of the record (the line at 0 Hz) in 128 weight x code, of the read that has
    /// it (`less_mean`).
    line0: i32,
    /// After pass 1: every column aligns by a left shift (kmax - k_j <= FRAC for all j).
    align_left: bool,
    /// `col_k` holds the pass 2 load shifts (`align_columns` ran since the last pass 1 step):
    /// `compute` aligns first when a pass 2 step comes before pass 1 finished (a safe pub fn: any
    /// step order), so `align_left` is never stale for `row_stages`.
    aligned: bool,
    cols: [i16; COLUMNS],
    /// None until a non-empty bin of the search range; its `fine` stands after the last read.
    peak: Option<Strongest>,
    /// 16K: what read 0 leaves for the offset of the peak.
    even: EvenLines,
    fold: Fold,
    /// The view's N = 8192 >> fold_shift (8K take only): the fold merges 2^fold_shift adjacent 8K
    /// bins into one view bin (maximum power), so the columns and the peak bin are the view's N / 2
    /// bins; 0 = N is the take's.
    fold_shift: u8,
    /// A 16K view of the 8K take (a record too short for the 16K one): 8K bin k is view bin 2k.
    half_bins: bool,
    /// Samples of the record in the 8K take: 8192, or a shorter record (`pad_short`).
    samples: u16,
}

/// The arena `x` of the 8K take of a record shorter than it: the record's `samples` codes from
/// element 0 on, less their rounded mean, and zeros after them. DC of a padded record has side
/// lobes in every bin, which would stand beside a small tone as lines. |code - mean| <= 255, so
/// that 128 x it fits the elements.
fn pad_short(x: &mut [i16], samples: usize) {
    let (record, rest) = x.split_at_mut(samples);
    rest.fill(0);
    let n = samples as i32;
    let sum: i32 = record.iter().map(|&v| i32::from(v)).sum();
    let mean = (sum + n / 2).div_euclid(n) as i16; // of i8 codes
    record.iter_mut().for_each(|v| *v -= mean);
}

impl Run {
    /// The view run over the span `fold`, N = the take's.
    pub fn view(size: FftSize, win: Window, fold: Fold) -> Self {
        Self::view_shifted(size, win, fold, Size::K8, FftSize::K8.n())
    }

    /// The view run of the 8K take as a view of size `shown` (N = 8192 >> shift): view bin v = the
    /// 8K bins v 2^shift .. (v + 1) 2^shift - 1 (their strongest), `fold` and the peak bin count
    /// view bins. The level stays the 8K one (the coherent gain sum_w / N is the same at every N).
    /// No effect on a 16K take. The shift is an argument, not a step on a finished Run: a Run moved
    /// by value costs its caller a second copy of `cols` on the stack. `samples` = what the 8K take
    /// reads of the record (`FftSize::samples_of`).
    pub fn view_shifted(size: FftSize, win: Window, fold: Fold, shown: Size, samples: u16) -> Self {
        Run {
            size,
            win,
            sum_w: 0,
            exp: 0,
            col_k: [0; GROUP],
            kmax: 0,
            line0: 0,
            align_left: true,
            aligned: true,
            cols: [FLOOR_CODE; COLUMNS],
            peak: None,
            even: EvenLines::NONE,
            fold,
            fold_shift: if size == FftSize::K8 { shown.shift() } else { 0 },
            half_bins: size == FftSize::K8 && shown == Size::K16,
            samples,
        }
    }

    /// Pops `first..first + pops.len()` of read `read`. 8K: what the DMA does (sample 2k / 2k + 1
    /// -> re / im of point k, codes of the FIFO pops as meas_stream::code); 16K: `dif4_add` (the
    /// pieces of a read in stream order: the first quarter's pops set their points, so the arena
    /// needs no zeroing).
    // this crate's code for the per-sample loop, not the size-first caller's (fpgamap take-run
    // `poll`, in fw)
    #[inline(never)]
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
                if first == 0 {
                    self.sum_w = 0; // the read starts over: its weights count once
                }
                self.sum_w += fold2_add(first, pops, arena.as_flattened_mut(), self.win);
            }
            FftSize::K16 => {
                dif4_add(first, pops, arena, self.win);
            }
        }
    }

    /// Compute step `step` of read `read`. `lines` = those of this run from its first step to its
    /// last (`Pre` of read 0 clears them).
    #[cfg_attr(target_os = "none", optimize(speed))]
    pub fn compute(
        &mut self,
        read: u8,
        step: ComputeStep,
        arena: &mut [[i16; 2]; M],
        lines: &mut Lines,
    ) {
        match step {
            ComputeStep::Pre => {
                if read == 0 {
                    lines.fill(0);
                }
                self.pre(read, arena);
            }
            ComputeStep::Columns0 | ComputeStep::Columns1 => {
                self.pass1(step as usize - ComputeStep::Columns0 as usize, arena);
            }
            ComputeStep::Rows0 | ComputeStep::Rows1 | ComputeStep::Rows2 | ComputeStep::Rows3 => {
                if !self.aligned {
                    // a step order the take plan never runs: defined, the spectrum is garbage
                    self.align_columns();
                }
                let quarter = step as usize - ComputeStep::Rows0 as usize;
                self.pass2(quarter, self.size == FftSize::K8 || read == 0, arena);
            }
            ComputeStep::Post => self.post(read, arena, lines),
        }
    }

    /// The view columns of `spectrum` by reference (no Spectrum copy on a small stack frame).
    pub fn cols(&self) -> &[i16; COLUMNS] {
        &self.cols
    }

    pub fn spectrum(&self) -> Spectrum {
        let peak = self.peak();
        Spectrum { cols: self.cols, peak_bin: peak.bin, peak_code: peak.code }
    }

    /// `Spectrum::peak_bin` and `peak_code` of `spectrum`, without its columns.
    pub fn peak(&self) -> Peak {
        match self.peak {
            Some(p) => Peak { bin: p.bin, code: code_of(p.level), fine: p.fine },
            None => Peak::NONE,
        }
    }

    /// Bins of the DC main lobe in the take's own bins: a window of half the take has lobes of
    /// twice the bins.
    fn dc_bins_8k(&self) -> usize {
        dc_bins(self.win, 0) << u8::from(self.samples <= FftSize::K8.n() / 2)
    }

    /// Bins of the DC main lobe in view bins (`dc_bins` of the record this run read).
    pub fn dc_lobe(&self) -> u8 {
        (dc_view_bins(self.dc_bins_8k(), self.fold_shift) << u8::from(self.half_bins)) as u8
    }

    /// The peak in dBFS: Spectrum::peak_bin / peak_code without `ZERO_DBFS_CODE`; (0, FLOOR_CODE)
    /// when every bin is empty. What the FFT label and `FFT?` show.
    #[inline(never)]
    pub fn peak_dbfs(&self) -> Peak {
        match self.peak {
            Some(p) => Peak { bin: p.bin, code: code_of(p.level - ZERO_DBFS_Q16), fine: p.fine },
            None => Peak::NONE,
        }
    }

    fn pre(&mut self, read: u8, arena: &mut [[i16; 2]; M]) {
        self.exp = 0;
        match self.size {
            FftSize::K8 => {
                // One window per loop and each mirror pair n, N - n from one weight. A short record
                // stands in the shortest power of two that holds it.
                let samples = usize::from(self.samples);
                let x = arena.as_flattened_mut();
                if samples < x.len() {
                    pad_short(x, samples);
                }
                let x = &mut x[..samples.next_power_of_two()];
                self.sum_w = match self.win {
                    // the record alone: its level is over its own samples
                    Window::Rect => apply_window_rect(&mut x[..samples]),
                    Window::Hann => apply_window_hann(x),
                    Window::FlatTop => apply_window_flattop(x),
                };
            }
            // Read 0: the load windowed the folded record (`fold2_add`).
            FftSize::K16 if read == 0 => {}
            FftSize::K16 => {
                // Read 1: y W_16384^m, W = cos - j sin; |y| <= 16384 sqrt 2: rotated components fit
                // i16. The angle m stays in the first quadrant: cos = T[QUARTER - m], sin = T[m]
                // (test pre_twiddles_equal_cos_sin).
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
    /// (`row_load`), so every pass 2 input is within 2^(k_j - kmax - 1) + 2^(-FRAC - 1) of the
    /// exact value: never coarser than a global store (error 1/2). Exponent: + kmax - FRAC here, -
    /// FRAC for pass 2's scaling (a small arena gains bits).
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
            self.kmax = self.kmax.max(k as u8);
        }
        if h == 1 {
            self.exp += i16::from(self.kmax) - 2 * FRAC as i16;
            self.align_columns();
        }
    }

    /// Column shifts k_j -> the pass 2 load shifts (`col_k`, `align_left`): column j is stored at
    /// k_j and the read's exponent is kmax, so its points load at FRAC - (kmax - k_j) (left while
    /// the scratch's fraction bits hold it).
    fn align_columns(&mut self) {
        // Every load shift is clamped to <= FRAC (only a step order the take plan never runs has a
        // k_j above kmax) and align_left is read off the shifts themselves: the unsafe hint in
        // `row_stages` holds whatever col_k held.
        let mut left = true;
        for k in self.col_k.iter_mut() {
            let sh = (FRAC as i32 - (i32::from(self.kmax) - i32::from(*k))).min(FRAC as i32);
            left &= sh >= 0;
            *k = sh as i8 as u8;
        }
        self.align_left = left;
        self.aligned = true;
    }

    /// Pass 2 load of row b (element m = column m's point b) into the scratch at the common
    /// exponent kmax, x 2^FRAC: column m is shifted by its load shift `col_k[m]` (left, or rounded
    /// right when negative; kmax - k_m <= 16 - 1, so |a| << FRAC stays far below 2^30). The common
    /// case (`align_left`: left shifts only) is read by `row_stages` directly.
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

    /// Pass 2 row b: `row_load` + `fused_stages_row`, bit for bit (test
    /// row_stages_equal_load_and_stages). The common case (`align_left`) reads the row in the first
    /// stage pair (no load pass: the load shifts on the points as the butterfly reads them), sums
    /// of every butterfly first, then one loop per twiddle power (as `fused_stages_column`;
    /// butterfly 0 has W^0: no products).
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
                // SAFETY: align_left = every load shift is in 0..=FRAC (align_columns); tells the
                // compiler that the shift needs no masking.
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

    /// Pass 2, quarter `q`: for r in the quarter's range of 0..=32, rows b = rev6(r) and b' =
    /// rev6(-r mod 64) (bins k = r mod 64 and their conjugates M - k) get stages 6-11 in i32; each
    /// bin's power, from i32 (8K: 2X = Z[k] + conj Z[M-k] + W_8192^k (Z[k] - conj Z[M-k]) / j; 16K:
    /// |Z[k]|^2), replaces the bin's own arena slot as a pseudo-float (both rows are read before
    /// either is written).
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
        &mut self,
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
            // r = 0 and r = 32: the conjugate bin M - k = 64 ((64 - [r != 0] - q) mod 64) + r is in
            // the row itself (q = rev6(m)); each pair is handled at its lower position, k = 0 and k
            // = M / 2 are their own conjugates.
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
        let r = rev6(b);
        if r < MEAN_SHARE_FLATTOP.len() {
            self.less_mean(r, g, &gc, real, arena);
        }
    }

    /// The mean of the record comes off the lines 0..=4, so that the position of a trace is not in
    /// its spectrum. `g`, `gc` = the rows of the outputs `r` and M - `r` of the read (`pass2_pair`). A
    /// constant under the window has these lines only and line 0 is its size (`mean_shares`); all
    /// are real, so that a mirrored output takes the same share. Not for a record in half the take
    /// or less: its window is cut, `pad_short` has taken its mean in whole codes.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    fn less_mean(
        &mut self,
        r: usize,
        g: &[[i32; 2]; GROUP],
        gc: &[[i32; 2]; GROUP],
        real: bool,
        arena: &mut [[i16; 2]; M],
    ) {
        if self.size == FftSize::K8 && self.samples <= FftSize::K8.n() / 2 {
            return;
        }
        let (z, zm) = (g[0], if r == 0 { g[0] } else { gc[GROUP - 1] });
        // the line, its output, its point, and the bits its read is coarser than that of line 0
        let (line, output, point, coarser) = match (real, r) {
            (true, _) => (r << u8::from(self.size == FftSize::K16), r, pair_point(z, zm, r), 0),
            (false, 0) => (1, 0, z, LOAD_SHIFT_16K_READ1 - LOAD_SHIFT_8K),
            (false, 1) => (3, M - 1, zm, LOAD_SHIFT_16K_READ1 - LOAD_SHIFT_8K),
            (false, _) => return,
        };
        let Some(&share) = mean_shares(self.win).get(line) else { return };
        // both reads at the block exponent 0, the largest there is (kmax <= 2 FRAC): a level of
        // -130 dBFS is still whole steps
        let down = (-self.exp).clamp(0, 2 * FRAC as i16) as u32;
        let [re, im] = point.map(|v| v >> down);
        if line == 0 {
            self.line0 = re;
        }
        let of_mean = (i64::from(self.line0) * i64::from(share)) >> (16 + coarser);
        let e = pf_enc_point([re + of_mean as i32, im]);
        // back in the power scale of the read's other slots
        let e = if e == 0 { 0 } else { e + (2 * down << PF_MANT) };
        slot_put(&mut arena[line_slot(output)], e);
    }

    /// Fold the pass 2 bin powers of read `read` into the view columns and the peak. 8K: bins k;
    /// 16K read 0: bins 2k (`fold2_add`); read 1: bins 4k + 1 and the bins 4k + 3: the record is
    /// real, so X[N - n] = conj X[n] and the output k >= 2048 of read 1 (bin 4k + 1 >= N / 2) has
    /// the power of bin N - (4k + 1) = 4 (4095 - k) + 3.
    #[cfg_attr(target_os = "none", optimize(speed))]
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    fn post(&mut self, read: u8, arena: &[[i16; 2]; M], lines: &mut Lines) {
        match (self.size, read) {
            (FftSize::K8, _) => self.fold_bins(arena, lines, 0, 0),
            (FftSize::K16, 1) => {
                self.fold_bins(arena, lines, 1, 0);
                self.fold_bins(arena, lines, 3, M - 1);
            }
            (FftSize::K16, _) => self.fold_bins(arena, lines, 0, 0),
        }
        self.refine_peak(read, arena);
    }

    /// Fold the bins stride k + phase (8K stride 1, in a 16K view 2; 16K read 0 (phase 0) stride 2,
    /// read 1 stride 4; k < bins) into the view columns and the peak. Column c covers the bins
    /// first_bin(c) .. first_bin(c + 1) - 1 (first_bin(c) = start + ceil(c 2^log2_span / COLUMNS)),
    /// so it is the k range [k_of(first_bin(c)), k_of(first_bin(c + 1))) and its inner loop is a
    /// plain maximum over the bins' slots; the peak search (bins outside the DC lobe) only runs on
    /// the k from k_dc on. Bin k's power sits in the slot of output k ^ slot_flip (flip = M - 1:
    /// the mirrored outputs, output M - 1 - k).
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn fold_bins(
        &mut self,
        arena: &[[i16; 2]; M],
        lines: &mut Lines,
        phase: usize,
        slot_flip: usize,
    ) {
        let (bins, off, log2_b, stride_log2) = match (self.size, phase) {
            (FftSize::K8, _) if !self.half_bins => (M, level_offset(LOAD_SHIFT_8K), 12, 0),
            // read 0: the 8K real path on the folded record (arena = 128 w code as 8K), bins 2k of
            // the 16K sum_w; the 8K take in a 16K view stands on the same bins
            (FftSize::K8, _) | (FftSize::K16, 0) => (M, level_offset(LOAD_SHIFT_8K), 13, 1),
            (FftSize::K16, _) => (M / 2, level_offset(LOAD_SHIFT_16K_READ1), 13, 2),
        };
        let shift = u32::from(self.fold_shift);
        let (start, log2_span) = self.fold.span(log2_b - shift);
        let dc = usize::from(self.dc_lobe());
        // Q16 levels stay in i32: log2_q16 < 64 << 16 = 2^22; exp is a sum of a few shift counts
        // (|exp| < 2^8), so |base| < 2^26 and no level reaches 2^27
        let log2_sum_w = log2_q16(self.sum_w.max(1) as u64);
        let base = ((2 * i32::from(self.exp) + off) << 16) - 2 * log2_sum_w + ZERO_DBFS_Q16;
        let level = |p: u64| if p == 0 { None } else { Some(log2_q16(p) + base) };
        let first_bin = |c: usize| start + Fold::first_bin(c, log2_span);
        // first k at or above `bin` (stride 1 / 4: ceil((bin - phase) / stride)), at most `bins` (a
        // view bin is 2^shift 8K bins; shift 0 for 16K)
        let k_of = |bin: usize| {
            (((bin.saturating_sub(phase) + (1 << stride_log2) - 1) >> stride_log2) << shift)
                .min(bins)
        };
        // pass 2 left the bin power (8K: |X|^2, 16K: |Z|^2) as a pseudo-float in the bin's own
        // slot; the maxima compare the pseudo-floats themselves (pf_enc is strictly monotone;
        // decoded once per column / peak: a u64 decode of every bin would be most of the post
        // cost).
        let power = |k: usize| slot_get(&arena[line_slot(k) ^ slot_flip]);
        // the strongest bin power of the k range, four bins per step, and the first k of its step
        let strongest = |from: usize, to: usize| {
            let (mut k, mut max, mut at) = (from, 0u32, from);
            while k < to {
                let (step, p) = if k + 4 <= to {
                    (4, power(k).max(power(k + 1)).max(power(k + 2)).max(power(k + 3)))
                } else {
                    (1, power(k))
                };
                if p > max {
                    (max, at) = (p, k);
                }
                k += step;
            }
            (max, at)
        };
        // the bin of the maximum `strongest` found (the first of equal ones)
        let bin_of = |(max, at): (u32, usize)| {
            let k = (at..at + 3).find(|&k| power(k) == max).unwrap_or(at + 3);
            ((k << stride_log2) + phase) >> shift
        };
        let k_dc = k_of(dc);
        // the strongest bin outside the DC lobe (power 0: none yet) and its column
        let mut best = ((0u32, 0usize), 0usize);
        let mut k0 = k_of(first_bin(0));
        for (c, line) in lines.iter_mut().enumerate() {
            let k1 = k_of(first_bin(c + 1));
            let split = k_dc.clamp(k0, k1);
            let (lobe, open) = (strongest(k0, split), strongest(split, k1));
            if open.0 > best.0.0 {
                best = (open, c);
            }
            let max = if lobe.0 > open.0 { lobe } else { open };
            if self.flush(c, max.0, base) {
                *line = (bin_of(max) - first_bin(c)) as u8;
            }
            k0 = k1;
        }
        let (max, best_col) = best;
        if let Some(l) = level(pf_dec(max.0)) {
            let best_bin = bin_of(max) as u16;
            let better = match self.peak {
                None => true,
                Some(p) => l > p.level || (l == p.level && best_bin < p.bin),
            };
            if better {
                self.peak = Some(Strongest { bin: best_bin, fine: 0, level: l });
                // of two bins of one code the peak's: the table and the marker name one line
                lines[best_col] = (usize::from(best_bin) - first_bin(best_col)) as u8;
            }
        }
    }

    /// cols[col] = the larger of itself and the code of the column's strongest bin power `e`
    /// (pseudo-float; 0 = no bin: unchanged); `base` = the level offset. True when it rose. A 16K
    /// column gets three folds: read 0 one, read 1 two.
    #[inline(always)]
    fn flush(&mut self, col: usize, e: u32, base: i32) -> bool {
        if e == 0 {
            return false;
        }
        let (msb, m) = pf_log2_parts(e);
        let code = code_of(log2_of_parts(msb, m) + base);
        let rose = code > self.cols[col];
        if rose {
            self.cols[col] = code;
        }
        rose
    }
}

#[cfg(test)]
#[path = "fft_mcu_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "fft_padding_tests.rs"]
mod padding_tests;
