//! DMM Min / Max / Average hold (own feature): the extremes and the mean of the measuring frames
//! since the start (Return key), restarted by the reset key (Down) and by a change of what is
//! measured (function, input, unit family, REL). The values are signed counts at 4 decimals
//! (`KEY_EXP`) of the smallest unit of their family (Ohm; uV / uA; pF): an auto range step inside
//! a family keeps them. `shown` gives them in the unit and decimals of the latest non-overloaded
//! reading; in the next larger unit where the count would not fit the display; in a smaller unit
//! where a value that is not zero would show only zeros. i64 each: `Session` is Copy.
//! A voltage or current beyond the range (`beyond_range`) has no value: `Stat::Overload`.

use crate::{Func, Group, Input, Reading, Unit, range_name};

/// Decimals of the stored keys: the frame's `exp` is 1..=4, so every count scales up by a power of
/// ten.
pub const KEY_EXP: u8 = 4;

/// What the stored values belong to: a change restarts the statistics (different quantity or unit
/// family). A range step inside one unit does not (the key scale takes care), nor does a step to
/// another unit of the family.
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
    /// The input was below / above the range since the (re)start: that extreme and the mean are not
    /// known.
    below: bool,
    above: bool,
}

/// One of the three statistics as it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stat {
    /// No reading has joined, or the mean of readings of which one was beyond the range.
    Empty,
    /// The input was beyond the range on this side.
    Overload,
    Value(StatValue),
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

impl Stats {
    pub const fn new() -> Self {
        Stats {
            on: false,
            n: 0,
            min: 0,
            max: 0,
            sum: 0,
            sig: None,
            unit: Unit::None,
            exp: KEY_EXP,
            below: false,
            above: false,
        }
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
    /// A voltage or current beyond the range marks its side.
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
            match beyond_range(r) {
                Some(Side::Below) => self.below = true,
                Some(Side::Above) => self.above = true,
                None => {}
            }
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

    /// (min, max, average) as they are shown: `Overload` for the extreme the input was beyond, and
    /// then no average; before the first joined reading the others are `Empty`.
    pub fn shown(&self) -> [Stat; 3] {
        let [min, max, avg] = self.values().map_or([Stat::Empty; 3], |v| v.map(Stat::Value));
        [
            if self.below { Stat::Overload } else { min },
            if self.above { Stat::Overload } else { max },
            if self.below || self.above { Stat::Empty } else { avg },
        ]
    }

    /// (min, max, average) of the joined readings, each in the unit of the latest reading when it
    /// fits the display width (`MAX_COUNT`), else in the next larger unit of the family that fits.
    /// Never a cut count (`show_key`); a value with only zeros there in a smaller unit
    /// (`show_small_key`).
    /// None before the first joined reading.
    fn values(&self) -> Option<[StatValue; 3]> {
        if self.n == 0 {
            return None;
        }
        let n = u64::from(self.n);
        let avg = (self.sum.unsigned_abs() + n / 2) / n;
        let avg = i64::try_from(avg).unwrap_or(i64::MAX);
        let avg = if self.sum < 0 { -avg } else { avg };
        // the mean of a zero reading that jumps by a digit is less than the meter can tell: it
        // stays 0.000, where a mean of readings that were all above or all below zero is a value
        let tells = self.min > 0 || self.max < 0;
        Some([(self.min, true), (self.max, true), (avg, tells)].map(|(k, tells)| {
            let v = show_key(k, self.unit, self.exp);
            if tells && k != 0 && v.count == 0 { show_small_key(k, self.unit) } else { v }
        }))
    }
}

/// The side of the range on which an input is beyond it.
enum Side {
    Below,
    Above,
}

/// The side on which the voltage or current `r` is beyond the range; None for any other reading. In
/// the other functions an overload means open leads. A range that is about to be left tells nothing
/// of the input: a range of the automatic mode below its last one, or range 0 of the mV / mA input
/// (`Reading::range_kick`).
/// HYPOTHESIS: b4 bit 0 is the sign of a count 0xFFFF too; a recorded DC V frame beyond the range
/// with swapped leads would prove it. A chip that leaves it 0 gives `Above`.
#[inline(never)] // rare, in slow flash: out of the pass (toolchain/flash/hot_pass.py)
fn beyond_range(r: &Reading) -> Option<Side> {
    let func = r.func.filter(|f| matches!(f.group(), Group::Volt | Group::Curr))?;
    let one_range = matches!(r.input, Some(Input::MilliV | Input::MilliA));
    let last = one_range || range_name(func, r.range_index() + 1).is_empty();
    if !r.overload() || r.range_kick() || (r.auto && !last) {
        return None;
    }
    Some(if r.negative && !func.is_ac() { Side::Below } else { Side::Above })
}

/// One shown value: `count` with `exp` decimals in `unit`, negative or not. At most `MAX_COUNT`, so
/// the text is as wide as the widest reading ("-6.5535 MΩ").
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
            let c = count_at(a, p, d);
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

/// The key `k`, too small for the unit `latest`, as a shown value: in the largest unit of the
/// family of which it is at least 1 (else in the smallest), with as many decimals as fit
/// `MAX_COUNT` and no zeros behind the first decimal: 150.0 Ohm under a MOhm reading stays 150.0
/// Ohm, not 0.15 kOhm.
fn show_small_key(k: i64, latest: Unit) -> StatValue {
    let (fam, mut p) = family(latest);
    let a = k.unsigned_abs();
    let one = 10u64.pow(u32::from(KEY_EXP));
    while p > 0 && a < one * factor(p) {
        p -= 1;
    }
    let count = |exp: u8| count_at(a, p, exp);
    let mut exp = KEY_EXP;
    while exp > 1 && (count(exp) > u64::from(MAX_COUNT) || count(exp).is_multiple_of(10)) {
        exp -= 1;
    }
    // under 1000 of the unit: at 1 decimal the count is at most 10000
    let count = count(exp) as u32;
    StatValue { count, negative: k < 0, exp, unit: unit_at(fam, p).unwrap_or(latest) }
}

/// The size `a` of a key as a rounded count with `exp` decimals of the unit at power `p` of 1000
/// over the smallest of its family.
#[inline(never)]
fn count_at(a: u64, p: u8, exp: u8) -> u64 {
    let div = factor(p) * 10u64.pow(u32::from(KEY_EXP - exp));
    (a + div / 2) / div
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

/// The reading as a signed count at `KEY_EXP` decimals of the smallest unit of its family (count <=
/// 65535 times 10^3 times 10^9 at most: fits an i64).
fn key(r: &Reading) -> i64 {
    let k = i64::from(i32::from(r.count) * 10i32.pow(u32::from(KEY_EXP - r.exp.clamp(1, KEY_EXP))))
        * factor(family(r.unit).1) as i64;
    if r.negative { -k } else { k }
}
