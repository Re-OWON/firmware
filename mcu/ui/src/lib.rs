//! HDS307S user interface; `no_std`, no allocation, drawing via embedded-graphics. Main items: the overlay band
//! `Frame` (one band of the 320 x 240 4 bpp overlay the FPGA compositor shows over its own layers, docs/39-compose;
//! stock upload routine 0x0803CC5C), `Image` (whole-screen render for host tests), the screens (one module each),
//! the reference waveform state (refs). Drawing only: the display / screenshot / compose / dump logic over the
//! FPGA bus is `fpgamap::glass` (upload, palette, backlight, read-back, shot, shot_stream, frame_dump, compose,
//! trace_compare); `Frame` implements its `BandFrame`. No device access of its own.
//! Host tests (cwd `mcu/`): `cargo test -p ui --target x86_64-unknown-linux-gnu`; host PNG renderer: mcu/host.
//!
//! Memory layout = the FPGA upload order, so the firmware streams `words()` to register 0x01 unchanged:
//! pixel p (row-major, p = y * 320 + x) lives in byte p / 2, low nibble when p is even. Upload word w is the
//! little-endian pair of bytes 2w, 2w + 1, which puts pixel 4w + k into nibble k (natural order; the stock design
//! packs k ^ 1, the interface v3 overlay register does not).
//!
//! Pixel codes (../docs/22 sc_f_pal13, docs/39-compose 'palette'): 0 = colour key (the FPGA layers show through), 1 = white,
//! 2 = black (both hardwired), 3..15 = palette registers 0xC0..0xCC (RGB565, written at boot, see `UI_PALETTE`:
//! `STOCK_PALETTE` with feature ui-stock, else `CARBON_PALETTE`).

#![no_std]

use embedded_graphics::pixelcolor::raw::RawU4;
use embedded_graphics::pixelcolor::PixelColor;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::prelude::*;

// The screen / band geometry, the stock palette and the code -> colour map live with the register code (fpgamap::glass).
pub use fpgamap::glass::{
    BANDS, BAND_BYTES, BAND_ROWS, BAND_WORDS, CARBON_PALETTE, FRAME_BYTES, FRAME_WORDS, HEIGHT, STOCK_PALETTE, UI_PALETTE, WIDTH,
};

/// One 4-bit pixel code of the overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Code(u8);

impl Code {
    /// The colour key: the FPGA's own layers (traces, grid, XY dot) show here.
    pub const KEY: Code = Code(0);
    pub const WHITE: Code = Code(1);
    pub const BLACK: Code = Code(2);

    /// A palette entry: `index` 0..=12 = register 0xC0 + index (frame code 3 + index). For const use: a run-time
    /// index > 12 panics (use `Code::new` for computed codes).
    pub const fn palette(index: u8) -> Code {
        assert!(index <= 12);
        Code(3 + index)
    }

    pub const fn new(code: u8) -> Code {
        Code(code & 0x0F)
    }

    pub const fn value(self) -> u8 {
        self.0
    }
}

impl PixelColor for Code {
    type Raw = RawU4;
}

/// Named palette codes of the stock set (meaning from use: CH1 = yellow, CH2 = light blue, ../docs/10).
pub mod stock {
    use super::Code;
    pub const BACKGROUND: Code = Code::palette(0); // 0x3A0C dark blue-grey
    pub const PANEL: Code = Code::palette(1); // 0x10A3 near black
    pub const CH1: Code = Code::palette(2); // 0xFF20 yellow
    pub const CH2: Code = Code::palette(3); // 0x6E3E light blue
    pub const GREEN: Code = Code::palette(4); // 0x07E0
    pub const LIGHT_GREY: Code = Code::palette(5); // 0xCE9B
    pub const RED: Code = Code::palette(6); // 0xF8E0
    pub const GREY: Code = Code::palette(7); // 0x4A69
    pub const DARK_SLATE: Code = Code::palette(8); // 0x2187
    pub const SLATE: Code = Code::palette(9); // 0x7431
    pub const ORANGE: Code = Code::palette(10); // 0xFBE4
    pub const CYAN: Code = Code::palette(11); // 0x17DE
    pub const MAGENTA: Code = Code::palette(12); // 0xB9F7
}

