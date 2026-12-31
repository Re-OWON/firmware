//! Cursor measurement: type CH1 Voltage / CH2 Voltage / Time / FFT / None (`Setting::CursorType` 0
//! None, 1 CH1 V, 2 CH2 V, 3 Time, 4 FFT: on the spectrum, `spectrum`); arrow keys move line A,
//! B or both (`Setting::CursorActive` 0 A, 1 B, 2 AB). Readouts: both lines, their difference
//! and, for Time, 1/difference.
//! Lines are MCU overlay pixels in the trace area (no FPGA register carries a cursor coordinate).
//! Up/Down move voltage lines, Left/Right the upright ones, 1 px per press; start positions +-2 div
//! around the centre; the active line is solid, the other dashed (2 on, 2 off).
//! Lines are named "A" / "B" (`colour`: their colour); readouts: ΔT, ΔV, 1/ΔT, on the spectrum Δ.
use crate::band_work::BandWork;
use crate::draw::{
    Area, CELL_BASE, CELL_H, KEY_AREA, TEXT_END, hline, rect, slot_text, text, text_cell,
    text_width, vline,
};
use crate::fft_label::{self, Line};
use crate::menu::{Key, Setting};
use crate::text::{Text24, eng};
use crate::{BAND_ROWS, Code, Frame, carbon};
use core::fmt::Write;
use scope_core::channel::ChannelId;

mod cold;
mod spectrum;
pub(crate) use spectrum::readouts as spectrum_readouts;
pub use spectrum::{Level, Reading, ScaledPeaks};

/// Where a key takes a line on the spectrum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PeakStep {
    Weaker,
    Stronger,
}

/// Screen pixels per division (the FPGA grid, crate::draw::KEY_AREA = 12 x 8 divisions + frame
/// lines).
pub const PX_PER_DIV: i32 = 25;
/// Movable range: inside the trace-area frame lines.
pub const COL_MIN: i32 = KEY_AREA.x0 + 1;
pub const COL_MAX: i32 = KEY_AREA.x1 - 1;
pub const ROW_MIN: i32 = KEY_AREA.y0 + 1;
pub const ROW_MAX: i32 = KEY_AREA.y1 - 1;
/// Screen column of the trigger at horizontal position 0: trace column 150 (fpgamap::window; plot
/// column c = screen column COL_MIN + c). The trigger marker (main_screen `trig_col`) and the time
/// cursors' zero both start here.
pub const TRIG_COL: i32 = COL_MIN + 150;
/// Pen column of the letter at the left end of a voltage line.
const VOLT_LETTER_X: i32 = COL_MIN + 1;
/// Left edge of the texts at the left of the plot: the readout box, the REF info lines and the
/// measurements.
pub const LEFT_TEXT_X: i32 = COL_MIN + 12;
// the letters of the voltage lines, one free pixel round them, end left of every text
const _: () = {
    let face = crate::face::FACE_S;
    let a = (b'A' - face.first) as usize;
    assert!(VOLT_LETTER_X + face.glyphs[a].adv as i32 + 2 <= LEFT_TEXT_X);
    assert!(VOLT_LETTER_X + face.glyphs[a + 1].adv as i32 + 2 <= LEFT_TEXT_X);
};
/// The upright grid line in the middle: the columns left and right of it are not equally many.
const COL_CENTRE: i32 = TRIG_COL;
/// The row in the middle of the plot: the zero of a trace at position 0 and of the Math trace.
pub const ROW_CENTRE: i32 = (ROW_MIN + ROW_MAX) / 2;

/// Column of an X-Y figure `px` pixels right of its centre (CH1, 25 per division), kept inside its
/// box: 200 columns, one per row of the trace area (`docs/developer/38-render.md`).
pub const fn xy_col(px: i32) -> i32 {
    let (first, last) = (ROW_CENTRE - ROW_MAX, ROW_CENTRE - ROW_MIN);
    TRIG_COL
        + if px < first {
            first
        } else if px > last {
            last
        } else {
            px
        }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    None,
    Volt(ChannelId),
    /// The voltage lines of CH1 over an X-Y figure, which has CH1 to the right: upright, at the
    /// columns of the same levels (`Cursors::rows`).
    VoltAcross,
    Time,
    /// On the spectrum the FFT view shows.
    Freq,
}

impl Kind {
    pub fn from_menu(m: &crate::menu::UserSettings) -> Kind {
        match m.get(Setting::CursorType) {
            1 => Kind::Volt(ChannelId::Ch1),
            2 => Kind::Volt(ChannelId::Ch2),
            3 => Kind::Time,
            4 => Kind::Freq,
            _ => Kind::None,
        }
    }

    /// The lines on the picture of `shown`: an X-Y figure has no time, and CH1 to the right.
    pub fn on_picture(m: &crate::menu::UserSettings, shown: &scope_core::setup::Setup) -> Kind {
        match Kind::from_menu(m) {
            Kind::Time if shown.xy => Kind::None,
            Kind::Volt(ChannelId::Ch1) if shown.xy => Kind::VoltAcross,
            kind => kind,
        }
    }

    /// The lines are upright (columns).
    const fn upright(self) -> bool {
        matches!(self, Kind::VoltAcross | Kind::Time | Kind::Freq)
    }

    /// The channel whose voltage the lines measure.
    const fn volt(self) -> Option<ChannelId> {
        match self {
            Kind::Volt(ch) => Some(ch),
            Kind::VoltAcross => Some(ChannelId::Ch1),
            Kind::None | Kind::Time | Kind::Freq => None,
        }
    }

    /// First row of the upright lines and their letters: over an X-Y figure below the markers at
    /// the top edge (`main_chrome::XY_MARKER_ROWS`).
    const fn upright_top(self) -> i32 {
        if matches!(self, Kind::VoltAcross) { fft_label::ROW_TOP } else { ROW_MIN }
    }
}

/// The cursor lines the arrow keys move (`Setting::CursorActive`: 0 A, 1 B, 2 AB).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Active {
    A = 0,
    B = 1,
    Both = 2,
}

impl Active {
    pub fn from_menu(m: &crate::menu::UserSettings) -> Active {
        match m.get(Setting::CursorActive) {
            0 => Active::A,
            1 => Active::B,
            _ => Active::Both,
        }
    }

    /// The indices of the active lines.
    const fn lines(self) -> &'static [usize] {
        match self {
            Active::A => &[0],
            Active::B => &[1],
            Active::Both => &[0, 1],
        }
    }

    /// Line `i` (0 = A, 1 = B) is active.
    const fn has(self, i: usize) -> bool {
        self as usize == i || matches!(self, Active::Both)
    }
}

