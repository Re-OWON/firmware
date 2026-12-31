//! The label of the spectrum view: one panel at the right of the trace area. Its head is what
//! the settings give, "FFT CH<n> <window> <x>Hz/div" and "<n>dB/div"; its body is what the
//! runs measure, "Pk <f> <dB>dB" per spectrum or the peak table. The numbers come from the pure fns
//! of scope_core::fft; the console `FFT?` reply (`query`) prints the same values, and the ends of
//! the shown span.
use crate::cursor::{Kind, Level, Reading, readout_lines};
use crate::draw::{
    Area, CELL_BASE, CELL_H, TEXT_END, label_block, panel, slot_text, text_cell, text_width,
};
use crate::text::{PREFIX_LOWER, SiStyle, Text24, Text32, si};

mod axis;
pub use axis::draw_axis;
pub(crate) use axis::{AXIS_LAST, AXIS_TOP, LEFT_NUMBERS, level_cell};
use axis::{AXIS_NUMBERS, axis_x};
mod notice;
pub use notice::{NO_FFT_TEXT, Notice};

/// The buffer of a line of the label and of the cursor readout on the spectrum (the title is up to
/// 28 bytes: "FFT CH1+2 Hann 15.625MHz/div").
pub(crate) type Line = Text32;
use crate::band_work::BandWork;
use crate::main_screen::TEXT_GAP;
use crate::{Code, Frame, carbon};
use core::fmt::Write;
use scope_core::fft::{self, Fft, Peak, PeakLevel, RunPeak, Window};
use scope_core::fft_mcu::FLOOR_CODE;
use scope_core::fft_peaks::{self, PeakTable, ROWS_OF_TWO};
use scope_core::numfmt::Cut;
use scope_core::user::{Probe, ProbeUnit};

/// First row of the label inside the trace-area frame.
pub const ROW_TOP: i32 = 33;
/// The lines above the body: the title and the level scale.
const HEAD_LINES: usize = 2;
/// First row of the body.
pub const BODY_TOP: i32 = ROW_TOP + CELL_H * HEAD_LINES as i32;
/// The rows (first, last) of the `Pk` lines: the body of a CH1+CH2 view.
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub const PK_ROWS: (i32, i32) = (BODY_TOP, Block::fft(2).last_row());
/// The label block at the right of the trace area: its first row and its lines, `CELL_H` rows each
/// (`draw::text`: glyph rows baseline - 8 ..= baseline + 2). The one source for the label's
/// background, the readout box of the FFT cursors (main_screen::left_texts) and the screen's text
/// rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    first: u8,
    lines: u8,
}

impl Block {
    /// The span3 Math label, the only one of one line.
    pub const MATH: Block = Block { first: ROW_TOP as u8, lines: 1 };
    /// The last row a block below `ROW_TOP` and a readout box reach: an open menu hides the next.
    const LOWEST: i32 = crate::menu::BAR_TOP - 2;

    /// The FFT label at its first place: the head and `body` lines (`FftLabel::body_len`).
    pub const fn fft(body: usize) -> Block {
        Block { first: ROW_TOP as u8, lines: (HEAD_LINES + body) as u8 }
    }

    /// The block with its first row at `first` or at the nearest one from `ROW_TOP` to `LOWEST`.
    pub(crate) fn at(self, first: i32) -> Block {
        let lowest = Block::LOWEST + 1 - CELL_H * i32::from(self.lines);
        Block { first: first.clamp(ROW_TOP, lowest) as u8, ..self }
    }

    /// The block of the shown labels: the FFT label's `fft` (`LabelText::block`), else the Math
    /// label's, else none. The menu keeps Math and the FFT view exclusive (screen::math_label), so
    /// the FFT label wins if both were asked for.
    pub fn shown(fft: Option<Block>, math: bool) -> Option<Block> {
        fft.or(math.then_some(Block::MATH))
    }

    pub const fn first_row(self) -> i32 {
        self.first as i32
    }

    /// The first row of the body.
    pub(crate) const fn body_row(self) -> i32 {
        self.first_row() + CELL_H * HEAD_LINES as i32
    }

    /// The block's last row (inclusive).
    pub const fn last_row(self) -> i32 {
        self.first_row() + CELL_H * self.lines as i32 - 1
    }

    /// The first and the last row of the readout box of the FFT cursors: right below the block; at
    /// `ROW_TOP`, above the block, where it would end below `LOWEST`.
    pub(crate) fn readout_rows(self) -> (i32, i32) {
        let below = self.last_row() + 1 + TEXT_GAP;
        let first = if below + READOUT_ROWS - 1 > Block::LOWEST { ROW_TOP } else { below };
        (first, first + READOUT_ROWS - 1)
    }
}

/// The rows of the readout box of the FFT cursors.
const READOUT_ROWS: i32 = CELL_H * readout_lines(Kind::Freq);
/// First row of a block that has the readout box above it.
pub(crate) const BELOW_READOUT: i32 = ROW_TOP + READOUT_ROWS + TEXT_GAP;
// the largest block at `ROW_TOP` has room for the readout below it
const _: () =
    assert!(ROW_TOP + CELL_H * MAX_LINES as i32 + TEXT_GAP + READOUT_ROWS <= Block::LOWEST);

/// The spectrum the title of the label names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spectrum {
    Ch1,
    Ch2,
    Math,
    /// Both of a CH1+CH2 view.
    Both,
}

impl Spectrum {
    /// The channel whose level offset (`FftLabel::dbv`) applies, of both that of the marker's
    /// spectrum; Math has none.
    const fn channel(self) -> usize {
        match self {
            Spectrum::Ch1 | Spectrum::Math | Spectrum::Both => 0,
            Spectrum::Ch2 => 1,
        }
    }

    /// The colour of its trace; of both that of the first.
    const fn ink(self) -> Code {
        match self {
            Spectrum::Ch1 | Spectrum::Both => carbon::CH1,
            Spectrum::Ch2 => carbon::CH2,
            Spectrum::Math => MATH_INK,
        }
    }
}

