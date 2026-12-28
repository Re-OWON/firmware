//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The first window whose 0x64 wait times out (READY_TIMEOUT_US) ends the
/// capture; `pace_us` (<= MAX_PACE_US) waits between two 0x63 reads; a kick every KICK_PIXELS (the
/// firmware also serves USB in it: a whole compare takes seconds, one window about 90 ms).
/// The expected overlay comes from `draw` band by band (no full frame in RAM); the caller
/// uploaded the same state first. `trace` (span take-run check) gets every key pixel (x, y, read
/// colour).
// Use: SHOT? / trace compare test commands.
#[inline(never)] // never a part of a hot caller
#[cfg_attr(target_os = "none", optimize(size))] // cold: size-optimised in the fw build
pub fn capture_compare<F: BandFrame>(
    bus: &mut impl Bus,
    frame: &mut F,
    draw: &mut dyn FnMut(&mut F),
    waiter: &mut dyn Waiter,
    pace_us: u32,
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
    waiter.wait_us(SETTLE_MS * 1000);
    // Band held in `frame` (None = not drawn yet: the caller's frame may hold any band or stale
    // content). The shift probes p - 1 / p + 1 read the key across a band boundary (counted as no
    // shift there).
    let mut drawn: Option<usize> = None;
    for window in 0..WINDOWS {
        waiter.kick(); // also when the window never gets ready
        let address = window * WINDOW_PIXELS;
        let window = read_window(bus, address, waiter, |waiter, i, got| {
            if i.is_multiple_of(KICK_PIXELS) {
                waiter.kick();
            }
            if pace_us != 0 {
                waiter.wait_us(pace_us);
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
                    r.first.get_or_insert(Mismatch {
                        x: x as u16,
                        y: y as u16,
                        got,
                        expected: exp,
                    });
                }
            }
            true
        });
        if window == Window::Timeout {
            // Nothing captured: an empty FIFO reads garbage, so stop here.
            r.complete = false;
            break;
        }
    }
    r
}
