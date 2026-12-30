//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

// Use: page open only.
#[inline(never)]
pub fn draw(f: &mut Frame, a: &About) {
    crate::menu::panel_frame(f, PANEL, "About");
    // Left: Model, Firmware, Turned on; right: Serial, FPGA, Display; below: the interfaces,
    // the model tag.
    let l = lines(a);
    let (rows, _) = l.as_chunks::<2>();
    for ([left, right], y) in rows.iter().zip(ROW_Y) {
        let x = crate::menu::PANEL_TEXT_X;
        text(f, left.0, x, y, crate::look::TEXT_DIM);
        value_text(f, left.1.as_str(), LEFT_END, y, Code::WHITE);
        text(f, right.0, RIGHT_X, y, crate::look::TEXT_DIM);
        value_text(f, right.1.as_str(), RIGHT_END, y, Code::WHITE);
    }
    text(
        f,
        crate::menu::slow_str!("USB: drive + SCPI"),
        crate::menu::PANEL_TEXT_X,
        USB_Y,
        Code::WHITE,
    );
    text(f, "Tag", RIGHT_X, USB_Y, crate::look::TEXT_DIM);
    value_text(f, a.tag, RIGHT_END, USB_Y, Code::WHITE);
    text(f, "Any key: close", crate::menu::PANEL_TEXT_X, KEY_Y, crate::look::TEXT_DIM);
}
