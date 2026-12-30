//! The mean of a record comes off its spectrum: a constant under the window has the lines 0..=4 at
//! most (`mean_shares`).

use super::bins::{PF_MANT, line_slot, pair_point, pf_enc_point, slot_put};
use super::stages::{FRAC, GROUP};
use super::window::FLATTOP_Q16;
use super::{FftSize, LOAD_SHIFT_8K, LOAD_SHIFT_16K_READ1, M, Run};
use crate::fft::Window;

/// -W[k] / W[0] in Q16 of a window's own spectrum W, k = 0 to its last line: the share of the line
/// at 0 Hz that takes the mean of a record off line k. The weights a0 - a1 cos + a2 cos 2 - ...
/// have W[0] = N a0 and W[k] = (-1)^k N a_k / 2.
pub(super) fn mean_shares(win: Window) -> &'static [i32] {
    match win {
        Window::Rect => &MEAN_SHARE_FLATTOP[..1],
        Window::Hann => &[-65536, 32768],
        Window::FlatTop => &MEAN_SHARE_FLATTOP,
    }
}

pub(super) static MEAN_SHARE_FLATTOP: [i32; 5] = {
    let a = FLATTOP_Q16;
    let half = a[0] / 2;
    [
        -65536,
        (((a[1] << 15) + half) / a[0]) as i32,
        -(((a[2] << 15) + half) / a[0]) as i32,
        (((a[3] << 15) + half) / a[0]) as i32,
        -(((a[4] << 15) + half) / a[0]) as i32,
    ]
};

impl Run {
    /// The mean of the record comes off the lines 0..=4, so that the position of a trace is not in
    /// its spectrum. `g`, `gc` = the rows of the outputs `r` and M - `r` of the read (`pass2_pair`).
    /// A constant under the window has these lines only and line 0 is its size (`mean_shares`); all
    /// are real, so that a mirrored output takes the same share. Not for a record in half the take
    /// or less: its window is cut, `pad_short` has taken its mean in whole codes.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn less_mean(
        &mut self,
        r: usize,
        g: &[[i32; 2]; GROUP],
        gc: &[[i32; 2]; GROUP],
        real: bool,
        arena: &mut [[i16; 2]; M],
    ) {
        if self.size == FftSize::K8 && self.samples <= FftSize::K8.n() / 2 {
            return;
        }
        let (z, zm) = (g[0], if r == 0 { g[0] } else { gc[GROUP - 1] });
        // the line, its output, its point, and the bits its read is coarser than that of line 0
        let (line, output, point, coarser) = match (real, r) {
            (true, _) => (r << u8::from(self.size == FftSize::K16), r, pair_point(z, zm, r), 0),
            (false, 0) => (1, 0, z, LOAD_SHIFT_16K_READ1 - LOAD_SHIFT_8K),
            (false, 1) => (3, M - 1, zm, LOAD_SHIFT_16K_READ1 - LOAD_SHIFT_8K),
            (false, _) => return,
        };
        let Some(&share) = mean_shares(self.win).get(line) else { return };
        // both reads at the block exponent 0, the largest there is (kmax <= 2 FRAC): a level of
        // -130 dBFS is still whole steps
        let down = (-self.exp).clamp(0, 2 * FRAC as i16) as u32;
        let [re, im] = point.map(|v| v >> down);
        if line == 0 {
            self.line0 = re;
        }
        let of_mean = (i64::from(self.line0) * i64::from(share)) >> (16 + coarser);
        let e = pf_enc_point([re + of_mean as i32, im]);
        // back in the power scale of the read's other slots
        let e = if e == 0 { 0 } else { e + (2 * down << PF_MANT) };
        slot_put(&mut arena[line_slot(output)], e);
    }
}
