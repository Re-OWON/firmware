//! The levels a channel shows from pass to pass: how a signal too slow for the FPGA counter is told
//! from a rail.

use super::{ChMeas, FLAT_CODES, SMALL_LOOK_RANGE};
use crate::acq::Hyst;
use crate::fe::{POS_SPAN, PX_PER_DIV, vdiv_uv};
use core::num::NonZeroU8;

/// The levels a channel showed in records without a period, from GND. A signal slower than
/// the FPGA counter measures is flat in a short record, but at another level in the next one; an
/// open or a grounded input and a rail stay where they are. So does a signal with a period as long
/// as a pass (about 1 s), until one pass waits longer (`UNEVEN_MS`). A record that clips shows
/// the clip level, which is only a bound of its signal: on the clipped side that is the level
/// (a rail that clips at one range and not at the next does not move), the other side of a flat
/// record is unknown (`NO_LO`, `NO_HI`).
/// Or the ends of a signal in the last record that showed its period (`signal`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Levels {
    /// Lowest and highest level in 1/100 codes, each of the range it was measured at.
    lo_centi_code: i16,
    hi_centi_code: i16,
    lo_range: u8,
    hi_range: u8,
    /// The smallest range measured at without a clip; `NonZeroU8::MAX` = none.
    pub(super) clean_range: NonZeroU8,
    pub(super) signal: bool,
}

/// How far (codes) the mean of a constant level may be off (`offset_uv` adds the half code that a
/// record without noise rounds by), each range with its own offset: beyond
/// the band self-cal ends in (`selfcal::tolerance_mc`). A larger offset makes an open input look
/// like a slow signal, which costs AUTO a pass at `TB_SLOW`.
/// HYPOTHESIS: an open input stays within this at every range; its means read at each range after
/// a self-cal would prove it.
pub(super) const MEAN_CODES: i64 = 2;
/// Peak-to-peak from where on the FPGA counter gives the period of anything faster than a slow
/// signal, such as the hum of an open input: a record this tall without one is a part of it.
pub(super) const COUNTED_CODES: i32 = 16;
/// Below this peak-to-peak a record may show only a part of a slower signal, and the noise on it
/// (up to `COUNTED_CODES`) as a period: one far shorter than the counter's is noise. In a taller
/// record that swings (`ch_meas`) it is that of a signal in bursts, which the counter averages over
/// the gaps.
pub(super) const NOISY_CODES: u8 = 2 * COUNTED_CODES as u8;
/// The levels move when they are this far apart (codes of the smaller range of the two) beyond
/// `offset_uv` on both sides: at one range that is `COUNTED_CODES`, and no period was counted.
const MOVE_CODES: i64 = COUNTED_CODES as i64 - 2 * MEAN_CODES - 1;
/// The lowest / highest level of a flat record that clipped on the other side: none. Never scaled
/// by a range: at 10 mV/div `i16::MAX` is 131 mV, below the level of a later record.
const NO_LO: i16 = i16::MAX;
const NO_HI: i16 = i16::MIN;

impl Levels {
    /// The levels of the record `cm` measured at `range` with the GND marker at `pos`, which clips
    /// at `limit`.
    pub(super) fn of(cm: &ChMeas, range: u8, pos: i32, limit: i8) -> Levels {
        let (top, base) = (cm.level.top >= limit, cm.level.base <= -limit);
        let clean_range = NonZeroU8::new(range).filter(|_| !(top || base));
        let ends = Levels {
            clean_range: clean_range.unwrap_or(NonZeroU8::MAX),
            signal: false,
            ..Levels::of_signal(cm, range, pos)
        };
        if i32::from(cm.level.p2p) >= COUNTED_CODES {
            return ends;
        }
        let mean = (cm.level.mean_milli_code / 10).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        Levels {
            lo_centi_code: if top { NO_LO } else { mean as i16 },
            hi_centi_code: if base { NO_HI } else { mean as i16 },
            ..ends
        }
    }

