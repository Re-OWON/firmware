//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::text::hex;

/// A register word in four upper-case hex digits.
pub(crate) fn hex4(word: u16) -> Text24 {
    let mut t = Text24::new();
    let _ = hex(&mut t, word.into(), 4);
    t
}

/// An image as "id major.minor": the id in four upper-case hex digits, the map_rev word as
/// [15:8] major, [7:0] minor, e.g. 0x53C4, 0x0200 -> "53C4 2.0".
pub(crate) fn image_text(image: ImageId) -> Text24 {
    let mut t = hex4(image.id);
    let _ = write!(t, " {}.{}", u32::from(image.map_rev >> 8), u32::from(image.map_rev & 0xFF));
    t
}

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
