//! Drawing primitives of the overlay screens (rectangles, lines, text at a baseline) and the
//! trace-area geometry they clip to. Every screen module draws through these; they sit below the
//! screens.

use crate::{Code, Frame};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// The FPGA graticule rectangle (frame lines included) = the only key area of the main screen.
pub const KEY_AREA: Area = Area { x0: 10, x1: 311, y0: 19, y1: 220 };

/// An inclusive pixel rectangle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Area {
    pub x0: i32,
    pub x1: i32,
    pub y0: i32,
    pub y1: i32,
}

impl Area {
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

/// One pixel; a negative coordinate is dropped (`Frame::set` clips the rest).
pub(crate) fn px(f: &mut Frame, x: i32, y: i32, c: Code) {
    if x >= 0 && y >= 0 {
        f.set(x as usize, y as usize, c);
    }
}

/// Lines and boxes go through `fill_solid` (whole bytes, clipped to the band), not pixel by pixel
/// through `px`: they are the largest areas of a band.
pub(crate) fn hline(f: &mut Frame, x0: i32, x1: i32, y: i32, c: Code) {
    rect(f, Area { x0, x1, y0: y, y1: y }, c);
}

pub(crate) fn vline(f: &mut Frame, x: i32, y0: i32, y1: i32, c: Code) {
    rect(f, Area { x0: x, x1: x, y0, y1 }, c);
}

/// The 1-px outline of `a` (its edge pixels only).
pub(crate) fn outline(f: &mut Frame, a: Area, c: Code) {
    hline(f, a.x0, a.x1, a.y0, c);
    hline(f, a.x0, a.x1, a.y1, c);
    vline(f, a.x0, a.y0, a.y1, c);
    vline(f, a.x1, a.y0, a.y1, c);
}

pub(crate) fn rect(f: &mut Frame, a: Area, c: Code) {
    if a.x1 < a.x0 || a.y1 < a.y0 {
        return;
    }
    let r = Rectangle::new(
        Point::new(a.x0, a.y0),
        Size::new((a.x1 - a.x0 + 1) as u32, (a.y1 - a.y0 + 1) as u32),
    );
    let _ = f.fill_solid(&r, c);
}

/// Text with its baseline on `row` in FACE_S (`face::FACE_S`); its glyph rows base - 8 ..= base + 2
/// lie inside the text cell rows base - 9 ..= base + 2 (`CELL_H`, `CELL_BASE`).
pub(crate) fn text(f: &mut Frame, s: &str, x: i32, row: i32, c: Code) {
    crate::face::text(f, crate::face::FACE_S, s, x, row, c);
}

/// Pen advance of `s` in the text face: the sum of the FACE_S advances.
pub(crate) fn text_width(s: &str) -> i32 {
    crate::face::FACE_S.width(s)
}

/// Rows of one text cell (a readout line) and its baseline below the cell's top row.
pub(crate) const CELL_H: i32 = 12;
pub(crate) const CELL_BASE: i32 = 9;

/// Opaque text cell with its top row on `top`: the cell (text width x CELL_H) filled, then FACE_S
/// at `top + CELL_BASE`.
pub(crate) fn text_cell(f: &mut Frame, s: &str, x: i32, top: i32, ink: Code, fill: Code) {
    if !f.rows_hit(top, top + CELL_H - 1) {
        return;
    }
    let x_end = x + text_width(s);
    rect(f, Area { x0: x, x1: x_end - 1, y0: top, y1: top + CELL_H - 1 }, fill);
    text(f, s, x, top + CELL_BASE, ink);
}

/// A readout text in the slot `x .. x_end` (exclusive) with its baseline on `row`: the `label` at
/// `x`, the `value` ends at `x_end` (numbers right-aligned to the slot end); an empty label
/// right-aligns the value alone. A slot narrower than the text grows to the text width.
pub(crate) fn slot_text(
    f: &mut Frame,
    (label, value): (&str, &str),
    x: i32,
    x_end: i32,
    row: i32,
    c: Code,
) {
    let (lw, vw) = (text_width(label), text_width(value));
    put_slot(f, (label, value), x, x_end.max(x + lw + vw) - vw, row, c);
}

/// The slot's two texts: the label at `x`, the value from `value_x` (the caller has the widths).
fn put_slot(f: &mut Frame, (label, value): (&str, &str), x: i32, value_x: i32, row: i32, c: Code) {
    text(f, label, x, row, c);
    text(f, value, value_x, row, c);
}

/// `slot_text` as an opaque cell with its top row on `top`: the slot `x .. x_end` x CELL_H filled
/// with `fill`, then the text.
pub(crate) fn slot_cell(
    f: &mut Frame,
    s: (&str, &str),
    x: i32,
    x_end: i32,
    top: i32,
    ink: Code,
    fill: Code,
) {
    if !f.rows_hit(top, top + CELL_H - 1) {
        return;
    }
    let (lw, vw) = (text_width(s.0), text_width(s.1));
    let x_end = x_end.max(x + lw + vw);
    rect(f, Area { x0: x, x1: x_end - 1, y0: top, y1: top + CELL_H - 1 }, fill);
    put_slot(f, s, x, x_end - vw, top + CELL_BASE, ink);
}

/// A panel block ending at column `right`: the widest of the `lines` (values) and their `labels`
/// (none = no labels) sets its width, the panel fills `rows` (first, last), line i has its baseline
/// on `base + CELL_H * i`; texts end at `right`.
pub(crate) fn label_block(
    f: &mut Frame,
    right: i32,
    rows: (i32, i32),
    base: i32,
    (labels, lines): (&[&str], &[&str]),
    ink: Code,
) {
    let mut w = 0;
    for (i, s) in lines.iter().enumerate() {
        w = w.max(text_width(labels.get(i).copied().unwrap_or("")) + text_width(s));
    }
    rect(
        f,
        Area { x0: right - w - 1, x1: right + 1, y0: rows.0, y1: rows.1 },
        crate::carbon::SURFACE,
    );
    for (i, s) in lines.iter().enumerate() {
        slot_text(
            f,
            (labels.get(i).copied().unwrap_or(""), s),
            right - w,
            right,
            base + CELL_H * i as i32,
            ink,
        );
    }
}

/// A value text right-aligned to `x_end`.
pub(crate) fn value_text(f: &mut Frame, s: &str, x_end: i32, row: i32, c: Code) {
    crate::face::text_r(f, crate::face::FACE_S, s, x_end, row, c);
}

/// Per-view checks (FACE_S through `text` / `slot_text` / `slot_cell`): the ink stays inside each
/// view's box and the numbers end at their slot end (the value's last ink column within the right
/// bearing of the slot end). The note line, the decode row, the About and mismatch panels keep
/// their own box tests (note_tests `check`, decode_view_tests, about / fpga_image tests).
#[cfg(test)]
mod fresh_view_tests {
    use super::*;
    use crate::band_work::Direct;
    use crate::{Image, carbon};
    use scope_core::timebase::Tb;