/// The lines below the head, with the spectrum they belong to. A peak None = no bin above the
/// floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// One `Pk` line.
    Peak(Spectrum, Option<PeakLevel>),
    /// CH1+CH2 with both spectra shown: one `Pk` line per channel.
    Both([Option<PeakLevel>; 2]),
    /// The Peaks item is on: the top five peaks + THD of the shown spectrum, or with both spectra
    /// shown the top `ROWS_OF_TWO` peaks of each (`PeakTable::join`).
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
        LevelScale {
            off_tenths: fft::level_offset_tenths(range, probe.factor()),
            unit: probe.unit(),
        }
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
    /// The exact frequency of one division in uHz (`fft::micro_hz_per_div`).
    pub micro_hz_per_div: u64,
    /// Divisions from 0 Hz to the left edge of the plot.
    pub first_div: u32,
    /// The ends of the shown spectrum in mHz (`fft::range_milli_hz`).
    pub start_milli: u64,
    pub stop_milli: u64,
    /// The level of the top grid line of the plot, in tenths of a dBFS.
    pub top_tenth_db: i32,
    /// The linear Unit: the rows are no dB steps.
    pub linear: bool,
    pub body: Body,
    /// The Unit is dBV (`set_dbv`): the scale of each channel, applied to the levels of `body` at
    /// display. None = the levels show as dBFS.
    pub dbv: Option<[LevelScale; 2]>,
    /// The one body line says this instead of what the runs measured, and the block is the one line
    /// of a single spectrum. Not a field of `FFT?`.
    pub notice: Option<Notice>,
}

/// The dB of one division at the row gain every dB and dBV view has.
const DB_PER_DIV: u8 = {
    // power codes per division x 3.0103 / 64 dB, rounded
    let codes_milli = ((crate::cursor::PX_PER_DIV as u64) << 16) * 1000 / Fft::DEFAULT.gain as u64;
    ((codes_milli * 30_103 + 320_000_000) / 640_000_000) as u8
};
/// "<n>dB/div" of `DB_PER_DIV`.
const DB_PER_DIV_TEXT: &str = {
    const TEXT: [u8; 8] = {
        assert!(DB_PER_DIV >= 10 && DB_PER_DIV < 100);
        let (tens, ones) = (b'0' + DB_PER_DIV / 10, b'0' + DB_PER_DIV % 10);
        [tens, ones, b'd', b'B', b'/', b'd', b'i', b'v']
    };
    match core::str::from_utf8(&TEXT) {
        Ok(text) => text,
        Err(_) => panic!("ASCII"),
    }
};

/// The label's peak of the last finished take-run FFT run (fpgamap::take_run::TakeRunner::fft_peak:
/// the run's `Run::peak_dbfs` and whether its `view` is Some). Only a run of the shown FFT view
/// counts: a run without a view (another window, source or N) has bins of another N, which the
/// label would scale with the view's N. None = no such run ("Pk ---",
/// `FFT?` `peak_hz - peak_db -`).
pub fn shown_peak(run: Option<RunPeak>) -> Option<Peak> {
    run.and_then(|r| r.of_view.then_some(r.peak))
}

