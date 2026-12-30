//! The GEN page: page label pill, output pill and power symbol on top, the shape name (M face), the
//! preview (SURFACE box, LINE midline, GREEN curve), the rows (label S face, value number M face
//! and its prefix + unit S face; the selected one SURFACE_HI with a GREEN bar and the edited digit
//! underlined), the tray (`crate::tray`, no selected cell), the output note (RED pill "OUT OFF" +
//! the note right-aligned in the top bar; without one "Out of spec" in ORANGE above the top
//! frequency of the model), the OUT OFF pill, the scroll marks, the "No table
//! loaded" note, rows 5 and 6.

use super::{GenView, MAX_ROWS, Output, PreviewCache, curve, table_missing};
use crate::band_work::BandWork;
use crate::carbon::{GREEN, GREY2, GROUND, LINE, ORANGE, RED, SURFACE, SURFACE_HI};
use crate::draw::{Area, hline, rect, vline};
use crate::face::{self, FACE_M, FACE_S};
use crate::main_chrome::{TOP_STRIP_END, pill, power_icons, split_fits};
use crate::tray::{self, Item};
use crate::{Code, Frame};

/// Preview box (two periods of the table).
pub const PREVIEW: Area = Area { x0: 10, x1: 309, y0: 24, y1: 96 };
/// The preview's midline row (LINE).
pub const MIDLINE: i32 = 60;
/// The curve: 60 rows high, centred on the midline (rows 30..=90; each column one row thicker
/// below).
pub(crate) const PREVIEW_H: i64 = 60;
pub(crate) const CURVE_BOTTOM: i32 = MIDLINE + PREVIEW_H as i32 / 2;
const _: () = assert!(CURVE_BOTTOM < PREVIEW.y1 && CURVE_BOTTOM - (PREVIEW_H as i32) > PREVIEW.y0);
/// First row top and row pitch (rows y .. y + 16); label / value columns and baselines (y + 12 / y
/// + 14).
pub const ROW_Y0: i32 = 104;
pub const ROW_PITCH: i32 = 17;
pub const LABEL_X: i32 = 16;
pub const VALUE_X: i32 = 120;
/// Columns of the value slot (x120..=299, up to the scroll marks).
pub(crate) const VALUE_ROOM: i32 = 180;
/// The selected row's fill x range and its GREEN bar's right column.
pub const ROW_COLS: (i32, i32) = (10, 309);
const BAR_X1: i32 = 12;
/// Output pill x0..x1; the (invented) output note's right end and baseline (S face).
pub const OUT_PILL: (i32, i32) = (46, 101);
pub const NOTE_END: (i32, i32) = (284, crate::main_chrome::STRIP_BASE);
/// The shape name: pen x, baseline (M face).
pub const TITLE_AT: (i32, i32) = (108, 14);
/// The (invented) scroll marks: pen x (S face, GREY2, on the label baseline of the first / last
/// row).
pub const MARK_X: i32 = 300;
/// The Load row's unit.
pub(crate) const LOAD_UNIT: &str = "\u{3a9}";
#[cfg(test)]
pub(crate) const MARK_INK: Code = GREY2;

/// Screen rows of the visible row `i`: the row band y .. y + 16 (fill, texts, the digit underline
/// at y + 15..y + 16).
pub(crate) const fn row_rows(i: usize) -> (i32, i32) {
    let y = ROW_Y0 + ROW_PITCH * i as i32;
    (y, y + ROW_PITCH - 1)
}

/// Rows shown while a menu is open over the page: those whose band ends above the menu's first row
/// (`menu::BAR_TOP`, the tab chip; rows 4 and 5 would be clipped by it).
pub(crate) const MENU_ROWS: usize = rows_above(crate::menu::BAR_TOP);
const fn rows_above(top: i32) -> usize {
    let mut n = 0;
    while n < MAX_ROWS && row_rows(n).1 < top {
        n += 1;
    }
    n
}
const _: () = assert!(MENU_ROWS >= 1 && MENU_ROWS <= MAX_ROWS);

/// A row value as (M-face part, S-face part): the number (sign, digits, point) in M and the prefix
/// and unit in S, as the scope status cells (`main_chrome::value_text`), the split the formatter
/// made (`QuantityBuf`); a text value ("Off", "Sine": its number part is the whole text) or one
/// whose split does not fit the slot stays whole in M.
pub(crate) fn value_parts(whole: &str, number_len: u8) -> (&str, &str) {
    let (number, unit) = crate::text::split(whole, usize::from(number_len));
    if !split_fits(number, unit, VALUE_ROOM) {
        return (whole, "");
    }
    (number, unit)
}

