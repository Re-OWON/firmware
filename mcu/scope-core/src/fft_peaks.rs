//! FFT peak table + THD: the top five peaks of the shown spectrum (frequency, dBFS) and the total
//! harmonic distortion of the strongest one, from the trace the view draws (`fft_view::Trace`: what
//! is on the screen, so Average / Max hold show their own table).
//!
//! Resolution: a peak is one of the 300 view columns (a column folds the strongest of its bins), so
//! its frequency is the column centre, span / 300 wide; the strongest peak takes the exact bin of
//! the last run (`Trace::peak`) when that bin lies in its column. A peak is a local maximum outside
//! the DC lobe columns (`fft_mcu::dc_bins`), at least MIN_SEP columns from a stronger one, within
//! WINDOW_CODES (60 dB) of the strongest and at least NOISE_CODES (10 dB) above the trace minimum.
//! THD = sqrt(sum of the harmonic powers 2..=HARMONICS / fundamental power) (the amplitude ratio)
//! of the harmonics that lie inside the shown span and clear the same threshold (a harmonic in a
//! neighbouring column of the fundamental cannot be resolved: no THD). The harmonic's level is the
//! strongest of its column and the two next to it; without the exact bin the fundamental lies
//! anywhere in its column, so harmonic h is searched h / 2 columns to each side, and harmonics too
//! close for that give no THD.
//!
//! The DC lobe columns take no part in the comparison of a column with its left neighbour, so
//! the first column after them may be a peak and row 0 is the marker's peak (`Trace::peak`: the
//! strongest bin outside the lobe). A column that can hold a bin of the main lobe of the
//! fundamental is never read as a harmonic: the lobe reaches `dc_bins` bins to each side of the
//! peak bin, a column holds at least span / COLUMNS bins, so that many columns (rounded up) to
//! each side; a harmonic whose search range reaches them gives no THD.

use crate::fft::{self, Fft, PeakLevel};
use crate::fft_mcu::{COLUMNS, dc_bins};
use crate::fft_view::Trace;
use crate::num::isqrt;

/// Rows of the table.
pub const ROWS: usize = 5;
/// Fewest columns between two table peaks (a Hann main lobe is four bins wide; a column holds at
/// least one bin).
pub const MIN_SEP: usize = 4;
/// Peaks must be within this many codes of the strongest (60 dB; 1 code = 3.0103 / 64 dB).
const WINDOW_CODES: i32 = 1276;
/// ... and at least this many codes above the trace minimum (10 dB).
const NOISE_CODES: i32 = 213;
/// Highest harmonic of the THD.
pub const HARMONICS: u64 = 6;

/// The peaks, strongest first: screen column and level of each, THD. Packed (the table is copied
/// into the screen view and the label: columns instead of 64-bit frequencies keep it at 32 bytes,
/// fw stack frames); the frequency of a row is the centre of its column in the shown span (`row`),
/// the strongest peak's own bin when it lies in its column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PeakTable {
    col: [u16; ROWS],
    tenth_db: [i16; ROWS],
    /// Row 0's exact bin frequency minus its column centre (mHz); 0 = the column centre.
    exact0: i32,
    /// THD in 0.01 % plus one; 0 = no strongest peak, no resolvable harmonic inside the span or
    /// none above the threshold.
    thd1: u32,
    /// Rows in use (rows 0..n).
    n: u8,
}

/// Centre of column `c` in the span `start_milli_hz..stop_milli_hz`.
#[inline(never)] // one copy: the table rows and the FFT.CSV columns (files::fft_csv)
pub fn centre(c: u16, start_milli_hz: u64, stop_milli_hz: u64) -> u64 {
    start_milli_hz
        + (2 * u64::from(c) + 1) * (stop_milli_hz - start_milli_hz) / (2 * COLUMNS as u64)
}

impl PeakTable {
    /// No peak (= `Default`, usable in a const).
    pub const EMPTY: PeakTable =
        PeakTable { col: [0; ROWS], tenth_db: [0; ROWS], exact0: 0, thd1: 0, n: 0 };

