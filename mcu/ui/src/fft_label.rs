//! FFT labels of the main screen (the FFT range start-stop Hz
//! is shown WITH the timebase readout).
//!
//! With the FFT on: a label at the top right of the trace area (rows 33..56, below the trigger-time marker): line 1
//! "FFT CH<n> <window> <x>Hz/div", line 2 "Pk <f> <dB>dB"; and the shown span "<start>-<stop>" under the `M:` box
//! (the `M:` box itself keeps the time/div: the top bar has no free column, the trigger-position bar starts at col 105).
//! Every number comes from the pure fns of fpgamap::fft (hz_per_div_milli, range_milli_hz, code_db_tenths) of the sample
//! rate, the FFT settings and the marker bin; the console `FFT?` reply (`query`) prints the same values.
use crate::draw::{Area, KEY_AREA, rect, slot_text, text, text_width};
use crate::main_screen::RANGE_H;
use crate::text::{Text24, Text32};

/// The buffer of a label line (the title is up to 26 bytes: "FFT CH1+2 Hann 2.50kHz/div"; Text24 cut its "/div").
type Line = Text32;
use crate::{Code, Frame, palette};
use core::fmt::Write;
use fpgamap::fft::{self, Fft, Window};
use fpgamap::fft_mcu::FLOOR_CODE;
use fpgamap::fft_peaks::{self, PeakTable};

/// Label rows and the right margin inside the trace-area frame.
pub const ROW_TOP: i32 = 33;
pub const ROW_BOTTOM: i32 = 56;
const RIGHT: i32 = KEY_AREA.x1 - 3;
/// Baselines of the two lines (`draw::text`: glyph rows baseline - 8 ..= baseline + 2), 12 rows
/// apart.
const BASE_1: i32 = ROW_TOP + 9;
const BASE_2: i32 = ROW_TOP + 12 + 9;
/// The third line (CH2's peak of a CH1+CH2 view) occupies 57..68 (`Block::FftBoth`).
const BASE_3: i32 = ROW_TOP + 24 + 9;
/// The range text under the `M:` box (cols 52..102; first plot rows below the top bar).
const RANGE_X: i32 = 53;
/// Baseline of the range text below the first row of its box (glyph rows base - 9..=base + 2 lie inside the RANGE_H rows).
const RANGE_BASE_OFF: i32 = 10;

/// The label block at the top right of the trace area (from ROW_TOP down): its kind sets its last row, the one source
/// for the label's background, the cursor readout box dodged below it (cursor::readout_area)
/// and the screen's text rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    /// The span3 Math label, one line (rows 33..44).
    Math,
    /// The FFT label, two lines (rows 33..56).
    Fft,
    /// The FFT label of a CH1+CH2 view with both spectra shown, three lines (rows 33..68).
    FftBoth,
    /// The FFT label with the peak table: title, five peak rows and the THD line, seven lines (rows 33..116).
    FftPeaks,
}

impl Block {
    /// The FFT label's block: three lines with both spectra of a CH1+CH2 view shown, else two.
    pub fn of_fft(l: &FftLabel) -> Block {
        if l.table.is_some() {
            Block::FftPeaks
        } else if l.both {
            Block::FftBoth
        } else {
            Block::Fft
        }
    }

    /// The block of the shown labels: the FFT label (its line count), else the Math label, else none. The menu keeps
    /// Math and the FFT view exclusive (screen::math_label), so the FFT label wins if both were asked for.
    pub fn shown(fft: Option<&FftLabel>, math: bool) -> Option<Block> {
        fft.map(Block::of_fft).or(math.then_some(Block::Math))
    }

    /// The block's last row (inclusive): one 12-row text line per label line below ROW_TOP.
    pub const fn last_row(self) -> i32 {
        match self {
            Block::Math => ROW_TOP + 11,
            Block::Fft => ROW_BOTTOM,
            Block::FftBoth => ROW_BOTTOM + 12,
            Block::FftPeaks => ROW_TOP + 12 * (1 + fft_peaks::ROWS as i32 + 1) - 1,
        }
    }
}

/// The last row of the shown label block (`Block::shown`); None = no label block.
pub fn last_row(fft: Option<&FftLabel>, math: bool) -> Option<i32> {
    Block::shown(fft, math).map(Block::last_row)
}

/// What the labels show, derived once per frame from the FFT settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FftLabel {
    pub ch2: bool,
    /// The view shows the Math stream (the title names it; `ch2` is false).
    pub math: bool,
    pub window: Window,
    /// Frequencies in mHz (fpgamap::fft).
    pub hz_per_div_milli: u64,
    pub start_milli: u64,
    pub stop_milli: u64,
    /// Peak bin frequency in mHz and level in tenths of a dB; None = no bin above the floor.
    pub peak: Option<(u64, i32)>,
    /// CH1+CH2 with both spectra shown: `peak` is CH1's, `peak2` CH2's (one pair per shown spectrum, CH1 first).
    pub both: bool,
    pub peak2: Option<(u64, i32)>,
    /// The Peaks item is on: the top five peaks + THD of the shown spectrum replace the `Pk` lines.
    pub table: Option<PeakTable>,
    /// The Unit is dBV (`with_dbv`): the shown levels are `peak` / `peak2` / the table rows (dBFS) + `off`; the unit text reads dBV.
    pub dbv: bool,
    /// dBV - dBFS in tenths of a dB per channel (`level_offset_tenths`), added at display; 0 in dBFS.
    pub off: [i32; 2],
}

