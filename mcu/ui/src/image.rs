//! `Image`: the whole 320 x 240 screen for host tests and host renders (not used by the firmware).
use crate::BandFrame;
use crate::frame::{nib_get, nib_set, words};
use crate::palette::Code;
use crate::{BAND_BYTES, BANDS, FRAME_BYTES, Frame, HEIGHT, WIDTH};

/// A whole screen for host tests and host renders (never in the firmware: 38,400 B): `render`
/// sweeps the bands.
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

    /// Out-of-range coordinates are ignored (host decoders, `dump_collect::frame::Collector`).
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
