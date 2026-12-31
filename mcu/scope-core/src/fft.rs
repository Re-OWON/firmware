//! FFT view settings: the MCU FFT (fft_mcu) and its view (fft_view) are the only FFT path (the FPGA
//! has no FFT block). The fields and their units (power codes, start bin, zoom, trace mode) are the
//! ones fft_view models; the view draws into the CH2 columns.

use crate::fft_mcu::{Columns, DIVS_ACROSS, Fold};

mod cold;
mod level;

pub use level::{dbv_top_tenths, level_offset_tenths};

/// The view's record size (size codes 0..=3 = 8192 >> code; code 4 = the 16K take, the only size
/// the menu uses).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    K8 = 0,
    K4 = 1,
    K2 = 2,
    K1 = 3,
    #[default]
    K16 = 4,
}

impl Size {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// The console / wire size code 0..=4 (`FFT 1 .. size ..`, SETUP2): codes 0..=3 keep their
    /// 8192 >> code meaning.
    pub const fn from_code(code: u8) -> Option<Size> {
        match code {
            0 => Some(Size::K8),
            1 => Some(Size::K4),
            2 => Some(Size::K2),
            3 => Some(Size::K1),
            4 => Some(Size::K16),
            _ => None,
        }
    }

    /// N: 16384 for K16, else 8192 >> code.
    pub const fn points(self) -> u32 {
        match self {
            Size::K16 => 16384,
            _ => 8192 >> self as u32,
        }
    }

    /// The 8K take's view shift (`fft_mcu::Run::view_shifted`): 0..=3 for K8..K1, 0 for K16.
    pub const fn shift(self) -> u8 {
        match self {
            Size::K16 => 0,
            _ => self as u8,
        }
    }
}

/// The peak of a spectrum, its strongest tone: the bin and the power code in dBFS (0 = 0 dBFS); no
/// bin above the floor = bin 0 at `fft_mcu::FLOOR_CODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peak {
    pub bin: u16,
    pub code: i16,
    /// The tone's offset from the line `bin` in 1/`FINE_PER_LINE` line; 0 = on it or not known.
    pub fine: i8,
}

/// Steps of `Peak::fine` in one line.
pub const FINE_PER_LINE: u32 = 128;

impl Peak {
    /// No bin above the floor.
    pub const NONE: Peak = Peak { bin: 0, code: crate::fft_mcu::FLOOR_CODE, fine: 0 };

    /// The frequency in mHz of the tone at `rate_milli_sps` in an N = `points` view, rounded.
    pub fn milli_hz(&self, rate_milli_sps: u64, points: u32) -> u64 {
        fine_milli_hz(self.bin, self.fine, rate_milli_sps, points)
    }
}

/// `fine` 1/`FINE_PER_LINE` lines from line `line` where `lines` lines take `milli_hz`, rounded.
pub(crate) fn fine_milli_hz(line: u16, fine: i8, milli_hz: u64, lines: u32) -> u64 {
    // not below 0: only a line from 1 on has an offset, of at most one line
    let at = (u32::from(line) * FINE_PER_LINE).saturating_add_signed(i32::from(fine));
    let whole = u64::from(lines * FINE_PER_LINE);
    (u64::from(at) * milli_hz + whole / 2) / whole
}

/// The peak of the spectrum on the screen, as the label and `SETUP2?` have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunPeak {
    pub peak: Peak,
    /// The run is one of the shown FFT view (its bins count in the view's N).
    pub of_view: bool,
}

/// A spectrum peak as the label, the peak table and the CSV show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PeakLevel {
    pub milli_hz: u64,
    /// Tenths of a dBFS.
    pub tenth_db: i32,
}

/// Row gain for 10 dB/div at 25 rows/div (1 power code = 1/64 octave = 0.047 dB).
pub const GAIN_10DB_DIV: u32 = 7706;
/// Linear unit: gain for the full screen (199 rows x 16 = 3184).
const GAIN_LINEAR_FULL: u32 = 199 * 16;

/// The column code of 0 dBFS, the same for every window: column code = dBFS code + this, so a tone
/// of one level draws at one row in Rect, Hann and flat-top (the run removes the window's coherent
/// gain). Column code 0 = 84.3 dB below full scale. `fft_mcu::Run` adds it to every column and peak
/// code; `Run::peak_dbfs` and `fft_view::Trace::dbfs_code` remove it again.
pub const ZERO_DBFS_CODE: u16 = 1792;

/// The dBFS power code of column code 0, the least a trace column holds: a level there is this or
/// lower.
pub const TRACE_FLOOR_CODE: i16 = -(ZERO_DBFS_CODE as i16);

/// The default dB reference (the code at row 0) at `GAIN_10DB_DIV`: 0 dBFS (`ZERO_DBFS_CODE`)
/// stands on the top grid line, row 100, one above the last drawn one. `fft_view::row` rounds
/// down: half a row more makes that to the nearest row, and a quarter shares out what the whole
/// number of the label hides in dBV (the full-scale level of every V/div is 0.16 to 0.20 dB, up
/// to half a row, above it). So a level is drawn within a row of its place on the grid in both
/// units.
const DB_REF: u16 = ZERO_DBFS_CODE - ((100u32 << 16) + (3 << 14)).div_ceil(GAIN_10DB_DIV) as u16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    Rect = 0,
    Hann = 1,
    FlatTop = 2,
}

impl Window {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }
}

/// The Window menu's options in menu order (the enum's discriminants follow the take, not the
/// menu).
pub const WINDOW_MENU: [Window; 3] = [Window::Hann, Window::Rect, Window::FlatTop];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal = 0,
    Average = 1,
    MaxHold = 2,
}

impl Mode {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }
}

/// The level unit of a view, in menu order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    /// dB, read in dBFS.
    #[default]
    Db = 0,
    /// Linear magnitude.
    Linear = 1,
    /// Drawn as `Db`, read in dBV: dBFS + the full-scale level of the channel's V/div and probe
    /// (the FFT label and CSV).
    DbV = 2,
}

