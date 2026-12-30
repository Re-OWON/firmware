//! Cursor measurement: type CH1 Voltage / CH2 Voltage / Time / FFT / None (`Setting::CursorType` 0
//! None, 1 CH1 V, 2 CH2 V, 3 Time, 4 FFT: on the spectrum, `spectrum`); arrow keys move line A,
//! B or both (`Setting::CursorActive` 0 A, 1 B, 2 AB). Readouts: both lines, their difference
//! and, for Time, 1/difference.
//! Lines are MCU overlay pixels in the trace area (no FPGA register carries a cursor coordinate).
//! Up/Down move voltage lines, Left/Right the upright ones, 1 px per press; start positions +-2 div
//! around the centre; the active line is solid, the other dashed (2 on, 2 off).
//! Lines are named "A" / "B" (`colour`: their colour); readouts: ΔT, ΔV, ΔF, 1/ΔT.
use crate::band_work::BandWork;
use crate::draw::{Area, KEY_AREA, hline, rect, text, text_width, vline};
use crate::fft_label::{self, Block, LevelScale};
use crate::main_screen::{RANGE_GAP, RANGE_H};
use crate::menu::{Key, Setting};
use crate::text::{Text24, eng};
use crate::{BAND_ROWS, Code, Frame, carbon};
use core::fmt::Write;
use scope_core::channel::ChannelId;

