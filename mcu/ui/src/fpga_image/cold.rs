//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

// Use: drawn only while the image does not match.
#[inline(never)]
pub fn draw(f: &mut Frame, n: &ImageNote) {
    let p = PANEL;
    rect(f, Area { x0: p.x0 + 1, x1: p.x1 - 1, y0: p.y0 + 1, y1: p.y1 - 1 }, carbon::SURFACE);
    hline(f, p.x0, p.x1, p.y0, carbon::RED);
    hline(f, p.x0, p.x1, p.y1, carbon::RED);
    vline(f, p.x0, p.y0, p.y1, carbon::RED);
    vline(f, p.x1, p.y0, p.y1, carbon::RED);
    let l = lines(n);
    text(f, l[0].as_str(), p.x0 + 8, p.y0 + 15, carbon::RED);
    for (i, line) in l[1..].iter().enumerate() {
        text(
            f,
            line.as_str(),
            p.x0 + 8,
            p.y0 + 15 + LINE_H * (i as i32 + 1),
            if i == 2 { crate::look::TEXT_DIM } else { Code::WHITE },
        );
    }
}
