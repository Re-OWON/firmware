//! The fresh-look chrome of the scope main screen (review 2026-12-17-ui-fresh-fable §2, user-approved r1_1 /
//! r1_2 at type T2; pixel reference `uirender --fresh-check` vs the saved product pictures mcu/host/ref/fresh_check): top strip (state
//! pill, sample rate, record length, memory bar, trigger delay, USB + battery), the left zero markers, the right level
//! marker, the trigger-time marker and the four bottom status cells (CH1, CH2, HOR, TRIG; identity bar + body, the
//! focused cell filled with its identity colour). One focus colour per cell role: every focus mark of a role (status
//! cell body, the HOR / TRIG delay chip) takes that role's identity colour with black ink. Palette = `crate::carbon`,
//! text = the T2 faces of `crate::face`.

use crate::carbon::{CH1, CH2, GREEN, GREY1, GREY2, GROUND, LINE, ORANGE, RED};
use crate::draw::{hline, outline, rect, vline, Area, KEY_AREA};
use crate::face::{self, T2};
use crate::main_screen::{acq_tag_lp, px, Coupling, MainView, Pill, PowerShown, MATH_TAG};
use crate::{Code, Frame};
use fpgamap::focus::Focus;

/// The memory bar's record line: columns of the first and the last record sample (`main_screen` bar_col).
pub const MEMORY_LINE: (i32, i32) = (122, 221);
/// Text groups (`main_screen::TextBlocks`): the timebase / sample rate text is drawn in the top bar (true) or the bottom
/// bar (false).
pub const TIMEBASE_IN_TOP: bool = false;
pub const RATE_IN_TOP: bool = true;
/// The SI prefix table of every `live()` chrome text of this look (`main_screen::chrome3`: rate, V/div scale, trigger level,
/// Math scale; `main_screen::look_eng4`: trigger delay; `main_screen::timebase_text`: the micro of the timebase label).
/// Unit rule: number, prefix and unit with no gap, micro = the Greek mu (U+03BC): "1.00V", "400mV",
/// "250kSa/s", "500.0μs", "500μs", "10.0kV^2"; the no-prefix group is empty ("250Sa/s").
pub const CHROME_PREFIX: [&str; 8] = ["p", "n", "μ", "m", "", "k", "M", "G"];
/// The zero of the `live()` chrome texts (trigger level, T offset): the no-prefix group, "0.00V" / "0.000s" (a zero
/// shows no pico prefix; of the shot-issues review).
pub const CHROME_ZERO: crate::text::ZeroStyle = crate::text::ZeroStyle::NoPrefix;

/// Baseline of every text of the top strip rows 2..=16 (state pill, sample rate, record length, trigger delay; the DMM
/// page state and range texts, the GEN page output note): the S face's cap height sits centred on the pill rows.
pub(crate) const STRIP_BASE: i32 = 13;

const WHITE: Code = Code::WHITE;
const BLACK_INK: Code = Code::BLACK;
/// Identity colour of status cell k (CH1, CH2, HOR, TRIG).
const IDENT: [Code; 4] = [CH1, CH2, GREY2, ORANGE];
/// First row of the bottom status cells (identity bar 221..=222, body 223..=239).
const CELLS_Y: i32 = 221;
/// First row of the status cells while a menu is open (tray B, mock r1_3b: cells 196..=214 between the menu tab and the
/// tray; `menu_cells`).
const MENU_CELLS_Y: i32 = 196;
/// The fresh look draws the status cells at the menu stage while a menu is open (`screen::draw`).
pub const MENU_CELLS: bool = true;

#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
fn fill(f: &mut Frame, x0: i32, y0: i32, x1: i32, y1: i32, c: Code) {
    rect(f, Area { x0, x1, y0, y1 }, c);
}

/// Cell k of the bottom row: x 80k+1 ..= 80k+78 (as `softkeys::box_cols`).
const fn cell_x(k: i32) -> (i32, i32) {
    (80 * k + 1, 80 * k + 78)
}

/// A downward triangle: row `y0 + i` is `widths[i]` wide, centred on `cx`.
fn down_triangle(f: &mut Frame, cx: i32, y0: i32, widths: &[i32], c: Code) {
    for (i, w) in widths.iter().enumerate() {
        hline(f, cx - w / 2, cx + w / 2, y0 + i as i32, c);
    }
}

