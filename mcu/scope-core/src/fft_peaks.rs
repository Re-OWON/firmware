//! FFT peak table + THD: the top five peaks of the shown spectrum (frequency, dBFS) and the total
//! harmonic distortion of the strongest one, from the trace the view draws (`fft_view::Trace`: what is on the screen,
//! so Average / Max hold show their own table).
//!
//! Resolution: a peak is one of the 300 view columns (a column folds the strongest of its bins), so its frequency is
//! the column centre, span / 300 wide; the strongest peak takes the exact bin of the last run (`Trace::peak`) when
//! that bin lies in its column. A peak is a local maximum outside the DC lobe columns (`fft_mcu::dc_bins`), at least
//! MIN_SEP columns from a stronger one, within WINDOW_CODES (60 dB) of the strongest and at least NOISE_CODES (10 dB)
//! above the trace minimum. THD = sqrt(sum of the harmonic powers 2..=HARMONICS / fundamental power) (the amplitude ratio) of the
//! harmonics that lie inside the shown span and clear the same threshold (a harmonic in a neighbouring column of the
//! fundamental cannot be resolved: no THD). The harmonic's level is the strongest of its column and the two next to it.

use crate::fft::{self, Fft};
use crate::fft_mcu::{COLUMNS, dc_bins};
use crate::fft_view::Trace;

/// Rows of the table.
pub const ROWS: usize = 5;
/// Fewest columns between two table peaks (a Hann main lobe is four bins wide; a column holds at least one bin).
pub const MIN_SEP: usize = 4;
/// Peaks must be within this many codes of the strongest (60 dB; 1 code = 3.0103 / 64 dB).
const WINDOW_CODES: i32 = 1276;
/// ... and at least this many codes above the trace minimum (10 dB).
const NOISE_CODES: i32 = 213;
/// Highest harmonic of the THD.
pub const HARMONICS: u64 = 6;

