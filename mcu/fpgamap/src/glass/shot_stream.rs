//! The usb target of the screenshot (Screenshot(target usb|flash), as
//! changed): the FPGA read-back of the glass (crate::glass::readback) streamed as ASCII lines over the CDC console (console
//! `SCREENSHOT`), no flash write, no full-frame buffer: window by window, each word run-length encoded into a small
//! chunk buffer handed to the caller's sink. Encoder and the capture loop here (no_std, no allocation), the host decoder + `Collector` in `collect` (feature `host-collect`);
//! host: mcu/host `uirender --shot`.
//!
//! Lines (each ends CR LF; hex digits lower case):
//!   `P <y:3> <pairs>`  screen row y (000..239), x ascending: pairs `cccc` + `rr` without separators = RGB565 colour
//!                      (4 digits) + run length 01..ff (2 digits; a longer run is split); the runs add up to 320
//!   `SHOT end rows 240 sum <u32 hex>`  sum = wrapping sum of every P payload digit value (`line_sum`)
//!   `SHOT abort <row> host|ready`  row = the P row being sent; host = the host took no bytes (fw: 500 ms, 3 s
//!                      summed, as FRAME?), ready = 0x64 stayed 0 (READY_TIMEOUT_US)
//! Other lines in the stream (replies queued before the dump) are not part of it (`Collector` skips them).

use crate::Bus;
use crate::glass::lines::{END_MAX, HEX, Out, dec3};
#[cfg(any(test, feature = "host-collect"))]
mod collect;
use crate::glass::readback::{SETTLE_MS, WINDOW_PIXELS, WINDOWS, Waiter, Window, read_window};
use crate::glass::{HEIGHT, WIDTH};
#[cfg(any(test, feature = "host-collect"))]
pub use collect::*;

/// Bytes the encoder collects before it calls the sink (one CDC packet).
pub const CHUNK: usize = 64;
/// Longest run of one pair.
const RUN_MAX: u16 = 0xff;
/// Digits of one pair.
const PAIR: usize = 6;
/// Length of the `P yyy ` prefix.
#[cfg(any(test, feature = "host-collect"))]
const PREFIX: usize = 6;

/// Why a stream ended without its end line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abort {
    /// The host took no bytes (the sink returned false).
    Host,
    /// 0x64 stayed 0 for READY_TIMEOUT_US.
    Ready,
}

impl Abort {
    pub(crate) fn name(self) -> &'static [u8] {
        match self {
            Abort::Host => b"host",
            Abort::Ready => b"ready",
        }
    }
}

/// Run-length encoder of the P lines: pixels in screen order (row-major, top row first) in, chunks out.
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

    /// Hand the collected bytes to `sink`; false = the sink gave up.
    pub fn flush(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let n = core::mem::take(&mut self.len);
        n == 0 || sink(&self.buf[..n])
    }

    /// `b` = CHUNK bytes at most.
    fn put(&mut self, b: &[u8], sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        if self.len + b.len() > CHUNK && !self.flush(sink) {
            return false;
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        true
    }

    /// The pending run as one pair.
    fn pair(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let v = u32::from(self.colour) << 8 | u32::from(self.run);
        let mut d = [0u8; PAIR];
        for (k, o) in d.iter_mut().enumerate() {
            let nibble = v >> (4 * (PAIR - 1 - k)) & 15;
            self.sum = self.sum.wrapping_add(nibble);
            *o = HEX[nibble as usize];
        }
        self.run = 0;
        self.put(&d, sink)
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

/// The usb screenshot: SETTLE_MS, the 40 windows encoded straight into `port` (a kick per window), the
/// end line. Err = (the P row in flight, why); the caller sends the abort line (`lines::CutDump`).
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