    /// Columns `x0..=x1` of rows `y0..=y1` holding `c`: (first, last), None = no such pixel.
    fn ink_span(img: &Image, c: Code, x0: i32, x1: i32, y0: i32, y1: i32) -> Option<(i32, i32)> {
        let xs = (x0..=x1).filter(|&x| (y0..=y1).any(|y| img.get(x as usize, y as usize) == c));
        xs.fold(None, |s, x| Some(s.map_or((x, x), |(a, _): (i32, i32)| (a, x))))
    }

    /// The value of a slot ends at `x_end`: last ink column in `x_end - 4 ..= x_end - 1` (FACE_S
    /// right bearing <= 3: "1"); the search runs to `x_end + 2` (the next slot or a frame starts
    /// further right).
    fn ends_at_slot_end(img: &Image, c: Code, x0: i32, x_end: i32, y0: i32, y1: i32, what: &str) {
        let (first, last) =
            ink_span(img, c, x0, x_end + 2, y0, y1).unwrap_or_else(|| panic!("{what}: no ink"));
        assert!(
            first >= x0 && last < x_end && last >= x_end - 4,
            "{what}: ink {first}..={last}, slot {x0}..{x_end}"
        );
    }

    /// Every pixel of `c` lies inside `a`.
    fn only_inside(img: &Image, c: Code, a: Area, what: &str) {
        for y in 0..crate::HEIGHT as i32 {
            for x in 0..crate::WIDTH as i32 {
                assert!(
                    a.contains(x, y) || img.get(x as usize, y as usize) != c,
                    "{what}: pixel {x},{y} outside {a:?}"
                );
            }
        }
    }

