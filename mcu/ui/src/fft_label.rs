//! FFT labels of the main screen. The FFT range start-stop Hz is shown with the timebase readout.
//!
//! With the FFT on: a label at the top right of the trace area (rows 33..56, below the trigger-time
//! marker): line 1 "FFT CH<n> <window> <x>Hz/div", line 2 "Pk <f> <dB>dB"; and the shown span
//! "<start>-<stop>" at the top left of the trace area (the top bar has no free column, the
//! trigger-position bar starts at col 105). Every number comes from the pure fns
//! of scope_core::fft (hz_per_div_milli, range_milli_hz, code_db_tenths) of the sample rate, the
//! FFT settings and the marker bin; the console `FFT?` reply (`query`) prints the same values.
use crate::draw::{
    Area, CELL_BASE, CELL_H, KEY_AREA, label_block, rect, slot_text, text, text_width,
};
use crate::main_screen::RANGE_H;
use crate::text::{Text24, Text32};

/// The buffer of a label line (the title is up to 26 bytes: "FFT CH1+2 Hann 2.50kHz/div"; Text24
/// cut its "/div").
type Line = Text32;
use crate::band_work::BandWork;
use crate::{Code, Frame, carbon};
use core::cell::Cell;
use core::fmt::Write;
use scope_core::fft::{self, Fft, Peak, PeakLevel, RunPeak, Window};
use scope_core::fft_mcu::FLOOR_CODE;
use scope_core::fft_peaks::{self, PeakTable};
use scope_core::user::{Probe, ProbeUnit};

mod cold;
use cold::draw_table;

/// Label rows and the right margin inside the trace-area frame.
pub const ROW_TOP: i32 = 33;
pub const ROW_BOTTOM: i32 = 56;
/// The rows (first, last) of the `Pk` lines: line 2 and the CH2 line 3 of `Block::FftBoth`.
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub const PK_ROWS: (i32, i32) = (ROW_TOP + CELL_H, Block::FftBoth.last_row());
const RIGHT: i32 = KEY_AREA.x1 - 3;
/// Last column of the label block (`label_block`), of the cursor readout box below it too.
pub const LAST_COL: i32 = RIGHT + 1;
/// Baseline of text line `line` of the label block (0 = the title), `CELL_H` rows apart
/// (`draw::text`: glyph rows baseline - 8 ..= baseline + 2).
const fn base(line: i32) -> i32 {
    ROW_TOP + CELL_H * line + CELL_BASE
}
/// First column of the range text's box, as of the readout box and the REF info lines it is stacked
/// with.
const RANGE_X: i32 = crate::cursor::COL_MIN + 2;
/// Baseline of the range text below the first row of its box (glyph rows base - 9..=base + 2 lie
/// inside the RANGE_H rows).
const RANGE_BASE_OFF: i32 = 10;

/// The label block at the top right of the trace area (from ROW_TOP down): its kind sets its last
/// row, the one source for the label's background, the FFT cursors' readout box below it
/// (cursor::readout_rows) and the screen's text rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    /// The span3 Math label, one line (rows 33..44).
    Math,
    /// The FFT label, two lines (rows 33..56).
    Fft,
    /// The FFT label of a CH1+CH2 view with both spectra shown, three lines (rows 33..68).
    FftBoth,
    /// The FFT label with the peak table: title, five peak rows and the THD line, seven lines (rows
    /// 33..116).
    FftPeaks,
}

impl Block {
    /// The FFT label's block: three lines with both spectra of a CH1+CH2 view shown, else two.
    pub fn of_fft(l: &FftLabel) -> Block {
        match l.body {
            _ if l.no_fft => Block::Fft,
            Body::Peak(..) => Block::Fft,
            Body::Both(_) => Block::FftBoth,
            Body::Table(..) => Block::FftPeaks,
        }
    }

    /// The block of the shown labels: the FFT label (its line count), else the Math label, else
    /// none. The menu keeps Math and the FFT view exclusive (screen::math_label), so the FFT label
    /// wins if both were asked for.
    pub fn shown(fft: Option<&FftLabel>, math: bool) -> Option<Block> {
        fft.map(Block::of_fft).or(math.then_some(Block::Math))
    }

    /// A block of the FFT view, which shows the range text at the left too.
    pub const fn is_fft(self) -> bool {
        !matches!(self, Block::Math)
    }

    /// The block's last row (inclusive): one `CELL_H`-row text line per label line below ROW_TOP.
    pub const fn last_row(self) -> i32 {
        match self {
            Block::Math => ROW_TOP + CELL_H - 1,
            Block::Fft => ROW_BOTTOM,
            Block::FftBoth => ROW_BOTTOM + CELL_H,
            Block::FftPeaks => ROW_TOP + CELL_H * (1 + fft_peaks::ROWS as i32 + 1) - 1,
        }
    }
}

/// The spectrum a label with one spectrum names in its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spectrum {
    Ch1,
    Ch2,
    Math,
}

impl Spectrum {
    /// The channel whose level offset (`FftLabel::dbv`) applies; Math has none.
    const fn channel(self) -> usize {
        match self {
            Spectrum::Ch1 | Spectrum::Math => 0,
            Spectrum::Ch2 => 1,
        }
    }
}

/// The lines below the title, with the spectrum they belong to. A peak None = no bin above the
/// floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// One `Pk` line.
    Peak(Spectrum, Option<PeakLevel>),
    /// CH1+CH2 with both spectra shown: one `Pk` line per channel.
    Both([Option<PeakLevel>; 2]),
    /// The Peaks item is on: the top five peaks + THD of the shown spectrum.
    Table(Spectrum, PeakTable),
}

/// The scale of a channel's levels in the dBV Unit: what a level in dBFS needs to read in dBV, or
/// in dBA with a current probe (0 dBA = 1 A rms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelScale {
    off_tenths: i32,
    unit: ProbeUnit,
}

impl LevelScale {
    /// The scale of a channel at `range` (fe::vdiv_uv index) with `probe`.
    pub fn of(range: u8, probe: Probe) -> LevelScale {
        LevelScale { off_tenths: level_offset_tenths(range, probe), unit: probe.unit() }
    }
}

/// The unit text of a level; None = dBFS.
fn unit_text(scale: Option<&LevelScale>) -> &'static str {
    match scale {
        None => "dB",
        Some(LevelScale { unit: ProbeUnit::V, .. }) => "dBV",
        Some(LevelScale { unit: ProbeUnit::A, .. }) => "dBA",
    }
}

/// What the labels show, derived from the FFT settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FftLabel {
    pub window: Window,
    /// Frequencies in mHz (scope_core::fft).
    pub hz_per_div_milli: u64,
    pub start_milli: u64,
    pub stop_milli: u64,
    pub body: Body,
    /// The Unit is dBV (`set_dbv`): the scale of each channel, applied to the levels of `body` at
    /// display. None = the levels show as dBFS.
    pub dbv: Option<[LevelScale; 2]>,
    /// The shown record can have no FFT (`scope_core::fft::view_lacks_fft`): the one body line says
    /// `NO_FFT_TEXT` instead of the peak, and the block is the one line of a single spectrum. Not a
    /// field of `FFT?`.
    pub no_fft: bool,
}

/// The body line of a view whose record can have no FFT: what RUN/STOP does about it.
pub const NO_FFT_TEXT: &str = "No FFT: press RUN/STOP";

/// The label's peak of the last finished take-run FFT run (fpgamap::take_run::TakeRunner::fft_peak:
/// the run's `Run::peak_dbfs` and whether its `view` is Some). Only a run of the shown FFT view
/// counts: a run without a view (another window, source or N) has bins of another N, which the
/// label would scale with the view's N. None = no such run ("Pk ---",
/// `FFT?` `peak_hz - peak_db -`).
pub fn shown_peak(run: Option<RunPeak>) -> Option<Peak> {
    run.and_then(|r| r.of_view.then_some(r.peak))
}

/// Full-scale sine (128 codes amplitude at 25 codes per div) in rms divs, in tenths of a dB: 20
/// log10(128 / 25 / sqrt 2) = 11.17 dB.
const FS_RMS_DIV_TENTHS: i32 = 112;
/// 20 log10(1..9) in tenths of a dB (the V/div mantissa is 1, 2 or 5).
const LOG20_TENTHS: [i32; 9] = [0, 60, 95, 120, 140, 156, 169, 181, 191];

