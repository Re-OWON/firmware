//! DMM Min / Max / Average hold (own feature): the extremes and the mean of the measuring frames since the
//! start (Return key), restarted by the reset key (Down) and by a change of what is measured (function, input, unit,
//! REL). The values are kept as signed counts at 4 decimals (`KEY_EXP`), one i32 per extreme and an i64 sum, so the
//! struct stays small (`Session` is Copy and the SCPI message copies it).

use crate::{Func, Input, Reading, Unit, Variant};

/// Decimals of the stored keys: the frame's `exp` is 1..=4, so every count scales up by a power of ten.
pub const KEY_EXP: u8 = 4;

/// What the stored values belong to: a change restarts the statistics (different quantity or unit scale).
/// A range step inside one unit does not (the key scale takes care), nor does the automatic range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sig {
    func: Option<Func>,
    input: Option<Input>,
    unit: Unit,
    rel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Collecting (and drawn).
    pub on: bool,
    /// Readings since the (re)start.
    pub n: u32,
    min: i32,
    max: i32,
    sum: i64,
    sig: Option<Sig>,
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

impl Stats {
    pub const fn new() -> Self {
        Stats { on: false, n: 0, min: 0, max: 0, sum: 0, sig: None }
    }

    /// Return key: off -> on (fresh), on -> off (values dropped).
    pub fn toggle(&mut self) {
        *self = Stats { on: !self.on, ..Stats::new() };
    }

    /// Reset key: the values restart with the next reading.
    pub fn reset(&mut self) {
        *self = Stats { on: self.on, ..Stats::new() };
    }

    /// One frame: a measuring, not overloaded reading joins the statistics; another quantity restarts them.
    pub fn add(&mut self, r: &Reading, v: Variant) {
        if !self.on || !r.measuring() || r.overload(v) {
            return;
        }
        let sig = Some(Sig { func: r.func, input: r.input, unit: r.unit, rel: r.rel });
        if self.sig != sig {
            self.reset();
            self.sig = sig;
        }
        let k = key(r);
        if self.n == 0 {
            self.min = k;
            self.max = k;
        } else {
            self.min = self.min.min(k);
            self.max = self.max.max(k);
        }
        self.sum += i64::from(k);
        self.n = self.n.saturating_add(1);
    }

    /// (min, max, average) as signed keys at `KEY_EXP` decimals; None before the first reading.
    pub fn values(&self) -> Option<(i32, i32, i32)> {
        if self.n == 0 {
            return None;
        }
        let n = i64::from(self.n);
        let half = n / 2;
        let avg = if self.sum >= 0 { (self.sum + half) / n } else { (self.sum - half) / n };
        Some((self.min, self.max, avg as i32))
    }
}

/// The reading as a signed count at `KEY_EXP` decimals (count <= 65535 times 10^3 at most: fits an i32).
fn key(r: &Reading) -> i32 {
    let k = i64::from(r.count) * 10i64.pow(u32::from(KEY_EXP - r.exp.clamp(1, KEY_EXP)));
    let k = k as i32;
    if r.negative { -k } else { k }
}

/// A key as (negative, count) at `exp` decimals, rounded half away from zero (the shown reading's decimals).
pub fn at_exp(k: i32, exp: u8) -> (bool, u64) {
    let p = 10u64.pow(u32::from(KEY_EXP - exp.clamp(1, KEY_EXP)));
    let a = u64::from(k.unsigned_abs());
    (k < 0, (a + p / 2) / p)
}
