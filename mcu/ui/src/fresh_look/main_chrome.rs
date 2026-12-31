//! The fresh-look chrome of the scope main screen (pixel reference `uirender --fresh-check`): top
//! strip (state pill, sample rate, record length, memory bar, trigger delay, USB + battery), the
//! left zero markers, the right level marker, the trigger-time marker and the four bottom status
//! cells (CH1, CH2, HOR, TRIG; identity bar + body, the focused cell filled with its identity
//! colour). One focus colour per cell role: every focus mark of a role (status cell body, the HOR /
//! TRIG delay chip) takes that role's identity colour with black ink. Palette = `crate::carbon`,
//! text = the fresh-look faces of `crate::face`.

use crate::carbon::{CH1, CH2, GREEN, GREY1, GREY2, GROUND, LINE, ORANGE, RED};
use crate::draw::{Area, KEY_AREA, hline, outline, px, rect, vline};
use crate::face::{self, FACE_M, FACE_S};
use crate::main_screen::{Coupling, MainView, Pill, Plot, PowerShown, Quantity};
use crate::{Code, Frame};
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;

/// The memory bar's record line: columns of the first and the last record sample (`main_screen`
/// bar_col).
pub const MEMORY_LINE: (i32, i32) = (122, 221);
/// Text groups (`main_screen::TextBlocks`): the timebase / sample rate text is drawn in the top bar
/// (true) or the bottom bar (false).
pub const TIMEBASE_IN_TOP: bool = false;
pub const RATE_IN_TOP: bool = true;
/// The SI prefix table of every `live()` chrome text of this look (`quantity::chrome3`: rate, V/div
/// scale, trigger level, Math scale; `quantity::look_eng4`: trigger delay;
/// `quantity::timebase_text`: the micro of the timebase label). Unit rule: number, prefix and unit
/// with no gap, micro = the Greek mu (U+03BC): "1.00V", "400mV", "250kSa/s", "500.0μs", "500μs",
/// "10.0kV^2"; the no-prefix group is empty ("250Sa/s").
pub const CHROME_PREFIX: [&str; 8] = ["p", "n", "μ", "m", "", "k", "M", "G"];
/// The zero of the `live()` chrome texts (trigger level, T offset): the no-prefix group, "0.00V" /
/// "0.000s" (a zero shows no pico prefix).
pub const CHROME_ZERO: crate::text::ZeroStyle = crate::text::ZeroStyle::NoPrefix;

/// Baseline of every text of the top strip rows 2..=16 (state pill, sample rate, record length,
/// trigger delay; the DMM page state and range texts, the GEN page output note): the S face's cap
/// height sits centred on the pill rows.
pub(crate) const STRIP_BASE: i32 = 13;
/// The rows (y0, y1) a text on `STRIP_BASE` can ink: the S face's cap to its descender.
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub(crate) const STRIP_ROWS: (i32, i32) = (STRIP_BASE - 11, STRIP_BASE + 3);

const WHITE: Code = Code::WHITE;
const BLACK_INK: Code = Code::BLACK;
/// Identity colour of status cell k (CH1, CH2, HOR, TRIG).
const IDENT: [Code; 4] = [CH1, CH2, GREY2, ORANGE];
/// First row of the bottom status cells (identity bar 221..=222, body 223..=239).
const CELLS_Y: i32 = 221;
/// First row of the status cells while a menu is open (cells 196..=214 between the menu tab and the
/// tray; `menu_cells`).
const MENU_CELLS_Y: i32 = 196;
/// The fresh look draws the status cells at the menu stage while a menu is open (`screen::draw`).
pub const MENU_CELLS: bool = true;

/// A triangle: row `y0 + i` is `widths[i]` wide, centred on `cx`.
pub(crate) fn triangle(f: &mut Frame, cx: i32, y0: i32, widths: &[i32], c: Code) {
    for (i, w) in widths.iter().enumerate() {
        hline(f, cx - w / 2, cx + w / 2, y0 + i as i32, c);
    }
}

/// Coupling symbol, 7 x 3 px from (x, y): DC = line over dashes, AC = wave, GND = ground bars
/// (today's shapes).
fn coupling_icon(f: &mut Frame, x: i32, y: i32, c: Coupling, ink: Code) {
    match c {
        Coupling::Dc => {
            hline(f, x, x + 6, y, ink);
            for i in 0..4 {
                px(f, x + 2 * i, y + 2, ink);
            }
        }
        Coupling::Ac => {
            for i in 0..7 {
                px(f, x + i, y + [1, 0, 0, 1, 2, 2, 1][i as usize], ink);
            }
        }
        Coupling::Gnd => {
            hline(f, x, x + 6, y, ink);
            hline(f, x + 2, x + 4, y + 2, ink);
        }
    }
}

