//! What places the trace of a saved spectrum on the plot: drawn over another view, it shows its
//! tones at frequencies they do not have.

/// The view of a spectrum trace as far as it moves the trace, in the bytes a record stores (little
/// endian): two equal ones give one level at one frequency the same place.
///
/// - byte 0: the level scale is linear (1) or dB (0), never the 0xFF of the empty cluster
/// - byte 1: divisions from 0 Hz to the left edge
/// - bytes 2..4 and 4..8: `Fft::ref_code` and `Fft::gain`
/// - bytes 8..16: frequency per division in uHz
/// - bytes 16..20: `fft_view::lanes_lower`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpectrumView([u8; SpectrumView::BYTES]);

/// The Hz per division as the info line needs it, 4 digits or more: `digits` (little endian: no
/// alignment, `ShownRef` has the size of a time trace's `Info`) x 10^`exp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HzPerDiv {
    pub digits: [u8; 2],
    pub exp: i8,
}

mod cold {
    use super::*;
    use crate::fft::{self, Fft};
    use crate::fft_view;
    use crate::setup::Setup;

    impl SpectrumView {
        /// Bytes of a stored view.
        pub(in crate::refwave) const BYTES: usize = 20;

        /// The view `f` over the setup `s`; `probe` = the probe factors of the channels.
        #[inline(never)]
        #[cfg_attr(target_os = "none", optimize(size))]
        pub fn of(f: &Fft, s: &Setup, probe: [u16; 2]) -> SpectrumView {
            let uhz_per_div = fft::micro_hz_per_div(f, s.acq().derive().rate_milli_sps());
            let [lower1, lower2] = fft_view::lanes_lower(f, s, probe).map(u16::to_le_bytes);
            let ([r0, r1], [g0, g1, g2, g3]) = (f.ref_code.to_le_bytes(), f.gain.to_le_bytes());
            let [h0, h1, h2, h3, h4, h5, h6, h7] = uhz_per_div.to_le_bytes();
            let (linear, first_div) = (u8::from(f.unit.is_linear()), fft::columns(f).first_div());
            let ([a0, a1], [b0, b1]) = (lower1, lower2);
            SpectrumView([
                linear,
                first_div as u8,
                r0,
                r1,
                g0,
                g1,
                g2,
                g3,
                h0,
                h1,
                h2,
                h3,
                h4,
                h5,
                h6,
                h7,
                a0,
                a1,
                b0,
                b1,
            ])
        }

        pub(in crate::refwave) fn stored(&self) -> &[u8; Self::BYTES] {
            &self.0
        }

        /// The view in the stored bytes; None = the record is of a time trace.
        #[inline(always)]
        pub(in crate::refwave) fn of_stored(b: &[u8; Self::BYTES]) -> Option<SpectrumView> {
            (b[0] <= 1).then_some(SpectrumView(*b))
        }

        #[inline(always)] // a part of its one caller, the load
        pub fn hz_per_div(&self) -> HzPerDiv {
            let [.., h0, h1, h2, h3, h4, h5, h6, h7, _, _, _, _] = self.0;
            let mut v = u64::from_le_bytes([h0, h1, h2, h3, h4, h5, h6, h7]);
            let mut exp = -6;
            while v > u64::from(u16::MAX) {
                (v, exp) = (v / 10, exp + 1);
            }
            HzPerDiv { digits: (v as u16).to_le_bytes(), exp }
        }
    }
}
