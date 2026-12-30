//! The fresh-look menu bar (`tray`): the menu tab over rows 184..=195 (the menu name in upper case,
//! a dot per reachable page) and the four tray cells (`crate::tray`) over rows 215..=239. The
//! status cells between them (rows 196..=214) belong to the scope chrome
//! (`main_chrome::menu_cells`, drawn by `screen::draw` before the menu).

use super::*;
use crate::carbon::{CH1, CH2, GREY1, GREY2, LINE, SURFACE};
use crate::face::{self, FACE_S};
use crate::tray;

/// First row of the open menu (the tab).
pub const TOP: i32 = TAB_Y.0;
/// Item text budget: a tray cell (78 px) less 2 px each side, in pixels of the S face.
pub const ITEM_TEXT_PX: i32 = 74;

/// Peek list: bottom row 183, 12 rows per entry under a 2-row gap below the top border; at most 13
/// entries (rows 28..183, column top 26: below the status bar).
pub(crate) const PEEK_BOTTOM: i32 = 183;
pub(crate) const PEEK_ROW: i32 = 12;
pub(crate) const PEEK_PAD: i32 = 2;
const PEEK_MAX: usize = 13;

/// The peek window for `n` entries with `current` shown: (first shown entry, shown entries, column
/// top row). Up to 13 entries all show; past that 13 of them, the shown one 6 below the window top
/// where the ends allow (stateless). The window rule past 13 entries is our own choice: Trigger
/// Holdoff (29 entries), Time (28) and Data (16) ran above row 19 without it.
#[inline(always)]
pub(crate) fn peek_window(n: usize, current: usize) -> (usize, usize, i32) {
    let shown = n.min(PEEK_MAX);
    let start = if n > PEEK_MAX { current.saturating_sub(6).min(n - PEEK_MAX) } else { 0 };
    (start, shown, PEEK_BOTTOM + 1 - PEEK_ROW * shown as i32 - PEEK_PAD)
}

/// The peek list over its cell: SURFACE column, LINE frame, the shown entry on WHITE with BLACK
/// text, the others GREY2, S face at x0 + 5. Band-aware: a band outside the column costs the row
/// test only.
pub(super) fn peek(f: &mut Frame, p: &PeekView) {
    let count = p.entries.count();
    let (start, shown, top) = peek_window(count, usize::from(p.current));
    if !f.rows_hit(top, PEEK_BOTTOM) {
        return;
    }
    let (x0, x1) = box_cols(i32::from(p.slot));
    peek_column(f, x0, x1, top);
    let first = top + PEEK_PAD;
    for (i, word) in p.entries.iter().skip(start).take(shown).enumerate() {
        let (y, e) = (first + PEEK_ROW * i as i32, start + i);
        // the descenders of an entry reach the first row of the next one
        if !f.rows_hit(y, y + PEEK_ROW) {
            continue;
        }
        let ink = peek_row(f, x0, x1, y, i + 1 == shown, e == usize::from(p.current));
        face::text(f, FACE_S, word, x0 + PEEK_TEXT_X, y + PEEK_BASELINE, ink);
        more_mark(f, (x1, y), e, (start, shown, count), ink);
    }
}

/// Pen x of a peek entry's text from the column's first column, and its baseline from the entry's
/// first row.
const PEEK_TEXT_X: i32 = 5;
pub(crate) const PEEK_BASELINE: i32 = 10;

/// The peek column of a cell (cols x0..=x1) from row `top` to `PEEK_BOTTOM`: SURFACE fill inside a
/// 1-px LINE frame.
#[inline(always)]
fn peek_column(f: &mut Frame, x0: i32, x1: i32, top: i32) {
    rect(f, Area { x0, x1, y0: top, y1: PEEK_BOTTOM }, SURFACE);
    crate::draw::outline(f, Area { x0, x1, y0: top, y1: PEEK_BOTTOM }, LINE);
}

/// One peek entry at row `y` (first of its `PEEK_ROW` rows): the current one (`on`) on WHITE inside
/// the frame (the last entry one row short: the bottom frame row); returns the entry's ink (BLACK
/// on the current one, GREY2 the others).
#[inline(always)]
fn peek_row(f: &mut Frame, x0: i32, x1: i32, y: i32, last: bool, on: bool) -> Code {
    if on {
        rect(
            f,
            Area { x0: x0 + 1, x1: x1 - 1, y0: y, y1: y + PEEK_ROW - 1 - i32::from(last) },
            Code::WHITE,
        );
        Code::BLACK
    } else {
        GREY2
    }
}