/// Edge symbol 7 x 10 px from (x, y): rising = low left, high right with an arrowhead on the
/// vertical (rows y+3 / y+4 / y+5 of widths 1 / 3 / 5 centred on x+3, tip up); falling mirrored
/// (rows y+6 / y+5 / y+4, tip down).
fn edge_icon(f: &mut Frame, x: i32, y: i32, rising: bool, ink: Code) {
    let (low, high) = if rising { (x, x + 6) } else { (x + 6, x) };
    vline(f, x + 3, y, y + 9, ink);
    hline(f, low.min(x + 3), low.max(x + 3), y + 9, ink);
    hline(f, high.min(x + 3), high.max(x + 3), y, ink);
    for i in 0..3 {
        let row = if rising { y + 3 + i } else { y + 6 - i };
        hline(f, x + 3 - i, x + 3 + i, row, ink);
    }
}

/// The pill shape: x0..=x1, rows 2..=16 filled with `c`, the 4 corner pixels cut (GROUND).
fn cut_corner_box(f: &mut Frame, x0: i32, x1: i32, c: Code) {
    let (y0, y1) = (STATE_PILL.y0, STATE_PILL.y1);
    rect(f, Area { x0, x1, y0, y1 }, c);
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        px(f, x, y, GROUND);
    }
}

/// The state pill x0..=x1, rows 2..=16, the 4 corner pixels cut, the ink of `text` centred on the
/// pill columns (as many blank columns left as right; also the DMM / GEN page label and the GEN
/// output pill).
pub(crate) fn pill(f: &mut Frame, x0: i32, x1: i32, fill_c: Code, text: &str, ink: Code) {
    cut_corner_box(f, x0, x1, fill_c);
    face::text(f, FACE_S, text, tab_tag_pen(FACE_S, text, (x0, x1)), STRIP_BASE, ink);
}

/// The WAIT state pill: the pill outline only (1 px border in `c`, the 4 corners cut), GROUND
/// inside, `text` in `c` (ink centred as `pill`).
fn outlined_pill(f: &mut Frame, x0: i32, x1: i32, c: Code, text: &str) {
    cut_corner_box(f, x0, x1, c);
    rect(f, Area { x0: x0 + 1, x1: x1 - 1, y0: 3, y1: 15 }, GROUND);
    face::text(f, FACE_S, text, tab_tag_pen(FACE_S, text, (x0, x1)), STRIP_BASE, c);
}

/// The trigger delay text ends here in every state (chip or not): last pen position + 1 (the widest
/// "-999.9ms" starts at 239).
pub(crate) const DELAY_END: i32 = 283;

/// First row of the trigger-time marker (a downward triangle of 5 rows).
const TIME_MARKER_Y: i32 = 20;
/// The last row of the top bar (the plot frame is row 19): `top_strip` and the DMM / GEN head lines
/// draw nothing below.
pub(crate) const TOP_STRIP_END: i32 = 18;

/// Top strip rows 0..=18.
fn top_strip(f: &mut Frame, v: &MainView) {
    match v.pill {
        Pill::Trig => pill(f, STATE_PILL.x0, STATE_PILL.x1, GREEN, v.mode, BLACK_INK),
        Pill::Wait => outlined_pill(f, STATE_PILL.x0, STATE_PILL.x1, ORANGE, v.mode),
        Pill::Stop => pill(f, STATE_PILL.x0, STATE_PILL.x1, RED, v.mode, WHITE),
    }
    // record length at x 98, or 3 px after a wider rate text ("5.00MSa/s" ends at 98)
    let rate_end = 46 + face::text(f, FACE_S, v.sample_rate, 46, STRIP_BASE, GREY2);
    face::text(f, FACE_S, v.record_len, (rate_end + 3).max(98), STRIP_BASE, GREY1);
    // memory bar: record line, end caps, shown window, trigger tick
    let (m0, m1) = MEMORY_LINE;
    hline(f, m0, m1, 9, GREY1);
    vline(f, m0, 6, 12, GREY1);
    vline(f, m1, 6, 12, GREY1);
    rect(f, Area { x0: v.window.0, x1: v.window.1, y0: 8, y1: 10 }, WHITE);
    if v.trig_pos_shown {
        triangle(f, v.trig_col_bar, 3, &[7, 5, 3, 1], ORANGE);
    }
    // delay: HOR / TRIG focus chips the delay in that cell role's identity colour (one focus colour
    // per role, the same fill as its focused status cell body), black ink
    let (chip, tag_ink, val_ink) = match v.focus {
        Focus::Horizontal => (Some(IDENT[2]), BLACK_INK, BLACK_INK),
        Focus::Trigger => (Some(IDENT[3]), BLACK_INK, BLACK_INK),
        _ => (None, ORANGE, WHITE),
    };
    if let Some(c) = chip {
        cut_corner_box(f, 226, 284, c);
    }
    face::text(f, FACE_S, "T", 228, STRIP_BASE, tag_ink);
    face::text_r(f, FACE_S, v.trig_delay, DELAY_END, STRIP_BASE, val_ink);
    power_icons(f, &v.power);
}

