//! The ADC-halves match of a Self-cal: the weighted sums of a sweep, its readings and steps, and
//! the setup the halves are measured with.

use crate::acq::Sweep;
use crate::channel::ChannelId;
use crate::fe::{Channel, Coupling, HalfMatch};
use crate::num::div_round;
use crate::start::Setup;

use super::{Fail, HALF_FIRST_IDX, HALF_SPOTS, SWEEP_STEP, sweep_pos};

/// Weight (Q15 format) of the position |pos| = 5 px x index: the part of its period a sine of 62
/// pad codes spends within half a step of that level, (asin((x + h/2) / 62) - asin((x - h/2) / 62))
/// / pi with x, h = the position and the step in pad codes at the gain word 957 (the channels'
/// words differ from it by under 1 %). A test recomputes the table.
pub(super) const HALF_WEIGHTS: [i16; HALF_SPOTS as usize / 2 + 1] =
    [900, 904, 914, 932, 959, 998, 1053, 1131, 1247, 1435, 1803, 3266, 1291];
/// Timebase of the halves steps: 1 us/div, one channel = 250 MSa/s, both halves alternate in the
/// record.
const HALF_TB: u8 = 7;
/// Trigger level (code) of the halves steps: above both alternating levels, so the records are
/// forced ones.
const HALF_TRIG_CODE: i32 = 100;

pub(super) fn sat32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The acquisition the ADC halves are measured with: channel `c` alone at `range` and trace
/// position `pos`, 20 MHz limit off, records forced by the Auto timeout (no level reaches
/// HALF_TRIG_CODE).
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
pub(crate) fn half_setup(c: usize, range: u8, pos: i32) -> Setup {
    let mut s = Setup::default();
    s.ch = [Channel { on: true, coupling: Coupling::Dc, range, pos, invert: false }; 2];
    s.ch[1 - c].on = false;
    s.bw_limit = [false; 2];
    s.sweep = Sweep::Auto;
    s.h_pos_ps = 0;
    s.trig_source = ChannelId::of(c == 1);
    s.trig_level_px = HALF_TRIG_CODE - pos;
    s.tb = HALF_TB;
    s
}

/// A probe run's measured values (`SelfCal::probe_step`), unlimited: the weighted mean of other -
/// own (milli-codes at the pads), the gain word from its slope (1/16384 of the own half,
/// `HalfMatch::ONE`) and the trim (codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfReading {
    pub centre_mc: i32,
    pub gain: i32,
    pub trim: i32,
}

/// Running sums of a halves step over its positions, of the record mean D = (own - other) / 2 in
/// milli-codes.
#[derive(Clone, Copy, Default)]
pub(super) struct HalfSums {
    /// sum(weight x D)
    pub(super) level: i64,
    /// sum(weight x pos x D), pos in pixels
    pub(super) slope: i64,
}

impl HalfSums {
    pub(super) fn add(&mut self, pos: i32, d_mc: i64) {
        let w = half_weight(pos) * d_mc;
        self.level += w;
        self.slope += w * i64::from(pos);
    }

    /// other = k own + b, weighted: b = the mean of other - own = -2 D, trim -b; k - 1 = sum(w x
    /// (other - own)) / sum(w x^2) with x = pos * 1024 / `g` pad codes (`g` = the own half's gain
    /// word); gain 1 / k. None: k not above 0.
    pub(super) fn reading(&self, g: i64) -> Option<HalfReading> {
        let (mut norm, mut square) = (0, 0);
        for i in 0..HALF_SPOTS {
            let pos = sweep_pos(HALF_FIRST_IDX + i);
            norm += half_weight(pos);
            square += half_weight(pos) * i64::from(pos * pos);
        }
        let one = square * 1000 * 1024;
        let k = one - 2 * self.slope * g;
        if k <= 0 {
            return None;
        }
        Some(HalfReading {
            centre_mc: sat32(div_round(-2 * self.level, norm)),
            gain: sat32(div_round(i64::from(HalfMatch::ONE) * one, k)),
            trim: sat32(div_round(2 * self.level, norm * 1000)),
        })
    }
}

pub(super) fn half_weight(pos: i32) -> i64 {
    i64::from(HALF_WEIGHTS[(pos.abs() / SWEEP_STEP) as usize])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Again,
    Done(HalfReading),
    Failed(Fail),
}

/// One position of a sweep (`SelfCal::sweep_step`): the mean of the even and of the odd samples of
/// the record (the ADC halves A and B, sample 0 = A in a forced record) in milli-codes of the pad
/// level, before any gain or trim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SweepPoint {
    pub idx: u8,
    pub even_mc: i32,
    pub odd_mc: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepStep {
    Again,
    /// The position is measured (the sweep stands at the next one) ...
    Point(SweepPoint),
    /// ... or has no usable record: its index and why (the sweep goes on at the next one).
    Failed(u8, Fail),
}
