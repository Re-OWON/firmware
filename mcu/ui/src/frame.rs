//! `Frame`: one band of the overlay as an embedded-graphics draw target, and the nibble helpers
//! it shares with `Image`.
use crate::band_text;
use crate::palette::Code;
use crate::{BAND_BYTES, BAND_ROWS, BANDS, HEIGHT, WIDTH};
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

/// One band of the overlay: a draw target with full-screen coordinates (320 x 240, so layout code
/// is band-blind) that keeps only rows `y0()..y0() + BAND_ROWS`; writes outside are dropped, reads
/// outside return the key. A screen is drawn once per band from state (`begin(b)` then the whole
/// draw); `Image::render` does that for host tests/renders.
// `as_bytes` is the DMA source of the band push (16-bit reads; first field = aligned)
#[repr(C, align(4))]
pub struct Frame {
    pub(crate) bytes: [u8; BAND_BYTES],
    y0: usize,
    /// Cycle counter the fw sets once at boot (`set_text_clock`); None on the host (no text
    /// timing). Only with `debug-cmds` (the console's `LOOP SWEEP?` reads it).
    #[cfg(any(test, feature = "debug-cmds"))]
    text_clock: Option<fn() -> u32>,
    #[cfg(any(test, feature = "debug-cmds"))]
    text: TextStats,
}

/// What `Frame::text` spent in one band: cycles of the calls that passed the row reject (clock
/// ticks of `Frame::set_text_clock`, 0 without a clock), the drawn calls and the glyphs of their
/// strings. Reset by `Frame::begin`. All zero without the `debug-cmds` feature (nothing counted).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub cycles: u32,
    pub calls: u32,
    pub glyphs: u32,
}

/// The band renderer of the display logic: the one owner of `begin`, `band` and `words` (callers
/// import `ui::BandFrame`).
impl fpgamap::glass::BandFrame for Frame {
    /// Start band `band` (< BANDS): rows BAND_ROWS * band.., all key.
    fn begin(&mut self, band: usize) {
        self.y0 = band.min(BANDS - 1) * BAND_ROWS;
        self.bytes.fill(0);
        #[cfg(any(test, feature = "debug-cmds"))]
        {
            self.text = TextStats { cycles: 0, calls: 0, glyphs: 0 };
        }
    }

    fn band(&self) -> usize {
        self.y0 / BAND_ROWS
    }

    /// This band's register-0x01 words in upload order (word b * BAND_WORDS + i of the frame
    /// upload). Little-endian halfwords of `as_bytes`, so a 16-bit DMA read of `as_bytes` sends the
    /// same words.
    fn words(&self) -> impl Iterator<Item = u16> + '_ {
        words(&self.bytes)
    }

    fn code(&self, x: usize, y: usize) -> u8 {
        self.get(x, y).value()
    }
}

impl Frame {
    /// Band 0, all pixels = the colour key (only the FPGA layers visible).
    pub const fn new() -> Frame {
        Frame {
            bytes: [0; BAND_BYTES],
            y0: 0,
            #[cfg(any(test, feature = "debug-cmds"))]
            text_clock: None,
            #[cfg(any(test, feature = "debug-cmds"))]
            text: TextStats { cycles: 0, calls: 0, glyphs: 0 },
        }
    }

    /// The clock `text` times its drawn calls with (the fw's cycle counter; a plain fn, ui does not
    /// know the fw).
    #[cfg(any(test, feature = "debug-cmds"))]
    pub fn set_text_clock(&mut self, clock: fn() -> u32) {
        self.text_clock = Some(clock);
    }

    /// The text work of the band drawn since `begin`.
    pub fn text_stats(&self) -> TextStats {
        #[cfg(any(test, feature = "debug-cmds"))]
        return self.text;
        #[cfg(not(any(test, feature = "debug-cmds")))]
        TextStats::default()
    }

    /// First screen row this band holds.
    pub fn y0(&self) -> usize {
        self.y0
    }

    /// True when screen rows y0..=y1 overlap this band (callers skip work for other bands: text,
    /// big glyphs).
    pub fn rows_hit(&self, y0: i32, y1: i32) -> bool {
        y1 >= self.y0 as i32 && y0 < (self.y0 + BAND_ROWS) as i32
    }

    /// The whole band (a full-screen fill reaches every band).
    pub fn clear(&mut self, code: Code) {
        let c = code.0;
        self.bytes.fill(c << 4 | c);
    }

    /// Out-of-range coordinates and rows outside the band are ignored (clipping).
    pub fn set(&mut self, x: usize, y: usize, code: Code) {
        if x >= WIDTH || y < self.y0 || y >= self.y0 + BAND_ROWS {
            return;
        }
        let p = (y - self.y0) * WIDTH + x;
        nib_set(&mut self.bytes, p, code.0);
    }

    /// Out-of-range coordinates and rows outside the band read as the key.
    pub fn get(&self, x: usize, y: usize) -> Code {
        if x >= WIDTH || y < self.y0 || y >= self.y0 + BAND_ROWS {
            return Code::KEY;
        }
        let p = (y - self.y0) * WIDTH + x;
        nib_get(&self.bytes, p)
    }

    pub fn as_bytes(&self) -> &[u8; BAND_BYTES] {
        &self.bytes
    }

