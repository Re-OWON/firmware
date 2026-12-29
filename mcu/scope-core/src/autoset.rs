//! The AUTO key: range, position, trigger and timebase from looks at the block extremes and the
//! frequency counter of the FPGA stats block (docs/developer/37-stats.md); no record is judged. The
//! app applies a Setup, waits for the counter and calls `Autoset::step` with what each channel that
//! is on shows, until `Step::Done`. A look changes the channels only: range and position, and the
//! coupling of an AC channel that shows nothing (one look with DC; it stays DC with a find).
//! The second press (`long`) is the same with looks over `ENVELOPE_MS`, for signals too slow
//! for one level block; it has the time of two looks, so a look that shows nothing goes to the
//! smallest range at once and a clipped one to the largest.

use crate::acq::{Slope, Sweep, TrigQual};
use crate::channel::ChannelId;
use crate::fe::{
    Channel, Coupling, POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, RANGES, range_slot, vdiv_uv,
};
use crate::measure::counter_wait_ms;
use crate::setup::Setup;
use crate::timebase::Tb;

/// At least this many periods across the 12 screen divisions.
pub const MIN_PERIODS: u64 = 2;
/// Height (divisions) the range of a channel that is on alone is fitted to.
const ALONE_DIV: i32 = 5;
/// Height (divisions) per channel with both on, and where the middle of each goes (divisions
/// above the screen centre, CH1; below it, CH2).
const BOTH_DIV: i32 = 3;
const BOTH_AT_DIV: i32 = 2;
/// A look up to this height (codes, for `ALONE_DIV`; in proportion for `BOTH_DIV`) needs no larger
/// range: above the height a range is fitted to, so noise does not send a fitted one back up.
const STAY_CODES: i32 = 162;
/// Ranges in a factor 10 of V/div: the step of a look that clips or shows nothing.
const DECADE: u8 = 3;
/// The smallest range (100 mV/div) of the looks with DC at a channel that shows nothing with AC:
/// two decades below the largest, so AUTO finds a rail in time also from there.
const BEHIND_AC_RANGE: u8 = RANGE_MAX - 2 * DECADE;
/// AUTO ends within this time of the key (ms): no look starts that would end later.
pub const DEADLINE_MS: u32 = 5000;
/// Second press: a look is the envelope of the level blocks read in this time (ms) after the Setup
/// is applied, from the end of the counter hold on; the full height from 0.8 Hz.
pub const ENVELOPE_MS: u32 = 2000;
/// The timebase of a height or a voltage without a frequency (roll).
const ROLL_TB: Tb = Tb::Ms100;
/// The extremes of a level block reach this code on a clipped input: measured from 10 mV/div to
/// 1 V/div on both channels, an overdriven input ends at 118 to 122 codes; 3 codes below that, and
/// above the screen edge at 100.
const CLIP_CODE: i8 = 115;
/// Per range from `RANGE_MIN`: below this height (codes) a look shows the noise of the input only.
/// Measured: the tallest of 50 level blocks without a signal, both channels on or one alone, + 3:
/// more hides 2 Vpp at 10 V/div (5 codes and the noise).
const FLOOR_CODES: [u8; RANGES] = [41, 23, 13, 10, 8, 8, 8, 8, 7, 8];

/// What a look shows of one channel: the extremes of a level block (signed codes, 0 = the screen
/// centre, 1 code = 1 px, so GND is at the channel's position) and the counter reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub max: i8,
    pub min: i8,
    pub milli_hz: Option<u64>,
}

/// What AUTO ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// A signal with a frequency: fitted, edge trigger on it, timebase of its period.
    Signal,
    /// A height or a voltage without a frequency: fitted, roll timebase.
    NoFrequency,
    /// Nothing on any channel: the user's Setup.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Apply this Setup, wait for the counter, call `step` again.
    Again(Setup),
    /// Final Setup (apply it; AUTO ends).
    Done(Setup, Found),
}

/// Where a channel's signal goes: its middle `px` above the screen centre, at most `div` tall.
#[derive(Clone, Copy)]
struct Place {
    px: i32,
    div: i32,
}

impl Place {
    /// `both`: CH1 and CH2 are on, so each gets its half of the screen.
    fn of(ch: ChannelId, both: bool) -> Place {
        match (both, ch) {
            (false, _) => Place { px: 0, div: ALONE_DIV },
            (true, ChannelId::Ch1) => Place { px: BOTH_AT_DIV * PX_PER_DIV, div: BOTH_DIV },
            (true, ChannelId::Ch2) => Place { px: -BOTH_AT_DIV * PX_PER_DIV, div: BOTH_DIV },
        }
    }
}