/// Coupling symbol, 7 x 3 px from (x, y): DC = line over dashes, AC = wave, GND = ground bars (today's shapes).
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

/// Edge symbol 7 x 10 px from (x, y): rising = low left, high right with an arrowhead on the vertical (rows y+3 / y+4 /
/// y+5 of widths 1 / 3 / 5 centred on x+3, tip up); falling mirrored (rows y+6 / y+5 / y+4, tip down).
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
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
fn cut_corner_box(f: &mut Frame, x0: i32, x1: i32, c: Code) {
    let (y0, y1) = (STATE_PILL.2, STATE_PILL.3);
    fill(f, x0, y0, x1, y1, c);
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        px(f, x, y, GROUND);
    }
}

/// The state pill x0..=x1, rows 2..=16, the 4 corner pixels cut, the ink of `text` centred on the pill columns (as many
/// blank columns left as right; also the DMM / GEN page label and the GEN output pill).
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub(crate) fn pill(f: &mut Frame, x0: i32, x1: i32, fill_c: Code, text: &str, ink: Code) {
    cut_corner_box(f, x0, x1, fill_c);
    face::text(f, T2.s, text, tab_tag_pen(T2.s, text, (x0, x1)), STRIP_BASE, ink);
}

/// The WAIT state pill: the pill outline only (1 px border in `c`, the 4 corners cut), GROUND inside, `text` in `c`
/// (ink centred as `pill`).
fn outlined_pill(f: &mut Frame, x0: i32, x1: i32, c: Code, text: &str) {
    cut_corner_box(f, x0, x1, c);
    fill(f, x0 + 1, 3, x1 - 1, 15, GROUND);
    face::text(f, T2.s, text, tab_tag_pen(T2.s, text, (x0, x1)), STRIP_BASE, c);
}

/// The trigger delay text ends here in every state (chip or not): last pen position + 1 (the widest "-999.9ms" starts at 239).
pub(crate) const DELAY_END: i32 = 283;

/// Top strip rows 0..=18.
fn top_strip(f: &mut Frame, v: &MainView) {
    match v.pill {
        Pill::Trig => pill(f, STATE_PILL.0, STATE_PILL.1, GREEN, v.mode, BLACK_INK),
        Pill::Wait => outlined_pill(f, STATE_PILL.0, STATE_PILL.1, ORANGE, v.mode),
        Pill::Stop => pill(f, STATE_PILL.0, STATE_PILL.1, RED, v.mode, WHITE),
    }
    // record length at x 98, or 3 px after a wider rate text ("5.00MSa/s" ends at 98: STRIP-RATE-GAP)
    let rate_end = 46 + face::text(f, T2.s, v.sample_rate, 46, STRIP_BASE, GREY2);
    face::text(f, T2.s, v.record_len, (rate_end + 3).max(98), STRIP_BASE, GREY1);
    // memory bar: record line, end caps, shown window, trigger tick
    let (m0, m1) = MEMORY_LINE;
    hline(f, m0, m1, 9, GREY1);
    vline(f, m0, 6, 12, GREY1);
    vline(f, m1, 6, 12, GREY1);
    fill(f, v.window.0, 8, v.window.1, 10, WHITE);
    if v.trig_pos_shown {
        down_triangle(f, v.trig_col_bar, 3, &[7, 5, 3, 1], ORANGE);
    }
    // delay: HOR / TRIG focus chips the delay in that cell role's identity colour (one focus colour per role, the
    // same fill as its focused status cell body), black ink
    let (chip, tag_ink, val_ink) = match v.focus {
        Focus::Horizontal => (Some(IDENT[2]), BLACK_INK, BLACK_INK),
        Focus::Trigger => (Some(IDENT[3]), BLACK_INK, BLACK_INK),
        _ => (None, ORANGE, WHITE),
    };
    if let Some(c) = chip {
        cut_corner_box(f, 226, 284, c);
    }
    face::text(f, T2.s, "T", 228, STRIP_BASE, tag_ink);
    face::text_r(f, T2.s, v.trig_delay, DELAY_END, STRIP_BASE, val_ink);
    power_icons(f, &v.power);
}

