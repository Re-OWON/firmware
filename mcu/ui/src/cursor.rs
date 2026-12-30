//! Cursor measurement: type CH1 Voltage / CH2 Voltage / Time / FFT / None (`Setting::CursorType` 0
//! None, 1 CH1 V, 2 CH2 V, 3 Time, 4 FFT: on the spectrum, `spectrum`); arrow keys move line A,
//! B or both (`Setting::CursorActive` 0 A, 1 B, 2 AB). Readouts: both lines, their difference
//! and, for Time, 1/difference.
//! Lines are MCU overlay pixels in the trace area (no FPGA register carries a cursor coordinate).
//! Up/Down move voltage lines, Left/Right the upright ones, 1 px per press; start positions +-2 div
//! around the centre; the active line is solid, the other dashed (2 on, 2 off).
//! Colour (`colour`): voltage lines in their channel's colour, upright lines in `look::CURSOR_TIME`
//! (no trace, trigger or REF layer uses it). Lines are named "A" / "B"; readouts: ΔT, ΔV, 1/ΔT.
use crate::band_work::BandWork;
use crate::draw::{Area, KEY_AREA, hline, rect, text, text_width, vline};
use crate::fft_label::LevelScale;
use crate::menu::{Key, Setting};
use crate::text::{Text24, eng};
use crate::{BAND_ROWS, Code, Frame, carbon};
use core::fmt::Write;
use scope_core::channel::ChannelId;

mod cold;
mod spectrum;
pub use spectrum::Reading;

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
const COL_CENTRE: i32 = (COL_MIN + COL_MAX) / 2;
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
    pub spectrum: Option<([Reading; 2], Option<LevelScale>)>,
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

/// Readout labels of line A and line B (both kinds).
const LINE_LABELS: [&str; 2] = ["A:", "B:"];
/// Readout labels of the differences (B - A) and of 1 / time difference: with the delta U+0394 of
/// FACE_S.
const DELTA_T: &str = "\u{394}T:";
const DELTA_V: &str = "\u{394}V:";
const DELTA_A: &str = "\u{394}A:";
const DELTA_F: &str = "\u{394}F:";
const INV_DELTA_T: &str = "1/\u{394}T:";

/// Bytes of the label of readout line i (`readouts`: the label is written first, then the value);
/// the Volt and FFT lines 0..3 have the Time lines' label lengths.
const LABEL_LEN: [usize; 4] =
    [LINE_LABELS[0].len(), LINE_LABELS[1].len(), DELTA_T.len(), INV_DELTA_T.len()];
const _: () = assert!(DELTA_V.len() == DELTA_T.len() && DELTA_A.len() == DELTA_T.len());
const _: () = assert!(DELTA_F.len() == DELTA_T.len());

/// Readout lines: Time "A:", "B:", `DELTA_T`, `INV_DELTA_T`; Volt "A:", "B:", `DELTA_V`; FFT
/// `spectrum::readouts`. Unused lines stay empty.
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

/// Line colour: a voltage line in its channel's colour (it measures that channel), upright lines in
/// `look::CURSOR_TIME` (fresh: not the trigger's orange).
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

/// The readout box's top row (also read by `rects`).
pub(crate) const READOUT_TOP: i32 = ROW_MIN + 2;

/// First row of the readout box of height `h`: the top of the trace area, or for voltage lines
/// (full-width, so a move to the right does not help) the first of bottom / just below / just above
/// each line that keeps `LINE_CLEAR_ROWS` clear of both lines (the box does not cross a voltage
/// line at the top, middle or bottom).
pub(crate) fn readout_top(c: &Cursors, kind: Kind, h: i32) -> i32 {
    let top = READOUT_TOP;
    if !matches!(kind, Kind::Volt(_)) {
        return top;
    }
    let clear = |y0: i32| {
        c.rows.iter().all(|&p| y0 + h - 1 < p - LINE_CLEAR_ROWS || y0 > p + LINE_CLEAR_ROWS)
    };
    let inside = |y0: i32| y0 >= top && y0 + h - 1 < ROW_MAX;
    let below = |i: usize| c.rows[i] + LINE_CLEAR_ROWS + 1;
    let above = |i: usize| c.rows[i] - LINE_CLEAR_ROWS - h;
    [top, ROW_MAX - h, below(0), below(1), above(0), above(1)]
        .into_iter()
        .find(|&y| inside(y) && clear(y))
        .unwrap_or(top)
}