/// The label's peak (bin, dBFS power code) of the last finished shadow FFT run (fw shadow::Shadow::fft_peak: the run's
/// fft_mcu::Run::peak_dbfs and whether its `view` is Some). Only a run of the shown
/// FFT view counts: a run without a view (a K16 take, another window / source / N) has bins of another N, which the
/// label would scale with the view's N. The level is dBFS (0 = 0 dBFS), never the column code Spectrum::peak_code. No
/// run / no view = (0, FLOOR_CODE): FftLabel::new gives no peak ("Pk -", `FFT?` `peak_hz - peak_db -`).
pub fn shown_peak(run: Option<((u16, i16), bool)>) -> (u16, i16) {
    match run {
        Some((peak_dbfs, true)) => peak_dbfs,
        _ => (0, FLOOR_CODE),
    }
}

/// Full-scale sine (128 codes amplitude at 25 codes per div) in rms divs, in tenths of a dB: 20 log10(128 / 25 / sqrt 2) = 11.17 dB.
const FS_RMS_DIV_TENTHS: i32 = 112;
/// 20 log10(1..9) in tenths of a dB (the V/div mantissa is 1, 2 or 5).
const LOG20_TENTHS: [i32; 9] = [0, 60, 95, 120, 140, 156, 169, 181, 191];

/// dBV - dBFS in tenths of a dB of every range at probe 1X: 20 log10 of the full-scale sine's Vrms at the BNC =
/// 20 log10(3.620 divs x V/div) from `fe::VDIV_UV` (uV; 1 uV = -120 dB re 1 V), built at compile time.
const OFFSET_1X_TENTHS: [i16; fpgamap::fe::VDIV_UV.len()] = {
    let mut t = [0i16; fpgamap::fe::VDIV_UV.len()];
    let mut i = 0;
    while i < t.len() {
        let (mut x, mut d) = (fpgamap::fe::VDIV_UV[i], FS_RMS_DIV_TENTHS - 1200);
        while x >= 10 {
            x /= 10;
            d += 200;
        }
        t[i] = (d + LOG20_TENTHS[x as usize - 1]) as i16;
        i += 1;
    }
    t
};

/// dBV - dBFS in tenths of a dB of a channel at `range` (fe::vdiv_uv index) and probe factor `probe` (user::PROBE_FACTOR,
/// a power of ten): `OFFSET_1X_TENTHS` + 20 log10(probe). 1 Vpp (-20.2 dBFS) at 1 V/div, probe 1X: 11.2 - 20.2 = -9.0 dBV.
/// Shared with the FFT CSV (the shown unit).
pub fn level_offset_tenths(range: u8, probe: u16) -> i32 {
    i32::from(OFFSET_1X_TENTHS[usize::from(range).min(OFFSET_1X_TENTHS.len() - 1)])
        + 200 * (i32::from(probe >= 10) + i32::from(probe >= 100) + i32::from(probe >= 1000))
}

/// (frequency mHz, level tenths of a dB) of a peak (bin, dBFS code); None = no bin above the floor.
fn lane_peak(f: &Fft, rate_milli_sps: u64, bin: u16, code: i16) -> Option<(u64, i32)> {
    (code > FLOOR_CODE)
        .then(|| (fft::bin_milli_hz(bin, rate_milli_sps, f.points()), fft::code_db_tenths(code)))
}

impl FftLabel {
    /// None with the FFT off. `rate_milli_sps` = acq::Acq::rate_milli_sps, `peak_bin` / `peak_code` = shown_peak (dBFS).
    pub fn new(f: &Fft, rate_milli_sps: u64, peak_bin: u16, peak_code: i16) -> Option<FftLabel> {
        if !f.on {
            return None;
        }
        let (start_milli, stop_milli) = fft::range_milli_hz(f, rate_milli_sps);
        let peak = lane_peak(f, rate_milli_sps, peak_bin, peak_code);
        Some(FftLabel {
            ch2: matches!(f.source, fft::Source::Ch2),
            math: f.source.is_math(),
            window: f.window,
            hz_per_div_milli: fft::hz_per_div_milli(f, rate_milli_sps),
            start_milli,
            stop_milli,
            peak,
            both: false,
            peak2: None,
            table: None,
            dbv: false,
            off: [0; 2],
        })
    }

    /// A CH1+CH2 view's label from the per-trace peaks (fpgamap::shadow::Shadow::fft_lane_peaks, None = no run of
    /// that trace yet) of the channels that are on: one peak per shown spectrum, CH1 first; the title names the shown
    /// channels. Other views: unchanged.
    pub fn with_lanes(
        mut self,
        f: &Fft,
        rate_milli_sps: u64,
        ch_on: [bool; 2],
        lanes: [Option<(u16, i16)>; 2],
    ) -> FftLabel {
        self.set_lanes(f, rate_milli_sps, ch_on, lanes);
        self
    }

    /// `with_lanes` in place (the fw builds the label in one frame slot: no 128 B moves between the builder steps).
    pub fn set_lanes(
        &mut self,
        f: &Fft,
        rate_milli_sps: u64,
        ch_on: [bool; 2],
        lanes: [Option<(u16, i16)>; 2],
    ) {
        if !f.source.is_both() {
            return;
        }
        let shown = [0, 1].map(|i| if ch_on[i] { lanes[i] } else { None });
        let conv = |l: Option<(u16, i16)>| l.and_then(|(b, c)| lane_peak(f, rate_milli_sps, b, c));
        self.both = shown[0].is_some() && shown[1].is_some();
        self.ch2 = shown[0].is_none() && shown[1].is_some();
        self.peak = if shown[0].is_some() { conv(shown[0]) } else { conv(shown[1]) };
        self.peak2 = if self.both { conv(shown[1]) } else { None };
    }

    /// A dBV view's label: the shown levels (peaks, table rows; added at display) are dBFS + `off` of their channel (`off` =
    /// `level_offset_tenths` per channel); other Units and the Math source (no volt scale) unchanged. Call after `with_lanes`.
    pub fn with_dbv(mut self, f: &Fft, off: [i32; 2]) -> FftLabel {
        if f.dbv {
            self.set_dbv(off);
        }
        self
    }

