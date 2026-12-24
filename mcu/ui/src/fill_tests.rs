//! Statsband host tests: `Frame::fill_contiguous` (opaque text) against the trait default
//! (`draw_iter` over `points().zip(colors)` = embedded-graphics 0.8.2 draw_target.rs fill_contiguous default).
extern crate std;
use super::*;
use embedded_graphics::mono_font::{
    MonoFont, MonoTextStyleBuilder,
    ascii::{FONT_6X12, FONT_7X14, FONT_10X20},
};
use embedded_graphics::text::{Baseline, Text};
use std::boxed::Box;
use std::vec::Vec;

/// A target that forwards only `draw_iter`: every other method (fill_contiguous) takes the trait default.
struct Reference<'a>(&'a mut Frame);

impl OriginDimensions for Reference<'_> {
    fn size(&self) -> Size {
        self.0.size()
    }
}

impl DrawTarget for Reference<'_> {
    type Color = Code;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Code>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        self.0.draw_iter(pixels)
    }
}

/// Band `b` of a Frame holding a varied pattern (so untouched pixels are visible in the comparison).
fn patterned(b: usize) -> Box<Frame> {
    let mut f = Box::new(Frame::new());
    f.begin(b);
    for y in f.y0()..f.y0() + BAND_ROWS {
        for x in 0..WIDTH {
            f.set(x, y, Code::new(((x * 7 + y * 3) % 16) as u8));
        }
    }
    f
}

#[test]
fn fill_contiguous_text_equals_the_draw_iter_default_in_all_bands() {
    let fonts: [&MonoFont<'static>; 3] = [&FONT_6X12, &FONT_7X14, &FONT_10X20];
    let xs = [-47, -13, -1, 0, 1, 2, 3, 150, 151, 295, 301, 317, 319, 320, 333];
    let ys = [-30, -13, -1, 0, 5, 7, 8, 13, 100, 117, 118, 227, 235, 239, 240, 251];
    let mut drawn = 0usize;
    for font in fonts {
        let style = MonoTextStyleBuilder::new()
            .font(font)
            .text_color(Code::new(9))
            .background_color(Code::new(4))
            .build();
        for b in 0..BANDS {
            let (mut fast, mut slow) = (patterned(b), patterned(b));
            for (i, &y) in ys.iter().enumerate() {
                // all texts of the corpus go into the same pair of frames, in order; the pair is compared after each row of y
                for &x in &xs {
                    let t = Text::with_baseline(
                        if i % 2 == 0 { "Ag-12.5 Hz:8" } else { "n:1234 avg" },
                        Point::new(x, y),
                        style,
                        Baseline::Top,
                    );
                    t.draw(&mut *fast).unwrap();
                    t.draw(&mut Reference(&mut slow)).unwrap();
                    drawn += 1;
                }
                assert_eq!(
                    fast.as_bytes(),
                    slow.as_bytes(),
                    "band {b} font {}x{} after y {y}",
                    font.character_size.width,
                    font.character_size.height
                );
            }
        }
    }
    assert_eq!(drawn, 3 * BANDS * ys.len() * xs.len());
}

#[test]
fn fill_contiguous_areas_and_short_colour_lists_equal_the_default() {
    let areas = [
        Rectangle::new(Point::new(0, 0), Size::new(320, 240)),
        Rectangle::new(Point::new(-5, -3), Size::new(12, 9)),
        Rectangle::new(Point::new(-20, 5), Size::new(10, 4)),
        Rectangle::new(Point::new(315, 61), Size::new(12, 10)),
        Rectangle::new(Point::new(400, 61), Size::new(12, 10)),
        Rectangle::new(Point::new(7, 63), Size::new(9, 3)),
        Rectangle::new(Point::new(8, 60), Size::new(0, 5)),
        Rectangle::new(Point::new(8, 60), Size::new(5, 0)),
        Rectangle::new(Point::new(3, 236), Size::new(30, 12)),
    ];
    for b in 0..BANDS {
        for area in &areas {
            let n = (area.size.width * area.size.height) as usize;
            for take in [n, n.saturating_sub(7), n / 2, 0] {
                let colours: Vec<Code> = (0..n).map(|i| Code::new((i % 13) as u8 + 1)).collect();
                let (mut fast, mut slow) = (patterned(b), patterned(b));
                fast.fill_contiguous(area, colours[..take].iter().copied()).unwrap();
                Reference(&mut slow)
                    .fill_contiguous(area, colours[..take].iter().copied())
                    .unwrap();
                assert_eq!(
                    fast.as_bytes(),
                    slow.as_bytes(),
                    "band {b} area {area:?} take {take}/{n}"
                );
            }
        }
    }
}
