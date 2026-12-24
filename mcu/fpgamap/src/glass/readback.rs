//! FPGA read-back of the glass (screenshot source, registers 0x60-0x64):
//! the one read loop of every screenshot target (shot.rs = flash BMP file, shot_stream.rs = usb
//! console stream) and of the SHOT? / PIX? diagnostics (shot_compare.rs). Sequence: SETTLE_MS, then per
//! window: start pixel -> 0x61 (low 16) / 0x62 (bit 16), 0x60 = 1, the 0x64 ready handshake,
//! WINDOW_PIXELS RGB565 words from 0x63 (row-major, the window start is pixel granular). A window's
//! words stay in the FPGA until the next 0x60 strobe, so a slow reader (USB back-pressure) only
//! slows the capture. Ready handshake: poll 0x64 until it is not 0. After the strobe write the
//! ready row is never stale: the compositor's shot_ready (= idle & ~accept) is 0 from the clock
//! after the write was decoded, at the latest 48 ns after NWE fell (6 clocks at 125 MHz: write
//! sample 32-40 ns, command register one clock later), until the capture is complete. The first
//! read of 0x64 cannot sample the status earlier than 24 ns after NOE fell, and NOE falls only
//! after the write has ended (NWE low 75 ns in this firmware, 41.7 ns in the fastest write the
//! console can select): >= 99 ns (65.7 ns) after NWE fell, 6 (2) clocks later than the ready 0. So
//! no wait for a 0 first (FPGA facade `_read_mux`, compose
//! `_screenshot`).

use crate::Bus;
use crate::glass::{HEIGHT, WIDTH};
use crate::regs::{SHOT_ADDR, SHOT_FIFO, SHOT_READY, SHOT_STROBE};

/// Pixels of one read-back window (6 screen rows).
pub const WINDOW_PIXELS: usize = 1920;
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Windows of a whole screen (window n starts at pixel n x WINDOW_PIXELS).
pub const WINDOWS: usize = PIXELS / WINDOW_PIXELS;
const _: () = assert!(WINDOWS * WINDOW_PIXELS == PIXELS && WINDOW_PIXELS.is_multiple_of(WIDTH));
/// The start pixel is the 17-bit shot_start setting (0x61 low word, 0x62 bit 16).
const _: () = assert!(PIXELS <= 1 << 17);
/// Settle time before the first window (~100 ms).
pub const SETTLE_MS: u32 = 100;
/// Bound on one window's 0x64 ready wait.
pub const READY_TIMEOUT_US: u32 = 50_000;

/// The caller a read-back holds up: how it waits and what it does meanwhile.
pub trait Waiter {
    /// Busy-wait `us` microseconds.
    fn wait_us(&mut self, us: u32);
    /// Feed the watchdog (and whatever else must go on while the read-back runs).
    fn kick(&mut self);
}

/// How a window read ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Window {
    /// All WINDOW_PIXELS words handed to the reader.
    Read,
    /// 0x64 stayed 0 for the ready timeout: nothing read.
    Timeout,
    /// The reader returned false (its target gave up): the rest of the window is not read.
    Stopped,
}

/// Wait until no request is open; false after READY_TIMEOUT_US.
fn wait_ready<W: Waiter + ?Sized>(bus: &mut impl Bus, waiter: &mut W) -> bool {
    let mut waited = 0;
    while bus.read_row(SHOT_READY) == 0 {
        if waited >= READY_TIMEOUT_US {
            return false;
        }
        waiter.wait_us(1);
        waited += 1;
    }
    true
}

/// Request the window at pixel `start` (pixel granular), wait for its ready, then hand its words
/// in order to `reader(waiter, i, word)` (i = 0..WINDOW_PIXELS); `reader` returns false to stop.
/// A request that a timeout left open ends first: the FPGA ignores a strobe while one is open and
/// would then give the old window's words (`fpga/hds307s` module `compose`, `accept`).
/// READY_TIMEOUT_US bounds each 0x64 wait. No kick here: the reader or the caller does it.
/// A window that reaches past the last pixel goes on with the first pixels of the next picture (the
/// capture counts picture pixels, `fpga/hds307s` module `compose`, `_screenshot`): valid words, no
/// overrun.
/// A `start` past the last pixel is ignored by the FPGA and must not be asked for.
pub fn read_window<W: Waiter + ?Sized>(
    bus: &mut impl Bus,
    start: usize,
    waiter: &mut W,
    mut reader: impl FnMut(&mut W, usize, u16) -> bool,
) -> Window {
    if !wait_ready(bus, waiter) {
        return Window::Timeout;
    }
    SHOT_ADDR.write(bus, start as u32);
    bus.strobe_word(SHOT_STROBE, 1);
    if !wait_ready(bus, waiter) {
        return Window::Timeout;
    }
    for i in 0..WINDOW_PIXELS {
        if !reader(waiter, i, bus.pop(SHOT_FIFO)) {
            return Window::Stopped;
        }
    }
    Window::Read
}
