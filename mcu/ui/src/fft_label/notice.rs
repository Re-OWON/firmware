//! The line of the label in place of the peaks.

use fpgamap::take_run::TooLarge;

/// The body line of a view whose record can have no FFT: what RUN/STOP does about it.
pub const NO_FFT_TEXT: &str = "No FFT: press RUN/STOP";

/// Why the label gives no peaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The shown record can have no FFT (`scope_core::fft::view_lacks_fft`): no spectrum either.
    NoFft,
    /// This signal is cut at the end of its range: the spectrum stays, its peaks are not those of
    /// the signal.
    TooLarge(TooLarge),
}

impl Notice {
    /// Out of line: in one function with the "CH1 " of a `Pk` line the link refuses "CH1 too large"
    /// as a second copy of that constant.
    #[inline(never)]
    pub const fn text(self) -> &'static str {
        match self {
            Notice::NoFft => NO_FFT_TEXT,
            Notice::TooLarge(TooLarge::Ch1) => "CH1 too large",
            Notice::TooLarge(TooLarge::Ch2) => "CH2 too large",
            Notice::TooLarge(TooLarge::Math) => "Math too large",
        }
    }
}