    /// `with_dbv` in place for a dBV `Fft` (the caller checks `Fft::dbv`).
    pub fn set_dbv(&mut self, off: [i32; 2]) {
        if !self.math {
            self.dbv = true;
            self.off = off;
        }
    }

    /// The trace the peak table reads: CH1's, CH2's only in a CH1+CH2 view with CH1 off or without a run.
    pub fn table_lane(f: &Fft, ch_on: [bool; 2], traces: &[fpgamap::fft_view::Trace; 2]) -> usize {
        usize::from(f.source.is_both() && !(ch_on[0] && traces[0].is_valid()))
    }

    /// The label with the peak table `table` of lane `lane` (`table_lane`): `Block::FftPeaks`; the title names that
    /// channel.
    pub fn with_table(mut self, f: &Fft, lane: usize, table: PeakTable) -> FftLabel {
        self.set_table(f, lane, table);
        self
    }

    /// `with_table` in place.
    #[inline(never)] // cold block (memory.x), with the table drawing
    pub fn set_table(&mut self, f: &Fft, lane: usize, table: PeakTable) {
        if f.source.is_both() {
            self.both = false;
            self.ch2 = lane == 1;
        }
        self.peak2 = None;
        self.table = Some(table);
    }

    /// A change key of everything the label shows (the screen's `Drawn` keeps this instead of the 112 B label): equal labels
    /// give equal keys, different ones differ except for a 2^-64 hash collision.
    pub fn key(&self) -> u64 {
        // the table's key seeds the hash: a label with a table differs from one without (the table key is never 0 but for a collision)
        let mut h = self.table.map_or(0, |t| t.key());
        let mut mix = |x: u64| h = (h ^ x).wrapping_mul(0x9E37_79B1).rotate_left(32); // 64x32 multiply, the rotate is a register swap
        // None = 0; Some sets bit 63 (the mHz bin frequency stays below 2^40, the level's low 24 bits sit above it)
        let pk =
            |p: Option<(u64, i32)>| p.map_or(0, |(f, d)| (f ^ u64::from(d as u32) << 40) | 1 << 63);
        // both channels' offsets: a CH1+CH2 view shows CH2's level (`peak2`) at `off[1]` next to CH1's at `off[0]`
        let off = u32::from(self.off[0] as u16) | u32::from(self.off[1] as u16) << 16;
        let flags = u32::from(self.ch2)
            | u32::from(self.math) << 1
            | u32::from(self.both) << 2
            | (self.window as u32) << 3
            | u32::from(self.dbv) << 6;
        mix(u64::from(flags) << 32 | u64::from(off));
        mix(self.hz_per_div_milli);
        mix(self.start_milli);
        mix(self.stop_milli);
        mix(pk(self.peak));
        mix(pk(self.peak2));
        h
    }

    /// "FFT CH1 Hann 2.50kHz/div"
    pub fn line1<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        let win = match self.window {
            Window::Rect => "Rect",
            Window::Hann => "Hann",
            Window::FlatTop => "Flat",
        };
        // Plain writes, no write!: core::fmt::write sits in slow flash.
        w.write_str(if self.both {
            "FFT CH1+2 "
        } else if self.math {
            "FFT Math "
        } else if self.ch2 {
            "FFT CH2 "
        } else {
            "FFT CH1 "
        })?;
        w.write_str(win)?;
        w.write_char(' ')?;
        freq(w, self.hz_per_div_milli, 3)?;
        w.write_str("/div")
    }

    /// "Pk 1.000kHz -6.0dB" ("Pk -" with no peak)
    pub fn line2<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        pk_line(
            w,
            if self.both { "Pk1 " } else { "Pk " },
            self.peak,
            self.off[usize::from(self.ch2)],
            self.dbv,
        )
    }

    /// "Pk2 1.000kHz -6.0dB": CH2's peak of a CH1+CH2 view with both spectra shown (None otherwise: no third row).
    pub fn line3<W: Write>(&self, w: &mut W) -> Option<core::fmt::Result> {
        self.both.then(|| pk_line(w, "Pk2 ", self.peak2, self.off[1], self.dbv))
    }

    /// Row `n` of the peak table: "1 1.000kHz -6.0dB" ("1 -" = no such peak); None without the table.
    pub fn table_row<W: Write>(&self, n: usize, w: &mut W) -> Option<core::fmt::Result> {
        let t = self.table.as_ref()?;
        // "<n+1> <f> <dB>dB" ("<n+1> -" with no peak): the Pk line without its tag
        let row = t.row(n, self.start_milli, self.stop_milli);
        Some(
            w.write_char((b'1' + n as u8) as char)
                .and_then(|()| w.write_char(' '))
                .and_then(|()| pk_line(w, "", row, self.off[usize::from(self.ch2)], self.dbv)),
        )
    }

    /// "THD 0.35%" ("THD -" = no harmonic in the span or none above the threshold); None without the table.
    pub fn thd_line<W: Write>(&self, w: &mut W) -> Option<core::fmt::Result> {
        let t = self.table.as_ref()?;
        Some(thd_text(w, t.thd_centi()))
    }

    /// "0-125kHz" / "31.2kHz-62.5kHz": the shown start-stop span.
    pub fn range<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        if self.start_milli == 0 {
            w.write_char('0')?;
        } else {
            freq(w, self.start_milli, 3)?;
        }
        w.write_char('-')?;
        freq(w, self.stop_milli, 3)
    }

    /// The console `FFT?` reply body (no line end): "FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz> peak_hz <Hz|-> peak_db <dB|->",
    /// Hz with three decimals (mHz resolution), dB with one.
    pub fn query<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        w.write_str("FFT hz_per_div ")?;
        milli(w, self.hz_per_div_milli)?;
        w.write_str(" start_hz ")?;
        milli(w, self.start_milli)?;
        w.write_str(" stop_hz ")?;
        milli(w, self.stop_milli)?;
        peak_fields(w, "peak", self.peak, self.off[usize::from(self.ch2)])?;
        if self.both {
            peak_fields(w, "peak2", self.peak2, self.off[1])?;
        }
        Ok(())
    }
}