mod cold;
mod spectrum;
pub use spectrum::{Reading, Readings};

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
/// The upright grid line in the middle: the columns left and right of it are not equally many.
const COL_CENTRE: i32 = TRIG_COL;
const ROW_CENTRE: i32 = (ROW_MIN + ROW_MAX) / 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    None,
    Volt(ChannelId),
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

    /// The lines are upright (columns).
    const fn upright(self) -> bool {
        matches!(self, Kind::Time | Kind::Freq)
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
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scale {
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
    /// The lines on the spectrum (`Kind::Freq`): their reading and the scale of its levels (None =
    /// dBFS).
    pub spectrum: Option<(Readings, Option<LevelScale>)>,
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
    /// Line values in base units (Time: ps from the trigger; Volt: uV from the channel's zero
    /// level), A then B.
    pub fn values(&self, kind: Kind, s: &Scale) -> Option<[i64; 2]> {
        let px = i64::from(PX_PER_DIV);
        match kind {
            Kind::None | Kind::Freq => None,
            Kind::Time => Some(self.cols.map(|c| {
                i64::from(c).saturating_sub(s.trig_col).saturating_mul(s.tb_ps as i64) / px
            })),
            Kind::Volt(ch) => Some(self.rows.map(|r| {
                i64::from(s.zero_row[ch.index()] - r) * s.vdiv_uv[ch.index()] as i64 / px
            })),
        }
    }
}

/// Readout labels of line A and line B (a CH1+CH2 view: `spectrum::readouts`).
const LINE_LABELS: [&str; 2] = ["A:", "B:"];
/// Readout labels of the differences (B - A) and of 1 / time difference: with the delta U+0394 of
/// FACE_S.
const DELTA_T: &str = "\u{394}T:";
const DELTA_V: &str = "\u{394}V:";
const DELTA_A: &str = "\u{394}A:";
const DELTA_F: &str = "\u{394}F:";
const INV_DELTA_T: &str = "1/\u{394}T:";

/// Readout lines: Time "A:", "B:", `DELTA_T`, `INV_DELTA_T`; Volt "A:", "B:", `DELTA_V`; FFT
/// `spectrum::readouts`. Each label ends with the line's only ':'. Unused lines stay empty.
pub fn readouts(c: &Cursors, kind: Kind, s: &Scale) -> [Text24; 4] {
    if let (Kind::Freq, Some((reading, scale))) = (kind, &s.spectrum) {
        return spectrum::readouts(reading, scale.as_ref());
    }
    let mut out = [Text24::new(), Text24::new(), Text24::new(), Text24::new()];
    let Some([a, b]) = c.values(kind, s) else { return out };
    let d = b - a;
    let (delta, exp, unit) = match kind {
        Kind::Time => (DELTA_T, -12, "s"),
        Kind::Volt(ch) if s.amp[ch.index()] => (DELTA_A, -6, "A"),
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
    match kind {
        Kind::Volt(ChannelId::Ch1) => carbon::CH1,
        Kind::Volt(ChannelId::Ch2) => carbon::CH2,
        _ => crate::look::CURSOR_TIME,
    }
}

/// Rows of a line's end label: a capital letter of the text face, without the rows of descenders.
const LABEL_ROWS: i32 = 8;

/// Rows each voltage line keeps clear of the readout box: its end label (`LABEL_ROWS` above the
/// line, below it at the top frame), the free row between them and the line itself, so the box
/// never crosses a full-width line, active or dashed.
const LINE_CLEAR_ROWS: i32 = LABEL_ROWS + 2;

/// The opaque end label `name` of a line: its cell starts at column `x`, row `top`.
fn end_label(f: &mut Frame, name: &str, x: i32, top: i32, ink: Code) {
    let cell = Area { x0: x, x1: x + text_width(name) - 1, y0: top, y1: top + LABEL_ROWS - 1 };
    rect(f, cell, carbon::SURFACE);
    text(f, name, x, top + LABEL_ROWS, ink);
}

/// First row of the box of the voltage lines where no line is near: it uses the rows above
/// `fft_label::ROW_TOP`, which hold letters only with upright lines.
const VOLT_TOP: i32 = ROW_MIN + 2;

/// First row of `h` rows of text at the left that keep `LINE_CLEAR_ROWS` clear of both voltage
/// lines: `VOLT_TOP`, else right below the upper line, else right below the lower one. With `h` up
/// to 52 the last place ends inside the trace area for every pair of lines that leaves no other.
fn volt_top(c: &Cursors, h: i32) -> i32 {
    let (upper, lower) = (c.rows[0].min(c.rows[1]), c.rows[0].max(c.rows[1]));
    let ends_above = |top: i32, line: i32| top + h - 1 < line - LINE_CLEAR_ROWS;
    let below = |line: i32| line + LINE_CLEAR_ROWS + 1;
    if ends_above(VOLT_TOP, upper) {
        VOLT_TOP
    } else if ends_above(below(upper), lower) {
        below(upper)
    } else {
        below(lower)
    }
}

/// First and last row of the readout box, from the kind and the lines, no value formatted; None for
/// no cursors. Volt at the left, clear of its lines (`volt_top`) together with the range text that
/// stands below it in the FFT view; Time at the left and FFT at the right below the label block
/// `label`, both from `fft_label::ROW_TOP` down (above it: the letters of the upright lines).
pub fn readout_rows(c: &Cursors, kind: Kind, label: Option<Block>) -> Option<(i32, i32)> {
    let h = 12 * readout_lines(kind);
    let y0 = match kind {
        Kind::None => return None,
        Kind::Volt(_) if label.is_some_and(Block::is_fft) => volt_top(c, h + RANGE_GAP + RANGE_H),
        Kind::Volt(_) => volt_top(c, h),
        Kind::Time => fft_label::ROW_TOP,
        Kind::Freq => label.map_or(fft_label::ROW_TOP, |block| block.last_row() + 1),
    };
    Some((y0, y0 + h - 1))
}

/// The readout box with the formatted `lines` (`readouts`) in its `rows` (`readout_rows`): as wide
/// as the widest line, at the right it ends with the label block.
fn readout_box(kind: Kind, lines: &[Text24; 4], (y0, y1): (i32, i32)) -> Area {
    let w = lines.iter().map(|l| text_width(l.as_str())).max().unwrap_or(0);
    let x0 = if kind == Kind::Freq { fft_label::LAST_COL + 1 - w } else { COL_MIN + 2 };
    Area { x0, x1: x0 + w - 1, y0, y1 }
}

/// The readout box as `draw_stacked` draws it.
#[cfg(test)]
pub(crate) fn readout_area(
    c: &Cursors,
    kind: Kind,
    s: &Scale,
    label: Option<Block>,
) -> Option<Area> {
    readout_rows(c, kind, label).map(|rows| readout_box(kind, &readouts(c, kind, s), rows))
}

/// Lines of the readout box: Time A, B, delta, 1/delta; Volt and FFT A, B, delta (what
/// `readouts` fills; none for no cursors).
pub fn readout_lines(kind: Kind) -> i32 {
    match kind {
        Kind::None => 0,
        Kind::Volt(_) | Kind::Freq => 3,
        Kind::Time => 4,
    }
}

/// The active line solid, the inactive one dashed (2 on, 2 off), line ends labelled "A"/"B" (both
/// kinds) in small text at the top (upright) / left (voltage) end, the readout box over the lines
/// at its place (`readout_rows`).
///
/// `focused`: while the CURSOR focus is set the readout box is the selected box, light grey with
/// black text (as the channel box, main_screen). `label` = the label block shown at the top right
/// (None = no label block).
pub fn draw_stacked(
    f: &mut Frame,
    c: &Cursors,
    kind: Kind,
    (s, work): (&Scale, impl BandWork),
    active: Active,
    focused: bool,
    label: Option<Block>,
) {
    if kind == Kind::None {
        return;
    }
    let code = colour(kind);
    let upright = kind.upright();
    let pos = if upright { c.cols } else { c.rows };
    let (lo, hi) = if upright { (ROW_MIN, ROW_MAX) } else { (COL_MIN, COL_MAX) };
    for (i, p) in pos.into_iter().enumerate() {
        if active.has(i) {
            if upright { vline(f, p, lo, hi, code) } else { hline(f, lo, hi, p, code) }
        } else {
            dashed(f, upright, p, (lo, hi), code);
        }
        // end label: right of the line's top end (left of it at the right frame), above the line's
        // left end (below it at the top frame)
        let name = ["A", "B"][i];
        let (x, top) = if upright {
            let w = text_width(name);
            (if p + 2 + w > COL_MAX { p - 1 - w } else { p + 2 }, ROW_MIN)
        } else {
            (COL_MIN + 1, if p - 1 - LABEL_ROWS < ROW_MIN { p + 2 } else { p - 1 - LABEL_ROWS })
        };
        end_label(f, name, x, top, code);
    }
    let Some(rows) = readout_rows(c, kind, label) else { return };
    if !f.rows_hit(rows.0, rows.1) {
        return;
    }
    let (fill, ink) =
        if focused { (crate::look::SELECT_FILL, Code::BLACK) } else { (carbon::SURFACE, code) };
    let lines = work.format(|| readouts(c, kind, s));
    let area = readout_box(kind, &lines, rows);
    if focused {
        rect(f, area, fill);
    }
    for (i, line) in lines.iter().enumerate().filter(|(_, l)| !l.as_str().is_empty()) {
        // fresh look: each line fills the box width, its value ends at the box's right edge
        // (draw::slot_cell)
        let line = line.as_str();
        let label_len = line.bytes().position(|b| b == b':').map_or(0, |colon| colon + 1);
        crate::draw::slot_cell(
            f,
            line.split_at(label_len),
            area.x0,
            area.x1 + 1,
            area.y0 + 12 * i as i32,
            ink,
            fill,
        );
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

    /// With no cursors there is no box: no rows, and the FFT range text keeps its own first row (an
    /// empty box must not push it).
    #[test]
    fn no_cursors_leave_the_left_stack_alone() {
        assert_eq!(readout_rows(&Cursors::default(), Kind::None, None), None);
        let mut user = crate::menu::UserSettings::new();
        user.set(Setting::CursorType, 0);
        let c = Cursors::default();
        let tops = crate::screen::left_tops(
            Kind::None,
            &c,
            Some(Block::Fft),
            &crate::refs::RefShown::new(),
        );
        assert_eq!(tops, (fft_label::ROW_TOP, fft_label::ROW_TOP));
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
            draw_stacked(b, &c, Kind::Time, (&scale, Direct), Active::Both, false, None);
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

    fn scale() -> Scale {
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
        crate::tests::image(|b| draw_stacked(b, c, kind, (&scale(), Direct), active, false, None))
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

    /// The end label `name` drawn in FACE_S on a SURFACE cell at `at`: the expected picture of a
    /// line end.
    fn glyph(kind: Kind, name: &str, at: Point) -> std::boxed::Box<crate::Image> {
        crate::tests::image(|b| {
            let x1 = at.x + text_width(name) - 1;
            rect(b, Area { x0: at.x, x1, y0: at.y, y1: at.y + 7 }, carbon::SURFACE);
            crate::face::text(b, crate::face::FACE_S, name, at.x, at.y + 8, colour(kind));
        })
    }

    fn same_cell(a: &crate::Image, b: &crate::Image, at: Point) -> bool {
        (0..8).all(|dy| {
            (0..text_width("A")).all(|dx| {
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
            let at = Point::new(COL_MIN + 1, c.rows[i] - 9);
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
        // the label is above the line while it fits (line row 29 -> label row 20) and below it from
        // row 28 up
        for (row, label_row) in [(28, 30), (29, 20)] {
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
        let w = text_width("A");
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

    /// The readout box over a line's letter, or the FFT range text over the box or apart from it.
    #[test]
    fn upright_lines_keep_their_letter_and_the_range_text_stands_below_the_box() {
        let line = Reading { milli_hz: 1_000_000, tenth_db: Some(-155) };
        let sc = Scale {
            spectrum: Some((Readings { lines: [line; 2], channel: None }, None)),
            ..scale()
        };
        let label = Some(Block::Fft);
        let no_refs = crate::refs::RefShown::new();
        for (kind, col) in
            [Kind::Time, Kind::Freq].iter().flat_map(|&k| (COL_MIN..=COL_MAX).map(move |c| (k, c)))
        {
            let c = Cursors { cols: [col, COL_MIN + COL_MAX - col], ..Cursors::default() };
            // the focus changes the pixels of the box alone
            let [on, off] = [true, false].map(|focused| {
                crate::tests::image(|b| {
                    draw_stacked(b, &c, kind, (&sc, Direct), Active::A, focused, label);
                })
            });
            let differs = |mut rows: core::ops::Range<i32>| {
                rows.any(|y| {
                    (0..crate::WIDTH).any(|x| on.get(x, y as usize) != off.get(x, y as usize))
                })
            };
            let area = readout_area(&c, kind, &sc, label).unwrap();
            assert!(
                !differs(ROW_MIN..fft_label::ROW_TOP),
                "{kind:?} col {col}: box on the letters"
            );
            assert!(differs(area.y0..area.y1 + 1), "{kind:?} col {col}: the box is shown");
            let want = if kind == Kind::Time { area.y1 + 4 } else { fft_label::ROW_TOP };
            let (range_top, _) = crate::screen::left_tops(kind, &c, label, &no_refs);
            assert_eq!(range_top, want, "{kind:?} col {col}");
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
                    let a = readout_area(&c, CH1_V, &scale(), None).unwrap();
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
                            draw_stacked(b, &c, CH1_V, (&scale(), Direct), active, true, None);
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
        let a = readout_area(&c, CH1_V, &scale(), None).unwrap();
        let count = |img: &crate::Image, code: Code| {
            (a.y0..=a.y1)
                .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
                .filter(|&(x, y)| img.get(x as usize, y as usize) == code)
                .count()
        };
        let on = crate::tests::image(|b| {
            draw_stacked(b, &c, CH1_V, (&scale(), Direct), Active::A, true, None);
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
        assert_eq!(readout_area(&d, Kind::Time, &scale(), None).unwrap().y0, 33);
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

    /// The voltage readout box (36 rows, in the FFT view 52 with the range text 3 rows below it)
    /// sits at the first of: row 22, just below the upper line (row + 11), just below the lower
    /// line, that leaves 10 free rows to both lines.
    #[test]
    fn voltage_readout_box_row_follows_the_clearance_rule() {
        let (alone, fft) = (None, Some(Block::Fft));
        for (rows, label, want) in [
            ([69, 169], alone, 22), // the default lines
            ([68, 169], alone, 22), // box ends on 57: 10 free rows above the upper line
            ([67, 169], alone, 78), // 9 free rows only: below the upper line
            ([23, 169], alone, 34),
            ([30, 40], alone, 51), // the lower line is in the way below the upper one
            ([60, 117], alone, 71), // box ends on 106: 10 free rows above the lower line
            ([60, 116], alone, 127), // 9 free rows only: below the lower line
            ([180, 60], alone, 71), // line A is the lower one
            ([69, 169], Some(Block::Math), 22), // no range text beside the Math label
            ([84, 169], fft, 22),  // range text ends on 73
            ([83, 169], fft, 94),
            ([69, 169], fft, 80),
            ([83, 156], fft, 94),  // range text ends on 145
            ([83, 155], fft, 166), // the lowest place: range text ends on 217
        ] {
            let c = Cursors { rows, ..Cursors::default() };
            let got = readout_rows(&c, CH2_V, label);
            assert_eq!(got, Some((want, want + 35)), "lines {rows:?} label {label:?}");
        }
    }

    /// A voltage line or its letter behind the readout box or the FFT range text: the letter is
    /// covered and the line looks interrupted.
    #[test]
    fn voltage_lines_and_letters_stay_clear_of_the_box_and_the_range_text() {
        let no_refs = crate::refs::RefShown::new();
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
            for label in [None, Some(Block::Fft)] {
                let range_top = crate::screen::left_tops(CH1_V, &c, label, &no_refs).0;
                let range = label.map(|_| fft_label::range_rows(range_top));
                for (first, last) in readout_rows(&c, CH1_V, label).into_iter().chain(range) {
                    assert!(first > ROW_MIN && last < ROW_MAX, "lines {a} {b}: {first}..={last}");
                    for y in [a, b].iter().flat_map(|p| &drawn[(p - ROW_MIN) as usize]) {
                        assert!(
                            !(first..=last).contains(y),
                            "lines {a} {b} {label:?}: row {y} under the text on {first}..={last}"
                        );
                    }
                }
            }
        }
    }

    /// The box is as wide as its widest text, at the left 2 px inside the frame line, on the
    /// spectrum with the last column of the label block.
    #[test]
    fn readout_box_stands_at_its_side_and_is_as_wide_as_its_text() {
        let c = Cursors::default();
        let line = Reading { milli_hz: 1_000_000, tenth_db: Some(-155) };
        let sc = Scale {
            spectrum: Some((Readings { lines: [line; 2], channel: None }, None)),
            ..scale()
        };
        for kind in [CH1_V, CH2_V, Kind::Time, Kind::Freq] {
            let a = readout_area(&c, kind, &sc, None).unwrap();
            let texts = readouts(&c, kind, &sc);
            let widest = texts.iter().map(|t| text_width(t.as_str())).max().unwrap();
            assert_eq!(a.x1 - a.x0 + 1, widest, "{kind:?}");
            let (side, want) = if kind == Kind::Freq { (a.x1, 309) } else { (a.x0, 13) };
            assert_eq!(side, want, "{kind:?}");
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
                draw_stacked(b, &c, kind, (&scale(), Direct), active, false, None);
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
    }
}