/// A small triangle at the right end of the first / last shown row while the list goes on above /
/// below the window (`start`, `shown`) of its `n` entries: row `y` of the entry `e`, the column's
/// last column `x1`, in the ink of the row.
fn more_mark(
    f: &mut Frame,
    (x1, y): (i32, i32),
    e: usize,
    (start, shown, n): (usize, usize, usize),
    ink: Code,
) {
    let widths = if e == start && start > 0 {
        [1, 3, 5]
    } else if e + 1 == start + shown && e + 1 < n {
        [5, 3, 1]
    } else {
        return;
    };
    crate::main_chrome::triangle(f, x1 - MORE_MARK.0, y + MORE_MARK.1, &widths, ink);
}

/// The centre column of the triangle left of the column's last column and its first row from the
/// entry's first row.
const MORE_MARK: (i32, i32) = (5, 4);

/// The Type list popup in the look of the peek list: the peek column of 13 entries over the
/// list's cell (`peek_window(13, at)`: column rows 26..183, entry k from row 28 + 12 k), the
/// highlighted type on WHITE with BLACK ink, the others GREY2; a 7 x 7 tick square at x0 + 4 per
/// type in the entry's ink (filled = checked; the last entry, Clear all, has none), the name (S
/// face) at x0 + 16. Hot while shown (fw memory.x, the cold list: "menu panel / list draw ... none
/// cold"; runs from fast flash); each entry behind its own row test.
#[inline(never)]
pub(super) fn list(f: &mut Frame, l: &ListView) {
    let at = usize::from(l.at);
    let (start, shown, top) = peek_window(MEASURE_LIST.len(), at);
    if !f.rows_hit(top, PEEK_BOTTOM) {
        return;
    }
    let (x0, x1) = box_cols(i32::from(l.slot));
    peek_column(f, x0, x1, top);
    let first = top + PEEK_PAD;
    for (k, name) in MEASURE_LIST.iter().enumerate().skip(start).take(shown) {
        let y = first + PEEK_ROW * (k - start) as i32;
        if !f.rows_hit(y, y + PEEK_ROW - 1) {
            continue;
        }
        let ink = peek_row(f, x0, x1, y, k + 1 == start + shown, k == at);
        if k < MEASURE_TYPES.len() {
            tick_square(f, x0 + LIST_SQUARE_X, y + LIST_SQUARE_DY, l.measures & (1 << k) != 0, ink);
        }
        face::text(f, FACE_S, name, x0 + LIST_TEXT_X, y + PEEK_BASELINE, ink);
        more_mark(f, (x1, y), k, (start, shown, MEASURE_LIST.len()), ink);
    }
}

// More entries than the column holds: `list` shows the peek window around the highlight.
const _: () = assert!(MEASURE_LIST.len() > PEEK_MAX);
/// Type list entry layout from the column's first column / the entry's first row: the square (top =
/// the S face cap top, baseline - 8) and the name's pen.
const LIST_SQUARE_X: i32 = 4;
const LIST_SQUARE_DY: i32 = 2;
pub(crate) const LIST_TEXT_X: i32 = 16;
const SQUARE: i32 = 7;

/// A `SQUARE` x `SQUARE` tick square with its top-left at (x, y) in `ink`: filled when `checked`,
/// else its 1-px frame.
#[inline(always)]
fn tick_square(f: &mut Frame, x: i32, y: i32, checked: bool, ink: Code) {
    let (x1, y1) = (x + SQUARE - 1, y + SQUARE - 1);
    if checked {
        rect(f, Area { x0: x, x1, y0: y, y1 }, ink);
    } else {
        crate::draw::outline(f, Area { x0: x, x1, y0: y, y1 }, ink);
    }
}

