//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

// Use: page open only.
#[inline(never)]
pub fn draw(f: &mut Frame, a: &About) {
    crate::menu::panel_frame(f, "About");
    // Left: Model, Firmware, Turned on; right: Serial, FPGA, the interfaces ("USB: drive + SCPI").
    let l = lines(a);
    for (row, pair) in l.chunks(2).enumerate() {
        let (left, right) = (&pair[0], pair.get(1));
        let y = crate::menu::PANEL_LINE_Y[row];
        let x = crate::menu::PANEL_TEXT_X;
        text(f, left.0, x, y, crate::look::TEXT_DIM);
        value_text(f, left.1.as_str(), x + 6 * 10, RIGHT_X - 6, y, Code::WHITE);
        match right {
            Some(r) => {
                text(f, r.0, RIGHT_X, y, crate::look::TEXT_DIM);
                value_text(f, r.1.as_str(), RIGHT_X + 6 * 7, PANEL.x1 - 6, y, Code::WHITE);
            }
            None => text(f, crate::menu::slow_str!("USB: drive + SCPI"), RIGHT_X, y, Code::WHITE),
        }
    }
    text(
        f,
        "Any key: close",
        crate::menu::PANEL_TEXT_X,
        crate::menu::PANEL_KEY_Y,
        crate::look::TEXT_DIM,
    );
}