/// USB plug + battery (today's geometry, cols 287..=315, rows 4..=15): the top-bar power symbol of every fresh page
/// (scope strip, DMM, GEN).
pub(crate) fn power_icons(f: &mut Frame, v: &PowerShown) {
    if v.external {
        vline(f, 290, 4, 15, WHITE);
        hline(f, 289, 291, 5, WHITE);
        vline(f, 287, 7, 9, WHITE);
        vline(f, 293, 7, 8, WHITE);
        hline(f, 287, 293, 10, WHITE);
        hline(f, 289, 291, 15, WHITE);
    }
    outline(f, Area { x0: 296, x1: 313, y0: 5, y1: 14 }, WHITE);
    fill(f, 314, 7, 315, 12, WHITE);
    let bars = v.battery_bars.min(4) as i32;
    let colour = if bars <= 1 { RED } else { GREEN };
    for b in 0..bars {
        fill(f, 298 + 4 * b, 7, 300 + 4 * b, 12, colour);
    }
    if v.low_battery_off {
        fill(f, 297, 6, 312, 13, RED);
    } else if v.low_battery_warn {
        // '!' (only below the lowest bar level, where the body holds no bars)
        fill(f, 304, 7, 305, 10, RED);
        fill(f, 304, 12, 305, 12, RED);
    }
    if v.external {
        for (i, y) in (6..=13).enumerate() {
            let x = 306 - i as i32 / 2;
            hline(f, x, x + 1, y, WHITE);
        }
    }
}

/// Rows of a channel zero marker above and below its centre row (the tab, rows row-5..=row+5): `main_screen` marker_row
/// clamps the centre row by it, so the whole marker stays inside the trace area at either clamp end.
pub const ZERO_MARKER_HALF: i32 = 5;
/// Rows of the trigger level marker above and below its centre row (the tab, rows row-5..=row+5), as `ZERO_MARKER_HALF`.
pub const LEVEL_MARKER_HALF: i32 = 5;
/// Columns of a zero marker's tab body: 8 wide, then the bevel col 8 and the pointer col 9 (the body 0..=8
/// with the tag centred on it mirrors the level marker's 311..=319; the "M" ink is cols 1..=7, blank cols 0 and 8).
const ZERO_TAB: (i32, i32) = (0, 7);

/// First and last ink column of `s` in `face` with the pen at 0, from the glyph boxes (no bitmap walk); (0, -1) = no ink.
pub(crate) fn ink_cols(face: &face::PFont, s: &str) -> (i32, i32) {
    let (mut pen, mut lo, mut hi) = (0, i32::MAX, i32::MIN);
    for ch in s.chars() {
        if let Some(g) = face.glyph(ch) {
            if g.w > 0 {
                lo = lo.min(pen + g.dx as i32);
                hi = hi.max(pen + g.dx as i32 + g.w as i32 - 1);
            }
            pen += g.adv as i32;
        }
    }
    if lo > hi { (0, -1) } else { (lo, hi) }
}

/// Row pitch of two stacked zero tabs: edge to edge, as two markers exactly 11 rows apart are drawn unstacked.
const ZERO_TAB_PITCH: i32 = 2 * ZERO_MARKER_HALF + 1;

/// Where a channel's zero marker goes: the centre row of its tab and the rows its arrow may ink (both ends inclusive).
#[derive(Clone, Copy)]
struct ZeroPlace {
    tab_row: i32,
    arrow_rows: (i32, i32),
}

