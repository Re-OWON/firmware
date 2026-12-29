//! The texts at the top left of the plot: the placement of the FFT range text and the REF info
//! lines below the cursor readout box (`left_stack`), and the REF info lines themselves.

use crate::band_work::BandWork;
use crate::draw::KEY_AREA;
use crate::quantity::{chrome3, timebase_text};
use crate::{Frame, carbon};
use embedded_graphics::prelude::*;

/// First row of the REF info lines (top of the cell, Baseline::Top): inside the plot below the top
/// bar (rows 0..=18) and the frame row 19 + its 2-pixel ticks, as the cursor readout (cursor.rs
/// ROW_MIN + 2).
pub const REF_INFO_ROW: i32 = KEY_AREA.y0 + 3;
/// Left column of the REF info lines (cursor readout column, cursor.rs COL_MIN + 2).
pub const REF_INFO_COL: i32 = KEY_AREA.x0 + 3;
/// Line pitch of the info lines (the 12-row text cell of `draw::text`).
pub const REF_INFO_PITCH: i32 = 12;
/// First row and height of the FFT range text's box (under the `M:` box of the top bar) when
/// nothing is above it.
pub const RANGE_TOP: i32 = KEY_AREA.y0 + 1;
pub const RANGE_H: i32 = 13;

/// The texts at the top left of the plot stack top-down instead of overlapping: the cursor readout
/// box (`cursor::readout_rows`), the FFT range text (`fft` = FFT on), the REF info lines
/// (`ref_lines`). A text whose rows would hit one above it starts right below that one. Returns
/// (first row of the range box, first row of the first REF info line); with no cursors and no FFT
/// the REF lines stay at REF_INFO_ROW. Rows only (no value formatted), so the placement is the same
/// in every band and does not follow the readout box dodging to the right.
pub fn left_stack(readout: Option<(i32, i32)>, fft: bool, ref_lines: usize) -> (i32, i32) {
    let hit = |a: (i32, i32), b: (i32, i32)| a.0 <= b.1 && b.0 <= a.1;
    let mut range_top = RANGE_TOP;
    if let Some(r) = readout.filter(|&r| hit((range_top, range_top + RANGE_H - 1), r)) {
        range_top = r.1 + 1;
    }
    let mut taken = [readout, fft.then_some((range_top, range_top + RANGE_H - 1))];
    taken.sort_unstable_by_key(|t| t.map(|r| r.0));
    let h = ref_lines as i32 * REF_INFO_PITCH;
    let mut ref_top = REF_INFO_ROW;
    for r in taken.into_iter().flatten() {
        if h > 0 && hit((ref_top, ref_top + h - 1), r) {
            ref_top = r.1 + 1;
        }
    }
    (range_top, ref_top)
}

/// Number of REF info lines `ref_info` draws: one per shown slot with info, plus the "missing"
/// line.
pub fn ref_info_lines(refs: &crate::refs::RefShown) -> usize {
    (0..scope_core::refwave::SLOTS).filter(|&s| refs.info(s).is_some()).count()
        + usize::from(refs.missing().is_some())
}

/// The REF info line of shown slot `slot`: "R<n> CH<s> <V/div at the probe tip> <time/div>", e.g.
/// "R1 CH1 1.00V 500μs" (the chrome V/div format `chrome3` and the time/div text `timebase_text`,
/// as the bottom and top bars).
pub fn ref_info_line(
    w: &mut crate::text::Text24,
    slot: usize,
    info: &scope_core::refwave::Info,
) -> core::fmt::Result {
    let range = (info.range as usize).min(scope_core::fe::VDIV_UV.len() - 1);
    let probe = scope_core::user::Probe::of_option(info.probe);
    use crate::text::write_dec;
    use core::fmt::Write;
    w.write_char('R')?;
    write_dec(w, slot as u64 + 1, 0)?;
    w.write_str(" CH")?;
    write_dec(w, u64::from(info.source) + 1, 0)?;
    w.write_char(' ')?;
    chrome3(
        w,
        i64::from(scope_core::fe::VDIV_UV[range]) * i64::from(probe.factor()),
        -6,
        probe.unit().text(),
    )?;
    w.write_char(' ')?;
    timebase_text(w, info.tb.label())
}

/// The REF info lines upper left in the plot (manual 'Display On': address number and waveform
/// information upper left): one line per shown slot (R1 first), then the last Display On that found
/// nothing ("R<n>: No waveform saved"); REF colour (palette 12 = the FPGA REF_COLOUR) on the panel
/// colour as the cursor readout. `first_row` = the top row of the first line (`left_stack`: below
/// the cursor readout box and the FFT range text).
pub fn ref_info(f: &mut Frame, refs: &crate::refs::RefShown, first_row: i32) {
    ref_info_through(f, refs, first_row, crate::band_work::Direct);
}

/// `ref_info` with its texts formatted through `work`. Drawn only with a REF state.
#[inline(never)]
pub(crate) fn ref_info_through(
    f: &mut Frame,
    refs: &crate::refs::RefShown,
    first_row: i32,
    work: impl BandWork,
) {
    use core::fmt::Write;
    let mut line = 0;
    // A line's text is formatted only when the band holds one of its rows
    let mut put = |format: &mut dyn FnMut(&mut crate::text::Text24)| {
        let at = Point::new(REF_INFO_COL, first_row + REF_INFO_PITCH * line);
        line += 1;
        if !f.rows_hit(at.y, at.y + REF_INFO_PITCH - 1) {
            return;
        }
        let mut t = crate::text::Text24::new();
        work.format(|| format(&mut t));
        crate::draw::text_cell(f, t.as_str(), at.x, at.y, carbon::MAGENTA, carbon::SURFACE);
    };
    for slot in 0..scope_core::refwave::SLOTS {
        if let Some(info) = refs.info(slot) {
            put(&mut |t| {
                let _ = ref_info_line(t, slot, &info);
            });
        }
    }
    if let Some((slot, why)) = refs.missing() {
        put(&mut |t| {
            // Plain writes, no write!: core::fmt::write sits in slow flash.
            let _ = t.write_char('R');
            let _ = crate::text::write_dec(t, u64::from(slot) + 1, 1);
            let _ = t.write_str(": ");
            let _ = t.write_str(why.text());
        });
    }
}
