//! FFT peak table + THD: the top five peaks of the shown spectrum (frequency, dBFS) and the total
//! harmonic distortion of the strongest one, from the trace the view draws (`fft_view::Trace`:
//! what is on the screen, so Average / Max hold show their own table). A peak is the strongest
//! line of one of the 300 view columns: a local maximum outside the DC lobe, at least MIN_SEP
//! columns from a stronger one, within WINDOW_CODES (60 dB) of the strongest and NOISE_CODES (10
//! dB) above the trace minimum. THD = sqrt(sum of the harmonic powers 2..=HARMONICS / fundamental
//! power). Harmonic search ranges and the DC-lobe rule: `mcu/scope-core/README.md`, section
//! "fft_peaks".

use crate::fft::{self, Fft, PeakLevel};
use crate::fft_mcu::{COLUMNS, Fold};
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

/// The peaks, strongest first: FFT line and level of each, THD. Packed (the table is copied into
/// the screen view and the label: lines instead of 64-bit frequencies keep it small, fw stack
/// frames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PeakTable {
    /// Bins from the first of the shown span (`Trace::peak_line`).
    line: [u16; ROWS],
    tenth_db: [i16; ROWS],
    /// THD in 0.01 % plus one; 0 = no strongest peak, no resolvable harmonic inside the span or
    /// none above the threshold.
    thd1: u32,
    /// Rows in use (rows 0..n).
    n: u8,
    /// `Peak::fine` of the last run's peak and the row on its line; 0 = no row has an offset.
    fine: i8,
    fine_row: u8,
    /// The shown span is 2^log2_span bins.
    log2_span: u8,
}

/// Centre of column `c` in the span `start_milli_hz..stop_milli_hz`.
#[inline(never)] // one copy: the cursor lines and the FFT.CSV columns (files::fft_csv)
pub fn centre(c: u16, start_milli_hz: u64, stop_milli_hz: u64) -> u64 {
    start_milli_hz
        + (2 * u64::from(c) + 1) * (stop_milli_hz - start_milli_hz) / (2 * COLUMNS as u64)
}

impl PeakTable {
    /// No peak (= `Default`, usable in a const).
    pub const EMPTY: PeakTable = PeakTable {
        line: [0; ROWS],
        tenth_db: [0; ROWS],
        thd1: 0,
        n: 0,
        fine: 0,
        fine_row: 0,
        log2_span: 0,
    };

    /// Row `n` in the shown span `start_milli_hz..stop_milli_hz`; None = no such peak.
    pub fn row(&self, n: usize, start_milli_hz: u64, stop_milli_hz: u64) -> Option<PeakLevel> {
        if n >= self.n as usize {
            return None;
        }
        let fine = if n == usize::from(self.fine_row) { self.fine } else { 0 };
        let span = stop_milli_hz - start_milli_hz;
        let milli_hz =
            start_milli_hz + fft::fine_milli_hz(self.line[n], fine, span, 1 << self.log2_span);
        Some(PeakLevel { milli_hz, tenth_db: i32::from(self.tenth_db[n]) })
    }

    /// The row whose line lies in the view column `c`; None = no row there.
    pub fn in_column(
        &self,
        c: usize,
        start_milli_hz: u64,
        stop_milli_hz: u64,
    ) -> Option<PeakLevel> {
        // a line of 0 behind the last row is no row: `row` says so
        let column = |line| Fold::column(line, u32::from(self.log2_span));
        let n = self.line.iter().position(|&line| column(line) == c)?;
        self.row(n, start_milli_hz, stop_milli_hz)
    }