/// " <tag>_hz <Hz> <tag>_db <dB>" of the `FFT?` reply (" <tag>_hz - <tag>_db -" with no peak).
fn peak_fields<W: Write>(
    w: &mut W,
    tag: &str,
    peak: Option<(u64, i32)>,
    off: i32,
) -> core::fmt::Result {
    w.write_str(" ")?;
    w.write_str(tag)?;
    w.write_str("_hz ")?;
    match peak {
        Some((hz, _)) => milli(w, hz)?,
        None => w.write_str("-")?,
    }
    w.write_str(" ")?;
    w.write_str(tag)?;
    w.write_str("_db ")?;
    match peak {
        Some((_, db)) => tenths(w, db + off),
        None => w.write_str("-"),
    }
}

/// "THD 0.35%" (two decimals below 10 %, one below 1000 %); "THD -" = none.
fn thd_text<W: Write>(w: &mut W, centi: Option<u32>) -> core::fmt::Result {
    w.write_str("THD ")?;
    let Some(c) = centi else { return w.write_char('-') };
    if c < 1000 {
        crate::text::fixed(w, false, u64::from(c), 2)?;
    } else {
        crate::text::fixed(w, false, (u64::from(c) + 5) / 10, 1)?;
    }
    w.write_char('%')
}

/// "<tag><f> <dB>dB" ("<tag>-" with no peak).
fn pk_line<W: Write>(
    w: &mut W,
    tag: &str,
    peak: Option<(u64, i32)>,
    off: i32,
    dbv: bool,
) -> core::fmt::Result {
    w.write_str(tag)?;
    let Some((hz, db)) = peak else { return w.write_char('-') };
    freq(w, hz, 4)?;
    w.write_char(' ')?;
    tenths(w, db + off)?;
    w.write_str(if dbv { "dBV" } else { "dB" })
}

/// `v` mHz with `digits` significant digits (truncated) and a lower-case SI prefix on Hz: "2.50kHz", "1.000kHz",
/// "125kHz", "62.5MHz"; 0 -> "0Hz"; below 1 Hz in mHz.
fn freq<W: Write>(w: &mut W, v: u64, digits: u32) -> core::fmt::Result {
    use crate::text::{PREFIX_LOWER, SiStyle, si};
    use fpgamap::numfmt::Cut;
    let cut = Cut { digits: digits as u8, round: false, full_int: Some(3), lo: -1, hi: 2 };
    si(
        w,
        v.min(i64::MAX as u64) as i64,
        -3,
        "Hz",
        &SiStyle { cut, prefix: &PREFIX_LOWER, zero: crate::text::ZeroStyle::Bare },
    )
}

/// mHz as "<Hz>.<3 decimals>".
fn milli<W: Write>(w: &mut W, v: u64) -> core::fmt::Result {
    crate::text::fixed(w, false, v, 3)
}

/// Tenths as "-6.0".
fn tenths<W: Write>(w: &mut W, v: i32) -> core::fmt::Result {
    crate::text::fixed(w, v < 0, u64::from(v.unsigned_abs()), 1)
}

/// The Math label (the Math trace draws on span lane 2, the CH2 box keeps CH2; `amp` = both channels have a current probe): one line
/// "Math <op> <unit>/div scale" at the label rows' first line, top right, in the lane-2 colour (frame code of palette
/// register 10 = the compositor's lane-2 colour, palette_10 0xCA). The FFT label never shows with it (the menu keeps Math
/// and the FFT view exclusive); the cursor readout box stacks below it as below the FFT label.
pub fn draw_math(f: &mut Frame, op: &str, unit: Option<fpgamap::chan_math::Unit>, amp: bool) {
    let Some(u) = unit else { return };
    let bottom = Block::Math.last_row();
    if !f.rows_hit(ROW_TOP, bottom) {
        return;
    }
    let mut a = Text24::new();
    let _ = a.write_str("Math ").and_then(|()| a.write_str(op)).and_then(|()| a.write_char(' '));
    let _ = crate::main_screen::math_scale_text(&mut a, u, amp);
    let w = text_width(a.as_str());
    rect(f, Area { x0: RIGHT - w - 1, x1: RIGHT + 1, y0: ROW_TOP, y1: bottom }, palette::PANEL);
    text(f, a.as_str(), RIGHT - w, BASE_1, MATH_INK);
}

/// The Math label's ink = the lane-2 trace colour (palette register 10, 0xFBE4 at boot).
pub const MATH_INK: Code = palette::ORANGE;

/// Draw the label (top right of the trace area) and the range (under the `M:` box); nothing with the FFT off.
/// `range_top` = the first row of the range box (main_screen::left_stack: RANGE_TOP, or below the cursor readout box).
pub fn draw(f: &mut Frame, l: Option<&FftLabel>, range_top: i32) {
    let Some(l) = l else { return };
    // Each block formats its texts only when the band holds one of its rows (the lines under ROW_TOP..=ROW_BOTTOM,
    // the range box under the `M:` box)
    // a CH1+CH2 view with both spectra shown has a third line (CH2's peak): Block::FftBoth
    let bottom = Block::of_fft(l).last_row();
    if l.table.is_some() {
        if f.rows_hit(ROW_TOP, bottom) {
            draw_table(f, l, bottom);
        }
    } else if f.rows_hit(ROW_TOP, bottom) {
        let (mut a, mut b, mut c) = (Line::new(), Text24::new(), Text24::new());
        let _ = l.line1(&mut a);
        let _ = l.line2(&mut b);
        let third = l.line3(&mut c).is_some();
        let w = text_width(a.as_str()).max(text_width(b.as_str())).max(text_width(c.as_str()));
        rect(f, Area { x0: RIGHT - w - 1, x1: RIGHT + 1, y0: ROW_TOP, y1: bottom }, palette::PANEL);
        // the values end at RIGHT (draw::slot_text)
        slot_text(f, a.as_str(), RIGHT - w, RIGHT, BASE_1, Code::WHITE);
        slot_text(f, b.as_str(), RIGHT - w, RIGHT, BASE_2, Code::WHITE);
        if third {
            slot_text(f, c.as_str(), RIGHT - w, RIGHT, BASE_3, Code::WHITE);
        }
    }
    let range_rows = (range_top, range_top + RANGE_H - 1);
    if f.rows_hit(range_rows.0, range_rows.1) {
        let mut r = Text24::new();
        let _ = l.range(&mut r);
        let rw = text_width(r.as_str());
        rect(
            f,
            Area { x0: RANGE_X - 1, x1: RANGE_X + rw, y0: range_rows.0, y1: range_rows.1 },
            palette::PANEL,
        );
        text(f, r.as_str(), RANGE_X, range_top + RANGE_BASE_OFF, Code::WHITE);
    }
}

