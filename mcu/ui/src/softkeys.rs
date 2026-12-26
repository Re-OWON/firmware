//! The soft-key bar (manual p27): the four boxes along the bottom rows that the menu, the DMM
//! screen and the GEN screen all draw. One owner for the geometry and the box drawing; each screen
//! decides only what the boxes say.

use crate::draw::{Area, hline, rect, text, text_width};
use crate::{Code, Frame, carbon};

/// First row of the bar (manual p27 figure: boxes rows 210..238 of 240; row 239 = bar ground).
pub const MENU_Y0: i32 = 209;
pub const BOX_TOP: i32 = MENU_Y0 + 1;
pub const BOX_BOTTOM: i32 = 238;
pub const TITLE_BASELINE: i32 = 220;
pub const VALUE_BASELINE: i32 = 233;
/// Highlight rows of the value line (FONT_6X12 cell rows baseline-9 ..= baseline+2).
const HL_TOP: i32 = VALUE_BASELINE - 10;
const HL_BOTTOM: i32 = VALUE_BASELINE + 3;
/// Text budget per box: 76 inner px / 6 px per glyph.
pub const BOX_CHARS: usize = 12;

/// Box `slot` columns (inclusive): pitch 80, 2-px gaps (p27: 2..79 / 82..159 / 162..238 / 241..317
/// within +-1).
pub const fn box_cols(slot: i32) -> (i32, i32) {
    (80 * slot + 1, 80 * slot + 78)
}

/// The whole bar area (cleared before drawing; the FPGA layers do not show here while a bar screen
/// is open).
pub const BAR: Area = Area { x0: 0, x1: 319, y0: MENU_Y0, y1: 239 };

/// Clear the bar area to the bar ground before the boxes are drawn.
pub fn clear(f: &mut Frame) {
    rect(f, BAR, Code::BLACK);
}

/// The empty box of `slot`: panel fill with the rounded top corners.
pub fn fill(f: &mut Frame, slot: i32) {
    let (x0, x1) = box_cols(slot);
    rect(f, Area { x0, x1, y0: BOX_TOP + 1, y1: BOX_BOTTOM }, carbon::GROUND);
    hline(f, x0 + 1, x1 - 1, BOX_TOP, carbon::GROUND);
}

/// A complete title / value box (fill, title line, value line; `hl` = the value on the highlight
/// block). Used as is by the DMM and GEN bars.
pub fn key(f: &mut Frame, slot: i32, title: &str, value: &str, hl: bool) {
    fill(f, slot);
    two_line(f, slot, title, value, hl);
}

/// The two text lines of a title / value box on an already filled box.
pub(crate) fn two_line(f: &mut Frame, slot: i32, title: &str, value: &str, hl: bool) {
    centred(f, title, slot, TITLE_BASELINE, Code::WHITE);
    if hl {
        highlighted(f, value, slot);
    } else {
        centred(f, value, slot, VALUE_BASELINE, Code::WHITE);
    }
}

pub(crate) fn centred(f: &mut Frame, s: &str, slot: i32, baseline: i32, c: Code) {
    let (x0, x1) = box_cols(slot);
    let x = x0 + (x1 - x0 + 1 - text_width(s)) / 2;
    text(f, s, x, baseline, c);
}

pub(crate) fn highlighted(f: &mut Frame, s: &str, slot: i32) {
    let (x0, x1) = box_cols(slot);
    let w = text_width(s) + 4;
    let hx = x0 + (x1 - x0 + 1 - w) / 2;
    rect(f, Area { x0: hx, x1: hx + w - 1, y0: HL_TOP, y1: HL_BOTTOM }, crate::look::SELECT_FILL);
    text(f, s, hx + 2, VALUE_BASELINE, crate::look::SELECT_INK);
}