/// USB plug + battery (today's geometry, cols 287..=315, rows 4..=15): the top-bar power symbol of
/// every fresh page (scope strip, DMM, GEN).
pub(crate) fn power_icons(f: &mut Frame, v: &PowerShown) {
    if v.external {
        vline(f, 290, 4, 15, WHITE);
        hline(f, 289, 291, 5, WHITE);
        vline(f, 287, 7, 9, WHITE);
        vline(f, 293, 7, 8, WHITE);
        hline(f, 287, 293, 10, WHITE);
        hline(f, 289, 291, 15, WHITE);
    }
    let body = if v.battery_bars.is_some() { WHITE } else { GREY1 };
    outline(f, Area { x0: 296, x1: 313, y0: 5, y1: 14 }, body);
    rect(f, Area { x0: 314, x1: 315, y0: 7, y1: 12 }, body);
    let bars = i32::from(v.battery_bars.unwrap_or(0).min(4));
    let colour = if bars <= 1 { RED } else { GREEN };
    for b in 0..bars {
        rect(f, Area { x0: 298 + 4 * b, x1: 300 + 4 * b, y0: 7, y1: 12 }, colour);
    }
    if v.low_battery_off {
        rect(f, Area { x0: 297, x1: 312, y0: 6, y1: 13 }, RED);
    } else if v.low_battery_warn {
        // '!' (only below the lowest bar level, where the body holds no bars)
        rect(f, Area { x0: 304, x1: 305, y0: 7, y1: 10 }, RED);
        rect(f, Area { x0: 304, x1: 305, y0: 12, y1: 12 }, RED);
    }
    if v.external {
        for (i, y) in (6..=13).enumerate() {
            let x = 306 - i as i32 / 2;
            hline(f, x, x + 1, y, WHITE);
        }
    }
}

/// Rows of a channel zero marker above and below its centre row (the tab, rows row-5..=row+5):
/// `main_screen` marker_row clamps the centre row by it, so the whole marker stays inside the trace
/// area at either clamp end.
pub const ZERO_MARKER_HALF: i32 = 5;
/// Rows of the trigger level marker above and below its centre row (the tab, rows row-5..=row+5),
/// as `ZERO_MARKER_HALF`.
pub const LEVEL_MARKER_HALF: i32 = 5;
/// Columns of a zero marker's tab body: 8 wide, then the bevel col 8 and the pointer col 9 (the
/// body 0..=8 with the tag centred on it mirrors the level marker's 311..=319; the "M" ink is cols
/// 1..=7, blank cols 0 and 8).
const ZERO_TAB: (i32, i32) = (0, 7);

/// First and last ink column of `s` in `face` with the pen at 0, from the glyph boxes (no bitmap
/// walk); (0, -1) = no ink.
pub(crate) fn ink_cols(face: &face::PFont, s: &str) -> (i32, i32) {
    let (mut pen, mut lo, mut hi) = (0, i32::MAX, i32::MIN);
    for ch in s.chars() {
        if let Some(g) = face.glyph(ch) {
            if g.w > 0 {
                lo = lo.min(pen + i32::from(g.dx));
                hi = hi.max(pen + i32::from(g.dx) + i32::from(g.w) - 1);
            }
            pen += i32::from(g.adv);
        }
    }
    if lo > hi { (0, -1) } else { (lo, hi) }
}

/// Row pitch of two stacked zero tabs: edge to edge, as two markers exactly 11 rows apart are drawn
/// unstacked.
const ZERO_TAB_PITCH: i32 = 2 * ZERO_MARKER_HALF + 1;

/// A shown zero marker.
#[derive(Clone, Copy)]
struct ZeroMark<'a> {
    zero_row: i32,
    /// The centre row of the tab.
    tab_row: i32,
    tag: &'a str,
    colour: Code,
}