/// Zero marker places of CH1 and CH2 (shot-issues the later tab covered the earlier one when
/// both zero rows lay within one tab height). Both shown and fewer than `ZERO_TAB_PITCH` rows apart: the two tabs stack
/// edge to edge, the upper channel's tab (CH1 on equal rows) above, the pair centred on the two zero rows and kept in
/// the trace area, and the pointers (col 9) split at the middle row between the two zero rows (the upper channel inks rows up to
/// it, so each pointer stays on its own zero row; equal rows share the upper channel's pointer), the bevel col 8 never
/// split. Else each tab sits on its zero row with the whole pointer. HYPOTHESIS (our geometry, no stock copy): stacked over a split
/// or side-by-side tab, because only cols 0..=9 are free left of the plot (x 10: tab body 0..=7, bevel 8, pointer 9) and a half-height tab (5 rows) or a
/// 3-column half cannot hold the 7-column, 7-row Math tag "M"; stacked, both tags keep the full tab.
fn zero_places(v: &MainView) -> [ZeroPlace; 2] {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    let rows = [v.ch[0].zero_row, v.ch[1].zero_row];
    let mut places = rows.map(|tab_row| ZeroPlace { tab_row, arrow_rows: (i32::MIN, i32::MAX) });
    let (upper, lower) = if rows[1] < rows[0] { (1, 0) } else { (0, 1) };
    let gap = rows[lower] - rows[upper];
    if !(v.ch[0].on && v.ch[1].on) || gap >= ZERO_TAB_PITCH {
        return places;
    }
    let top = (rows[upper] - (ZERO_TAB_PITCH - gap) / 2)
        .clamp(ROW_MIN + ZERO_MARKER_HALF, ROW_MAX - ZERO_MARKER_HALF - ZERO_TAB_PITCH);
    let middle = rows[upper] + gap / 2;
    places[upper] = ZeroPlace { tab_row: top, arrow_rows: (i32::MIN, middle) };
    places[lower] = ZeroPlace { tab_row: top + ZERO_TAB_PITCH, arrow_rows: (middle + 1, i32::MAX) };
    places
}

/// Pen column that centres the ink of `s` in `face` on the columns `tab` = (first, last), both inclusive
/// (the zero tab `ZERO_TAB` + bevel column, where the Math tag "M" is 7 columns of ink inside 9 and keeps a blank column each side; the level tab `LEVEL_TAB`; the
/// CH tag box of a status cell).
pub(crate) fn tab_tag_pen(face: &face::PFont, s: &str, tab: (i32, i32)) -> i32 {
    let (lo, hi) = ink_cols(face, s);
    let (t0, t1) = tab;
    t0 + (t1 - t0 + 1 - (hi - lo + 1)) / 2 - lo
}

/// Columns of the trigger level marker's tab: 8 wide, the H1 S "T" ink is 7 columns (cols 312..=318 by `tab_tag_pen`), so
/// the last tab column (319) is the blank column right of the T; the blank column left of it is the pointer column 311
/// (the T no longer fills the tab edge to edge).
const LEVEL_TAB: (i32, i32) = (312, 319);
/// Every column the trigger level marker draws: pointer col 311 + `LEVEL_TAB` (host AC-coupling mask).
pub const LEVEL_MARKER_COLS: (i32, i32) = (311, LEVEL_TAB.1);
/// The trigger-state pill (x0, x1, y0, y1): `cut_corner_box` cols 2..=41 rows 2..=16 in every state (Trig GREEN fill, Wait
/// ORANGE outline, Stop RED fill); live state the console read-backs do not carry, so the host scope check masks it.
pub const STATE_PILL: (i32, i32, i32, i32) = (2, 41, 2, 16);
/// The USB plug + battery icons (x0, x1, y0, y1) of `power_icons`; live power state the console read-backs do not carry,
/// so the host GEN page check masks it.
pub const POWER_ICONS: (i32, i32, i32, i32) = (287, 315, 4, 15);

/// A channel's zero marker: tab body cols 0..=7 rows tab-5..=tab+5 (tab = `place.tab_row`, the zero row itself unless the
/// tabs are stacked), the bevel col 8 rows tab-4..=tab+4 (cut corners, never clipped), the tag in black centred on cols
/// 0..=8 (ink: "M" 1..=7, "2" 2..=6, "1" 3..=5, so a blank column each side), and the pointer col 9 rows row-1..=row+1
/// (run on to the tab's bevel rows when a stacked tab sits off its row); the pointer pixels outside `place.arrow_rows` are
/// left to the other channel. Body 0..=8 + tip col 9 mirrors the level marker's 311..=319; no pixel at col >= 10.
fn zero_marker(f: &mut Frame, row: i32, place: ZeroPlace, tag: &str, c: Code) {
    let tab = place.tab_row;
    fill(f, ZERO_TAB.0, tab - ZERO_MARKER_HALF, ZERO_TAB.1, tab + ZERO_MARKER_HALF, c);
    vline(f, ZERO_TAB.1 + 1, tab - 4, tab + 4, c);
    let (lo, hi) = place.arrow_rows;
    let (y0, y1) = ((row - 1).min(tab + 4).max(lo), (row + 1).max(tab - 4).min(hi));
    if y0 <= y1 {
        vline(f, ZERO_TAB.1 + 2, y0, y1, c);
    }
    face::text(f, T2.s, tag, tab_tag_pen(T2.s, tag, (ZERO_TAB.0, ZERO_TAB.1 + 1)), tab + 4, BLACK_INK);
}