impl Unit {
    /// The columns draw as a linear magnitude, else as dB.
    pub const fn is_linear(self) -> bool {
        matches!(self, Unit::Linear)
    }
}

/// The input of an FFT view (menu Source item, options in menu order CH1, CH2, Math, CH1+CH2): one
/// value instead of three flags, so Math and CH1+CH2 cannot both be set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Ch1,
    Ch2,
    /// The Math stream (both channels); it carries no channel.
    Math,
    /// "CH1+CH2": the FFT runs of both channels alternate (one take each, lane 0 = CH1 spectrum,
    /// lane 1 = CH2 spectrum). `next_ch2` = the channel of the NEXT FFT take (the take-run flips it
    /// after each finished run: `Fft::next_turn`; it is no trace setting, `fft_view::restarts`).
    Both {
        next_ch2: bool,
    },
}

impl Source {
    /// The menu options, in menu order.
    pub const CH1_OPTION: u8 = 0;
    pub const CH2_OPTION: u8 = 1;
    pub const MATH_OPTION: u8 = 2;
    pub const BOTH_OPTION: u8 = 3;

    pub const fn is_math(self) -> bool {
        matches!(self, Source::Math)
    }

    pub const fn is_both(self) -> bool {
        matches!(self, Source::Both { .. })
    }

    /// The menu option index.
    pub const fn option(self) -> u8 {
        match self {
            Source::Ch1 => Source::CH1_OPTION,
            Source::Ch2 => Source::CH2_OPTION,
            Source::Math => Source::MATH_OPTION,
            Source::Both { .. } => Source::BOTH_OPTION,
        }
    }

    /// The source of menu option `o` (3 and above = CH1+CH2): CH1+CH2 from CH2 or from CH1+CH2
    /// keeps the channel bit as the first turn, from CH1 or Math it starts at CH1.
    pub const fn with_option(self, o: u8) -> Source {
        match o {
            Source::CH1_OPTION => Source::Ch1,
            Source::CH2_OPTION => Source::Ch2,
            Source::MATH_OPTION => Source::Math,
            _ => match self {
                Source::Ch2 => Source::Both { next_ch2: true },
                Source::Both { next_ch2 } => Source::Both { next_ch2 },
                Source::Ch1 | Source::Math => Source::Both { next_ch2: false },
            },
        }
    }

    /// The trace setting (`fft_view::restarts`): the source without the CH1+CH2 turn.
    pub const fn setting(self) -> Source {
        match self {
            Source::Both { .. } => Source::Both { next_ch2: false },
            s => s,
        }
    }