/// The zero markers of `v`: the shown channels' at their zero rows and the Math trace's "M" at the
/// screen centre. Tabs closer than `ZERO_TAB_PITCH` stack edge to edge in the order of their rows
/// (equal rows: CH1, CH2, Math from the top), centred on their zero rows inside the trace area, and
/// the pointers split at the middle row between neighbours; else each tab sits on its row.
fn zero_markers(f: &mut Frame, v: &MainView) {
    use crate::cursor::{ROW_CENTRE, ROW_MAX, ROW_MIN};
    let mark = |zero_row, tag, colour| ZeroMark { zero_row, tab_row: zero_row, tag, colour };
    let mut marks = [mark(ROW_CENTRE, "M", crate::fft_label::MATH_INK); 3];
    let mut n = 0;
    for (k, ch) in v.ch.iter().enumerate() {
        if ch.on && v.plot.has_level_rows(k) {
            marks[n] = mark(ch.zero_row, ch.tag, IDENT[k]);
            n += 1;
        }
    }
    let marks = &mut marks[..n + usize::from(v.plot == Plot::TracesMath)];
    for i in [1, 2, 1] {
        if i < marks.len() && marks[i].zero_row < marks[i - 1].zero_row {
            marks.swap(i, i - 1);
        }
    }
    // each round halves what is left of an overlap: three part any three tabs
    let last = marks.len() as i32 - 1;
    for _ in 0..3 {
        for i in 1..marks.len() {
            let overlap = ZERO_TAB_PITCH - (marks[i].tab_row - marks[i - 1].tab_row);
            if overlap > 0 {
                marks[i - 1].tab_row -= overlap / 2;
                marks[i].tab_row = marks[i - 1].tab_row + ZERO_TAB_PITCH;
            }
        }
        for (i, m) in (0..).zip(marks.iter_mut()) {
            m.tab_row = m
                .tab_row
                .max(ROW_MIN + ZERO_MARKER_HALF + i * ZERO_TAB_PITCH)
                .min(ROW_MAX - ZERO_MARKER_HALF - (last - i) * ZERO_TAB_PITCH);
        }
    }
    let mut first = i32::MIN;
    for (i, m) in marks.iter().enumerate() {
        let last = marks.get(i + 1).map_or(i32::MAX, |next| (m.zero_row + next.zero_row) / 2);
        zero_marker(f, m, (first, last));
        first = last.wrapping_add(1);
    }
}

/// Pen column that centres the ink of `s` in `face` on the columns `tab` = (first, last), both
/// inclusive (the zero tab `ZERO_TAB` + bevel column, where the Math tag "M" is 7 columns of ink
/// inside 9 and keeps a blank column each side; the level tab `LEVEL_TAB`; the CH tag box of a
/// status cell).
pub(crate) fn tab_tag_pen(face: &face::PFont, s: &str, tab: (i32, i32)) -> i32 {
    let (lo, hi) = ink_cols(face, s);
    let (t0, t1) = tab;
    t0 + (t1 - t0 + 1 - (hi - lo + 1)) / 2 - lo
}

/// Columns of the trigger level marker's tab: 8 wide, the H1 S "T" ink is 7 columns (cols 312..=318
/// by `tab_tag_pen`), so the last tab column (319) is the blank column right of the T; the blank
/// column left of it is the pointer column 311 (the T does not fill the tab edge to edge).
pub(crate) const LEVEL_TAB: (i32, i32) = (312, 319);
/// The trigger-state pill in every state; the host scope check masks this live state.
pub const STATE_PILL: Area = Area { x0: 2, x1: 41, y0: 2, y1: 16 };

/// A zero marker: tab body cols 0..=7 and bevel col 8 round the tab row, the tag in black,
/// the pointer col 9 on the zero row (run on to the tab's bevel rows when stacked) inside the rows
/// `lo..=hi`.
fn zero_marker(f: &mut Frame, mark: &ZeroMark, (lo, hi): (i32, i32)) {
    let &ZeroMark { zero_row: row, tab_row: tab, tag, colour: c } = mark;
    let (y0, y1) = ((row - 1).min(tab + 4).max(lo), (row + 1).max(tab - 4).min(hi));
    // the tab and its tag (rows tab - HALF ..= tab + 6) and the pointer rows
    let (top, bottom) = (tab - ZERO_MARKER_HALF, tab + ZERO_MARKER_HALF.max(6));
    let (top, bottom) = if y0 <= y1 { (top.min(y0), bottom.max(y1)) } else { (top, bottom) };
    if !f.rows_hit(top, bottom) {
        return;
    }
    rect(
        f,
        Area {
            x0: ZERO_TAB.0,
            x1: ZERO_TAB.1,
            y0: tab - ZERO_MARKER_HALF,
            y1: tab + ZERO_MARKER_HALF,
        },
        c,
    );
    vline(f, ZERO_TAB.1 + 1, tab - 4, tab + 4, c);
    if y0 <= y1 {
        vline(f, ZERO_TAB.1 + 2, y0, y1, c);
    }
    face::text(
        f,
        FACE_S,
        tag,
        tab_tag_pen(FACE_S, tag, (ZERO_TAB.0, ZERO_TAB.1 + 1)),
        tab + 4,
        BLACK_INK,
    );
}