/// dBV - dBFS in tenths of a dB of every range at probe 1X: 20 log10 of the full-scale sine's Vrms
/// at the BNC = 20 log10(3.620 divs x V/div) from `fe::VDIV_UV` (uV; 1 uV = -120 dB re 1 V), built
/// at compile time.
const OFFSET_1X_TENTHS: [i16; scope_core::fe::VDIV_UV.len()] = {
    let mut t = [0i16; scope_core::fe::VDIV_UV.len()];
    let mut i = 0;
    while i < t.len() {
        let (mut x, mut d, mut ten) = (scope_core::fe::VDIV_UV[i], FS_RMS_DIV_TENTHS - 1200, 1);
        let v = x;
        while x >= 10 {
            x /= 10;
            ten *= 10;
            d += 200;
        }
        // the table keeps the first digit only: a V/div such as 2.5 V would read as 2 V
        assert!(x * ten == v, "a V/div of VDIV_UV is one digit x 10^k");
        t[i] = (d + LOG20_TENTHS[x as usize - 1]) as i16;
        i += 1;
    }
    t
};

/// dBV - dBFS in tenths of a dB of a channel at `range` (fe::vdiv_uv index) and `probe` (its factor
/// is a power of ten): `OFFSET_1X_TENTHS` + 20 log10(factor). 1 Vpp (-20.2 dBFS) at 1 V/div, probe
/// 1X: 11.2 - 20.2 = -9.0 dBV. Shared with the FFT CSV (the shown unit).
pub fn level_offset_tenths(range: u8, probe: Probe) -> i32 {
    let probe = probe.factor();
    i32::from(OFFSET_1X_TENTHS[usize::from(range).min(OFFSET_1X_TENTHS.len() - 1)])
        + 200 * (i32::from(probe >= 10) + i32::from(probe >= 100) + i32::from(probe >= 1000))
}

/// `peak` as the label shows it; None = no bin above the floor.
fn peak_level(f: &Fft, rate_milli_sps: u64, peak: Peak) -> Option<PeakLevel> {
    (peak.code > FLOOR_CODE).then(|| PeakLevel {
        milli_hz: fft::bin_milli_hz(peak.bin, rate_milli_sps, f.points()),
        tenth_db: fft::code_db_tenths(peak.code),
    })
}

impl FftLabel {
    /// None with the FFT off. `rate_milli_sps` = acq::AcqDerived::rate_milli_sps, `peak` =
    /// shown_peak.
    pub fn new(f: &Fft, rate_milli_sps: u64, peak: Option<Peak>) -> Option<FftLabel> {
        if !f.on {
            return None;
        }
        let (start_milli, stop_milli) = fft::range_milli_hz(f, rate_milli_sps);
        let spectrum = match f.source {
            fft::Source::Ch1 | fft::Source::Both { .. } => Spectrum::Ch1,
            fft::Source::Ch2 => Spectrum::Ch2,
            fft::Source::Math => Spectrum::Math,
        };
        Some(FftLabel {
            window: f.window,
            hz_per_div_milli: fft::hz_per_div_milli(f, rate_milli_sps),
            start_milli,
            stop_milli,
            body: Body::Peak(spectrum, peak.and_then(|p| peak_level(f, rate_milli_sps, p))),
            dbv: None,
            no_fft: false,
        })
    }

    /// A CH1+CH2 view's label from the per-trace peaks
    /// (fpgamap::take_run::TakeRunner::fft_lane_peaks, None = no run of that trace yet) of the
    /// channels that are on: one peak per shown spectrum, CH1 first; the title names the shown
    /// channels. Other views: unchanged. In place: the fw builds the label in one frame slot.
    pub fn set_lanes(
        &mut self,
        f: &Fft,
        rate_milli_sps: u64,
        ch_on: [bool; 2],
        lanes: [Option<Peak>; 2],
    ) {
        if !f.source.is_both() {
            return;
        }
        let shown = [0, 1].map(|i| if ch_on[i] { lanes[i] } else { None });
        let level = |p: Option<Peak>| p.and_then(|p| peak_level(f, rate_milli_sps, p));
        self.body = match shown {
            [Some(_), Some(_)] => Body::Both(shown.map(level)),
            [None, Some(_)] => Body::Peak(Spectrum::Ch2, level(shown[1])),
            [_, None] => Body::Peak(Spectrum::Ch1, level(shown[0])),
        };
    }

    /// A dBV view's label: the shown levels (peaks, table rows; added at display) are dBFS + the
    /// offset of their channel's scale; the Math source (no volt scale) unchanged. The caller
    /// checks `Fft::unit`.
    pub fn set_dbv(&mut self, scale: [LevelScale; 2]) {
        if !matches!(self.body, Body::Peak(Spectrum::Math, _) | Body::Table(Spectrum::Math, _)) {
            self.dbv = Some(scale);
        }
    }

    /// The trace the peak table reads: CH1's, CH2's only in a CH1+CH2 view with CH1 off or without
    /// a run and CH2 on (the title never names a channel that is off).
    pub fn table_lane(
        f: &Fft,
        ch_on: [bool; 2],
        traces: &[scope_core::fft_view::Trace; 2],
    ) -> usize {
        usize::from(f.source.is_both() && ch_on[1] && !(ch_on[0] && traces[0].is_valid()))
    }

    /// The peak table `table` of lane `lane` (`table_lane`): `Block::FftPeaks`; the title names
    /// that channel.
    #[inline(never)] // cold, with the table drawing
    pub fn set_table(&mut self, lane: usize, table: PeakTable) {
        let spectrum = match self.body {
            Body::Peak(Spectrum::Math, _) => Spectrum::Math,
            _ if lane == 1 => Spectrum::Ch2,
            Body::Peak(s, _) | Body::Table(s, _) => s,
            Body::Both(_) => Spectrum::Ch1,
        };
        self.body = Body::Table(spectrum, table);
    }

    /// The scale of channel `c`'s levels (the index into `dbv`, as `Source::channel` gives it: that
    /// is scope-core's, left as a number there); None = dBFS.
    fn scale(&self, c: usize) -> Option<&LevelScale> {
        self.dbv.as_ref()?.get(c)
    }

    /// The scale of the spectrum the marker stands on (`table_lane`).
    pub(crate) fn marker_scale(&self) -> Option<LevelScale> {
        let channel = match self.body {
            Body::Peak(s, _) | Body::Table(s, _) => s.channel(),
            Body::Both(_) => 0,
        };
        self.scale(channel).copied()
    }