    /// Row `n` in the shown span `start_milli_hz..stop_milli_hz`; None = no such peak.
    pub fn row(&self, n: usize, start_milli_hz: u64, stop_milli_hz: u64) -> Option<PeakLevel> {
        if n >= self.n as usize {
            return None;
        }
        let c = centre(self.col[n], start_milli_hz, stop_milli_hz);
        let milli_hz = if n == 0 { c.saturating_add_signed(i64::from(self.exact0)) } else { c };
        Some(PeakLevel { milli_hz, tenth_db: i32::from(self.tenth_db[n]) })
    }

    /// Rows in use.
    #[expect(
        clippy::len_without_is_empty,
        reason = "len is the number of rows in use of the fixed peak table; the table is never asked for emptiness, so an is_empty would be dead code in the image"
    )]
    pub const fn len(&self) -> u8 {
        self.n
    }

    /// THD in 0.01 %; None = no strongest peak, no resolvable harmonic inside the span or none
    /// above the threshold.
    pub fn thd_centi(&self) -> Option<u32> {
        self.thd1.checked_sub(1)
    }

    fn push(&mut self, col: usize, exact_off: i32, tenth_db: i32) {
        let n = self.n as usize;
        self.col[n] = col as u16;
        self.tenth_db[n] = tenth_db as i16;
        if n == 0 {
            self.exact0 = exact_off;
        }
        self.n += 1;
    }
}

/// 2^(-f/64) in Q30 for f = 0..63 (repeated product of the Q30 root R = 2^(-1/64)).
const POW64: [u32; 64] = pow64();

const fn pow64() -> [u32; 64] {
    const R_Q30: u64 = 1_062_175_491; // round(2^30 x 2^(-1/64))
    let mut t = [0u32; 64];
    let mut v: u64 = 1 << 30;
    let mut f = 0;
    while f < 64 {
        t[f] = v as u32; // <= 2^30
        v = (v * R_Q30 + (1 << 29)) >> 30;
        f += 1;
    }
    t
}

/// Power ratio 2^(-e/64) in Q32 of a level `e` codes below the reference (e >= 0).
fn ratio_q32(e: i32) -> u64 {
    let e = e.max(0) as u32;
    (u64::from(POW64[(e % 64) as usize]) << 2).checked_shr(e / 64).unwrap_or(0)
}

/// The first column whose first bin (fft_mcu::fold_bins: `start + ceil(c * span / COLUMNS)`) is
/// at or above bin `dc`, the end of the DC lobe; one u32 division, no scan.
fn first_peak_column(start: u32, span: u32, dc: u32) -> usize {
    match dc.saturating_sub(start) {
        0 => 0,
        k => ((k - 1) * COLUMNS as u32 / span.max(1) + 1) as usize,
    }
}

