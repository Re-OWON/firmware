//! The full pages of the work that holds the main loop: the FPGA image of the update file is
//! written (the step, its progress, the warning), or a start chooses the capture phase.

use crate::draw::{Area, outline, rect, text, text_width};
use crate::menu::slow_str;
use crate::{Code, Frame, WIDTH, palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    CheckFile(u32),
    WriteSpare(u32),
    WriteMain(u32),
    /// The scope is about to switch itself off.
    Done,
    /// A start checks or scans the capture phase of the loaded configuration.
    CapturePhase,
}

const BAR: Area = Area { x0: 60, x1: 259, y0: 118, y1: 129 };

fn centred(f: &mut Frame, s: &str, y: i32, c: Code) {
    text(f, s, (WIDTH as i32 - text_width(s)) / 2, y, c);
}

#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub fn draw(f: &mut Frame, page: Page) {
    rect(
        f,
        Area { x0: 0, x1: WIDTH as i32 - 1, y0: 0, y1: crate::HEIGHT as i32 - 1 },
        palette::PANEL,
    );
    let (title, percent) = match page {
        Page::CheckFile(percent) => (slow_str!("Checking the update file"), percent),
        Page::WriteSpare(percent) => (slow_str!("Writing the FPGA image, part 1 of 2"), percent),
        Page::WriteMain(percent) => (slow_str!("Writing the FPGA image, part 2 of 2"), percent),
        Page::Done => {
            return centred(f, slow_str!("Update done, the scope switches off"), 100, Code::WHITE);
        }
        Page::CapturePhase => {
            return centred(f, slow_str!("Adjusting the sampling, up to 15 s"), 100, Code::WHITE);
        }
    };
    centred(f, title, 100, Code::WHITE);
    outline(f, BAR, Code::WHITE);
    let filled = (BAR.x1 - BAR.x0 - 3) * percent.min(100) as i32 / 100;
    if filled > 0 {
        rect(
            f,
            Area { x0: BAR.x0 + 2, x1: BAR.x0 + 1 + filled, y0: BAR.y0 + 2, y1: BAR.y1 - 2 },
            palette::GREEN,
        );
    }
    centred(f, slow_str!("Do not switch off, leave the charger in"), 155, palette::RED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_grows_and_every_line_fits() {
        let green = |page| {
            let f = crate::tests::image(|b| draw(b, page));
            for y in 0..crate::HEIGHT {
                for x in [0, WIDTH - 1] {
                    assert_eq!(f.get(x, y), palette::PANEL, "{page:?} reaches the edge at {y}");
                }
            }
            (0..WIDTH).filter(|&x| f.get(x, 124) == palette::GREEN).count()
        };
        assert_eq!([0, 50, 100, 200].map(|p| green(Page::WriteMain(p))), [0, 98, 196, 196]);
        assert_eq!(
            [Page::CheckFile(50), Page::WriteSpare(50), Page::Done, Page::CapturePhase].map(green),
            [98, 98, 0, 0]
        );
    }
}
