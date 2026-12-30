//! FFT peak table + THD: the top five peaks of the shown spectrum (frequency, dBFS) and the total
//! harmonic distortion of the strongest one, from the trace the view draws (`fft_view::Trace`:
//! what is on the screen, so Average / Max hold show their own table). A peak is the strongest
//! line of a view column with a bin: a local maximum of the columns outside the DC lobe, however
//! near to a stronger one; WINDOW_CODES and NOISE_CODES bound its level. THD = sqrt(sum of the
//! harmonic powers 2..=HARMONICS / fundamental power). Rules: `mcu/scope-core/README.md`, section
//! "fft_peaks".

use crate::fft::{self, Fft, Mode, PeakLevel, Window};
use crate::fft_mcu::{BESIDE_DC, COLUMNS, Columns, log2_q16};
use crate::fft_view::Trace;

mod cold;

pub use cold::build;

/// Rows of the table.
pub const ROWS: usize = 5;
/// Rows of each spectrum in the table of two (`PeakTable::join`).
pub const ROWS_OF_TWO: usize = 3;
pub const MAX_ROWS: usize = 2 * ROWS_OF_TWO;
/// Peaks must be within this many codes of the strongest (60 dB; 1 code = 3.0103 / 64 dB).
const WINDOW_CODES: i32 = 1276;
/// ... and at least this many codes above the noise of the whole record, whatever part of it is
/// shown (`Trace::noise_code`; 18.3 dB, 12.9 dB above the mean power of white noise): the strongest
/// of 8192 lines of noise passes it in at most one record of two hundred (Hann, Flat top).
pub(crate) const NOISE_CODES: i32 = 390;
/// ... and with max hold at least this many codes (10 dB) above the lowest shown level: the held
/// noise of many runs stands above that of one.
const HELD_CODES: i32 = 213;
/// A tone half way between two lines may have them in two columns of about one level: within this
/// many codes (0.5 dB; an average wavers) the one with the line of the run's peak is the peak.
const TWIN_CODES: i32 = 11;
/// A Flat top tone at the edge of two columns fills both: a line beside it reads at most this many
/// codes (0.3 dB) less. With a stronger tone two columns away no column between them is lower ...
const BESIDE_CODES: i32 = 6;
/// ... and the lower one of the two is a peak if the levels fall by at least this many codes (4 dB)
/// from the stronger tone to them and after them: the slope of a lone tone has no such step.
const STEP_CODES: i32 = 85;
/// The skirt of a tone in the rectangular window falls by 6 dB per doubling of the distance and
/// carries the noise above `NOISE_CODES`: a top more than this many codes (30 dB) under the
/// strongest one is a peak only ...
const SKIRT_BELOW: i32 = 638;
/// ... at least this many codes (9 dB) above the lower one of the columns two to its left and two
/// to its right (the next one may hold the tone as well).
const SKIRT_CODES: i32 = 191;
/// Zeros after a short record part the zeros of a tone's skirt from the lines: the skirt has
/// bumps as high as 1 / (pi d) of the tone with the rectangular window, d = the distance in lines
/// of the record alone, and 1 / (pi d^3) with the others. A top is a peak there only if it is above
/// this skirt of every stronger one, at d = 1 this many codes (3.3 dB) below that one: 6.6 dB over
/// 1 / pi, for a tone between two lines (3.9 dB), the width of a column and noise ...
const PADDED_BELOW: i32 = 71;
/// ... which counts more, this many codes (3.8 dB), for a top `SKIRT_BELOW` under the strongest.
const PADDED_NOISE: i32 = 80;
/// Highest harmonic of the THD.
pub const HARMONICS: u64 = 6;

/// The peaks, strongest first: FFT line and level of each, THD. Packed (the table is copied into
/// the screen view and the label: lines instead of 64-bit frequencies keep it small, fw stack
/// frames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PeakTable {
    /// Strongest first; of two spectra those of the second from row `ROWS_OF_TWO` on.
    rows: [Option<Row>; MAX_ROWS],
    /// THD in 0.01 % plus one; 0 = no strongest peak, no resolvable harmonic inside the span or
    /// none above the threshold.
    thd1: u32,
    /// The columns of the view.
    view: Columns,
    rate_milli_sps: u64,
}

/// A peak of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Row {
    /// Bin number (`Trace::peak_line`).
    line: u16,
    tenth_db: i16,
    /// The view column of the line.
    column: u16,
    /// `Peak::fine`.
    fine: i8,
    /// The plot row of the peak's tip or of the marker on it, 0 = the top one; None = below the
    /// plot, or a table that is of no drawn spectrum.
    tip: Option<u8>,
}