/// What a look makes of one channel.
#[derive(Clone, Copy)]
struct Fit {
    /// Its range, position and coupling from here on.
    ch: Channel,
    /// A height or a voltage is on it.
    found: bool,
    /// `ch` needs a look of its own.
    again: bool,
    /// The counter reading, of a height above the noise floor.
    milli_hz: Option<u64>,
    /// The middle of the extremes above GND at the range of `ch` (px).
    mid_px: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Autoset {
    /// The channels AUTO started from: a channel with nothing on it gets its own back.
    user_ch: [Channel; 2],
    /// Per channel: the smallest range left, one above each range a look showed too small.
    least_range: [u8; 2],
    /// The second press.
    long: bool,
}

impl Autoset {
    /// A new AUTO from the user's Setup and the Setup of its first look. `long`: the second press,
    /// AUTO again after `Found::NoFrequency` or `Found::Nothing`. The looks change the channels
    /// only, so the trigger and the timebase stay the user's until the end.
    pub fn begin(user: &Setup, long: bool) -> (Autoset, Setup) {
        (Autoset { user_ch: user.ch, least_range: [RANGE_MIN; 2], long }, *user)
    }

    /// The time after a Setup is applied whose level blocks make one look, as their envelope
    /// (ms); None = the newest block, once the counter reading counts (`counter_wait_ms`).
    pub fn envelope_ms(&self) -> Option<u32> {
        self.long.then_some(ENVELOPE_MS)
    }

    /// One look at channel `ch` of Setup `s`. Clipped: a decade up at position 0. Below the noise
    /// floor at GND: a decade down; at the smallest range left an AC channel gets its looks with
    /// DC, from `BEHIND_AC_RANGE` on, and else there is nothing. The second press goes all the way
    /// in one step. Below the floor off GND, a DC voltage: the smallest range that has its line on
    /// screen. Else `fit_range` of the height; up to `STAY_CODES` a larger range is not taken. So a
    /// look keeps its range only when no smaller one left fits, and a range left as too small is
    /// not tried again. The position puts the middle at `place`; a new range or coupling needs a
    /// look, a new position none.
    fn look(&mut self, s: &Setup, ch: ChannelId, seen: Seen, place: Place) -> Fit {
        let now = s.ch[ch.index()];
        let vdiv = i64::from(vdiv_uv(now.range));
        let uv = |codes: i32| i64::from(codes) * vdiv / i64::from(PX_PER_DIV);
        let height = i32::from(seen.max) - i32::from(seen.min);
        // codes above GND; rounded the same way at every position
        let mid = (i32::from(seen.max) + i32::from(seen.min) - 2 * now.pos).div_euclid(2);
        let floor =
            FLOOR_CODES.get(range_slot(usize::from(now.range))).map_or(0, |f| i32::from(*f));
        let clipped = seen.max >= CLIP_CODE || seen.min <= -CLIP_CODE;
        let milli_hz = seen.milli_hz.filter(|f| *f != 0 && height >= floor);
        let jump = if self.long { RANGE_MAX } else { DECADE };
        let least = &mut self.least_range[ch.index()];
        let mut fit = Fit { ch: now, found: true, again: false, milli_hz, mid_px: 0 };
        if clipped {
            *least = (now.range + 1).min(RANGE_MAX);
            fit.ch.range = (now.range + jump).min(RANGE_MAX);
            fit.ch.pos = 0;
        } else if height < floor && mid.abs() <= floor {
            fit.found = false;
            if now.range > *least {
                fit.ch.range = now.range.saturating_sub(jump).max(*least);
            } else if now.coupling == Coupling::Ac {
                fit.ch.coupling = Coupling::Dc;
                fit.ch.range = now.range.max(BEHIND_AC_RANGE);
                *least = fit.ch.range;
            }
        } else {
            // a line has no height to hold
            let height = if height < floor { 0 } else { height };
            let shown =
                height * ALONE_DIV / place.div <= STAY_CODES && (place.px - mid).abs() <= POS_SPAN;
            let fitted = fit_range(*least, uv(height), uv(mid), place);
            fit.ch.range = if shown { fitted.min(now.range) } else { fitted };
            if fit.ch.range > now.range {
                *least = now.range + 1;
            }
            fit.mid_px = px_at(uv(mid), fit.ch.range);
            fit.ch.pos = (place.px - fit.mid_px).clamp(-POS_SPAN, POS_SPAN);
        }
        // a clipped look at the largest range still needs the one at position 0
        fit.again = fit.ch.range != now.range
            || fit.ch.coupling != now.coupling
            || (clipped && now.pos != 0);
        fit
    }

