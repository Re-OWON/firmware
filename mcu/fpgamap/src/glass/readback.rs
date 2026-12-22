//! FPGA read-back of the glass (screenshot source, registers 0x60-0x64, display.rs register notes): the one read loop
//! of every screenshot target (shot.rs = flash BMP file, shot_stream.rs = usb console stream) and of the SHOT? / PIX?
//! diagnostics (display.rs).
//! Sequence: SETTLE_MS, then per window: start pixel -> 0x61 (low 16) / 0x62 (bit 16), 0x60 = 1,
//! the 0x64 ready handshake, WINDOW_PIXELS RGB565 words from 0x63 (row-major, the window start is pixel granular). A window's words stay in the FPGA until the next 0x60 strobe, so
//! a slow reader (USB back-pressure) only slows the capture.
//! Ready handshake: poll 0x64 until it is not 0. After the strobe write the ready row is never stale: the compositor's
//! shot_ready (= idle & ~accept) is 0 from the clock after the write was decoded, at the latest 48 ns after NWE fell
//! (6 clocks at 125 MHz: write sample 32-40 ns, command register one clock later), until the capture is complete. The
//! first read of 0x64 cannot sample the status earlier than 24 ns after NOE fell, and NOE falls only after the write
//! has ended (NWE low 75 ns in this firmware, 41.7 ns in the fastest write the console can select): >= 99 ns (65.7 ns)
//! after NWE fell, 6 (2) clocks later than the ready 0. So no wait for a 0 first (docs/41 section 2 'Bus timing',
//! facade.py `_read_mux`, compose.py `_screenshot`).

use crate::Bus;
use crate::regs::{SHOT_ADDR, SHOT_FIFO, SHOT_READY, SHOT_STROBE};
use crate::glass::{HEIGHT, WIDTH};

/// Pixels of one read-back window (6 screen rows).
pub const WINDOW_PIXELS: usize = 1920;
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Windows of a whole screen (window n starts at pixel n x WINDOW_PIXELS).
pub const WINDOWS: usize = PIXELS / WINDOW_PIXELS;
const _: () = assert!(WINDOWS * WINDOW_PIXELS == PIXELS && WINDOW_PIXELS % WIDTH == 0);
/// The start pixel is the 17-bit shot_start setting (0x61 low word, 0x62 bit 16).
const _: () = assert!(PIXELS <= 1 << 17);
/// Settle time before the first window (stock ~100 ms).
pub const SETTLE_MS: u32 = 100;
/// One window's 0x64 wait bound (stock polls without a bound).
pub const READY_TIMEOUT_US: u32 = 50_000;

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

/// Read-back of one capture (the window reads keep no state).
pub struct ReadBack {}

impl Default for ReadBack {
    fn default() -> Self {
        Self::new()
    }
}

impl ReadBack {
    pub const fn new() -> Self {
        ReadBack {}
    }

    /// Request the window at pixel `start` (pixel granular), wait for its ready, then hand its words
    /// in order to `reader(i, word)` (i = 0..WINDOW_PIXELS); `reader` returns false to stop. `wait_us` busy-waits,
    /// `ready_timeout_us` bounds the 0x64 wait.
    pub fn window(
        &mut self,
        bus: &mut impl Bus,
        start: usize,
        wait_us: &dyn Fn(u32),
        ready_timeout_us: u32,
        mut reader: impl FnMut(usize, u16) -> bool,
    ) -> Window {
        SHOT_ADDR.write(bus, start as u32);
        bus.strobe_word(SHOT_STROBE, 1);
        let mut waited = 0;
        while bus.read_row(SHOT_READY) == 0 {
            if waited >= ready_timeout_us {
                return Window::Timeout;
            }
            wait_us(1);
            waited += 1;
        }
        for i in 0..WINDOW_PIXELS {
            if !reader(i, bus.pop(SHOT_FIFO)) {
                return Window::Stopped;
            }
        }
        Window::Read
    }
}