    #[test]
    fn slot_cell_fills_the_slot_and_ends_the_value_there() {
        let img = crate::tests::image(|f| {
            slot_cell(f, ("F:", "1.000kHz"), 20, 110, 100, carbon::CH1, carbon::SURFACE);
        });
        only_inside(&img, carbon::CH1, Area { x0: 20, x1: 109, y0: 100, y1: 111 }, "cell ink");
        only_inside(&img, carbon::SURFACE, Area { x0: 20, x1: 109, y0: 100, y1: 111 }, "cell fill");
        assert!(
            (100..=111).all(|y| img.get(20, y) != Code::KEY && img.get(109, y) != Code::KEY),
            "slot filled end to end"
        );
        ends_at_slot_end(&img, carbon::CH1, 20, 110, 100, 111, "value");
        let (first, _) = ink_span(&img, carbon::CH1, 20, 109, 100, 111).unwrap();
        assert!(first <= 21, "label at the slot start: {first}");
    }

    #[test]
    fn measure_on_stats_all_numbers_end_at_their_slot() {
        use crate::measure_view::{self as mv, MeasureView};
        use scope_core::measure::Value;
        let mut vals = [Some(Value::Uv(1_234_567)); scope_core::measure::Kind::COUNT];
        vals[0] = Some(Value::MilliHz(1_000_000));
        vals[3] = None;
        let mut st = scope_core::measure::Stats::new();
        st.push(&vals, None);
        let v = MeasureView {
            mask: 1 << 0 | 1 << 3 | 1 << 5,
            ch: scope_core::measure::Source::CH2,
            values: Some(&vals),
            unit: scope_core::measure::LevelUnit::Probe(scope_core::user::Probe::X1),
            place: mv::Place::LowerLeft,
            lines: 3,
        };
        let x0 = KEY_AREA.x0 + 3;
        // On: three lines ending at row 200
        let img = crate::tests::image(|f| mv::draw(f, &v, 200, Direct));
        let top = 201 - 3 * CELL_H;
        only_inside(
            &img,
            carbon::CH2,
            Area { x0, x1: x0 + mv::LINE_SLOT_W - 1, y0: top, y1: 200 },
            "On",
        );
        for i in 0..3 {
            let y = top + CELL_H * i;
            ends_at_slot_end(
                &img,
                carbon::CH2,
                x0,
                x0 + mv::LINE_SLOT_W,
                y,
                y + CELL_H - 1,
                "On line",
            );
        }
        // Stats: line 2 of each type has three cells (avg / min / max)
        let img = crate::tests::image(|f| {
            mv::draw_stats(f, &MeasureView { lines: 6, ..v }, &st, 200, Direct)
        });
        let top = 201 - 6 * CELL_H;
        for i in 0..3 {
            let y = top + 2 * CELL_H * i + CELL_H;
            for col in mv::STAT_COLS {
                let x = x0 + col;
                ends_at_slot_end(
                    &img,
                    carbon::CH2,
                    x,
                    x + mv::STAT_SLOT_W,
                    y,
                    y + CELL_H - 1,
                    "Stats cell",
                );
            }
        }
        // All: two columns of six
        let all = MeasureView { mask: 0xFFF, lines: 6, ..v };
        let img = crate::tests::image(|f| mv::draw(f, &all, 200, Direct));
        let top = 201 - 6 * CELL_H;
        for k in 0..12 {
            let (x, y) = (x0 + 100 * (k / 6), top + CELL_H * (k % 6));
            ends_at_slot_end(
                &img,
                carbon::CH2,
                x,
                x + mv::LINE_SLOT_W,
                y,
                y + CELL_H - 1,
                "All line",
            );
        }
    }