    /// The lowest and the highest point, noise included, of the signal in the record `cm`, which
    /// does not clip, measured at `range` with the GND marker at `pos`.
    pub(super) fn of_signal(cm: &ChMeas, range: u8, pos: i32) -> Levels {
        let lo = i32::from(cm.min) - pos;
        // 100 times the most codes from GND, 128 + `POS_SPAN`, fit
        let centi_code = |code: i32| (100 * code) as i16;
        Levels {
            lo_centi_code: centi_code(lo),
            hi_centi_code: centi_code(lo + i32::from(cm.level.p2p)),
            lo_range: range,
            hi_range: range,
            clean_range: NonZeroU8::new(range).unwrap_or(NonZeroU8::MAX),
            signal: true,
        }
    }

    /// These levels and those of the record `new`; of two levels the one that is further
    /// out by more than the offset of its range.
    pub(super) fn with(mut self, new: Levels) -> Levels {
        let lo = |l: &Levels| match l.lo_centi_code {
            NO_LO => i64::MAX,
            code => level_uv(code, l.lo_range) + offset_uv(l.lo_range),
        };
        let hi = |l: &Levels| match l.hi_centi_code {
            NO_HI => i64::MIN,
            code => level_uv(code, l.hi_range) - offset_uv(l.hi_range),
        };
        if lo(&new) < lo(&self) {
            (self.lo_centi_code, self.lo_range) = (new.lo_centi_code, new.lo_range);
        }
        if hi(&new) > hi(&self) {
            (self.hi_centi_code, self.hi_range) = (new.hi_centi_code, new.hi_range);
        }
        self.clean_range = self.clean_range.min(new.clean_range);
        self
    }

    /// The lowest and the highest level in uV, both the one the records showed when they showed
    /// no other.
    pub(super) fn ends_uv(&self) -> (i64, i64) {
        let lo = level_uv(self.lo_centi_code, self.lo_range);
        let hi = level_uv(self.hi_centi_code, self.hi_range);
        match (self.lo_centi_code, self.hi_centi_code) {
            (NO_LO, _) => (hi, hi),
            (_, NO_HI) => (lo, lo),
            _ => (lo, hi),
        }
    }

    /// What no level is further from GND than, in uV: one code of its range is added, as a level
    /// is in whole codes.
    pub(super) fn beyond_uv(&self) -> u64 {
        let (lo, hi) = self.ends_uv();
        let far = |uv: i64, range| uv.unsigned_abs() + code_uv(range).unsigned_abs();
        far(lo, self.lo_range).max(far(hi, self.hi_range))
    }

    pub(super) fn mid_uv(&self) -> i64 {
        let (lo, hi) = self.ends_uv();
        lo.midpoint(hi)
    }

    /// The larger one of the ranges they were measured at.
    pub(super) fn coarsest_range(&self) -> u8 {
        self.lo_range.max(self.hi_range)
    }

    /// Their height in uV, at least that of their last record `cm`, measured at `range`: when it is
    /// low, only its mean counts as a level.
    pub(super) fn vpp_uv(&self, cm: &ChMeas, range: u8) -> u64 {
        let (lo, hi) = self.ends_uv();
        hi.abs_diff(lo).max(u64::from(cm.level.p2p) * code_uv(range).unsigned_abs())
    }

    /// Position (px of the GND marker) that puts their middle at the screen centre at `range`,
    /// clamped to the position span.
    pub(super) fn centre_pos(&self, range: u8) -> i32 {
        let span = i64::from(POS_SPAN);
        (-self.mid_uv() / code_uv(range)).clamp(-span, span) as i32
    }