    /// One pass: `s` = the Setup that `seen` was taken with (None = channel off or no reading),
    /// `elapsed_ms` = the time since the key. A look that could not end by `DEADLINE_MS` is not
    /// started: AUTO ends with what the last one chose.
    pub fn step(&mut self, s: &Setup, seen: [Option<Seen>; 2], elapsed_ms: u32) -> Step {
        let both = s.ch[0].on && s.ch[1].on;
        let mut n = *s;
        let fits = ChannelId::each(|ch| {
            let seen = seen[ch.index()].filter(|_| s.ch[ch.index()].on)?;
            let fit = self.look(s, ch, seen, Place::of(ch, both));
            n.ch[ch.index()] = fit.ch;
            Some(fit)
        });
        // the next look waits for the counter as a signal of the period of this one needs it
        let period_ms = |s: &Seen| 1_000_000_u64.checked_div(s.milli_hz?);
        let period_ms = seen.iter().flatten().filter_map(period_ms).max();
        let period_ms = period_ms.map_or(0, |p| p.min(u64::from(DEADLINE_MS)) as u32);
        let look_ms = self.envelope_ms().unwrap_or_else(|| counter_wait_ms(period_ms, period_ms));
        if fits.iter().flatten().any(|f| f.again) && elapsed_ms + look_ms <= DEADLINE_MS {
            return Step::Again(n);
        }
        self.done(n, fits, both)
    }

    /// The end: `n` with the channels the looks `fits` chose. Nothing on any channel: the
    /// channels of the user, which makes `n` the user's Setup. Else a channel with nothing on it
    /// gets the user's back, at its place when `both` are on. The trigger: the source of the user
    /// if it has a frequency, else the other channel; a rising edge at the middle of its
    /// extremes, Auto sweep, and the timebase of its period. No frequency: roll.
    fn done(&self, mut n: Setup, fits: [Option<Fit>; 2], both: bool) -> Step {
        let found = |ch: ChannelId| fits[ch.index()].filter(|f| f.found);
        if found(ChannelId::Ch1).or(found(ChannelId::Ch2)).is_none() {
            n.ch = self.user_ch;
            return Step::Done(n, Found::Nothing);
        }
        for ch in [ChannelId::Ch1, ChannelId::Ch2] {
            if found(ch).is_none() {
                n.ch[ch.index()] = self.user_ch[ch.index()];
                if both {
                    n.ch[ch.index()].pos = Place::of(ch, both).px;
                }
            }
        }
        n.sweep = Sweep::Auto;
        let timed = |ch: ChannelId| found(ch).and_then(|f| Some((ch, f.mid_px, f.milli_hz?)));
        let Some((source, mid_px, milli_hz)) =
            timed(n.trig_source).or_else(|| timed(n.trig_source.other()))
        else {
            n.tb = ROLL_TB;
            return Step::Done(n, Found::NoFrequency);
        };
        n.trig_source = source;
        n.trig_level_px = mid_px;
        (n.slope, n.trig_qual, n.trig_ac, n.h_pos_ps) = (Slope::Rising, TrigQual::EDGE, false, 0);
        n.tb = fit_tb(PS_PER_KILO_S / milli_hz);
        Step::Done(n, Found::Signal)
    }
}

/// A period in ps = this / its frequency in mHz.
const PS_PER_KILO_S: u64 = 1_000_000_000_000_000;

/// `uv` above GND in px at `range`.
fn px_at(uv: i64, range: u8) -> i32 {
    (uv * i64::from(PX_PER_DIV) / i64::from(vdiv_uv(range))) as i32
}

/// The smallest range from `least` on that shows `height_uv` within the divisions of `place` and
/// has its middle, `mid_uv` above GND, there with the position inside its span; the largest range
/// when none does.
fn fit_range(least: u8, height_uv: i64, mid_uv: i64, place: Place) -> u8 {
    let fits = |r: &u8| {
        height_uv <= i64::from(place.div) * i64::from(vdiv_uv(*r))
            && (place.px - px_at(mid_uv, *r)).abs() <= POS_SPAN
    };
    (least.max(RANGE_MIN)..=RANGE_MAX).find(fits).unwrap_or(RANGE_MAX)
}

/// Fastest timebase whose 12 divisions hold at least MIN_PERIODS periods of `period_ps`.
pub fn fit_tb(period_ps: u64) -> Tb {
    Tb::ALL
        .into_iter()
        .find(|tb| u64::from(crate::window::DIVS) * tb.ns() * 1000 >= MIN_PERIODS * period_ps)
        .unwrap_or(Tb::SLOWEST)
}

#[cfg(test)]
mod tests;