/// The trigger level marker: tab cols 312..=319 rows row-5..=row+5, the pointer col 311 rows row-4..=row+4 (cut
/// corners, the T's 8 rows are row-4..=row+3; col 311 is the graticule frame line, the marker's only pixels inside the plot), "T" in black with its ink
/// (cols 312..=318) centred in the tab.
fn level_marker(f: &mut Frame, row: i32) {
    vline(f, 311, row - 4, row + 4, ORANGE);
    fill(f, LEVEL_TAB.0, row - LEVEL_MARKER_HALF, LEVEL_TAB.1, row + LEVEL_MARKER_HALF, ORANGE);
    face::text(f, T2.s, "T", tab_tag_pen(T2.s, "T", LEVEL_TAB), row + 4, BLACK_INK);
}

/// Pen columns of the TRIG cell's level text relative to the cell (x0+12 ..= x0+61, 50 columns, the same pen column as
/// the CH scale text): the number in the M face and the SI prefix + unit in the S face on the M baseline at every level
/// text the format can produce, so the face never flips while the level knob turns. The widest split text "-20.0mV"
/// is 50 pen columns (M "-20.0" + S "mV") and fills the slot exactly; its last column is the blank right bearing of the
/// S face's "V" (advance 8), so the ink ends at x0+60. The coupling icon starts at x0+64 (the same 7 px
/// right cell margin as the channel cells), so at least 3 blank ink columns separate text and icon. The trigger source
/// is not a digit: the edge icon at x0+3 carries the source identity colour (CH1 / CH2), which frees the columns.
pub(crate) const LEVEL_SLOT: (i32, i32) = (12, 61);

/// Column of the TRIG cell's coupling icon relative to the cell (the icon is 7 columns wide, cell width 78).
pub(crate) const TRIG_ICON_X: i32 = 64;

/// Pen column of a CH cell's scale text relative to the cell.
pub(crate) const SCALE_X: i32 = 12;
/// Columns of a CH cell's scale slot (x0+12..=x0+63, before the coupling icon at x0+64).
pub(crate) const SCALE_ROOM: i32 = 52;
/// Columns of the Math cell's scale slot (x0+12..=x0+77): the math trace has no coupling icon, so it runs to the cell end.
pub(crate) const MATH_SCALE_ROOM: i32 = 66;

/// A status-cell value text as drawn into a slot of `room` columns (slot fit): (M part, S part), drawn
/// side by side on one baseline (user 12-17 "The V next to the number looks too Big": the unit is smaller than the
/// number). Two tiers: the number (sign, digits, point) in the M face and the SI prefix + unit in the S face when that
/// split fits; else the whole text in the S face (M part empty; a HYPOTHESIS tier, the widest split "-20.0" M + "mV" S
/// is 50 pen columns, wider than a 40-column slot; the TRIG level slot is 50 columns and never uses it).
pub(crate) fn value_parts(text: &str, room: i32) -> (&str, &str) {
    let number_end = text.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(text.len());
    let (number, unit) = text.split_at(number_end);
    if T2.m.width(number) + T2.s.width(unit) <= room {
        return (number, unit);
    }
    ("", text)
}

/// Draw a status-cell value `text` from pen column `x` on `base` into a slot of `room` columns (number in M, prefix +
/// unit in S on the same baseline, `value_parts`); returns the drawn width.
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
fn value_text(f: &mut Frame, text: &str, x: i32, room: i32, base: i32, ink: Code) -> i32 {
    let (number, unit) = value_parts(text, room);
    let w = face::text(f, T2.m, number, x, base, ink);
    w + face::text(f, T2.s, unit, x + w, base, ink)
}

/// Columns of a CH status cell's tag box relative to the cell (cols x0+2..=x0+10; x0+9 would clip the Math tag "M").
const CH_TAG_BOX: (i32, i32) = (2, 10);