/// The table of trace `t` at view `f` and sample rate `rate_milli_sps`; every row None for a trace
/// without a run.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn build(t: &Trace, f: &Fft, rate_milli_sps: u64) -> PeakTable {
    let mut out = PeakTable::default();
    if !t.is_valid() {
        return out;
    }
    let (start_milli_hz, stop_milli_hz) = fft::range_milli_hz(f, rate_milli_sps);
    let dc = dc_bins(f.window, f.size.shift());
    // columns holding a bin of the DC lobe (below `first_col`) are no peaks
    let first_col = first_peak_column(fft::shown_start_bin(f), fft::span_bins(f), dc as u32);
    let code = |c: usize| t.code(c);
    let min_code = (0..COLUMNS).map(code).min().unwrap_or(0);
    let top = (first_col..COLUMNS).map(code).max().unwrap_or(0);
    // the threshold; above the code floor 0 (a column without a level)
    let floor = (top - WINDOW_CODES).max(min_code + NOISE_CODES);
    let is_max = |c: usize| {
        let v = code(c);
        v >= floor
            // DC columns (before `first_col`) take no part: a higher DC skirt hides no tone
            && (c == first_col || v > code(c - 1))
            // equal columns are one top or, with a higher one after them, a shoulder
            && (c + 1..COLUMNS).map(code).find(|&l| l != v).is_none_or(|l| v > l)
    };
    // the exact bin of the run's peak counts when it lies in the strongest peak's column
    let exact = t.peak_column(f);
    let mut cols = [usize::MAX; ROWS];
    for n in 0..ROWS {
        let best = (first_col..COLUMNS)
            .filter(|&c| is_max(c) && cols[..n].iter().all(|&p| p.abs_diff(c) >= MIN_SEP))
            .max_by_key(|&c| (code(c), core::cmp::Reverse(c)));
        let Some(c) = best else { break };
        cols[n] = c;
        let mid = centre(c as u16, start_milli_hz, stop_milli_hz);
        let milli_hz = match exact {
            Some((bin, col)) if n == 0 && col == c => {
                fft::bin_milli_hz(bin, rate_milli_sps, f.points())
            }
            _ => mid,
        };
        out.push(
            c,
            (milli_hz as i64 - mid as i64) as i32,
            fft::code_db_tenths((code(c) - i32::from(fft::ZERO_DBFS_CODE)) as i16),
        );
    }
    let is_exact = exact.is_some_and(|(_, col)| col == cols[0]);
    if let (Some(p), c0) = (out.row(0, start_milli_hz, stop_milli_hz), cols[0]) {
        // a column holds at least span / COLUMNS bins: the main lobe (dc bins to each side of the
        // fundamental's peak bin) reaches at most this many columns to each side
        let lobe_cols = dc.div_ceil((fft::span_bins(f) as usize / COLUMNS).max(1));
        let span = (start_milli_hz, stop_milli_hz);
        out.thd1 = thd(t, c0, p.milli_hz, is_exact, lobe_cols, span, floor)
            .map_or(0, |v| v.saturating_add(1));
    }
    out
}

/// THD (0.01 %) of the fundamental in column `c0` at `f0` mHz (of its exact bin, else of the
/// column centre): harmonics 2..=HARMONICS inside the span `(start, stop)` mHz. The `lobe_cols`
/// columns to each side of `c0` may hold the main lobe of the fundamental: no search reaches them.
fn thd(
    t: &Trace,
    c0: usize,
    f0: u64,
    is_exact: bool,
    lobe_cols: usize,
    (start_milli_hz, stop_milli_hz): (u64, u64),
    floor: i32,
) -> Option<u32> {
    let l1 = t.code(c0);
    let (mut sum, mut seen) = (0u64, false);
    for h in 2..=HARMONICS {
        let fh = f0 * h;
        if fh >= stop_milli_hz {
            break;
        }
        if fh < start_milli_hz {
            continue;
        }
        let ch =
            ((fh - start_milli_hz) * COLUMNS as u64 / (stop_milli_hz - start_milli_hz)) as usize;
        let (reach, nearest) =
            if is_exact { (1, 0) } else { (h.div_ceil(2) as usize, HARMONICS as usize + 1) };
        // the search range ch - reach..=ch + reach clear of the lobe columns c0 -+ lobe_cols
        if ch.abs_diff(c0) < nearest.max(reach + lobe_cols + 1) {
            return None;
        }
        seen = true;
        let lh = (ch.saturating_sub(reach)..(ch + reach + 1).min(COLUMNS)).map(|c| t.code(c)).max();
        if let Some(lh) = lh.filter(|&l| l >= floor) {
            sum += ratio_q32(l1 - lh);
        }
    }
    // sqrt(sum / 2^32) x 100 % = sqrt(sum x 10^8 / 2^32) in 0.01 %
    (seen && sum > 0).then(|| isqrt((sum * 100_000_000) >> 32) as u32)
}

#[cfg(test)]
#[path = "fft_peaks_tests.rs"]
mod tests;
