//! HDS307S user interface (`no_std`, no allocation): the overlay band `Frame` (one band of the
//! 320 x 240 4 bpp overlay the FPGA compositor shows over its layers), `Image` (host-test render),
//! one module per screen, the reference waveform state. Drawing only; display: `fpgamap::glass`.
//! Pixel p (row-major, p = y * 320 + x) lives in byte p / 2, low nibble when p is even, so the
//! firmware streams `words()` to register 0x01 unchanged (upload word w = bytes 2w, 2w + 1
//! little-endian: pixel 4w + k in nibble k).
//! Codes: 0 = colour key (FPGA layers show through), 1 = white, 2 = black (hardwired), 3..15 =
//! palette registers 0xC0..0xCC (RGB565, written at boot from `UI_PALETTE`).
//!
//! # Fresh look style sheet
//!
//! One rule per line: rule - source item.
//!
//! - Faces per role: S = FACE_S for tray, menu, notes, labels; M = FACE_M for the DMM function
//!   name and unit; XL = FACE_XL for the large DMM digits (`faces/README.md`) - `face::FACE_S` /
//!   `FACE_M` / `FACE_XL`, `fresh_look/dmm_page.rs`.
//! - Ink roles: primary text WHITE, secondary text (key hints, About labels, tray titles) grey -
//!   `look::TEXT_DIM` (= `carbon::GREY2`); selected fill WHITE with BLACK ink -
//!   `look::SELECT_FILL`, `look::SELECT_INK`.
//! - Number and unit touch, no space: "2.500Vpp", "50Ω" - `note::UNIT_GAP` (""), `note::OHM_TEXT`,
//!   `gen_page::LOAD_UNIT` (Ω U+03A9).
//! - Micro prefix is "μ" on screen, ASCII "u" only in off-screen text (files, console) -
//!   `text::PREFIX_READOUT` <- `main_chrome::CHROME_PREFIX[2]`, `text::PREFIX_LOWER`.
//! - Delta in cursor labels is "Δ" ("ΔT:", "1/ΔT:"), line labels "A:" / "B:" - `cursor::DELTA_T`,
//!   `cursor::INV_DELTA_T`, `cursor::LINE_LABELS`.
//! - Menu tab: ALL CAPS (the title is upper-cased when drawn) - `fresh_look/menu_bar.rs`
//!   (`to_ascii_uppercase`); menu titles themselves are Title case ("Switch", "Coupling").
//! - Values are Title case, including "Off": "On" / "Off" - `menu::defs::ON_OFF`; "Switch" means
//!   on / off only, never "alternate" - `menu::defs` channel menu.
//! - Status pill: one word, Title case: Auto / Trig / Ready / Scan / Stop - `MainView::mode`
//!   (`main_screen::Status` strings in `live`).
//! - Tray cell, two lines: title (S, grey) at `tray::TITLE_BASE`, value (S, white) at
//!   `tray::VALUE_BASE`.
//! - Tray cell, action: title only, one line centred in the value ink at `tray::TITLE_ONLY_BASE`.
//! - GEN tray cells: F2 "Swap to" over the alternate field, F3 "Previous", F4 "Next" (one-line
//!   actions) - `gen_page::TRAY_ALTERNATE_TITLE`, `TRAY_PREV_ROW`, `TRAY_NEXT_ROW`.
//! - Note box: one line at top centre in `note::BAND` (rows 20..=34) inside a 1-px LINE frame,
//!   FACE_S - `note::BAND`.
//! - Note tone Info: white, 3 s - done action (saved, recalled, Self-cal done, upgrade armed) -
//!   `note::Tone::Info`, `note::INFO_MS`.
//! - Note tone Hint: white, 5 s - refused key, limit, empty slot, no ARB file, no signal -
//!   `note::Tone::Hint`, `note::ERROR_MS`.
//! - Note tone Error: red, 5 s - failures: not saved, write error, Full, Busy, "exists", No drive,
//!   battery low, Self-cal fail - `note::Tone::Error`, `note::ERROR_MS`.
//! - A long-run result (Self-cal) stays until the next key; any key clears the note and still does
//!   its job - `note::Span`.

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
#[cfg(any(test, feature = "test-support"))]
mod image;
pub mod palette;

pub use fpgamap::glass::BandFrame;
pub use frame::{Frame, TextStats};
#[cfg(any(test, feature = "test-support"))]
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
/// Lowest band of `mask` at or above band `from` (the band sweep uploads only the requested bands,
/// in ascending order; interface v3 overlay_ptr places each band alone); None = no requested band
/// left.
pub const fn next_band(mask: BandMask, from: usize) -> Option<usize> {
    if from >= BANDS {
        return None;
    }
    let rest = mask & ALL_BANDS & !((1 << from) - 1);
    if rest == 0 { None } else { Some(rest.trailing_zeros() as usize) }
}

pub mod about;
mod band_text;
pub mod band_work;
pub mod cursor;
pub mod decode_view;
pub mod dmm_screen;
pub mod draw;
pub mod event_list;
pub mod face;
pub mod face_tables;
pub mod fft_label;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
pub mod fpga_image;
pub mod gen_screen;
#[path = "fresh_look/main_chrome.rs"]
mod main_chrome;
pub mod main_screen;
pub mod power_floor;
mod quantity;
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
// The layout rects / constants the host unit checkers read (`uirender --rects`): host-only, never
// in the firmware.
#[cfg(any(test, feature = "test-support"))]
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