/// The peaks, strongest first: screen column and level of each, THD. Packed (the table is copied into the screen view and
/// the label: columns instead of 64-bit frequencies keep it at 32 bytes, fw stack frames); the frequency of a row is the
/// centre of its column in the shown span (`row`), the strongest peak's own bin when it lies in its column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PeakTable {
    col: [u16; ROWS],
    tenth_db: [i16; ROWS],
    /// Row 0's exact bin frequency minus its column centre (mHz); 0 = the column centre.
    exact0: i32,
    /// THD in 0.01 % plus one; 0 = no strongest peak, no resolvable harmonic inside the span or none above the threshold.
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

    /// Row `n` in the shown span `start_milli_hz..stop_milli_hz`: (frequency in millihertz, level tenths of a dBFS); None = no such peak.
    pub fn row(&self, n: usize, start_milli_hz: u64, stop_milli_hz: u64) -> Option<(u64, i32)> {
        if n >= self.n as usize {
            return None;
        }
        let c = centre(self.col[n], start_milli_hz, stop_milli_hz);
        let milli_hz = if n == 0 { c.saturating_add_signed(i64::from(self.exact0)) } else { c };
        Some((milli_hz, i32::from(self.tenth_db[n])))
    }

    /// Rows in use.
    #[expect(
        clippy::len_without_is_empty,
        reason = "len is the number of rows in use of the fixed peak table; the table is never asked for emptiness, so an is_empty would be dead code in the image"
    )]
    pub const fn len(&self) -> u8 {
        self.n
    }

    /// THD in 0.01 %; None = no strongest peak, no resolvable harmonic inside the span or none above the threshold.
    pub fn thd_centi(&self) -> Option<u32> {
        self.thd1.checked_sub(1)
    }

    /// Words of `words`.
    pub const WORDS: usize = ROWS + 3;

    /// The whole table as plain words, every field in full width (equal words = equal tables, exact as `PartialEq`): the ui's
    /// FFT label memo compares and keeps it within one integer array (ui screen::FftMemo).
    pub fn words(&self) -> [u32; PeakTable::WORDS] {
        let mut w = [0; PeakTable::WORDS];
        for i in 0..ROWS {
            w[i] = u32::from(self.col[i]) | u32::from(self.tenth_db[i] as u16) << 16;
        }
        w[ROWS] = self.exact0 as u32;
        w[ROWS + 1] = self.thd1;
        w[ROWS + 2] = u32::from(self.n);
        w
    }

    /// A change key of the table (the screen's `Drawn` keeps this instead of the 32 B table): equal tables give equal keys,
    /// different ones differ except for a 2^-64 hash collision.
    pub fn key(&self) -> u64 {
        let mut h = 0x243F_6A88_85A3_08D3 ^ u64::from(self.n);
        let mut mix = |x: u64| h = (h ^ x).wrapping_mul(0x9E37_79B1).rotate_left(32); // 64x32 multiply, the rotate is a register swap
        for i in 0..ROWS {
            mix(u64::from(self.col[i]) << 16 | u64::from(self.tenth_db[i] as u16));
        }
        mix(u64::from(self.exact0 as u32) << 32 | u64::from(self.thd1));
        h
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

/// Integer square root.
fn isqrt(n: u64) -> u64 {
    let (mut x, mut b) = (0u64, 1u64 << 62);
    let mut n = n;
    while b > n {
        b >>= 2;
    }
    while b != 0 {
        if n >= x + b {
            n -= x + b;
            x = (x >> 1) + b;
        } else {
            x >>= 1;
        }
        b >>= 2;
    }
    x
}

/// The table of trace `t` at view `f` and sample rate `rate_milli_sps`; every row None for a trace without a run.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn build(t: &Trace, f: &Fft, rate_milli_sps: u64) -> PeakTable {
    let mut out = PeakTable::default();
    if !t.is_valid() {
        return out;
    }
    let (start_milli_hz, stop_milli_hz) = fft::range_milli_hz(f, rate_milli_sps);
    let (start, span) = (u64::from(fft::shown_start_bin(f)), u64::from(fft::span_bins(f)));
    let dc = dc_bins(f.window) as u64;
    // first bin of column c (fft_mcu::fold_bins first_bin): columns holding a bin of the DC lobe are no peaks
    let first_bin = |c: usize| start + (c as u64 * span).div_ceil(COLUMNS as u64);
    let lvl = |c: usize| t.dbfs_code(c);
    let min_code = (0..COLUMNS).map(|c| t.code(c)).min().unwrap_or(0);
    let top = (0..COLUMNS).filter(|&c| first_bin(c) >= dc).filter_map(lvl).max();
    let Some(top) = top else { return out };
    // the threshold in dBFS codes
    let floor = (top - WINDOW_CODES).max(min_code - i32::from(fft::ZERO_DBFS_CODE) + NOISE_CODES);
    let is_max = |c: usize| {
        let Some(v) = lvl(c) else { return false };
        first_bin(c) >= dc
            && v >= floor
            && (c == 0 || lvl(c - 1).is_none_or(|l| v > l))
            && (c + 1 == COLUMNS || lvl(c + 1).is_none_or(|l| v >= l))
    };
    let mut cols = [usize::MAX; ROWS];
    for n in 0..ROWS {
        let best = (0..COLUMNS)
            .filter(|&c| is_max(c) && cols[..n].iter().all(|&p| p.abs_diff(c) >= MIN_SEP))
            .max_by_key(|&c| (lvl(c), core::cmp::Reverse(c)));
        let Some(c) = best else { break };
        cols[n] = c;
        let mid = centre(c as u16, start_milli_hz, stop_milli_hz);
        // the exact bin of the run's peak when it lies in the strongest peak's column
        let milli_hz = match t.peak() {
            Some((bin, _))
                if n == 0
                    && u64::from(bin) >= start
                    && (u64::from(bin) - start) * COLUMNS as u64 / span == c as u64 =>
            {
                fft::bin_milli_hz(bin, rate_milli_sps, f.points())
            }
            _ => mid,
        };
        out.push(
            c,
            (milli_hz as i64 - mid as i64) as i32,
            fft::code_db_tenths(lvl(c).unwrap_or(0) as i16),
        );
    }
    if let (Some((f0, _)), c0) = (out.row(0, start_milli_hz, stop_milli_hz), cols[0]) {
        out.thd1 =
            thd(t, c0, f0, start_milli_hz, stop_milli_hz, floor).map_or(0, |v| v.saturating_add(1));
    }
    out
}

/// THD (0.01 %) of the fundamental in column `c0` at `f0` mHz: harmonics 2..=HARMONICS inside the span.
fn thd(
    t: &Trace,
    c0: usize,
    f0: u64,
    start_milli_hz: u64,
    stop_milli_hz: u64,
    floor: i32,
) -> Option<u32> {
    let l1 = t.dbfs_code(c0)?;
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
        if ch.abs_diff(c0) <= 1 {
            return None;
        }
        seen = true;
        let lh = (ch.saturating_sub(1)..(ch + 2).min(COLUMNS)).filter_map(|c| t.dbfs_code(c)).max();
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
