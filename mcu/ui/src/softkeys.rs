//! The soft-key columns (manual p27): the four boxes that the menu bar, the status cells and the
//! tray share, and the rows the host checkers read as the bar.

use crate::draw::Area;

/// First row of the bar (manual p27 figure: boxes rows 210..238 of 240; row 239 = bar ground).
pub const MENU_Y0: i32 = 209;
/// Text budget of a box, in characters.
pub const BOX_CHARS: usize = 12;

/// Box `slot` columns (inclusive): pitch 80, 2-px gaps (p27: 2..79 / 82..159 / 162..238 / 241..317
/// within +-1).
pub const fn box_cols(slot: i32) -> (i32, i32) {
    (80 * slot + 1, 80 * slot + 78)
}

/// The whole bar area (the FPGA layers do not show here while a bar screen is open).
pub const BAR: Area = Area { x0: 0, x1: 319, y0: MENU_Y0, y1: 239 };