/// The trigger level marker: tab cols 312..=319 rows row-5..=row+5, the pointer col 311 rows
/// row-4..=row+4 (cut corners, the T's 8 rows are row-4..=row+3; col 311 is the graticule frame
/// line, the marker's only pixels inside the plot), "T" in black with its ink (cols 312..=318)
/// centred in the tab.
fn level_marker(f: &mut Frame, row: i32) {
    if !f.rows_hit(row - LEVEL_MARKER_HALF, row + LEVEL_MARKER_HALF) {
        return;
    }
    vline(f, 311, row - 4, row + 4, ORANGE);
    rect(
        f,
        Area {
            x0: LEVEL_TAB.0,
            x1: LEVEL_TAB.1,
            y0: row - LEVEL_MARKER_HALF,
            y1: row + LEVEL_MARKER_HALF,
        },
        ORANGE,
    );
    face::text(f, FACE_S, "T", tab_tag_pen(FACE_S, "T", LEVEL_TAB), row + 4, BLACK_INK);
}

/// Rows of the markers at the top edge of an X-Y figure: the tab (10 rows), the bevel row, the
/// pointer row. They end above the texts of the plot (`fft_label::ROW_TOP`); the one-line readouts
/// at the top right are drawn over them and leave their first two rows.
pub(crate) const XY_MARKER_ROWS: (i32, i32) = (crate::cursor::ROW_MIN, crate::cursor::ROW_MIN + 11);
const _: () = assert!(XY_MARKER_ROWS.1 < crate::fft_label::ROW_TOP);
/// Columns of such a tab left and right of its centre, and the pitch of two edge to edge.
const XY_TAB_HALF: i32 = 4;
const XY_TAB_PITCH: i32 = 2 * XY_TAB_HALF + 1;

/// A marker at the top edge of an X-Y figure.
#[derive(Clone, Copy)]
struct XyMark<'a> {
    col: i32,
    tag: &'a str,
    colour: Code,
}

/// The markers of CH1 at the top edge of an X-Y figure: CH1 = 0 and the trigger level of source
/// CH1. Tabs closer than their width stand edge to edge (equal columns: CH1 left) and the pointers
/// split at the middle column, as `zero_markers` does with rows.
fn xy_markers(f: &mut Frame, v: &MainView) {
    let zero = XyMark { col: v.zero_col, tag: v.ch[0].tag, colour: IDENT[0] };
    let level = XyMark { col: v.trig_level_col, tag: "T", colour: ORANGE };
    match (v.ch[0].on, v.trig_source == ChannelId::Ch1) {
        (true, true) => {
            let (a, b) = if level.col < zero.col { (level, zero) } else { (zero, level) };
            let overlap = (XY_TAB_PITCH - (b.col - a.col)).max(0);
            let tab = a.col - overlap / 2;
            let middle = (a.col + b.col) / 2;
            xy_marker(f, &a, tab, (i32::MIN, middle));
            xy_marker(f, &b, b.col.max(tab + XY_TAB_PITCH), (middle + 1, i32::MAX));
        }
        (true, false) => xy_marker(f, &zero, zero.col, (i32::MIN, i32::MAX)),
        (false, true) => xy_marker(f, &level, level.col, (i32::MIN, i32::MAX)),
        (false, false) => {}
    }
}

/// One of them: the tab centred on column `tab`, its pointer on the marker's column (run on to the
/// tab's bevel when that stands aside) inside the columns `lo..=hi`.
fn xy_marker(f: &mut Frame, mark: &XyMark, tab: i32, (lo, hi): (i32, i32)) {
    let &XyMark { col, tag, colour } = mark;
    let (y0, y1) = XY_MARKER_ROWS;
    let (x0, x1) = (tab - XY_TAB_HALF, tab + XY_TAB_HALF);
    rect(f, Area { x0, x1, y0, y1: y1 - 2 }, colour);
    hline(f, x0 + 1, x1 - 1, y1 - 1, colour);
    let (p0, p1) = ((col - 1).min(x1 - 1).max(lo), (col + 1).max(x0 + 1).min(hi));
    if p0 <= p1 {
        hline(f, p0, p1, y1, colour);
    }
    face::text(f, FACE_S, tag, tab_tag_pen(FACE_S, tag, (x0, x1)), y1 - 2, BLACK_INK);
}