/// Named palette codes of the fresh look's Carbon set (review §3, `CARBON_PALETTE`; retired mock (last at ab6b6b861) host fresh/screens.rs). The
/// same codes as `stock` (codes 5 / 6 / 13..15 keep their colour); modules not ported yet still use the `stock` names.
pub mod carbon {
    use super::Code;
    pub const GROUND: Code = Code::palette(0);
    pub const SURFACE: Code = Code::palette(1);
    pub const CH1: Code = Code::palette(2);
    pub const CH2: Code = Code::palette(3);
    pub const GREEN: Code = Code::palette(4);
    pub const SURFACE_HI: Code = Code::palette(5);
    pub const RED: Code = Code::palette(6);
    pub const LINE: Code = Code::palette(7);
    pub const GREY1: Code = Code::palette(8);
    pub const GREY2: Code = Code::palette(9);
    pub const ORANGE: Code = Code::palette(10);
    pub const CYAN: Code = Code::palette(11);
    pub const MAGENTA: Code = Code::palette(12);
}

/// Look roles shared by the modules that draw in both looks: one name per meaning, the colour of the active look
/// (stock = today's palette codes, fresh = the Carbon set, where palette index 5 is the dark SURFACE_HI and no longer a
/// light grey).
pub mod look {
    use super::Code;
    /// Secondary text (key hints, About labels, the note line): the stock light grey / the fresh GREY2 text grey.
    #[cfg(feature = "ui-stock")] pub const TEXT_DIM: Code = super::stock::LIGHT_GREY;
    #[cfg(not(feature = "ui-stock"))] pub const TEXT_DIM: Code = super::carbon::GREY2;
    /// Fill of the selected row / highlighted value / focused readout.
    #[cfg(feature = "ui-stock")] pub const SELECT_FILL: Code = super::stock::LIGHT_GREY;
    #[cfg(not(feature = "ui-stock"))] pub const SELECT_FILL: Code = Code::WHITE;
    /// Ink on `SELECT_FILL`.
    #[cfg(feature = "ui-stock")] pub const SELECT_INK: Code = super::stock::BACKGROUND;
    #[cfg(not(feature = "ui-stock"))] pub const SELECT_INK: Code = Code::BLACK;
    /// Time cursor lines, their end labels and readout (crate::cursor::colour): stock ORANGE (as the stock build draws
    /// them); fresh CYAN, palette 11 (register 0xCB, docs/46-register-map.md), which no FPGA layer uses (traces CH1 / CH2,
    /// span lane 2 = ORANGE, REF = MAGENTA, grid = palette 13), so the lines never read as the trigger or a trace.
    #[cfg(feature = "ui-stock")] pub const CURSOR_TIME: Code = super::stock::ORANGE;
    #[cfg(not(feature = "ui-stock"))] pub const CURSOR_TIME: Code = super::carbon::CYAN;
}

/// Dirty-band mask: bit b = band b.
pub type BandMask = u32;
/// Dirty-band mask of a whole screen.
pub const ALL_BANDS: BandMask = (1 << BANDS) - 1;
const _: () = assert!(BANDS < BandMask::BITS as usize);

/// Dirty-band mask of screen rows y0..=y1 (clipped to the screen; empty or off-screen range = 0).
pub const fn band_mask(y0: i32, y1: i32) -> BandMask {
    let lo = if y0 < 0 { 0 } else { y0 };
    let hi = if y1 >= HEIGHT as i32 { HEIGHT as i32 - 1 } else { y1 };
    if lo > hi {
        return 0;
    }
    let (b0, b1) = (lo as usize / BAND_ROWS, hi as usize / BAND_ROWS);
    (((1u64 << (b1 + 1)) - (1u64 << b0)) as BandMask) & ALL_BANDS
}
/// Lowest band of `mask` at or above band `from` (the band sweep uploads only the requested bands, in ascending order;
/// interface v3 overlay_ptr places each band alone); None = no requested band left.
pub const fn next_band(mask: BandMask, from: usize) -> Option<usize> {
    if from >= BANDS {
        return None;
    }
    let rest = mask & ALL_BANDS & !((1 << from) - 1);
    if rest == 0 { None } else { Some(rest.trailing_zeros() as usize) }
}

