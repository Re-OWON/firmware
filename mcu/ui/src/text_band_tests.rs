//! Statsband host tests: `Frame::text` (band-clipped glyph rows, `band_text::BandGlyphs`) writes the same
//! pixels as the full embedded-graphics draw `t.draw(frame)` (the earlier Frame::text), in every band, for every font,
//! baseline and alignment the UI uses (plus the other baselines / alignments, FONT_10X20 and decorations), opaque and
//! transparent, at odd / even / off-screen x and band-edge / off-screen y.
extern crate std;
use super::*;
use crate::band_text::BandGlyphs;
use embedded_graphics::mono_font::{
    MonoFont, MonoTextStyle, MonoTextStyleBuilder,
    ascii::{FONT_5X8, FONT_6X10, FONT_6X12, FONT_7X14, FONT_10X20},
};
use embedded_graphics::text::{Alignment, Baseline, Text, TextStyleBuilder};
use std::boxed::Box;
use std::vec::Vec;

/// Band `b` of a Frame holding a varied pattern (so untouched and transparent pixels are visible in the comparison).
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

/// The colour modes of a MonoTextStyle: opaque (ink + paper, UI: cursor / measure / REF lines), transparent (ink
/// only, UI: main_screen / screens), paper only, neither.
fn styles(font: &'static MonoFont<'static>) -> [MonoTextStyle<'static, Code>; 4] {
    let b = MonoTextStyleBuilder::new().font(font);
    [
        b.text_color(Code::new(9)).background_color(Code::new(4)).build(),
        b.text_color(Code::new(11)).build(),
        b.background_color(Code::new(6)).build(),
        b.build(),
    ]
}

/// Draws every text at every (x, y) into band `b` both ways and compares the band after each draw.
fn compare_band(
    b: usize,
    style: MonoTextStyle<'static, Code>,
    baseline: Baseline,
    alignment: Alignment,
    xs: &[i32],
    ys: &[i32],
) -> usize {
    let texts = ["Ag-1.5 Hz\n\u{b5}:|_~", ""];
    let ts = TextStyleBuilder::new().baseline(baseline).alignment(alignment).build();
    let (mut clipped, mut full) = (patterned(b), patterned(b));
    let mut drawn = 0;
    for &y in ys {
        for &x in xs {
            for s in texts {
                let t = Text::with_text_style(s, Point::new(x, y), style, ts);
                clipped.text(&t);
                t.draw(&mut *full).unwrap();
                drawn += 1;
                assert_eq!(
                    clipped.as_bytes(),
                    full.as_bytes(),
                    "band {b} font {}x{} {baseline:?} {alignment:?} ink {:?} paper {:?} at ({x}, {y}) {s:?}",
                    style.font.character_size.width,
                    style.font.character_size.height,
                    style.text_color,
                    style.background_color
                );
            }
        }
    }
    drawn
}

/// Text y positions around band `b`: every cell row of the tallest font (20) crossing the band top and bottom edge,
/// plus off-screen rows.
fn ys_around(b: usize) -> Vec<i32> {
    let top = (b * BAND_ROWS) as i32;
    let mut ys: Vec<i32> = (top - 22..top + BAND_ROWS as i32 + 22).step_by(4).collect();
    ys.extend([-40, -7, 0, 239, 240, 260]);
    ys
}

#[test]
fn band_clipped_text_equals_the_full_draw_for_every_font_baseline_and_colour_mode() {
    let fonts: [&'static MonoFont<'static>; 5] =
        [&FONT_5X8, &FONT_6X10, &FONT_6X12, &FONT_7X14, &FONT_10X20];
    let baselines = [Baseline::Top, Baseline::Alphabetic, Baseline::Middle, Baseline::Bottom];
    let xs = [-13, -1, 0, 1, 150, 317, 320];
    let mut drawn = 0;
    for font in fonts {
        for style in styles(font) {
            for baseline in baselines {
                for b in 0..BANDS {
                    drawn += compare_band(b, style, baseline, Alignment::Left, &xs, &ys_around(b));
                }
            }
        }
    }
    assert_eq!(drawn, 5 * 4 * 4 * BANDS * ys_around(0).len() * xs.len() * 2);
}

#[test]
fn band_clipped_text_equals_the_full_draw_for_centre_and_right_alignment() {
    let fonts: [&'static MonoFont<'static>; 5] =
        [&FONT_5X8, &FONT_6X10, &FONT_6X12, &FONT_7X14, &FONT_10X20];
    let xs = [-13, 0, 161, 320];
    for font in fonts {
        for style in &styles(font)[..2] {
            for baseline in [Baseline::Top, Baseline::Alphabetic] {
                for alignment in [Alignment::Center, Alignment::Right] {
                    for b in 0..BANDS {
                        compare_band(b, *style, baseline, alignment, &xs, &ys_around(b));
                    }
                }
            }
        }
    }
}

#[test]
fn decorated_text_takes_the_full_draw_and_equals_it() {
    use embedded_graphics::text::DecorationColor;
    let mut style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(Code::new(9))
        .background_color(Code::new(4))
        .build();
    style.underline_color = DecorationColor::Custom(Code::new(12));
    style.strikethrough_color = DecorationColor::TextColor;
    for b in 0..BANDS {
        compare_band(b, style, Baseline::Top, Alignment::Left, &[-1, 0, 7, 315], &ys_around(b));
    }
}