/// The HOR cell's ETS tag and colour (`MainView::ets`; None = Off: the mode tag).
pub(crate) fn ets_tag(st: fpgamap::hold::EtsState) -> Option<(&'static str, Code)> {
    use fpgamap::hold::EtsState;
    match st {
        EtsState::Off => None,
        EtsState::Fill => Some(("ETS", GREY2)),
        EtsState::Lock => Some(("ETS", WHITE)),
        EtsState::Timeout => Some(("ETS?", ORANGE)),
    }
}

/// Pen column of the HOR cell's timebase label relative to the cell (the label ends at x0+60 at the latest, clear of the
/// "Sa" tag at x0+62).
pub(crate) const HOR_VALUE_X: i32 = 14;
/// Columns of the HOR cell's timebase slot (x0+14..=x0+60).
pub(crate) const HOR_VALUE_ROOM: i32 = 47;

/// Bottom status cell k at row `y0`: identity bar y0..=y0+1, body y0+2..=y0+18.
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
fn status_cell(f: &mut Frame, v: &MainView, k: usize, y0: i32) {
    let (x0, x1) = cell_x(k as i32);
    let ident = IDENT[k];
    let off = k < 2 && !v.ch[k].on;
    let focused = match k {
        0 | 1 => v.selected() == Some(k),
        2 => v.focus == Focus::Horizontal,
        _ => v.focus == Focus::Trigger,
    };
    fill(f, x0, y0, x1, y0 + 1, if off { LINE } else { ident });
    fill(f, x0, y0 + 2, x1, y0 + 18, if focused { ident } else { GROUND });
    let ink = |normal: Code| if focused { BLACK_INK } else { normal };
    let (m_base, s_base) = (y0 + 15, y0 + 14);
    match k {
        0 | 1 => {
            let ch = &v.ch[k];
            if off {
                let w = face::text(f, T2.s, ch.tag, x0 + 3, s_base, GREY1);
                face::text(f, T2.s, " OFF", x0 + 3 + w, s_base, GREY1);
                return;
            }
            // the tag sits on its own GROUND box (cols x0+2..=x0+10, rows y0+4..=y0+16) in the identity colour, also in the
            // focused cell, whose value stays black; the ink is centred on the box columns
            if focused {
                fill(f, x0 + CH_TAG_BOX.0, y0 + 4, x0 + CH_TAG_BOX.1, y0 + 16, GROUND);
            }
            let (box0, box1) = CH_TAG_BOX;
            face::text(f, T2.s, ch.tag, x0 + tab_tag_pen(T2.s, ch.tag, (box0, box1)), s_base, ident);
            // slot x0+12..=x0+63 before the coupling icon; the Math scale (no icon) runs to the cell end x0+77
            let room = if ch.tag == MATH_TAG { MATH_SCALE_ROOM } else { SCALE_ROOM };
            value_text(f, ch.scale, x0 + SCALE_X, room, m_base, ink(WHITE));
            if ch.tag != MATH_TAG {
                coupling_icon(f, x0 + 64, y0 + 8, ch.coupling, ink(WHITE)); // the math trace has no coupling
            }
        }
        2 => {
            face::text(f, T2.s, "H", x0 + 3, s_base, ink(GREY2));
            if let Some((tag, c)) = ets_tag(v.ets) {
                // Acquisition ETS (F5-ETS D6): "ETS" in place of the mode tag, right-aligned on the slot end x0+75, dim
                // (GREY2) while filling, solid (WHITE) when locked, "ETS?" (ORANGE) after a timeout; the timebase slot
                // ends 2 columns before it
                let pen = x0 + 76 - T2.s.width(tag);
                value_text(f, v.timebase, x0 + HOR_VALUE_X, HOR_VALUE_ROOM.min(pen - 2 - (x0 + HOR_VALUE_X)), m_base, ink(WHITE));
                face::text(f, T2.s, tag, pen, s_base, ink(c));
            } else {
                value_text(f, v.timebase, x0 + HOR_VALUE_X, HOR_VALUE_ROOM, m_base, ink(WHITE));
            }
            // the acquisition mode tag ("Sa" / "Pk" / "HR", `main_screen::acq_tag`) in the 14-column slot x0+62..=x0+75.
            // With the low-pass on (`acq_tag_lp`) the mode text rises to baseline y0+12 (ink rows y0+4..=y0+11) and a
            // low-pass roll-off icon sits under it: flat hline x0+62..=x0+68 at y0+13, px (x0+69, y0+14), px (x0+70, y0+15),
            // hline x0+71..=x0+75 at y0+16; no "LP" text.
            if ets_tag(v.ets).is_some() {
                // the ETS tag (above) takes the slot
            } else if acq_tag_lp(v.acq_tag) {
                face::text(f, T2.s, v.acq_tag, x0 + 62, y0 + 12, ink(GREY2));
                hline(f, x0 + 62, x0 + 68, y0 + 13, ink(GREY2));
                hline(f, x0 + 69, x0 + 69, y0 + 14, ink(GREY2));
                hline(f, x0 + 70, x0 + 70, y0 + 15, ink(GREY2));
                hline(f, x0 + 71, x0 + 75, y0 + 16, ink(GREY2));
            } else {
                face::text(f, T2.s, v.acq_tag, x0 + 62, s_base, ink(GREY2));
            }
        }
        _ => {
            let src = v.trig_source;
            // the source is the edge icon colour (CH1 / CH2), on its own GROUND box in the focused cell like the CH tags
            if focused {
                fill(f, x0 + CH_TAG_BOX.0, y0 + 4, x0 + CH_TAG_BOX.1, y0 + 16, GROUND);
            }
            edge_icon(f, x0 + 3, y0 + 5, v.rising, IDENT[src]);
            let (lo, hi) = LEVEL_SLOT;
            value_text(f, v.trig_level, x0 + lo, hi - lo + 1, m_base, ink(WHITE));
            coupling_icon(f, x0 + TRIG_ICON_X, y0 + 8, v.trig_coupling, ink(WHITE));
        }
    }
}

