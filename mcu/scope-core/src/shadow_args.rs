//! The two plain argument types of the console `SHADOW` commands: the console parses them (`console::args`), the app
//! layer's `shadow_loop::LoopRunner` and the fw act on them. No behaviour, only the values.

/// `SHADOW LOOP` mode: off, or on with the FFT shadow when given (no RAW: the loop measures the full compute).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowLoop {
    Off,
    On(Option<ShadowFft>),
}

/// Arguments of `SHADOW FFT` (FFT shadow, take::FftTake + fft::Window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowFft {
    /// false = 8K, true = 16K points.
    pub k16: bool,
    /// false = CH1, true = CH2.
    pub ch2: bool,
    /// 0 = Rect, 1 = Hann, 2 = FlatTop (fft::Window values).
    pub window: u8,
    /// RAW: no compute steps, the record's codes stay in the arena (SHADOWR?).
    pub raw: bool,
}
