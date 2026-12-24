//! SHOT? / PIX? diagnostics over the glass read-back (registers 0x60..0x64,
//! `crate::glass::readback`):
//! the composite read back against the overlay (`capture_compare`: wait SETTLE_MS, then the 40
//! windows of 1,920 pixels, each with the 0x64 ready handshake bounded by READY_TIMEOUT_US), and 16
//! raw words from any pixel (`read_pixels`).

use crate::Bus;
use crate::glass::readback::{SETTLE_MS, WINDOW_PIXELS, WINDOWS, Window, read_window};
use crate::glass::{BAND_ROWS, BandFrame};

/// Composite read back vs the overlay: every non-key pixel must read its code's colour.
pub struct ShotCompare {
    pub matched: u32,
    pub mismatched: u32,
    pub key: u32,
    /// False when a window's 0x64 ready wait timed out (the capture stopped there).
    pub complete: bool,
    /// Mismatches whose read colour equals the expected colour of the previous / next pixel in
    /// read order
    /// (a duplicated / skipped 0x63 word shows up here).
    pub shift_prev: u32,
    pub shift_next: u32,
    /// x, y, read colour, expected colour of the first mismatch.
    pub first: Option<(u16, u16, u16, u16)>,
}

/// Expected colour of pixel p in read order (row-major); None = key, outside the frame or
/// outside the band in `frame`
/// (the shift diagnostics do not look across a band edge).
fn expected_at(frame: &impl BandFrame, p: usize) -> Option<u16> {
    if p >= crate::glass::WIDTH * crate::glass::HEIGHT {
        return None;
    }
    crate::glass::code_rgb565(frame.code(p % crate::glass::WIDTH, p / crate::glass::WIDTH))
}

/// Longest `pace_us` accepted: 76,800 x 10 us + 40 LCD frames ~ 1.5 s, inside the 2 s HEARTBEAT
/// stall limit and far
/// inside the ~19 s watchdog.
pub const MAX_PACE_US: u32 = 10;

/// `capture_compare` calls `kick` once per this many pixels.
const KICK_PIXELS: usize = 64;

/// `wait_us(us)` busy-waits; the first window whose 0x64 wait times out (READY_TIMEOUT_US) ends the
/// capture; `pace_us` (<= MAX_PACE_US) waits between two 0x63 reads; `kick` feeds the watchdog (and
/// serves USB in the firmware) every KICK_PIXELS.
/// The expected overlay comes from `draw` band by band (no full frame in RAM); the caller
/// uploaded the same state first. `trace` (span shadow check) gets every key pixel (x, y, read
/// colour).
// Cold (SHOT? / trace compare test commands): own section, kept out of the fast-flash hot patterns
// (fw/memory.x). A thin generic shim; the body (`shared`, nested so its symbol keeps the
// capture_compare prefix of the memory.x cold pattern) takes `wait_us` and `kick` as trait objects:
// one instance per (frame, bus) pair instead of one per caller closure (3 in the fw).
pub fn capture_compare<F: BandFrame>(
    bus: &mut impl Bus,
    frame: &mut F,
    draw: &mut dyn FnMut(&mut F),
    wait_us: impl Fn(u32),
    pace_us: u32,
    kick: &mut impl FnMut(),
    trace: Option<&mut crate::glass::trace_compare::TraceCompare>,
) -> ShotCompare {
    #[inline(never)] // stays its own cold symbol (memory.x cold block)
    #[cfg_attr(target_os = "none", optimize(size))] // cold: size-optimised in the fw build
    // `kick` runs every KICK_PIXELS: the fw also serves USB in it (a whole compare takes
    // seconds; per window it was ~90 ms)
    fn shared<F: BandFrame, B: Bus>(
        bus: &mut B,
        frame: &mut F,
        draw: &mut dyn FnMut(&mut F),
        wait_us: &dyn Fn(u32),
        pace_us: u32,
        kick: &mut dyn FnMut(),
        mut trace: Option<&mut crate::glass::trace_compare::TraceCompare>,
    ) -> ShotCompare {
        let pace_us = pace_us.min(MAX_PACE_US);
        let mut r = ShotCompare {
            matched: 0,
            mismatched: 0,
            key: 0,
            complete: true,
            shift_prev: 0,
            shift_next: 0,
            first: None,
        };
        wait_us(SETTLE_MS * 1000);
        // Band held in `frame` (None = not drawn yet: the caller's frame may hold any band or
        // stale content). The shift
        // probes p - 1 / p + 1 read the key across a band boundary (counted as no shift there).
        let mut drawn: Option<usize> = None;
        for window in 0..WINDOWS {
            kick(); // also when the window never gets ready
            let address = window * WINDOW_PIXELS;
            let compare = |i: usize, got: u16| {
                if i.is_multiple_of(KICK_PIXELS) {
                    kick();
                }
                if pace_us != 0 {
                    wait_us(pace_us);
                }
                let p = address + i;
                let (x, y) = (p % crate::glass::WIDTH, p / crate::glass::WIDTH);
                let band = y / BAND_ROWS;
                if drawn != Some(band) {
                    frame.begin(band);
                    draw(frame);
                    drawn = Some(band);
                }
                match expected_at(frame, p) {
                    None => {
                        r.key += 1;
                        if let Some(t) = trace.as_deref_mut() {
                            t.pixel(x, y, got);
                        }
                    }
                    Some(exp) if exp == got => r.matched += 1,
                    Some(exp) => {
                        r.mismatched += 1;
                        if p > 0 && expected_at(frame, p - 1) == Some(got) {
                            r.shift_prev += 1;
                        }
                        if expected_at(frame, p + 1) == Some(got) {
                            r.shift_next += 1;
                        }
                        r.first.get_or_insert((x as u16, y as u16, got, exp));
                    }
                }
                true
            };
            if read_window(bus, address, &wait_us, compare) == Window::Timeout {
                // Nothing captured: an empty FIFO reads garbage, so stop here.
                r.complete = false;
                break;
            }
        }
        r
    }
    shared(bus, frame, draw, &wait_us, pace_us, kick, trace)
}

/// 16 raw read-back words from pixel `start` (row-major): the capture window starts at `start`
/// (pixel granular). Returns false when 0x64 stayed 0 for READY_TIMEOUT_US.
pub fn read_pixels(
    bus: &mut impl Bus,
    start: u32,
    out: &mut [u16; 16],
    wait_us: impl Fn(u32),
) -> bool {
    wait_us(SETTLE_MS * 1000);
    let keep = |i: usize, word: u16| {
        if let Some(o) = out.get_mut(i) {
            *o = word;
        }
        true
    };

    read_window(bus, start as usize, &wait_us, keep) == Window::Read
}
