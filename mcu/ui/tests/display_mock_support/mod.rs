//! Shared helpers of the display_mock integration tests: the register mock of the FPGA overlay +
//! read-back, the picture helpers.
#![allow(dead_code, unused_imports)]
extern crate std;
use fpga_model::{Behaviour, Written};
use fpgamap::Bus as _;
use fpgamap::glass::display::*;
use fpgamap::glass::readback::Waiter;
use fpgamap::glass::shot_compare::*;
use fpgamap::regs::addr::{
    BACKLIGHT, OVERLAY_DATA, OVERLAY_PTR, PALETTE_0, SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_FIFO,
    SHOT_READY, SHOT_STROBE,
};
use std::boxed::Box;
use std::collections::VecDeque;
use std::string::String;
use std::vec::Vec;
use ui::{BAND_WORDS, FRAME_WORDS, Frame, HEIGHT, Image, UI_PALETTE, WIDTH, code_rgb565, screens};
/// Colour the FPGA layers show under the key in the mock composite (not a palette colour).
pub const FPGA_LAYER: u16 = 0x0841;
pub const PIXELS: usize = WIDTH * HEIGHT;

/// The FPGA overlay + read-back behind the register file (module doc): the writes and the register
/// values are the model's log and `written`.
pub struct Screen {
    pub now: u32,
    pub overlay: Vec<u16>,
    pub ovl_ptr: usize,
    pub composite: Vec<u16>,
    pub fill_us: u32,
    pub never_ready: bool,
    /// The FIFO delivers the word of this pixel twice (a duplicated 0x63 word: later pixels shift
    /// by one).
    pub dup_at: Option<usize>,
    pub start: Option<u32>,
    pub filled: bool,
    pub fifo: VecDeque<u16>,
}

/// The register file shared by reference (fpga-model Shared), so tests keep reading it while
/// `&Mock` is lent as the bus and the wait closures advance its time.
pub type Mock = fpga_model::Shared<Screen>;

pub fn mock(frame: &Image) -> Mock {
    let composite = (0..PIXELS)
        .map(|p| code_rgb565(frame.get(p % WIDTH, p / WIDTH)).unwrap_or(FPGA_LAYER))
        .collect();
    Mock::with(Screen {
        now: 0,
        overlay: std::vec![0; FRAME_WORDS],
        ovl_ptr: 0,
        composite,
        fill_us: 40,
        never_ready: false,
        dup_at: None,
        start: None,
        filled: false,
        fifo: VecDeque::new(),
    })
}

impl Screen {
    pub fn wait(&mut self, us: u32) {
        self.now += us;
    }

    pub fn since_start(&self) -> Option<u32> {
        self.start.map(|t| self.now - t)
    }

    /// The scan fills the FIFO once `fill_us` passed (whether or not anyone polls).
    pub fn scan(&mut self, written: &Written) {
        if self.filled || self.never_ready || self.since_start().is_none_or(|t| t < self.fill_us) {
            return;
        }
        let addr =
            (written.or(SHOT_ADDR_LO, 0) as usize) | (written.or(SHOT_ADDR_HI, 0) as usize) << 16;
        self.fifo.clear();
        let mut p = addr;
        while self.fifo.len() < 1920 {
            self.fifo.push_back(self.composite.get(p).copied().unwrap_or(0));
            if Some(p) == self.dup_at && self.fifo.len() < 1920 {
                self.fifo.push_back(self.composite[p]);
            }
            p += 1;
        }
        self.filled = true;
    }
}

impl Behaviour for Screen {
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        self.scan(written);
        match reg {
            SHOT_READY => Some(match self.since_start() {
                None => 1, // no request yet: idle (`shot_ready` of the compositor)
                Some(_) => u16::from(self.filled),
            }),
            SHOT_FIFO => Some(self.fifo.pop_front().unwrap_or(0)),
            _ => None,
        }
    }

    fn write(&mut self, reg: u8, value: u16, _: &Written) {
        match (reg, value) {
            // FPGA compose stage (interface v3): 0x03 = word address of the next 0x01 word, + 1 per
            // word, 19199 -> 0
            (OVERLAY_PTR, p) => self.ovl_ptr = p as usize,
            (OVERLAY_DATA, w) => {
                let p = self.ovl_ptr;
                self.overlay[p] = w;
                self.ovl_ptr = if p == FRAME_WORDS - 1 { 0 } else { p + 1 };
            }
            // a strobe while a request is open is ignored
            (SHOT_STROBE, 1) if self.start.is_none() || self.filled => {
                self.filled = false;
                self.fifo.clear();
                self.start = Some(self.now);
            }
            _ => {}
        }
    }
}

