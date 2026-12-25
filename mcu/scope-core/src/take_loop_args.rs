//! The argument type of the console `SHADOW LOOP`: the console parses it (`console::args`), the app layer's
//! `take_loop::LoopRunner` and the fw act on it. No behaviour, only the values.

use crate::fft::FftRequest;

/// `SHADOW LOOP` mode: off, or on with the run FFT when given (no RAW: the loop measures the full
/// compute).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeLoop {
    Off,
    On(Option<FftRequest>),
}