    #[test]
    fn cursor_readout_box_is_filled_and_values_end_at_its_right_edge() {
        use crate::cursor::{self, Cursors, Kind, Scale};
        let (c, sc) = (
            Cursors::default(),
            Scale {
                tb_ps: 1_000_000,
                trig_col: 160,
                vdiv_uv: [1_000_000; 2],
                zero_row: [69, 169],
                amp: [false; 2],
                spectrum: None,
            },
        );
        let rows = cursor::readout_rows(&c, Kind::Time, &|_| true);
        for focused in [false, true] {
            let img = crate::tests::image(|f| {
                cursor::draw_stacked(
                    f,
                    &c,
                    Kind::Time,
                    (&sc, Direct),
                    cursor::Active::Both,
                    focused,
                    rows,
                );
            });
            let a = cursor::readout_area(&c, Kind::Time, &sc, rows).unwrap();
            for y in a.y0..=a.y1 {
                assert!(
                    (a.x0..=a.x1).all(|x| img.get(x as usize, y as usize) != Code::KEY),
                    "box row {y} filled"
                );
            }
            let ink = if focused { Code::BLACK } else { cursor::colour(Kind::Time) };
            for i in 0..cursor::readout_lines(Kind::Time) {
                let y = a.y0 + CELL_H * i;
                // the cursor line itself crosses the box rows: look right of the label only
                let (_, last) =
                    ink_span(&img, ink, a.x0, a.x1, y, y + CELL_H - 1).expect("line ink");
                assert!(
                    last >= a.x1 - 3 && last <= a.x1,
                    "line {i}: last ink {last}, box end {}",
                    a.x1
                );
            }
        }
    }

    #[test]
    fn fft_label_lines_end_at_the_right_margin() {
        use crate::fft_label::{self, FftLabel};
        let rate = scope_core::acq::Acq {
            tb: Tb::Ms1,
            depth: scope_core::acq::Depth::K4,
            ch_on: [true, false],
            mode: scope_core::acq::AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps();
        let fft = scope_core::fft::Fft { on: true, ..scope_core::fft::Fft::default() };
        let l =
            FftLabel::new(&fft, rate, Some(scope_core::fft::Peak { bin: 100, code: -64 })).unwrap();
        let img =
            crate::tests::image(|f| fft_label::draw(f, Some(&l), &Default::default(), Direct));
        let right = KEY_AREA.x1 - 3;
        for (y0, what) in [(fft_label::ROW_TOP, "line 1"), (fft_label::ROW_TOP + CELL_H, "line 2")]
        {
            ends_at_slot_end(
                &img,
                Code::WHITE,
                KEY_AREA.x0 + 120,
                right,
                y0,
                y0 + CELL_H - 1,
                what,
            );
        }
        only_inside(
            &img,
            carbon::SURFACE,
            Area { x0: KEY_AREA.x0, x1: right + 1, y0: fft_label::ROW_TOP, y1: 60 + 20 },
            "label panels",
        );
    }

    #[test]
    fn about_values_end_at_their_column_end() {
        use crate::about::{self, About};
        let a = About {
            model: "HDS307S",
            serial: "0001",
            firmware: "0.1",
            image_id: 0x53C4,
            v3: Some((0x0200, 0xa07b)),
            on_ms: 3_725_000,
            display: scope_core::display_id::DisplayKind::Type1,
        };
        let img = crate::tests::image(|f| about::draw(f, &a));
        only_inside(&img, Code::WHITE, about::PANEL, "About");
        for base in about::ROW_Y {
            let (y0, y1) = (base - 8, base + 2);
            ends_at_slot_end(
                &img,
                Code::WHITE,
                crate::menu::PANEL_TEXT_X,
                about::RIGHT_X - 6,
                y0,
                y1,
                "left value",
            );
            ends_at_slot_end(
                &img,
                Code::WHITE,
                about::RIGHT_X,
                about::PANEL.x1 - 6,
                y0,
                y1,
                "right value",
            );
        }
    }

    #[test]
    fn selfcal_and_mismatch_panels_keep_their_ink_inside() {
        let img = crate::tests::image(crate::menu::selfcal_panel);
        let p = crate::menu::PANEL_AREA;
        for c in [Code::WHITE, carbon::GREEN, crate::look::TEXT_DIM] {
            only_inside(&img, c, p, "selfcal");
            assert!(
                ink_span(&img, c, p.x0 + 1, p.x1 - 1, p.y0 + 1, p.y1 - 1).is_some(),
                "selfcal text drawn"
            );
        }
        let n = crate::fpga_image::ImageNote {
            missing: false,
            ready: 1,
            id: 0x5307,
            map_rev: 0,
            expect: fpgamap::image::ImageId { id: 0x53C4, map_rev: 0x0200 },
            kind: None,
        };
        let img = crate::tests::image(|f| crate::fpga_image::draw(f, &n));
        let p = crate::fpga_image::PANEL;
        let inner = Area { x0: p.x0 + 1, x1: p.x1 - 1, y0: p.y0 + 1, y1: p.y1 - 1 };
        for c in [Code::WHITE, crate::look::TEXT_DIM] {
            only_inside(&img, c, inner, "mismatch");
        }
    }
}