/// The table block: the title, one row per peak, the THD line; right-aligned in one panel (`Block::FftPeaks`).
#[inline(never)] // cold block (memory.x): only with the Peaks item On
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn draw_table(f: &mut Frame, l: &FftLabel, bottom: i32) {
    let mut title = Line::new();
    let _ = l.line1(&mut title);
    let mut lines =
        [Text24::new(), Text24::new(), Text24::new(), Text24::new(), Text24::new(), Text24::new()];
    for n in 0..fft_peaks::ROWS {
        let _ = l.table_row(n, &mut lines[n]);
    }
    let _ = l.thd_line(&mut lines[fft_peaks::ROWS]);
    let w = lines
        .iter()
        .map(|t| text_width(t.as_str()))
        .max()
        .unwrap_or(0)
        .max(text_width(title.as_str()));
    rect(f, Area { x0: RIGHT - w - 1, x1: RIGHT + 1, y0: ROW_TOP, y1: bottom }, palette::PANEL);
    slot_text(f, title.as_str(), RIGHT - w, RIGHT, BASE_1, Code::WHITE);
    for (i, t) in lines.iter().enumerate() {
        slot_text(f, t.as_str(), RIGHT - w, RIGHT, BASE_1 + 12 * (1 + i as i32), Code::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpgamap::acq::AcqMode;
    extern crate std;
    use fpgamap::acq::{Acq, Depth};
    use std::string::String;

    fn lab(tb: u8, depth: Depth, zoom: u8, peak_bin: u16, peak_code: i16) -> FftLabel {
        let rate = Acq {
            tb,
            depth,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .rate_milli_sps();
        let f = Fft { on: true, zoom, size: fft::Size::K8, ..Fft::default() };
        FftLabel::new(&f, rate, peak_bin, peak_code).unwrap()
    }

    /// A CH1+CH2 label has one peak per shown spectrum (CH1 first), `FFT?` prints both pairs; one channel off or a
    /// trace without a run: one pair.
    #[test]
    fn both_view_prints_one_pair_per_shown_spectrum() {
        let rate = Acq {
            tb: 16,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .rate_milli_sps();
        let f = Fft { on: true, source: fft::Source::Both { next_ch2: false }, ..Fft::default() };
        let base = FftLabel::new(&f, rate, 0, FLOOR_CODE).unwrap();
        let l = base.with_lanes(&f, rate, [true, true], [Some((100, -64)), Some((200, -128))]);
        let (mut a, mut b, mut c, mut q) =
            (String::new(), String::new(), String::new(), String::new());
        l.line1(&mut a).unwrap();
        l.line2(&mut b).unwrap();
        l.line3(&mut c).unwrap().unwrap();
        l.query(&mut q).unwrap();
        assert!(a.starts_with("FFT CH1+2 "), "{a}");
        assert!(b.starts_with("Pk1 ") && c.starts_with("Pk2 "), "{b} / {c}");
        assert!(l.peak.unwrap().0 < l.peak2.unwrap().0);
        assert!(
            q.contains(" peak_hz ") && q.contains(" peak2_hz ") && !q.contains("peak_hz -"),
            "{q}"
        );
        // CH1 off: CH2's pair is the first and only one; a trace without a run: its channel is not shown
        for (on, lanes) in [
            ([false, true], [Some((100, -64)), Some((200, -128))]),
            ([true, true], [None, Some((200, -128))]),
        ] {
            let l = base.with_lanes(&f, rate, on, lanes);
            let mut q = String::new();
            l.query(&mut q).unwrap();
            assert!(
                l.ch2
                    && !l.both
                    && l.peak == lane_peak(&f, rate, 200, -128)
                    && !q.contains("peak2"),
                "{q}"
            );
            assert!(l.line3(&mut String::new()).is_none());
        }
    }

    /// The Peaks item: the label gets five rows + the THD line (Block::FftPeaks), CH1+CH2 names the table's channel,
    /// "-" rows without a peak; the drawn block covers rows 33..116 and nothing without the item.
    #[test]
    fn peak_table_rows_thd_line_and_block() {
        use fpgamap::fft_mcu::COLUMNS;
        use fpgamap::fft_view::Trace;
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
        t.update(&cols, fpgamap::fft::Mode::Normal, 0, (0, fpgamap::fft_mcu::FLOOR_CODE));
        let traces = [Trace::new(), t];
        let base = FftLabel::new(&f, rate, 0, FLOOR_CODE).unwrap().with_lanes(
            &f,
            rate,
            [true, true],
            [None, None],
        );
        assert!(base.table.is_none());
        // CH1 has no run: the table is CH2's and the title says CH2
        let lane = FftLabel::table_lane(&f, [true, true], &traces);
        assert_eq!(lane, 1);
        let l = base.with_table(&f, lane, fft_peaks::build(&traces[lane], &f, rate));
        assert!(l.ch2 && !l.both && l.table.is_some());
        let mut s = [String::new(), String::new(), String::new(), String::new()];
        l.line1(&mut s[0]).unwrap();
        l.table_row(0, &mut s[1]).unwrap().unwrap();
        l.table_row(2, &mut s[2]).unwrap().unwrap();
        l.thd_line(&mut s[3]).unwrap().unwrap();
        assert!(s[0].starts_with("FFT CH2 "), "{s:?}");
        assert!(s[1].starts_with("1 ") && s[1].ends_with("dB"), "{s:?}");
        assert_eq!(s[2], "3 -", "two peaks only");
        assert_eq!(
            s[3], "THD 11.5%",
            "column 200 = the 2nd harmonic of column 100, 400 codes (18.8 dB) down"
        );
        assert_eq!(Block::of_fft(&l), Block::FftPeaks);
        assert_eq!(Block::FftPeaks.last_row(), ROW_TOP + 7 * 12 - 1);
        // drawn: the panel covers the block rows, the pixel above the block is untouched
        let mut img = std::boxed::Box::new(crate::Image::new());
        img.render(&mut Frame::new(), |f| draw(f, Some(&l), 20));
        let mut bare = std::boxed::Box::new(crate::Image::new());
        bare.render(&mut Frame::new(), |f| draw(f, None, 20));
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

    /// Every text of the label fits its buffer (`Line`): source x window x timebase x depth x unit, with extreme peaks and
    /// the peak table; the longest text still sits inside the screen (drawn panel left of the trace-area right edge).
    #[test]
    fn every_label_text_fits_its_buffer() {
        use fpgamap::acq::TIMEBASES;
        use fpgamap::fft_mcu::COLUMNS;
        use fpgamap::fft_view::Trace;
        let mut cols = [1292i16; COLUMNS];
        cols[100] = 2192;
        cols[200] = 1792;
        let mut t = Trace::new();
        t.update(&cols, fpgamap::fft::Mode::Normal, 0, (0, fpgamap::fft_mcu::FLOOR_CODE));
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
                for tb in 0..TIMEBASES as u8 {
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
                            .rate_milli_sps();
                            let f = Fft {
                                on: true,
                                window,
                                source,
                                dbv,
                                peaks: true,
                                size: fft::Size::K8,
                                ..Fft::default()
                            };
                            let top = (crate::fft_label::FftLabel::new(&f, rate, 1, 1500)
                                .unwrap()
                                .with_lanes(
                                    &f,
                                    rate,
                                    [true, true],
                                    [Some((1, 1500)), Some((2, 900))],
                                ))
                            .with_dbv(&f, [-1000, 1000]);
                            for l in
                                [top, top.with_table(&f, 0, fft_peaks::build(&traces[0], &f, rate))]
                            {
                                let mut lines: [Line; 10] = [Line::new(); 10];
                                l.line1(&mut lines[0]).unwrap_or_else(|_| {
                                    panic!("line1 {source:?} {window:?} tb {tb}")
                                });
                                l.line2(&mut lines[1])
                                    .unwrap_or_else(|_| panic!("line2 {source:?} tb {tb}"));
                                if let Some(r) = l.line3(&mut lines[2]) {
                                    r.unwrap_or_else(|_| panic!("line3 {source:?} tb {tb}"));
                                }
                                l.range(&mut lines[3])
                                    .unwrap_or_else(|_| panic!("range {source:?} tb {tb}"));
                                for k in 0..fft_peaks::ROWS {
                                    if let Some(r) = l.table_row(k, &mut lines[4 + k]) {
                                        r.unwrap_or_else(|_| panic!("row {k} {source:?} tb {tb}"));
                                    }
                                }
                                if let Some(r) = l.thd_line(&mut lines[9]) {
                                    r.unwrap_or_else(|_| panic!("thd {source:?} tb {tb}"));
                                }
                                // a cut title would end in a partial unit: "/div" is always the end
                                assert!(
                                    lines[0].as_str().ends_with("/div"),
                                    "{:?}",
                                    lines[0].as_str()
                                );
                                longest = longest.max(
                                    lines.iter().map(|t| text_width(t.as_str())).max().unwrap(),
                                );
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 100);
        // the panel spans RIGHT - w - 1 ..= RIGHT; it stays right of the left screen edge with room for the trace area
        std::println!("longest label text {longest} px");
        assert!(
            RIGHT - longest > KEY_AREA.x0 + 100,
            "label {longest} px too wide for the trace area"
        );
    }

    /// A Math view's title names the Math stream, not CH1 / CH2 (it was "FFT CH2" for a kept CH2 option).
    #[test]
    fn math_view_title_names_math() {
        let f = Fft { on: true, source: fft::Source::Math, ..Fft::default() };
        let l = FftLabel::new(&f, 1_000_000, 0, FLOOR_CODE).unwrap();
        let mut a = String::new();
        l.line1(&mut a).unwrap();
        assert!(a.starts_with("FFT Math "), "{a}");
    }

    /// Full-scale sine (amplitude 127 = -0.07 dBFS) on bin 1000 through the fw's view run (shadow.rs: Run::view(size,
    /// win, fold, fpga = true)) -> shown_peak -> FftLabel: the label / `FFT?` level is dBFS (within 0.2 dB of 0.0) for
    /// every window and both sizes (an earlier version gave ~+84 dB with Hann).
    #[test]
    fn peak_db_full_scale_sine_is_0_dbfs() {
        use fpgamap::fft_mcu::{Fold, M, Run};
        use fpgamap::take::{FFT_COMPUTE_STEPS, FftSize};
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
                    for step in 0..FFT_COMPUTE_STEPS {
                        r.compute(read, step, &mut arena);
                    }
                }
                let sp = r.spectrum();
                assert_eq!((sp.peak_bin, r.peak_dbfs().0), (1000, 1000), "{size:?} {win:?}");
                let (bin, code) = shown_peak(Some((r.peak_dbfs(), true)));
                let f = Fft { on: true, window: win, size: view_size, ..Fft::default() };
                let l = FftLabel::new(&f, 250_000_000_000, bin, code).unwrap();
                let (hz_milli, db_tenths) = l.peak.expect("peak");
                // peak Hz = bin x fs / N (the label's N is the view's: 16384 at K16)
                assert_eq!(
                    hz_milli,
                    (1000 * 250_000_000_000u64 + n as u64 / 2) / n as u64,
                    "{size:?} peak Hz"
                );
                assert!(
                    db_tenths.abs() <= 2,
                    "{size:?} {win:?} peak {} dB (code {code}, FPGA-unit code {})",
                    f64::from(db_tenths) / 10.0,
                    sp.peak_code
                );
            }
        }
    }

    /// A 1 Vpp sine (0.5 V amplitude = 12.5 codes at 1 V/div, 25 codes at 500 mV/div) through the fw's view run,
    /// Flat top: the dBV label / `FFT?` level is -9.0 +-0.5 dBV at both V/div; probe 10X reads +20 dB; the table rows take
    /// the same offset; dBFS and Linear keep the dBFS level.
    #[test]
    fn peak_db_1vpp_sine_is_minus_9_dbv() {
        use fpgamap::fft_mcu::{Fold, M, Run};
        use fpgamap::take::{FFT_COMPUTE_STEPS, FftSize};
        use std::boxed::Box;
        use std::vec::Vec;
        let size = FftSize::K16;
        let n = size.n() as usize;
        for (range, amp_codes) in [(10u8, 12.5f64), (9, 25.0)] {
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
                for step in 0..FFT_COMPUTE_STEPS {
                    r.compute(read, step, &mut arena);
                }
            }
            let (bin, code) = shown_peak(Some((r.peak_dbfs(), true)));
            let f = Fft {
                on: true,
                window: Window::FlatTop,
                size: fft::Size::K16,
                dbv: true,
                ..Fft::default()
            };
            let off = |probe| [0, 1].map(|_| level_offset_tenths(range, probe));
            let l = FftLabel::new(&f, 250_000_000_000, bin, code).unwrap();
            let dbfs = l.peak.unwrap().1;
            for (probe, shift) in [(1u16, 0), (10, 200)] {
                let d = l.with_dbv(&f, off(probe));
                let db = d.peak.unwrap().1 + d.off[0];
                assert_eq!(db - dbfs, level_offset_tenths(range, probe));
                assert!(
                    (db - shift + 90).abs() <= 5,
                    "range {range} probe {probe}: {} dBV",
                    f64::from(db) / 10.0
                );
                let (mut s, mut q) = (String::new(), String::new());
                d.line2(&mut s).unwrap();
                d.query(&mut q).unwrap();
                assert!(s.ends_with("dBV"), "{s}");
                let want = std::format!(
                    " peak_db {}{}.{}",
                    if db < 0 { "-" } else { "" },
                    db.abs() / 10,
                    db.abs() % 10
                );
                assert!(q.ends_with(&want), "{q} vs {want}");
            }
            // dBFS (Unit dB / Linear): unchanged
            let f_db = Fft { dbv: false, ..f };
            assert_eq!(l.with_dbv(&f_db, off(1)), l);
        }
    }

    /// level_offset_tenths: 1 V/div 1X = 11.2 dB, 500 mV/div = 5.2 dB, 10 mV/div = -28.8 dB (20 log10(3.620 x V/div)).
    #[test]
    fn level_offset_follows_vdiv_and_probe() {
        assert_eq!(level_offset_tenths(10, 1), 112);
        assert_eq!(level_offset_tenths(9, 1), 112 - 60);
        assert_eq!(level_offset_tenths(4, 1), 112 - 400);
        assert_eq!(level_offset_tenths(10, 10), 312);
        assert_eq!(level_offset_tenths(12, 1), 252);
        assert_eq!(level_offset_tenths(13, 1), 312);
    }

    /// A finished run whose `view` is None (K16 take, other window / source / N): no peak, "Pk -" and `FFT?`
    /// `peak_hz - peak_db -`; with the view the peak is the run's dBFS peak.
    #[test]
    fn shown_peak_needs_the_view() {
        let peak_dbfs = (1000u16, -3i16);
        assert_eq!(shown_peak(Some((peak_dbfs, true))), (1000, -3));
        for run in [Some((peak_dbfs, false)), None] {
            let (bin, code) = shown_peak(run);
            let f = Fft { on: true, ..Fft::default() };
            let l = FftLabel::new(&f, 250_000_000_000, bin, code).unwrap();
            assert_eq!(l.peak, None);
            assert_eq!(s(|t| l.line2(t)), "Pk -");
            let mut q = String::new();
            l.query(&mut q).unwrap();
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
            (0u8, Depth::K4, 0u8, "FFT CH1 Hann 10.4MHz/div"),
            (0, Depth::K4, 2, "FFT CH1 Hann 2.60MHz/div"),
            (16, Depth::K4, 0, "FFT CH1 Hann 10.4kHz/div"),
            (16, Depth::K4, 2, "FFT CH1 Hann 2.60kHz/div"),
            (16, Depth::K32, 0, "FFT CH1 Hann 104kHz/div"),
            (16, Depth::K32, 2, "FFT CH1 Hann 26.0kHz/div"),
        ];
        for (tb, depth, zoom, want) in cases {
            let l = lab(tb, depth, zoom, 0, FLOOR_CODE);
            assert_eq!(s(|t| l.line1(t)), want, "tb {tb} {depth:?} zoom {zoom}");
        }
    }

    #[test]
    fn key_follows_what_the_label_shows() {
        let rate = 250_000_000;
        let f = Fft { on: true, ..Fft::default() };
        let a = FftLabel::new(&f, rate, 100, -64).unwrap();
        assert_eq!(a.key(), FftLabel::new(&f, rate, 100, -64).unwrap().key());
        assert_ne!(a.key(), FftLabel::new(&f, rate, 101, -64).unwrap().key()); // peak bin
        assert_ne!(a.key(), FftLabel::new(&f, rate, 100, -65).unwrap().key()); // peak level
        assert_ne!(
            a.key(),
            FftLabel::new(&Fft { window: Window::Rect, ..f }, rate, 100, -64).unwrap().key()
        );
        assert_ne!(
            a.key(),
            FftLabel::new(&Fft { source: fft::Source::Ch2, ..f }, rate, 100, -64).unwrap().key()
        );
        assert_ne!(a.key(), a.with_table(&f, 0, PeakTable::default()).key());
    }

    #[test]
    fn line1_names_channel_and_window() {
        let rate = 250_000_000;
        let f =
            Fft { on: true, source: fft::Source::Ch2, window: Window::FlatTop, ..Fft::default() };
        let l = FftLabel::new(&f, rate, 0, FLOOR_CODE).unwrap();
        assert_eq!(s(|t| l.line1(t)), "FFT CH2 Flat 10.4kHz/div");
        let f = Fft { window: Window::Rect, ..f };
        assert_eq!(
            s(|t| FftLabel::new(&Fft { on: true, ..f }, rate, 0, FLOOR_CODE).unwrap().line1(t)),
            "FFT CH2 Rect 10.4kHz/div"
        );
    }

    #[test]
    fn range_text_start_stop() {
        let l = lab(16, Depth::K4, 0, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.range(t)), "0-125kHz");
        let l = lab(16, Depth::K4, 2, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.range(t)), "0-31.2kHz");
        let rate = 250_000_000;
        let f = Fft { on: true, zoom: 2, start_bin: 1024, size: fft::Size::K8, ..Fft::default() };
        let l = FftLabel::new(&f, rate, 0, FLOOR_CODE).unwrap();
        assert_eq!(s(|t| l.range(t)), "31.2kHz-62.5kHz");
    }

    #[test]
    fn peak_text() {
        // bin 1024 at 250 kSa/s, N 8192 = 31.25 kHz; -64 = one octave of power = -3.0 dB
        let l = lab(16, Depth::K4, 0, 1024, -64);
        assert_eq!(s(|t| l.line2(t)), "Pk 31.25kHz -3.0dB");
        let l = lab(16, Depth::K4, 0, 33, 0);
        assert_eq!(s(|t| l.line2(t)), "Pk 1.007kHz 0.0dB");
        let l = lab(16, Depth::K4, 0, 0, FLOOR_CODE);
        assert_eq!(s(|t| l.line2(t)), "Pk -");
    }

    #[test]
    fn query_line_prints_the_same_values() {
        let l = lab(16, Depth::K4, 2, 100, -64);
        assert_eq!(
            {
                let mut q = String::new();
                l.query(&mut q).unwrap();
                q
            },
            // peak: bin 100 x 250 kSa/s / 8192 = 3051.758 Hz
            "FFT hz_per_div 2604.167 start_hz 0.000 stop_hz 31250.000 peak_hz 3051.758 peak_db -3.0"
        );
    }

    #[test]
    fn off_has_no_label() {
        assert!(FftLabel::new(&Fft::default(), 250_000_000, 5, -10).is_none());
    }

    fn render(l: Option<&FftLabel>) -> std::boxed::Box<crate::Image> {
        crate::tests::image(|b| {
            b.clear(palette::BACKGROUND);
            rect(b, KEY_AREA, Code::KEY);
            draw(b, l, crate::main_screen::RANGE_TOP);
        })
    }

    fn ink(img: &crate::Image, a: Area) -> usize {
        (a.y0..=a.y1)
            .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get(x as usize, y as usize) == Code::WHITE)
            .count()
    }

    const LABEL_AREA: Area = Area { x0: 150, x1: KEY_AREA.x1 - 1, y0: ROW_TOP, y1: ROW_BOTTOM };
    const RANGE_AREA: Area = Area { x0: 50, x1: 150, y0: KEY_AREA.y0 + 1, y1: KEY_AREA.y0 + 13 };

    #[test]
    fn render_shows_label_and_range_with_fft_on_and_nothing_with_it_off() {
        let l = lab(16, Depth::K4, 0, 1024, -64);
        let on = render(Some(&l));
        let off = render(None);
        assert!(ink(&on, Area { y1: ROW_TOP + 11, ..LABEL_AREA }) > 40, "line 1 ink");
        assert!(ink(&on, Area { y0: ROW_TOP + 12, ..LABEL_AREA }) > 30, "line 2 ink");
        assert!(ink(&on, RANGE_AREA) > 30, "range ink");
        assert_eq!(ink(&off, LABEL_AREA), 0);
        assert_eq!(ink(&off, RANGE_AREA), 0);
        // nothing of the label outside rows 33..56 on the right and the range row, nothing outside the trace area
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

    /// Writes the review renders when HDS_RENDER_DIR is set (PPM; converted to PNG next to it by the caller).
    #[test]
    fn write_renders_when_asked() {
        let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
        for (name, l) in [
            ("fft_on", Some(lab(16, Depth::K4, 0, 1024, -64))),
            ("fft_zoom", Some(lab(16, Depth::K32, 2, 100, -190))),
            ("fft_off", None),
        ] {
            let main = crate::main_screen::REFERENCE_VIEW;
            let img = crate::tests::image(|b| {
                crate::main_screen::draw(b, &main);
                draw(b, l.as_ref(), crate::main_screen::RANGE_TOP);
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
        assert_eq!(f(1_234_567_890_123, 4), "1234.5MHz");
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
