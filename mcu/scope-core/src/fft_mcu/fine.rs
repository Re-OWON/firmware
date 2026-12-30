//! The offset of a run's peak from its line (`Peak::fine`) and how far the line is below the tone
//! (`Run::rise`): from the powers of the peak line and of its two neighbours, by the shape of
//! the window's main lobe. The 16K take has its even lines in
//! read 0 and its odd ones in read 1, in one arena: read 0 leaves the powers of its strongest line
//! and of the even lines beside that one (`EvenLines`). Formulas: `docs/developer/45-fft.md`,
//! section "Peak and labels".

use super::bins::{PF_MANT, line_slot, log2_of_parts, slot_get};
use super::{FftSize, LOAD_SHIFT_8K, LOAD_SHIFT_16K_READ1, M, Run, Strongest, level_offset};
use crate::fft::{FINE_PER_LINE, Window};
use crate::num::isqrt;

/// Bits of the mantissa in a `Power` (0.2 % of the power, 0.002 line in the offset).
const MANT: u32 = 9;
/// Added to the exponent of a `Power`: 2 x `Run::exp` + the level offset is at least -28.
const SCALE_BIAS: i32 = 32;
/// Half a line: the peak is the strongest line, so its tone is not further away.
const HALF_LINE: i32 = FINE_PER_LINE as i32 / 2;
/// The amplitude of the peak line in the scale of `Power::amplitude`.
const PEAK_AMPLITUDE: i32 = 1 << 11;

/// The power of one line in one scale for both reads: the upper half of the pseudo-float (7 bits
/// exponent, `MANT` bits mantissa), 0 = none.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Power(u16);

impl Power {
    const NONE: Power = Power(0);

    const fn exponent(self) -> u32 {
        (self.0 >> MANT) as u32
    }

    const fn mantissa(self) -> u32 {
        1 << MANT | (self.0 & ((1 << MANT) - 1)) as u32
    }

    /// The amplitude where that of the line `peak`, not below this one, is `PEAK_AMPLITUDE`.
    fn amplitude(self, peak: Power) -> i32 {
        // the ratio of the powers in Q22: a mantissa has 10 bits
        let mantissas = (self.mantissa() << 22) / peak.mantissa();
        let ratio = mantissas.checked_shr(peak.exponent() - self.exponent()).unwrap_or(0);
        isqrt(u64::from(ratio)) as i32
    }

    /// log2 in Q16.
    fn log2(self) -> i32 {
        log2_of_parts(self.exponent(), self.mantissa() << (30 - MANT))
    }
}

/// The strongest line of 16K read 0 and the powers of the even lines `line` - 2, `line` and
/// `line` + 2.
#[derive(Clone, Copy)]
pub(super) struct EvenLines {
    line: u16,
    powers: [Power; 3],
}

impl EvenLines {
    pub(super) const NONE: EvenLines = EvenLines { line: 0, powers: [Power::NONE; 3] };
}

/// The offset of a tone from its strongest line in 1/`FINE_PER_LINE` line and the power codes the
/// line is below the tone; `powers` = those of the line below, the line and the line above.
fn offset(win: Window, [below, at, above]: [Power; 3]) -> (i32, u8) {
    if below == Power::NONE || above == Power::NONE {
        return (0, 0);
    }
    if win == Window::FlatTop {
        // 145 / 64 for each power code (2^10 of the Q16 logarithm)
        let q16 = (above.log2() - below.log2()) * 145;
        // its lobe is flat: the line has the level of the tone
        return (((q16 + (1 << 15)) >> 16).clamp(-HALF_LINE, HALF_LINE), 0);
    }
    // a neighbour above the peak is a tone outside the shown span, or half a line away
    let [near, far] = [below.max(above), below.min(above)].map(|power| power.min(at).amplitude(at));
    // The offset by each neighbour. They agree for one tone; a second tone close by moves them
    // apart, and the smaller one keeps the level from rising by a tone that is not there.
    let hann = win == Window::Hann;
    let by = |amplitude: i32| {
        let part = if hann { 2 * amplitude - PEAK_AMPLITUDE } else { amplitude };
        let sum = (PEAK_AMPLITUDE + amplitude).max(1);
        (part * FINE_PER_LINE as i32 + sum / 2).div_euclid(sum)
    };
    let away = by(near).max(0);
    let least = away.min(-by(if hann { far } else { -far })).max(0);
    // the lobe falls by offset^2 x 5.6 dB (Hann) or 15.4 dB (Rect), within 0.08 dB
    let rise = (least * least * if hann { 30 } else { 82 } + (1 << 11)) >> 12;
    (if above > below { away } else { -away }, rise as u8) // at most 82
}

impl Run {
    /// The power of line `line` of the take, which the read in `arena` holds.
    fn power(&self, line: usize, arena: &[[i16; 2]; M]) -> Power {
        // its output k, whether that is a mirrored one (`Run::post`), the scale of its read
        let (k, flip, shift) = match (self.size, line % 4) {
            (FftSize::K8, _) => (line, 0, LOAD_SHIFT_8K),
            (FftSize::K16, 1) => (line / 4, 0, LOAD_SHIFT_16K_READ1),
            (FftSize::K16, 3) => (line / 4, M - 1, LOAD_SHIFT_16K_READ1),
            (FftSize::K16, _) => (line / 2, 0, LOAD_SHIFT_8K),
        };
        // the line at half the sample rate has no slot
        let e = if k < M { slot_get(&arena[line_slot(k) ^ flip]) } else { 0 };
        if e == 0 {
            return Power::NONE;
        }
        let octaves = 2 * i32::from(self.exp) + level_offset(shift) + SCALE_BIAS;
        Power((e.wrapping_add_signed(octaves << PF_MANT) >> 16) as u16)
    }

    /// After the fold of read `read`: the offset and rise of the run's peak, for 16K read 0 the
    /// even lines kept for it. None of them (0) where the lobe is not the window's (a padded
    /// record, merged lines), beside the DC lobe, and with 16K for a peak that is not beside
    /// the strongest even line.
    #[inline(never)] // once per read: size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn refine_peak(&mut self, read: u8, arena: &[[i16; 2]; M]) {
        let Some(peak) = self.peak else { return };
        let two_reads = self.size == FftSize::K16;
        let first_of_two = two_reads && read == 0;
        // a line of the 8K take is two of the 16K view
        let line = usize::from(peak.bin) >> u8::from(self.half_bins());
        let even_line = usize::from(self.even.line);
        if !first_of_two
            && (peak.bin <= u16::from(self.dc_lobe())
                || self.fold_shift() > 0
                || self.samples < FftSize::K8.n()
                || two_reads && line.abs_diff(even_line) > 1)
        {
            return;
        }
        // read 0 holds the even lines only
        let step = if first_of_two { 2 } else { 1 };
        let powers = [line - step, line, line + step].map(|l| {
            if two_reads && !first_of_two && l % 2 == 0 {
                self.even.powers[(l + 2 - even_line) / 2]
            } else {
                self.power(l, arena)
            }
        });
        if first_of_two {
            self.even = EvenLines { line: peak.bin, powers };
            return;
        }
        let (fine, rise) = offset(self.win, powers);
        self.rise = rise;
        let fine = (fine << u8::from(self.half_bins())).min(i32::from(i8::MAX)) as i8;
        self.peak = Some(Strongest { fine, ..peak });
    }
}