/// The screen drawn band by band into an Image (the render the fw's band sweep corresponds to).
pub fn image(mut draw: impl FnMut(&mut Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    let mut band = Box::new(Frame::new());
    img.render(&mut band, &mut draw);
    img
}

pub fn main_frame() -> Box<Image> {
    image(ui::main_screen::reference)
}

pub fn key_pixels(f: &Image) -> u32 {
    (0..PIXELS).filter(|p| code_rgb565(f.get(p % WIDTH, p / WIDTH)).is_none()).count() as u32
}

/// The composite the FPGA shows once `overlay` is uploaded: each word holds four pixels, lowest
/// nibble first (the order of `Image::words`); the key shows the FPGA layers.
pub fn composite_of_overlay(overlay: &[u16]) -> Vec<u16> {
    overlay
        .iter()
        .flat_map(|&w| (0..4).map(move |k| ui::Code::new(((w >> (4 * k)) & 0xF) as u8)))
        .map(|c| code_rgb565(c).unwrap_or(FPGA_LAYER))
        .collect()
}

/// The mock's clock as the read-back's waiter: a wait advances its time, the kicks are counted.
pub struct MockTime<'a> {
    pub mock: &'a Mock,
    pub kicks: u32,
}

impl<'a> MockTime<'a> {
    pub fn new(mock: &'a Mock) -> Self {
        MockTime { mock, kicks: 0 }
    }
}

impl Waiter for MockTime<'_> {
    fn wait_us(&mut self, us: u32) {
        self.mock.borrow_mut().wait(us);
    }
    fn kick(&mut self) {
        self.kicks += 1;
    }
}

/// Capture compare with the expected overlay redrawn band by band from `draw` (as the firmware
/// does).
pub fn shot(m: &Mock, draw: fn(&mut Frame)) -> (ShotCompare, u32) {
    let mut time = MockTime::new(m);
    let mut band = Box::new(Frame::new());
    let r = capture_compare(&mut { m }, &mut *band, &mut |b| draw(b), &mut time, 0, None);
    (r, time.kicks)
}

/// One usb screenshot over the mock: the bytes the sink took (it takes the first `take` bytes, then
/// refuses), the result, the kicks; chunks never exceed CHUNK.
pub fn stream_shot(
    m: &Mock,
    take: usize,
) -> (Vec<u8>, Result<(), (usize, fpgamap::glass::shot_stream::Abort)>, u32) {
    struct Host<'a> {
        bytes: Vec<u8>,
        take: usize,
        time: MockTime<'a>,
    }
    impl Waiter for Host<'_> {
        fn wait_us(&mut self, us: u32) {
            self.time.wait_us(us);
        }
        fn kick(&mut self) {
            self.time.kick();
        }
    }
    impl fpgamap::glass::shot_stream::Port for Host<'_> {
        fn send(&mut self, b: &[u8]) -> bool {
            assert!(!b.is_empty() && b.len() <= fpgamap::glass::shot_stream::CHUNK);
            if self.bytes.len() + b.len() > self.take {
                return false;
            }
            self.bytes.extend_from_slice(b);
            true
        }
    }
    let mut host = Host { bytes: Vec::new(), take, time: MockTime::new(m) };
    let r = fpgamap::glass::shot_stream::capture(&mut { m }, &mut host);
    (host.bytes, r, host.time.kicks)
}

/// The main screen composed with traces + graticule (fpgamap::glass::compose), as the read-back
/// shows it.
pub fn composed_main() -> Vec<u16> {
    use scope_core::spans::{SPAN_COLS, Span};
    let mut spans = [[scope_core::spans::EMPTY; SPAN_COLS]; 2];
    for c in 0..300 {
        spans[0][c] = Span { top: (c % 90) as i8, bottom: (c % 90) as i8 - 3 };
        spans[1][c] =
            Span { top: (40 - (c % 140) as i32) as i8, bottom: (30 - (c % 140) as i32) as i8 };
    }
    let layers = fpgamap::glass::compose::Layers {
        spans: &spans,
        refs: fpgamap::glass::compose::NO_REFS,
        lane2: None,
    };
    let image = main_frame();
    (0..PIXELS)
        .map(|p| layers.pixel(image.get(p % WIDTH, p / WIDTH).value(), p % WIDTH, p / WIDTH))
        .collect()
}
