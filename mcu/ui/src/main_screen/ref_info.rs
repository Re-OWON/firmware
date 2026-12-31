//! The places of the texts on the plot (`left_texts`), and the REF info lines themselves.

use crate::band_work::BandWork;
use crate::cursor::{self, Cursors, ReadoutPlace};
use crate::draw::Area;
use crate::fft_label::{Block, ROW_TOP};
use crate::measure_view;
use crate::quantity::{chrome3, timebase_text};
use crate::refs::RefShown;
use crate::{Frame, carbon, menu};
use embedded_graphics::prelude::*;
use scope_core::ref_shown::ShownRef;

/// Line pitch of the info lines (the 12-row text cell of `draw::text`).
pub const REF_INFO_PITCH: i32 = 12;
/// Free rows between two groups of texts, so that they do not read as one box.
pub const TEXT_GAP: i32 = 3;

/// The places of the cursor readout box and the REF info lines at the left of the plot and of the
/// measurements at its bottom. Rows only (no value formatted): the same in every band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeftTexts {
    /// The cursor readout box; None without cursors.
    pub readout: Option<ReadoutPlace>,
    /// First row of the first REF info line.
    pub ref_top: i32,
    /// Last row of the last one; 0 = no line.
    pub ref_last: i32,
    /// Text lines of the measurements (`measure_view::MeasureView::lines`).
    pub measure_lines: i32,
}

impl LeftTexts {
    /// No text at the left of the plot has a row of `cell`; the measurements end at `meas_bottom`.
    pub(crate) fn leave(&self, cell: Area, meas_bottom: i32) -> bool {
        let meets = |(first, last): (i32, i32)| cell.y1 >= first && cell.y0 <= last;
        let readout = self.readout.filter(|place| !place.right);
        !(readout.is_some_and(|place| meets(place.rows))
            || meets((self.ref_top, self.ref_last))
            || meets(measure_view::rows_lines(meas_bottom, self.measure_lines)))
    }
}

/// Places the texts of a screen that shows the label block `block` at the top right: the cursor
/// readout box (`cursor::readout_rows`), the REF info lines from `ROW_TOP` down or below the box
/// they would hit, and from `meas_bottom` up as many lines of measurements as stay below all of
/// them (Stats: never the header alone). Above `ROW_TOP` are the letters of the upright cursor
/// lines and the trigger-time marker. The box of the FFT cursors stands at the label
/// (`Block::readout_rows`), where it hides no line at the left of the spectrum, unless that costs a
/// line of measurements. Measurements of one column end left of the label and may stand beside it.
pub fn left_texts(
    (user, shown): (&menu::UserSettings, &scope_core::setup::Setup),
    cursors: &Cursors,
    block: Option<Block>,
    refs: &RefShown,
    meas_bottom: i32,
) -> LeftTexts {
    let ref_rows = ref_info_lines(refs) as i32 * REF_INFO_PITCH;
    // (first REF row, last REF row, last row of the box and the REF lines)
    let stack = |readout: Option<(i32, i32)>| {
        let hit = readout.filter(|&(first, _)| first < ROW_TOP + ref_rows + TEXT_GAP);
        let ref_top = hit.map_or(ROW_TOP, |(_, last)| last + 1 + TEXT_GAP);
        let ref_last = if ref_rows > 0 { ref_top + ref_rows - 1 } else { 0 };
        (ref_top, ref_last, readout.map_or(0, |(_, last)| last).max(ref_last))
    };
    let types = user.measures_shown().count_ones();
    let lines = measure_view::text_lines(user.show(), types);
    // one row stays free above the measurements
    let measures_top = meas_bottom - lines.min(measure_view::COLUMN_LINES) * REF_INFO_PITCH;
    let above_measures = |readout| stack(Some(readout)).2 < measures_top;
    let kind = cursor::Kind::on_picture(user, shown);
    // above it stand the numbers of the frequency axis, or the markers of an X-Y figure
    let taken = shown.xy || block.is_some_and(|b| b != Block::MATH);
    let volt_top = if taken { ROW_TOP } else { cursor::VOLT_TOP };
    let readout = cursor::readout_rows(cursors, kind, volt_top, &above_measures);
    let one_column = user.show() != 2 && types <= measure_view::COLUMN_LINES as u32;
    let block_last = block.filter(|_| !one_column).map_or(0, Block::last_row);
    let measure_lines = |last: i32| {
        let lines = lines.min((meas_bottom - last.max(block_last) - 1) / REF_INFO_PITCH);
        if user.show() == 2 && lines == 1 { 0 } else { lines }
    };
    let (ref_top, ref_last, last) = stack(readout);
    let left = LeftTexts {
        readout: readout.map(|rows| ReadoutPlace { rows, right: false }),
        ref_top,
        ref_last,
        measure_lines: measure_lines(last),
    };
    if let (cursor::Kind::Freq, Some(block)) = (kind, block) {
        let rows = block.readout_rows();
        let (ref_top, ref_last, _) = stack(None);
        if measure_lines(ref_last.max(rows.1)) == left.measure_lines {
            return LeftTexts {
                readout: Some(ReadoutPlace { rows, right: true }),
                ref_top,
                ref_last,
                measure_lines: left.measure_lines,
            };
        }
    }
    left
}