/// `peak` as the label shows it; None = no bin above the floor.
fn peak_level(f: &Fft, rate_milli_sps: u64, peak: Peak) -> Option<PeakLevel> {
    (peak.code > FLOOR_CODE).then(|| PeakLevel {
        milli_hz: peak.milli_hz(rate_milli_sps, f.points()),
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
            micro_hz_per_div: fft::micro_hz_per_div(f, rate_milli_sps),
            first_div: fft::columns(f).first_div(),
            start_milli,
            stop_milli,
            // 0 dBFS stands on the top grid line at the default reference
            top_tenth_db: fft::code_db_tenths(f.ref_code.wrapping_sub(f.default_ref()) as i16),
            linear: f.unit.is_linear(),
            body: Body::Peak(spectrum, peak.and_then(|p| peak_level(f, rate_milli_sps, p))),
            dbv: None,
            notice: None,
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

    /// The peak table `table` of lane `lane` (`fft_peaks::ShownPeaks`): the title names that
    /// channel, or both where both spectra show.
    #[inline(never)] // cold, with the table drawing
    pub fn set_table(&mut self, lane: usize, table: PeakTable) {
        let spectrum = match self.body {
            Body::Peak(Spectrum::Math, _) => Spectrum::Math,
            _ if lane == 1 => Spectrum::Ch2,
            Body::Peak(s, _) | Body::Table(s, _) => s,
            Body::Both(_) => Spectrum::Both,
        };
        self.body = Body::Table(spectrum, table);
    }

    /// The scale of channel `c`'s levels (the index into `dbv`, as `Source::channel` gives it: that
    /// is scope-core's, left as a number there); None = dBFS.
    fn scale(&self, c: usize) -> Option<&LevelScale> {
        self.dbv.as_ref()?.get(c)
    }

    /// "FFT CH1 Hann 2.5kHz/div"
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
                Spectrum::Both => "FFT CH1+2 ",
            },
        })?;
        w.write_str(win)?;
        w.write_char(' ')?;
        exact(w, self.micro_hz_per_div as i64, -6, "Hz")?;
        w.write_str("/div")
    }

    /// The number of lines below the head: the `Pk` line(s), or the peaks of the table and the THD
    /// of one spectrum that has one.
    pub fn body_len(&self) -> usize {
        match self.body {
            _ if self.notice.is_some() => 1,
            Body::Peak(..) => 1,
            Body::Both(_) => 2,
            Body::Table(s, t) => {
                let thd = s != Spectrum::Both && t.thd_centi().is_some();
                usize::from(t.len()) + usize::from(thd)
            }
        }
    }

    /// The ink of line `i` of the label: a row of the peak table and a line of two spectra have the
    /// one of their spectrum.
    fn ink(&self, i: usize) -> Code {
        match &self.body {
            Body::Table(s, t) if i >= HEAD_LINES && self.notice.is_none() => match s {
                Spectrum::Both if t.filled(i - HEAD_LINES) >= Some(ROWS_OF_TWO) => carbon::CH2,
                _ => s.ink(),
            },
            Body::Both(_) if i >= HEAD_LINES && self.notice.is_none() => {
                if i == HEAD_LINES {
                    carbon::CH1
                } else {
                    carbon::CH2
                }
            }
            _ => Code::WHITE,
        }
    }

    /// Line `i` (< `body_len`) below the head. "Pk 1.000kHz -6.0dB" ("Pk ---" with no
    /// peak; "CH1 " / "CH2 " with both spectra shown); of the table "1 1.000kHz -6.0dB" per peak,
    /// then "THD 0.35%". Of two spectra the peaks of CH1, then those of CH2, each from 1 on. The
    /// right column is what follows the last space (`draw`).
    pub fn body_line<W: Write>(&self, i: usize, w: &mut W) -> core::fmt::Result {
        if let Some(notice) = self.notice {
            return w.write_str(notice.text());
        }
        let (tag, peak, channel) = match &self.body {
            Body::Peak(s, p) => ("Pk ", *p, s.channel()),
            Body::Both([p, _]) if i == 0 => ("CH1 ", *p, 0),
            Body::Both([_, p]) => ("CH2 ", *p, 1),
            Body::Table(s, t) => {
                let Some(n) = t.filled(i) else {
                    return t.thd_centi().map_or(Ok(()), |centi| thd_text(w, centi));
                };
                let peak = t.row(n);
                let (number, channel) = match s {
                    Spectrum::Both => (n % ROWS_OF_TWO, n / ROWS_OF_TWO),
                    _ => (n, s.channel()),
                };
                w.write_char((b'1' + number as u8) as char)?;
                w.write_char(' ')?;
                ("", peak, channel)
            }
        };
        pk_line(w, tag, peak, self.scale(channel))
    }

    /// The scale of the vertical axis: that of the marker's spectrum, of two spectra that of the
    /// channel with the higher full-scale level.
    fn axis_scale(&self) -> Option<&LevelScale> {
        let channel = match (&self.body, &self.dbv) {
            (Body::Both(_) | Body::Table(Spectrum::Both, _), Some([a, b])) => {
                usize::from(b.off_tenths > a.off_tenths)
            }
            (Body::Peak(s, _) | Body::Table(s, _), _) => s.channel(),
            (Body::Both(_), None) => 0,
        };
        self.scale(channel)
    }

    /// The level of the plot's top line in whole dB of the shown unit; in dBV the lanes are drawn
    /// that much lower (`scope_core::fft_view::lanes_lower`).
    fn top_db(&self) -> i64 {
        let full_scale = self.axis_scale().map_or(0, |s| fft::dbv_top_tenths(s.off_tenths));
        scope_core::num::div_round(i64::from(self.top_tenth_db + full_scale), 10)
    }

    /// Line 2 of the label: the vertical axis, "10dB/div", "dBV 10dB/div" where the numbers at the
    /// left edge are no dBFS; "Lin 0dB" in the linear Unit: the level of the top line alone.
    pub fn line2(&self, w: &mut Line) -> core::fmt::Result {
        if self.linear {
            w.write_str("Lin ")?;
            return exact(w, self.top_db(), 0, "dB");
        }
        let scale = self.axis_scale();
        if scale.is_some() {
            w.write_str(unit_text(scale))?;
            w.write_char(' ')?;
        }
        w.write_str(DB_PER_DIV_TEXT)
    }

    /// The console `FFT?` reply body (no line end): "FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz>
    /// peak_hz <Hz|-> peak_db <dB|->", Hz with three decimals (mHz resolution), dB with one; in the
    /// dBV Unit each peak ends with " peak_unit <dBV|dBA>", without it the levels are dBFS. The
    /// cursor lines on the spectrum follow, each on the scale of the channel it reads:
    /// " cur_a_hz <Hz> cur_a_db <dB|-> cur_b_hz <Hz> cur_b_db <dB|->", in a CH1+CH2 view each with
    /// " cur_a_ch <1|2>" after its level.
    pub fn query(&self, w: &mut dyn Write, cursors: Option<&[Reading; 2]>) -> core::fmt::Result {
        self.query_view(w)?;
        for (names, r) in [" cur_a_", " cur_b_"].into_iter().zip(cursors.into_iter().flatten()) {
            w.write_str(names)?;
            w.write_str("hz ")?;
            scope_core::text::rounded(w, r.milli_hz, 3, 3)?;
            w.write_str(names)?;
            w.write_str("db ")?;
            db_or_dash(w, r.shown_tenths(), None)?;
            if let Some(c) = r.channel {
                w.write_str(names)?;
                w.write_str(["ch 1", "ch 2"][c.index()])?;
            }
        }
        Ok(())
    }

    /// `query` without the cursor lines.
    fn query_view(&self, w: &mut dyn Write) -> core::fmt::Result {
        w.write_str("FFT hz_per_div ")?;
        scope_core::text::rounded(w, self.micro_hz_per_div as i64, 6, 3)?;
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
                let strongest = t.row(0);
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
pub(crate) fn on_scale(tenth_db: i32, scale: Option<&LevelScale>) -> i32 {
    tenth_db + scale.map_or(0, |s| s.off_tenths)
}

/// What the label and the cursor readout show for a peak or a level that does not exist (the
/// `FFT?` reply: "-").
const NO_VALUE: &str = "---";

/// "THD 0.35%" (two decimals below 10 %, one below 1000 %).
fn thd_text<W: Write>(w: &mut W, c: u32) -> core::fmt::Result {
    w.write_str("THD ")?;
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
    freq_level(w, mhz(p.milli_hz), Level::Db(p.tenth_db), scale)
}

/// "30.00kHz -15.5dB": a frequency and a level on `scale`; "30.00kHz <-84.3dB" = below the floor,
/// "30.00kHz ---" = no level.
pub(crate) fn freq_level<W: Write>(
    w: &mut W,
    milli_hz: i64,
    level: Level,
    scale: Option<&LevelScale>,
) -> core::fmt::Result {
    signed_freq(w, milli_hz, 4)?;
    w.write_char(' ')?;
    let db = match level {
        Level::Unknown => return w.write_str(NO_VALUE),
        Level::BelowFloor => {
            w.write_char('<')?;
            fft::code_db_tenths(fft::TRACE_FLOOR_CODE)
        }
        Level::Db(db) => db,
    };
    tenths(w, on_scale(db, scale))?;
    w.write_str(unit_text(scale))
}

/// `v` x 10^`base_exp` `unit` in full, without a zero at the end of its decimals: "50k", "62.5kHz",
/// "15.625M", "-14dB".
fn exact<W: Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    let digits = crate::text::significant(v.unsigned_abs()).checked_ilog10().map_or(1, |n| n + 1);
    si(w, v, base_exp, unit, &STYLE.with_digits(digits as u8))
}

/// The numbers of the label: rounded, a lower-case SI prefix, 0 as "0Hz".
const STYLE: SiStyle = SiStyle::new(
    Cut { digits: 0, round: true, full_int: Some(3), lo: -1, hi: 2 },
    &PREFIX_LOWER,
    crate::text::ZeroStyle::Bare,
);

/// The largest frequency an i64 holds is far above every sample rate.
fn mhz(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}

