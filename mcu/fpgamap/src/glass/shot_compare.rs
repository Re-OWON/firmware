//! SHOT? / PIX? diagnostics over the glass read-back (registers 0x60..0x64,
//! `crate::glass::readback`):
//! the composite read back against the overlay (`capture_compare`: wait SETTLE_MS, then the 40
//! windows of 1,920 pixels, each with the 0x64 ready handshake bounded by READY_TIMEOUT_US), and 16
//! raw words from any pixel (`read_pixels`).

use crate::Bus;
use crate::glass::readback::{SETTLE_MS, WINDOW_PIXELS, WINDOWS, Waiter, Window, read_window};
use crate::glass::{BAND_ROWS, BandFrame, Mismatch};

mod cold;
pub use cold::capture_compare;

/// Composite read back vs the overlay: every non-key pixel must read its code's colour.
pub struct ShotCompare {
    pub matched: u32,
    pub mismatched: u32,
    pub key: u32,
    /// False when a window's 0x64 ready wait timed out (the capture stopped there).
    pub complete: bool,
    /// Mismatches whose read colour equals the expected colour of the previous / next pixel in read
    /// order (a duplicated / skipped 0x63 word shows up here).
    pub shift_prev: u32,
    pub shift_next: u32,
    /// x, y, read colour, expected colour of the first mismatch.
    pub first: Option<Mismatch>,
}

/// Expected colour of pixel p in read order (row-major); None = key, outside the frame or outside
/// the band in `frame` (the shift diagnostics do not look across a band edge).
fn expected_at(frame: &impl BandFrame, p: usize) -> Option<u16> {
    if p >= crate::glass::WIDTH * crate::glass::HEIGHT {
        return None;
    }
    crate::glass::code_rgb565(frame.code(p % crate::glass::WIDTH, p / crate::glass::WIDTH))
}

/// Longest `pace_us` accepted: the pacing adds at most 76,800 x 10 us = 0.77 s to a compare. A
/// whole compare takes seconds (40 windows, `capture_compare`); the ~19 s watchdog is fed by `kick`
/// every KICK_PIXELS pixels, so this bound does not carry that limit.
pub const MAX_PACE_US: u32 = 10;

/// `capture_compare` calls `kick` once per this many pixels.
const KICK_PIXELS: usize = 64;

/// 16 raw read-back words from pixel `start` (row-major): the capture window starts at `start`
/// (pixel granular). Returns false when 0x64 stayed 0 for READY_TIMEOUT_US.
pub fn read_pixels(
    bus: &mut impl Bus,
    start: u32,
    out: &mut [u16; 16],
    waiter: &mut impl Waiter,
) -> bool {
    waiter.wait_us(SETTLE_MS * 1000);
    let keep = |_: &mut _, i: usize, word: u16| {
        if let Some(o) = out.get_mut(i) {
            *o = word;
        }
        true
    };

    read_window(bus, start as usize, waiter, keep) == Window::Read
}
