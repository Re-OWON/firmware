//! DMM Min / Max / Average hold (own feature): the extremes and the mean of the measuring
//! frames since the start (Return key), restarted by the reset key (Down) and by a change of
//! what is measured (function, input, unit family, REL). The values are kept as signed counts
//! at 4 decimals (`KEY_EXP`) of the smallest unit of their family (Ohm; uV / uA; pF), so a step
//! of the auto range between the units of one family (Ohm -> kOhm) keeps them; `shown` gives
//! them back in the unit of the latest non-overloaded reading (`unit`, `exp`: the unit and the
//! decimals the values are shown in; an overload frame never changes them), or in the next larger
//! unit of the family where the count would not fit the display (`shown`). i64 per extreme and
//! for the sum, so the struct stays small (`Session` is Copy and the SCPI message copies it).

use crate::{Func, Input, Reading, Unit};

/// Decimals of the stored keys: the frame's `exp` is 1..=4, so every count scales up by a power of
/// ten.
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
    /// Unit of the latest joined reading: `shown` gives the values in it where they fit.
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

    /// The unit `shown` prefers (that of the latest joined reading).
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// The decimals `shown` prefers (those of the latest joined reading).
    pub fn exp(&self) -> u8 {
        self.exp
    }

    /// (min, max, average) as they are shown, each in the unit of the latest reading when it fits
    /// the display width (`MAX_COUNT`), else in the next larger unit of the family that fits; None
    /// before the first joined reading. Never a cut count: see `show_key`.
    pub fn shown(&self) -> Option<[StatValue; 3]> {
        if self.n == 0 {
            return None;
        }
        let n = u64::from(self.n);
        let avg = (self.sum.unsigned_abs() + n / 2) / n;
        let avg = i64::try_from(avg).unwrap_or(i64::MAX);
        let avg = if self.sum < 0 { -avg } else { avg };
        Some([self.min, self.max, avg].map(|k| show_key(k, self.unit, self.exp)))
    }
}

/// One shown value: `count` with `exp` decimals in `unit`, negative or not. At most `MAX_COUNT`,
/// so the text is as wide as the widest reading ("-6.5535 MΩ").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatValue {
    pub count: u32,
    pub negative: bool,
    pub exp: u8,
    pub unit: Unit,
}

/// The widest count a shown value has (5 digits: a reading's count is at most 65535).
pub const MAX_COUNT: u32 = 99_999;

/// The key `k` (at `KEY_EXP` decimals of the smallest unit of the family of `latest`) as a shown
/// value. In the unit of the latest reading with its decimals `exp` when the count fits
/// `MAX_COUNT`. Otherwise in the next larger unit of the family: 3 decimals, or 2 when the value is
/// 100 or more of that unit; a value of 1000 or more goes on to the next unit. In the largest unit
/// of the family the decimals fall (to 1) until the count fits.
fn show_key(k: i64, latest: Unit, exp: u8) -> StatValue {
    let (fam, p0) = family(latest);
    let exp = exp.clamp(1, KEY_EXP);
    let a = k.unsigned_abs();
    let mut p = p0;
    loop {
        let unit = unit_at(fam, p).unwrap_or(latest);
        let top = unit_at(fam, p + 1).is_none();
        let (first, last) = match (p == p0, top) {
            (true, false) => (exp, exp),
            (true, true) => (exp, 1),
            (false, false) => (3, 2),
            (false, true) => (3, 1),
        };
        for d in (last..=first).rev() {
            let div = factor(p) * 10u64.pow(u32::from(KEY_EXP - d));
            let c = (a + div / 2) / div;
            if c <= u64::from(MAX_COUNT) {
                return StatValue { count: c as u32, negative: k < 0, exp: d, unit };
            }
        }
        if top {
            return StatValue { count: MAX_COUNT, negative: k < 0, exp: 1, unit };
        }
        p += 1;
    }
}

/// The unit of family `fam` at power `p` of 1000 over its smallest unit; None above the largest.
fn unit_at(fam: u8, p: u8) -> Option<Unit> {
    let units: &[Unit] = match fam {
        1 => &[Unit::Ohm, Unit::KOhm, Unit::MOhm],
        2 => &[Unit::MicroA, Unit::MilliA, Unit::A],
        3 => &[Unit::PicoF, Unit::NanoF, Unit::MicroF, Unit::MilliF],
        4 => &[Unit::MicroV, Unit::MilliV, Unit::V],
        _ => &[Unit::None],
    };
    units.get(usize::from(p)).copied()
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

/// The key (at `KEY_EXP` decimals of the smallest unit of its family) of a shown value, for tests.
#[cfg(test)]
pub(crate) fn key_of(v: &StatValue) -> (u8, i64) {
    let (fam, p) = family(v.unit);
    let k = i64::from(v.count) * 10i64.pow(u32::from(KEY_EXP - v.exp)) * factor(p) as i64;
    (fam, if v.negative { -k } else { k })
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
