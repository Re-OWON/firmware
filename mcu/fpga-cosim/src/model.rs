//! The running model: bus accesses, ADC source and time. The library holds one model per process
//! and has no lock, so `Model::open` succeeds once per process and the handle stays on its thread.
use crate::input::{FrontEndRows, InputBoard, Signal};
use crate::library::Library;
use regs::{Burst, Bus, Fifo, Stream};
use std::cell::Cell;
use std::ffi::c_int;
use std::format;
use std::marker::PhantomData;
use std::string::String;
use std::sync::atomic::{AtomicBool, Ordering};
use std::vec::Vec;

/// The environment variable with the path of the model library.
pub const LIBRARY_ENV: &str = "S7TOP_LIB";
/// Longest block of one library call: its count is an `int`.
const BLOCK_WORDS_MAX: usize = 0xFFFF;
/// Pixel clocks of one `lcd_pins`: more than two frames of the display (99000 each), so one whole
/// frame lies in them.
const LCD_CLOCKS: usize = 1 << 18;
/// A pixel clock, rounded up.
const LCD_CLOCK_NS: u64 = 155;

std::thread_local!(static OPEN: Cell<Option<Library>> = const { Cell::new(None) });

/// What the ADC inputs of the model carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdcSource {
    /// The power-up value of the model: a ramp that stands still.
    Ramp,
    /// The generator output on both channels, 256 codes over the DAC range.
    GeneratorLoop,
}

pub struct Model {
    library: Library,
    front_end: FrontEndRows,
    /// The board and the signals at its connectors, once `connect` has set them.
    connected: Option<(InputBoard, [Signal; 2])>,
    /// Not `Send`: the library is used from the thread that opened it.
    _thread: PhantomData<*const ()>,
}

impl Model {
    /// The model of the library `LIBRARY_ENV` names, at time 0 with its registers at their reset
    /// values. An error when the library cannot be used or this process has opened a model already.
    pub fn open(source: AdcSource) -> Result<Model, String> {
        static OPENED: AtomicBool = AtomicBool::new(false);
        let path =
            std::env::var(LIBRARY_ENV).map_err(|e| format!("{LIBRARY_ENV} (the model): {e}"))?;
        if OPENED.swap(true, Ordering::SeqCst) {
            return Err(String::from("one model per process: run each co-simulation test alone"));
        }
        let library = Library::load(&path)?;
        // SAFETY: the first call into the library, once per process.
        unsafe { (library.init)() };
        OPEN.set(Some(library));
        let mut model = Model {
            library,
            front_end: FrontEndRows::default(),
            connected: None,
            _thread: PhantomData,
        };
        model.adc_source(source);
        Ok(model)
    }

    pub fn adc_source(&mut self, source: AdcSource) {
        // SAFETY: the model is open and used by this thread only.
        unsafe { (self.library.adc_src)(c_int::from(source == AdcSource::GeneratorLoop)) };
        self.connected = None;
    }

    /// From now on the ADC inputs carry `signals` (CH1, CH2) through `board`, with the relays, the
    /// gain and the offset DAC as the bus writes since `open` have set them and will set them.
    pub fn connect(&mut self, board: InputBoard, signals: [Signal; 2]) -> Result<(), String> {
        self.connected = Some((board, signals));
        self.follow_front_end()?;
        // SAFETY: as `adc_source`.
        match unsafe { (self.library.adc_src)(2) } {
            0 => Ok(()),
            _ => Err(String::from("this model form has no source in volts")),
        }
    }

    fn follow_front_end(&mut self) -> Result<(), String> {
        let Some((board, signals)) = &self.connected else { return Ok(()) };
        for (k, input) in (0..).zip(self.front_end.inputs(board, signals)?) {
            let (s, noise) = (input.signal, input.noise);
            // SAFETY: as `adc_source`.
            let refused = unsafe {
                (self.library.adc_input)(
                    k,
                    s.shape as c_int,
                    s.volts,
                    s.hz,
                    input.codes_per_volt,
                    input.zero_code,
                ) != 0
                    || (self.library.adc_input_noise)(k, noise.white, noise.slow) != 0
            };
            if refused {
                return Err(format!("ADC input {k}: the model takes no {input:?}"));
            }
        }
        Ok(())
    }

    /// Noise on both ADC inputs, on top of a source of `adc_source`: `sigma` in ADC codes, 0 = none (the power-up
    /// value), a new value every `hold` core clocks (8 ns each). An error for a value or a form of
    /// the model that has no such noise.
    pub fn adc_noise(&mut self, sigma: f64, hold: u16) -> Result<(), String> {
        // SAFETY: as `adc_source`.
        match unsafe { (self.library.adc_noise)(sigma, hold.into()) } {
            0 => Ok(()),
            _ => Err(format!("no ADC noise of {sigma} codes in this model form")),
        }
    }

    /// The pins to the display at each pixel clock of the next 41 ms (simulated time that passes
    /// here): RGB565 in bits 15:0, vsync bit 17, data enable bit 18.
    pub fn lcd_pins(&mut self) -> Vec<u32> {
        let mut pins = std::vec![0u32; LCD_CLOCKS];
        // SAFETY: as `adc_source`; the library writes at most `LCD_CLOCKS` words into `pins` and
        // drops the pointer at the second call, before `pins` moves.
        let taken = unsafe {
            (self.library.lcd_cap)(pins.as_mut_ptr(), LCD_CLOCKS as c_int);
            advance_ns(LCD_CLOCKS as u64 * LCD_CLOCK_NS);
            (self.library.lcd_cap)(std::ptr::null_mut(), 0)
        };
        pins.truncate(taken as usize);
        pins
    }
}

/// The open model of this thread.
fn open_library() -> Library {
    OPEN.get().expect("the clock follows a model only after `Model::open` on the same thread")
}

/// Simulated time since `Model::open`.
pub fn now_ns() -> u64 {
    // SAFETY: the model is open and used by this thread only.
    unsafe { (open_library().time_ns)() as u64 }
}

/// Lets `ns` of simulated time pass.
pub fn advance_ns(ns: u64) {
    // SAFETY: as `now_ns`.
    unsafe { (open_library().advance)(ns as f64) }
}

impl Bus for Model {
    fn write_raw(&mut self, reg: u8, value: u16) {
        // SAFETY: the model is open and used by this thread only.
        unsafe { (self.library.write)(reg.into(), value.into()) }
        if self.front_end.written(reg, value) {
            self.follow_front_end().unwrap_or_else(|e| panic!("{e}"));
        }
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        // SAFETY: as `write_raw`; the library masks the result to 16 bits.
        unsafe { (self.library.read)(reg.into()) as u16 }
    }
    fn push_all(&mut self, row: Stream, words: impl Iterator<Item = u16>) {
        let words: Vec<u16> = words.collect();
        for block in words.chunks(BLOCK_WORDS_MAX) {
            // SAFETY: as `write_raw`; the library reads `block.len()` words.
            unsafe {
                (self.library.write_n)(row.addr().into(), block.as_ptr(), block.len() as c_int);
            }
        }
    }
}

impl Burst for Model {
    type Error = core::convert::Infallible;
    /// `during` runs after the pops: the model has no transfer beside the caller.
    fn read_while<R>(
        &mut self,
        fifo: Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, Self::Error> {
        for block in buf.chunks_mut(BLOCK_WORDS_MAX) {
            let (row, words) = (fifo.dma_source().into(), block.len() as c_int);
            // SAFETY: as `write_raw`; the library writes `block.len()` words.
            unsafe { (self.library.read_n)(row, block.as_mut_ptr(), words) };
        }
        Ok(during())
    }
}
