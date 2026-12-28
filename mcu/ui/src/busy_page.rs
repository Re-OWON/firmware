//! The full pages of the work that holds the main loop: one centred line on the empty screen.

use crate::draw::{Area, rect, text, text_width};
use crate::menu::slow_str;
use crate::{Code, Frame, HEIGHT, WIDTH, carbon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// A start scans the capture phase of the loaded configuration.
    CapturePhase,
    /// The rescue RAM loader is being started from a staged image.
    RamLoader,
}

#[inline(never)]
pub fn draw(f: &mut Frame, page: Page) {
    rect(f, Area { x0: 0, x1: WIDTH as i32 - 1, y0: 0, y1: HEIGHT as i32 - 1 }, carbon::SURFACE);
    let line = match page {
        Page::CapturePhase => slow_str!("Adjusting the sampling, up to 11 s"),
        Page::RamLoader => slow_str!("Starting the RAM loader"),
    };
    text(f, line, (WIDTH as i32 - text_width(line)) / 2, 100, Code::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_is_one_line_inside_the_screen() {
        for page in [Page::CapturePhase, Page::RamLoader] {
            let f = crate::tests::image(|b| draw(b, page));
            let drawn = |x: usize, y: usize| f.get(x, y) != carbon::SURFACE;
            for y in 0..HEIGHT {
                assert!(!drawn(0, y) && !drawn(WIDTH - 1, y), "{page:?} reaches the edge at {y}");
            }
            let mut rows = (0..HEIGHT).filter(|&y| (0..WIDTH).any(|x| drawn(x, y)));
            let (first, last) = (rows.next().unwrap(), rows.next_back().unwrap());
            assert!(first >= 80 && last < 120, "{page:?}: rows {first} to {last}");
        }
    }
}
