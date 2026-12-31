//! Which bins of a spectrum the view columns show: zoom, left edge and the column of a bin.

use super::COLUMNS;

/// Levels of a run: one per view column, then that of the lines outside the DC lobe in the last
/// column that has a line of the lobe (`BESIDE_DC`).
pub(crate) const LEVELS: usize = COLUMNS + 1;
pub(crate) const BESIDE_DC: usize = COLUMNS;

/// Plot columns of one screen division.
const DIV_COLUMNS: usize = 25;
/// Divisions across the view.
pub const DIVS_ACROSS: u32 = (COLUMNS / DIV_COLUMNS) as u32;
/// The zoom factors, by `Fold::zoom`. One division is sample rate / (20 x factor), so the grid
/// lines stand on short, exact frequencies at every sample rate.
pub const ZOOMS: [u8; 4] = [1, 2, 5, 10];

/// The view asked for: the bin near its left edge and the index of its zoom factor (`ZOOMS`). What
/// it shows is `Fold::columns`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fold {
    pub start: u16,
    pub zoom: u8,
}

impl Fold {
    /// The columns of this view of a spectrum of 2^log2_b bins (log2_b >= 9): the zoom limited so
    /// that a column holds at least one bin, the left edge on the even division nearest to `start`,
    /// at most where half the sample rate reaches the right edge.
    pub fn columns(self, log2_b: u32) -> Columns {
        let zoom = self.zoom.min((log2_b - 9).clamp(1, 3) as u8);
        // half the sample rate is `ends` divisions from 0 Hz
        let ends = 10 * u32::from(ZOOMS[usize::from(zoom)]);
        let nearest = 2 * ((u32::from(self.start) * ends + (1 << log2_b)) >> (log2_b + 1));
        let first_div = nearest.min(ends.saturating_sub(DIVS_ACROSS)) as u8;
        Columns { first_div, zoom, log2_b: log2_b as u8 }
    }

    /// The first bin the view of an `n`-point FFT (n = 2^k >= 1024) shows.
    pub fn clamped_start(self, n: u32) -> u16 {
        self.columns_of(n).first_bin(0) as u16
    }

    /// `columns` of an `n`-point FFT.
    pub fn columns_of(self, n: u32) -> Columns {
        debug_assert!(n >= 1024 && n.is_power_of_two(), "no FFT size: {n}");
        self.columns(n.trailing_zeros() - 1)
    }
}

/// Which bins the view columns hold, the one owner of that rule: with B bins below half the sample
/// rate, zoom factor z and the left edge m divisions from 0 Hz, bin k is in column
/// ((k x 125 z) >> (log2 B - 1)) - 25 m. Half the sample rate is at column 250 z - 25 m.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Columns {
    first_div: u8,
    zoom: u8,
    log2_b: u8,
}

impl Columns {
    /// Of no spectrum.
    pub const NONE: Columns = Columns { first_div: 0, zoom: 0, log2_b: 0 };

    /// The frequency of bin `bin` with the offset `fine` (`Peak::fine`) in mHz.
    pub(crate) fn milli_hz(self, bin: u16, fine: i8, rate_milli_sps: u64) -> u64 {
        crate::fft::fine_milli_hz(bin, fine, rate_milli_sps, 2 << self.log2_b)
    }

    /// The number of columns with a bin: those below half the sample rate. The columns behind them
    /// show nothing.
    pub fn shown(self) -> usize {
        COLUMNS.min(DIV_COLUMNS * (self.half_rate_div() - self.first_div()) as usize)
    }

    /// Columns from 0 Hz to the sample rate.
    fn rate_columns(self) -> u64 {
        u64::from(self.half_rate_div()) * (2 * DIV_COLUMNS as u64)
    }

    /// The frequency in mHz of the middle of column `c`.
    #[inline(never)] // one copy: the cursor lines and the FFT.CSV columns (files::fft_csv)
    pub fn centre_milli_hz(self, c: usize, rate_milli_sps: u64) -> u64 {
        let half_columns = 2 * (DIV_COLUMNS * usize::from(self.first_div) + c) + 1;
        half_columns as u64 * rate_milli_sps / (2 * self.rate_columns())
    }

    /// The column of a frequency; None = not shown.
    pub(crate) fn column_at(self, milli_hz: u64, rate_milli_sps: u64) -> Option<usize> {
        let from_0_hz = (milli_hz * self.rate_columns() / rate_milli_sps) as usize;
        let c = from_0_hz.checked_sub(DIV_COLUMNS * usize::from(self.first_div))?;
        (c < self.shown()).then_some(c)
    }

    /// The zoom factor.
    fn factor(self) -> u32 {
        u32::from(ZOOMS[usize::from(self.zoom)])
    }

    /// Divisions from 0 Hz to the left edge: even.
    pub fn first_div(self) -> u32 {
        u32::from(self.first_div)
    }

    /// Divisions from 0 Hz to half the sample rate.
    #[inline(never)] // one copy
    pub fn half_rate_div(self) -> u32 {
        10 * self.factor()
    }

    /// The first bin of column `c`; of the column after the last one with a bin: B.
    #[inline(never)] // one copy
    pub(crate) fn first_bin(self, c: usize) -> usize {
        // 125 z = 1250 / the factor at the mirrored index: the divisor is a constant
        let narrow = usize::from(ZOOMS[usize::from(3 - self.zoom)]);
        let c = c + DIV_COLUMNS * usize::from(self.first_div);
        ((c * narrow) << (self.log2_b - 1)).div_ceil(1250)
    }

    /// The bins of column `c`; none beyond half the sample rate.
    pub fn bins(self, c: usize) -> core::ops::Range<usize> {
        let b = 1 << self.log2_b;
        self.first_bin(c).min(b)..self.first_bin(c + 1).min(b)
    }

    /// The column of bin `bin`; None = not shown.
    pub(crate) fn column(self, bin: u16) -> Option<usize> {
        let from_0_hz = (usize::from(bin) * 125 * self.factor() as usize) >> (self.log2_b - 1);
        let c = from_0_hz.checked_sub(DIV_COLUMNS * usize::from(self.first_div))?;
        (c < COLUMNS).then_some(c)
    }

    /// The start bin (`Fold::start`) of the view moved by `divs` divisions, inside 0 Hz to half the
    /// sample rate; None = the whole spectrum is shown.
    pub fn panned(self, divs: i32) -> Option<u16> {
        let last = self.half_rate_div().checked_sub(DIVS_ACROSS)? as i32;
        let first_div = (i32::from(self.first_div) + divs).clamp(0, last) as u8;
        Some(Columns { first_div, ..self }.first_bin(0) as u16)
    }

    /// The most bins a column is sure to hold.
    pub(crate) fn least_bins(self) -> usize {
        (1 << (self.log2_b - 1)) / (125 * self.factor() as usize)
    }
}
