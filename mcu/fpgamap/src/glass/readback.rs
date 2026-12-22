//! FPGA read-back of the glass (screenshot source, registers 0x60-0x65, display.rs register notes): the one read loop
//! of every screenshot target (shot.rs = flash BMP file, shot_stream.rs = usb console stream) and of the SHOT? / PIX?
//! diagnostics (display.rs).
//! Sequence: `enable` (0x65 = 1), SETTLE_MS, then per window: start pixel -> 0x61 (low 16) / 0x62 (high 16), 0x60 = 1,
//! the 0x64 ready handshake, WINDOW_PIXELS RGB565 words from 0x63 (row-major, the window start is pixel granular:
//! ../docs/14 'Window'); finally `disable` (0x65 = 0). A window's words stay in the FPGA until the next 0x60 strobe, so
//! a slow reader (USB back-pressure) only slows the capture.
//! Ready handshake (repo root docs/14-fpga-behaviour.md, table row 'Stale ready'): 0x64 still shows the previous
//! request's "done" for ~1-3 us after 0x60 = 1; wait for 0x64 = 0 first (the stale "done" gone), then for 0x64 != 0.
//! A 0 not seen within STALE_MAX_US means the stale window has passed and the 1 now read is this request's (counted in
//! `zero_missed`).

use crate::Bus;
use crate::regs::{SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_ENABLE, SHOT_FIFO, SHOT_READY, SHOT_STROBE};
use crate::glass::{HEIGHT, WIDTH};

/// Pixels of one read-back window (6 screen rows).
pub const WINDOW_PIXELS: usize = 1920;
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Windows of a whole screen (window n starts at pixel n x WINDOW_PIXELS).
pub const WINDOWS: usize = PIXELS / WINDOW_PIXELS;
const _: () = assert!(WINDOWS * WINDOW_PIXELS == PIXELS && WINDOW_PIXELS % WIDTH == 0);
/// 0x65 = 1 settle time before the first window (stock ~100 ms).
pub const SETTLE_MS: u32 = 100;
/// One window's 0x64 wait bound (stock polls without a bound).
pub const READY_TIMEOUT_US: u32 = 50_000;
/// Longest stale "done" after 0x60 = 1 (repo root docs/14-fpga-behaviour.md 'Stale ready': ~1-3 us).
const STALE_MAX_US: u32 = 20;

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

/// Read-back of one capture (between `enable` and `disable`): the handshake statistics.
pub struct ReadBack {
    /// Windows whose ready 0 was seen / not seen within STALE_MAX_US (not seen = the window may hold stale pixels).
    pub zero_seen: u16,
    pub zero_missed: u16,
}

impl Default for ReadBack {
    fn default() -> Self {
        Self::new()
    }
}

impl ReadBack {
    pub const fn new() -> Self {
        ReadBack { zero_seen: 0, zero_missed: 0 }
    }

    /// 0x65 = 1: the FPGA holds the composite for read-back; the first window after SETTLE_MS.
    pub fn enable(bus: &mut impl Bus) {
        bus.set(SHOT_ENABLE, 1);
    }

    /// 0x65 = 0 (every capture's end, also after a failure).
    pub fn disable(bus: &mut impl Bus) {
        bus.set(SHOT_ENABLE, 0);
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
        bus.set(SHOT_ADDR_LO, start as u16);
        bus.set(SHOT_ADDR_HI, (start >> 16) as u16);
        bus.strobe_word(SHOT_STROBE, 1);
        let mut waited = 0;
        let mut zero = false;
        loop {
            let ready = bus.read_row(SHOT_READY) != 0;
            if !ready {
                zero = true;
            } else if zero || waited >= STALE_MAX_US {
                break;
            }
            if waited >= ready_timeout_us {
                return Window::Timeout;
            }
            wait_us(1);
            waited += 1;
        }
        if zero {
            self.zero_seen += 1;
        } else {
            self.zero_missed += 1;
        }
        for i in 0..WINDOW_PIXELS {
            if !reader(i, bus.pop(SHOT_FIFO)) {
                return Window::Stopped;
            }
        }
        Window::Read
    }
}
