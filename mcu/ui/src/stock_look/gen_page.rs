//! The stock look of the GEN page (today's look, `ui-stock`): code cut unchanged from gen_screen.rs;
//! the preview curve comes from the shared `gen_screen::curve`.

use super::{curve, table_missing, GenView, Output, PreviewCache, MAX_ROWS};
use crate::draw::{hline, rect, text, vline, Area, FONT};
use crate::softkeys;
use crate::{stock, Code, Frame};
use fpgamap::gen;

/// Preview box (two periods of the table).
pub const PREVIEW: Area = Area { x0: 10, x1: 309, y0: 22, y1: 101 };
/// The preview's curve: its height in rows (h = y1 - y0 - 4) and its bottom row (a sample's row offset counts up from it).
pub(crate) const PREVIEW_H: i64 = (PREVIEW.y1 - PREVIEW.y0 - 4) as i64;
pub(crate) const CURVE_BOTTOM: i32 = PREVIEW.y1 - 2;
/// First row baseline and row pitch; label / value columns.
pub const ROW_Y0: i32 = 118;
pub const ROW_PITCH: i32 = 15;
pub const LABEL_X: i32 = 16;
pub const VALUE_X: i32 = 120;
/// The Load row's unit (the stock fonts are ASCII).
pub(crate) const LOAD_UNIT: &str = "Ohm";
/// The scroll marks' colour (gen_tests `mod_row_follows_load_and_scrolls_the_window`).
#[cfg(test)]
pub(crate) const MARK_INK: Code = stock::LIGHT_GREY;

/// Screen rows of the visible row `i` (label, value, the ">" mark and the digit underline at baseline + 2): the
/// FONT cell rows around its baseline.
pub(crate) const fn row_rows(i: usize) -> (i32, i32) {
    let base = ROW_Y0 + ROW_PITCH * i as i32;
    let top = base - FONT.baseline as i32;
    (top, top + FONT.character_size.height as i32 - 1)
}

/// Rows shown while a menu is open over the page: those whose band ends above the menu's first row (`menu::BAR_TOP`;
/// the stock soft-key bar leaves all `MAX_ROWS`).
pub(crate) const MENU_ROWS: usize = rows_above(crate::menu::BAR_TOP);
const fn rows_above(top: i32) -> usize {
    let mut n = 0;
    while n < MAX_ROWS && row_rows(n).1 < top {
        n += 1;
    }
    n
}
const _: () = assert!(MENU_ROWS == MAX_ROWS);

/// `draw_with` reading the preview curve from `cache` when it holds the shown setting (the fw fills
/// it once per setting change before the band draw, so a band takes no `gen::Sampler::at`); a cache of another setting
/// is not read (the curve is sampled per column, the same values).
pub fn draw_cached(f: &mut Frame, v: &GenView, table: &gen::TablePreview, cache: &PreviewCache) {
    f.clear(stock::BACKGROUND);
    // Top bar: mode tag + output state + shape.
    rect(f, Area { x0: 3, x1: 36, y0: 2, y1: 17 }, stock::PANEL);
    text(f, "GEN", 11, 13, stock::GREEN);
    text(f, v.title.as_str(), 46, 13, Code::WHITE);
    let (out, out_colour) = match v.out {
        Output::On => ("Output ON", stock::GREEN),
        Output::Off => ("Output OFF", stock::LIGHT_GREY),
        Output::Note(note) => (note, stock::RED),
    };
    text(f, out, 310 - 6 * out.len() as i32, 13, out_colour);
    preview(f, v.shape, v.f_uhz, table, cache);
    for (i, row) in v.rows[..usize::from(v.n_rows)].iter().enumerate() {
        // A row outside the band is skipped (`view_in` left it unformatted)
        let (y0, y1) = row_rows(i);
        if !f.rows_hit(y0, y1) {
            continue;
        }
        let y = ROW_Y0 + ROW_PITCH * i as i32;
        let selected = i == usize::from(v.sel);
        let c = if selected { stock::GREEN } else { Code::WHITE };
        if selected {
            text(f, ">", LABEL_X - 10, y, c);
        }
        text(f, row.label, LABEL_X, y, c);
        text(f, row.value.as_str(), VALUE_X, y, c);
        if let (true, Some(k)) = (selected, row.cursor) {
            let x = VALUE_X + 6 * k as i32;
            hline(f, x, x + 4, y + 2, c);
        }
    }
    // Scroll marks: more rows above / below the window.
    if v.more_above && f.rows_hit(row_rows(0).0, row_rows(0).1) {
        text(f, "^", 300, ROW_Y0, stock::LIGHT_GREY);
    }
    let last_i = usize::from(v.n_rows).saturating_sub(1);
    let last = row_rows(last_i);
    if v.more_below && f.rows_hit(last.0, last.1) {
        text(f, "v", 300, ROW_Y0 + ROW_PITCH * last_i as i32, stock::LIGHT_GREY);
    }
    if f.rows_hit(softkeys::BAR.y0, softkeys::BAR.y1) {
        soft_keys(f, v);
    }
}

fn preview(f: &mut Frame, shape: gen::Shape, f_uhz: u64, table: &gen::TablePreview, cache: &PreviewCache) {
    let a = PREVIEW;
    // A band outside the box takes no sample (the curve and the note stay inside rows y0..=y1)
    if !f.rows_hit(a.y0, a.y1) {
        return;
    }
    rect(f, a, stock::PANEL);
    if table_missing(shape, table) {
        // the table of this file slot is not loaded (loading, or the load failed)
        let t = "No table loaded";
        text(f, t, (a.x0 + a.x1) / 2 - 3 * t.len() as i32, (a.y0 + a.y1) / 2 + 4, stock::LIGHT_GREY);
        return;
    }
    curve(f, shape, f_uhz, table, cache, |f, px, lo, hi| vline(f, px, lo, hi, stock::CYAN));
}

fn soft_keys(f: &mut Frame, v: &GenView) {
    softkeys::clear(f);
    let boxes: [Option<(&str, &str, bool)>; 4] = [
        Some(("Wave", v.wave, true)),
        v.alternate.map(|l| ("Switch", l, false)),
        Some(("Select", "Prev", false)),
        Some(("Select", "Next", false)),
    ];
    for (slot, b) in boxes.iter().enumerate() {
        let Some((title, label, hl)) = *b else { continue };
        softkeys::key(f, slot as i32, title, label, hl);
    }
}