/// Tab rows (x 11 ..= 15 + name width + 27 for up to 4 pages, 6 more per further page;
/// the name width is the measured S advance of the upper-case name).
const TAB_Y: (i32, i32) = (184, 195);
pub(crate) const TAB_X0: i32 = 11;
pub(crate) const TAB_TEXT: (i32, i32) = (15, 194);
/// Page dots: 3 x 3 px at x `tab_dot_x`, rows 188..=190, one per page.
/// The Trigger menu in Mode Serial has a 5th dot; it continues the 6 px pitch and the box grows by
/// 6 px.
const DOT_Y: (i32, i32) = (188, 190);
/// Gap from the name's pen end to dot 0 (the glyph advance already leaves its own empty column; 3
/// more keep the dot clear of the last letter's ink, SAVE).
const DOT_GAP: i32 = 3;
/// Box room after the name's pen end for up to 4 pages; each further page adds `DOT_PITCH`.
const BOX_TAIL: i32 = 27;
const DOT_PITCH: i32 = 6;
/// Pages the tab box holds before it grows.
const BOX_PAGES: i32 = 4;
/// Longest menu name the tab shows (the longest def name, "Auto measure", is 12).
const NAME_MAX: usize = 16;

/// x of the page dot `page` of a tab whose upper-case name is `name_px` wide (S advance).
pub(crate) const fn tab_dot_x(name_px: i32, page: i32) -> i32 {
    TAB_TEXT.0 + name_px + DOT_GAP + DOT_PITCH * page
}

/// Last box column of a tab whose name is `name_px` wide and that shows `pages` page dots.
pub(crate) const fn tab_box_x1(name_px: i32, pages: i32) -> i32 {
    let extra = if pages > BOX_PAGES { pages - BOX_PAGES } else { 0 };
    TAB_TEXT.0 + name_px + BOX_TAIL + DOT_PITCH * extra
}

/// The tab, then the tray of the open menu.
pub(super) fn draw(f: &mut Frame, slots: &[SlotView; 4], tab: &TabView) {
    tab_draw(f, tab);
    // `item` looks up the option words: only in a band that shows them
    if !f.rows_hit(tray::TOP, tray::BOTTOM) {
        return;
    }
    tray::ground(f);
    for (k, s) in slots.iter().enumerate() {
        tray::cell(f, k as i32, &item(s));
    }
}

/// The tray cell of a bar slot: a submenu = chevron, the page switch = "Page" over "p/n", a radio =
/// its title (the selected one on the WHITE cell).
fn item(s: &SlotView) -> tray::Item<'_> {
    let it = |title, value| tray::Item { title, value, selected: false, chevron: false };
    match s {
        SlotView::Empty => it("", ""),
        SlotView::Value { title, value } => it(title, value),
        SlotView::Option { title, options, at } => it(title, options.get(usize::from(*at))),
        SlotView::Sub { title } => tray::Item { chevron: true, ..it(title, "") },
        SlotView::TitleOnly { title } => it(title, ""),
        SlotView::Radio { title, selected } => tray::Item { selected: *selected, ..it(title, "") },
        SlotView::Page { label } => it("Page", label),
        SlotView::Computed { title, value } => it(title, value.as_str()),
    }
}

/// The menu tab: SURFACE box, the name in ASCII upper case (S face; the channel colour for CH1 /
/// CH2, else WHITE), one dot per reachable page (WHITE = the shown one, GREY1 the others). The box
/// and the dots follow the measured name width (`tab_box_x1`, `tab_dot_x`); the box grows past 4
/// pages.
fn tab_draw(f: &mut Frame, t: &TabView) {
    if !f.rows_hit(TAB_Y.0, TAB_Y.1) {
        return;
    }
    let mut buf = [0u8; NAME_MAX];
    let n = t.name.len().min(NAME_MAX);
    for (b, c) in buf.iter_mut().zip(t.name.bytes()) {
        *b = c.to_ascii_uppercase();
    }
    let name = core::str::from_utf8(&buf[..n]).unwrap_or("");
    let w = FACE_S.width(name);
    rect(
        f,
        Area { x0: TAB_X0, x1: tab_box_x1(w, i32::from(t.pages)), y0: TAB_Y.0, y1: TAB_Y.1 },
        SURFACE,
    );
    let ink = match t.ch {
        Some(0) => CH1,
        Some(_) => CH2,
        None => Code::WHITE,
    };
    face::text(f, FACE_S, name, TAB_TEXT.0, TAB_TEXT.1, ink);
    for p in 0..i32::from(t.pages) {
        let x = tab_dot_x(w, p);
        rect(
            f,
            Area { x0: x, x1: x + 2, y0: DOT_Y.0, y1: DOT_Y.1 },
            if p == i32::from(t.at) { Code::WHITE } else { GREY1 },
        );
    }
}