impl PeakTable {
    /// No peak (= `Default`, usable in a const).
    pub const EMPTY: PeakTable =
        PeakTable { rows: [None; MAX_ROWS], thd1: 0, view: Columns::NONE, rate_milli_sps: 0 };

    /// Row `n`; None = no such peak.
    pub fn row(&self, n: usize) -> Option<PeakLevel> {
        let Row { line, tenth_db, fine, .. } = (*self.rows.get(n)?)?;
        let milli_hz = self.view.milli_hz(line, fine, self.rate_milli_sps);
        Some(PeakLevel { milli_hz, tenth_db: i32::from(tenth_db) })
    }

    /// The view column the line of row `n` lies in; None = no such peak.
    #[inline(always)] // into the caller's slow flash
    pub fn column(&self, n: usize) -> Option<usize> {
        Some(usize::from((*self.rows.get(n)?)?.column))
    }

    /// The tips of the peaks in the order of the table's lines: the view column and the plot row,
    /// 0 = the top one; None = below the plot.
    pub fn tips(&self) -> impl Iterator<Item = (usize, Option<u8>)> + '_ {
        self.rows.iter().flatten().map(|r| (usize::from(r.column), r.tip))
    }

    /// Rows in use.
    #[expect(
        clippy::len_without_is_empty,
        reason = "len is the number of rows in use of the fixed peak table; the table is never asked for emptiness, so an is_empty would be dead code in the image"
    )]
    pub fn len(&self) -> u8 {
        self.rows.iter().flatten().count() as u8
    }

    /// The row of the `i`-th peak: the rows of two spectra may have free ones between them.
    pub fn filled(&self, i: usize) -> Option<usize> {
        (0..MAX_ROWS).filter(|&n| self.rows[n].is_some()).nth(i)
    }

    /// The peaks of the first of two spectra: line `i` of the first and line `i` + this of the
    /// second have one number.
    pub fn first_len(&self) -> usize {
        self.rows[..ROWS_OF_TWO].iter().flatten().count()
    }

    /// Become the table of two spectra: the strongest `ROWS_OF_TWO` of this one, then those of
    /// `second` (of the same view) from row `ROWS_OF_TWO` on.
    pub fn join(&mut self, second: &PeakTable) {
        self.rows[ROWS_OF_TWO..].copy_from_slice(&second.rows[..ROWS_OF_TWO]);
    }

    /// The strongest `rows` rows alone.
    pub fn keep(&mut self, rows: usize) {
        self.rows.iter_mut().skip(rows).for_each(|row| *row = None);
    }

    /// THD in 0.01 %; None = no strongest peak, no resolvable harmonic inside the span or none
    /// above the threshold.
    pub fn thd_centi(&self) -> Option<u32> {
        self.thd1.checked_sub(1)
    }
}

/// The peaks of the spectrum on the screen, worked out when it is drawn (`ShownPeaks::of`), whether
/// the Peaks item is on or not.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ShownPeaks {
    /// The trace of the first rows (`fft_view::first_shown`).
    pub lane: usize,
    /// The table is of two spectra (`PeakTable::join`).
    pub both: bool,
    pub table: PeakTable,
}

impl ShownPeaks {
    pub const EMPTY: ShownPeaks = ShownPeaks { lane: 0, both: false, table: PeakTable::EMPTY };

    /// The trace of row `n`.
    pub fn lane_of(&self, n: usize) -> usize {
        if self.both { n / ROWS_OF_TWO } else { self.lane }
    }

    /// The peaks the keys walk the cursor line over: those of the first spectrum.
    #[inline] // into slow flash with the keys
    pub fn of_first(&self) -> PeakTable {
        let mut table = self.table;
        if self.both {
            table.keep(ROWS_OF_TWO);
        }
        table
    }
}

/// The peaks of a trace: their columns, strongest first, and the threshold.
pub(crate) struct Peaks {
    cols: [usize; ROWS],
    n: usize,
    /// The first column without a line of the DC lobe.
    first_clear: usize,
    /// Least code of a peak; above the code floor 0 (a column without a level).
    floor: i32,
}

impl Peaks {
    pub(crate) fn columns(&self) -> &[usize] {
        &self.cols[..self.n]
    }

    /// The code of column `c` of trace `t` without the DC lobe; `c` = one of `columns`.
    pub(crate) fn code(&self, t: &Trace, c: usize) -> i32 {
        t.code(if c < self.first_clear { BESIDE_DC } else { c })
    }

