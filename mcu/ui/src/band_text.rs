//! Band-clipped monospace text for [`Frame::text`](crate::Frame::text) (statsband).
//!
//! The band renderer draws the whole screen once per band ([`BANDS`](crate::BANDS) times per frame). embedded-graphics
//! 0.8.2 `MonoTextStyle` draws every glyph as its whole `character_size` cell, so a text line that overlaps a band
//! decodes and offers every pixel of every glyph of the line, although at most `BAND_ROWS` of its rows land. Unit evidence:
//! the slowest bands are text bands. [`BandGlyphs`] is a `TextRenderer` that keeps the line layout of
//! `MonoTextStyle` (Text::draw lines, alignment, baseline, glyph advance) and draws of each glyph only the rows inside
//! one row range: the glyph's `sub_image` of those rows, through the same colour mapping as embedded-graphics'
//! private `MonoFontDrawTarget` (embedded-graphics `mono_font` module). The pixels written are the same as the full draw's
//! (differential host test `text_band_tests`).

use embedded_graphics::draw_target::DrawTarget;
use embedded_graphics::image::{Image, ImageDrawableExt};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::Baseline;
use embedded_graphics::text::renderer::{TextMetrics, TextRenderer};

use crate::Code;

/// `MonoTextStyle` whose glyphs draw only their rows in `rows_top..rows_end` (screen rows, end exclusive).
#[derive(Clone, Copy)]
pub(crate) struct BandGlyphs<'f> {
    style: MonoTextStyle<'f, Code>,
    rows_top: i32,
    rows_end: i32,
}

impl<'f> BandGlyphs<'f> {
    pub(crate) fn new(style: MonoTextStyle<'f, Code>, rows_top: i32, rows_end: i32) -> Self {
        BandGlyphs { style, rows_top, rows_end }
    }

    /// Rows from the glyph cell top to the drawn baseline (embedded-graphics 0.8.2 mono_text_style.rs
    /// `baseline_offset`, private there).
    fn baseline_offset(&self, baseline: Baseline) -> i32 {
        let font = self.style.font;
        match baseline {
            Baseline::Top => 0,
            Baseline::Bottom => font.character_size.height.saturating_sub(1) as i32,
            Baseline::Middle => (font.character_size.height.saturating_sub(1) / 2) as i32,
            Baseline::Alphabetic => font.baseline as i32,
        }
    }

    /// Top-left of glyph `c` in the font image (embedded-graphics 0.8.2 `MonoFont::glyph`,
    /// crate-private there); `None` where that returns the empty rectangle (zero-width font, image narrower than a
    /// glyph) or a cell not fully inside the image (ImageRaw::draw_sub_image, image_raw.rs, draws nothing then).
    fn glyph_origin(&self, c: char) -> Option<Point> {
        let font = self.style.font;
        let (cell, image) = (font.character_size, font.image.size());
        if cell.width == 0 || image.width < cell.width {
            return None;
        }
        let per_row = image.width / cell.width;
        let index = font.glyph_mapping.index(c) as u32;
        let (gx, gy) = ((index % per_row) * cell.width, (index / per_row) * cell.height);
        (gx + cell.width <= image.width && gy + cell.height <= image.height)
            .then(|| Point::new(gx as i32, gy as i32))
    }

    /// Glyphs and inter-character gaps of one line with the cell top at `top` (the loop of mono_text_style.rs
    /// `draw_string_binary` / `line_elements`): each glyph draws only cell rows `first..end`; the gap fill (background
    /// set, character_spacing > 0) goes through the target's `fill_solid`, which `Frame` clips to its band. Returns
    /// the position after the last glyph, as `draw_string_binary` does.
    fn draw_glyph_rows<D: DrawTarget<Color = BinaryColor>>(
        &self,
        text: &str,
        top: Point,
        first: u32,
        end: u32,
        target: &mut D,
    ) -> Result<Point, D::Error> {
        let font = self.style.font;
        let (cell, spacing) = (font.character_size, font.character_spacing);
        let mut p = top;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if first < end {
                if let Some(origin) = self.glyph_origin(c) {
                    let rows = Rectangle::new(
                        origin + Point::new(0, first as i32),
                        Size::new(cell.width, end - first),
                    );
                    Image::new(&font.image.sub_image(&rows), p + Point::new(0, first as i32))
                        .draw(target)?;
                }
            }
            p.x += cell.width as i32;
            if chars.peek().is_some() {
                if spacing > 0 && self.style.background_color.is_some() {
                    target.fill_solid(
                        &Rectangle::new(p, Size::new(spacing, cell.height)),
                        BinaryColor::Off,
                    )?;
                }
                p.x += spacing as i32;
            }
        }
        Ok(p)
    }
}