/// Values the readouts need (the caller derives them from the acquisition setup).
#[derive(Clone, Copy)]
pub struct Scale<'a> {
    /// Timebase in ps per division.
    pub tb_ps: u64,
    /// Screen column of the trigger time (t = 0), not clamped: far off the screen at a large
    /// horizontal position.
    pub trig_col: i64,
    /// V/div in uV and the screen row of the zero level per channel.
    pub vdiv_uv: [u64; 2],
    pub zero_row: [i32; 2],
    /// Per channel: a current probe (the voltage lines read in A, the micro-unit counts are the
    /// same).
    pub amp: [bool; 2],
    /// The readout of the lines on the spectrum (`Kind::Freq`), made in `screen::SpectrumTexts`,
    /// and the inks of A and B (`Reading::ink`); None = other lines, or no spectrum is shown.
    pub spectrum: Option<(&'a [Line; 3], [Code; 2])>,
}

/// Line positions: voltage lines A/B as rows (shared by CH1 and CH2 voltage), time lines a/b as
/// columns, shared by time and FFT.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cursors {
    pub rows: [i32; 2],
    pub cols: [i32; 2],
}

impl Default for Cursors {
    fn default() -> Self {
        let d = 2 * PX_PER_DIV;
        Cursors { rows: [ROW_CENTRE - d, ROW_CENTRE + d], cols: [COL_CENTRE - d, COL_CENTRE + d] }
    }
}

impl Cursors {
    /// Where the lines of `kind` stand: columns if upright, else rows.
    fn places(&self, kind: Kind) -> [i32; 2] {
        match kind {
            Kind::VoltAcross => self.rows.map(|r| xy_col(ROW_CENTRE - r)),
            Kind::Time | Kind::Freq => self.cols,
            Kind::None | Kind::Volt(_) => self.rows,
        }
    }

    /// Line values in base units (Time: ps from the trigger; Volt: uV from the channel's zero
    /// level), A then B.
    pub fn values(&self, kind: Kind, s: &Scale) -> Option<[i64; 2]> {
        let px = i64::from(PX_PER_DIV);
        if kind == Kind::Time {
            return Some(self.cols.map(|c| {
                i64::from(c).saturating_sub(s.trig_col).saturating_mul(s.tb_ps as i64) / px
            }));
        }
        let ch = kind.volt()?.index();
        Some(self.rows.map(|r| i64::from(s.zero_row[ch] - r) * s.vdiv_uv[ch] as i64 / px))
    }
}

/// Readout labels of line A and line B.
const LINE_LABELS: [&str; 2] = ["A:", "B:"];
/// Readout labels of the differences (B - A) and of 1 / time difference: with the delta U+0394 of
/// FACE_S.
const DELTA_T: &str = "\u{394}T:";
const DELTA_V: &str = "\u{394}V:";
const DELTA_A: &str = "\u{394}A:";
/// On the spectrum: the distance in frequency and in level.
const DELTA: &str = "\u{394}:";
const INV_DELTA_T: &str = "1/\u{394}T:";

/// Readout lines: Time "A:", "B:", `DELTA_T`, `INV_DELTA_T`; Volt "A:", "B:", `DELTA_V`; the lines
/// on the spectrum have their own (`spectrum::readouts`). Each label ends with the line's only ':'.
/// Unused lines stay empty.
pub fn readouts(c: &Cursors, kind: Kind, s: &Scale) -> [Text24; 4] {
    let mut out = [Text24::new(), Text24::new(), Text24::new(), Text24::new()];
    let Some([a, b]) = c.values(kind, s) else { return out };
    let d = b - a;
    let (delta, exp, unit) = match kind.volt() {
        None => (DELTA_T, -12, "s"),
        Some(ch) if s.amp[ch.index()] => (DELTA_A, -6, "A"),
        _ => (DELTA_V, -6, "V"),
    };
    let names = [LINE_LABELS[0], LINE_LABELS[1], delta];
    for (i, v) in [a, b, d].into_iter().enumerate() {
        let _ = out[i].write_str(names[i]).and_then(|()| eng(&mut out[i], v, exp, unit));
    }
    if kind == Kind::Time {
        let _ = out[3].write_str(INV_DELTA_T);
        let _ = match d.unsigned_abs() {
            0 => out[3].write_str("-"),
            // 1 / (d ps) = 1e18 / d uHz.
            p => eng(&mut out[3], (1_000_000_000_000_000_000u64 / p) as i64, -6, "Hz"),
        };
    }
    out
}

/// Line colour: a voltage line in its channel's colour (it measures that channel), upright lines
/// (Time, FFT) in `look::CURSOR_TIME`, white: no colour of a trace or of the trigger.
pub fn colour(kind: Kind) -> Code {
    match kind.volt() {
        Some(ChannelId::Ch1) => carbon::CH1,
        Some(ChannelId::Ch2) => carbon::CH2,
        None => crate::look::CURSOR_TIME,
    }
}

const LINE_NAMES: [&str; 2] = ["A", "B"];

/// Rows of a line's end label: a capital letter of the text face (8 rows, no descenders) and one
/// free pixel round it.
const LABEL_ROWS: i32 = 10;

/// Rows each voltage line keeps clear of the readout box: its end label (`LABEL_ROWS` above the
/// line, below it at the top frame) and the free row between them, so the box never crosses a
/// full-width line, active or dashed.
const LINE_CLEAR_ROWS: i32 = LABEL_ROWS + 1;

/// Columns of the end label `name`.
fn label_width(name: &str) -> i32 {
    text_width(name) + 2
}

/// First column of the end label `name` of the upright line at column `p`: right of it, left of it
/// at the right frame.
fn upright_label_x(p: i32, name: &str) -> i32 {
    let w = label_width(name);
    if p + 2 + w > COL_MAX { p - 1 - w } else { p + 2 }
}

/// The cell of the end label `name` of the line of `kind` at `p`: right of the top end of an
/// upright line, above the left end of a voltage line (below it at the top frame).
fn end_label_cell(kind: Kind, p: i32, name: &str) -> Area {
    let (x0, y0) = if kind.upright() {
        (upright_label_x(p, name), kind.upright_top())
    } else {
        (VOLT_LETTER_X, if p - 1 - LABEL_ROWS < ROW_MIN { p + 2 } else { p - 1 - LABEL_ROWS })
    };
    Area { x0, x1: x0 + label_width(name) - 1, y0, y1: y0 + LABEL_ROWS - 1 }
}

