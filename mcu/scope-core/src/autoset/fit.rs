//! The smallest range that holds a signal.

use super::{Autoset, TARGET_DIV};
use crate::channel::ChannelId;
use crate::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};

/// Signal + offset room in divisions: POS_SPAN (3 div) of position + 4 div of half screen.
const OFFSET_ROOM_DIV: u64 = (POS_SPAN / PX_PER_DIV) as u64 + 4;

/// Whether a signal of `vpp_uv` around a mean of `mean_uv` (absolute, from GND) fits range `r`: at
/// most TARGET_DIV divisions tall and its far edge within OFFSET_ROOM_DIV of GND (centred by the
/// position, still on screen).
pub fn fits(vpp_uv: u64, mean_uv: u64, r: u8) -> bool {
    let vdiv = u64::from(vdiv_uv(r));
    vpp_uv <= TARGET_DIV * vdiv && mean_uv + vpp_uv / 2 <= OFFSET_ROOM_DIV * vdiv
}

/// Smallest range that `fits` (RANGE_MAX if none).
pub(crate) fn fit_range(vpp_uv: u64, mean_uv: u64) -> u8 {
    (RANGE_MIN..=RANGE_MAX).find(|&r| fits(vpp_uv, mean_uv, r)).unwrap_or(RANGE_MAX)
}

impl Autoset {
    /// The range for a signal of channel `ch` that its record at `range` shows `vpp_uv` tall around
    /// `mean_uv`: the smallest that fits, but none that a record of its own showed too small. At
    /// the limit of `fits` the record of the next range, with fewer codes, can say that it fits.
    /// One that clips tells no height.
    pub(super) fn fit_from(
        &mut self,
        ch: ChannelId,
        range: u8,
        clipped: bool,
        vpp_uv: u64,
        mean_uv: u64,
    ) -> u8 {
        let least = &mut self.least_range[ch.index()];
        if !(clipped || fits(vpp_uv, mean_uv, range)) {
            *least = (range + 1).min(RANGE_MAX).max(*least);
        }
        fit_range(vpp_uv, mean_uv).max(*least)
    }
}
