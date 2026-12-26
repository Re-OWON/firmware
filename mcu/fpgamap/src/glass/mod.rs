//! The glass: everything between the overlay frame and the LCD that talks to FPGA registers or
//! models what the FPGA shows, without drawing a pixel itself (the drawing is the `ui` crate, which
//! depends on fpgamap, never the reverse):
//! - `display`: overlay upload (0x03 / 0x01), palette (0xC0..), backlight (0xAD), progress bar
//!   (0x7D);
//! - `shot_compare`: the SHOT? read-back compare against the overlay and the PIX? raw pixel read;
//! - `readback`: the 0x60..0x64 read-back of the glass (windows of 1,920 pixels, ready handshake);
//! - `shot` (BMP file target), `shot_stream` (USB console target), `frame_dump` (FRAME? lines)
//!   (`lines` = the framing they share; their host collectors are the crate `dump-collect`);
//! - `compose` / `trace_compare`: the MCU's own model of the composite picture and the span
//!   read-back check.
//!
//! Overlay pixel codes are plain `u8` 0..=15 here (0 = colour key, 1 = white, 2 = black, 3..15 =
//! palette registers 0xC0..0xCC); `ui::Code` is the embedded-graphics colour type over the same
//! numbers. `BandFrame` is what the display logic needs of the ui band renderer `ui::Frame`.

pub mod compose;
pub mod display;
pub mod frame_dump;
pub mod lines;
pub mod readback;
pub mod shot;
pub mod shot_compare;
pub mod shot_stream;
pub mod trace_compare;

/// A pixel that differs from its model: where, the colour read, the colour expected
/// (0 = none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mismatch {
    pub x: u16,
    pub y: u16,
    pub got: u16,
    pub expected: u16,
}

pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 240;
pub const FRAME_BYTES: usize = WIDTH * HEIGHT / 2;
/// 16-bit words of one full-screen upload to FPGA register 0x01 (overlay_ptr 0x03 = 0 .. 19199).
pub const FRAME_WORDS: usize = FRAME_BYTES / 2;

/// Rows of one band: the UI is rendered in bands of 8 rows (1,280 B) instead of a 38,400 B full
/// frame (RAM).
pub const BAND_ROWS: usize = 8;
/// Bands per screen; band b = rows 8b..8b + 7 = upload words b * BAND_WORDS.. (row-major upload
/// order).
pub const BANDS: usize = HEIGHT / BAND_ROWS;
pub const BAND_BYTES: usize = WIDTH * BAND_ROWS / 2;
pub const BAND_WORDS: usize = BAND_BYTES / 2;
const _: () = assert!(BANDS * BAND_ROWS == HEIGHT);

/// Default palette registers 0xC0..0xCD (a table of 14 RGB565 colour words). 0xCD is not reachable
/// from the frame (it colours FPGA-drawn pixels only).
pub const DEFAULT_PALETTE: [u16; 14] = [
    0x3A0C, 0x10A3, 0xFF20, 0x6E3E, 0x07E0, 0xCE9B, 0xF8E0, 0x4A69, 0x2187, 0x7431, 0xFBE4, 0x17DE,
    0xB9F7, 0x9CD3,
];

/// The fresh-look palette "Carbon": registers C2 C3 CA CB CC CD keep the default values (the FPGA
/// draws traces, REF and grid dots with them).
pub const CARBON_PALETTE: [u16; 14] = [
    0x10A3,
    0x1926,
    DEFAULT_PALETTE[2],
    DEFAULT_PALETTE[3],
    0x368B,
    0x29C9,
    0xFA27,
    0x3A2A,
    0x632D,
    0xB5B7,
    DEFAULT_PALETTE[10],
    DEFAULT_PALETTE[11],
    DEFAULT_PALETTE[12],
    DEFAULT_PALETTE[13],
];

/// The palette of the UI build: the boot write (`display::write_palette`) and the code -> colour
/// map use this one name.
pub const UI_PALETTE: [u16; 14] = CARBON_PALETTE;

/// Frame codes of the CH1 / CH2 trace colour (palette 2 / 3 = yellow 0xFF20 / light blue 0x6E3E).
pub const CODE_CH1: u8 = 3 + 2;
pub const CODE_CH2: u8 = 3 + 3;

/// RGB565 the LCD shows for a frame code (0..=15; `UI_PALETTE` registers as written at boot); None
/// = key (FPGA layers). The single code -> colour map: firmware read-back compare and host renders
/// both use it.
pub const fn code_rgb565(code: u8) -> Option<u16> {
    match code & 0x0F {
        0 => None,
        1 => Some(0xFFFF),
        2 => Some(0x0000),
        n => Some(UI_PALETTE[(n - 3) as usize]),
    }
}

/// The band renderer as the display logic sees it (implemented by `ui::Frame`): one band of 8 rows
/// of the overlay.
pub trait BandFrame {
    /// Start band `band` (< BANDS): rows BAND_ROWS * band.., all key.
    fn begin(&mut self, band: usize);
    /// The band held now.
    fn band(&self) -> usize;
    /// The register-0x01 words of the band (BAND_WORDS).
    fn words(&self) -> impl Iterator<Item = u16> + '_;
    /// Overlay code (0..=15) of pixel (x, y); the key outside the held band.
    fn code(&self, x: usize, y: usize) -> u8;
}