/// Draw the whole main screen overlay for `v` (status cells at row 221 while no menu is open; `menu_cells` else).
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub fn draw(f: &mut Frame, v: &MainView) {
    f.clear(GROUND);
    rect(f, KEY_AREA, Code::KEY);
    top_strip(f, v);
    let places = zero_places(v);
    for (i, ch) in v.ch.iter().enumerate() {
        if ch.on {
            zero_marker(f, ch.zero_row, places[i], ch.tag, IDENT[i]);
        }
    }
    level_marker(f, v.trig_level_row);
    if v.trig_pos_shown {
        down_triangle(f, v.trig_time_col, 20, &[9, 7, 5, 3, 1], ORANGE);
    }
    if !v.menu_open {
        for k in 0..4 {
            status_cell(f, v, k, CELLS_Y);
        }
    }
}

/// The open menu's status cells (tray B, mock r1_3b): GROUND over rows 196..=214, the four cells at row 196 (the same
/// `status_cell` as row 221). Drawn by `screen::draw` at the menu stage, after the cursors and the measure readout.
pub fn menu_cells(f: &mut Frame, v: &MainView) {
    if !f.rows_hit(MENU_CELLS_Y, MENU_CELLS_Y + 18) {
        return;
    }
    fill(f, 0, MENU_CELLS_Y, crate::WIDTH as i32 - 1, MENU_CELLS_Y + 18, GROUND);
    for k in 0..4 {
        status_cell(f, v, k, MENU_CELLS_Y);
    }
}

#[cfg(test)]
mod strip_tests {
    use super::*;

    /// STRIP-RATE-GAP (V5181): a 9-char rate ("5.00MSa/s") and the record length keep >= 2 blank columns between them,
    /// and the record length still ends left of the memory line.
    #[test]
    fn rate_and_record_length_keep_a_gap() {
        let mut t = crate::main_screen::LiveText::new();
        let mut v = crate::main_screen::reference_view(&mut t);
        v.sample_rate = "5.00MSa/s";
        v.record_len = "64K";
        let img = crate::tests::image(|f| draw(f, &v));
        let img = &img;
        let cols = |c: Code| (46..MEMORY_LINE.0 as usize).filter(move |&x| (0..19).any(|y| img.get(x, y) == c));
        let rate_last = cols(GREY2).max().unwrap();
        let (rec_first, rec_last) = (cols(GREY1).min().unwrap(), cols(GREY1).max().unwrap());
        assert!(rec_first >= rate_last + 3, "rate ink ends {rate_last}, record ink starts {rec_first}");
        assert!(rec_last < MEMORY_LINE.0 as usize - 1, "record ink ends {rec_last}");
    }
}