    /// The view column the line of row `n` lies in; None = no such peak.
    #[inline(always)] // into the caller's slow flash
    pub fn column(&self, n: usize) -> Option<usize> {
        let line = *self.line.get(n).filter(|_| n < usize::from(self.n))?;
        Some(Fold::column(line, u32::from(self.log2_span)))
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

/// The first column whose first bin (fft_mcu::fold_bins: `start + ceil(c * span / COLUMNS)`) is at
/// or above bin `dc`, the end of the DC lobe; one u32 division, no scan.
fn first_peak_column(start: u32, span: u32, dc: u32) -> usize {
    match dc.saturating_sub(start) {
        0 => 0,
        k => ((k - 1) * COLUMNS as u32 / span.max(1) + 1) as usize,
    }
}

/// The peaks of a trace: their columns, strongest first, and the threshold.
pub(crate) struct Peaks {
    cols: [usize; ROWS],
    n: usize,
    /// Least code of a peak; above the code floor 0 (a column without a level).
    floor: i32,
}

impl Peaks {
    pub(crate) fn columns(&self) -> &[usize] {
        &self.cols[..self.n]
    }
}

/// The peaks of trace `t` at view `f`.
#[inline(never)] // one copy: the trace update and the table
pub(crate) fn find(t: &Trace, f: &Fft) -> Peaks {
    // columns holding a bin of the DC lobe (below `first_col`) are no peaks
    let first_col =
        first_peak_column(fft::shown_start_bin(f), fft::span_bins(f), t.dc_bins(f) as u32);
    let (mut min_code, mut top) = (i32::MAX, 0);
    for c in 0..COLUMNS {
        let v = t.code(c);
        min_code = min_code.min(v);
        if c >= first_col {
            top = top.max(v);
        }
    }
    let floor = (top - WINDOW_CODES).max(min_code + NOISE_CODES);
    // One walk from the right finds the tops (this runs in every pass): a column higher than its
    // left neighbour, and the first different level on its right is lower. DC columns (before
    // `first_col`) take no part: a higher DC skirt hides no tone. Two tops never touch.
    let mut tops = [0u16; COLUMNS / 2];
    let (mut n, mut right, mut falls) = (0, -1, false);
    for c in (first_col..COLUMNS).rev() {
        let v = t.code(c);
        if v != right {
            if v < right && falls && right >= floor {
                tops[n] = c as u16 + 1;
                n += 1;
            }
            falls = v > right;
            right = v;
        }
    }
    if falls && right >= floor {
        tops[n] = first_col as u16;
        n += 1;
    }
    let mut out = Peaks { cols: [0; ROWS], n: 0, floor };
    while out.n < ROWS {
        // from the right: of equal levels the leftmost stays
        let (mut best, mut level) = (None, floor);
        for c in tops[..n].iter().map(|&c| usize::from(c)) {
            let v = t.code(c);
            if v >= level && out.columns().iter().all(|&p| p.abs_diff(c) >= MIN_SEP) {
                (best, level) = (Some(c), v);
            }
        }
        let Some(c) = best else { break };
        out.cols[out.n] = c;
        out.n += 1;
    }
    out
}

/// The table of trace `t` at view `f` and sample rate `rate_milli_sps`; every row None for a trace
/// without a run.
#[cfg_attr(target_os = "none", optimize(size))]
pub fn build(t: &Trace, f: &Fft, rate_milli_sps: u64) -> PeakTable {
    if !t.is_valid() {
        return PeakTable::EMPTY;
    }
    let log2_span = fft::span_bins(f).trailing_zeros();
    let peaks = find(t, f);
    let mut out = PeakTable { n: peaks.n as u8, log2_span: log2_span as u8, ..PeakTable::EMPTY };
    let run_peak = t.peak().unwrap_or(fft::Peak::NONE);
    let start_bin = fft::shown_start_bin(f);
    for (n, &c) in peaks.columns().iter().enumerate() {
        out.line[n] = t.peak_line(c, log2_span);
        if start_bin + u32::from(out.line[n]) == u32::from(run_peak.bin) {
            (out.fine, out.fine_row) = (run_peak.fine, n as u8);
        }
        out.tenth_db[n] =
            fft::code_db_tenths((t.code(c) - i32::from(fft::ZERO_DBFS_CODE)) as i16) as i16;
    }
    let span = fft::range_milli_hz(f, rate_milli_sps);
    if let Some(p) = out.row(0, span.0, span.1) {
        // a column holds at least span / COLUMNS bins: the main lobe (dc bins to each side of the
        // fundamental's peak bin) reaches at most this many columns to each side
        let lobe_cols = t.dc_bins(f).div_ceil((fft::span_bins(f) as usize / COLUMNS).max(1));
        out.thd1 = thd(t, peaks.cols[0], p.milli_hz, lobe_cols, span, peaks.floor)
            .map_or(0, |v| v.saturating_add(1));
    }
    out
}

/// THD (0.01 %) of the fundamental in column `c0` at `f0` mHz: harmonics 2..=HARMONICS inside the
/// span `(start, stop)` mHz. The `lobe_cols` columns to each side of `c0` may hold the main lobe
/// of the fundamental: no search reaches them.
fn thd(
    t: &Trace,
    c0: usize,
    f0: u64,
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
        // the search range ch - 1..=ch + 1 clear of the lobe columns c0 -+ lobe_cols
        if ch.abs_diff(c0) < lobe_cols + 2 {
            return None;
        }
        seen = true;
        let lh = (ch.saturating_sub(1)..(ch + 2).min(COLUMNS)).map(|c| t.code(c)).max();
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