/// One band of the overlay: a draw target with full-screen coordinates (320 x 240, so layout code is band-blind)
/// that keeps only rows `y0()..y0() + BAND_ROWS`; writes outside are dropped, reads outside return the key. A screen is
/// drawn once per band from state (`begin(b)` then the whole draw); `Image::render` does that for host tests/renders.
#[repr(C, align(4))] // `as_bytes` is the DMA source of the band push (16-bit reads; first field = aligned)
pub struct Frame {
    bytes: [u8; BAND_BYTES],
    y0: usize,
    /// Cycle counter the fw sets once at boot (`set_text_clock`); None on the host (no text timing).
    text_clock: Option<fn() -> u32>,
    text: TextStats,
}

/// What `Frame::text` spent in one band: cycles of the calls that passed the row reject (clock ticks of
/// `Frame::set_text_clock`, 0 without a clock), the drawn calls and the glyphs of their strings. Reset by `Frame::begin`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub cycles: u32,
    pub calls: u32,
    pub glyphs: u32,
}

impl fpgamap::glass::BandFrame for Frame {
    fn begin(&mut self, band: usize) {
        Frame::begin(self, band)
    }

    fn band(&self) -> usize {
        Frame::band(self)
    }

    fn words(&self) -> impl Iterator<Item = u16> + '_ {
        Frame::words(self)
    }

    fn code(&self, x: usize, y: usize) -> u8 {
        self.get(x, y).value()
    }
}

impl Frame {
    /// Band 0, all pixels = the colour key (only the FPGA layers visible).
    pub const fn new() -> Frame {
        Frame { bytes: [0; BAND_BYTES], y0: 0, text_clock: None, text: TextStats { cycles: 0, calls: 0, glyphs: 0 } }
    }

    /// Start band `band` (< BANDS): rows BAND_ROWS * band.., all key.
    pub fn begin(&mut self, band: usize) {
        self.y0 = band.min(BANDS - 1) * BAND_ROWS;
        self.bytes.fill(0);
        self.text = TextStats { cycles: 0, calls: 0, glyphs: 0 };
    }

    /// The clock `text` times its drawn calls with (the fw's cycle counter; a plain fn, ui does not know the fw).
    pub fn set_text_clock(&mut self, clock: fn() -> u32) {
        self.text_clock = Some(clock);
    }

    /// The text work of the band drawn since `begin`.
    pub fn text_stats(&self) -> TextStats {
        self.text
    }

    pub fn band(&self) -> usize {
        self.y0 / BAND_ROWS
    }

    /// First screen row this band holds.
    pub fn y0(&self) -> usize {
        self.y0
    }

    /// True when screen rows y0..=y1 overlap this band (callers skip work for other bands: text, big glyphs).
    pub fn rows_hit(&self, y0: i32, y1: i32) -> bool {
        y1 >= self.y0 as i32 && y0 < (self.y0 + BAND_ROWS) as i32
    }

    /// The whole band (a full-screen fill reaches every band).
    pub fn clear(&mut self, code: Code) {
        let c = code.0;
        self.bytes.fill(c << 4 | c);
    }

    /// Out-of-range coordinates and rows outside the band are ignored (clipping).
    #[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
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

