//! What runs once per drawn spectrum, a key press or a message: the table and the THD.
use super::*;
use crate::fft_mcu::log2_q16;
use crate::fft_view::{BELOW, MARK_ROWS, PeakLine, first_shown, row, table_rows};
use crate::num::isqrt;
use crate::setup::Setup;

impl ShownPeaks {
    /// The peaks of `traces` as drawn with the view `f` over the record of `s`, trace i `lower[i]`
    /// codes lower (`fft_view::lanes_lower`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn of(traces: &[Trace; 2], f: &Fft, s: &Setup, lower: [u16; 2]) -> ShownPeaks {
        let ch_on = [s.ch[0].on, s.ch[1].on];
        let (lane, rate) = (first_shown(traces, f, ch_on), s.acq().derive().rate_milli_sps());
        let both = table_rows(traces, f, ch_on) == [ROWS_OF_TWO; 2];
        let mut table = build(&traces[lane], f, rate);
        if both {
            table.join(&build(&traces[1], f, rate));
        }
        let mut shown = ShownPeaks { lane, both, table };
        // the marker stands on the peak of the last run of the first trace
        // (`fft_view::view_spans_both`): with average and max hold it may be another row than row 1
        let marked = traces[lane].peak_column(f).filter(|_| f.marker).map(|(_, c)| c);
        for n in 0..MAX_ROWS {
            let of_first = shown.lane_of(n) == lane;
            let lane = shown.lane_of(n);
            let Some(peak) = &mut shown.table.rows[n] else { continue };
            let code = traces[lane].code(usize::from(peak.column)) - i32::from(lower[lane]);
            let on_marker = of_first && marked == Some(usize::from(peak.column));
            let mark = if on_marker { MARK_ROWS } else { 0 };
            let y = row(code, f);
            peak.tip = (y != BELOW).then(|| (99 - (i32::from(y) + mark).min(99)) as u8);
        }
        shown
    }
}

impl Peaks {
    /// Column `c` of level `v` is no higher than the skirt of a listed peak may be there, in a
    /// record that zeros follow (`PADDED_BELOW`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn in_skirt(&self, t: &Trace, f: &Fft, c: usize, v: i32) -> bool {
        let view = fft::columns(f);
        let slope = if f.window == Window::Rect { 1 } else { 3 };
        self.columns().iter().any(|&p| {
            let bins = view.first_bin(c).abs_diff(view.first_bin(p)).max(1);
            // 128 codes = the 6 dB of twice the distance
            let lines = (log2_q16(bins as u64 * u64::from(t.padded)) >> 9)
                - 128 * f.points().ilog2() as i32;
            let of_noise = v < self.code(t, self.cols[0]) - SKIRT_BELOW;
            let above = if of_noise { PADDED_NOISE } else { 0 } - PADDED_BELOW;
            v <= self.code(t, p) + above - slope * lines.max(0)
        })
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
pub(super) fn ratio_q32(e: i32) -> u64 {
    let e = e.max(0) as u32;
    (u64::from(POW64[(e % 64) as usize]) << 2).checked_shr(e / 64).unwrap_or(0)
}

/// The table of trace `t` at view `f` and sample rate `rate_milli_sps`; every row None for a trace
/// without a run.
#[cfg_attr(target_os = "none", optimize(size))]
pub fn build(t: &Trace, f: &Fft, rate_milli_sps: u64) -> PeakTable {
    if !t.is_valid() {
        return PeakTable::EMPTY;
    }
    let view = fft::columns(f);
    let peaks = find(t, f, &|c| i32::from(t.peak_line(c, view).rise));
    let mut out = PeakTable { view, rate_milli_sps, ..PeakTable::EMPTY };
    // the levels of the tones, not of their lines
    let mut levels = [0; ROWS];
    for ((row, level), &c) in out.rows.iter_mut().zip(&mut levels).zip(peaks.columns()) {
        let PeakLine { line, fine, rise } = t.peak_line(c, view);
        *level = peaks.code(t, c) + i32::from(rise);
        let tenth_db = fft::code_db_tenths((*level - i32::from(fft::ZERO_DBFS_CODE)) as i16) as i16;
        *row = Some(Row { line, tenth_db, column: c as u16, fine, tip: None });
    }
    if let Some(p) = out.row(0) {
        // a column holds at least `least_bins` bins: the main lobe (dc bins to each side of the
        // fundamental's peak bin) reaches at most this many columns to each side
        let lobe_cols = t.dc_bins(f).div_ceil(view.least_bins());
        let harmonic = |h| view.column_at(p.milli_hz * h, rate_milli_sps);
        out.thd1 = thd(t, &peaks, &levels, harmonic, lobe_cols).map_or(0, |v| v.saturating_add(1));
    }
    out
}

/// THD (0.01 %) of the fundamental, the first of `peaks` in column c0: the harmonics
/// 2..=HARMONICS whose column `harmonic` tells, those inside the view. The `lobe_cols` columns to
/// each side of c0 may hold the main lobe of the fundamental: no search reaches them. A harmonic
/// that is one of `peaks` has the level of its tone in `levels`, a weaker one that of its line.
fn thd(
    t: &Trace,
    peaks: &Peaks,
    levels: &[i32; ROWS],
    harmonic: impl Fn(u64) -> Option<usize>,
    lobe_cols: usize,
) -> Option<u32> {
    let c0 = peaks.cols[0];
    let l1 = levels[0];
    let (mut sum, mut seen) = (0u64, false);
    for ch in (2..=HARMONICS).filter_map(harmonic) {
        // the search range ch - 1..=ch + 1 clear of the lobe columns c0 -+ lobe_cols
        if ch.abs_diff(c0) < lobe_cols + 2 {
            return None;
        }
        seen = true;
        let lh = (ch.saturating_sub(1)..(ch + 2).min(COLUMNS)).map(|c| t.code(c)).max();
        if let Some(lh) = lh.filter(|&l| l >= peaks.floor) {
            let row = peaks.columns().iter().position(|c| c.abs_diff(ch) <= 1);
            sum += ratio_q32(l1 - row.map_or(lh, |n| levels[n]));
        }
    }
    // sqrt(sum / 2^32) x 100 % = sqrt(sum x 10^8 / 2^32) in 0.01 %
    (seen && sum > 0).then(|| isqrt((sum * 100_000_000) >> 32) as u32)
}
