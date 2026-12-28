//! The smallest range that holds a signal.

use super::{Autoset, TARGET_DIV};
use crate::channel::ChannelId;
use crate::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};

/// Signal + offset room in divisions: POS_SPAN (3 div) of position + 4 div of half screen.
const OFFSET_ROOM_DIV: u64 = (POS_SPAN / PX_PER_DIV) as u64 + 4;

/// How much taller than it is a record can show a signal, in percent: the gain error of a range.
const GAIN_ERROR_PERCENT: u64 = 2;
/// And in codes: the peak-to-peak noise from 50 mV/div on. The taller noise of the ranges below
/// counts as height.
const NOISE_CODES: u64 = 4;

/// Whether a signal of `vpp_uv` around a mean of `mean_uv` (absolute, from GND) fits range `r`: at
/// most TARGET_DIV divisions tall and its far edge within OFFSET_ROOM_DIV of GND (centred by the
/// position, still on screen).
pub fn fits(vpp_uv: u64, mean_uv: u64, r: u8) -> bool {
    fits_with(0, vpp_uv, mean_uv, r)
}

/// `fits`, up to `error_uv` taller.
fn fits_with(error_uv: u64, vpp_uv: u64, mean_uv: u64, r: u8) -> bool {
    let vdiv = u64::from(vdiv_uv(r));
    vpp_uv <= TARGET_DIV * vdiv + error_uv && mean_uv + vpp_uv / 2 <= OFFSET_ROOM_DIV * vdiv
}

/// What a record at `range` can add to the height of a signal that fits `r`. The noise is more uV
/// at a larger range than at `r`; that counts from the next one only: from further away the few
/// codes of a signal would often lead to a range too small.
fn error_uv(range: u8, r: u8) -> u64 {
    let noise_range = if range == r + 1 { range } else { r };
    TARGET_DIV * u64::from(vdiv_uv(r)) * GAIN_ERROR_PERCENT / 100
        + NOISE_CODES * u64::from(vdiv_uv(noise_range)) / PX_PER_DIV as u64
}

/// Smallest range that `fits` (RANGE_MAX if none).
pub(crate) fn fit_range(vpp_uv: u64, mean_uv: u64) -> u8 {
    (RANGE_MIN..=RANGE_MAX).find(|&r| fits(vpp_uv, mean_uv, r)).unwrap_or(RANGE_MAX)
}

impl Autoset {
    /// The range for a signal of channel `ch` that its record at `range` shows `vpp_uv` tall around
    /// `mean_uv`: the smallest that fits, but none that a record of its own showed too small. At
    /// the limit of `fits` the record of the next range, with fewer codes, can say that it fits.
    /// One that clips tells no height. A signal alone may be taller by the errors of the record,
    /// 131 of the 200 codes of the screen; beside another one that height is needed for both.
    pub(super) fn fit_from(
        &mut self,
        ch: ChannelId,
        range: u8,
        clipped: bool,
        vpp_uv: u64,
        mean_uv: u64,
    ) -> u8 {
        let alone = !self.levels[ch.other().index()].is_some_and(|l| l.signal);
        let fits = |r| fits_with(if alone { error_uv(range, r) } else { 0 }, vpp_uv, mean_uv, r);
        let least = &mut self.least_range[ch.index()];
        if !(clipped || fits(range)) {
            *least = (range + 1).min(RANGE_MAX).max(*least);
        }
        (RANGE_MIN..=RANGE_MAX).find(|&r| fits(r)).unwrap_or(RANGE_MAX).max(*least)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 Vpp alone, as the scope reads it with its noise, is shown 5 divisions tall at 200 mV/div,
    /// not 2 at 500. A record there of more than 131 codes keeps it out of that range.
    #[test]
    fn a_signal_of_5_divisions_alone_takes_the_lower_range() {
        let range = |uv| (RANGE_MIN..=RANGE_MAX).find(|&r| vdiv_uv(r) == uv).unwrap();
        let [low, high] = [200_000, 500_000].map(range);
        let fit = |a: &mut Autoset, r, codes| {
            let vpp_uv = codes * u64::from(vdiv_uv(r)) / PX_PER_DIV as u64;
            a.fit_from(ChannelId::Ch1, r, false, vpp_uv, 0)
        };
        for (codes_high, codes_low) in [(50, 126), (53, 128), (54, 131)] {
            let mut a = Autoset::new();
            assert_eq!(fit(&mut a, high, codes_high), low, "{codes_high} codes");
            assert_eq!(fit(&mut a, low, codes_low), low, "{codes_low} codes");
        }
        let mut a = Autoset::new();
        assert_eq!([fit(&mut a, low, 132), fit(&mut a, high, 53)], [high; 2]);
    }
}