/// First and last row of the readout box at its top-left place (`readout_top`, `readout_lines`):
/// from the kind alone, no value formatted; the box beside the left place (`readout_place`) keeps
/// these rows. None for no cursors. The REF info lines and the FFT range text stack below / around
/// these rows (main_screen::left_stack).
pub fn readout_rows(c: &Cursors, kind: Kind) -> Option<(i32, i32)> {
    let h = 12 * readout_lines(kind);
    (h > 0).then(|| {
        let y0 = readout_top(c, kind, h);
        (y0, y0 + h - 1)
    })
}

/// First row of a readout box beside the left place under the label block ending on
/// `label_last_row` (fft_label::last_row; None = no label block: no such place): the row right
/// below the block, so the dodged box never covers a label line.
fn right_top_below(label_last_row: Option<i32>) -> Option<i32> {
    label_last_row.map(|last| last + 1)
}

/// Where the readout box stands along the top of the trace area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Left,
    Right,
    Centre,
}

/// Rows / columns the readout box covers at `place` (voltage lines: moved down clear of the lines,
/// `readout_top`). `label_last_row` (fft_label::last_row: the FFT or Math label block at the top
/// right is shown and ends on that row; None = no label block) puts a box beside the left place
/// right below the block instead of at the top of the trace area. The top-left place is the same
/// with or without a label (the range text and the REF lines stack below it,
/// main_screen::left_stack).
pub fn readout_area(
    c: &Cursors,
    kind: Kind,
    s: &Scale,
    place: Place,
    label_last_row: Option<i32>,
) -> Option<Area> {
    readout_box(c, kind, &readouts(c, kind, s), place, label_last_row)
}

/// `readout_area` of the already formatted `lines` (`readouts`).
fn readout_box(
    c: &Cursors,
    kind: Kind,
    lines: &[Text24; 4],
    place: Place,
    label_last_row: Option<i32>,
) -> Option<Area> {
    let n = lines.iter().filter(|l| !l.as_str().is_empty()).count() as i32;
    (n > 0).then(|| {
        let (x0, x1) = place_cols(lines, place);
        let y0 = right_top_below(label_last_row)
            .filter(|_| place != Place::Left)
            .unwrap_or_else(|| readout_top(c, kind, 12 * n));
        Area { x0, x1, y0, y1: y0 + 12 * n - 1 }
    })
}