/// The split of a joined row text at the first byte outside the number: what `value_parts` must
/// give.
#[cfg(test)]
pub(crate) fn value_split(text: &str) -> (&str, &str) {
    // the first byte outside the number is ASCII or starts a character: a char boundary either way
    let number_end = text
        .bytes()
        .position(|b| !(b.is_ascii_digit() || b == b'.' || b == b'-'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(number_end);
    if number.is_empty() || !split_fits(number, unit, VALUE_ROOM) {
        return (text, "");
    }
    (number, unit)
}

/// The whole page with the preview curve from `cache` when it holds the shown setting.
pub fn draw_cached(
    f: &mut Frame,
    v: &GenView,
    table: &scope_core::gen::TablePreview,
    cache: &PreviewCache,
    work: impl BandWork,
) {
    f.clear(GROUND);
    if f.rows_hit(0, TOP_STRIP_END) {
        pill(f, 2, 41, Code::WHITE, "GEN", Code::BLACK);
        let (x0, x1) = OUT_PILL;
        let mut note = (if v.out_of_spec { "Out of spec" } else { "" }, ORANGE);
        match v.out {
            Output::On => pill(f, x0, x1, GREEN, "OUT ON", Code::BLACK),
            Output::Off => pill(f, x0, x1, SURFACE, "OUT OFF", GREY2),
            Output::Note(why) => {
                pill(f, x0, x1, RED, "OUT OFF", Code::WHITE);
                note = (why, RED);
            }
        }
        face::text_r(f, FACE_S, note.0, NOTE_END.0, NOTE_END.1, note.1);
        face::text(f, FACE_M, v.title.as_str(), TITLE_AT.0, TITLE_AT.1, Code::WHITE);
        power_icons(f, &v.power);
    }
    preview(f, v.shape, v.f_uhz, table, cache, work);
    for (i, row) in v.rows[..usize::from(v.n_rows)].iter().enumerate() {
        // A row outside the band is skipped (`view_in` left it unformatted)
        let (y, y1) = row_rows(i);
        if !f.rows_hit(y, y1) {
            continue;
        }
        if i == usize::from(v.sel) {
            rect(f, Area { x0: ROW_COLS.0, x1: ROW_COLS.1, y0: y, y1 }, SURFACE_HI);
            rect(f, Area { x0: ROW_COLS.0, x1: BAR_X1, y0: y, y1 }, GREEN);
            if let Some(k) = row.cursor.map(usize::from) {
                // the underline: two rows under the edited digit, one glyph advance wide
                let s = row.value.as_str();
                let x = VALUE_X + FACE_M.width(s.get(..k).unwrap_or(s));
                let w = s
                    .get(k..)
                    .and_then(|t| t.chars().next())
                    .map_or(0, |c| FACE_M.width(c.encode_utf8(&mut [0; 4])));
                if w > 0 {
                    rect(f, Area { x0: x, x1: x + w - 1, y0: y + 15, y1: y + 16 }, Code::WHITE);
                }
            }
        }
        face::text(f, FACE_S, row.label, LABEL_X, y + 12, GREY2);
        let (number, unit) = value_parts(row.value.as_str(), row.number_len);
        let w = face::text(f, FACE_M, number, VALUE_X, y + 14, Code::WHITE);
        face::text(f, FACE_S, unit, VALUE_X + w, y + 14, Code::WHITE);
    }
    // Scroll marks (invented): more rows above / below the window.
    // the last visible row (a window that has rows below it is full: `MENU_ROWS` or `MAX_ROWS`
    // rows)
    let (top, last) = (row_rows(0), row_rows(usize::from(v.n_rows).saturating_sub(1)));
    if v.more_above && f.rows_hit(top.0, top.1) {
        face::text(f, FACE_S, "^", MARK_X, top.0 + 12, GREY2);
    }
    if v.more_below && f.rows_hit(last.0, last.1) {
        face::text(f, FACE_S, "v", MARK_X, last.0 + 12, GREY2);
    }
    tray::ground(f);
    let empty = Item { title: "", value: "", selected: false, chevron: false };
    let cells = [
        Item { title: "Wave", value: v.wave, ..empty },
        v.alternate.map_or(empty, |l| Item { title: TRAY_ALTERNATE_TITLE, value: l, ..empty }),
        Item { title: TRAY_PREV_ROW, ..empty },
        Item { title: TRAY_NEXT_ROW, ..empty },
    ];
    for (k, it) in cells.iter().enumerate() {
        tray::cell(f, k as i32, it);
    }
}

/// F2 tray cell title (invented): the value under it names the field the selected row changes to
/// (`GenView::alternate`, e.g. Frequency -> Period); not "Switch", which on the channel menu means
/// on / off.
pub(crate) const TRAY_ALTERNATE_TITLE: &str = "Swap to";
/// F3 / F4 tray cells (invented): one-line actions (title only, `tray::cell`), the row selection up
/// / down.
pub(crate) const TRAY_PREV_ROW: &str = "Previous";
pub(crate) const TRAY_NEXT_ROW: &str = "Next";

fn preview(
    f: &mut Frame,
    shape: scope_core::gen::Shape,
    f_uhz: u64,
    table: &scope_core::gen::TablePreview,
    cache: &PreviewCache,
    work: impl BandWork,
) {
    let a = PREVIEW;
    // A band outside the box takes no sample
    if !f.rows_hit(a.y0, a.y1) {
        return;
    }
    rect(f, a, SURFACE);
    hline(f, a.x0, a.x1, MIDLINE, LINE);
    if table_missing(shape, table) {
        // the table of this file slot is not loaded (loading, or the load failed); invented: the
        // note on the midline
        face::text_c(f, FACE_S, "No table loaded", a.x0, a.x1, MIDLINE - 4, GREY2);
        return;
    }
    curve(f, shape, f_uhz, table, cache, work, |f, px, lo, hi| vline(f, px, lo, hi + 1, GREEN));
}