    /// This band's register-0x01 words in upload order (word b * BAND_WORDS + i of the frame upload). Little-endian
    /// halfwords of `as_bytes`, so a 16-bit DMA read of `as_bytes` sends the same words.
    pub fn words(&self) -> impl Iterator<Item = u16> + '_ {
        words(&self.bytes)
    }

    /// All UI text goes through here (the band renderer draws every screen [`BANDS`] times). A line whose bounding box
    /// misses this band costs nothing (row-range reject); a line that overlaps it draws of each glyph only the rows inside
    /// the band (`band_text::BandGlyphs`: the glyph's font-image `sub_image` of those rows,; no unit gain by
    /// itself). Pixels written equal the full
    /// `t.draw(frame)` (differential host test `text_band_tests`, every font / baseline / alignment / colour mode).
    pub fn text(&mut self, t: &embedded_graphics::text::Text<'_, embedded_graphics::mono_font::MonoTextStyle<'_, Code>>) {
        let bb = t.bounding_box();
        let Some(br) = bb.bottom_right() else { return };
        if !self.rows_hit(bb.top_left.y, br.y) {
            return;
        }
        let t0 = self.text_clock.map(|clock| clock());
        let band_top = self.y0 as i32;
        let clipped = embedded_graphics::text::Text {
            text: t.text,
            position: t.position,
            character_style: band_text::BandGlyphs::new(t.character_style, band_top, band_top + BAND_ROWS as i32),
            text_style: t.text_style,
        };
        let _ = clipped.draw(self);
        self.text.calls = self.text.calls.saturating_add(1);
        self.text.glyphs = self.text.glyphs.saturating_add(t.text.chars().count() as u32);
        if let (Some(clock), Some(t0)) = (self.text_clock, t0) {
            self.text.cycles = self.text.cycles.saturating_add(clock().wrapping_sub(t0));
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

    /// Opaque text (embedded-graphics 0.8.2 mono_font draw_target, background colour set) lands here: the colours of `area` in row-major
    /// order. Rows outside this band are skipped (consumed, not written), in-band pixels are written by direct nibble
    /// index (no `Frame::set` per pixel). Same result as the default (`draw_iter` over `points().zip(colors)`): pixels left
    /// of 0 or right of WIDTH are dropped, a short colour iterator ends the fill.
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
        // First and last drawable column of the area (clip to 0..WIDTH) and the colours to skip before / after them.
        let lead = (-x0).clamp(0, w as i32) as usize;
        let last = ((WIDTH as i32 - x0).clamp(0, w as i32)) as usize; // columns lead..last are drawn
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

    /// Rectangle fill by rows (clipped to the band): odd edge pixels by nibble, the even-aligned middle as whole bytes.
    #[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
    fn fill_solid(&mut self, area: &Rectangle, color: Self::Color) -> Result<(), Self::Error> {
        let band = Rectangle::new(Point::new(0, self.y0 as i32), Size::new(WIDTH as u32, BAND_ROWS as u32));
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

/// Pixel `p` (row-major position in `bytes`: byte p / 2, low nibble when p is even) set to code `c`; the one nibble writer of
/// `Frame` and `Image`.
#[inline(always)]
fn nib_set(bytes: &mut [u8], p: usize, c: u8) {
    let b = &mut bytes[p / 2];
    *b = if p % 2 == 0 { (*b & 0xF0) | c } else { (*b & 0x0F) | c << 4 };
}

/// Pixel `p` of `bytes` (see `nib_set`).
#[inline(always)]
fn nib_get(bytes: &[u8], p: usize) -> Code {
    let b = bytes[p / 2];
    Code(if p % 2 == 0 { b & 0x0F } else { b >> 4 })
}

/// The register-0x01 words of `bytes` (little-endian halfwords).
fn words(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// A whole screen for host tests and host renders (never in the firmware: 38,400 B): `render` sweeps the bands.
pub struct Image {
    bytes: [u8; FRAME_BYTES],
}

impl Image {
    pub const fn new() -> Image {
        Image { bytes: [0; FRAME_BYTES] }
    }

    /// Draw the screen band by band through `band` (as the firmware does) and keep every band.
    pub fn render(&mut self, band: &mut Frame, mut draw: impl FnMut(&mut Frame)) {
        for b in 0..BANDS {
            band.begin(b);
            draw(band);
            self.bytes[b * BAND_BYTES..(b + 1) * BAND_BYTES].copy_from_slice(band.as_bytes());
        }
    }

    pub fn get(&self, x: usize, y: usize) -> Code {
        if x >= WIDTH || y >= HEIGHT {
            return Code::KEY;
        }
        let p = y * WIDTH + x;
        nib_get(&self.bytes, p)
    }

    pub fn as_bytes(&self) -> &[u8; FRAME_BYTES] {
        &self.bytes
    }

    /// Out-of-range coordinates are ignored (host decoders, `frame_dump::Collector`).
    pub fn set(&mut self, x: usize, y: usize, code: Code) {
        if x >= WIDTH || y >= HEIGHT {
            return;
        }
        let p = y * WIDTH + x;
        nib_set(&mut self.bytes, p, code.0);
    }

    /// The register-0x01 words of the whole upload (from overlay_ptr 0 = pixel 0).
    pub fn words(&self) -> impl Iterator<Item = u16> + '_ {
        words(&self.bytes)
    }
}

impl Default for Image {
    fn default() -> Self {
        Image::new()
    }
}

/// RGB565 the LCD shows for a frame code (stock palette registers as written at boot); None = key (FPGA layers).
/// The single code -> colour map: firmware read-back compare and host renders both use it (fpgamap::glass::code_rgb565).
pub fn code_rgb565(code: Code) -> Option<u16> {
    fpgamap::glass::code_rgb565(code.0)
}

/// RGB888 of a frame code for host renders: the key shows as `key_rgb` (stands in for the FPGA layers).
pub fn code_rgb(code: Code, key_rgb: [u8; 3]) -> [u8; 3] {
    code_rgb565(code).map_or(key_rgb, rgb565_to_888)
}

pub fn rgb565_to_888(v: u16) -> [u8; 3] {
    let r = (v >> 11) as u32;
    let g = ((v >> 5) & 0x3F) as u32;
    let b = (v & 0x1F) as u32;
    [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8]
}

pub mod about;
mod band_text;
pub mod fpga_image;
pub mod cursor;
pub mod power_floor;
pub mod dmm_screen;
pub mod decode_view;
pub mod event_list;
pub mod draw;
pub mod face;
// The fresh-look faces: not in the stock-look firmware (no face table symbol); host `uirender` and tests have them in both looks.
#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
pub mod face_tables;
pub mod fft_label;
#[cfg(any(test, feature = "host-fixture"))]
pub mod fixture;
pub mod gen_screen;
pub mod main_screen;
// The scope chrome of one look (one cfg line each): default = fresh, `ui-stock` = today's stock look.
#[cfg(feature = "ui-stock")] #[path = "stock_look/main_chrome.rs"] mod main_chrome;
#[cfg(not(feature = "ui-stock"))] #[path = "fresh_look/main_chrome.rs"] mod main_chrome;
// The fresh tray (tray B). Compiled in both looks and public: the host bar reader (mcu/host read_bar) decodes either
// look in one binary; only the fresh screens draw it.
#[path = "fresh_look/tray.rs"] pub mod tray;
pub mod measure_view;
pub mod menu;
pub mod note;
pub mod refs;
pub mod screen;
pub mod screens;
pub mod softkeys;
// The layout rects / constants the host unit checkers read (`uirender --rects`): host-only, never in the firmware.
#[cfg(feature = "host-fixture")]
pub mod rects;
pub mod sweep;
pub mod text;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod fill_tests;
#[cfg(test)]
mod text_band_tests;
#[cfg(test)]
mod frame_dump_tests;
#[cfg(test)]
mod screen_tests;
#[cfg(test)]
mod menu_harness;
#[cfg(test)]
mod menu_tests;
// Menu-bar tests of one look: stock pixels in the stock build, the fresh tab / tray / status cells in the fresh one.
#[cfg(all(test, feature = "ui-stock"))] #[path = "stock_look/menu_bar_tests.rs"] mod stock_menu_bar_tests;
#[cfg(all(test, not(feature = "ui-stock")))] #[path = "fresh_look/menu_bar_tests.rs"] mod fresh_menu_bar_tests;
#[cfg(test)]
mod segments_tests;
#[cfg(test)]
mod decode_view_tests;
#[cfg(test)]
mod event_list_tests;
#[cfg(test)]
mod note_tests;
#[cfg(test)]
mod gen_tests;
#[cfg(test)]
mod dmm_tests;
#[cfg(test)]
mod numfmt_tests;
// Tests pinning one look's geometry / colours (test rule), one cfg line each.
#[cfg(all(test, feature = "ui-stock"))] #[path = "stock_look/chrome_tests.rs"] mod stock_chrome_tests;
#[cfg(all(test, not(feature = "ui-stock")))] #[path = "fresh_look/chrome_tests.rs"] mod fresh_chrome_tests;
// The device-face metric (`assert_text` is called from the page recorders' `put`).
#[cfg(all(test, not(feature = "ui-stock")))] #[path = "fresh_look/face_clean.rs"] mod face_clean;