/// No end label of the lines of `kind` meets `cell`, nor an upright line in the rows of the labels.
pub(crate) fn clear_of_lines(c: &Cursors, kind: Kind, cell: Area) -> bool {
    kind == Kind::None
        || c.places(kind).into_iter().zip(LINE_NAMES).all(|(p, name)| {
            let mut label = end_label_cell(kind, p, name);
            if kind.upright() {
                (label.x0, label.x1) = (label.x0.min(p), label.x1.max(p));
            }
            !label.meets(cell)
        })
}

/// The end label `name` of a line, black on `cell` in the line's `colour`.
fn end_label(f: &mut Frame, name: &str, cell: Area, colour: Code) {
    rect(f, cell, colour);
    text(f, name, cell.x0 + 1, cell.y1, Code::BLACK);
}

/// First row of the box of the voltage lines where no line is near: it uses the rows above
/// `fft_label::ROW_TOP`, which hold letters only with upright lines and the numbers of the
/// frequency axis.
pub const VOLT_TOP: i32 = ROW_MIN + 2;

/// First and last row of the readout box, from the kind and the lines, no value formatted; None for
/// no cursors. Upright lines: from `fft_label::ROW_TOP` down (above it: their letters), over an X-Y
/// figure below the letters, which start there. Voltage
/// lines: the first of `volt_top` (`VOLT_TOP`, `ROW_TOP` below a frequency axis), right below the
/// upper line and right below the lower one that keeps `LINE_CLEAR_ROWS` clear of both lines;
/// without such a place that is `free` too it stands at `volt_top`, over a line or its letter.
pub fn readout_rows(
    c: &Cursors,
    kind: Kind,
    volt_top: i32,
    free: &dyn Fn((i32, i32)) -> bool,
) -> Option<(i32, i32)> {
    let at = |top: i32| (top, top + 12 * readout_lines(kind) - 1);
    if kind == Kind::None {
        return None;
    }
    if kind.upright() {
        let below_letters = kind.upright_top() + LABEL_ROWS + 1;
        return Some(at(below_letters.max(fft_label::ROW_TOP)));
    }
    let (upper, lower) = (c.rows[0].min(c.rows[1]), c.rows[0].max(c.rows[1]));
    let ends_above = |rows: (i32, i32), line: i32| rows.1 < line - LINE_CLEAR_ROWS;
    let below = |line: i32| at(line + LINE_CLEAR_ROWS + 1);
    let next = if ends_above(below(upper), lower) { below(upper) } else { below(lower) };
    Some(if ends_above(at(volt_top), upper) || !free(next) { at(volt_top) } else { next })
}

/// Where the readout box stands (`main_screen::left_texts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadoutPlace {
    /// First and last row.
    pub rows: (i32, i32),
    /// Its texts end at `TEXT_END`, below the label; else they start at `LEFT_TEXT_X`.
    pub right: bool,
}

/// The readout box with the formatted `lines` (`readouts`) in its `place`, as wide as the widest
/// line.
fn readout_box(lines: &[&str; 4], place: ReadoutPlace) -> Area {
    let w = lines.iter().map(|l| text_width(l)).max().unwrap_or(0);
    let x0 = if place.right { TEXT_END - w } else { LEFT_TEXT_X };
    Area { x0, x1: x0 + w - 1, y0: place.rows.0, y1: place.rows.1 }
}

/// The lines of the box: `spectrum`, else the readout of `make` (kept in `made`).
fn box_lines<'a>(
    spectrum: Option<(&'a [Line; 3], [Code; 2])>,
    made: &'a mut Option<[Text24; 4]>,
    make: impl FnOnce() -> [Text24; 4],
) -> [&'a str; 4] {
    match spectrum {
        Some(([a, b, d], _)) => [a.as_str(), b.as_str(), d.as_str(), ""],
        None => made.insert(make()).each_ref().map(|t| t.as_str()),
    }
}

/// The readout box in its `place` as `draw_stacked` draws it.
#[cfg(test)]
pub(crate) fn readout_area(
    c: &Cursors,
    kind: Kind,
    s: &Scale,
    place: Option<ReadoutPlace>,
) -> Option<Area> {
    let mut made = None;
    let lines = box_lines(s.spectrum, &mut made, || readouts(c, kind, s));
    place.map(|place| readout_box(&lines, place))
}

/// Lines of the readout box: Time A, B, delta, 1/delta; Volt and FFT A, B, delta (what
/// `readouts` fills; none for no cursors).
pub const fn readout_lines(kind: Kind) -> i32 {
    match kind {
        Kind::None => 0,
        Kind::Volt(_) | Kind::VoltAcross | Kind::Freq => 3,
        Kind::Time => 4,
    }
}

/// The active line solid, the inactive one dashed (2 on, 2 off), line ends labelled "A"/"B" (both
/// kinds) in small text at the top (upright) / left (voltage) end, the readout box over the lines
/// in its `place` (`main_screen::left_texts`).
///
/// `focused`: while the CURSOR focus is set the readout box is the selected box, light grey with
/// black text (as the channel box, main_screen); the names of lines on the spectrum keep their inks
/// there, on the fill of the box without the focus.
pub fn draw_stacked(
    f: &mut Frame,
    c: &Cursors,
    kind: Kind,
    (s, work): (&Scale, impl BandWork),
    active: Active,
    focused: bool,
    place: Option<ReadoutPlace>,
) {
    if kind == Kind::None {
        return;
    }
    let code = colour(kind);
    let upright = kind.upright();
    let (lo, hi) = if upright { (kind.upright_top(), ROW_MAX) } else { (COL_MIN, COL_MAX) };
    for (i, p) in c.places(kind).into_iter().enumerate() {
        if active.has(i) {
            if upright { vline(f, p, lo, hi, code) } else { hline(f, lo, hi, p, code) }
        } else {
            dashed(f, upright, p, (lo, hi), code);
        }
        let name = LINE_NAMES[i];
        end_label(f, name, end_label_cell(kind, p, name), code);
    }
    let Some(place) = place else { return };
    if !f.rows_hit(place.rows.0, place.rows.1) {
        return;
    }
    let (fill, ink) =
        if focused { (crate::look::SELECT_FILL, Code::BLACK) } else { (carbon::SURFACE, code) };
    let mut made = None;
    let lines = box_lines(s.spectrum, &mut made, || work.format(|| readouts(c, kind, s)));
    let area = readout_box(&lines, place);
    rect(f, area, fill);
    for (i, line) in lines.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
        // the label at the box's left edge, the value ends at its right edge
        let label_len = line.bytes().position(|b| b == b':').map_or(0, |colon| colon + 1);
        let base = area.y0 + CELL_H * i as i32 + CELL_BASE;
        let parts = crate::text::split(line, label_len);
        let own = s.spectrum.and_then(|(_, inks)| inks.get(i).copied());
        let line_ink = own.filter(|_| !focused).unwrap_or(ink);
        slot_text(f, parts, area.x0, area.x1 + 1, base, line_ink);
        if let Some(own) = own {
            text_cell(f, parts.0, area.x0, base - CELL_BASE, own, carbon::SURFACE);
        }
    }
}