/// A frequency or a difference of two, `v` mHz, with `digits` significant digits (rounded):
/// "1.000kHz", "62.50MHz"; below 1 Hz in mHz.
fn signed_freq<W: Write>(w: &mut W, v: i64, digits: u8) -> core::fmt::Result {
    si(w, v, -3, "Hz", &STYLE.with_digits(digits))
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
    let bottom = Block::MATH.last_row();
    if !f.rows_hit(ROW_TOP, bottom) {
        return;
    }
    let mut a = Text24::new();
    let _ = a.write_str("Math ").and_then(|()| a.write_str(op)).and_then(|()| a.write_char(' '));
    let _ = work.format(|| crate::main_screen::math_scale_text(&mut a, u, level));
    label_block(f, (ROW_TOP, bottom), ROW_TOP + CELL_BASE, (&[], &[a.as_str()]), MATH_INK);
}

/// The Math label's ink = the lane-2 trace colour (palette register 10, 0xFBE4 at boot).
pub const MATH_INK: Code = carbon::ORANGE;

/// The most lines of the peak table: the rows of one spectrum and the THD, or the rows of two.
pub(crate) const TABLE_LINES: usize = 2 * ROWS_OF_TWO;
const _: () = assert!(TABLE_LINES == fft_peaks::ROWS + 1);
/// The lines of the largest block.
const MAX_LINES: usize = HEAD_LINES + TABLE_LINES;

/// The label as the bands draw it: its lines and the width of their panel, made when what the label
/// shows changes (`screen::SpectrumTexts`).
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub struct LabelText {
    /// None = no label.
    block: Option<Block>,
    /// The numbers of the frequency axis, then the levels at the left edge; empty while no spectrum
    /// is shown.
    axis: [Line; AXIS_NUMBERS + LEFT_NUMBERS],
    /// The levels at the left edge that hide no peak: the others are left out.
    pub(crate) left: [bool; LEFT_NUMBERS],
    /// The title, the level scale, then the body lines; a line the block does not have is empty.
    lines: [Line; MAX_LINES],
    width: i32,
    /// The colour of each line (`FftLabel::ink`).
    inks: [Code; MAX_LINES],
    /// Where the number of each body line stands at its peak: the first column and the top row of
    /// its cell.
    pub(crate) ranks: [Option<(i32, i32)>; TABLE_LINES],
}

/// The part of the label a change is seen in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelPart {
    /// Every row from `AXIS_TOP` down: the axis, the head, the block or the width of the panel is
    /// another.
    All,
    /// The rows of the body.
    Body,
}

impl LabelText {
    pub fn block(&self) -> Option<Block> {
        self.block
    }

    /// Become the text of `l`; returns the part to draw again, None = nothing. The block keeps its
    /// first row while the axis and the head read the same: only a run changes the rest.
    pub fn set(&mut self, l: Option<&FftLabel>) -> Option<LabelPart> {
        let (mut head, mut body) = (false, false);
        let mut block = None;
        if let Some(l) = l {
            let mut edge = 0;
            for (i, slot) in self.axis.iter_mut().enumerate() {
                let mut number = Line::new();
                if l.notice != Some(Notice::NoFft) {
                    let _ = l.axis_number(i, &mut number);
                }
                match i {
                    0 => edge = axis_x(0, number.as_str()) + text_width(number.as_str()),
                    // no room beside a long number of the left edge
                    1 if axis_x(1, number.as_str()) < edge + TEXT_GAP => number = Line::new(),
                    _ => {}
                }
                head |= renew(slot, number);
            }
            let mut width = 0;
            for (i, slot) in self.lines.iter_mut().enumerate() {
                let mut line = Line::new();
                let _ = match i {
                    0 => l.line1(&mut line),
                    1 => l.line2(&mut line),
                    _ if i - HEAD_LINES < l.body_len() => l.body_line(i - HEAD_LINES, &mut line),
                    _ => Ok(()),
                };
                width = width.max(text_width(line.as_str()));
                let part = if i < HEAD_LINES { &mut head } else { &mut body };
                let ink = l.ink(i);
                *part |= renew(slot, line) | (self.inks[i] != ink);
                self.inks[i] = ink;
            }
            let first = self.block.filter(|_| !head).map_or(ROW_TOP, Block::first_row);
            block = Some(Block::fft(l.body_len()).at(first));
            head |= self.width != width;
            self.width = width;
        }
        head |= self.block != block;
        self.block = block;
        if head { Some(LabelPart::All) } else { body.then_some(LabelPart::Body) }
    }

    /// What `draw` shows of the numbers at the peaks beside the digit, which changes only with the
    /// ink, and which levels stand at the left edge.
    pub(crate) fn numbers(&self) -> impl PartialEq + use<> {
        (self.ranks, self.left, self.inks)
    }

    pub(crate) fn put(&mut self, block: Block) {
        self.block = Some(block);
    }

    /// The places of the box at `block` and of the cursor readout, `readout` columns wide (0 =
    /// none: an empty place).
    pub(crate) fn places(&self, block: Block, readout: i32) -> [Area; 2] {
        let area = |w: i32, (y0, y1)| Area { x0: TEXT_END - w - 1, x1: TEXT_END + 1, y0, y1 };
        let rows = if readout > 0 { block.readout_rows() } else { (0, -1) };
        [area(self.width, (block.first_row(), block.last_row())), area(readout, rows)]
    }
}

/// Put `line` into `slot`; true = it reads otherwise than what was there.
#[inline(never)] // two callers, one of them in a loop: flash
pub(crate) fn renew(slot: &mut Line, line: Line) -> bool {
    let changed = slot.as_str() != line.as_str();
    *slot = line;
    changed
}

