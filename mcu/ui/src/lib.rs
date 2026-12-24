//! HDS307S user interface (`no_std`, no allocation): the overlay band `Frame` (one band of the
//! 320 x 240 4 bpp overlay the FPGA compositor shows over its layers), `Image` (host-test render),
//! one module per screen, the reference waveform state. Drawing only; display: `fpgamap::glass`.
//! Pixel p (row-major, p = y * 320 + x) lives in byte p / 2, low nibble when p is even, so the
//! firmware streams `words()` to register 0x01 unchanged (upload word w = bytes 2w, 2w + 1
//! little-endian: pixel 4w + k in nibble k).
//! Codes: 0 = colour key (FPGA layers show through), 1 = white, 2 = black (hardwired), 3..15 =
//! palette registers 0xC0..0xCC (RGB565, written at boot from `UI_PALETTE`).

#![no_std]
#![forbid(unsafe_code)]

// The screen / band geometry, the palettes and the code -> colour map live with the register code
// (fpgamap::glass).
pub use fpgamap::glass::{
    BAND_BYTES, BAND_ROWS, BAND_WORDS, BANDS, CARBON_PALETTE, DEFAULT_PALETTE, FRAME_BYTES,
    FRAME_WORDS, HEIGHT, UI_PALETTE, WIDTH,
};

// The test modules (`use super::*`) draw with the embedded-graphics prelude.
#[cfg(test)]
use embedded_graphics::{prelude::*, primitives::Rectangle};

mod frame;
#[cfg(any(test, feature = "host-fixture"))]
mod image;
pub mod palette;

pub use fpgamap::glass::BandFrame;
pub use frame::{Frame, TextStats};
#[cfg(any(test, feature = "host-fixture"))]
pub use image::Image;
pub use palette::{Code, carbon, code_rgb, code_rgb565, look, rgb565_to_888};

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

pub mod about;
mod band_text;
pub mod cursor;
pub mod decode_view;
pub mod dmm_screen;
pub mod draw;
pub mod event_list;
pub mod face;
pub mod face_tables;
pub mod fft_label;
#[cfg(any(test, feature = "host-fixture"))]
pub mod fixture;
pub mod fpga_image;
pub mod gen_screen;
#[path = "fresh_look/main_chrome.rs"]
mod main_chrome;
pub mod main_screen;
pub mod power_floor;
// The tray (tray B); public: the host bar reader (mcu/host read_bar) uses its geometry.
pub mod measure_view;
pub mod menu;
pub mod note;
pub mod readouts;
pub mod refs;
pub mod screen;
pub mod screens;
pub mod selfcal_note;
pub mod softkeys;
#[path = "fresh_look/tray.rs"]
pub mod tray;
// The layout rects / constants the host unit checkers read (`uirender --rects`): host-only, never in the firmware.
#[cfg(feature = "host-fixture")]
pub mod rects;
pub mod sweep;
pub mod text;
pub mod update_page;

#[cfg(test)]
mod decode_view_tests;
#[cfg(test)]
mod dmm_tests;
#[cfg(test)]
mod event_list_tests;
#[cfg(test)]
mod fill_tests;
#[cfg(test)]
mod frame_dump_tests;
#[cfg(test)]
#[path = "fresh_look/menu_bar_tests.rs"]
mod fresh_menu_bar_tests;
#[cfg(test)]
mod gen_tests;
#[cfg(test)]
mod menu_harness;
#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod menu_walk_tests;
#[cfg(test)]
mod note_tests;
#[cfg(test)]
mod numfmt_tests;
#[cfg(test)]
mod pixel_golden_tests;
#[cfg(test)]
mod screen_tests;
#[cfg(test)]
mod segments_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_band_tests;
// Tests pinning one look's geometry / colours (test rule), one cfg line each.
#[cfg(test)]
#[path = "fresh_look/chrome_tests.rs"]
mod fresh_chrome_tests;
// The device-face metric (`assert_text` is called from the page recorders' `put`).
#[cfg(test)]
#[path = "fresh_look/face_clean.rs"]
mod face_clean;