    /// Level (px from GND) at `range` for a rising edge, which passes the level and before it the
    /// one `hyst` codes below: `mean_px`, the mean of the signal, where that is a quarter of the
    /// height from both ends, which an overshoot moves outwards, and both levels are half of
    /// `hyst` inside, as the noise in the ends is at most as tall as `hyst`. Else the middle of the
    /// levels that are: the mean of a narrow pulse is near one of its ends. A signal too low for
    /// any has the two levels around its middle; `Hyst::of_height` has them around the level.
    pub(super) fn trig_level_px(&self, mean_px: i32, range: u8, bw_limit: bool) -> i32 {
        let (lo, hi) = self.ends_uv();
        let [lo, hi] = [lo, hi].map(|uv| (uv / code_uv(range)) as i32);
        let height = (hi - lo).clamp(0, i32::from(u8::MAX)) as u8;
        let hyst = Hyst::of_height(range, bw_limit, height);
        if hyst.past != 0 {
            return (lo + hi + i32::from(hyst.codes)) / 2 - i32::from(hyst.past);
        }
        let (quarter, hyst) = ((hi - lo) / 4, i32::from(hyst.codes));
        let (lowest, highest) = (lo + quarter.max(hyst + hyst / 2), hi - quarter.max(hyst / 2));
        if (lowest..=highest).contains(&mean_px) { mean_px } else { lowest.midpoint(highest) }
    }

    /// A level `FLAT_CODES` or more beyond zero, which no open or grounded input has. A slow signal
    /// around GND is `COUNTED_CODES` or more away from it half a period later, so its levels move.
    pub(super) fn off_gnd(&self) -> bool {
        let centi_code = 100 * i16::from(FLAT_CODES);
        self.lo_centi_code <= -centi_code || self.hi_centi_code >= centi_code
    }

    /// The levels of a slow signal or a rail, not of an open input: they move, or all are on one
    /// side of GND, one of them `FLAT_CODES` or more. Up to `SMALL_LOOK_RANGE` noise does that too.
    pub(super) fn slow(&self) -> bool {
        let codes = [self.lo_centi_code, self.hi_centi_code].map(|c| i32::from(c) / 100);
        let (lo_uv, hi_uv) = self.ends_uv();
        let one_side = lo_uv > 0 || hi_uv < 0;
        let off_gnd = one_side && codes.iter().any(|c| c.abs() >= i32::from(FLAT_CODES));
        self.lo_range.max(self.hi_range) > SMALL_LOOK_RANGE && (off_gnd || self.move_apart())
    }

    /// The two can be parts of one signal: neither is all above the other by more than the offsets.
    pub(super) fn meet(&self, other: &Levels) -> bool {
        let above = |a: &Levels, b: &Levels| {
            let off_uv = offset_uv(a.lo_range) + offset_uv(b.hi_range);
            a.ends_uv().0 - b.ends_uv().1 > off_uv
        };
        !(above(self, other) || above(other, self))
    }

    /// How far apart the levels are in uV; 0 when the offsets of their ranges explain it.
    pub(super) fn moved_uv(&self) -> i64 {
        let (lo, hi) = self.ends_uv();
        if self.move_apart() { hi - lo } else { 0 }
    }

    /// The levels are further apart than the offsets of their ranges explain.
    pub(super) fn move_apart(&self) -> bool {
        let off_uv = offset_uv(self.lo_range) + offset_uv(self.hi_range);
        let (lo, hi) = self.ends_uv();
        hi - lo - off_uv >= MOVE_CODES * code_uv(self.lo_range.min(self.hi_range))
    }
}

/// A level in 1/100 codes of `range` in uV.
fn level_uv(centi_code: i16, range: u8) -> i64 {
    i64::from(centi_code) * code_uv(range) / 100
}

/// One code at `range` in uV.
pub(super) fn code_uv(range: u8) -> i64 {
    i64::from(vdiv_uv(range)) / i64::from(PX_PER_DIV)
}

/// How far the mean of a constant level at `range` may be off in uV.
fn offset_uv(range: u8) -> i64 {
    (2 * MEAN_CODES + 1) * code_uv(range) / 2
}