    /// Take column `p` as the next peak and off `tops` (column, level) itself, its twin and, in a
    /// record that zeros follow, each no higher than its skirt may be there (`PADDED_BELOW`, below
    /// the code `weak` with `PADDED_NOISE`).
    fn list(&mut self, p: usize, tops: &mut [(u16, i16)], weak: i32, t: &Trace, f: &Fft) {
        self.cols[self.n] = p;
        self.n += 1;
        // the lines of the record alone in a column, in 1 / 1024 line
        let lines = (u32::from(t.padded) << 10) / (50 * fft::columns(f).half_rate_div());
        let slope = if f.window == Window::Rect { 1 } else { 3 };
        let level = self.code(t, p) - PADDED_BELOW;
        let in_skirt = |columns: usize, v: i32| {
            // 128 codes = the 6 dB of twice the distance
            let far = (log2_q16(columns as u64 * u64::from(lines)) >> 9) - 1280;
            let noise = if v < weak { PADDED_NOISE } else { 0 };
            v <= level + noise - slope * far.max(0)
        };
        for (c, v) in tops {
            let columns = p.abs_diff(usize::from(*c));
            // tops never touch: only the peak and its twin are this near
            if columns <= 1 || t.padded != 0 && in_skirt(columns, i32::from(*v)) {
                *v = 0;
            }
        }
    }
}

/// The peaks of trace `t` at view `f`, chosen and ordered by the level of their tone: that of the
/// column and `rise` codes, for a column its line does not reach the tone by.
#[inline(never)] // one copy: the trace update and the table
pub(crate) fn find(t: &Trace, f: &Fft, rise: &dyn Fn(usize) -> i32) -> Peaks {
    let (view, dc) = (fft::columns(f), t.dc_bins(f));
    let shown = view.shown();
    let first_clear = (0..shown).find(|&c| view.first_bin(c) >= dc).unwrap_or(shown);
    // the DC lobe is no peak: the last column with a line of it counts with its other lines, the
    // columns before that one not at all
    let first_col = first_clear.saturating_sub(1);
    let mut out = Peaks { cols: [0; ROWS], n: 0, first_clear, floor: 0 };
    let (mut lowest, mut top) = (i32::MAX, 0);
    for c in 0..shown {
        lowest = lowest.min(t.code(c));
        if c >= first_col {
            top = top.max(out.code(t, c));
        }
    }
    let held = if f.mode == Mode::MaxHold { lowest + HELD_CODES } else { 1 };
    out.floor = (top - WINDOW_CODES).max(t.noise_code() + NOISE_CODES).max(held);
    let weak = top - SKIRT_BELOW;
    // from this level on the skirt of a tone is not asked for
    let clear = if f.window == Window::Rect { weak } else { 0 };
    // One walk from the right finds the tops (this runs in every pass): a column higher than its
    // left neighbour, and the first different level on its right is lower; or the lower one of a
    // step (STEP_CODES). Two tops never touch. Each is kept with the level of its tone.
    let mut tops = [(0u16, 0i16); COLUMNS / 2];
    let (mut n, mut right, mut falls) = (0, -1, false);
    for c in (first_col..shown).rev() {
        let v = out.code(t, c);
        if v != right {
            falls = v > right;
            right = v;
        }
        if v < out.floor {
            continue;
        }
        let [left2, left, right, right2] = [c.saturating_sub(2), c.saturating_sub(1), c + 1, c + 2]
            .map(|c| out.code(t, c.min(shown - 1)));
        let (low, twin, high) =
            if left < right { (left, right, right2) } else { (right, left, left2) };
        let step = f.window == Window::FlatTop
            && low + STEP_CODES <= v
            && (v..=v + BESIDE_CODES).contains(&twin)
            && twin + STEP_CODES <= high;
        if step || falls && (c == first_col || left < v) {
            let near = left2.min(right2);
            if v >= clear || v - near >= SKIRT_CODES {
                tops[n] = (c as u16, (v + rise(c)) as i16);
                n += 1;
            }
        }
    }
    let run_peak = t.peak().and_then(|p| view.column(p.bin)).filter(|&c| c >= first_col);
    while out.n < ROWS {
        // from the right: of equal levels the leftmost
        let Some(&(c, v)) = tops[..n].iter().max_by_key(|top| top.1) else { break };
        if i32::from(v) < out.floor {
            break;
        }
        let c = usize::from(c);
        let twin = |&p: &usize| p.abs_diff(c) == 1 && out.code(t, p) + TWIN_CODES >= out.code(t, c);
        out.list(run_peak.filter(twin).unwrap_or(c), &mut tops[..n], weak, t, f);
    }
    out
}

#[cfg(test)]
#[path = "fft_peaks_tests.rs"]
mod tests;
