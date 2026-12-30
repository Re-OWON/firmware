//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The table block (`Block::FftPeaks`): the title, one row per peak, the THD line in one panel. The
/// last word of a row (the level) ends at the right edge, the rest (number and frequency) starts at
/// the left edge; all digits have one width, so the frequencies stand in one column. The widest
/// line sets the panel's width: the first band of a frame measures them all into `width` (None =
/// not yet), every band formats only the lines it shows.
#[inline(never)] // cold: only with the Peaks item On
pub(super) fn draw_table(
    f: &mut Frame,
    l: &FftLabel,
    bottom: i32,
    width: &Cell<Option<i32>>,
    work: impl BandWork,
) {
    let title = || {
        let mut t = Line::new();
        let _ = work.format(|| l.line1(&mut t));
        t
    };
    let row = |i: usize| {
        let mut t = Text24::new();
        let _ = work.body_line(|| l.body_line(i, &mut t));
        t
    };
    let w = width.get().unwrap_or_else(|| {
        (0..l.body_len())
            .map(|i| text_width(row(i).as_str()))
            .fold(text_width(title().as_str()), i32::max)
    });
    width.set(Some(w));
    rect(f, Area { x0: RIGHT - w - 1, x1: RIGHT + 1, y0: ROW_TOP, y1: bottom }, carbon::SURFACE);
    let hit = |f: &Frame, line: i32| {
        f.rows_hit(ROW_TOP + CELL_H * line, ROW_TOP + CELL_H * (line + 1) - 1)
    };
    if hit(f, 0) {
        slot_text(f, ("", title().as_str()), RIGHT - w, RIGHT, base(0), Code::WHITE);
    }
    for i in 0..l.body_len() {
        let line = 1 + i as i32;
        if hit(f, line) {
            let t = row(i);
            let t = t.as_str();
            let level = t.bytes().rposition(|b| b == b' ').map_or(0, |space| space + 1);
            slot_text(f, t.split_at(level), RIGHT - w, RIGHT, base(line), Code::WHITE);
        }
    }
}