impl TextRenderer for BandGlyphs<'_> {
    type Color = Code;

    /// `MonoTextStyle::draw_string` (mono_text_style.rs) with the glyph cells cut to this renderer's rows. A
    /// style with underline or strikethrough takes the full `MonoTextStyle` draw (no UI text uses decorations;
    /// correct, not clipped).
    fn draw_string<D: DrawTarget<Color = Code>>(
        &self,
        text: &str,
        position: Point,
        baseline: Baseline,
        target: &mut D,
    ) -> Result<Point, D::Error> {
        let s = &self.style;
        if !s.underline_color.is_none() || !s.strikethrough_color.is_none() {
            return s.draw_string(text, position, baseline, target);
        }
        let offset = self.baseline_offset(baseline);
        let top = position - Point::new(0, offset);
        // Cell rows inside rows_top..rows_end, the same for every glyph of the line.
        let height = s.font.character_size.height as i32;
        let first = (self.rows_top - top.y).clamp(0, height) as u32;
        let end = (self.rows_end - top.y).clamp(0, height) as u32;
        let next = if s.text_color.is_none() && s.background_color.is_none() {
            let advance = s.font.character_size.width + s.font.character_spacing;
            top + Size::new(advance * text.chars().count() as u32, 0)
        } else {
            self.draw_glyph_rows(
                text,
                top,
                first,
                end,
                &mut Colours { target, ink: s.text_color, paper: s.background_color },
            )?
        };
        Ok(next + Point::new(0, offset))
    }

    fn draw_whitespace<D: DrawTarget<Color = Code>>(
        &self,
        width: u32,
        position: Point,
        baseline: Baseline,
        target: &mut D,
    ) -> Result<Point, D::Error> {
        self.style.draw_whitespace(width, position, baseline, target)
    }

    fn measure_string(&self, text: &str, position: Point, baseline: Baseline) -> TextMetrics {
        self.style.measure_string(text, position, baseline)
    }

    fn line_height(&self) -> u32 {
        self.style.line_height()
    }
}

/// Glyph bits to pixel codes, as embedded-graphics 0.8.2 `MonoFontDrawTarget`: ink and
/// paper set (opaque text) = one `fill_contiguous` of mapped colours; one of them set = `draw_iter` of the matching
/// pixels only; `fill_solid` maps On to ink, Off to paper.
struct Colours<'t, D> {
    target: &'t mut D,
    ink: Option<Code>,
    paper: Option<Code>,
}

impl<D: DrawTarget<Color = Code>> Dimensions for Colours<'_, D> {
    fn bounding_box(&self) -> Rectangle {
        self.target.bounding_box()
    }
}

impl<D: DrawTarget<Color = Code>> DrawTarget for Colours<'_, D> {
    type Color = BinaryColor;
    type Error = D::Error;

    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        let (ink, paper) = (self.ink, self.paper);
        self.target.draw_iter(pixels.into_iter().filter_map(|Pixel(p, c)| {
            if c.is_on() { ink } else { paper }.map(|code| Pixel(p, code))
        }))
    }

    fn fill_contiguous<I: IntoIterator<Item = BinaryColor>>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> Result<(), Self::Error> {
        match (self.ink, self.paper) {
            (Some(ink), Some(paper)) => self.target.fill_contiguous(
                area,
                colors.into_iter().map(|c| if c.is_on() { ink } else { paper }),
            ),
            _ => self.draw_iter(area.points().zip(colors).map(|(p, c)| Pixel(p, c))),
        }
    }

    fn fill_solid(&mut self, area: &Rectangle, color: BinaryColor) -> Result<(), Self::Error> {
        match if color.is_on() { self.ink } else { self.paper } {
            Some(code) => self.target.fill_solid(area, code),
            None => Ok(()),
        }
    }
}