/// Number of REF info lines `ref_info` draws: one per shown slot with info, plus the "missing"
/// line.
pub fn ref_info_lines(refs: &RefShown) -> usize {
    (0..scope_core::refwave::SLOTS).filter(|&s| refs.slot(s).is_some()).count()
        + usize::from(refs.missing().is_some())
}

/// The REF info line of shown slot `slot`: "R<n> CH<s> <V/div at the probe tip> <time/div>", e.g.
/// "R1 CH1 1.00V 500μs" (the chrome V/div format `chrome3` and the time/div text `timebase_text`,
/// as the bottom and top bars). Of a spectrum "R1 FFT 50.0kHz/div", or "R1 hidden 50.0kHz/div"
/// while it is not drawn.
pub fn ref_info_line(
    w: &mut crate::text::Text24,
    slot: usize,
    shown: &ShownRef,
) -> core::fmt::Result {
    use crate::text::write_dec;
    use core::fmt::Write;
    w.write_char('R')?;
    write_dec(w, slot as u64 + 1, 0)?;
    let info = match shown {
        ShownRef::Trace(info) => info,
        ShownRef::Spectrum(hz) | ShownRef::HiddenSpectrum(hz) => {
            let hidden = matches!(shown, ShownRef::HiddenSpectrum(_));
            w.write_str(if hidden { " hidden " } else { " FFT " })?;
            chrome3(w, i64::from(u16::from_le_bytes(hz.digits)), i32::from(hz.exp), "Hz")?;
            return w.write_str("/div");
        }
    };
    let range = (info.range as usize).min(scope_core::fe::VDIV_UV.len() - 1);
    let probe = scope_core::user::Probe::of_option(info.probe);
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
/// colour as the cursor readout. `first_row` = the top row of the first line (`left_texts`).
pub fn ref_info(f: &mut Frame, refs: &RefShown, first_row: i32) {
    ref_info_through(f, refs, first_row, crate::band_work::Direct);
}

/// `ref_info` with its texts formatted through `work`. Drawn only with a REF state.
#[inline(never)]
pub(crate) fn ref_info_through(
    f: &mut Frame,
    refs: &RefShown,
    first_row: i32,
    work: impl BandWork,
) {
    use core::fmt::Write;
    let mut line = 0;
    // A line's text is formatted only when the band holds one of its rows
    let mut put = |format: &mut dyn FnMut(&mut crate::text::Text24)| {
        let at = Point::new(cursor::LEFT_TEXT_X, first_row + REF_INFO_PITCH * line);
        line += 1;
        if !f.rows_hit(at.y, at.y + REF_INFO_PITCH - 1) {
            return;
        }
        let mut t = crate::text::Text24::new();
        work.format(|| format(&mut t));
        crate::draw::text_cell(f, t.as_str(), at.x, at.y, carbon::MAGENTA, carbon::SURFACE);
    };
    for slot in 0..scope_core::refwave::SLOTS {
        if let Some(shown) = refs.slot(slot) {
            put(&mut |t| {
                let _ = ref_info_line(t, slot, &shown);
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
