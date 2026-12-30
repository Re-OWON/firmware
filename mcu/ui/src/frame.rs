//! `Frame`: one band of the overlay as an embedded-graphics draw target, and the nibble helpers it
//! shares with `Image`.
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
}

/// The band renderer of the display logic: the one owner of `begin`, `band` and `words` (callers
/// import `ui::BandFrame`).
impl fpgamap::glass::BandFrame for Frame {
    /// Start band `band` (< BANDS): rows BAND_ROWS * band.., all key.
    fn begin(&mut self, band: usize) {
        self.y0 = band.min(BANDS - 1) * BAND_ROWS;
        self.bytes.fill(0);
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
        Frame { bytes: [0; BAND_BYTES], y0: 0 }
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

    /// The pixels of screen row `y`, a row this band holds (`nib_set` by column).
    pub(crate) fn row_mut(&mut self, y: usize) -> &mut [u8] {
        let first = (y - self.y0) * WIDTH / 2;
        &mut self.bytes[first..first + WIDTH / 2]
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
