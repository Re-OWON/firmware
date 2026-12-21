//! The fresh-look tray (tray B, user's choice; retired mock (last at ab6b6b861) mcu/host/src/fresh/screens.rs `tray`): four cells over rows
//! `TOP ..= BOTTOM` on a GROUND strip, cell k at x 80k+1 ..= 80k+78 (`softkeys::box_cols`), each a SURFACE (or, selected,
//! WHITE) box with its title (S face, GREY2 / BLACK) and value (S face, WHITE / BLACK) centred, an optional chevron. A cell with
//! a title and no value is one line: the title alone, vertically centred (`TITLE_ONLY_BASE`) in the value ink.
//! A primitive only: no focus or pressed state; the Choice peek list is drawn over a cell by fresh_look/menu_bar.rs. Band-aware: a band that misses the
//! tray rows costs the row test only. Compiled in both looks (lib.rs: the host bar reader reads its geometry); only the fresh screens draw it.

use crate::carbon::GROUND;
#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
use crate::carbon::{GREY2, SURFACE};
use crate::draw::{rect, Area};
#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
use crate::face::{self, T2};
#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
use crate::Code;
use crate::Frame;

/// First row of the tray (the GROUND strip).
pub const TOP: i32 = 215;
/// Last row of the tray.
pub const BOTTOM: i32 = TOP + 24;

/// Title and value baselines of a cell (the S face: cap 8 rows, descent 2): the title descenders end at TOP+11, the value caps
/// start at TOP+13, so row TOP+12 is empty in a two-line cell (asserted over every menu string in
/// menu_bar_tests).
pub const TITLE_BASE: i32 = TOP + 10;
pub const VALUE_BASE: i32 = TOP + 21;
/// Baseline of a title-only cell (title, empty value): the one line sits vertically centred in the box rows TOP+1..=TOP+23,
/// drawn in the value ink (WHITE, BLACK when selected) as the one line of the cell.
pub const TITLE_ONLY_BASE: i32 = TOP + 16;

/// The eight pixels of the chevron of a cell whose last column is `x1` (centred on row TOP+12 at x1-8, GREY2).
pub fn chevron_pixels(x1: i32) -> [(i32, i32); 8] {
    let (x, y) = (x1 - 8, TOP + 12);
    let mut p = [(0, 0); 8];
    for i in 0..4 {
        p[2 * i as usize] = (x + i, y - 3 + i);
        p[2 * i as usize + 1] = (x + i, y + 3 - i);
    }
    p
}

#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
/// One tray cell. An empty cell (no title, no value) is the SURFACE box alone.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    pub title: &'a str,
    pub value: &'a str,
    pub selected: bool,
    pub chevron: bool,
}

/// The GROUND strip under the cells (rows TOP..=BOTTOM, full width).
pub fn ground(f: &mut Frame) {
    if f.rows_hit(TOP, BOTTOM) {
        rect(f, Area { x0: 0, x1: crate::WIDTH as i32 - 1, y0: TOP, y1: BOTTOM }, GROUND);
    }
}

#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
/// Cell `k` (0..=3): box rows TOP+1..=TOP+23, title baseline TOP+10, value baseline TOP+21 (a title without a value:
/// `TITLE_ONLY_BASE`, value ink), chevron centred on row TOP+12 at x1-8.
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub fn cell(f: &mut Frame, k: i32, it: &Item<'_>) {
    if !f.rows_hit(TOP + 1, TOP + 23) {
        return;
    }
    let (x0, x1) = crate::softkeys::box_cols(k);
    let (fill, title_ink, value_ink) = if it.selected { (Code::WHITE, Code::BLACK, Code::BLACK) } else { (SURFACE, GREY2, Code::WHITE) };
    rect(f, Area { x0, x1, y0: TOP + 1, y1: TOP + 23 }, fill);
    if it.value.is_empty() {
        if !it.title.is_empty() {
            face::text_c(f, T2.s, it.title, x0, x1, TITLE_ONLY_BASE, value_ink);
        }
    } else if !it.title.is_empty() {
        face::text_c(f, T2.s, it.title, x0, x1, TITLE_BASE, title_ink);
    }
    if !it.value.is_empty() {
        face::text_c(f, T2.s, it.value, x0, x1, VALUE_BASE, value_ink);
    }
    if it.chevron {
        for (x, y) in chevron_pixels(x1) {
            crate::main_screen::px(f, x, y, GREY2);
        }
    }
}
