//! DMM Min / Max / Average hold (own feature): the extremes and the mean of the measuring
//! frames since the start (Return key), restarted by the reset key (Down) and by a change of
//! what is measured (function, input, unit family, REL). The values are kept as signed counts
//! at 4 decimals (`KEY_EXP`) of the smallest unit of their family (Ohm; uV / uA; pF), so a step
//! of the auto range between the units of one family (Ohm -> kOhm) keeps them; `values` gives
//! them back in the unit of the latest non-overloaded reading (`unit`, `exp`: the unit and the
//! decimals the values are shown in; an overload frame never changes them). i64 per extreme and
//! for the sum, so the struct stays small (`Session` is Copy and the SCPI message copies it).

use crate::{Func, Input, Reading, Unit};

/// Decimals of the stored keys: the frame's `exp` is 1..=4, so every count scales up by a power of ten.
pub const KEY_EXP: u8 = 4;

/// What the stored values belong to: a change restarts the statistics (different quantity or
/// unit family). A range step inside one unit does not (the key scale takes care), nor does a
/// step to another unit of the family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sig {
    func: Option<Func>,
    input: Option<Input>,
    family: u8,
    rel: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Collecting (and drawn).
    pub on: bool,
    /// Readings since the (re)start.
    pub n: u32,
    min: i64,
    max: i64,
    sum: i64,
    sig: Option<Sig>,
    /// Unit of the latest joined reading: `values` gives the keys in it.
    unit: Unit,
    /// Decimals (1..=4) of the latest joined reading: the values are shown with them.
    exp: u8,
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

impl Stats {
    pub const fn new() -> Self {
        Stats { on: false, n: 0, min: 0, max: 0, sum: 0, sig: None, unit: Unit::None, exp: KEY_EXP }
    }

    /// Return key: off -> on (fresh), on -> off (values dropped).
    pub fn toggle(&mut self) {
        *self = Stats { on: !self.on, ..Stats::new() };
    }

    /// Reset key: the values restart with the next reading.
    pub fn reset(&mut self) {
        *self = Stats { on: self.on, ..Stats::new() };
    }

    /// One frame: a measuring reading of another quantity restarts the statistics (an overload
    /// frame too: the leads are open on the new function); a measuring, not overloaded one joins.
    pub fn add(&mut self, r: &Reading) {
        if !self.on || !r.measuring() {
            return;
        }
        // an overload frame that carries no unit (the chip sets no unit bit) keeps the family
        let fam = match (self.sig, r.unit) {
            (Some(s), Unit::None) if r.overload() => s.family,
            _ => family(r.unit).0,
        };
        let sig = Some(Sig { func: r.func, input: r.input, family: fam, rel: r.rel });
        if self.sig != sig {
            self.reset();
            self.sig = sig;
        }
        if r.overload() {
            return;
        }
        self.unit = r.unit;
        self.exp = r.exp.clamp(1, KEY_EXP);
        let k = key(r);
        if self.n == 0 {
            self.min = k;
            self.max = k;
        } else {
            self.min = self.min.min(k);
            self.max = self.max.max(k);
        }
        self.sum = self.sum.saturating_add(k);
        self.n = self.n.saturating_add(1);
    }

    /// The unit `values` are in (that of the latest joined reading).
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// The decimals the values are shown with (those of the latest joined reading).
    pub fn exp(&self) -> u8 {
        self.exp
    }

    /// (min, max, average) as signed keys at `KEY_EXP` decimals in `unit()`; None before the
    /// first joined reading.
    pub fn values(&self) -> Option<(i32, i32, i32)> {
        if self.n == 0 {
            return None;
        }
        let div = factor(family(self.unit).1);
        Some((
            scaled(self.min, div),
            scaled(self.max, div),
            scaled(self.sum, u64::from(self.n) * div),
        ))
    }
}

/// `k / div` rounded half away from zero, clamped to an i32.
fn scaled(k: i64, div: u64) -> i32 {
    let q = (k.unsigned_abs() + div / 2) / div;
    let q = i32::try_from(q).unwrap_or(i32::MAX);
    if k < 0 { -q } else { q }
}

/// (family, power of 1000 of the unit against the smallest unit of its family).
const fn family(u: Unit) -> (u8, u8) {
    match u {
        Unit::None => (0, 0),
        Unit::Ohm => (1, 0),
        Unit::KOhm => (1, 1),
        Unit::MOhm => (1, 2),
        Unit::MicroA => (2, 0),
        Unit::MilliA => (2, 1),
        Unit::A => (2, 2),
        Unit::PicoF => (3, 0),
        Unit::NanoF => (3, 1),
        Unit::MicroF => (3, 2),
        Unit::MilliF => (3, 3),
        Unit::MicroV => (4, 0),
        Unit::MilliV => (4, 1),
        Unit::V => (4, 2),
    }
}

/// 1000 to the power of `p` (a unit's factor against the smallest of its family).
fn factor(p: u8) -> u64 {
    let mut f = 1;
    for _ in 0..p {
        f *= 1000;
    }
    f
}

/// The reading as a signed count at `KEY_EXP` decimals of the smallest unit of its family
/// (count <= 65535 times 10^3 times 10^9 at most: fits an i64).
fn key(r: &Reading) -> i64 {
    let k = i64::from(i32::from(r.count) * 10i32.pow(u32::from(KEY_EXP - r.exp.clamp(1, KEY_EXP))))
        * factor(family(r.unit).1) as i64;
    if r.negative { -k } else { k }
}

/// A key as (negative, count) at `exp` decimals, rounded half away from zero (the shown reading's decimals).
pub fn at_exp(k: i32, exp: u8) -> (bool, u32) {
    let p = 10u32.pow(u32::from(KEY_EXP - exp.clamp(1, KEY_EXP)));
    let a = k.unsigned_abs();
    (k < 0, (a + p / 2) / p)
}
