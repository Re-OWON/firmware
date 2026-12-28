//! The usb target of the screenshot: the FPGA read-back of the glass (`crate::glass::readback`)
//! streamed as ASCII lines over the CDC console (console `SCREENSHOT`), no flash write, no
//! full-frame buffer: window by window, each word run-length encoded into a small chunk buffer
//! handed to the caller's sink. The encoder and the capture loop are here (no_std, no allocation);
//! the host decoder and `Collector` are in the crate `dump-collect` (used by mcu/host
//! `uirender --shot`). The line formats (`P`, `SHOT end`, `SHOT abort`) are in README.md.

use crate::Bus;
use crate::glass::lines::{END_MAX, HEX, Out, dec3};
use crate::glass::readback::{SETTLE_MS, WINDOW_PIXELS, WINDOWS, Waiter, Window, read_window};
use crate::glass::{HEIGHT, WIDTH};

mod cold;

/// Bytes the encoder collects before it calls the sink (one CDC packet).
pub const CHUNK: usize = 64;
/// Longest run of one pair.
const RUN_MAX: u16 = 0xff;
/// Digits of one pair.
pub const PAIR: usize = 6;

/// Why a stream ended without its end line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abort {
    /// The host took no bytes (the sink returned false).
    Host,
    /// 0x64 stayed 0 for READY_TIMEOUT_US.
    Ready,
}

impl Abort {
    /// Its word in the abort line.
    pub fn name(self) -> &'static [u8] {
        match self {
            Abort::Host => b"host",
            Abort::Ready => b"ready",
        }
    }
}

/// Run-length encoder of the P lines: pixels in screen order (row-major, top row first) in, chunks
/// out.
pub struct Encoder {
    x: usize,
    y: usize,
    colour: u16,
    run: u16,
    sum: u32,
    buf: [u8; CHUNK],
    len: usize,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub const fn new() -> Self {
        Encoder { x: 0, y: 0, colour: 0, run: 0, sum: 0, buf: [0; CHUNK], len: 0 }
    }

    /// The P row being encoded (HEIGHT after the last one).
    pub fn row(&self) -> usize {
        self.y
    }

    /// The sum of the P payload digits so far.
    pub fn sum(&self) -> u32 {
        self.sum
    }

    /// The next pixel (RGB565); false = the sink gave up.
    pub fn pixel(&mut self, colour: u16, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        if self.x == 0 {
            let mut p = *b"P yyy ";
            dec3(&mut p[2..5], self.y);
            if !self.put(&p, sink) {
                return false;
            }
        }
        if self.run > 0 && (colour != self.colour || self.run == RUN_MAX) && !self.pair(sink) {
            return false;
        }
        self.colour = colour;
        self.run += 1;
        self.x += 1;
        if self.x == WIDTH {
            if !(self.pair(sink) && self.put(b"\r\n", sink)) {
                return false;
            }
            self.x = 0;
            self.y += 1;
        }
        true
    }

    /// The end line (rows sent, sum), then the rest of the bytes to `sink`.
    pub fn end(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let mut b = [0u8; END_MAX];
        let n = end_line(&End { rows: self.y as u32, sum: self.sum }, &mut b);
        // the line buffer is longer than a chunk
        b[..n].chunks(CHUNK).all(|part| self.put(part, sink)) && self.flush(sink)
    }
}

/// The end line's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub rows: u32,
    pub sum: u32,
}

/// Format the end line into `out`; returns its length.
pub fn end_line(end: &End, out: &mut [u8; END_MAX]) -> usize {
    let mut o = Out::new(out);
    o.end_start(b"SHOT", end.rows, end.sum);
    o.finish()
}

/// Where the usb stream goes (fw: the CDC console writer); one kick per window.
pub trait Port: Waiter {
    /// Send `bytes` (all of them); false = the host took no bytes for too long (the stream ends).
    fn send(&mut self, bytes: &[u8]) -> bool;
}

/// The usb screenshot: SETTLE_MS, the 40 windows encoded straight into `port` (a kick per window),
/// the end line. Err = (the P row in flight, why); the caller sends the abort line
/// (`lines::CutDump`).
pub fn capture(bus: &mut impl Bus, port: &mut dyn Port) -> Result<(), (usize, Abort)> {
    port.kick();
    port.wait_us(SETTLE_MS * 1000);
    let mut enc = Encoder::new();
    for window in 0..WINDOWS {
        port.kick();
        let read = read_window(bus, window * WINDOW_PIXELS, port, |port, _, w| {
            enc.pixel(w, &mut |b: &[u8]| port.send(b))
        });
        match read {
            Window::Read => {}
            Window::Timeout => return Err((enc.row(), Abort::Ready)),
            Window::Stopped => return Err((enc.row(), Abort::Host)),
        }
    }
    let sink = &mut |b: &[u8]| port.send(b);
    if !enc.end(sink) {
        return Err((HEIGHT, Abort::Host));
    }
    Ok(())
}
