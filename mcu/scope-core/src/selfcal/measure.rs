//! The measure side of a Self-cal step: the sample of one update, the average of a step's updates
//! and the trace line of a step.

use crate::num::div_round;

use super::AVG_UPDATES;

/// Below this peak-to-peak (codes) an input counts as flat: idle noise. An input without a signal
/// shows less at every range from 50 mV/div on.
pub const FLAT_CODES: u8 = 8;

/// A level this close to the rails counts as clipped (signed codes). The measure levels saturate at
/// +119 / -120 (the same on both channels), not at the ADC's -128..127: a limit of 120 would never
/// flag the top rail. 2 codes margin, still above the +-100 px screen edge.
pub const CLIP_CODE: i8 = 117;

/// Measured state of one channel at the current step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Mean in milli-codes relative to screen centre (meas_stream::SignalLevels::mean_milli(0)).
    pub mean_milli_code: i32,
    /// Peak-to-peak in codes (record max - min, meas_stream::SignalLevels::pkpk).
    pub p2p: u8,
    /// Top / base level (signed codes; clipping check).
    pub top: i8,
    pub base: i8,
}

impl Sample {
    /// A level at or beyond CLIP_CODE on either side.
    pub fn clipped(&self) -> bool {
        self.top >= CLIP_CODE || self.base <= -CLIP_CODE
    }
}

impl From<&crate::measure::Update> for Sample {
    fn from(u: &crate::measure::Update) -> Sample {
        let l = &u.levels;
        Sample { mean_milli_code: l.mean_milli(0), p2p: l.pkpk(), top: l.top, base: l.base }
    }
}

/// The measure updates of one step, averaged (the caller feeds only updates taken after
/// `settle_ms`: the first update after a restart still shows the old level). Worst case kept for
/// the signal / rail checks.
#[derive(Clone, Copy, Debug)]
pub struct Acc {
    n: u8,
    sum: [i32; 2],
    p2p: [u8; 2],
    top: [i8; 2],
    base: [i8; 2],
    missing: [bool; 2],
}

impl Default for Acc {
    fn default() -> Self {
        Acc {
            n: 0,
            sum: [0; 2],
            p2p: [0; 2],
            top: [i8::MIN; 2],
            base: [i8::MAX; 2],
            missing: [false; 2],
        }
    }
}

impl Acc {
    pub fn push(&mut self, m: [Option<Sample>; 2]) {
        for (c, s) in m.iter().enumerate() {
            match s {
                None => self.missing[c] = true,
                Some(s) => {
                    self.sum[c] = self.sum[c].saturating_add(s.mean_milli_code);
                    self.p2p[c] = self.p2p[c].max(s.p2p);
                    self.top[c] = self.top[c].max(s.top);
                    self.base[c] = self.base[c].min(s.base);
                }
            }
        }
        self.n = self.n.saturating_add(1);
    }

    /// The updates did not come: the step ends with no result on both channels (`result` = None).
    pub fn give_up(&mut self) {
        self.n = AVG_UPDATES;
        self.missing = [true; 2];
    }

    pub fn full(&self) -> bool {
        self.n >= AVG_UPDATES
    }

    /// The averaged samples (None: a channel had no result in one of the updates, or no update
    /// yet).
    pub fn result(&self) -> [Option<Sample>; 2] {
        [0, 1].map(|c| {
            (self.n > 0 && !self.missing[c]).then(|| Sample {
                mean_milli_code: div_round(i64::from(self.sum[c]), i64::from(self.n)) as i32,
                p2p: self.p2p[c],
                top: self.top[c],
                base: self.base[c],
            })
        })
    }
}

/// Why a step or a run failed; the number is the reason in the console records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A channel had no measure result.
    NoData = 0,
    /// A signal on an input (p2p of FLAT_CODES or more in a point step): the inputs must
    /// be idle.
    Signal = 1,
    /// The level reached the ADC rails.
    Clipped = 2,
    /// The correction left +-half of the range's DAC span.
    Range = 3,
    /// Not within the tolerance after MAX_ITER iterations.
    NoConverge = 4,
    /// The master calibration record is gone (a halves probe or sweep step; the Self-cal itself
    /// stops with `SelfCalNote::NoCalibration`).
    NoMaster = 5,
    /// The acquisition of the next position did not start (a halves probe or sweep step).
    NoAcq = 6,
}

impl Fail {
    /// The reason number in the console records (the host decoder reads it): never renumbered.
    pub const fn wire_code(self) -> u8 {
        self as u8
    }
}

/// One step of a run (console SCAL?): both channels' means and corrections before / after the step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trace {
    pub range: u8,
    pub point: super::Point,
    /// Iterations per channel after the step.
    pub iter: [u8; 2],
    /// Averaged mean (milli-codes) per channel; i32::MIN = no result.
    pub mean_mc: [i32; 2],
    pub before: [i16; 2],
    pub after: [i16; 2],
}