/// Pen columns of the TRIG cell's level text relative to the cell (x0+12 ..= x0+61, 50 columns):
/// the number in the M face and the SI prefix + unit in the S face on the M baseline at every level
/// text the format can produce, so the face never flips while the level knob turns. The widest
/// split text "-20.0mV" is 50 pen columns (M "-20.0" + S "mV") and fills the slot exactly; its last
/// column is the blank right bearing of the S face's "V" (advance 8), so the ink ends at x0+60. The
/// coupling icon starts at x0+64 (the same 7 px right cell margin as the channel cells), so at
/// least 3 blank ink columns separate text and icon. The trigger source is not a digit: the edge
/// icon at x0+3 carries the source identity colour (CH1 / CH2), which frees the columns.
pub(crate) const LEVEL_SLOT: (i32, i32) = (12, 61);

/// Column of the TRIG cell's coupling icon relative to the cell (the icon is 7 columns wide, cell
/// width 78).
pub(crate) const TRIG_ICON_X: i32 = 64;

/// Pen column of a CH cell's scale text relative to the cell: at least 3 columns of the cell colour
/// separate the tag box (`CH_TAG_BOX`) from the value.
pub(crate) const SCALE_X: i32 = 14;
/// Columns of a CH cell's scale slot (x0+14..=x0+63, before the coupling icon at x0+64).
pub(crate) const SCALE_ROOM: i32 = 50;

/// Whether the number in M and the prefix + unit in S fit a slot of `room` columns.
#[inline(always)]
pub(crate) fn split_fits(number: &str, unit: &str, room: i32) -> bool {
    FACE_M.width(number) + FACE_S.width(unit) <= room
}

/// Draw a status-cell value from pen column `x` on `base` into a slot of `room` columns: the number
/// in M and the prefix + unit in S side by side on one baseline (the unit is smaller than the
/// number); returns the drawn width. Two tiers: that split when it fits; else the whole text in the
/// S face (a fallback tier; the widest split "-20.0" M + "mV" S is 50 pen columns, wider than a
/// 40-column slot; the TRIG level slot is 50 columns and never uses it).
fn value_text(f: &mut Frame, q: Quantity, x: i32, room: i32, base: i32, ink: Code) -> i32 {
    let number_face = if split_fits(q.number, q.unit, room) { FACE_M } else { FACE_S };
    let w = face::text(f, number_face, q.number, x, base, ink);
    w + face::text(f, FACE_S, q.unit, x + w, base, ink)
}

/// Columns of a CH status cell's tag box relative to the cell (cols x0+2..=x0+10; x0+9 would clip
/// the Math tag "M").
const CH_TAG_BOX: (i32, i32) = (2, 10);

/// The HOR cell's ETS tag and colour (`MainView::ets`; None = Off: the mode tag). The colour alone
/// tells filling from locked, so a focused cell keeps two inks.
pub(crate) fn ets_tag(
    st: scope_core::hold::EtsState,
    focused: bool,
) -> Option<(&'static str, Code)> {
    use scope_core::hold::EtsState;
    match st {
        EtsState::Off => None,
        EtsState::Fill => Some(("ETS", if focused { GREY1 } else { GREY2 })),
        EtsState::Lock => Some(("ETS", if focused { BLACK_INK } else { WHITE })),
        EtsState::Timeout => Some(("ETS?", if focused { BLACK_INK } else { ORANGE })),
    }
}

/// Pen column of the HOR cell's timebase label relative to the cell (the label ends at x0+60 at the
/// latest, clear of the "Sa" tag at x0+62).
pub(crate) const HOR_VALUE_X: i32 = 14;
/// Columns of the HOR cell's timebase slot (x0+14..=x0+60).
pub(crate) const HOR_VALUE_ROOM: i32 = 47;

/// Baselines of a status cell's text relative to the cell: the M face and the S face.
const CELL_BASE_M: i32 = 15;
const CELL_BASE_S: i32 = 14;
/// The HOR cell's mode tag relative to the cell: pen column, and the raised baseline that leaves
/// the rows below it to the low-pass icon.
const ACQ_TAG_X: i32 = 62;
const ACQ_TAG_BASE_LP: i32 = 12;
/// Right end of the HOR cell's ETS tag, and the gap before it that ends the timebase slot.
const ETS_TAG_END: i32 = 76;
const ETS_TAG_GAP: i32 = 2;