    /// The take this view source draws a finished run of: CH1+CH2 either channel take, Math the
    /// Math take, CH1 / CH2 that channel's take (fpgamap::take_run: the run's view).
    pub const fn draws(self, take: crate::take::FftSource) -> bool {
        use crate::take::FftSource as T;
        matches!(
            (self, take),
            (Source::Both { .. }, T::Ch1 | T::Ch2)
                | (Source::Math, T::Math)
                | (Source::Ch1, T::Ch1)
                | (Source::Ch2, T::Ch2)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fft {
    pub on: bool,
    pub window: Window,
    /// The menu Source option (CH1, CH2, Math, CH1+CH2) (CH1+CH2 with the turn of its next take).
    pub source: Source,
    /// N = `Size::points` (K16 default; K8..K1 console only).
    pub size: Size,
    /// Index of the zoom factor (`fft_mcu::ZOOMS`), 0..=3.
    pub zoom: u8,
    pub marker: bool,
    pub mode: Mode,
    /// Average weight k: alpha = 2^-k (0 = 1); the trace clamps it to 0..=`fft_view::FRAC_BITS`.
    pub avg_k: u8,
    /// A change between dB and dBV is no trace restart.
    pub unit: Unit,
    /// The bin near the left edge (13 bit, below N / 2); shown is the even division nearest to it
    /// (`fft_mcu::Fold::columns`).
    pub start_bin: u16,
    /// Reference power code (12 bit): dB = the code at row 0 (mid-plot), linear = the code at the
    /// top row (fft_view::row).
    pub ref_code: u16,
    /// Row gain, 17 bit unsigned.
    pub gain: u32,
    /// The label shows the peak table (top 5 peaks + THD, `fft_peaks`) instead of the single peak
    /// line; a display choice of the menu (Peaks), no trace restart.
    pub peaks: bool,
}

impl Fft {
    /// Power-up view: off, CH1, Hann, N = 16384 (the 8K take stays a
    /// console-only size), zoom x1, dB, Normal.
    pub const DEFAULT: Fft = Fft {
        on: false,
        window: Window::Hann,
        source: Source::Ch1,
        size: Size::K16,
        zoom: 0,
        marker: false,
        mode: Mode::Normal,
        avg_k: 0,
        unit: Unit::Db,
        start_bin: 0,
        ref_code: DB_REF,
        gain: GAIN_10DB_DIV,
        peaks: false,
    };
}

impl Default for Fft {
    fn default() -> Self {
        Fft::DEFAULT
    }
}

/// The seven view fields the Measure > FFT menu shows: the keypad writes the same `Fft` fields the
/// console `FFT` command writes (one config path, no take command: `view_take` follows the view).
/// Option order = the menu's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// Off, On.
    OnOff,
    /// CH1, CH2, Math, CH1+CH2.
    Source,
    /// Hann, Rect, Flat top.
    Window,
    /// Normal, Average, Max hold.
    Mode,
    /// x1, x2, x5, x10 (zoom 0..=3).
    Zoom,
    /// dB (dBFS), Linear, dBV.
    Unit,
    /// Off, On: the peak table (top 5 peaks + THD) in the label.
    Peaks,
}

/// What the menu keeps of a view: the option index of each `MenuItem`, packed 1 / 2 / 2 / 2 / 2 / 2
/// / 1 bits (12 bits, `MenuItem::shift`). The menu is small (the fw main loop holds it on its
/// stack: a bigger one shifts the stack layout and grows the hot main loop code); every other field
/// (size, start, reference, gain) stays the view's own.
pub type MenuOptions = u16;

impl MenuItem {
    pub const ALL: [MenuItem; 7] = [
        MenuItem::OnOff,
        MenuItem::Source,
        MenuItem::Window,
        MenuItem::Mode,
        MenuItem::Zoom,
        MenuItem::Unit,
        MenuItem::Peaks,
    ];

    const fn shift(self) -> u32 {
        match self {
            MenuItem::OnOff => 0,
            MenuItem::Source => 1,
            MenuItem::Window => 3,
            MenuItem::Mode => 5,
            MenuItem::Zoom => 7,
            MenuItem::Unit => 9,
            MenuItem::Peaks => 11,
        }
    }

    const fn mask(self) -> u16 {
        match self {
            MenuItem::OnOff | MenuItem::Peaks => 1,
            _ => 3,
        }
    }

    /// Option index of this item in packed `o`.
    pub const fn get(self, o: MenuOptions) -> u8 {
        ((o >> self.shift()) & self.mask()) as u8
    }

    /// `o` with this item's option set to `v` (clamped to the item's last option).
    pub const fn put(self, o: MenuOptions, v: u8) -> MenuOptions {
        let v = if v < self.options() { v } else { self.options() - 1 };
        (o & !(self.mask() << self.shift())) | ((v as u16) << self.shift())
    }

    /// The option a press moves this item to from `current`: the next one; the Source skips Math
    /// while the Math item is off (the FFT of the Math stream needs the Math trace, so Math is only
    /// a Source choice while it is on).
    pub const fn next_option(self, current: u8, math_on: bool) -> u8 {
        let next = (current + 1) % self.options();
        if self.is_hidden(next, math_on) { next + 1 } else { next }
    }

    /// The option an Up step of the peek list moves this item to from `current`: the previous one,
    /// with the same Math skip as `next_option` (from CH1+CH2 the Source lands on CH2 while the
    /// Math item is off).
    pub const fn prev_option(self, current: u8, math_on: bool) -> u8 {
        let n = self.options();
        let prev = (current + n - 1) % n;
        if self.is_hidden(prev, math_on) { prev - 1 } else { prev }
    }

    /// `option` is no choice now: the Source Math while the Math item is off.
    const fn is_hidden(self, option: u8, math_on: bool) -> bool {
        matches!(self, MenuItem::Source) && !math_on && option == Source::MATH_OPTION
    }

    /// Number of options of the item.
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    pub const fn options(self) -> u8 {
        match self {
            MenuItem::OnOff | MenuItem::Peaks => 2,
            MenuItem::Unit => 3,
            MenuItem::Source => 4,
            MenuItem::Window | MenuItem::Mode => 3,
            MenuItem::Zoom => 4,
        }
    }

    /// The option index (menu order) the view's field holds.
    // Use: menu key / draw.
    #[inline(never)]
    pub const fn option_of(self, f: &Fft) -> u8 {
        match self {
            MenuItem::OnOff => f.on as u8,
            MenuItem::Source => f.source.option(),
            MenuItem::Window => {
                let mut k = 0;
                while WINDOW_MENU[k] as u8 != f.window as u8 {
                    k += 1;
                }
                k as u8
            }
            // the discriminants are the menu order (test `mode_menu_is_discriminant_order`)
            MenuItem::Mode => f.mode as u8,
            MenuItem::Zoom => f.zoom,
            MenuItem::Unit => f.unit as u8, // as `Mode`
            MenuItem::Peaks => f.peaks as u8,
        }
    }
}

impl Fft {
    /// The menu options of the view.
    pub fn menu_options(&self) -> MenuOptions {
        MenuItem::ALL.iter().fold(0, |o, i| i.put(o, i.option_of(self)))
    }

    /// `self` with the Source Math moved to CH1 while the Math item is off (the owner of the
    /// take-run view config).
    pub const fn guard_math(self, math_on: bool) -> Fft {
        if !math_on && self.source.is_math() {
            MenuItem::Source.with_option(self, Source::CH1_OPTION)
        } else {
            self
        }
    }

    /// `self` at size `size` with the start bin rescaled (x N' / N) so the shown start frequency
    /// stays (within one bin).
    pub const fn with_points(mut self, size: Size) -> Fft {
        let (from, to) = (self.size.points(), size.points());
        let (start, last) = (self.start_bin as u32 * to / from, to / 2 - 1);
        self.start_bin = if start > last { last as u16 } else { start as u16 };
        self.size = size;
        self
    }

    /// The default reference level of this view's unit (power-up, Unit change, Up+Down chord): dB =
    /// `DB_REF` (0 dBFS on the top grid line); linear = `ZERO_DBFS_CODE`, so a tone of X dBFS
    /// (`Run::peak_dbfs`, the FFT label) draws at 199 x 10^(X / 20) rows above the bottom in every
    /// window (test fft_mcu::tests::linear_row_is_the_dbfs_amplitude).
    pub const fn default_ref(&self) -> u16 {
        if !self.unit.is_linear() {
            return Fft::DEFAULT.ref_code;
        }
        ZERO_DBFS_CODE
    }

    /// `self` switched to `unit` with that unit's default reference (`default_ref`) and gain: the
    /// dB reference is near the code floor, so a linear view keeping it clips the whole trace to
    /// the top row.
    pub const fn with_unit(mut self, unit: Unit) -> Fft {
        self.unit = unit;
        self.ref_code = self.default_ref();
        self.gain = if unit.is_linear() { GAIN_LINEAR_FULL } else { Fft::DEFAULT.gain };
        self
    }

    /// `self` with window `win`; the reference stays (the 0 dBFS column code is the same in every
    /// window).
    pub const fn with_window(mut self, win: Window) -> Fft {
        self.window = win;
        self
    }

    /// `self` after a finished FFT run: with CH1+CH2 the next take is the other channel's, else
    /// unchanged.
    pub const fn next_turn(mut self) -> Fft {
        if let Source::Both { next_ch2 } = self.source {
            self.source = Source::Both { next_ch2: !next_ch2 };
        }
        self
    }

    pub fn points(&self) -> u32 {
        self.size.points()
    }
}

/// Frequency of `bin` in mHz at `rate_milli_sps` (acq::AcqDerived::rate_milli_sps) for an N =
/// `points` view: bin x fs / N, rounded.
pub fn bin_milli_hz(bin: u16, rate_milli_sps: u64, points: u32) -> u64 {
    fine_milli_hz(bin, 0, rate_milli_sps, points)
}

/// The columns of the view `f` (fft_mcu::Fold).
#[inline(never)] // one copy
pub fn columns(f: &Fft) -> Columns {
    Fold { start: f.start_bin, zoom: f.zoom }.columns_of(f.points())
}

/// Frequency per screen division in uHz: sample rate / (20 x zoom factor), exact at every rate of
/// whole mSa/s.
pub fn micro_hz_per_div(f: &Fft, rate_milli_sps: u64) -> u64 {
    500 * rate_milli_sps / u64::from(columns(f).half_rate_div())
}

/// (start, stop) frequency of the shown spectrum in mHz: of the plot's left and right edge, the
/// stop at most half the sample rate. Both stand on an even division: whole mHz at every rate of
/// `acq::RATE_DIV` above 1.25 Sa/s, at the slower ones rounded down.
pub fn range_milli_hz(f: &Fft, rate_milli_sps: u64) -> (u64, u64) {
    let view = columns(f);
    let at = |div| u64::from(div) * rate_milli_sps / (2 * u64::from(view.half_rate_div()));
    (at(view.first_div()), at((view.first_div() + DIVS_ACROSS).min(view.half_rate_div())))
}

/// The FFT a take run is asked for (console `SHADOW FFT`, the FFT view: `view_take`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FftRequest {
    pub take: crate::take::FftTake,
    pub window: Window,
    /// No compute steps: the record's codes stay in the arena (`SHADOWR?`).
    pub raw: bool,
}

impl FftRequest {
    /// The computed FFT of `take`.
    pub const fn new(take: crate::take::FftTake, window: Window) -> FftRequest {
        FftRequest { take, window, raw: false }
    }
}

/// The take loop's FFT take of an FFT view: a view that is on gives the take of its N
/// (take::fft_take_size), its source and window; a view that is off, unset (None) or whose source
/// channel is off (`ch_on`: a take of an off channel fails every loop run,
/// take::Error::FftSourceOff) gives None. `record` = the samples per channel of the shown record
/// (None = no acquisition yet): one shorter than N gets the 8K take (`take::fft_take_of`). The loop
/// uses it when its mode carries no explicit take (console `SHADOW LOOP FFT ..` wins, and a record
/// too short for its take is refused).
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
#[inline(never)] // one copy for the loop's take and the label's reason (`view_lacks_fft`)
pub fn view_take(view: Option<Fft>, ch_on: [bool; 2], record: Option<u32>) -> Option<FftRequest> {
    let v = view.filter(|v| v.on)?;
    // CH1+CH2 takes the channel whose turn it is (`Source::Both::next_ch2`) when both are on, else
    // the one channel that is on; both off = no take. Math needs both channels.
    use crate::take::FftSource as T;
    let source = match (v.source, ch_on) {
        (Source::Both { next_ch2 }, [true, true]) => T::channel(next_ch2),
        (Source::Both { .. }, [true, false]) => T::Ch1,
        (Source::Both { .. }, [false, true]) => T::Ch2,
        (Source::Both { .. }, _) => return None,
        (Source::Math, [true, true]) => T::Math,
        (Source::Math, _) => return None,
        (Source::Ch1, [false, _]) | (Source::Ch2, [_, false]) => return None,
        (Source::Ch1, _) => T::Ch1,
        (Source::Ch2, _) => T::Ch2,
    };
    let size = match record {
        Some(depth) => crate::take::fft_take_of(v.points(), depth)?,
        None => crate::take::fft_take_size(v.points()),
    };
    Some(FftRequest::new(crate::take::FftTake { size, source }, v.window))
}

/// The FFT view is on and its source channel is on, but the shown record has no FFT: a running roll
/// or a held PEAK record (`setup::fft_allowed`), or `short` of the take's N: a held record whose
/// written samples fell below what the take reads (take::Plan::fft_skipped_n). The FFT label then
/// says why no spectrum shows; a view still waiting for its first spectrum, or whose source is off,
/// is not this. Every `Depth` holds samples enough for a take (`take::fft_take_of`), so `view_take`
/// gives None only for the view or its source.
pub fn view_lacks_fft(
    view: Option<Fft>,
    setup: &crate::setup::Setup,
    rec: &crate::record_view::RecordView,
    short: impl FnOnce(u16) -> bool,
) -> bool {
    let ch_on = [setup.ch[0].on, setup.ch[1].on];
    view_take(view, ch_on, Some(setup.depth.samples()))
        .is_some_and(|r| !crate::setup::fft_allowed(setup, rec) || short(r.take.size.n()))
}

/// Power code (1/64 octave, 0 = 0 dBFS; fft_mcu::Spectrum::peak_code) in tenths of a dB: code x 10
/// x 3.0103 / 64.
pub fn code_db_tenths(code: i16) -> i32 {
    // |code x 30103| < 2^30: fits i32
    let v = i32::from(code) * 30_103;
    (v + if v < 0 { -32_000 } else { 32_000 }) / 64_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::AcqMode;
    use crate::timebase::Tb;

    /// The `Source` enum keeps the view at 20 bytes and the take at 3 (the take is the `latest` FFT
    /// state and the take-run config's take); a Math view takes the Math lane only with both
    /// channels on.
    #[test]
    fn source_enum_sizes_and_math_take() {
        use crate::take::{FftSource, FftTake, Lane};
        assert!(core::mem::size_of::<Fft>() <= 20, "{}", core::mem::size_of::<Fft>());
        assert!(core::mem::size_of::<FftTake>() <= 3, "{}", core::mem::size_of::<FftTake>());
        let math = Fft { on: true, source: Source::Math, ..Fft::DEFAULT };
        let take = view_take(Some(math), [true, true], None).unwrap().take;
        assert!(take.source == FftSource::Math && take.lane() == Lane::Math);
        assert!(
            view_take(Some(math), [true, false], None).is_none()
                && view_take(Some(math), [false, true], None).is_none()
        );
        assert!(
            Source::Both { next_ch2: true }.setting() == Source::Both { next_ch2: false }
                && Source::Math.setting() == Source::Math
        );
        for (src, t, want) in [
            (Source::Both { next_ch2: false }, FftSource::Ch2, true),
            (Source::Both { next_ch2: true }, FftSource::Math, false),
            (Source::Math, FftSource::Math, true),
            (Source::Ch1, FftSource::Ch2, false),
            (Source::Ch2, FftSource::Ch2, true),
        ] {
            assert_eq!(src.draws(t), want, "{src:?} {t:?}");
        }
    }

    /// NB fft an on view gives its take (default = K8, CH1, Hann, not RAW; source and window follow
    /// the view), an off / unset view or an off source channel gives none. The CH1+CH2 option
    /// round-trips the menu; with both channels on the takes alternate over finished runs (4 runs:
    /// CH1 CH2 CH1 CH2, `next_turn`), one channel off = only that channel's take every run, both
    /// off = none.
    #[test]
    fn both_option_alternates_takes() {
        let v = MenuItem::Source.with_option(Fft { on: true, ..Fft::DEFAULT }, 3);
        assert!(
            v.source == Source::Both { next_ch2: false } && MenuItem::Source.option_of(&v) == 3
        );
        assert!(
            MenuItem::Source.options() == 4
                && MenuItem::Source.get(MenuItem::Source.put(0, 3)) == 3
        );
        let mut view = Some(v);
        let mut seq = vec![];
        for _ in 0..4 {
            seq.push(view_take(view, [true, true], None).unwrap().take.source.ch2());
            view = view.map(|v| v.next_turn());
        }
        assert_eq!(seq, [false, true, false, true]);
        for (ch_on, want) in [([true, false], false), ([false, true], true)] {
            for _ in 0..3 {
                assert_eq!(view_take(view, ch_on, None).unwrap().take.source.ch2(), want);
                view = view.map(|v| v.next_turn());
            }
        }
        assert!(view_take(view, [false, false], None).is_none());
        // leaving the option: CH1 (not CH1+CH2), the turn is not used
        let back = MenuItem::Source.with_option(v.next_turn(), 0);
        assert!(back.source == Source::Ch1 && back.next_turn() == back);
        assert!(MenuItem::Mode.with_option(Fft::DEFAULT, 1).avg_k == 3);
    }

    #[test]
    fn view_take_follows_the_view() {
        use crate::take::{FftSize, FftSource, FftTake};
        let on = Fft { on: true, size: Size::K8, ..Fft::default() };
        let both = [true, true];
        assert_eq!(
            view_take(Some(on), both, None),
            Some(FftRequest::new(
                FftTake { size: FftSize::K8, source: FftSource::Ch1 },
                Window::Hann
            ))
        );
        let ch2_flat = Fft { source: Source::Ch2, window: Window::FlatTop, ..on };
        assert_eq!(
            view_take(Some(ch2_flat), both, None),
            Some(FftRequest::new(
                FftTake { size: FftSize::K8, source: FftSource::Ch2 },
                Window::FlatTop
            ))
        );
        // the take size follows the view's N (take::fft_take_size; every view N <= 8192 is K8,
        // 16384 is K16)
        assert_eq!(
            view_take(Some(on), both, None).map(|t| t.take.size),
            Some(crate::take::fft_take_size(on.points()))
        );
        assert_eq!(view_take(Some(Fft { on: false, ..on }), both, None), None);
        assert_eq!(view_take(None, both, None), None);
        assert_eq!(view_take(Some(on), [false, true], None), None);
        assert_eq!(view_take(Some(ch2_flat), [true, false], None), None);
    }

    /// Every record length has a take: the view's own N from a record of N samples on, the 8K take
    /// for a shorter one (menu 4K / 8K are 4000 / 8000 samples, padded to 8192); no record yet =
    /// the view's N. Fewer than 4000 samples (no record depth) give none.
    #[test]
    fn view_take_of_a_short_record_is_the_8k_take() {
        use crate::acq::Depth;
        use crate::take::FftSize;
        let both = [true, true];
        for size in [Size::K1, Size::K2, Size::K4, Size::K8, Size::K16] {
            let v = Fft { on: true, size, ..Fft::default() };
            let take = |record| view_take(Some(v), both, record).map(|t| t.take.size);
            for record in Depth::ALL.map(Depth::samples) {
                let k16 = size == Size::K16 && record >= 16384;
                let want = if k16 { FftSize::K16 } else { FftSize::K8 };
                assert_eq!(take(Some(record)), Some(want), "{size:?} {record}");
            }
            assert_eq!(take(Some(3999)), None, "{size:?}: below the shortest depth");
            assert_eq!(take(None), Some(crate::take::fft_take_size(size.points())));
        }
    }

    /// The label's reason: a running roll, a held roll record that fell below N; not a complete
    /// record of any depth (a 4000 / 8000 sample one shows its padded spectrum), a view that waits
    /// for its spectrum, an off source or an off view.
    #[test]
    fn view_lacks_fft_names_the_empty_records() {
        use crate::acq::Depth;
        use crate::record_view::RecordView;
        use crate::setup::Setup;
        let (run, held) = (RecordView::RUNNING, RecordView::STOPPED);
        let never = |_: u16| false;
        let setup = |depth, tb| {
            let mut s = Setup { depth, tb, ..Setup::default() };
            s.ch[0].on = true;
            s.ch[1].on = true;
            s
        };
        for size in [Size::K8, Size::K16] {
            let v = Some(Fft { on: true, size, ..Fft::default() });
            for depth in Depth::ALL {
                let s = setup(depth, Tb::Ms1);
                assert!(!view_lacks_fft(v, &s, &held, never), "{size:?} {depth:?}");
                assert!(!view_lacks_fft(v, &s, &run, never), "{size:?} {depth:?} running");
            }
        }
        let v = Some(Fft { on: true, size: Size::K8, ..Fft::default() });
        // a roll: the running record has none, the held one only when written samples fell short
        let roll = setup(Depth::S16K, crate::acq::ROLL_FROM_TB);
        assert!(roll.roll());
        assert!(view_lacks_fft(v, &roll, &run, never), "running roll");
        assert!(!view_lacks_fft(v, &roll, &held, never), "held roll, filled");
        assert!(view_lacks_fft(v, &roll, &held, |n| n == 8192), "held roll below N");
        // the closure sees the N of the take: a 16K view reads a roll of 8000 samples as 8K
        assert!(!view_lacks_fft(v, &roll, &held, |n| n != 8192));
        let k16 = Some(Fft { on: true, size: Size::K16, ..Fft::default() });
        assert!(view_lacks_fft(k16, &roll, &held, |n| n == 16384));
        let short_roll = setup(Depth::K8, crate::acq::ROLL_FROM_TB);
        assert!(view_lacks_fft(k16, &short_roll, &held, |n| n == 8192), "held roll of 8000");
        assert!(view_lacks_fft(k16, &short_roll, &run, never), "running roll of 8000");
        // the source off, the view off, no view yet: no reason (Pk -)
        let mut off = roll;
        off.ch[0].on = false;
        assert!(!view_lacks_fft(v, &off, &run, never));
        assert!(!view_lacks_fft(Some(Fft { on: false, ..Fft::default() }), &roll, &run, never));
        assert!(!view_lacks_fft(None, &roll, &run, never));
        let ch2 = Some(Fft { on: true, source: Source::Ch2, ..Fft::default() });
        assert!(view_lacks_fft(ch2, &off, &run, never), "CH2 view with CH1 off");
        let math = Some(Fft { on: true, source: Source::Math, ..Fft::default() });
        assert!(!view_lacks_fft(math, &off, &run, never), "Math needs both channels");
    }

    /// Every menu item writes exactly its own field and keeps the rest (the console `FFT` command
    /// writes the same fields).
    #[test]
    fn menu_items_write_their_field_only() {
        let base = Fft::DEFAULT;
        for item in MenuItem::ALL {
            for o in 0..item.options() {
                let f = item.with_option(base, o);
                assert_eq!(item.option_of(&f), o, "{item:?} {o}");
            }
        }
        // from a base with no field at its default, an item changes its own field only: the rest
        // reads back as it was (Mode writes the average weight with it: judged by its option)
        let odd = Fft {
            on: true,
            source: Source::Ch2,
            window: Window::FlatTop,
            mode: Mode::MaxHold,
            zoom: 2,
            unit: Unit::Linear,
            size: Size::K16,
            marker: true,
            peaks: true,
            avg_k: 3,
            start_bin: 77,
            ref_code: 1234,
            gain: 5555,
        };
        for item in MenuItem::ALL {
            for o in 0..item.options() {
                let f = item.with_option(odd, o);
                for other in MenuItem::ALL.into_iter().filter(|&i| i != item) {
                    assert_eq!(
                        other.option_of(&f),
                        other.option_of(&odd),
                        "{item:?} {o} {other:?}"
                    );
                }
                if item != MenuItem::Mode {
                    assert_eq!(item.with_option(f, item.option_of(&odd)), odd, "{item:?} {o}");
                }
            }
        }
        let f = MenuItem::Window.with_option(base, 2);
        assert_eq!((f.window, f.on, f.zoom, f.unit), (Window::FlatTop, false, 0, Unit::Db));
        assert_eq!(MenuItem::Zoom.with_option(base, 9).zoom, 3, "clamped to x10");
        assert_eq!(MenuItem::Mode.with_option(base, 2).mode, Mode::MaxHold);
        assert_eq!(MenuItem::OnOff.option_of(&base), 0, "default: Off, Hann");
        assert_eq!(MenuItem::Window.option_of(&base), 0);
        // packed options round-trip, every item in its own bits
        let all = Fft {
            on: true,
            source: Source::Ch2,
            window: Window::FlatTop,
            mode: Mode::MaxHold,
            zoom: 3,
            unit: Unit::Linear,
            size: Size::K16,
            ..base
        };
        let o = all.menu_options();
        assert_eq!(o, 0b1_11_10_10_01_1, "6 items in 10 bits");
        let apply = |f: Fft, o: MenuOptions| {
            MenuItem::ALL.iter().fold(f, |f, i| i.with_option(f, i.get(o)))
        };
        assert_eq!(apply(base, o), all);
        // Source Math (option 2) round-trips; it carries no channel, so CH1+CH2 chosen from Math
        // starts at CH1
        let math = MenuItem::Source.with_option(all, 2);
        assert!(math.source == Source::Math && MenuItem::Source.option_of(&math) == 2);
        assert!(apply(base, math.menu_options()).source.is_math());
        assert_eq!(MenuItem::Source.with_option(math, 0).source, Source::Ch1);
        assert_eq!(
            MenuItem::Source.with_option(math, 3).source,
            Source::Both { next_ch2: false },
            "first turn after Math = CH1"
        );
        assert_eq!(
            MenuItem::Source.with_option(all, 3).source,
            Source::Both { next_ch2: true },
            "CH2 -> CH1+CH2 keeps the CH2 turn"
        );
        assert_eq!(base.menu_options(), 0);
    }

    /// The size codes, the take size, the power-up 16K and the menu On press taking an 8K view to
    /// 16K.
    #[test]
    fn view_take_k16_and_points_press() {
        use crate::take::FftSize;
        let on = Fft { on: true, ..Fft::default() };
        let both = [true, true];
        for (code, take, n) in [
            (0u8, FftSize::K8, 8192u32),
            (1, FftSize::K8, 4096),
            (2, FftSize::K8, 2048),
            (3, FftSize::K8, 1024),
            (4, FftSize::K16, 16384),
        ] {
            let f = Fft { size: Size::from_code(code).unwrap(), ..on };
            assert_eq!(
                (f.points(), view_take(Some(f), both, None).map(|t| t.take.size)),
                (n, Some(take)),
                "code {code}"
            );
        }
        assert_eq!(Size::from_code(5), None);
        // The menu has no size item and the power-up view is the 16K take
        assert_eq!(Fft::DEFAULT.size, Size::K16);
        assert_eq!(Size::default(), Size::K16);
        // A view that holds a console-set 8K (or smaller) size and is switched On from the menu
        // goes to 16K without an error; the start bin follows the size, the shown start frequency
        // stays (within one bin)
        let r = 250_000_000u64;
        let f = Fft { size: Size::K8, zoom: 2, start_bin: 1500, ..Fft::default() };
        let k16 = MenuItem::OnOff.with_option(f, 1);
        assert_eq!((k16.on, k16.size, k16.start_bin), (true, Size::K16, 3000));
        assert_eq!(range_milli_hz(&k16, r).0, range_milli_hz(&f, r).0);
        // a start the console took above N / 2 (0..8191 for every size) must not wrap at x16
        let k1 = Fft { size: Size::K1, zoom: 2, start_bin: 4096, ..Fft::default() };
        let k16 = k1.with_points(Size::K16);
        assert_eq!(columns(&k16), columns(&Fft { start_bin: u16::MAX, ..k16 }));
        assert!(columns(&k16).first_div() > 0);
        assert_eq!(k16.start_bin, 8191, "held at the last bin of the new size, not at u16::MAX");
        let k4 = Fft { size: Size::K4, start_bin: 100, ..Fft::default() };
        assert_eq!(
            (
                MenuItem::OnOff.pressed(k4, false, true).size,
                MenuItem::OnOff.pressed(k4, false, true).start_bin
            ),
            (Size::K16, 400)
        );
        // an On view of 16K keeps its start bin; an Off press keeps the console-set size
        let k16b = Fft { start_bin: 3001, ..Fft::default() };
        assert_eq!(MenuItem::OnOff.with_option(k16b, 1).start_bin, 3001);
        assert_eq!(MenuItem::OnOff.with_option(Fft { on: true, ..f }, 0).size, Size::K8);
    }

    /// One default reference per unit + window (`default_ref`), used by `with_unit`; a window
    /// change in the linear unit moves the reference by the windows' difference (an Up / Down
    /// offset stays), in dB it keeps the reference.
    #[test]
    fn mode_menu_is_discriminant_order() {
        for (k, m) in [Mode::Normal, Mode::Average, Mode::MaxHold].into_iter().enumerate() {
            assert_eq!(m as usize, k);
            assert_eq!(MenuItem::Mode.with_option(Fft::DEFAULT, k as u8).mode, m);
        }
    }

    #[test]
    fn unit_menu_is_discriminant_order() {
        for (k, u) in [Unit::Db, Unit::Linear, Unit::DbV].into_iter().enumerate() {
            let f = MenuItem::Unit.with_option(Fft::DEFAULT, k as u8);
            assert_eq!((f.unit, MenuItem::Unit.option_of(&f) as usize, u as usize), (u, k, k));
        }
    }

    #[test]
    fn window_menu_round_trips_through_the_one_table() {
        for (k, w) in WINDOW_MENU.into_iter().enumerate() {
            let f = MenuItem::Window.with_option(Fft::DEFAULT, k as u8);
            assert_eq!((f.window, MenuItem::Window.option_of(&f) as usize), (w, k));
        }
    }

    #[test]
    fn default_ref_per_unit_and_window() {
        let db = Fft::DEFAULT;
        for win in [Window::Rect, Window::Hann, Window::FlatTop] {
            assert_eq!(
                Fft { window: win, ..db }.default_ref(),
                935,
                "{win:?} dB: 0 dBFS (1792) on the top grid line"
            );
        }
        let lin = |window| Fft { window, ..db }.with_unit(Unit::Linear);
        assert_eq!(
            (lin(Window::Rect).ref_code, lin(Window::Hann).ref_code, lin(Window::FlatTop).ref_code),
            (1792, 1792, 1792)
        );
        assert_eq!(ZERO_DBFS_CODE, 1792);
        assert_eq!(lin(Window::Hann).gain, GAIN_LINEAR_FULL);
        assert_eq!(lin(Window::Hann).with_unit(Unit::Db), Fft { unit: Unit::Db, ..db });
        let up = Fft { ref_code: 1792 + 21, ..lin(Window::Hann) };
        assert_eq!(
            MenuItem::Window.with_option(up, 1).ref_code,
            1792 + 21,
            "Hann -> Rect keeps the +21 offset"
        );
        assert_eq!(
            MenuItem::Window.with_option(up, 2).ref_code,
            1792 + 21,
            "Hann -> FlatTop: same default"
        );
        let db_up = Fft { ref_code: 500, ..db };
        assert_eq!(MenuItem::Window.with_option(db_up, 1).ref_code, 500, "dB: the reference stays");
        assert_eq!(lin(Window::Rect).with_window(Window::Hann), lin(Window::Hann));
    }

    #[test]
    fn bin_frequency() {
        // 125 MSa/s, N = 8192: bin 1 = 15258.789 Hz; bin 4096 = fs/2; N = 1024: bin 1 = 122070.3
        // Hz.
        let fs = 125_000_000_000;
        assert_eq!(bin_milli_hz(1, fs, 8192), 15_258_789);
        assert_eq!(bin_milli_hz(4096, fs, 8192), 62_500_000_000);
        assert_eq!(bin_milli_hz(1, fs, 1024), 122_070_313);
        // deep-depth K32 dual at 1 ms/div = 2.5 MSa/s (the derived rate row); the axis follows
        // AcqDerived::rate_milli_sps, so bin 1 = 2.5 MHz / 8192 = 305.176 Hz (K4 at the same
        // timebase: 250 kSa/s -> 30.518 Hz)
        let k32 = crate::acq::Acq {
            tb: Tb::Ms1,
            depth: crate::acq::Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(bin_milli_hz(1, k32.derive().rate_milli_sps(), 8192), 305_176);
        let k4 = crate::acq::Acq { depth: crate::acq::Depth::K4, ..k32 };
        assert_eq!(bin_milli_hz(1, k4.derive().rate_milli_sps(), 8192), 30_518);
    }

    fn at(tb: Tb, depth: crate::acq::Depth, zoom: u8) -> (Fft, u64) {
        let a = crate::acq::Acq {
            tb,
            depth,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        (Fft { zoom, ..Fft::default() }, a.derive().rate_milli_sps())
    }

    /// Hz/div and range at three timebases x two zooms: at x1 the spectrum stops at half the sample
    /// rate, division 10, at x5 at the right edge of the plot, division 12.
    #[test]
    fn hz_per_div_and_range_follow_rate_and_zoom() {
        use crate::acq::Depth;
        // tb 0 one channel = interleaved 250 MSa/s (acq.rs rate_milli_sps: per_clk 2); the HDS2202
        // has one converter per channel
        let fastest = if crate::is_hds2202() { 125_000_000_000u64 } else { 250_000_000_000 };
        let cases = [
            (Tb::Ns5, Depth::K4, fastest),
            (Tb::Ms1, Depth::K4, 250_000_000),
            (Tb::Ms1, Depth::K32, 2_500_000_000),
        ];
        for (tb, depth, rate) in cases {
            let (f0, r0) = at(tb, depth, 0);
            assert_eq!(r0, rate, "tb {tb:?} {depth:?}");
            // zoom 0: 20 divisions of the sample rate; zoom 2 (x5): 100
            assert_eq!(micro_hz_per_div(&f0, r0), r0 * 50, "zoom 0 tb {tb:?}");
            assert_eq!(range_milli_hz(&f0, r0), (0, r0 / 2), "zoom 0 range tb {tb:?}");
            let (f2, r2) = at(tb, depth, 2);
            assert_eq!(micro_hz_per_div(&f2, r2), r2 * 10, "zoom 2 tb {tb:?}");
            assert_eq!(range_milli_hz(&f2, r2), (0, r2 / 100 * 12), "zoom 2 range tb {tb:?}");
        }
        // literals: 250 kSa/s zoom 0 = 12.5 kHz/div; zoom 2 = 2.5 kHz/div, range 0..30 kHz
        let (f, r) = at(Tb::Ms1, Depth::K4, 0);
        assert_eq!(micro_hz_per_div(&f, r), 12_500_000_000);
        let (f, r) = at(Tb::Ms1, Depth::K4, 2);
        assert_eq!(micro_hz_per_div(&f, r), 2_500_000_000);
        assert_eq!(range_milli_hz(&f, r), (0, 30_000_000));
    }

    #[test]
    fn range_moves_with_start_and_clamps() {
        let r = 250_000_000; // 250 kSa/s, N 8192: bin = 30.5176 Hz, division 2.5 kHz
        let f = Fft { zoom: 2, start_bin: 1024, size: Size::K8, ..Fft::default() };
        assert_eq!(range_milli_hz(&f, r), (30_000_000, 60_000_000));
        // past the end: half the sample rate at the right edge
        let f = Fft { zoom: 2, start_bin: 4000, size: Size::K8, ..Fft::default() };
        assert_eq!(range_milli_hz(&f, r), (95_000_000, 125_000_000));
    }

    /// A grid line that stands beside the frequency the user reads from it: at every sample rate,
    /// size, zoom and start both ends of the shown span are a whole multiple of rate / (10 x zoom
    /// factor), as fractions of the 125 MHz clock, and whole mHz above 1.25 Sa/s.
    #[test]
    fn the_shown_span_ends_on_whole_tenths_of_the_rate_over_the_zoom() {
        use crate::acq::RATE_DIV;
        for (i, div) in RATE_DIV.iter().enumerate().filter(|&(_, &div)| div != 0) {
            // index 2 is the interleave, two samples per clock
            let clock = if i == 2 { 250_000_000_000 } else { 125_000_000_000 };
            let (div, rate) = (u64::from(*div), clock / u64::from(*div));
            assert_eq!(rate * div, clock, "rate index {i}");
            for size in [Size::K1, Size::K2, Size::K4, Size::K8, Size::K16] {
                for (zoom, start) in (0..4).flat_map(|z| (0..8192).step_by(97).map(move |s| (z, s)))
                {
                    let f = Fft { zoom, start_bin: start, size, ..Fft::default() };
                    let view = columns(&f);
                    let ten_z = u64::from(view.half_rate_div());
                    let first = u64::from(view.first_div());
                    let last = (first + 12).min(ten_z);
                    assert_eq!((first % 2, last % 2), (0, 0));
                    // half of an even division = the multiple of clock / (div x 10 z)
                    let (from, to) = range_milli_hz(&f, rate);
                    for (d, at) in [(first, from), (last, to)] {
                        let (num, den) = (d / 2 * clock, ten_z * div);
                        assert_eq!(at, num / den, "rate {rate} zoom {zoom} division {d}");
                        let whole = num % den == 0;
                        assert!(whole || rate <= 1250, "rate {rate} zoom {zoom} division {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn power_code_in_tenths_of_a_db() {
        assert_eq!(code_db_tenths(0), 0);
        assert_eq!(code_db_tenths(-64), -30); // one octave of power = 3.01 dB
        assert_eq!(code_db_tenths(-128), -60);
        assert_eq!(code_db_tenths(-4252), -2000); // FLOOR_CODE = -200 dB
        assert_eq!(code_db_tenths(21), 10);
    }
}
