//! The numbers on the grid lines of the spectrum: the frequencies in the top row, the levels at the
//! left edge of the plot.
use super::{DB_PER_DIV, FftLabel, LabelText, ROW_TOP, exact};
use crate::cursor::{COL_MIN, PX_PER_DIV};
use crate::draw::{Area, CELL_H, KEY_AREA, text_cell, text_width};
use crate::{Code, Frame, carbon};
use core::fmt::Write;

/// The numbers of the frequency axis: at the left edge of the plot and at every second grid line,
/// as one is wider than a division.
pub(super) const AXIS_NUMBERS: usize = 6;
/// The top row of their cells: the last text line above the label.
pub(crate) const AXIS_TOP: i32 = ROW_TOP - CELL_H;
/// The division from the left edge of the plot whose grid line number `i` stands on.
pub(super) const fn axis_div(i: usize) -> u32 {
    2 * i as u32
}
/// The last row of the lowest number of the axes.
pub(crate) const AXIS_LAST: i32 = left_top(LEFT_NUMBERS - 1) + CELL_H - 1;
/// The levels at the left edge of the plot: of every second grid line from the one under the top
/// line on. That one's number would stand among the frequencies, and the noise floor covers the
/// bottom line.
pub(crate) const LEFT_NUMBERS: usize = 4;
/// The division from the top line whose grid line level `i` stands on.
const fn level_div(i: usize) -> i32 {
    2 * i as i32 + 1
}
/// The first column of the numbers at the left edge: the line of 0 Hz, three columns wide, stays in
/// view left of them.
const LEFT_X: i32 = COL_MIN + 3;

/// The top row of the cell of level `i`: centred on its grid line.
pub(crate) const fn left_top(i: usize) -> i32 {
    KEY_AREA.y0 + PX_PER_DIV * level_div(i) - CELL_H / 2
}
const _: () = assert!(left_top(0) >= ROW_TOP);

/// The first column of number `i` of the frequency axis, `text`: centred on its grid line, that of
/// the left edge beside it.
pub(super) fn axis_x(i: usize, text: &str) -> i32 {
    if i == 0 { LEFT_X } else { COL_MIN + PX_PER_DIV * axis_div(i) as i32 - text_width(text) / 2 }
}

impl FftLabel {
    /// Number `i` of the axes (`AXIS_NUMBERS`, then `LEFT_NUMBERS`): the exact frequency of its
    /// grid line (`axis_div`), "0Hz", "100k", "62.5k", "125m", or the level of its line, "-10";
    /// none in the linear Unit, whose rows are no dB steps. No line lies beyond half the sample
    /// rate: the view ends 10 divisions from 0 Hz (x1) or at least 12 (`fft_mcu::Fold::columns`).
    pub(super) fn axis_number<W: Write>(&self, i: usize, w: &mut W) -> core::fmt::Result {
        if let Some(level) = i.checked_sub(AXIS_NUMBERS) {
            if self.linear {
                return Ok(());
            }
            let below = i64::from(level_div(level)) * i64::from(DB_PER_DIV);
            return exact(w, self.top_db() - below, 0, "");
        }
        let div = self.first_div + axis_div(i);
        let micro_hz = u64::from(div) * self.micro_hz_per_div;
        exact(w, micro_hz as i64, -6, if div == 0 { "Hz" } else { "" })
    }
}

impl LabelText {
    /// The cell of level `i` at the left edge.
    pub(crate) fn left_cell(&self, i: usize) -> Area {
        level_cell(i, LEFT_X + text_width(self.axis[AXIS_NUMBERS + i].as_str()) - 1)
    }
}

/// The cell of level `i` that ends in column `x1`.
pub(crate) const fn level_cell(i: usize, x1: i32) -> Area {
    Area { x0: LEFT_X, x1, y0: left_top(i), y1: left_top(i) + CELL_H - 1 }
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
            None => (axis_x(i, number), AXIS_TOP),
            Some(level) if t.left[level] => (LEFT_X, left_top(level)),
            Some(_) => continue,
        };
        if number.is_empty() || !f.rows_hit(top, top + CELL_H - 1) {
            continue;
        }
        if free(number_cell(number, x, top)) {
            text_cell(f, number, x, top, carbon::GREY2, Code::BLACK);
        }
    }
}