/// The HOR cell's content: "H", the timebase and one tag. The ETS tag replaces the mode tag and the
/// low-pass icon; it may be wider than their slot and shortens the timebase slot then.
fn hor_cell(f: &mut Frame, v: &MainView, (x0, y0): (i32, i32), focused: bool) {
    let ink = |c| if focused { BLACK_INK } else { c };
    let (m_base, s_base) = (y0 + CELL_BASE_M, y0 + CELL_BASE_S);
    face::text(f, FACE_S, "H", x0 + CELL_TEXT_X, s_base, ink(GREY2));
    let ets = ets_tag(v.ets, focused).map(|(tag, c)| (tag, c, ETS_TAG_END - FACE_S.width(tag)));
    let room = ets
        .map_or(HOR_VALUE_ROOM, |(_, _, pen)| HOR_VALUE_ROOM.min(pen - ETS_TAG_GAP - HOR_VALUE_X));
    value_text(f, v.timebase, x0 + HOR_VALUE_X, room, m_base, ink(WHITE));
    match ets {
        Some((tag, c, pen)) => {
            face::text(f, FACE_S, tag, x0 + pen, s_base, c);
        }
        None if v.acq_lp => {
            let (x, base) = (x0 + ACQ_TAG_X, y0 + ACQ_TAG_BASE_LP);
            face::text(f, FACE_S, v.acq_tag, x, base, ink(GREY2));
            low_pass_icon(f, x, base + 1, ink(GREY2));
        }
        None => {
            face::text(f, FACE_S, v.acq_tag, x0 + ACQ_TAG_X, s_base, ink(GREY2));
        }
    }
}

/// A low-pass roll-off, 14 columns by 4 rows from (x, y): flat, two steps down, flat.
fn low_pass_icon(f: &mut Frame, x: i32, y: i32, c: Code) {
    hline(f, x, x + 6, y, c);
    px(f, x + 7, y + 1, c);
    px(f, x + 8, y + 2, c);
    hline(f, x + 9, x + 13, y + 3, c);
}

/// Rows of a status cell relative to its first row: the identity bar 0..=1, the body 2..=18.
const CELL_BODY_END: i32 = 18;
/// Left pen column of the first text of a cell ("H", the CH tag, "OFF"), relative to the cell.
const CELL_TEXT_X: i32 = 3;
/// Rows of the GROUND box behind a focused cell's tag or edge icon, relative to the cell.
const TAG_BOX_ROWS: (i32, i32) = (4, 16);
/// Row of the coupling icon and the (x, y) of the edge icon, relative to the cell.
const COUPLING_ICON_Y: i32 = 8;
const EDGE_ICON_AT: (i32, i32) = (3, 5);

/// The GROUND box of a focused cell's tag column (cols `CH_TAG_BOX`).
fn tag_box(f: &mut Frame, (x0, y0): (i32, i32)) {
    let area = Area {
        x0: x0 + CH_TAG_BOX.0,
        x1: x0 + CH_TAG_BOX.1,
        y0: y0 + TAG_BOX_ROWS.0,
        y1: y0 + TAG_BOX_ROWS.1,
    };
    rect(f, area, GROUND);
}

/// A CH cell: the tag in the identity colour (on its own GROUND box when focused, the value stays
/// black), the scale and the coupling icon; an OFF channel shows its tag and "OFF" only, grey,
/// black when focused.
fn ch_cell(f: &mut Frame, v: &MainView, k: usize, at: (i32, i32), focused: bool) {
    let (x0, y0) = at;
    let (m_base, s_base) = (y0 + CELL_BASE_M, y0 + CELL_BASE_S);
    let ch = &v.ch[k];
    let ink = match (focused, ch.on) {
        (true, _) => BLACK_INK,
        (false, true) => WHITE,
        (false, false) => GREY1,
    };
    if !ch.on {
        let w = face::text(f, FACE_S, ch.tag, x0 + CELL_TEXT_X, s_base, ink);
        face::text(f, FACE_S, " OFF", x0 + CELL_TEXT_X + w, s_base, ink);
        return;
    }
    if focused {
        tag_box(f, at);
    }
    let pen = x0 + tab_tag_pen(FACE_S, ch.tag, CH_TAG_BOX);
    face::text(f, FACE_S, ch.tag, pen, s_base, IDENT[k]);
    value_text(f, ch.scale, x0 + SCALE_X, SCALE_ROOM, m_base, ink);
    coupling_icon(f, x0 + TRIG_ICON_X, y0 + COUPLING_ICON_Y, ch.coupling, ink);
}