    /// All UI text goes through here (the band renderer draws every screen [`BANDS`] times). A line
    /// whose bounding box misses this band costs nothing (row-range reject); a line that overlaps
    /// it draws of each glyph only the rows inside the band (`band_text::BandGlyphs`: the glyph's
    /// font-image `sub_image` of those rows,; no unit gain by itself). Pixels written equal the
    /// full `t.draw(frame)` (differential host test `text_band_tests`, every font / baseline /
    /// alignment / colour mode).
    pub fn text(
        &mut self,
        t: &embedded_graphics::text::Text<
            '_,
            embedded_graphics::mono_font::MonoTextStyle<'_, Code>,
        >,
    ) {
        let bb = t.bounding_box();
        let Some(br) = bb.bottom_right() else { return };
        if !self.rows_hit(bb.top_left.y, br.y) {
            return;
        }
        #[cfg(any(test, feature = "debug-cmds"))]
        let t0 = self.text_clock.map(|clock| clock());
        let band_top = self.y0 as i32;
        let clipped = embedded_graphics::text::Text {
            text: t.text,
            position: t.position,
            character_style: band_text::BandGlyphs::new(
                t.character_style,
                band_top,
                band_top + BAND_ROWS as i32,
            ),
            text_style: t.text_style,
        };
        let _ = clipped.draw(self);
        #[cfg(any(test, feature = "debug-cmds"))]
        {
            self.text.calls = self.text.calls.saturating_add(1);
            self.text.glyphs = self.text.glyphs.saturating_add(t.text.chars().count() as u32);
            if let (Some(clock), Some(t0)) = (self.text_clock, t0) {
                self.text.cycles = self.text.cycles.saturating_add(clock().wrapping_sub(t0));
            }
        }
    }
}

impl Default for Frame {
    fn default() -> Self {
        Frame::new()
    }
}

impl OriginDimensions for Frame {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Frame {
    type Color = Code;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 {
                self.set(p.x as usize, p.y as usize, c);
            }
        }
        Ok(())
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        Frame::clear(self, color);
        Ok(())
    }

    /// Opaque text (embedded-graphics 0.8.2 mono_font draw_target, background colour set) lands
    /// here: the colours of `area` in row-major order. Rows outside this band are skipped
    /// (consumed, not written), in-band pixels are written by direct nibble index (no `Frame::set`
    /// per pixel). Same result as the default (`draw_iter` over `points().zip(colors)`): pixels
    /// left of 0 or right of WIDTH are dropped, a short colour iterator ends the fill.
    #[expect(
        clippy::explicit_counter_loop,
        reason = "the loop variable is unused (the colour iterator ends the loop); p is the \
            nibble index of the frame and starts at an offset, so it is not a loop counte"
    )]
    fn fill_contiguous<I>(&mut self, area: &Rectangle, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        let w = area.size.width as usize;
        if w == 0 || area.size.height == 0 {
            return Ok(());
        }
        let mut colors = colors.into_iter();
        let (x0, y0) = (area.top_left.x, area.top_left.y);
        let band_top = self.y0 as i32;
        let band_end = band_top + BAND_ROWS as i32;
        // First and last drawable column of the area (clip to 0..WIDTH) and the colours to skip
        // before / after them.
        let lead = (-x0).clamp(0, w as i32) as usize;
        // columns lead..last are drawn
        let last = ((WIDTH as i32 - x0).clamp(0, w as i32)) as usize;
        for row in 0..area.size.height as i32 {
            let y = y0 + row;
            if y >= band_end {
                break;
            }
            if y < band_top {
                if colors.nth(w - 1).is_none() {
                    break;
                }
                continue;
            }
            if lead > 0 && colors.nth(lead - 1).is_none() {
                break;
            }
            if last > lead {
                let base = (y - band_top) as usize * WIDTH;
                let mut p = base + (x0 + lead as i32) as usize;
                for _ in lead..last {
                    let Some(c) = colors.next() else { return Ok(()) };
                    nib_set(&mut self.bytes, p, c.0);
                    p += 1;
                }
            }
            if w > last.max(lead) && colors.nth(w - last.max(lead) - 1).is_none() {
                break;
            }
        }
        Ok(())
    }

    /// Rectangle fill by rows (clipped to the band): odd edge pixels by nibble, the even-aligned
    /// middle as whole bytes.
    fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
        let band = Rectangle::new(
            Point::new(0, self.y0 as i32),
            Size::new(WIDTH as u32, BAND_ROWS as u32),
        );
        let area = area.intersection(&band);
        let Some(bottom_right) = area.bottom_right() else { return Ok(()) };
        let (x0, x1) = (area.top_left.x as usize, bottom_right.x as usize + 1); // columns x0..x1
        let byte = color.0 << 4 | color.0;
        for y in area.top_left.y as usize..=bottom_right.y as usize {
            let (mut a, mut b) = (x0, x1);
            if a % 2 == 1 {
                self.set(a, y, color);
                a += 1;
            }
            if b > a && b % 2 == 1 {
                self.set(b - 1, y, color);
                b -= 1;
            }
            if b > a {
                let row = (y - self.y0) * WIDTH;
                self.bytes[(row + a) / 2..(row + b) / 2].fill(byte);
            }
        }
        Ok(())
    }
}

/// Pixel `p` (row-major position in `bytes`: byte p / 2, low nibble when p is even) set to code
/// `c`; the one nibble writer of `Frame` and `Image`.
#[inline(always)]
pub(crate) fn nib_set(bytes: &mut [u8], p: usize, c: u8) {
    let b = &mut bytes[p / 2];
    *b = if p % 2 == 0 { (*b & 0xF0) | c } else { (*b & 0x0F) | c << 4 };
}

/// Pixel `p` of `bytes` (see `nib_set`).
#[inline(always)]
pub(crate) fn nib_get(bytes: &[u8], p: usize) -> Code {
    let b = bytes[p / 2];
    Code(if p % 2 == 0 { b & 0x0F } else { b >> 4 })
}

/// The register-0x01 words of `bytes` (little-endian halfwords).
pub(crate) fn words(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]]))
}