    /// "FFT CH1 Hann 2.50kHz/div"
    pub fn line1<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        let win = match self.window {
            Window::Rect => "Rect",
            Window::Hann => "Hann",
            Window::FlatTop => "Flat",
        };
        // Plain writes, no write!: core::fmt::write sits in slow flash.
        w.write_str(match self.body {
            Body::Both(_) => "FFT CH1+2 ",
            Body::Peak(s, _) | Body::Table(s, _) => match s {
                Spectrum::Ch1 => "FFT CH1 ",
                Spectrum::Ch2 => "FFT CH2 ",
                Spectrum::Math => "FFT Math ",
            },
        })?;
        w.write_str(win)?;
        w.write_char(' ')?;
        freq(w, self.hz_per_div_milli, 3)?;
        w.write_str("/div")
    }

    /// The number of lines below the title: the `Pk` line(s), or the five peak rows and the THD
    /// line of the table.
    pub fn body_len(&self) -> usize {
        match self.body {
            _ if self.no_fft => 1,
            Body::Peak(..) => 1,
            Body::Both(_) => 2,
            Body::Table(..) => fft_peaks::ROWS + 1,
        }
    }

    /// Line `i` (< `body_len`) below the title. "Pk 1.000kHz -6.0dB" ("Pk ---" with no
    /// peak; "Pk1 " / "Pk2 " with both spectra shown); of the table "1 1.000kHz -6.0dB" ("1 ---" =
    /// no such peak), then "THD 0.35%" ("THD ---" = no harmonic in the span or none above the
    /// threshold). The table's right column is what follows the last space (`draw_table`).
    pub fn body_line<W: Write>(&self, i: usize, w: &mut W) -> core::fmt::Result {
        if self.no_fft {
            return w.write_str(NO_FFT_TEXT);
        }
        let (tag, peak, channel) = match &self.body {
            Body::Peak(s, p) => ("Pk ", *p, s.channel()),
            Body::Both([p, _]) if i == 0 => ("Pk1 ", *p, 0),
            Body::Both([_, p]) => ("Pk2 ", *p, 1),
            Body::Table(_, t) if i == fft_peaks::ROWS => return thd_text(w, t.thd_centi()),
            Body::Table(s, t) => {
                w.write_char((b'1' + i as u8) as char)?;
                w.write_char(' ')?;
                ("", t.row(i, self.start_milli, self.stop_milli), s.channel())
            }
        };
        pk_line(w, tag, peak, self.scale(channel))
    }

    /// "0-125kHz" / "31.3kHz-62.5kHz": the shown start-stop span.
    pub fn range<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        if self.start_milli == 0 {
            w.write_char('0')?;
        } else {
            freq(w, self.start_milli, 3)?;
        }
        w.write_char('-')?;
        freq(w, self.stop_milli, 3)
    }

    /// The console `FFT?` reply body (no line end): "FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz>
    /// peak_hz <Hz|-> peak_db <dB|->", Hz with three decimals (mHz resolution), dB with one; in the
    /// dBV Unit each peak ends with " peak_unit <dBV|dBA>", without it the levels are dBFS. The
    /// cursor lines on the spectrum follow in the same unit:
    /// " cur_a_hz <Hz> cur_a_db <dB|-> cur_b_hz <Hz> cur_b_db <dB|->".
    pub fn query(
        &self,
        w: &mut dyn Write,
        cursors: Option<&[crate::cursor::Reading; 2]>,
    ) -> core::fmt::Result {
        self.query_view(w)?;
        let scale = self.marker_scale();
        for (names, r) in [" cur_a_", " cur_b_"].into_iter().zip(cursors.into_iter().flatten()) {
            w.write_str(names)?;
            w.write_str("hz ")?;
            scope_core::text::rounded(w, r.milli_hz, 3, 3)?;
            w.write_str(names)?;
            w.write_str("db ")?;
            db_or_dash(w, r.tenth_db, scale.as_ref())?;
        }
        Ok(())
    }

    /// `query` without the cursor lines.
    fn query_view(&self, w: &mut dyn Write) -> core::fmt::Result {
        w.write_str("FFT hz_per_div ")?;
        milli(w, self.hz_per_div_milli)?;
        w.write_str(" start_hz ")?;
        milli(w, self.start_milli)?;
        w.write_str(" stop_hz ")?;
        milli(w, self.stop_milli)?;
        match &self.body {
            Body::Peak(s, p) => peak_fields(w, &PEAK, *p, self.scale(s.channel())),
            Body::Both([p, p2]) => {
                peak_fields(w, &PEAK, *p, self.scale(0))?;
                peak_fields(w, &PEAK2, *p2, self.scale(1))
            }
            Body::Table(s, t) => {
                let strongest = t.row(0, self.start_milli, self.stop_milli);
                peak_fields(w, &PEAK, strongest, self.scale(s.channel()))
            }
        }
    }
}