/// First and last column of the readout box with `lines` at `place`.
#[inline(never)] // one body for the three places tried and the box itself
fn place_cols(lines: &[Text24; 4], place: Place) -> (i32, i32) {
    let w = lines.iter().map(|l| crate::draw::text_width(l.as_str())).max().unwrap_or(0);
    let x0 = match place {
        Place::Left => COL_MIN + 2,
        Place::Right => COL_MAX - 1 - w,
        Place::Centre => (COL_MIN + COL_MAX - w) / 2,
    };
    (x0, x0 + w - 1)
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

/// The place of the readout box: the first of top left, top right and top centre with no active
/// upright line in its columns, so the box never hides a line being moved. Voltage lines are full
/// width: the box moves down instead (`readout_top`), never sideways.
pub fn readout_place(c: &Cursors, kind: Kind, s: &Scale, active: Active) -> Place {
    if kind.upright() { place_of(c, &readouts(c, kind, s), active) } else { Place::Left }
}

/// `readout_place` of the already formatted `lines` (`readouts`) of upright lines.
fn place_of(c: &Cursors, lines: &[Text24; 4], active: Active) -> Place {
    let clear = |place: &Place| {
        let (x0, x1) = place_cols(lines, *place);
        !(0..2).any(|i| active.has(i) && (x0 - 1..=x1 + 1).contains(&c.cols[i]))
    };
    [Place::Left, Place::Right].into_iter().find(clear).unwrap_or(Place::Centre)
}

/// The active line solid, the inactive one dashed (2 on, 2 off), line ends labelled "A"/"B" (both
/// kinds) in small text at the top (upright) / left (voltage) end, the readout box top left or,
/// while an active line is inside its columns, top right or centre (`readout_place`).
///
/// `focused`: while the CURSOR focus is set the readout box is the selected box, light grey with
/// black text (as the channel box, main_screen). `label_last_row` = the last row of the label block
/// shown at the top right (fft_label::last_row; None = no label block): a readout box beside the
/// left place sits right below that block.
pub fn draw_stacked(
    f: &mut Frame,
    c: &Cursors,
    kind: Kind,
    (s, work): (&Scale, impl BandWork),
    active: Active,
    focused: bool,
    label_last_row: Option<i32>,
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
    // The readout box rows follow from the kind alone (the texts only set its width): no row of
    // this band, no format.
    let box_rows = 12 * readout_lines(kind);
    let box_top = readout_top(c, kind, box_rows);
    // the box may sit under the label block instead (beside the left place, upright lines
    // only): that decision needs the texts, so the band guard takes both places
    let below_label = right_top_below(label_last_row).filter(|_| upright);
    if !f.rows_hit(box_top, box_top + box_rows - 1)
        && !below_label.is_some_and(|top| f.rows_hit(top, top + box_rows - 1))
    {
        return;
    }
    let (fill, ink) =
        if focused { (crate::look::SELECT_FILL, Code::BLACK) } else { (carbon::SURFACE, code) };
    let lines = work.format(|| readouts(c, kind, s));
    let place = if upright { place_of(c, &lines, active) } else { Place::Left };
    let Some(area) = readout_box(c, kind, &lines, place, label_last_row) else { return };
    if focused {
        rect(f, area, fill);
    }
    for (i, line) in lines.iter().enumerate().filter(|(_, l)| !l.as_str().is_empty()) {
        // fresh look: each line fills the box width, its value ends at the box's right edge
        // (draw::slot_cell)
        crate::draw::slot_cell(
            f,
            line.as_str().split_at(LABEL_LEN[i]),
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

    /// The guard of `draw_stacked` assumes `readout_area` covers `readout_lines` rows from
    /// `readout_top`.
    #[test]
    fn readout_rows_follow_from_the_kind() {
        let (c, sc) = (
            Cursors::default(),
            Scale {
                tb_ps: 1_000_000,
                trig_col: 160,
                vdiv_uv: [1_000_000; 2],
                zero_row: [69, 169],
                amp: [false; 2],
                spectrum: None,
            },
        );
        for kind in [CH1_V, CH2_V, Kind::Time] {
            let a = readout_area(&c, kind, &sc, Place::Left, None).unwrap();
            let h = 12 * readout_lines(kind);
            assert_eq!((a.y0, a.y1), (readout_top(&c, kind, h), readout_top(&c, kind, h) + h - 1));
        }
        assert_eq!(readout_lines(Kind::None), 0);
    }

    /// With no cursors there is no box: no rows, and the FFT range text keeps its own first row (an
    /// empty box must not push it).
    #[test]
    fn no_cursors_leave_the_left_stack_alone() {
        assert_eq!(readout_rows(&Cursors::default(), Kind::None), None);
        let mut user = crate::menu::UserSettings::new();
        user.set(Setting::CursorType, 0);
        let c = Cursors::default();
        let tops = crate::screen::left_tops(Kind::None, &c, true, &crate::refs::RefShown::new());
        assert_eq!(tops, (crate::main_screen::RANGE_TOP, crate::main_screen::REF_INFO_ROW));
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
            trig_col: i64::from(COL_CENTRE),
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

    // ---- active solid / inactive dashed, "A"/"B" ends, the readout box dodges ----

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

    /// Both lines active, one under the left place and one under the right place: the box stands
    /// between them and covers neither line, with and without a label block at the top right.
    #[test]
    fn readout_box_covers_neither_of_two_active_time_lines() {
        for (cols, label) in [([30, 30], None), ([30, 30], Some(56)), ([5, 60], None)] {
            let c = Cursors { cols: [COL_MIN + cols[0], COL_MAX - cols[1]], ..Cursors::default() };
            let img = crate::tests::image(|b| {
                draw_stacked(b, &c, Kind::Time, (&scale(), Direct), Active::Both, false, label);
            });
            for col in c.cols {
                // the first rows hold the end labels, which stand beside the line
                let hidden = (ROW_MIN..=ROW_MAX)
                    .filter(|&y| img.get(col as usize, y as usize) != colour(Kind::Time));
                assert_eq!(
                    hidden.count(),
                    0,
                    "cols {:?}: hidden rows of the line at {col}",
                    c.cols
                );
            }
        }
    }

    /// The readout background (PANEL) fills the box area, top left or top right.
    fn box_at(img: &crate::Image, c: &Cursors, kind: Kind, place: Place) -> bool {
        let a = readout_area(c, kind, &scale(), place, None).unwrap();
        let n = (a.y0..=a.y1)
            .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get(x as usize, y as usize) == carbon::SURFACE)
            .count();
        n > 100
    }

    #[test]
    fn readout_box_moves_top_right_while_the_active_time_line_is_inside_its_columns() {
        let c = Cursors::default();
        assert!(
            box_at(&render(&c, CH1_V, Active::A), &c, CH1_V, Place::Left),
            "lines clear of the box: top left"
        );
        // voltage lines are full width: the box never moves sideways, whatever the line row
        for row in [ROW_MIN, ROW_MIN + 20, ROW_CENTRE, ROW_MAX] {
            let mut v = Cursors::default();
            v.rows[0] = row;
            assert!(readout_place(&v, CH1_V, &scale(), Active::A) == Place::Left, "row {row}");
        }
        // time line inside the box columns
        let mut t = Cursors::default();
        t.cols[1] = COL_MIN + 30;
        assert!(readout_place(&t, Kind::Time, &scale(), Active::B) == Place::Right);
        assert!(box_at(&render(&t, Kind::Time, Active::B), &t, Kind::Time, Place::Right));
        assert!(readout_place(&t, Kind::Time, &scale(), Active::A) == Place::Left);
        // AB: either line counts
        assert!(readout_place(&t, Kind::Time, &scale(), Active::Both) == Place::Right);
        // a line on the box's first or last column hides under it: dodge; two columns beside the
        // box: no (the box width follows the line values, so the area is taken per position)
        for col in COL_MIN..=COL_MAX {
            t.cols[1] = col;
            let a = readout_area(&t, Kind::Time, &scale(), Place::Left, None).unwrap();
            if (a.x0..=a.x1).contains(&col) {
                assert!(
                    readout_place(&t, Kind::Time, &scale(), Active::B) == Place::Right,
                    "line on col {col} inside the box {}..={}",
                    a.x0,
                    a.x1
                );
            } else if col < a.x0 - 1 || col > a.x1 + 1 {
                assert!(
                    readout_place(&t, Kind::Time, &scale(), Active::B) == Place::Left,
                    "line on col {col} beside the box {}..={}",
                    a.x0,
                    a.x1
                );
            }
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
                    let a = readout_area(&c, CH1_V, &scale(), Place::Left, None).unwrap();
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
        let a = readout_area(&c, CH1_V, &scale(), Place::Left, None).unwrap();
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
        assert_eq!((d.cols, d.rows), ([110, 210], [69, 169]));
        assert_eq!(READOUT_TOP, 22);
        assert_eq!(readout_area(&d, Kind::Time, &scale(), Place::Left, None).unwrap().y0, 22);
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
        for (v, kind) in [(0, Kind::None), (1, CH1_V), (2, CH2_V), (3, Kind::Time)] {
            user.set(Setting::CursorType, v);
            assert_eq!(Kind::from_menu(&user), kind, "Cursor type {v}");
        }
        let c = Cursors::default();
        let img = |kind| render(&c, kind, Active::Both);
        let on_line = [
            (CH1_V, img(CH1_V).get(100, c.rows[0] as usize), carbon::CH1),
            (CH2_V, img(CH2_V).get(100, c.rows[0] as usize), carbon::CH2),
            (Kind::Time, img(Kind::Time).get(c.cols[0] as usize, 100), crate::look::CURSOR_TIME),
        ];
        for (kind, got, want) in on_line {
            assert_eq!((colour(kind), got), (want, want), "{kind:?}");
        }
        assert!(
            carbon::CH1 != carbon::CH2
                && carbon::CH2 != crate::look::CURSOR_TIME
                && carbon::CH1 != crate::look::CURSOR_TIME
        );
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

    /// The voltage readout box (36 rows) sits at the first of: top 22, bottom 183, just below line
    /// A (row + 11), just below line B; each place needs 10 free rows to both lines and rows
    /// 22..=218.
    #[test]
    fn voltage_readout_box_row_follows_the_clearance_rule() {
        for (rows, want) in [
            ([69, 169], 22),
            ([68, 169], 22),  // box ends on 57: 10 free rows above the line at 68
            ([67, 169], 183), // 9 free rows only: the top place fails
            ([60, 169], 183),
            ([60, 120], 183),
            ([30, 40], 183),
            ([60, 172], 183), // box starts 11 rows below the line at 172
            ([60, 173], 71),  // 10 rows: the bottom place fails, just below line A (60 + 11)
            ([60, 180], 71),
            ([173, 60], 71), // below line A would end on row 219: line B
            ([180, 60], 71),
            ([67, 173], 78), // top and bottom fail: just below line A (67 + 11)
            ([173, 67], 78), // line A's place ends on row 219: just below line B
        ] {
            let c = Cursors { rows, ..Cursors::default() };
            assert_eq!(readout_top(&c, CH1_V, 36), want, "lines {rows:?}");
            assert_eq!(readout_rows(&c, CH2_V), Some((want, want + 35)), "lines {rows:?}");
        }
    }

    /// The box sits 2 px inside the frame lines on both sides and is as wide as its widest text.
    #[test]
    fn readout_box_sits_2px_from_both_frames() {
        let c = Cursors::default();
        for kind in [CH1_V, CH2_V, Kind::Time] {
            let (l, r) = (
                readout_area(&c, kind, &scale(), Place::Left, None).unwrap(),
                readout_area(&c, kind, &scale(), Place::Right, None).unwrap(),
            );
            assert_eq!((l.x0, r.x1), (13, 308), "{kind:?}: frames at cols 10 and 311");
            let widest = readouts(&c, kind, &scale())
                .iter()
                .map(|t| crate::draw::text_width(t.as_str()))
                .max()
                .unwrap();
            assert_eq!(
                (l.x1 - l.x0 + 1, r.x1 - r.x0 + 1),
                (widest, widest),
                "{kind:?}: as wide as the widest line"
            );
        }
    }

    /// Writes the picture renders when HDS_RENDER_DIR is set (PPM; the caller converts to PNG).
    #[test]
    fn write_renders_when_asked() {
        let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
        let mut dodge = Cursors::default();
        dodge.rows[0] = ROW_MIN + 20;
        for (name, c, kind, active) in [
            ("cursor_active_a", Cursors::default(), CH1_V, Active::A),
            ("cursor_active_b", Cursors::default(), CH1_V, Active::B),
            ("cursor_time_active_a", Cursors::default(), Kind::Time, Active::A),
            ("cursor_dodging_box", dodge, CH1_V, Active::A),
        ] {
            let img = crate::tests::image(|b| {
                crate::main_screen::draw(b, &crate::main_screen::REFERENCE_VIEW);
                draw_stacked(b, &c, kind, (&scale(), Direct), active, false, None);
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
    }
}