/// Counts the glyph pixels a draw decodes and offers to the target (colours of `fill_contiguous`, pixels of
/// `draw_iter`), then forwards them to the band.
struct Visits<'a>(&'a mut Frame, usize);

impl OriginDimensions for Visits<'_> {
    fn size(&self) -> Size {
        self.0.size()
    }
}

impl DrawTarget for Visits<'_> {
    type Color = Code;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Code>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        let n = &mut self.1;
        self.0.draw_iter(pixels.into_iter().inspect(|_| *n += 1))
    }

    fn fill_contiguous<I: IntoIterator<Item = Code>>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> Result<(), Self::Error> {
        let n = &mut self.1;
        self.0.fill_contiguous(area, colors.into_iter().inspect(|_| *n += 1))
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Code) -> Result<(), Self::Error> {
        self.0.fill_solid(area, color)
    }
}

/// Host estimate (print with --nocapture): glyph pixels visited per band by a Stats panel with 6 types (measure_view
/// draw_stats layout: FONT_6X12 opaque, Baseline::Top, LINE_H 12, line 1 = 2 texts, line 2 = 3 texts), full draw vs
/// band-clipped. The clipped count is at most the full one in every band and the totals differ by the band overlap.
#[test]
fn stats_panel_glyph_pixels_per_band_full_vs_clipped() {
    let style = MonoTextStyleBuilder::new()
        .font(&FONT_6X12)
        .text_color(Code::new(9))
        .background_color(Code::new(4))
        .build();
    let line1 = [(0, "Freq:1.0000kHz"), (80, "n:12345")];
    let line2 = [(0, "avg:1.0000kHz"), (80, "min:999.99Hz"), (160, "max:1.0001kHz")];
    let (top, x0) = (83, 3);
    let (mut worst_full, mut worst_clipped, mut sum_full, mut sum_clipped) = (0, 0, 0, 0);
    for b in 0..BANDS {
        let (mut full, mut clipped) = (Visits(&mut patterned(b), 0), Visits(&mut patterned(b), 0));
        for i in 0..6 {
            let y = top + 24 * i;
            for (row, line) in [(0, &line1[..]), (1, &line2[..])] {
                for &(col, s) in line {
                    let t = Text::with_baseline(
                        s,
                        Point::new(x0 + col, y + 12 * row),
                        style,
                        Baseline::Top,
                    );
                    let bb = t.bounding_box();
                    if !full.0.rows_hit(bb.top_left.y, bb.bottom_right().unwrap().y) {
                        continue;
                    }
                    t.draw(&mut full).unwrap();
                    let band_top = full.0.y0() as i32;
                    let c = Text::with_baseline(
                        s,
                        t.position,
                        BandGlyphs::new(style, band_top, band_top + BAND_ROWS as i32),
                        Baseline::Top,
                    );
                    c.draw(&mut clipped).unwrap();
                }
            }
        }
        assert_eq!(full.0.as_bytes(), clipped.0.as_bytes(), "band {b}");
        assert!(clipped.1 <= full.1, "band {b}");
        if full.1 > 0 {
            std::println!("band {b:2}: glyph pixels full {:5} clipped {:5}", full.1, clipped.1);
        }
        (worst_full, worst_clipped) = (worst_full.max(full.1), worst_clipped.max(clipped.1));
        (sum_full, sum_clipped) = (sum_full + full.1, sum_clipped + clipped.1);
    }
    std::println!(
        "worst band: full {worst_full} clipped {worst_clipped}; all bands: full {sum_full} clipped {sum_clipped}"
    );
    assert!(worst_clipped < worst_full);
}

use core::sync::atomic::{AtomicU32, Ordering};

/// Fake text clock of `text_stats_count_drawn_calls_only`: every read advances 10 ticks.
static TEXT_TICKS: AtomicU32 = AtomicU32::new(0);
fn text_ticks() -> u32 {
    TEXT_TICKS.fetch_add(10, Ordering::Relaxed)
}

/// `Frame::text` counts per band the cycles after the row reject, the drawn calls and their glyphs; a line
/// that misses the band is not counted; `begin` resets; no clock (host) = cycles 0, calls / glyphs still counted.
#[test]
fn text_stats_count_drawn_calls_only() {
    let style = MonoTextStyleBuilder::new().font(&FONT_6X10).text_color(Code::new(5)).build();
    let hit = Text::with_baseline("ABC", Point::new(4, 2), style, Baseline::Top);
    let miss = Text::with_baseline("MISSED", Point::new(4, 100), style, Baseline::Top);
    let mut f = Frame::new();
    f.begin(0);
    f.text(&hit);
    assert_eq!(f.text_stats(), TextStats { cycles: 0, calls: 1, glyphs: 3 }, "no clock: cycles 0");
    f.set_text_clock(text_ticks);
    f.begin(0);
    f.text(&miss);
    assert_eq!(f.text_stats(), TextStats::default(), "row reject: no call, no clock read");
    f.text(&hit);
    f.text(&Text::with_baseline("DE", Point::new(40, 2), style, Baseline::Top));
    // 2 drawn calls x (t0 read, end read 10 ticks later) = 20 ticks; 3 + 2 glyphs
    assert_eq!(f.text_stats(), TextStats { cycles: 20, calls: 2, glyphs: 5 });
    f.begin(0);
    assert_eq!(f.text_stats(), TextStats::default(), "begin starts the band's counters over");
}
