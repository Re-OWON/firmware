//! Screenshot as a BMP file (HDS300 manual 'Save' -> File -> Image).
//!
//! File: 320 x 240, 16 bit RGB565 (BI_BITFIELDS = the read-back word as is, lossless), bottom-up rows (the most widely
//! read BMP form), 66 header bytes + 153,600 pixel bytes = 153,666 B (38 clusters of 4096 B).
//! The flash target of the screenshot (Screenshot(target usb|flash), user 12-11): source = the FPGA read-back
//! (crate::glass::readback: 0x65 = 1, SETTLE_MS, windows of 1,920 pixels, 0x64 handshake, 0x65 = 0); every window is drained
//! whole (as stock). The usb target is crate::glass::shot_stream.
//! No buffer of its own (RAM): each file cluster is built directly in the caller's 4096 B sector (the lent MSC block)
//! from the <= 2 windows covering its rows, every word scattered to its bottom-up file position; the caller writes
//! it and confirms; clusters strictly in order. One cluster per `poll` (USB, keys and the watchdog are served
//! between clusters).

use crate::Bus;
use crate::glass::readback::{ReadBack, Window, PIXELS, WINDOW_PIXELS};
pub use crate::glass::readback::SETTLE_MS;
use crate::glass::{HEIGHT, WIDTH};

pub const SECTOR: usize = 4096;
pub type Sector = [u8; SECTOR];
pub const HEADER_BYTES: usize = 66;
pub const FILE_BYTES: u32 = (HEADER_BYTES + WIDTH * HEIGHT * 2) as u32;
pub const FILE_CLUSTERS: u32 = FILE_BYTES.div_ceil(SECTOR as u32);
// Pixel data starts on a pixel boundary in every cluster; a cluster's rows (<= 8) fit in two windows.
const _: () = assert!(HEADER_BYTES % 2 == 0 && SECTOR % 2 == 0 && (SECTOR / (WIDTH * 2) + 2) * WIDTH <= 2 * WINDOW_PIXELS);

/// BMP file + info header + RGB565 masks.
pub fn header(out: &mut [u8]) {
    let mut h = [0u8; HEADER_BYTES];
    let mut put = |at: usize, v: u32, n: usize| h[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(0, u32::from(u16::from_le_bytes(*b"BM")), 2);
    put(2, FILE_BYTES, 4);
    put(10, HEADER_BYTES as u32, 4); // pixel data offset
    put(14, 40, 4); // BITMAPINFOHEADER
    put(18, WIDTH as u32, 4);
    put(22, HEIGHT as u32, 4); // positive = bottom-up
    put(26, 1, 2); // planes
    put(28, 16, 2); // bits per pixel
    put(30, 3, 4); // BI_BITFIELDS
    put(34, (WIDTH * HEIGHT * 2) as u32, 4);
    put(38, 2835, 4); // 72 dpi
    put(42, 2835, 4);
    put(54, 0xF800, 4); // red, green, blue masks
    put(58, 0x07E0, 4);
    put(62, 0x001F, 4);
    out[..HEADER_BYTES].copy_from_slice(&h);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// 0x64 stayed 0 for the ready timeout (cluster number).
    Timeout(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Poll {
    /// Nothing to do this pass.
    Busy,
    /// Build cluster `n` with `fill`, write it, then call `written`.
    Cluster(u32),
    /// All FILE_CLUSTERS clusters written; 0x65 is back to 0.
    Done,
    Failed(Error),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Idle,
    Settling(u32),
    Clusters,
    Done,
    Failed(Error),
}

pub struct Shot {
    state: State,
    /// Next cluster number.
    next: u32,
    /// The capture's handshake statistics (CDC `SAVE` line).
    pub readback: ReadBack,
}

impl Default for Shot {
    fn default() -> Self {
        Self::new()
    }
}

/// Screen pixel (row-major, top row first) of file pixel `f` (bottom-up rows).
fn screen_pixel(f: usize) -> usize {
    (HEIGHT - 1 - f / WIDTH) * WIDTH + f % WIDTH
}

impl Shot {
    pub const fn new() -> Self {
        Shot { state: State::Idle, next: 0, readback: ReadBack::new() }
    }

    pub fn active(&self) -> bool {
        matches!(self.state, State::Settling(_) | State::Clusters)
    }

    /// Start a capture at `ms`: 0x65 = 1.
    pub fn start(&mut self, bus: &mut impl Bus, ms: u32) {
        ReadBack::enable(bus);
        *self = Shot { state: State::Settling(ms), ..Shot::new() };
    }

    /// Abort (a write failure): 0x65 = 0.
    pub fn abort(&mut self, bus: &mut impl Bus) {
        if self.active() {
            ReadBack::disable(bus);
        }
        self.state = State::Idle;
    }

    /// The cluster from the last `Poll::Cluster` was written.
    pub fn written(&mut self) {
        if self.state == State::Clusters {
            self.next += 1;
        }
    }

    /// One step per main-loop pass.
    pub fn poll(&mut self, bus: &mut impl Bus, ms: u32) -> Poll {
        match self.state {
            State::Idle => Poll::Busy,
            State::Done => Poll::Done,
            State::Failed(e) => Poll::Failed(e),
            State::Settling(at) => {
                if ms.wrapping_sub(at) >= SETTLE_MS {
                    self.state = State::Clusters;
                }
                Poll::Busy
            }
            State::Clusters if self.next < FILE_CLUSTERS => Poll::Cluster(self.next),
            State::Clusters => {
                ReadBack::disable(bus);
                self.state = State::Done;
                Poll::Done
            }
        }
    }

    /// Build cluster `n` of the file in `out` (bytes past FILE_BYTES = 0). `wait_us` busy-waits; `ready_timeout_us`
    /// bounds one window's 0x64 wait. On a timeout 0x65 = 0 and the shot has failed.
    pub fn fill(&mut self, bus: &mut impl Bus, n: u32, out: &mut Sector, wait_us: impl Fn(u32), ready_timeout_us: u32) -> Result<(), Error> {
        out.fill(0);
        let base = n as usize * SECTOR;
        if n == 0 {
            header(out);
        }
        // File pixels [lo, hi) in this cluster.
        let lo = (base.max(HEADER_BYTES) - HEADER_BYTES) / 2;
        let hi = ((base + SECTOR).min(FILE_BYTES as usize) - HEADER_BYTES) / 2;
        if lo >= hi {
            return Ok(());
        }
        // Their screen rows: the top one is the last file pixel's.
        let first = screen_pixel(hi - 1) / WIDTH * WIDTH;
        let last = screen_pixel(lo);
        let mut window = first;
        while window <= last {
            let start = window.min(PIXELS - WINDOW_PIXELS); // the window stays on the screen
            let scatter = |i: usize, w: u16| {
                let f = screen_pixel(start + i); // bottom-up file pixel of screen pixel start + i (the map is its own inverse)
                if (lo..hi).contains(&f) {
                    let o = HEADER_BYTES + 2 * f - base;
                    out[o..o + 2].copy_from_slice(&w.to_le_bytes());
                }
                true
            };
            if self.readback.window(bus, start, &wait_us, ready_timeout_us, scatter) != Window::Read {
                ReadBack::disable(bus);
                self.state = State::Failed(Error::Timeout(n as u8));
                return Err(Error::Timeout(n as u8));
            }
            window = start + WINDOW_PIXELS;
        }
        Ok(())
    }
}