/// The TRIG cell: the edge icon in the source's identity colour (on a GROUND box when focused), the
/// level and the coupling icon.
fn trig_cell(f: &mut Frame, v: &MainView, at: (i32, i32), focused: bool) {
    let (x0, y0) = at;
    let ink = if focused { BLACK_INK } else { WHITE };
    if focused {
        tag_box(f, at);
    }
    let (ex, ey) = EDGE_ICON_AT;
    edge_icon(f, x0 + ex, y0 + ey, v.rising, IDENT[v.trig_source.index()]);
    let (lo, hi) = LEVEL_SLOT;
    value_text(f, v.trig_level, x0 + lo, hi - lo + 1, y0 + CELL_BASE_M, ink);
    coupling_icon(f, x0 + TRIG_ICON_X, y0 + COUPLING_ICON_Y, v.trig_coupling, ink);
}

/// Bottom status cell k at row `y0`: identity bar y0..=y0+1, body y0+2..=y0+18.
fn status_cell(f: &mut Frame, v: &MainView, k: usize, y0: i32) {
    if !f.rows_hit(y0, y0 + CELL_BODY_END) {
        return;
    }
    let (x0, x1) = crate::softkeys::box_cols(k as i32);
    let off = k < 2 && !v.ch[k].on;
    let focused = match k {
        0 | 1 => v.selected() == Some(k),
        2 => v.focus == Focus::Horizontal,
        _ => v.focus == Focus::Trigger,
    };
    let bar = Area { x0, x1, y0, y1: y0 + 1 };
    rect(f, bar, if off { LINE } else { IDENT[k] });
    let body = Area { x0, x1, y0: y0 + 2, y1: y0 + CELL_BODY_END };
    rect(f, body, if focused { IDENT[k] } else { GROUND });
    match k {
        0 | 1 => ch_cell(f, v, k, (x0, y0), focused),
        2 => hor_cell(f, v, (x0, y0), focused),
        _ => trig_cell(f, v, (x0, y0), focused),
    }
}

/// Draw the whole main screen overlay for `v` (status cells at row 221 while no menu is open;
/// `menu_cells` else).
pub fn draw(f: &mut Frame, v: &MainView) {
    f.clear(GROUND);
    rect(f, KEY_AREA, Code::KEY);
    if f.rows_hit(0, TOP_STRIP_END) {
        top_strip(f, v);
    }
    zero_markers(f, v);
    if v.plot == Plot::Xy && f.rows_hit(XY_MARKER_ROWS.0, XY_MARKER_ROWS.1) {
        xy_markers(f, v);
    }
    if v.plot.is_time() || (v.plot == Plot::Xy && v.trig_source == ChannelId::Ch2) {
        level_marker(f, v.trig_level_row);
    }
    if v.plot.is_time() && v.trig_pos_shown && f.rows_hit(TIME_MARKER_Y, TIME_MARKER_Y + 4) {
        triangle(f, v.trig_time_col, TIME_MARKER_Y, &[9, 7, 5, 3, 1], ORANGE);
    }
    if !v.menu_open {
        for k in 0..4 {
            status_cell(f, v, k, CELLS_Y);
        }
    }
}

/// The open menu's status cells: GROUND over rows 196..=214, the four cells at row 196 (the same
/// `status_cell` as row 221). Drawn by `screen::draw` at the menu stage, after the cursors and the
/// measure readout.
pub fn menu_cells(f: &mut Frame, v: &MainView) {
    if !f.rows_hit(MENU_CELLS_Y, MENU_CELLS_Y + 18) {
        return;
    }
    rect(
        f,
        Area { x0: 0, x1: crate::WIDTH as i32 - 1, y0: MENU_CELLS_Y, y1: MENU_CELLS_Y + 18 },
        GROUND,
    );
    for k in 0..4 {
        status_cell(f, v, k, MENU_CELLS_Y);
    }
}

#[cfg(test)]
mod strip_tests {
    use super::*;

    /// Strip rate gap: a 9-char rate ("5.00MSa/s") and the record length keep >= 2 blank columns
    /// between them, and the record length still ends left of the memory line.
    #[test]
    fn rate_and_record_length_keep_a_gap() {
        let mut t = crate::main_screen::LiveText::new();
        let mut v = crate::main_screen::reference_view(&mut t);
        v.sample_rate = "5.00MSa/s";
        v.record_len = "64K";
        let img = crate::tests::image(|f| draw(f, &v));
        let img = &img;
        let cols = |c: Code| {
            (46..MEMORY_LINE.0 as usize).filter(move |&x| (0..19).any(|y| img.get(x, y) == c))
        };
        let rate_last = cols(GREY2).max().unwrap();
        let (rec_first, rec_last) = (cols(GREY1).min().unwrap(), cols(GREY1).max().unwrap());
        assert!(
            rec_first >= rate_last + 3,
            "rate ink ends {rate_last}, record ink starts {rec_first}"
        );
        assert!(rec_last < MEMORY_LINE.0 as usize - 1, "record ink ends {rec_last}");
    }
}