/// The field names of one peak in the `FFT?` reply: frequency, level, level unit.
type PeakNames = [&'static str; 3];
const PEAK: PeakNames = [" peak_hz ", " peak_db ", " peak_unit "];
const PEAK2: PeakNames = [" peak2_hz ", " peak2_db ", " peak2_unit "];

/// One peak of the `FFT?` reply ("-" with no peak); the unit field only when the level is not in
/// dBFS.
fn peak_fields(
    w: &mut dyn Write,
    names: &PeakNames,
    peak: Option<PeakLevel>,
    scale: Option<&LevelScale>,
) -> core::fmt::Result {
    let [hz, db, unit] = names;
    w.write_str(hz)?;
    match peak {
        Some(p) => milli(w, p.milli_hz)?,
        None => w.write_str("-")?,
    }
    w.write_str(db)?;
    db_or_dash(w, peak.map(|p| p.tenth_db), scale)?;
    if scale.is_some() {
        w.write_str(unit)?;
        w.write_str(unit_text(scale))?;
    }
    Ok(())
}

/// A level of the `FFT?` reply on `scale`, one decimal; "-" = none.
fn db_or_dash(
    w: &mut dyn Write,
    tenth_db: Option<i32>,
    scale: Option<&LevelScale>,
) -> core::fmt::Result {
    match tenth_db {
        Some(db) => scope_core::text::rounded(w, i64::from(on_scale(db, scale)), 1, 1),
        None => w.write_str("-"),
    }
}

/// A level in tenths of a dBFS on `scale`, in tenths.
fn on_scale(tenth_db: i32, scale: Option<&LevelScale>) -> i32 {
    tenth_db + scale.map_or(0, |s| s.off_tenths)
}

/// What the label and the cursor readout show for a peak, a level or a THD that does not exist (the
/// `FFT?` reply: "-").
const NO_VALUE: &str = "---";

/// "THD 0.35%" (two decimals below 10 %, one below 1000 %); "THD ---" = none.
fn thd_text<W: Write>(w: &mut W, centi: Option<u32>) -> core::fmt::Result {
    w.write_str("THD ")?;
    let Some(c) = centi else { return w.write_str(NO_VALUE) };
    if c < 1000 {
        crate::text::fixed(w, false, u64::from(c), 2)?;
    } else {
        crate::text::fixed(w, false, (u64::from(c) + 5) / 10, 1)?;
    }
    w.write_char('%')
}

/// "<tag><f> <level><unit>" ("<tag>---" with no peak).
fn pk_line<W: Write>(
    w: &mut W,
    tag: &str,
    peak: Option<PeakLevel>,
    scale: Option<&LevelScale>,
) -> core::fmt::Result {
    w.write_str(tag)?;
    let Some(p) = peak else { return w.write_str(NO_VALUE) };
    freq_level(w, mhz(p.milli_hz), Some(p.tenth_db), scale)
}

/// "<f> <level><unit>" of a level in tenths of a dBFS on `scale` ("<f> ---" without one).
pub(crate) fn freq_level<W: Write>(
    w: &mut W,
    milli_hz: i64,
    tenth_db: Option<i32>,
    scale: Option<&LevelScale>,
) -> core::fmt::Result {
    signed_freq(w, milli_hz, 4)?;
    w.write_char(' ')?;
    let Some(db) = tenth_db else { return w.write_str(NO_VALUE) };
    tenths(w, on_scale(db, scale))?;
    w.write_str(unit_text(scale))
}

/// `v` mHz with `digits` significant digits (rounded) and a lower-case SI prefix on Hz:
/// "2.50kHz", "1.000kHz", "125kHz", "62.5MHz"; 0 -> "0Hz"; below 1 Hz in mHz.
fn freq<W: Write>(w: &mut W, v: u64, digits: u32) -> core::fmt::Result {
    signed_freq(w, mhz(v), digits)
}

/// The largest frequency an i64 holds is far above every sample rate.
fn mhz(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}

/// `freq` of a frequency or a difference of two.
fn signed_freq<W: Write>(w: &mut W, v: i64, digits: u32) -> core::fmt::Result {
    use crate::text::{PREFIX_LOWER, SiStyle, si};
    use scope_core::numfmt::Cut;
    const CUT: Cut = Cut { digits: 0, round: true, full_int: Some(3), lo: -1, hi: 2, raise: false };
    const STYLE: SiStyle = SiStyle::new(CUT, &PREFIX_LOWER, crate::text::ZeroStyle::Bare);
    si(w, v, -3, "Hz", &STYLE.with_digits(digits as u8))
}

/// mHz as "<Hz>.<3 decimals>" (`FFT?` only: the shared `rounded`, no digit writer of its own).
fn milli(w: &mut dyn Write, v: u64) -> core::fmt::Result {
    scope_core::text::rounded(w, v.min(i64::MAX as u64) as i64, 3, 3)
}

/// Tenths as "-6.0".
fn tenths<W: Write>(w: &mut W, v: i32) -> core::fmt::Result {
    crate::text::fixed(w, v < 0, u64::from(v.unsigned_abs()), 1)
}

/// The Math label (the Math trace draws on span lane 2, the CH2 box keeps CH2): one line "Math <op>
/// <unit>/div scale" at the label rows' first line, top right, in the lane-2 colour (frame code of
/// palette register 10 = the compositor's lane-2 colour, palette_10 0xCA). The FFT label never
/// shows with it (the menu keeps Math and the FFT view exclusive); the cursor readout box stacks
/// below it as below the FFT label.
pub fn draw_math(
    f: &mut Frame,
    op: &str,
    unit: Option<scope_core::chan_math::Unit>,
    level: scope_core::measure::LevelUnit,
    work: impl BandWork,
) {
    let Some(u) = unit else { return };
    let bottom = Block::Math.last_row();
    if !f.rows_hit(ROW_TOP, bottom) {
        return;
    }
    let mut a = Text24::new();
    let _ = a.write_str("Math ").and_then(|()| a.write_str(op)).and_then(|()| a.write_char(' '));
    let _ = work.format(|| crate::main_screen::math_scale_text(&mut a, u, level));
    label_block(f, RIGHT, (ROW_TOP, bottom), base(0), (&[], &[a.as_str()]), MATH_INK);
}

/// The Math label's ink = the lane-2 trace colour (palette register 10, 0xFBE4 at boot).
pub const MATH_INK: Code = carbon::ORANGE;

/// The rows (first, last) of the range box from its first row `range_top`.
pub fn range_rows(range_top: i32) -> (i32, i32) {
    (range_top, range_top + RANGE_H - 1)
}

/// Draw the label (top right of the trace area) and the range (top left); nothing with the FFT
/// off. `range_top` = the first row of the range box (main_screen::left_stack). `table_width` keeps
/// the width of the peak table over the bands of one frame (`draw_table`).
pub fn draw(
    f: &mut Frame,
    l: Option<&FftLabel>,
    range_top: i32,
    table_width: &Cell<Option<i32>>,
    work: impl BandWork,
) {
    let Some(l) = l else { return };
    // Each block formats its texts only when the band holds one of its rows (the lines under
    // ROW_TOP..=ROW_BOTTOM, the range box at the top left)
    let bottom = Block::of_fft(l).last_row();
    if f.rows_hit(ROW_TOP, bottom) {
        if let (Body::Table(..), false) = (l.body, l.no_fft) {
            draw_table(f, l, bottom, table_width, work);
        } else {
            let (mut title, mut a, mut b) = (Line::new(), Text24::new(), Text24::new());
            let _ = work.format(|| l.line1(&mut title));
            let _ = work.body_line(|| l.body_line(0, &mut a));
            if l.body_len() > 1 {
                let _ = work.body_line(|| l.body_line(1, &mut b));
            }
            let lines = [title.as_str(), a.as_str(), b.as_str()];
            label_block(
                f,
                RIGHT,
                (ROW_TOP, bottom),
                base(0),
                (&[], &lines[..1 + l.body_len()]),
                Code::WHITE,
            );
        }
    }
    let range_rows = range_rows(range_top);
    if f.rows_hit(range_rows.0, range_rows.1) {
        let mut r = Text24::new();
        let _ = work.format(|| l.range(&mut r));
        let rw = text_width(r.as_str());
        rect(
            f,
            Area { x0: RANGE_X, x1: RANGE_X + rw, y0: range_rows.0, y1: range_rows.1 },
            carbon::SURFACE,
        );
        text(f, r.as_str(), RANGE_X, range_top + RANGE_BASE_OFF, Code::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_core::acq::AcqMode;
    use scope_core::fft::Unit;
    use scope_core::timebase::Tb;
    extern crate std;
    use scope_core::acq::{Acq, Depth};
    use std::string::String;

    fn pk(bin: u16, code: i16) -> Option<Peak> {
        Some(Peak { bin, code })
    }

    /// The builder forms of the in-place setters, for the tests.
    impl FftLabel {
        fn with_lanes(
            mut self,
            f: &Fft,
            rate: u64,
            ch_on: [bool; 2],
            lanes: [Option<Peak>; 2],
        ) -> FftLabel {
            self.set_lanes(f, rate, ch_on, lanes);
            self
        }

        fn with_dbv(mut self, f: &Fft, scale: [LevelScale; 2]) -> FftLabel {
            if f.unit == Unit::DbV {
                self.set_dbv(scale);
            }
            self
        }

        fn with_table(mut self, lane: usize, table: PeakTable) -> FftLabel {
            self.set_table(lane, table);
            self
        }
    }

    fn run(peak: Peak, of_view: bool) -> Option<RunPeak> {
        Some(RunPeak { peak, of_view })
    }

    fn lab(tb: Tb, depth: Depth, zoom: u8, peak_bin: u16, peak_code: i16) -> FftLabel {
        let rate = Acq {
            tb,
            depth,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps();
        let f = Fft { on: true, zoom, size: fft::Size::K8, ..Fft::default() };
        FftLabel::new(&f, rate, pk(peak_bin, peak_code)).unwrap()
    }

    /// A CH1+CH2 label has one peak per shown spectrum (CH1 first), `FFT?` prints both pairs; one
    /// channel off or a trace without a run: one pair.
    #[test]
    fn both_view_prints_one_pair_per_shown_spectrum() {
        let rate = Acq {
            tb: Tb::Ms1,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps();
        let f = Fft { on: true, source: fft::Source::Both { next_ch2: false }, ..Fft::default() };
        let base = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap();
        let l = base.with_lanes(&f, rate, [true, true], [pk(100, -64), pk(200, -128)]);
        let (mut a, mut b, mut c, mut q) =
            (String::new(), String::new(), String::new(), String::new());
        l.line1(&mut a).unwrap();
        l.body_line(0, &mut b).unwrap();
        l.body_line(1, &mut c).unwrap();
        l.query(&mut q, None).unwrap();
        assert!(a.starts_with("FFT CH1+2 "), "{a}");
        assert!(b.starts_with("Pk1 ") && c.starts_with("Pk2 "), "{b} / {c}");
        let Body::Both([Some(ch1), Some(ch2)]) = l.body else { panic!("{l:?}") };
        assert!(ch1.milli_hz < ch2.milli_hz);
        assert!(
            q.contains(" peak_hz ") && q.contains(" peak2_hz ") && !q.contains("peak_hz -"),
            "{q}"
        );
        // CH1 off: CH2's pair is the first and only one; a trace without a run: its channel is not
        // shown
        for (on, lanes) in
            [([false, true], [pk(100, -64), pk(200, -128)]), ([true, true], [None, pk(200, -128)])]
        {
            let l = base.with_lanes(&f, rate, on, lanes);
            let mut q = String::new();
            l.query(&mut q, None).unwrap();
            assert!(
                l.body
                    == Body::Peak(
                        Spectrum::Ch2,
                        peak_level(&f, rate, Peak { bin: 200, code: -128 })
                    )
                    && !q.contains("peak2"),
                "{q}"
            );
            assert_eq!(l.body_len(), 1);
        }
    }

    /// The Peaks item: the label gets five rows + the THD line (Block::FftPeaks), CH1+CH2 names the
    /// table's channel, "---" rows without a peak; the drawn block covers rows 33..116 and nothing
    /// without the item.
    #[test]
    fn peak_table_rows_thd_line_and_block() {
        use scope_core::fft_mcu::COLUMNS;
        use scope_core::fft_view::Trace;
        let rate = 1_638_400_000;
        let f = Fft {
            on: true,
            peaks: true,
            source: fft::Source::Both { next_ch2: false },
            ..Fft::default()
        };
        let mut cols = [1292i16; COLUMNS];
        cols[100] = 2192;
        cols[200] = 1792;
        let mut t = Trace::new();
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak { bin: 0, code: FLOOR_CODE });
        let traces = [Trace::new(), t];
        let base = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap().with_lanes(
            &f,
            rate,
            [true, true],
            [None, None],
        );
        assert!(!matches!(base.body, Body::Table(..)));
        // CH1 has no run: the table is CH2's and the title says CH2
        let lane = FftLabel::table_lane(&f, [true, true], &traces);
        assert_eq!(lane, 1);
        let l = base.with_table(lane, fft_peaks::build(&traces[lane], &f, rate));
        assert!(matches!(l.body, Body::Table(Spectrum::Ch2, _)));
        let mut s = [String::new(), String::new(), String::new(), String::new()];
        l.line1(&mut s[0]).unwrap();
        l.body_line(0, &mut s[1]).unwrap();
        l.body_line(2, &mut s[2]).unwrap();
        l.body_line(fft_peaks::ROWS, &mut s[3]).unwrap();
        assert!(s[0].starts_with("FFT CH2 "), "{s:?}");
        assert!(s[1].starts_with("1 ") && s[1].ends_with("dB"), "{s:?}");
        assert_eq!(s[2], "3 ---", "two peaks only");
        assert_eq!(
            s[3], "THD 11.5%",
            "column 200 = the 2nd harmonic of column 100, 400 codes (18.8 dB) down"
        );
        assert_eq!(Block::of_fft(&l), Block::FftPeaks);
        assert_eq!(Block::FftPeaks.last_row(), ROW_TOP + 7 * 12 - 1);
        // drawn: the panel covers the block rows, the pixel above the block is untouched
        let mut img = std::boxed::Box::new(crate::Image::new());
        img.render(&mut Frame::new(), |f| {
            draw(f, Some(&l), 20, &Cell::new(None), crate::band_work::Direct);
        });
        // the bands of a frame share the measured width: the same picture as measured in every band
        let (mut kept, width) = (std::boxed::Box::new(crate::Image::new()), Cell::new(None));
        kept.render(&mut Frame::new(), |f| draw(f, Some(&l), 20, &width, crate::band_work::Direct));
        assert!(width.get().is_some());
        assert!((0..240).all(|y| (0..320).all(|x| kept.get(x, y) == img.get(x, y))));
        let mut bare = std::boxed::Box::new(crate::Image::new());
        bare.render(&mut Frame::new(), |f| {
            draw(f, None, 20, &Cell::new(None), crate::band_work::Direct);
        });
        let ink = |y: i32| (160..320).any(|x| img.get(x, y as usize) != bare.get(x, y as usize));
        assert!(
            ink(ROW_TOP) && ink(Block::FftPeaks.last_row()) && !ink(Block::FftPeaks.last_row() + 1)
        );
        // THD text tiers
        let mut a = String::new();
        thd_text(&mut a, Some(35)).unwrap();
        let mut b = String::new();
        thd_text(&mut b, Some(1234)).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("THD 0.35%", "THD 12.3%"));
    }

    /// The rows of the table are read as columns: the numbers stand at the left edge of the block,
    /// the levels end at its right edge, whatever the width of a level.
    #[test]
    fn peak_table_rows_stand_in_columns() {
        let all = bodies();
        let (_, l) = all
            .iter()
            .find(|(f, l)| f.unit == Unit::DbV && matches!(l.body, Body::Table(Spectrum::Ch1, _)))
            .unwrap();
        let img = render(Some(l));
        let mut title = Line::new();
        l.line1(&mut title).unwrap();
        let left = RIGHT - text_width(title.as_str());
        for i in 0..fft_peaks::ROWS {
            let row = s(|t| l.body_line(i, t));
            let (front, level) = row.rsplit_once(' ').unwrap();
            let level_x = RIGHT - text_width(level);
            let want = crate::tests::image(|b| {
                text(b, front, left, base(1 + i as i32), Code::WHITE);
                text(b, level, level_x, base(1 + i as i32), Code::WHITE);
            });
            let top = ROW_TOP + CELL_H * (1 + i as i32);
            for (x, y) in (top..top + CELL_H).flat_map(|y| (left..RIGHT).map(move |x| (x, y))) {
                let white = |img: &crate::Image| img.get(x as usize, y as usize) == Code::WHITE;
                assert_eq!(white(&img), white(&want), "{row} at {x},{y}");
            }
        }
    }

    /// Counts the body lines a draw formats.
    #[derive(Clone, Copy)]
    struct CountLines<'a>(&'a Cell<usize>);

    impl crate::band_work::BandWork for CountLines<'_> {
        fn body_line<T>(self, make: impl FnOnce() -> T) -> T {
            self.0.set(self.0.get() + 1);
            make()
        }
    }

    /// A band of the table formats the body lines whose rows it holds and no other; only the first
    /// band of a frame, which has no width yet, formats each line once more to measure it.
    #[test]
    fn a_table_band_formats_only_its_own_lines() {
        use crate::{BAND_ROWS, BANDS, BandFrame};
        use scope_core::fft_view::Trace;
        let f = Fft { on: true, peaks: true, source: fft::Source::Ch1, ..Fft::default() };
        let rate = 1_638_400_000;
        let mut cols = [1292i16; scope_core::fft_mcu::COLUMNS];
        cols[100] = 2192;
        let mut t = Trace::new();
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak { bin: 0, code: FLOOR_CODE });
        let l = FftLabel::new(&f, rate, pk(100, 2192))
            .unwrap()
            .with_table(0, fft_peaks::build(&t, &f, rate));
        let lines = l.body_len();
        assert_eq!(lines, fft_peaks::ROWS + 1);
        // The body lines with a row in `band`: 12 rows each, below the title's 12
        let held = |band: usize| {
            let rows = (band * BAND_ROWS) as i32..((band + 1) * BAND_ROWS) as i32;
            (0..lines as i32)
                .filter(|i| {
                    let top = ROW_TOP + CELL_H * (1 + i);
                    (top..top + CELL_H).any(|y| rows.contains(&y))
                })
                .count()
        };
        let (mut frame, width) = (std::boxed::Box::new(Frame::new()), Cell::new(None));
        let mut formatted = |band: usize, width: &Cell<Option<i32>>| {
            frame.begin(band);
            let n = Cell::new(0);
            draw(&mut frame, Some(&l), 20, width, CountLines(&n));
            n.get()
        };
        let bands: std::vec::Vec<usize> = (0..BANDS).filter(|&b| held(b) > 0).collect();
        assert!(bands.len() > 2 && bands.iter().any(|&b| held(b) < lines), "{bands:?}");
        assert_eq!(formatted(bands[0], &width), lines + held(bands[0]), "the measuring band");
        for band in 0..BANDS {
            assert_eq!(formatted(band, &width), held(band), "band {band}");
        }
    }

    /// The peak table's channel is one that is on: CH1+CH2 with CH1 on, CH2 off and no run yet
    /// reads CH1, not CH2.
    #[test]
    fn table_lane_never_names_a_channel_that_is_off() {
        use scope_core::fft_view::Trace;
        let f = Fft { on: true, source: fft::Source::Both { next_ch2: false }, ..Fft::default() };
        let no_run = [Trace::new(), Trace::new()];
        assert_eq!(FftLabel::table_lane(&f, [true, false], &no_run), 0, "CH2 is off");
        assert_eq!(FftLabel::table_lane(&f, [false, true], &no_run), 1, "CH1 is off");
        assert_eq!(FftLabel::table_lane(&f, [true, true], &no_run), 1, "CH1 has no run");
        assert_eq!(FftLabel::table_lane(&f, [false, false], &no_run), 0, "no channel on");
    }

    /// Every text of the label fits its buffer (`Line`): source x window x timebase x depth x unit,
    /// with extreme peaks and the peak table; the longest text still sits inside the screen (drawn
    /// panel left of the trace-area right edge).
    #[test]
    fn every_label_text_fits_its_buffer() {
        use scope_core::fft_mcu::COLUMNS;
        use scope_core::fft_view::Trace;
        let mut cols = [1292i16; COLUMNS];
        cols[100] = 2192;
        cols[200] = 1792;
        let mut t = Trace::new();
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak { bin: 0, code: FLOOR_CODE });
        let traces = [t.clone(), t];
        let mut longest = 0;
        let mut n = 0;
        let sources = [
            fft::Source::Ch1,
            fft::Source::Ch2,
            fft::Source::Math,
            fft::Source::Both { next_ch2: false },
        ];
        for source in sources {
            for window in [Window::Rect, Window::Hann, Window::FlatTop] {
                for tb in Tb::ALL {
                    for depth in [Depth::K4, Depth::K32] {
                        for dbv in [false, true] {
                            let rate = Acq {
                                tb,
                                depth,
                                ch_on: [true, true],
                                mode: AcqMode::Sample,
                                split: 0,
                                seg_choice: 0,
                                lp: 0,
                            }
                            .derive()
                            .rate_milli_sps();
                            let f = Fft {
                                on: true,
                                window,
                                source,
                                unit: if dbv { Unit::DbV } else { Unit::Db },
                                peaks: true,
                                size: fft::Size::K8,
                                ..Fft::default()
                            };
                            let top = (crate::fft_label::FftLabel::new(&f, rate, pk(1, 1500))
                                .unwrap()
                                .with_lanes(&f, rate, [true, true], [pk(1, 1500), pk(2, 900)]))
                            .with_dbv(
                                &f,
                                [-1000, 1000].map(|off_tenths| LevelScale {
                                    off_tenths,
                                    unit: ProbeUnit::A,
                                }),
                            );
                            for l in
                                [top, top.with_table(0, fft_peaks::build(&traces[0], &f, rate))]
                            {
                                // the drawing's buffers: title `Line`, the rows below `Text24`
                                let (mut title, mut lines) = (Line::new(), [Text24::new(); 10]);
                                l.line1(&mut title).unwrap_or_else(|_| {
                                    panic!("line1 {source:?} {window:?} tb {tb:?}")
                                });
                                if !matches!(l.body, Body::Table(..)) {
                                    for i in 0..l.body_len() {
                                        l.body_line(i, &mut lines[1 + i]).unwrap_or_else(|_| {
                                            panic!("body {i} {source:?} tb {tb:?}")
                                        });
                                    }
                                }
                                l.range(&mut lines[3])
                                    .unwrap_or_else(|_| panic!("range {source:?} tb {tb:?}"));
                                if matches!(l.body, Body::Table(..)) {
                                    for k in 0..l.body_len() {
                                        l.body_line(k, &mut lines[4 + k]).unwrap_or_else(|_| {
                                            panic!("row {k} {source:?} tb {tb:?}")
                                        });
                                    }
                                }
                                // a cut title would end in a partial unit: "/div" is always the end
                                assert!(title.as_str().ends_with("/div"), "{:?}", title.as_str());
                                let rows = lines.iter().map(|t| text_width(t.as_str()));
                                longest = longest.max(rows.max().unwrap());
                                longest = longest.max(text_width(title.as_str()));
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 100);
        // the panel spans RIGHT - w - 1 ..= RIGHT; it stays right of the left screen edge with room
        // for the trace area
        std::println!("longest label text {longest} px");
        assert!(
            RIGHT - longest > KEY_AREA.x0 + 100,
            "label {longest} px too wide for the trace area"
        );
    }

    /// A Math view's title names the Math stream, not CH1 / CH2 (never "FFT CH2" for a kept CH2
    /// option).
    #[test]
    fn math_view_title_names_math() {
        let f = Fft { on: true, source: fft::Source::Math, ..Fft::default() };
        let l = FftLabel::new(&f, 1_000_000, pk(0, FLOOR_CODE)).unwrap();
        let mut a = String::new();
        l.line1(&mut a).unwrap();
        assert!(a.starts_with("FFT Math "), "{a}");
    }

    /// Full-scale sine (amplitude 127 = -0.07 dBFS) on bin 1000 through the fw's view run
    /// (take_run.rs: Run::view(size, win, fold, fpga = true)) -> shown_peak -> FftLabel: the label
    /// / `FFT?` level is dBFS (within 0.2 dB of 0.0) for every window and both sizes (an earlier
    /// version gave ~+84 dB with Hann).
    #[test]
    fn peak_db_full_scale_sine_is_0_dbfs() {
        use scope_core::fft_mcu::{COLUMNS, Fold, M, Run};
        use scope_core::take::{ComputeStep, FftSize};
        use std::boxed::Box;
        use std::vec::Vec;
        for (size, view_size) in [(FftSize::K8, fft::Size::K8), (FftSize::K16, fft::Size::K16)] {
            let n = size.n() as usize;
            let pops: Vec<u16> = (0..n)
                .map(|i| {
                    i16::from(
                        ((core::f64::consts::TAU * 1000.0 * i as f64 / n as f64).sin() * 127.0)
                            .round() as i8,
                    ) as u16
                })
                .collect();
            for win in [Window::Rect, Window::Hann, Window::FlatTop] {
                let mut arena = Box::new([[0i16; 2]; M]);
                let mut r = Run::view(size, win, Fold::default());
                for read in 0..size.reads() {
                    for (i, chunk) in pops.chunks(2048).enumerate() {
                        r.load(read, i * 2048, chunk, &mut arena);
                    }
                    for step in ComputeStep::ALL {
                        r.compute(read, step, &mut arena, &mut [0; COLUMNS]);
                    }
                }
                let sp = r.spectrum();
                assert_eq!((sp.peak_bin, r.peak_dbfs().bin), (1000, 1000), "{size:?} {win:?}");
                let peak = shown_peak(run(r.peak_dbfs(), true));
                let f = Fft { on: true, window: win, size: view_size, ..Fft::default() };
                let l = FftLabel::new(&f, 250_000_000_000, peak).unwrap();
                let Body::Peak(_, Some(level)) = l.body else { panic!("{l:?}") };
                let (hz_milli, db_tenths) = (level.milli_hz, level.tenth_db);
                // peak Hz = bin x fs / N (the label's N is the view's: 16384 at K16)
                assert_eq!(
                    hz_milli,
                    (1000 * 250_000_000_000u64 + n as u64 / 2) / n as u64,
                    "{size:?} peak Hz"
                );
                assert!(
                    db_tenths.abs() <= 2,
                    "{size:?} {win:?} peak {} dB (code {}, FPGA-unit code {})",
                    f64::from(db_tenths) / 10.0,
                    peak.unwrap().code,
                    sp.peak_code
                );
            }
        }
    }

    /// A 1 Vpp sine (0.5 V amplitude = 12.5 codes at 1 V/div, 25 codes at 500 mV/div) through the
    /// fw's view run, Flat top: the dBV label / `FFT?` level is -9.0 +-0.5 dBV at both V/div; probe
    /// 10X reads +20 dB; the table rows take the same offset; dBFS and Linear keep the dBFS level.
    #[test]
    fn peak_db_1vpp_sine_is_minus_9_dbv() {
        use scope_core::fft_mcu::{COLUMNS, Fold, M, Run};
        use scope_core::take::{ComputeStep, FftSize};
        use std::boxed::Box;
        use std::vec::Vec;
        let size = FftSize::K16;
        let n = size.n() as usize;
        // 0.5 V / sqrt 2 = 0.354 Vrms = -9.03 dBV, 20 dB more at the tip of a 10X probe; whole ADC
        // codes round the 12.5-code sine 0.1 dB down
        for (range, amp_codes, shown) in
            [(10u8, 12.5f64, ["-9.1", "10.9"]), (9, 25.0, ["-9.0", "11.0"])]
        {
            let pops: Vec<u16> = (0..n)
                .map(|i| {
                    i16::from(
                        ((core::f64::consts::TAU * 1000.0 * i as f64 / n as f64).sin() * amp_codes)
                            .round() as i8,
                    ) as u16
                })
                .collect();
            let mut arena = Box::new([[0i16; 2]; M]);
            let mut r = Run::view(size, Window::FlatTop, Fold::default());
            for read in 0..size.reads() {
                for (i, chunk) in pops.chunks(2048).enumerate() {
                    r.load(read, i * 2048, chunk, &mut arena);
                }
                for step in ComputeStep::ALL {
                    r.compute(read, step, &mut arena, &mut [0; COLUMNS]);
                }
            }
            let peak = shown_peak(run(r.peak_dbfs(), true));
            let f = Fft {
                on: true,
                window: Window::FlatTop,
                size: fft::Size::K16,
                unit: Unit::DbV,
                ..Fft::default()
            };
            let off = |probe| [LevelScale::of(range, probe); 2];
            let l = FftLabel::new(&f, 250_000_000_000, peak).unwrap();
            let Body::Peak(_, Some(level)) = l.body else { panic!("{l:?}") };
            let dbfs = level.tenth_db;
            for (probe, shift, shown) in [(Probe::X1, 0, shown[0]), (Probe::X10, 200, shown[1])] {
                let d = l.with_dbv(&f, off(probe));
                assert_eq!(d.body, l.body);
                let db = dbfs + d.dbv.unwrap()[0].off_tenths;
                assert_eq!(db - dbfs, level_offset_tenths(range, probe));
                assert!(
                    (db - shift + 90).abs() <= 5,
                    "range {range} {probe:?}: {} dBV",
                    f64::from(db) / 10.0
                );
                let (mut s, mut q) = (String::new(), String::new());
                d.body_line(0, &mut s).unwrap();
                d.query(&mut q, None).unwrap();
                assert!(s.ends_with("dBV"), "{s}");
                let want = std::format!(
                    " peak_db {}{}.{} peak_unit dBV",
                    if db < 0 { "-" } else { "" },
                    db.abs() / 10,
                    db.abs() % 10
                );
                assert!(q.ends_with(&want), "{q} vs {want}");
                assert!(
                    q.ends_with(&std::format!(" peak_db {shown} peak_unit dBV")),
                    "{q} vs {shown}"
                );
                assert!(s.ends_with(&std::format!(" {shown}dBV")), "{s} vs {shown}");
            }
            // dBFS (Unit dB / Linear): unchanged
            let f_db = Fft { unit: Unit::Db, ..f };
            assert_eq!(l.with_dbv(&f_db, off(Probe::X1)), l);
        }
    }

    /// level_offset_tenths: 1 V/div 1X = 11.2 dB, 500 mV/div = 5.2 dB, 10 mV/div = -28.8 dB (20
    /// log10(3.620 x V/div)).
    #[test]
    fn level_offset_follows_vdiv_and_probe() {
        assert_eq!(level_offset_tenths(10, Probe::X1), 112);
        assert_eq!(level_offset_tenths(9, Probe::X1), 112 - 60);
        assert_eq!(level_offset_tenths(4, Probe::X1), 112 - 400);
        assert_eq!(level_offset_tenths(10, Probe::X10), 312);
        assert_eq!(level_offset_tenths(12, Probe::X1), 252);
        assert_eq!(level_offset_tenths(13, Probe::X1), 312);
    }

    /// A finished run whose `view` is None (K16 take, other window / source / N): no peak, "Pk ---"
    /// and `FFT?` `peak_hz - peak_db -`; with the view the peak is the run's dBFS peak.
    #[test]
    fn shown_peak_needs_the_view() {
        let peak = Peak { bin: 1000, code: -3 };
        assert_eq!(shown_peak(run(peak, true)), Some(peak));
        for run in [run(peak, false), None] {
            let f = Fft { on: true, ..Fft::default() };
            let l = FftLabel::new(&f, 250_000_000_000, shown_peak(run)).unwrap();
            assert_eq!(l.body, Body::Peak(Spectrum::Ch1, None));
            assert_eq!(s(|t| l.body_line(0, t)), "Pk ---");
            let mut q = String::new();
            l.query(&mut q, None).unwrap();
            assert!(q.ends_with(" peak_hz - peak_db -"), "{q}");
        }
    }

    fn s(f: impl Fn(&mut Text24) -> core::fmt::Result) -> String {
        let mut t = Text24::new();
        f(&mut t).unwrap();
        String::from(t.as_str())
    }

    /// Hz/div text at three timebases (250 MSa/s, 250 kSa/s, 2.5 MSa/s) x two zooms.
    #[test]
    fn line1_hz_per_div_three_timebases_two_zooms() {
        let cases = [
            (Tb::Ns5, Depth::K4, 0u8, "FFT CH1 Hann 10.4MHz/div"),
            (Tb::Ns5, Depth::K4, 2, "FFT CH1 Hann 2.60MHz/div"),
            (Tb::Ms1, Depth::K4, 0, "FFT CH1 Hann 10.4kHz/div"),
            (Tb::Ms1, Depth::K4, 2, "FFT CH1 Hann 2.60kHz/div"),
            (Tb::Ms1, Depth::K32, 0, "FFT CH1 Hann 104kHz/div"),
            (Tb::Ms1, Depth::K32, 2, "FFT CH1 Hann 26.0kHz/div"),
        ];
        for (tb, depth, zoom, want) in cases {
            let l = lab(tb, depth, zoom, 0, FLOOR_CODE);
            assert_eq!(s(|t| l.line1(t)), want, "tb {tb:?} {depth:?} zoom {zoom}");
        }
    }

    #[test]
    fn line1_names_channel_and_window() {
        let rate = 250_000_000;
        let f =
            Fft { on: true, source: fft::Source::Ch2, window: Window::FlatTop, ..Fft::default() };
        let l = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap();
        assert_eq!(s(|t| l.line1(t)), "FFT CH2 Flat 10.4kHz/div");
        let f = Fft { window: Window::Rect, ..f };
        assert_eq!(
            s(|t| FftLabel::new(&Fft { on: true, ..f }, rate, pk(0, FLOOR_CODE)).unwrap().line1(t)),
            "FFT CH2 Rect 10.4kHz/div"
        );
    }

    #[test]
    fn range_text_start_stop() {
        let l = lab(Tb::Ms1, Depth::K4, 0, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.range(t)), "0-125kHz");
        let l = lab(Tb::Ms1, Depth::K4, 2, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.range(t)), "0-31.3kHz");
        let rate = 250_000_000;
        let f = Fft { on: true, zoom: 2, start_bin: 1024, size: fft::Size::K8, ..Fft::default() };
        let l = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap();
        assert_eq!(s(|t| l.range(t)), "31.3kHz-62.5kHz");
    }

    #[test]
    fn peak_text() {
        // bin 1024 at 250 kSa/s, N 8192 = 31.25 kHz; -64 = one octave of power = -3.0 dB
        let l = lab(Tb::Ms1, Depth::K4, 0, 1024, -64);
        assert_eq!(s(|t| l.body_line(0, t)), "Pk 31.25kHz -3.0dB");
        let l = lab(Tb::Ms1, Depth::K4, 0, 33, 0);
        assert_eq!(s(|t| l.body_line(0, t)), "Pk 1.007kHz 0.0dB");
        let l = lab(Tb::Ms1, Depth::K4, 0, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.body_line(0, t)), "Pk ---");
    }

    #[test]
    fn query_line_prints_the_same_values() {
        let l = lab(Tb::Ms1, Depth::K4, 2, 100, -64);
        assert_eq!(
            {
                let mut q = String::new();
                l.query(&mut q, None).unwrap();
                q
            },
            // peak: bin 100 x 250 kSa/s / 8192 = 3051.758 Hz
            "FFT hz_per_div 2604.167 start_hz 0.000 stop_hz 31250.000 peak_hz 3051.758 peak_db -3.0"
        );
    }

    #[test]
    fn off_has_no_label() {
        assert!(FftLabel::new(&Fft::default(), 250_000_000, pk(5, -10)).is_none());
    }

    fn render(l: Option<&FftLabel>) -> std::boxed::Box<crate::Image> {
        crate::tests::image(|b| {
            b.clear(carbon::GROUND);
            rect(b, KEY_AREA, Code::KEY);
            draw(b, l, ROW_TOP, &Cell::new(None), crate::band_work::Direct);
        })
    }

    fn ink(img: &crate::Image, a: Area) -> usize {
        (a.y0..=a.y1)
            .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get(x as usize, y as usize) == Code::WHITE)
            .count()
    }

    const LABEL_AREA: Area = Area { x0: 150, x1: KEY_AREA.x1 - 1, y0: ROW_TOP, y1: ROW_BOTTOM };
    const RANGE_AREA: Area = Area { x0: RANGE_X, x1: 110, y0: ROW_TOP, y1: ROW_TOP + RANGE_H - 1 };

    #[test]
    fn render_shows_label_and_range_with_fft_on_and_nothing_with_it_off() {
        let l = lab(Tb::Ms1, Depth::K4, 0, 1024, -64);
        let on = render(Some(&l));
        let off = render(None);
        assert!(ink(&on, Area { y1: ROW_TOP + 11, ..LABEL_AREA }) > 40, "line 1 ink");
        assert!(ink(&on, Area { y0: ROW_TOP + 12, ..LABEL_AREA }) > 30, "line 2 ink");
        assert!(ink(&on, RANGE_AREA) > 30, "range ink");
        assert_eq!(ink(&off, LABEL_AREA), 0);
        assert_eq!(ink(&off, RANGE_AREA), 0);
        // nothing of the label outside rows 33..56 on the right and the range row, nothing outside
        // the trace area
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                if on.get(x, y) != off.get(x, y) {
                    let (xi, yi) = (x as i32, y as i32);
                    assert!(KEY_AREA.contains(xi, yi), "ink outside the trace area at {x},{y}");
                    assert!(
                        LABEL_AREA.contains(xi, yi) || RANGE_AREA.contains(xi, yi),
                        "stray pixel {x},{y}"
                    );
                }
            }
        }
        // the M: box and the top bar are untouched
        for y in 0..KEY_AREA.y0 as usize {
            for x in 0..crate::WIDTH {
                assert_eq!(on.get(x, y), off.get(x, y));
            }
        }
    }

    /// The labels of every body kind (one `Pk` line, both spectra, the peak table) in dB and dBV.
    fn bodies() -> std::vec::Vec<(Fft, FftLabel)> {
        use scope_core::fft_mcu::COLUMNS;
        use scope_core::fft_view::Trace;
        let mut cols = [1292i16; COLUMNS];
        cols[100] = 2192;
        let mut t = Trace::new();
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak { bin: 0, code: FLOOR_CODE });
        let rate = Acq {
            tb: Tb::Ms1,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps();
        let mut out = std::vec::Vec::new();
        for unit in [Unit::Db, Unit::DbV] {
            for source in
                [fft::Source::Ch1, fft::Source::Math, fft::Source::Both { next_ch2: false }]
            {
                let f = Fft { on: true, unit, source, size: fft::Size::K8, ..Fft::default() };
                let scale = [LevelScale { off_tenths: -90, unit: ProbeUnit::V }; 2];
                let l = FftLabel::new(&f, rate, pk(100, -64))
                    .unwrap()
                    .with_lanes(&f, rate, [true, true], [pk(100, -64), pk(200, -90)])
                    .with_dbv(&f, scale);
                out.push((f, l));
                out.push((f, l.with_table(0, fft_peaks::build(&t, &f, rate))));
            }
        }
        out
    }

    /// The flag turns the body into the one reason line, in the one-spectrum block of any body kind
    /// (the peak table included), and nothing else: `FFT?` and the title stay as they were.
    #[test]
    fn no_fft_flag_is_one_text_line_and_leaves_the_query() {
        for (f, l) in bodies() {
            let flagged = FftLabel { no_fft: true, ..l };
            let (mut a, mut b) = (String::new(), String::new());
            l.query(&mut a, None).unwrap();
            flagged.query(&mut b, None).unwrap();
            assert_eq!(a, b, "FFT? with the flag set and clear: {f:?}");
            assert_eq!(Block::of_fft(&flagged), Block::Fft, "{f:?}");
            assert_eq!(flagged.body_len(), 1);
            assert_eq!(s(|t| flagged.body_line(0, t)), "No FFT: press RUN/STOP");
            assert_eq!(s(|t| flagged.body_line(0, t)), NO_FFT_TEXT);
            assert_eq!(NO_FFT_TEXT.len(), 22);
            let (mut t1, mut t2) = (Line::new(), Line::new());
            l.line1(&mut t1).unwrap();
            flagged.line1(&mut t2).unwrap();
            assert_eq!(t1.as_str(), t2.as_str());
            // the flag clear keeps the block of its body
            assert_eq!(Block::of_fft(&l) == Block::Fft, matches!(l.body, Body::Peak(..)), "{f:?}");
        }
    }

    /// The text is no wider than the widest title (148 px, the block's width of the one-spectrum
    /// label); the narrowest title (123 px, a Hz/div title of a slow time base) is 8 px narrower
    /// than the text, which widens that block by as much.
    #[test]
    fn no_fft_text_is_no_wider_than_the_widest_title() {
        let mut widest = 0;
        for source in [fft::Source::Ch1, fft::Source::Ch2, fft::Source::Math] {
            for window in [Window::Rect, Window::Hann, Window::FlatTop] {
                for tb in Tb::ALL {
                    for depth in [Depth::K4, Depth::K32] {
                        let rate = Acq {
                            tb,
                            depth,
                            ch_on: [true, true],
                            mode: AcqMode::Sample,
                            split: 0,
                            seg_choice: 0,
                            lp: 0,
                        }
                        .derive()
                        .rate_milli_sps();
                        let f = Fft { on: true, window, source, ..Fft::default() };
                        let l = FftLabel::new(&f, rate, None).unwrap();
                        let mut t = Line::new();
                        l.line1(&mut t).unwrap();
                        widest = widest.max(text_width(t.as_str()));
                    }
                }
            }
        }
        let w = text_width(NO_FFT_TEXT);
        assert_eq!(w, 131);
        assert!(w <= widest, "text {w} px, widest title {widest} px");
    }

    /// Drawn: the flag writes the text in the body line, one line high, for the peak table as for
    /// one `Pk` line (the same pixels), where the table would have drawn its six rows.
    #[test]
    fn no_fft_label_draws_one_line_where_the_table_was() {
        let all = bodies();
        let table = all
            .iter()
            .find(|(f, l)| f.unit == Unit::Db && matches!(l.body, Body::Table(Spectrum::Ch1, _)))
            .unwrap()
            .1;
        let peak = all
            .iter()
            .find(|(f, l)| f.unit == Unit::Db && matches!(l.body, Body::Peak(Spectrum::Ch1, _)))
            .unwrap()
            .1;
        let cleared = render(Some(&peak));
        let text = render(Some(&FftLabel { no_fft: true, ..peak }));
        let text_table = render(Some(&FftLabel { no_fft: true, ..table }));
        let line2 = Area { y0: ROW_TOP + 12, ..LABEL_AREA };
        assert!(ink(&text, Area { x0: 150, ..line2 }) > 60, "the text has ink");
        assert_ne!(ink(&text, line2), ink(&cleared, line2), "not the Pk line");
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                assert_eq!(text.get(x, y), text_table.get(x, y), "{x},{y}");
            }
        }
        // the text stays in the rows of the Pk line
        let below = Area { y0: ROW_BOTTOM + 1, y1: ROW_TOP + 120, ..LABEL_AREA };
        assert_eq!(ink(&text_table, below), 0, "no row below the one line");
    }

    /// Writes the picture renders when HDS_RENDER_DIR is set (PPM; converted to PNG next to it by
    /// the caller).
    #[test]
    fn write_renders_when_asked() {
        let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
        let all = bodies();
        let no_fft = |tb, depth| FftLabel { no_fft: true, ..lab(tb, depth, 0, 1024, -64) };
        let table = all
            .iter()
            .find(|(f, l)| f.unit == Unit::Db && matches!(l.body, Body::Table(Spectrum::Ch1, _)))
            .unwrap()
            .1;
        for (name, l) in [
            ("fft_on", Some(lab(Tb::Ms1, Depth::K4, 0, 1024, -64))),
            ("fft_zoom", Some(lab(Tb::Ms1, Depth::K32, 2, 100, -190))),
            ("fft_off", None),
            ("fft_no_fft_held_4k", Some(no_fft(Tb::Ms1, Depth::K4))),
            ("fft_no_fft_running_roll", Some(no_fft(Tb::S1, Depth::S16K))),
            ("fft_no_fft_peaks_on", Some(FftLabel { no_fft: true, ..table })),
            ("fft_peaks_on", Some(table)),
        ] {
            let main = crate::main_screen::REFERENCE_VIEW;
            let img = crate::tests::image(|b| {
                crate::main_screen::draw(b, &main);
                draw(b, l.as_ref(), ROW_TOP, &Cell::new(None), crate::band_work::Direct);
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
    }

    /// Goldens of the three fft_label number formats, recorded from the code as it stands.
    #[test]
    fn freq_milli_tenths_golden() {
        let f = |v: u64, digits: u32| {
            let mut t = Text24::new();
            freq(&mut t, v, digits).unwrap();
            std::string::String::from(t.as_str())
        };
        assert_eq!(f(0, 3), "0Hz");
        assert_eq!(f(0, 4), "0Hz");
        assert_eq!(f(1, 3), "1.00mHz");
        assert_eq!(f(999, 4), "999.0mHz");
        assert_eq!(f(1_000, 4), "1.000Hz");
        assert_eq!(f(1_000, 3), "1.00Hz");
        assert_eq!(f(12_345, 3), "12.3Hz");
        assert_eq!(f(125_000, 3), "125Hz");
        assert_eq!(f(1_000_000, 4), "1.000kHz");
        assert_eq!(f(2_500_000, 3), "2.50kHz");
        assert_eq!(f(125_000_000, 3), "125kHz");
        assert_eq!(f(1_000_000_000, 4), "1.000MHz");
        assert_eq!(f(62_500_000_000, 3), "62.5MHz");
        assert_eq!(f(109_375_000, 4), "109.4kHz");
        assert_eq!(f(999_960_000, 4), "1.000MHz");
        assert_eq!(f(1_234_567_890_123, 4), "1234.6MHz");
        let m = |v: u64| {
            let mut t = Text24::new();
            milli(&mut t, v).unwrap();
            std::string::String::from(t.as_str())
        };
        assert_eq!(m(0), "0.000");
        assert_eq!(m(7), "0.007");
        assert_eq!(m(999), "0.999");
        assert_eq!(m(1_000), "1.000");
        assert_eq!(m(62_500_000_000), "62500000.000");
        let t10 = |v: i32| {
            let mut t = Text24::new();
            tenths(&mut t, v).unwrap();
            std::string::String::from(t.as_str())
        };
        assert_eq!(t10(0), "0.0");
        assert_eq!(t10(-5), "-0.5");
        assert_eq!(t10(-61), "-6.1");
        assert_eq!(t10(1234), "123.4");
    }

    #[test]
    fn milli_and_tenths_keep_their_format() {
        let mut t = Text24::new();
        milli(&mut t, 1_234_005).unwrap();
        t.write_char(' ').unwrap();
        tenths(&mut t, -61).unwrap();
        t.write_char(' ').unwrap();
        tenths(&mut t, 5).unwrap();
        assert_eq!(t.as_str(), "1234.005 -6.1 0.5");
    }
}
