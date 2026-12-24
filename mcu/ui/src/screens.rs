//! Test screens drawn identically by the host renderer (mcu/host) and the firmware (console `SCREEN <n>`), so
//! a unit photo compares 1:1 with the PNG.
use crate::{Code, Frame, palette};
use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_6X10, ascii::FONT_7X14};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;

/// (name, draw) in `SCREEN <n>` order.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
pub const ALL: [(&str, fn(&mut Frame)); 7] = [
    ("key", key),
    ("palette", palette),
    ("skeleton", skeleton),
    ("main", crate::main_screen::reference),
    ("menu", crate::menu::reference),
    ("cursor_t", cursor_time),
    ("cursor_v", cursor_volt),
];

const NUMBERS: [&str; 16] =
    ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15"];

fn fill(f: &mut Frame, x: i32, y: i32, w: u32, h: u32, c: Code) {
    let _ = Rectangle::new(Point::new(x, y), Size::new(w, h))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(f);
}

fn text(f: &mut Frame, s: &str, x: i32, y: i32, style: MonoTextStyle<'_, Code>) {
    f.text(&Text::new(s, Point::new(x, y), style));
}

/// All colour key: only the FPGA layers show (no MCU overlay).
pub fn key(f: &mut Frame) {
    f.clear(Code::KEY);
}

/// 4 x 4 swatches of codes 0..15, each labelled with its code (code 0 = key: the FPGA layers show inside it).
pub fn palette(f: &mut Frame) {
    f.clear(Code::KEY);
    for c in 0..16u8 {
        let (x, y) = (i32::from(c % 4) * 80, i32::from(c / 4) * 60);
        fill(f, x + 2, y + 2, 76, 56, Code::new(c));
        let light = matches!(c, 1 | 5 | 8 | 14);
        let style = MonoTextStyle::new(&FONT_6X10, if light { Code::BLACK } else { Code::WHITE });
        text(f, NUMBERS[c as usize], x + 6, y + 14, style);
    }
}

/// The `skeleton` menu cell fill: the product soft-key cell surface (`fresh_look::tray`),
/// so the TEXT_DIM labels read as on the product cells.
const SKELETON_CELL: Code = crate::carbon::SURFACE;

/// A skeleton layout: top status bar, right menu column, bottom channel bar; the trace area = key.
pub fn skeleton(f: &mut Frame) {
    f.clear(Code::KEY);
    fill(f, 0, 0, 320, 18, palette::PANEL);
    fill(f, 262, 18, 58, 202, palette::BACKGROUND);
    fill(f, 0, 220, 320, 20, palette::PANEL);
    let big = |c| MonoTextStyle::new(&FONT_7X14, c);
    text(f, "RUN  AUTO  500us", 4, 13, big(Code::WHITE));
    text(f, "CH1 1.00V", 4, 234, big(palette::CH1));
    text(f, "CH2 1.00V", 90, 234, big(palette::CH2));
    text(f, "T 0.00V", 200, 234, big(palette::ORANGE));
    for (i, item) in ["Coupling", "Probe", "BW limit", "Invert", "Unit"].iter().enumerate() {
        let y = 22 + 40 * i as i32;
        fill(f, 264, y, 54, 36, SKELETON_CELL);
        text(f, item, 266, y + 14, MonoTextStyle::new(&FONT_6X10, crate::look::TEXT_DIM));
    }
}

/// The main reference screen with time / CH1 voltage cursors (default lines, 1 ms/div, 1 V/div, trigger and
/// zero level at the centre).
fn cursor_screen(f: &mut Frame, kind: crate::cursor::Kind) {
    use crate::cursor::*;
    crate::main_screen::reference(f);
    let centre = ((COL_MIN + COL_MAX) / 2, (ROW_MIN + ROW_MAX) / 2);
    let scale = Scale {
        tb_ps: 1_000_000_000,
        trig_col: i64::from(centre.0),
        vdiv_uv: [1_000_000; 2],
        zero_row: [centre.1; 2],
        amp: [false; 2],
    };
    draw_stacked(f, &Cursors::default(), kind, &scale, Active::Both, false, None);
}

pub fn cursor_time(f: &mut Frame) {
    cursor_screen(f, crate::cursor::Kind::Time);
}

pub fn cursor_volt(f: &mut Frame) {
    cursor_screen(f, crate::cursor::Kind::Volt(fpgamap::channel::ChannelId::Ch1));
}
