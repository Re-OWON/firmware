//! The numbers on the grid lines of the spectrum: the frequencies in the top row, the levels and
//! the frequency of the edge at the left edge of the plot.
use super::{DB_PER_DIV, FftLabel, LabelText, ROW_TOP, exact};
use crate::cursor::{COL_MIN, PX_PER_DIV};
use crate::draw::{Area, CELL_H, KEY_AREA, text_cell, text_width};
use crate::{Code, Frame, carbon};
use core::fmt::Write;

/// The numbers of the frequency axis: at every second grid line, as one is wider than a division.
pub(super) const AXIS_NUMBERS: usize = 5;
/// The top row of their cells: the last text line above the label.
pub(crate) const AXIS_TOP: i32 = ROW_TOP - CELL_H;
/// The division from the left edge of the plot whose grid line number `i` stands on.
pub(super) const fn axis_div(i: usize) -> u32 {
    2 * (i as u32 + 1)
}
/// The last row of the lowest number of the axes.
pub(crate) const AXIS_LAST: i32 = left_top(LEVELS - 1) + CELL_H - 1;
/// The numbers at the left edge of the plot: the `LEVELS`, then the frequency of the edge.
pub(crate) const LEFT_NUMBERS: usize = LEVELS + 1;
/// The levels of the top line and of every `LEVEL_DIVS`th one under it but the bottom line, which
/// the noise floor covers.
pub(super) const LEVELS: usize = 4;
const LEVEL_DIVS: i32 = 2;
/// Their first column: the line of 0 Hz, three columns wide, stays in view left of them.
const LEFT_X: i32 = COL_MIN + 3;

/// The top row of the cell of number `i` at the left edge: centred on its grid line, that of the
/// top line below the frame, the frequency under it.
pub(crate) const fn left_top(i: usize) -> i32 {
    if i == LEVELS {
        return ROW_TOP;
    }
    let line = KEY_AREA.y0 + PX_PER_DIV * LEVEL_DIVS * i as i32;
    if line - CELL_H / 2 < AXIS_TOP { AXIS_TOP } else { line - CELL_H / 2 }
}

/// The top row of the lowest place of number `i` at the left edge: the frequency has a second one,
/// right above the second level.
pub(crate) const fn left_lowest(i: usize) -> i32 {
    if i == LEVELS { left_top(1) - CELL_H } else { left_top(i) }
}
const _: () = assert!(left_lowest(LEVELS) > left_top(LEVELS));

impl FftLabel {
    /// Number `i` of the axes (`AXIS_NUMBERS`, then `LEFT_NUMBERS`): the exact frequency of its
    /// grid line (`axis_div`), "100k", "62.5k", "125m", or the level of its line, "-20"; none in
    /// the linear Unit, whose rows are no dB steps. That of the left edge has its unit, "500Hz", as
    /// it stands among levels; none at x1, where the edge is 0 Hz. No line lies beyond half the
    /// sample rate: the view ends 10 divisions from 0 Hz (x1) or at least 12
    /// (`fft_mcu::Fold::columns`).
    pub(super) fn axis_number<W: Write>(&self, i: usize, w: &mut W) -> core::fmt::Result {
        let (div, unit) = match i.checked_sub(AXIS_NUMBERS) {
            None => (axis_div(i), ""),
            Some(LEVELS) if self.zoomed => (0, "Hz"),
            Some(level) if level < LEVELS && !self.linear => {
                let below = level as i64 * i64::from(LEVEL_DIVS) * i64::from(DB_PER_DIV);
                return exact(w, self.top_db() - below, 0, "");
            }
            Some(_) => return Ok(()),
        };
        let micro_hz = u64::from(self.first_div + div) * self.micro_hz_per_div;
        exact(w, micro_hz as i64, -6, unit)
    }
}

impl LabelText {
    /// The cell of number `i` at the left edge with its top row on `top`.
    pub(crate) fn left_cell(&self, i: usize, top: i32) -> Area {
        number_cell(self.axis[AXIS_NUMBERS + i].as_str(), LEFT_X, top)
    }
}

/// The cell of the number `text` from column `x0` and row `top` on.
fn number_cell(text: &str, x0: i32, top: i32) -> Area {
    Area { x0, x1: x0 + text_width(text) - 1, y0: top, y1: top + CELL_H - 1 }
}

/// Draw the numbers of the frequency axis, each centred on its grid line, and those at the left
/// edge, on black: a grid or cursor line through a digit makes it another one. A number whose cell
/// is not `free` is left out: a part of it would be another number.
pub fn draw_axis(f: &mut Frame, t: &LabelText, free: impl Fn(Area) -> bool) {
    if t.block.is_none() {
        return;
    }
    for (i, number) in t.axis.iter().map(|n| n.as_str()).enumerate() {
        let (x, top) = match i.checked_sub(AXIS_NUMBERS) {
            None => {
                let line = COL_MIN + PX_PER_DIV * axis_div(i) as i32;
                (line - text_width(number) / 2, AXIS_TOP)
            }
            Some(left) => match t.left[left] {
                Some(top) => (LEFT_X, top),
                None => continue,
            },
        };
        if number.is_empty() || !f.rows_hit(top, top + CELL_H - 1) {
            continue;
        }
        if free(number_cell(number, x, top)) {
            text_cell(f, number, x, top, carbon::GREY2, Code::BLACK);
        }
    }
}