/// The inactive line at `p` (a column if `upright`, else a row) over `lo..=hi`: 2 pixels on, 2 off,
/// only where it meets the band (the pattern is by absolute position).
fn dashed(f: &mut Frame, upright: bool, p: i32, (lo, hi): (i32, i32), code: Code) {
    let (lo, hi) = if upright {
        let top = f.y0() as i32;
        (lo.max(top), hi.min(top + BAND_ROWS as i32 - 1))
    } else if f.rows_hit(p, p) {
        (lo, hi)
    } else {
        return;
    };
    for q in (lo..=hi).filter(|&q| q & 3 < 2) {
        if upright {
            f.set(p as usize, q as usize, code);
        } else {
            f.set(q as usize, p as usize, code);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::band_work::Direct;
    use crate::text::write_dec;
    use embedded_graphics::prelude::Point;
    extern crate std;
    use std::string::String;

    const CH1_V: Kind = Kind::Volt(ChannelId::Ch1);
    const CH2_V: Kind = Kind::Volt(ChannelId::Ch2);

    fn s(v: i64, exp: i32, unit: &str) -> String {
        let mut t = Text24::new();
        eng(&mut t, v, exp, unit).unwrap();
        String::from(t.as_str())
    }

    /// Edge values of the differential tests (main_screen `trig_time_col`): 0, +-1, 10^k and 10^k
    /// +-1 for k = 0..=18, the i64 extremes.
    pub(crate) fn edge_values() -> std::vec::Vec<i64> {
        let mut vs = std::vec![0, i64::MIN, i64::MAX];
        for k in 0..=18u32 {
            let p = 10i64.pow(k);
            for v in [p - 1, p, p + 1] {
                vs.extend([v, -v]);
            }
        }
        vs
    }

    #[test]
    fn write_dec_pads_to_the_width() {
        let mut t = Text24::new();
        write_dec(&mut t, 0, 0).unwrap();
        write_dec(&mut t, 7, 3).unwrap();
        write_dec(&mut t, u64::MAX, 2).unwrap();
        assert_eq!(t.as_str(), "000718446744073709551615");
    }

    /// The rows of the readout box where nothing else takes them.
    fn rows(c: &Cursors, kind: Kind) -> Option<ReadoutPlace> {
        readout_rows(c, kind, VOLT_TOP, &|_| true).map(|rows| ReadoutPlace { rows, right: false })
    }

    #[test]
    fn eng_format() {
        assert_eq!(s(1_500_000, -12, "s"), "1.500μs");
        assert_eq!(s(-2_000_000_000, -12, "s"), "-2.000ms");
        assert_eq!(s(40_000, -12, "s"), "40.00ns");
        assert_eq!(s(999, -12, "s"), "999.0ps");
        assert_eq!(s(1_000_000, -6, "V"), "1.000V");
        assert_eq!(s(12_345_678, -6, "V"), "12.34V");
        assert_eq!(s(500_000, -3, "Hz"), "500.0Hz");
        assert_eq!(s(1_000_000_000_000, -3, "Hz"), "1.000GHz");
        assert_eq!(s(0, -6, "V"), "0V");
        assert_eq!(s(i64::MIN + 1, -12, "s"), "-9.223Ms");
    }

    #[test]
    fn keys_move_the_active_lines_and_ab_keeps_the_distance() {
        let mut c = Cursors::default();
        let d0 = c.rows[1] - c.rows[0];
        assert!(c.key_repeat(CH1_V, Active::A, Key::Up, 0));
        assert_eq!(c.rows[0], Cursors::default().rows[0] - 1);
        assert!(
            !c.key_repeat(CH1_V, Active::A, Key::Left, 0),
            "time keys do not move voltage lines"
        );
        assert!(!c.key_repeat(Kind::None, Active::Both, Key::Up, 0));
        assert!(c.key_repeat(Kind::Time, Active::B, Key::Right, 0));
        assert_eq!(c.cols[1], Cursors::default().cols[1] + 1);
        assert_eq!(c.cols[0], Cursors::default().cols[0], "line B active: line A stays");
        let mut b = Cursors::default();
        assert!(b.key_repeat(CH1_V, Active::B, Key::Up, 0));
        assert_eq!(
            b.rows,
            [Cursors::default().rows[0], Cursors::default().rows[1] - 1],
            "line B active: line A stays"
        );
        // AB: both move until the first one hits the frame, then nothing moves.
        let mut moves = 0;
        while c.key_repeat(CH2_V, Active::Both, Key::Down, 0) {
            moves += 1;
        }
        assert_eq!(c.rows[1], ROW_MAX);
        assert_eq!(c.rows[1] - c.rows[0], d0 + 1);
        assert!(moves > 0);
    }

    #[test]
    fn volt_readouts_of_a_current_probe_are_amperes() {
        let c = Cursors::default();
        let scale = Scale {
            tb_ps: 1,
            trig_col: i64::from(COL_CENTRE),
            vdiv_uv: [1_000_000, 500_000],
            zero_row: [ROW_CENTRE, ROW_CENTRE],
            amp: [false, true],
            spectrum: None,
        };
        let v = readouts(&c, CH2_V, &scale);
        let v: std::vec::Vec<&str> = v.iter().map(|t| t.as_str()).collect();
        let delta = "\u{394}A:-2.000A";
        assert_eq!(v[2], delta);
        assert!(v[0].ends_with('A') && v[1].ends_with('A'), "{v:?}");
        let v0 = readouts(&c, CH1_V, &scale);
        assert!(v0[0].as_str().ends_with('V'), "CH1 keeps V");
    }

    #[test]
    fn readouts_from_the_scale() {
        let c = Cursors::default();
        let scale = Scale {
            tb_ps: 1_000_000_000,
            trig_col: crate::main_screen::trig_col(0, 1_000_000_000),
            vdiv_uv: [1_000_000, 500_000],
            zero_row: [ROW_CENTRE, ROW_CENTRE],
            amp: [false; 2],
            spectrum: None,
        };
        let r = readouts(&c, Kind::Time, &scale);
        let r: std::vec::Vec<&str> = r.iter().map(|t| t.as_str()).collect();
        let time = ["A:-2.000ms", "B:2.000ms", "\u{394}T:4.000ms", "1/\u{394}T:250.0Hz"];
        assert_eq!(r, time);
        let v = readouts(&c, CH2_V, &scale);
        let v: std::vec::Vec<&str> = v.iter().map(|t| t.as_str()).collect();
        let volt = "\u{394}V:-2.000V";
        assert_eq!(v, ["A:1.000V", "B:-1.000V", volt, ""]);
        assert!(readouts(&c, Kind::None, &scale).iter().all(|t| t.as_str().is_empty()));
    }

    #[test]
    fn inverse_time_keeps_its_digits_above_one_second() {
        let micro = crate::text::PREFIX_READOUT[2];
        for (dt_s, want) in [
            (3u64, std::string::String::from("333.3mHz")),
            (300, "3.333mHz".into()),
            (4000, std::format!("250.0{micro}Hz")),
        ] {
            // the default lines are 4 divisions apart
            let s = Scale { tb_ps: dt_s * 250_000_000_000, ..scale() };
            let r = readouts(&Cursors::default(), Kind::Time, &s);
            assert_eq!(r[3].as_str().rsplit(':').next(), Some(want.as_str()), "{dt_s} s");
        }
    }

    #[test]
    fn draw_stays_inside_the_trace_area() {
        let mut c = Cursors::default();
        while c.key_repeat(Kind::Time, Active::A, Key::Left, 0) {}
        let scale = Scale {
            tb_ps: 1,
            trig_col: 0,
            vdiv_uv: [1, 1],
            zero_row: [0, 0],
            amp: [false; 2],
            spectrum: None,
        };
        let f = crate::tests::image(|b| {
            draw_stacked(
                b,
                &c,
                Kind::Time,
                (&scale, Direct),
                Active::Both,
                false,
                rows(&c, Kind::Time),
            );
        });
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                if f.get(x, y) != Code::KEY {
                    assert!(KEY_AREA.contains(x as i32, y as i32), "pixel outside at {x},{y}");
                }
            }
        }
        assert_eq!(f.get(COL_MIN as usize, ROW_MAX as usize - 2), colour(Kind::Time));
    }

    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn a_fast_step_stops_at_the_range_end_and_ab_keeps_its_distance() {
        let mut c = Cursors::default();
        c.cols = [COL_MAX - 10, COL_MAX - 3];
        assert!(c.key_repeat(Kind::Time, Active::Both, Key::Right, 40));
        assert_eq!(c.cols, [COL_MAX - 7, COL_MAX]);
        assert!(!c.key_repeat(Kind::Time, Active::Both, Key::Right, 40));
        c.cols = [COL_MIN + 4, COL_MAX];
        assert!(c.key_repeat(Kind::Time, Active::A, Key::Left, 40));
        assert_eq!(c.cols[0], COL_MIN);
    }

    // ---- active solid / inactive dashed, "A"/"B" ends, the readout box ----

    fn scale() -> Scale<'static> {
        Scale {
            tb_ps: 1_000_000_000,
            trig_col: i64::from(COL_CENTRE),
            vdiv_uv: [1_000_000, 500_000],
            zero_row: [ROW_CENTRE, ROW_CENTRE],
            amp: [false; 2],
            spectrum: None,
        }
    }

    fn render(c: &Cursors, kind: Kind, active: Active) -> std::boxed::Box<crate::Image> {
        crate::tests::image(|b| {
            draw_stacked(b, c, kind, (&scale(), Direct), active, false, rows(c, kind));
        })
    }

    /// (solid, dashed) look of the line at row / col `p`: solid = every checked pixel has the
    /// colour; dashed = exactly those with q & 3 < 2 have it. The first 12 px (label cells) and,
    /// for time lines, the box rows are skipped.
    fn line_look(img: &crate::Image, kind: Kind, p: i32) -> (bool, bool) {
        let (lo, hi) = if kind == Kind::Time { (ROW_MIN, ROW_MAX) } else { (COL_MIN, COL_MAX) };
        let at = |q: i32| {
            if kind == Kind::Time {
                img.get(p as usize, q as usize)
            } else {
                img.get(q as usize, p as usize)
            }
        };
        let first = if kind == Kind::Time { ROW_MIN + 72 } else { lo + 12 };
        let qs: std::vec::Vec<i32> = (first..=hi).collect();
        let solid = qs.iter().all(|&q| at(q) == colour(kind));
        let dashed = qs.iter().all(|&q| (at(q) == colour(kind)) == (q & 3 < 2));
        (solid, dashed)
    }

    #[test]
    fn active_a_is_solid_and_b_dashed() {
        let c = Cursors::default();
        for kind in [CH1_V, CH2_V, Kind::Time] {
            let p = |i: usize| if kind == Kind::Time { c.cols[i] } else { c.rows[i] };
            let img = render(&c, kind, Active::A);
            assert_eq!(line_look(&img, kind, p(0)), (true, false), "{kind:?} A active: A solid");
            assert_eq!(line_look(&img, kind, p(1)), (false, true), "{kind:?} A active: B dashed");
        }
    }

    #[test]
    fn active_b_is_solid_and_a_dashed() {
        let c = Cursors::default();
        for kind in [CH1_V, Kind::Time] {
            let p = |i: usize| if kind == Kind::Time { c.cols[i] } else { c.rows[i] };
            let img = render(&c, kind, Active::B);
            assert_eq!(line_look(&img, kind, p(1)), (true, false), "{kind:?} B active: B solid");
            assert_eq!(line_look(&img, kind, p(0)), (false, true), "{kind:?} B active: A dashed");
            // AB: both lines are active, both solid
            let img = render(&c, kind, Active::Both);
            assert_eq!(line_look(&img, kind, p(0)), (true, false));
            assert_eq!(line_look(&img, kind, p(1)), (true, false));
        }
    }

    /// The end label `name` at `at`, black in FACE_S on a cell of the line's colour with one free
    /// pixel round the letter: the expected picture of a line end.
    fn glyph(kind: Kind, name: &str, at: Point) -> std::boxed::Box<crate::Image> {
        crate::tests::image(|b| {
            let x1 = at.x + text_width(name) + 1;
            rect(b, Area { x0: at.x, x1, y0: at.y, y1: at.y + 9 }, colour(kind));
            crate::face::text(b, crate::face::FACE_S, name, at.x + 1, at.y + 9, Code::BLACK);
        })
    }

    fn same_cell(a: &crate::Image, b: &crate::Image, at: Point) -> bool {
        (0..10).all(|dy| {
            (0..text_width("A") + 2).all(|dx| {
                a.get((at.x + dx) as usize, (at.y + dy) as usize)
                    == b.get((at.x + dx) as usize, (at.y + dy) as usize)
            })
        })
    }

    #[test]
    fn line_ends_are_labelled_a_b_for_both_kinds() {
        let c = Cursors::default();
        // voltage lines: the label sits above the line's left end
        let img = render(&c, CH1_V, Active::A);
        for (i, name) in ["A", "B"].into_iter().enumerate() {
            let at = Point::new(COL_MIN + 1, c.rows[i] - 11);
            assert!(same_cell(&img, &glyph(CH1_V, name, at), at), "voltage label {name}");
            let other = if name == "A" { "B" } else { "A" };
            assert!(!same_cell(&img, &glyph(CH1_V, other, at), at), "{name} is not {other}");
        }
        // time lines: the same names, right of the line's top end
        let img = render(&c, Kind::Time, Active::A);
        for (i, name) in ["A", "B"].into_iter().enumerate() {
            let at = Point::new(c.cols[i] + 2, ROW_MIN);
            assert!(same_cell(&img, &glyph(Kind::Time, name, at), at), "time label {name}");
            let other = if name == "A" { "B" } else { "A" };
            assert!(!same_cell(&img, &glyph(Kind::Time, other, at), at));
        }
        // a voltage line at the top frame puts its label below the line
        let mut top = c;
        top.rows[0] = ROW_MIN + 2;
        let at = Point::new(COL_MIN + 1, top.rows[0] + 2);
        assert!(same_cell(&render(&top, CH2_V, Active::A), &glyph(CH2_V, "A", at), at));
        // the label is above the line while it fits (line row 31 -> label row 20) and below it from
        // row 30 up
        for (row, label_row) in [(30, 32), (31, 20)] {
            let mut v = c;
            v.rows[0] = row;
            let at = Point::new(COL_MIN + 1, label_row);
            assert!(
                same_cell(&render(&v, CH1_V, Active::A), &glyph(CH1_V, "A", at), at),
                "row {row}"
            );
        }
        // time lines: the label is right of the line while its cell fits left of the right frame,
        // else left of it
        let w = text_width("A") + 2;
        let last_right = COL_MAX - 2 - w;
        for p in [last_right, last_right + 1, 307, 310] {
            let mut t = c;
            t.cols[0] = p;
            let at = Point::new(if p <= last_right { p + 2 } else { p - 1 - w }, ROW_MIN);
            assert!(at.x + w - 1 <= COL_MAX, "col {p}: the label stays inside the trace area");
            assert!(
                same_cell(&render(&t, Kind::Time, Active::A), &glyph(Kind::Time, "A", at), at),
                "col {p}"
            );
        }
    }

    /// The readout box over a line's letter.
    #[test]
    fn upright_lines_keep_their_letter() {
        let level = Level::Db(-155);
        let ink = carbon::CH1;
        let line = Reading { milli_hz: 1_000_000, level, channel: None, ink, scale: None };
        let read = spectrum::readouts(&[line; 2]);
        for (kind, col) in
            [Kind::Time, Kind::Freq].iter().flat_map(|&k| (COL_MIN..=COL_MAX).map(move |c| (k, c)))
        {
            let c = Cursors { cols: [col, COL_MIN + COL_MAX - col], ..Cursors::default() };
            let sc =
                Scale { spectrum: (kind == Kind::Freq).then_some((&read, [ink; 2])), ..scale() };
            // the focus changes the pixels of the box alone
            let [on, off] = [true, false].map(|focused| {
                crate::tests::image(|b| {
                    draw_stacked(b, &c, kind, (&sc, Direct), Active::A, focused, rows(&c, kind));
                })
            });
            let differs = |mut rows: core::ops::Range<i32>| {
                rows.any(|y| {
                    (0..crate::WIDTH).any(|x| on.get(x, y as usize) != off.get(x, y as usize))
                })
            };
            let area = readout_area(&c, kind, &sc, rows(&c, kind)).unwrap();
            assert!(
                !differs(ROW_MIN..fft_label::ROW_TOP),
                "{kind:?} col {col}: box on the letters"
            );
            assert!(differs(area.y0..area.y1 + 1), "{kind:?} col {col}: the box is shown");
        }
    }

    /// The readout box does not cross a full-width voltage line. Each of the two lines at the top,
    /// the middle and the bottom of the trace area (the other one at its default row, then on the
    /// same row): no line row inside the box rectangle, and the rendered lines stay whole (solid
    /// active, dashed inactive) with the box drawn highlighted.
    #[test]
    fn readout_box_does_not_cross_a_full_width_voltage_line() {
        for which in 0..2 {
            for row in [ROW_MIN + 1, ROW_MIN + 20, ROW_CENTRE, ROW_MAX - 20, ROW_MAX - 1] {
                for same in [false, true] {
                    let mut c = Cursors::default();
                    c.rows[which] = row;
                    if same {
                        c.rows[1 - which] = row;
                    }
                    let a = readout_area(&c, CH1_V, &scale(), rows(&c, CH1_V)).unwrap();
                    assert!(a.y0 >= ROW_MIN && a.y1 <= ROW_MAX, "{a:?} inside the trace area");
                    for p in c.rows {
                        assert!(
                            !(a.y0..=a.y1).contains(&p),
                            "line {p} crosses the box {a:?} (lines {:?})",
                            c.rows
                        );
                    }
                    for active in [Active::A, Active::B, Active::Both] {
                        let img = crate::tests::image(|b| {
                            draw_stacked(
                                b,
                                &c,
                                CH1_V,
                                (&scale(), Direct),
                                active,
                                true,
                                rows(&c, CH1_V),
                            );
                        });
                        for (i, p) in c.rows.into_iter().enumerate() {
                            let look = line_look(&img, CH1_V, p);
                            let solid = active.lines().contains(&i);
                            if same && !solid {
                                // the active line's solid pixels cover the dashed one on the same
                                // row
                                continue;
                            }
                            assert!(
                                if solid { look.0 } else { look.1 },
                                "line {i} at {p} whole (active {active:?}, lines {:?})",
                                c.rows
                            );
                        }
                    }
                }
            }
        }
    }

    /// The CURSOR focus lights the readout box (light grey fill, black text), as the selected
    /// channel box.
    #[test]
    fn focused_readout_box_is_light_grey_with_black_text() {
        let c = Cursors::default();
        let a = readout_area(&c, CH1_V, &scale(), rows(&c, CH1_V)).unwrap();
        let count = |img: &crate::Image, code: Code| {
            (a.y0..=a.y1)
                .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
                .filter(|&(x, y)| img.get(x as usize, y as usize) == code)
                .count()
        };
        let on = crate::tests::image(|b| {
            draw_stacked(b, &c, CH1_V, (&scale(), Direct), Active::A, true, rows(&c, CH1_V));
        });
        assert!(
            count(&on, crate::look::SELECT_FILL) > 100 && count(&on, Code::BLACK) > 20,
            "light grey box, black text"
        );
        assert_eq!(count(&on, colour(CH1_V)), 0, "no channel-colour text in the lit box");
        let off = render(&c, CH1_V, Active::A);
        assert_eq!(count(&off, crate::look::SELECT_FILL), 0, "no highlight without the focus");
        assert!(count(&off, colour(CH1_V)) > 20 && count(&off, carbon::SURFACE) > 100);
    }

    #[test]
    fn up_down_centres_the_active_lines() {
        let mut c = Cursors::default();
        assert!(c.centre(CH1_V, Active::A));
        assert_eq!(c.rows, [ROW_CENTRE, Cursors::default().rows[1]]);
        assert_eq!(c.cols, Cursors::default().cols, "time lines stay");
        assert!(!c.centre(CH1_V, Active::A), "already there");
        assert!(c.centre(CH2_V, Active::Both));
        assert_eq!(c.rows, [ROW_CENTRE; 2]);
        let mut t = Cursors::default();
        assert!(t.centre(Kind::Time, Active::B));
        assert_eq!(t.cols, [Cursors::default().cols[0], COL_CENTRE]);
        assert!(!t.centre(Kind::None, Active::Both));
    }

    #[test]
    fn range_centre_and_defaults_are_the_frame_pixels() {
        // the frame lines (cols 10 / 311, rows 19 / 220) stay one pixel outside the movable range
        assert_eq!((COL_MIN, COL_MAX, ROW_MIN, ROW_MAX), (11, 310, 20, 219));
        let d = Cursors::default();
        assert_eq!((d.cols, d.rows), ([111, 211], [69, 169]));
        assert_eq!(readout_area(&d, Kind::Time, &scale(), rows(&d, Kind::Time)).unwrap().y0, 33);
        // lines pushed to every end of the range: no pixel on the frame lines, the line on the end
        // pixel
        let mut c = Cursors::default();
        while c.key_repeat(Kind::Time, Active::A, Key::Left, 0) {}
        while c.key_repeat(Kind::Time, Active::B, Key::Right, 0) {}
        while c.key_repeat(CH1_V, Active::A, Key::Up, 0) {}
        while c.key_repeat(CH1_V, Active::B, Key::Down, 0) {}
        assert_eq!((c.cols, c.rows), ([11, 310], [20, 219]));
        for (kind, line_px) in
            [(Kind::Time, [(11, 100), (310, 100)]), (CH1_V, [(100, 20), (100, 219)])]
        {
            let img = render(&c, kind, Active::Both);
            for (x, y) in line_px {
                assert_eq!(img.get(x, y), colour(kind), "{kind:?}: the line at the range end");
            }
            for y in 19..=220usize {
                assert_eq!(
                    (img.get(10, y), img.get(311, y)),
                    (Code::KEY, Code::KEY),
                    "{kind:?}: side frame at row {y}"
                );
            }
            for x in 10..=311usize {
                assert_eq!(
                    (img.get(x, 19), img.get(x, 220)),
                    (Code::KEY, Code::KEY),
                    "{kind:?}: top / bottom frame at col {x}"
                );
            }
        }
    }

    #[test]
    fn menu_type_and_colours_are_fixed() {
        let mut user = crate::menu::UserSettings::new();
        for (v, kind) in [(0, Kind::None), (1, CH1_V), (2, CH2_V), (3, Kind::Time), (4, Kind::Freq)]
        {
            user.set(Setting::CursorType, v);
            assert_eq!(Kind::from_menu(&user), kind, "Cursor type {v}");
        }
        let c = Cursors::default();
        let img = |kind| render(&c, kind, Active::Both);
        let on_line = [
            (CH1_V, img(CH1_V).get(100, c.rows[0] as usize), carbon::CH1),
            (CH2_V, img(CH2_V).get(100, c.rows[0] as usize), carbon::CH2),
            (Kind::Time, img(Kind::Time).get(c.cols[0] as usize, 100), Code::WHITE),
            (Kind::Freq, img(Kind::Freq).get(c.cols[0] as usize, 100), Code::WHITE),
        ];
        for (kind, got, want) in on_line {
            assert_eq!((colour(kind), got), (want, want), "{kind:?}");
        }
    }

    /// Rule: value = (zero row - line row) px x V/div / 25 px per division, of the line's own
    /// channel.
    #[test]
    fn voltage_values_use_their_own_channel() {
        let s = Scale {
            tb_ps: 1,
            trig_col: 0,
            vdiv_uv: [1_000_000, 500_000],
            zero_row: [60, 180],
            amp: [false; 2],
            spectrum: None,
        };
        let c = Cursors::default();
        assert_eq!(c.values(CH1_V, &s), Some([-360_000, -4_360_000]));
        assert_eq!(c.values(CH2_V, &s), Some([2_220_000, 220_000]));
    }

    /// `main_screen::trig_col` ends at the i64 range for a far horizontal position: the line values
    /// end there too.
    #[test]
    fn time_values_saturate_at_the_largest_horizontal_position() {
        let c = Cursors { cols: [COL_MIN, COL_MAX], ..Cursors::default() };
        for (h_pos_ps, end) in [(-i64::MAX, i64::MAX), (i64::MAX, i64::MIN)] {
            let trig_col = crate::main_screen::trig_col(h_pos_ps, 1);
            let s = Scale {
                tb_ps: 1,
                trig_col,
                vdiv_uv: [1; 2],
                zero_row: [0; 2],
                amp: [false; 2],
                spectrum: None,
            };
            let end = end / i64::from(PX_PER_DIV);
            let near = |v: i64| v.abs_diff(end) <= crate::WIDTH as u64;
            assert!(c.values(Kind::Time, &s).unwrap().into_iter().all(near), "{h_pos_ps} ps");
        }
    }

    /// The voltage readout box (36 rows) sits at the first of: row 22, just below the upper line
    /// (row + 12), just below the lower line, that leaves 11 free rows to both lines; at row 22 too
    /// if the rows from `end` down are taken.
    #[test]
    fn voltage_readout_box_row_follows_the_clearance_rule() {
        for (lines, end, want) in [
            ([69, 169], 217, 22), // the default lines: box ends on 57, 11 free rows above the upper
            ([68, 169], 217, 80), // 10 free rows only: below the upper line
            ([23, 169], 217, 35),
            ([30, 40], 217, 52), // the lower line is in the way below the upper one
            ([60, 119], 217, 72), // box ends on 107: 11 free rows above the lower line
            ([60, 118], 217, 130), // 10 free rows only: below the lower line
            ([180, 60], 217, 72), // line A is the lower one
            ([60, 119], 108, 72),
            ([60, 119], 107, 22),
            ([60, 118], 166, 130),
            ([60, 118], 165, 22),
        ] {
            let c = Cursors { rows: lines, ..Cursors::default() };
            let got = readout_rows(&c, CH2_V, VOLT_TOP, &|(_, last)| last < end);
            assert_eq!(got, Some((want, want + 35)), "lines {lines:?} free above {end}");
        }
    }

    /// A voltage line or its letter behind the readout box: the letter is covered and the line
    /// looks interrupted.
    #[test]
    fn voltage_lines_and_letters_stay_clear_of_the_box() {
        // the rows of a line and its letter: what is drawn in the one column left of the box
        let drawn: std::vec::Vec<std::vec::Vec<i32>> = (ROW_MIN..=ROW_MAX)
            .map(|p| {
                let c = Cursors { rows: [p; 2], ..Cursors::default() };
                let img = render(&c, CH1_V, Active::Both);
                let shown = |&y: &i32| img.get(COL_MIN as usize + 1, y as usize) != Code::KEY;
                (ROW_MIN..=ROW_MAX).filter(shown).collect()
            })
            .collect();
        assert!(drawn.iter().all(|rows| rows.len() == 1 + LABEL_ROWS as usize));
        for (a, b) in (ROW_MIN..=ROW_MAX).flat_map(|a| (ROW_MIN..=ROW_MAX).map(move |b| (a, b))) {
            let c = Cursors { rows: [a, b], ..Cursors::default() };
            let (first, last) = rows(&c, CH1_V).unwrap().rows;
            assert!(first > ROW_MIN && last < ROW_MAX, "lines {a} {b}: {first}..={last}");
            for y in [a, b].iter().flat_map(|p| &drawn[(p - ROW_MIN) as usize]) {
                assert!(
                    !(first..=last).contains(y),
                    "lines {a} {b}: row {y} under the box on {first}..={last}"
                );
            }
        }
    }

    /// The user takes the level of one channel for that of the other: a line in the ink of the
    /// other channel, or in the focus a name without its colour.
    #[test]
    fn each_line_on_the_spectrum_has_the_ink_of_what_it_reads() {
        let c = Cursors::default();
        let level = Level::Db(-155);
        let ink = Code::WHITE;
        let line = Reading { milli_hz: 1_000_000, level, channel: None, ink, scale: None };
        let read = spectrum::readouts(&[line; 2]);
        let inks = [carbon::CH1, carbon::CH2];
        let sc = Scale { spectrum: Some((&read, inks)), ..scale() };
        let place = rows(&c, Kind::Freq);
        let area = readout_area(&c, Kind::Freq, &sc, place).unwrap();
        for focused in [false, true] {
            let img = crate::tests::image(|b| {
                draw_stacked(b, &c, Kind::Freq, (&sc, Direct), Active::A, focused, place);
            });
            // the inks of the name and of the value of a line, without the fill of the box
            let fill = if focused { crate::look::SELECT_FILL } else { carbon::SURFACE };
            let seen = |line: usize, cols: core::ops::Range<i32>| {
                let top = area.y0 + CELL_H * line as i32;
                let mut codes: std::vec::Vec<Code> = (top..top + CELL_H)
                    .flat_map(|y| cols.clone().map(move |x| (x, y)))
                    .map(|(x, y)| img.get(x as usize, y as usize))
                    .filter(|&code| code != fill)
                    .collect();
                codes.sort_by_key(|code| code.value());
                codes.dedup();
                codes
            };
            for (n, name) in ["A:", "B:", DELTA].into_iter().enumerate() {
                let value_x = area.x0 + text_width(name);
                let own = inks.get(n).copied();
                let value = if focused { Code::BLACK } else { own.unwrap_or(Code::WHITE) };
                assert_eq!(seen(n, value_x..area.x1 + 1), [value], "{name} {focused}");
                let mut label = std::vec![own.filter(|_| focused).unwrap_or(value)];
                if focused && own.is_some() {
                    label.push(carbon::SURFACE);
                    label.sort_by_key(|code| code.value());
                }
                assert_eq!(seen(n, area.x0..value_x), label, "{name} {focused}");
            }
        }
    }

    /// The box is as wide as its widest text.
    #[test]
    fn readout_box_is_as_wide_as_its_text() {
        let c = Cursors::default();
        let level = Level::Db(-155);
        let ink = carbon::CH1;
        let line = Reading { milli_hz: 1_000_000, level, channel: None, ink, scale: None };
        let read = spectrum::readouts(&[line; 2]);
        for kind in [CH1_V, CH2_V, Kind::Time, Kind::Freq] {
            let sc =
                Scale { spectrum: (kind == Kind::Freq).then_some((&read, [ink; 2])), ..scale() };
            let a = readout_area(&c, kind, &sc, rows(&c, kind)).unwrap();
            let mut made = None;
            let texts = box_lines(sc.spectrum, &mut made, || readouts(&c, kind, &sc));
            let widest = texts.iter().map(|t| text_width(t)).max().unwrap();
            assert_eq!(a.x1 - a.x0 + 1, widest, "{kind:?}");
        }
    }

    /// Writes the picture renders when HDS_RENDER_DIR is set (PPM; the caller converts to PNG).
    #[test]
    fn write_renders_when_asked() {
        let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
        let mut moved = Cursors::default();
        moved.rows[0] = ROW_MIN + 20;
        for (name, c, kind, active) in [
            ("cursor_active_a", Cursors::default(), CH1_V, Active::A),
            ("cursor_active_b", Cursors::default(), CH1_V, Active::B),
            ("cursor_time_active_a", Cursors::default(), Kind::Time, Active::A),
            ("cursor_box_moved_down", moved, CH1_V, Active::A),
        ] {
            let img = crate::tests::image(|b| {
                crate::main_screen::draw(b, &crate::main_screen::REFERENCE_VIEW);
                draw_stacked(b, &c, kind, (&scale(), Direct), active, false, rows(&c, kind));
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
    }
}
