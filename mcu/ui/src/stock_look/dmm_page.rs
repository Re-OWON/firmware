//! The stock look of the DMM page (today's look, `ui-stock`): code cut unchanged from dmm_screen.rs.

use super::{func_name, range_text, unit_text, value_text, DmmView};
use crate::draw::{rect, text, Area};
use crate::softkeys;
use crate::{stock, Code, Frame};
use dmm::Meter;
use embedded_graphics::mono_font::{ascii::FONT_10X20, MonoTextStyle};
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

/// The ohm text of the unit, the range text and the R/C box value (the stock fonts are ASCII).
pub(crate) const OHM: &str = "Ohm";

const VALUE_SCALE: i32 = 3;
const VALUE_RIGHT: i32 = 250;
const VALUE_BASE: i32 = 120;
const UNIT_X: i32 = 258;

pub fn draw(f: &mut Frame, d: &DmmView) {
    f.clear(stock::BACKGROUND);
    rect(f, Area { x0: 3, x1: 36, y0: 2, y1: 17 }, stock::PANEL);
    text(f, "DMM", 11, 13, stock::GREEN);
    let r = d.reading;
    let v = d.variant;
    match (d.meter, r) {
        (Meter::Measuring, Some(r)) => {
            if let Some(func) = r.func {
                text(f, func_name(func, r.input), 46, 13, Code::WHITE);
            }
            let rt = range_text(&r, v);
            text(f, rt.as_str(), 310 - 6 * rt.as_str().len() as i32, 13, stock::LIGHT_GREY);
            let vt = value_text(&r, v);
            let w = 10 * VALUE_SCALE * vt.as_str().len() as i32;
            let colour = if r.overload(v) { stock::RED } else { Code::WHITE };
            big_text(f, vt.as_str(), VALUE_RIGHT - w, VALUE_BASE, VALUE_SCALE, colour);
            big_text(f, unit_text(&r).as_str(), UNIT_X, VALUE_BASE, 1, Code::WHITE);
            let mut x = 40;
            if d.rel {
                text(f, "REL", x, 150, stock::CH1);
                x += 30;
            }
            if d.hold {
                text(f, "HOLD", x, 150, stock::RED);
            }
        }
        // 8.5-DMM Fable frames without a measurement show as text, never as a value.
        (Meter::Streaming, _) | (Meter::Measuring, None) => text(f, "Meter streaming, not measuring", 46, 13, stock::LIGHT_GREY),
        (Meter::Starting, _) => text(f, "Starting the meter ...", 46, 13, stock::LIGHT_GREY),
        (Meter::Failed, _) | (Meter::Off, _) => text(f, "Meter off (Mode: leave)", 46, 13, stock::LIGHT_GREY),
    }
    if let Some(t) = super::stats_texts(d) {
        for (x, t) in [40, 130, 220].iter().zip(t.iter()) {
            text(f, t.as_str(), *x, 160, Code::WHITE);
        }
    }
    if !d.note.is_empty() {
        text(f, d.note, 40, 170, stock::RED);
    }
    soft_keys(f, &d.boxes);
}

/// FONT_10X20 text scaled by `s` (pixel blocks), baseline `y` (the unscaled font baseline sits 4 px above its bottom).
fn big_text(f: &mut Frame, s: &str, x: i32, y: i32, scale: i32, c: Code) {
    let text = Text::new(s, Point::new(x, y), MonoTextStyle::new(&FONT_10X20, c));
    // row-range reject: the scaled rows of the line, skipped outside the band.
    let bb = text.bounding_box();
    let Some(br) = bb.bottom_right() else { return };
    if !f.rows_hit(y + (bb.top_left.y - y) * scale, y + (br.y - y) * scale + scale - 1) {
        return;
    }
    let mut t = Scaled { f, x0: x, y0: y, s: scale };
    let _ = text.draw(&mut t);
}

/// Draw target that scales every pixel around (x0, y0).
struct Scaled<'a> {
    f: &'a mut Frame,
    x0: i32,
    y0: i32,
    s: i32,
}

impl OriginDimensions for Scaled<'_> {
    fn size(&self) -> Size {
        Size::new(crate::WIDTH as u32, crate::HEIGHT as u32)
    }
}

impl DrawTarget for Scaled<'_> {
    type Color = Code;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Code>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            let x = self.x0 + (p.x - self.x0) * self.s;
            let y = self.y0 + (p.y - self.y0) * self.s;
            rect(self.f, Area { x0: x, x1: x + self.s - 1, y0: y, y1: y + self.s - 1 }, c);
        }
        Ok(())
    }
}

fn soft_keys(f: &mut Frame, boxes: &[(&'static str, &'static str, bool); 4]) {
    softkeys::clear(f);
    for (slot, &(title, label, hl)) in boxes.iter().enumerate() {
        softkeys::key(f, slot as i32, title, label, hl);
    }
}
