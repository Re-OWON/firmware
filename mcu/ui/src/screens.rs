//! Test screens drawn identically by the host renderer (mcu/host) and the firmware (console
//! `SCREEN <n>`), so a unit photo compares 1:1 with the PNG.
use crate::{Code, Frame};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};

/// (name, draw) in `SCREEN <n>` order. Number 2 is an all-key screen: the numbers of the screens
/// behind it stay what scripts and docs say.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
pub const ALL: [(&str, fn(&mut Frame)); 7] = [
    ("key", key),
    ("palette", palette),
    ("reserved", key),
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

/// All colour key: only the FPGA layers show (no MCU overlay).
pub fn key(f: &mut Frame) {
    f.clear(Code::KEY);
}

/// 4 x 4 swatches of codes 0..15, each labelled with its code (code 0 = key: the FPGA layers show
/// inside it).
pub fn palette(f: &mut Frame) {
    f.clear(Code::KEY);
    for c in 0..16u8 {
        let (x, y) = (i32::from(c % 4) * 80, i32::from(c / 4) * 60);
        fill(f, x + 2, y + 2, 76, 56, Code::new(c));
        let light = matches!(c, 1 | 5 | 8 | 14);
        let ink = if light { Code::BLACK } else { Code::WHITE };
        crate::draw::text(f, NUMBERS[c as usize], x + 6, y + 14, ink);
    }
}

/// The main reference screen with time / CH1 voltage cursors (default lines, 1 ms/div, 1 V/div,
/// trigger and zero level at the centre).
fn cursor_screen(f: &mut Frame, kind: crate::cursor::Kind) {
    use crate::cursor::*;
    crate::main_screen::reference(f);
    let scale = Scale {
        tb_ps: 1_000_000_000,
        trig_col: i64::from(TRIG_COL),
        vdiv_uv: [1_000_000; 2],
        zero_row: [(ROW_MIN + ROW_MAX) / 2; 2],
        amp: [false; 2],
        spectrum: None,
    };
    let c = Cursors::default();
    let work = crate::band_work::Direct;
    let place = readout_rows(&c, kind, crate::cursor::VOLT_TOP, &|_| true)
        .map(|rows| crate::cursor::ReadoutPlace { rows, right: false });
    draw_stacked(f, &c, kind, (&scale, work), Active::Both, false, place);
}

pub fn cursor_time(f: &mut Frame) {
    cursor_screen(f, crate::cursor::Kind::Time);
}

pub fn cursor_volt(f: &mut Frame) {
    cursor_screen(f, crate::cursor::Kind::Volt(scope_core::channel::ChannelId::Ch1));
}