/// Draw the label (at the right of the trace area) and the numbers of its table at the peaks;
/// nothing with the FFT off. The head is white, the peak table and the lines of two spectra have
/// the colour of the spectrum they are read from; a number two spectra share is white.
/// In a coloured line the level (the last word) ends at the right edge, the number and the
/// frequency start at the left edge: all digits have one width, so the frequencies stand in one
/// column.
pub fn draw(f: &mut Frame, t: &LabelText) {
    let Some(block) = t.block else { return };
    for (i, rank) in t.ranks.iter().enumerate() {
        let Some((x, top)) = *rank else { continue };
        let line = HEAD_LINES + i;
        let (number, _) = crate::text::split(t.lines[line].as_str(), 1);
        // over that of the other spectrum
        let shared = t.ranks[..i].contains(rank);
        let ink = if shared { Code::WHITE } else { t.inks[line] };
        text_cell(f, number, x, top, ink, Code::BLACK);
    }
    let rows = (block.first_row(), block.last_row());
    if !f.rows_hit(rows.0, rows.1) {
        return;
    }
    let x = TEXT_END - t.width;
    panel(f, rows, (x, TEXT_END));
    for (i, line) in t.lines.iter().map(|l| l.as_str()).enumerate() {
        let ink = t.inks[i];
        // only the lines that name a spectrum by their ink have another one than the head
        let level = match line.rfind(' ') {
            Some(space) if ink != Code::WHITE => space + 1,
            _ => 0,
        };
        let base = rows.0 + CELL_H * i as i32 + CELL_BASE;
        slot_text(f, crate::text::split(line, level), x, TEXT_END, base, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::axis::axis_div;
    use super::*;
    use crate::draw::{Area, KEY_AREA, rect};
    use scope_core::acq::AcqMode;
    use scope_core::fft::Unit;
    use scope_core::fft_mcu;
    use scope_core::timebase::Tb;
    extern crate std;
    use scope_core::acq::{Acq, Depth};
    use std::string::String;

    fn pk(bin: u16, code: i16) -> Option<Peak> {
        Some(Peak { bin, code, fine: 0 })
    }

    fn text_of(l: Option<&FftLabel>) -> LabelText {
        let mut t = LabelText::default();
        t.set(l);
        t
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
        assert!(b.starts_with("CH1 ") && c.starts_with("CH2 "), "{b} / {c}");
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
                        peak_level(&f, rate, Peak { bin: 200, code: -128, fine: 0 })
                    )
                    && !q.contains("peak2"),
                "{q}"
            );
            assert_eq!(l.body_len(), 1);
        }
    }

    /// The Peaks item: the label gets a row per peak + the THD line , CH1+CH2 names
    /// the table's channel; the drawn block ends with the last filled row.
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
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak::NONE);
        let traces = [Trace::new(), t];
        let base = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap().with_lanes(
            &f,
            rate,
            [true, true],
            [None, None],
        );
        assert!(!matches!(base.body, Body::Table(..)));
        // CH1 has no run: the table is CH2's and the title says CH2
        let lane = scope_core::fft_view::first_shown(&traces, &f, [true, true]);
        assert_eq!(lane, 1);
        let l = base.with_table(lane, fft_peaks::build(&traces[lane], &f, rate));
        assert!(matches!(l.body, Body::Table(Spectrum::Ch2, _)));
        let mut s = [String::new(), String::new(), String::new(), String::new()];
        l.line1(&mut s[0]).unwrap();
        l.body_line(0, &mut s[1]).unwrap();
        l.body_line(1, &mut s[2]).unwrap();
        l.body_line(2, &mut s[3]).unwrap();
        assert!(s[0].starts_with("FFT CH2 "), "{s:?}");
        assert!(s[1].starts_with("1 ") && s[1].ends_with("dB"), "{s:?}");
        assert!(s[2].starts_with("2 "), "{s:?}");
        assert_eq!(
            s[3], "THD 11.5%",
            "column 200 = the 2nd harmonic of column 100, 400 codes (18.8 dB) down"
        );
        let last = Block::fft(l.body_len()).last_row();
        assert_eq!(last, ROW_TOP + 5 * 12 - 1, "two of head, two peaks, THD");
        // drawn: the panel covers the block rows, the pixel above the block is untouched
        let mut img = std::boxed::Box::new(crate::Image::new());
        img.render(&mut Frame::new(), |f| draw(f, &text_of(Some(&l))));
        let mut bare = std::boxed::Box::new(crate::Image::new());
        bare.render(&mut Frame::new(), |f| draw(f, &text_of(None)));
        let ink = |y: i32| (160..320).any(|x| img.get(x, y as usize) != bare.get(x, y as usize));
        assert!(ink(ROW_TOP) && ink(last) && !ink(last + 1));
        // THD text tiers
        let mut a = String::new();
        thd_text(&mut a, 35).unwrap();
        let mut b = String::new();
        thd_text(&mut b, 1234).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("THD 0.35%", "THD 12.3%"));
    }

    /// The rows of the table are read as columns: the numbers stand at the left edge of the block,
    /// the levels end at its right edge, whatever the width of a level.
    #[test]
    fn peak_table_rows_stand_in_columns() {
        let rate = 1_638_400_000;
        let f = Fft { on: true, peaks: true, unit: Unit::DbV, ..Fft::default() };
        let mut cols = [1292i16; fft_mcu::COLUMNS];
        [(30, 3000), (100, 2000), (210, 1900)].iter().for_each(|&(c, code)| cols[c] = code);
        let mut t = scope_core::fft_view::Trace::new();
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak::NONE);
        let label = FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap();
        let l = &label.with_table(0, fft_peaks::build(&t, &f, rate));
        assert_eq!(l.body_len(), 3);
        let img = render(Some(l));
        let ink = carbon::CH1;
        let mut title = Line::new();
        l.line1(&mut title).unwrap();
        let left = TEXT_END - text_width(title.as_str());
        for i in 0..l.body_len() {
            let row = s(|t| l.body_line(i, t));
            let (front, level) = row.rsplit_once(' ').unwrap();
            let level_x = TEXT_END - text_width(level);
            let want = crate::tests::image(|b| {
                crate::draw::text(b, front, left, BODY_TOP + CELL_H * i as i32 + CELL_BASE, ink);
                crate::draw::text(b, level, level_x, BODY_TOP + CELL_H * i as i32 + CELL_BASE, ink);
            });
            let top = BODY_TOP + CELL_H * i as i32;
            for (x, y) in (top..top + CELL_H).flat_map(|y| (left..TEXT_END).map(move |x| (x, y))) {
                let inked = |img: &crate::Image| img.get(x as usize, y as usize) == ink;
                assert_eq!(inked(&img), inked(&want), "{row} at {x},{y}");
            }
        }
    }

    /// With two spectra a row is told from one of the other channel by its place and its ink; the
    /// rows of CH2 follow the two peaks of CH1 without a free line.
    #[test]
    fn the_table_of_two_spectra_has_the_rows_of_each_in_its_ink() {
        use scope_core::fft_mcu::COLUMNS;
        use scope_core::fft_view::Trace;
        let rate = 1_638_400_000;
        let source = fft::Source::Both { next_ch2: false };
        let f = Fft { on: true, peaks: true, source, ..Fft::default() };
        let table = |peaks: &[(usize, i16)]| {
            let mut cols = [1292i16; COLUMNS];
            peaks.iter().for_each(|&(c, code)| cols[c] = code);
            let mut t = Trace::new();
            t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak::NONE);
            fft_peaks::build(&t, &f, rate)
        };
        let mut both = table(&[(100, 2000), (200, 1900)]);
        let ch2 = table(&[(40, 1800), (90, 2100), (140, 1700), (190, 1600)]);
        both.join(&ch2);
        // CH2 has the higher full-scale level: the axis of both is its axis
        let dbv = [-138, -78].map(|off_tenths| LevelScale { off_tenths, unit: ProbeUnit::V });
        let label =
            FftLabel { dbv: Some(dbv), ..FftLabel::new(&f, rate, pk(0, FLOOR_CODE)).unwrap() };
        let lanes = [pk(100, -64), pk(90, -64)];
        let without = label.with_lanes(&f, rate, [true, true], lanes);
        let l = without.with_table(0, both);
        assert_eq!(line(|t| l.line2(t)), line(|t| without.line2(t)));
        assert_eq!(line(|t| l.line2(t)), "dBV 10dB/div");
        assert_eq!(levels(&l)[0], Some(-10));
        let mut title = Line::new();
        l.line1(&mut title).unwrap();
        assert!(title.as_str().starts_with("FFT CH1+2 "));
        assert_eq!(l.body_len(), 5);
        let rows: [String; 5] = core::array::from_fn(|i| s(|t| l.body_line(i, t)));
        let one = label.with_table(1, ch2);
        for i in 0..ROWS_OF_TWO {
            assert_eq!(rows[2 + i], s(|t| one.body_line(i, t)), "CH2's row {i}");
        }
        assert!(rows[0].starts_with("1 ") && rows[1].starts_with("2 "), "{rows:?}");
        let img = render(Some(&l));
        for (line, ink) in [Code::WHITE; 2]
            .into_iter()
            .chain([carbon::CH1; 2])
            .chain([carbon::CH2; ROWS_OF_TWO])
            .enumerate()
        {
            let top = ROW_TOP + CELL_H * line as i32;
            for code in [Code::WHITE, carbon::CH1, carbon::CH2] {
                let seen = (top..top + CELL_H).any(|y| {
                    (TEXT_END - 60..TEXT_END).any(|x| img.get(x as usize, y as usize) == code)
                });
                assert_eq!(seen, code == ink, "line {line}, {code:?}");
            }
        }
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
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak::NONE);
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
                                let (mut title, mut lines) = (Line::new(), [Line::new(); 10]);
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
                                l.line2(&mut lines[3])
                                    .unwrap_or_else(|_| panic!("line 2 {source:?} tb {tb:?}"));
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
        // the panel spans TEXT_END - w - 1 ..= TEXT_END + 1; it stays right of the left screen edge
        // with room for the trace area
        std::println!("longest label text {longest} px");
        assert!(
            TEXT_END - longest > KEY_AREA.x0 + 100,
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
        use scope_core::fft_mcu::{Fold, M, Run};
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
                let mut lines = fft_mcu::Lines::EMPTY;
                for read in 0..size.reads() {
                    for (i, chunk) in pops.chunks(2048).enumerate() {
                        r.load(read, i * 2048, chunk, &mut arena);
                    }
                    for step in ComputeStep::ALL {
                        r.compute(read, step, &mut arena, &mut lines);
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
        use scope_core::fft_mcu::{Fold, M, Run};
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
            let mut lines = fft_mcu::Lines::EMPTY;
            for read in 0..size.reads() {
                for (i, chunk) in pops.chunks(2048).enumerate() {
                    r.load(read, i * 2048, chunk, &mut arena);
                }
                for step in ComputeStep::ALL {
                    r.compute(read, step, &mut arena, &mut lines);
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
                assert_eq!(db - dbfs, fft::level_offset_tenths(range, probe.factor()));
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

    /// A finished run whose `view` is None (K16 take, other window / source / N): no peak, "Pk ---"
    /// and `FFT?` `peak_hz - peak_db -`; with the view the peak is the run's dBFS peak.
    #[test]
    fn shown_peak_needs_the_view() {
        let peak = Peak { bin: 1000, code: -3, fine: 0 };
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

    fn line(f: impl Fn(&mut Line) -> core::fmt::Result) -> String {
        let mut t = Line::new();
        f(&mut t).unwrap();
        String::from(t.as_str())
    }

    /// Hz/div text at three timebases (250 MSa/s, 250 kSa/s, 2.5 MSa/s) x two zooms; the HDS2202
    /// samples one channel at 125 MSa/s at the first.
    #[test]
    fn line1_hz_per_div_three_timebases_two_zooms() {
        use fpgamap::regs::{board::HDS2202_LS, image_kind::BOARD_CODE};
        let fastest = if BOARD_CODE == HDS2202_LS {
            ["FFT CH1 Hann 6.25MHz/div", "FFT CH1 Hann 1.25MHz/div"]
        } else {
            ["FFT CH1 Hann 12.5MHz/div", "FFT CH1 Hann 2.5MHz/div"]
        };
        let cases = [
            (Tb::Ns5, Depth::K4, 0u8, fastest[0]),
            (Tb::Ns5, Depth::K4, 2, fastest[1]),
            (Tb::Ms1, Depth::K4, 0, "FFT CH1 Hann 12.5kHz/div"),
            (Tb::Ms1, Depth::K4, 2, "FFT CH1 Hann 2.5kHz/div"),
            (Tb::Ms1, Depth::K32, 0, "FFT CH1 Hann 125kHz/div"),
            (Tb::Ms1, Depth::K32, 2, "FFT CH1 Hann 25kHz/div"),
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
        assert_eq!(s(|t| l.line1(t)), "FFT CH2 Flat 12.5kHz/div");
        let f = Fft { window: Window::Rect, ..f };
        assert_eq!(
            s(|t| FftLabel::new(&Fft { on: true, ..f }, rate, pk(0, FLOOR_CODE)).unwrap().line1(t)),
            "FFT CH2 Rect 12.5kHz/div"
        );
    }

    /// Every number of the axis is the exact frequency of its grid line, the step in the title that
    /// of one division, at every sample rate, zoom
    /// and left edge, at most half the sample rate, in 7 glyphs, 3 pixels or more from the next
    /// one. The number beside that of the left edge is left out only where it has no room.
    #[test]
    fn axis_numbers_are_exact_and_apart() {
        let rates = scope_core::acq::RATE_DIV.iter().filter(|&&div| div != 0);
        let rates = rates.map(|&div| 125_000_000_000 / u64::from(div)).chain([250_000_000_000]);
        let mut n = 0;
        for rate in rates {
            for (zoom, factor) in (0u8..).zip(fft_mcu::ZOOMS) {
                for start_bin in (0..8192).step_by(64) {
                    let size = fft::Size::K16;
                    let f = Fft { on: true, zoom, start_bin, size, ..Fft::default() };
                    let l = FftLabel::new(&f, rate, None).unwrap();
                    let mut end = -TEXT_GAP;
                    let title = line(|t| l.line1(t));
                    let step = title.strip_prefix("FFT CH1 Hann ").unwrap();
                    let step = step.strip_suffix("Hz/div").unwrap();
                    let texts = text_of(Some(&l));
                    let numbers = texts.axis.iter().map(|n| n.as_str());
                    let numbers = numbers.take(AXIS_NUMBERS);
                    let divs = (0..AXIS_NUMBERS).map(|i| l.first_div + axis_div(i));
                    for (i, (text, div)) in numbers.zip(divs).chain([(step, 1)]).enumerate() {
                        if i == 1 && text.is_empty() {
                            let left_out = s(|w| l.axis_number(1, w));
                            assert!(axis_x(1, &left_out) < end + TEXT_GAP, "{left_out}");
                            continue;
                        }
                        let text = if div == 0 { text.trim_end_matches("Hz") } else { text };
                        let at = std::format!("{text} rate {rate} zoom {zoom} start {start_bin}");
                        let digits = text.trim_end_matches(['m', 'k', 'M']);
                        let exp = match &text[digits.len()..] {
                            "m" => 3,
                            "" => 6,
                            "k" => 9,
                            _ => 12,
                        };
                        let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
                        assert!(
                            !part.ends_with('0') && !text.is_empty() && text.len() <= 7,
                            "{at}"
                        );
                        let shown = std::format!("{whole}{part}").parse::<u128>().unwrap()
                            * 10u128.pow(exp - part.len() as u32);
                        // in uHz: divisions x rate in mSa/s x 1000 / (20 x zoom factor)
                        let scale = 20 * u128::from(factor);
                        assert_eq!(
                            shown * scale,
                            u128::from(div) * u128::from(rate) * 1000,
                            "{at}"
                        );
                        if i >= AXIS_NUMBERS {
                            continue; // the step in the title
                        }
                        assert!(2 * shown <= u128::from(rate) * 1000, "{at}");
                        let text = texts.axis[i].as_str();
                        let x = axis_x(i, text);
                        assert!(x - end >= TEXT_GAP, "{at}");
                        end = x + text_width(text);
                        n += 1;
                    }
                }
            }
        }
        assert!(n > 10_000);
    }

    /// A level read off the numbers at the left edge is the one of the tone: a tone's tip is within
    /// a row of its place between them, in dB and at every V/div in dBV.
    #[test]
    fn a_level_is_drawn_within_a_row_of_its_place_on_the_grid() {
        for (unit, range) in
            core::iter::once((Unit::Db, 0)).chain((0..10).map(|range| (Unit::DbV, range)))
        {
            let f = Fft { on: true, ..Fft::default() }.with_unit(unit);
            let mut l = FftLabel::new(&f, 1_000_000_000, None).unwrap();
            let (mut full_scale, mut lower) = (0.0, 0);
            if unit == Unit::DbV {
                l.set_dbv([LevelScale::of(range, Probe::X1); 2]);
                let mut shown = scope_core::setup::Setup::default();
                shown.ch[0].range = range;
                [lower, _] = scope_core::fft_view::lanes_lower(&f, &shown, [1; 2]);
                // 128 codes of amplitude at 25 codes per division
                let volts = 128.0 / 25.0 * f64::from(scope_core::fe::vdiv_uv(range)) / 1e6;
                full_scale = 20.0 * (volts / 2f64.sqrt()).log10();
            }
            let numbers = levels(&l);
            let [first, .., last] = numbers.map(|n| f64::from(n.unwrap()));
            assert_eq!((first - last, first % 10.0), (60.0, 0.0), "V/div {range}");
            for code in -1400..0 {
                let level = full_scale + f64::from(code) * 3.0103 / 64.0;
                // rows count up from the middle line; the first number is on 75, the last row is 99
                let place = (75.0 - (first - level) * 150.0 / (first - last)).min(99.0);
                let row = scope_core::fft_view::row(
                    code + i32::from(fft::ZERO_DBFS_CODE) - i32::from(lower),
                    &f,
                );
                let off = f64::from(row) - place;
                assert!(
                    off.abs() <= 1.0,
                    "{numbers:?}, V/div {range}: {level:.2} is {off:+.2} rows off"
                );
            }
        }
    }

    /// The levels at the left edge from the top down.
    fn levels(l: &FftLabel) -> [Option<i32>; LEFT_NUMBERS] {
        let texts = text_of(Some(l));
        core::array::from_fn(|i| texts.axis[AXIS_NUMBERS + i].as_str().parse().ok())
    }

    /// Without the numbers at the left edge and line 2 a user cannot tell 10 dB/div from 20, dBV
    /// from dBFS, nor where 0 dB is after Up / Down. One Up (21 codes, 0.99 dB) changes the levels
    /// and nothing else.
    #[test]
    fn the_axis_states_db_per_division_the_unit_and_the_levels() {
        let f = Fft { on: true, ..Fft::default() };
        let l = |f: &Fft| FftLabel::new(f, 250_000_000, pk(100, -64)).unwrap();
        // two tones 60 dB apart stand 60 / n divisions apart
        let row = |code| i32::from(scope_core::fft_view::row(code, &f));
        let rows = row(1700) - row(1700 - 1276);
        let per_div = (60 * 25 + rows / 2) / rows;
        assert!((rows * per_div - 60 * 25).abs() <= per_div, "{rows} rows, {per_div} dB/div");
        let from = |top: i32| [1, 3, 5, 7].map(|divs| Some(top - divs * per_div));
        assert_eq!(line(|t| l(&f).line2(t)), std::format!("{per_div}dB/div"));
        assert_eq!(levels(&l(&f)), from(0));
        let up = Fft { ref_code: f.ref_code + 21, ..f };
        assert_eq!(levels(&l(&up)), from(1));
        let level = l(&f).top_tenth_db;
        assert_eq!(FftLabel { top_tenth_db: level, ..l(&up) }, l(&f), "only the level differs");
        let down = Fft { ref_code: f.ref_code - 3 * 21, ..f };
        assert_eq!(levels(&l(&down)), from(-3));
        // dBV: in the unit the peaks read in, from the next 10 dBV above the full-scale level on
        let mut dbv = l(&Fft { unit: Unit::DbV, ..f });
        dbv.set_dbv([LevelScale { off_tenths: -138, unit: ProbeUnit::V }; 2]);
        assert_eq!(line(|t| dbv.line2(t)), std::format!("dBV {per_div}dB/div"));
        assert_eq!(levels(&dbv), from(-10));
        // two spectra at two V/div: from above the higher of the two full-scale levels on
        let mut both = dbv;
        both.body = Body::Both([None; 2]);
        both.dbv =
            Some([-138, -78].map(|off_tenths| LevelScale { off_tenths, unit: ProbeUnit::V }));
        assert_eq!(levels(&both), from(0));
        // linear: the top line is the reference, no dB step
        let lin = f.with_unit(Unit::Linear);
        assert_eq!(line(|t| l(&lin).line2(t)), "Lin 0dB");
        assert_eq!(levels(&l(&lin)), [None; LEFT_NUMBERS]);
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
            "FFT hz_per_div 2500.000 start_hz 0.000 stop_hz 30000.000 peak_hz 3051.758 peak_db -3.0"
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
            draw(b, &text_of(l));
        })
    }

    fn ink(img: &crate::Image, a: Area) -> usize {
        (a.y0..=a.y1)
            .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get(x as usize, y as usize) == Code::WHITE)
            .count()
    }

    const LABEL_AREA: Area =
        Area { x0: 150, x1: KEY_AREA.x1 - 1, y0: ROW_TOP, y1: Block::fft(1).last_row() };

    #[test]
    fn render_shows_three_lines_with_fft_on_and_nothing_with_it_off() {
        let l = lab(Tb::Ms1, Depth::K4, 0, 1024, -64);
        let on = render(Some(&l));
        let off = render(None);
        assert!(ink(&on, Area { y1: ROW_TOP + 11, ..LABEL_AREA }) > 40, "line 1 ink");
        let scale = Area { y0: ROW_TOP + 12, y1: BODY_TOP - 1, ..LABEL_AREA };
        assert!(ink(&on, scale) > 30, "level scale ink");
        assert!(ink(&on, Area { y0: BODY_TOP, ..LABEL_AREA }) > 30, "peak ink");
        assert_eq!(ink(&off, LABEL_AREA), 0);
        // nothing outside the rows of the label, nothing outside the trace area
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                if on.get(x, y) != off.get(x, y) {
                    let (xi, yi) = (x as i32, y as i32);
                    assert!(KEY_AREA.contains(xi, yi), "ink outside the trace area at {x},{y}");
                    assert!(LABEL_AREA.contains(xi, yi), "stray pixel {x},{y}");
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
        t.update(&cols, scope_core::fft::Mode::Normal, 0, Peak::NONE);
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
            let flagged = FftLabel { notice: Some(Notice::NoFft), ..l };
            let (mut a, mut b) = (String::new(), String::new());
            l.query(&mut a, None).unwrap();
            flagged.query(&mut b, None).unwrap();
            assert_eq!(a, b, "FFT? with the flag set and clear: {f:?}");
            assert_eq!(flagged.body_len(), 1);
            assert_eq!(s(|t| flagged.body_line(0, t)), "No FFT: press RUN/STOP");
            assert_eq!(s(|t| flagged.body_line(0, t)), NO_FFT_TEXT);
            assert_eq!(NO_FFT_TEXT.len(), 22);
            let (mut t1, mut t2) = (Line::new(), Line::new());
            l.line1(&mut t1).unwrap();
            flagged.line1(&mut t2).unwrap();
            assert_eq!(t1.as_str(), t2.as_str());
        }
    }

    /// The text is no wider than the widest title, so it stays in the width a one-spectrum label
    /// can have; beside a narrower title it widens the block.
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

    /// A body text wider than the title makes the panel wider, in the rows of the head too: with
    /// only the body marked, the panel would have two widths on the screen.
    #[test]
    fn a_wider_body_redraws_the_head() {
        let mut labels = Tb::ALL.into_iter().map(|tb| lab(tb, Depth::K4, 0, 100, -64));
        let title_px = |l: &FftLabel| text_width(&line(|t| l.line1(t)));
        let l = labels.find(|l| title_px(l) < text_width(NO_FFT_TEXT)).unwrap();
        let mut t = text_of(Some(&l));
        assert_eq!(
            t.set(Some(&FftLabel { notice: Some(Notice::NoFft), ..l })),
            Some(LabelPart::All)
        );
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
        let text = render(Some(&FftLabel { notice: Some(Notice::NoFft), ..peak }));
        let text_table = render(Some(&FftLabel { notice: Some(Notice::NoFft), ..table }));
        let body = Area { y0: BODY_TOP, ..LABEL_AREA };
        assert!(ink(&text, body) > 60, "the text has ink");
        assert_ne!(ink(&text, body), ink(&cleared, body), "not the Pk line");
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                assert_eq!(text.get(x, y), text_table.get(x, y), "{x},{y}");
            }
        }
        // the text stays in the rows of the Pk line
        let below = Area { y0: Block::fft(1).last_row() + 1, y1: ROW_TOP + 120, ..LABEL_AREA };
        assert_eq!(ink(&text_table, below), 0, "no row below the one line");
    }

    /// Writes the picture renders when HDS_RENDER_DIR is set (PPM; converted to PNG next to it by
    /// the caller).
    #[test]
    fn write_renders_when_asked() {
        let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
        let all = bodies();
        let no_fft =
            |tb, depth| FftLabel { notice: Some(Notice::NoFft), ..lab(tb, depth, 0, 1024, -64) };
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
            ("fft_no_fft_peaks_on", Some(FftLabel { notice: Some(Notice::NoFft), ..table })),
            ("fft_peaks_on", Some(table)),
        ] {
            let main = crate::main_screen::REFERENCE_VIEW;
            let img = crate::tests::image(|b| {
                crate::main_screen::draw(b, &main);
                draw(b, &text_of(l.as_ref()));
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
    }

    /// Goldens of the three fft_label number formats, recorded from the code as it stands.
    #[test]
    fn freq_milli_tenths_golden() {
        let f = |v: i64, digits: u8| {
            let mut t = Text24::new();
            signed_freq(&mut t, v, digits).unwrap();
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
