//! The AUTO key: range, position, trigger and timebase from looks at the block extremes and the
//! frequency counter of the FPGA stats block (docs/developer/37-stats.md); no record is judged. The
//! app applies a Setup, waits for the counter and calls `Autoset::step` with what each channel that
//! is on shows, until `Step::Done`. A look changes the channels only: range and position, and the
//! coupling of an AC channel that shows nothing (one look with DC; it stays DC with a find).
//! The second press is the same with looks over `ENVELOPE_MS` until one shows a frequency,
//! for signals too slow for one level block; two such looks fit into its time, so one that shows
//! nothing goes to the smallest range at once and one at the rail to the largest.
//! A signal ends 2 to 6.5 divisions tall alone, 1 to 3.9 per channel with both on; which height
//! depends on the range AUTO started from.

use crate::acq::{Slope, Sweep, TrigQual};
use crate::channel::ChannelId;
use crate::fe::{
    Channel, Coupling, POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, RANGES, range_slot, vdiv_uv,
};
use crate::meas_stream::Rail;
use crate::measure::{COUNTED_CODES, COUNTER_EMPTY_MS, LEVEL_BLOCK_MS, counter_wait_ms};
use crate::setup::{LEVEL_SPAN_PX, Setup};
use crate::timebase::Tb;
use crate::user::ProbeRatio;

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
/// Ranges in a factor 10 of V/div: the step of a look at the rail or with nothing.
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

impl Seen {
    fn height(&self) -> i32 {
        i32::from(self.max) - i32::from(self.min)
    }

    /// The counter reading, of a height above the noise floor of `range`: the counter also reads
    /// the noise of an open input.
    fn counted(&self, range: u8) -> Option<u64> {
        self.milli_hz.filter(|f| *f != 0 && self.is_signal(range))
    }

    /// Above the noise floor of `range`.
    pub fn is_signal(&self, range: u8) -> bool {
        self.height() >= floor_codes(range)
    }

    /// A signal of which one level block shows the full height.
    pub fn is_whole(&self, range: u8) -> bool {
        self.counted(range).is_some() && !self.partial(range)
    }

    /// Tall enough for the counter at `range`, but without a reading: it can still come.
    pub fn uncounted(&self, range: u8) -> bool {
        self.milli_hz.is_none() && self.height() >= floor_codes(range).max(COUNTED_CODES)
    }

    /// One level block can show a part of the height only: its period is longer or not known. Two
    /// blocks show all of a signal the counter reads.
    fn partial(&self, range: u8) -> bool {
        let slow = |f| 1_000_000_u64.checked_div(f).is_some_and(|p| p > u64::from(LEVEL_BLOCK_MS));
        self.uncounted(range) || self.counted(range).is_some_and(slow)
    }
}

/// `next` has a smaller range, or another position at the largest one, for a channel of `s` of
/// which one level block (`LEVEL_BLOCK_MS`) can show a part of the height only: it needs the
/// envelope of two.
pub fn needs_two_blocks(next: &Setup, s: &Setup, seen: &[Option<Seen>; 2]) -> bool {
    let by_height = |c: &usize| {
        let (next, now) = (&next.ch[*c], &s.ch[*c]);
        next.range < now.range || (now.range == RANGE_MAX && next.pos != now.pos)
    };
    [0, 1].into_iter().filter(by_height).any(|c| seen[c].is_some_and(|n| n.partial(s.ch[c].range)))
}

/// `FLOOR_CODES` of `range`.
fn floor_codes(range: u8) -> i32 {
    FLOOR_CODES.get(range_slot(usize::from(range))).map_or(0, |f| i32::from(*f))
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
    /// Apply this Setup and call `step` again. It comes from the extremes, not from the counter.
    Again(Setup),
    /// Final Setup (apply it; AUTO ends), once the counter reading of every channel counts.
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
    /// The middle of the extremes above GND at the range of `ch` (px); of a look at the rail, of
    /// the part it saw.
    mid_px: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Autoset {
    /// The channels AUTO started from: a channel with nothing on it gets its own back.
    user_ch: [Channel; 2],
    /// Per channel: the smallest range left, one above each range a look showed too small.
    least_range: [u8; 2],
    /// Per channel: where its looks at the rail at the largest range showed it; None = no such
    /// look.
    side: [Option<Side>; 2],
    looks: Looks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looks {
    /// Of the first press, and of the second one after a look with a frequency.
    Short,
    /// Of the second press: over `ENVELOPE_MS`.
    Long,
    /// This look began as a long one and showed a frequency.
    LongEnded,
}

impl Autoset {
    /// A new AUTO from the user's Setup and the Setup of its first look. `long`: the second press,
    /// AUTO again after `Found::NoFrequency` or `Found::Nothing`. The looks change the channels
    /// only, so the trigger and the timebase stay the user's until the end.
    pub fn begin(user: &Setup, long: bool) -> (Autoset, Setup) {
        let looks = if long { Looks::Long } else { Looks::Short };
        let (least_range, side) = ([RANGE_MIN; 2], [None; 2]);
        (Autoset { user_ch: user.ch, least_range, side, looks }, *user)
    }

    /// Each reading of the stats block in the look with Setup `s`: `seen` = its newest level block,
    /// not the envelope, which can make a slow signal tall enough for a counter reading of noise.
    /// A channel with a frequency needs no envelope: from here on the second press is as the first.
    pub fn watch(&mut self, s: &Setup, seen: [Option<Seen>; 2]) {
        let counted = |ch: &ChannelId| {
            let ch = ch.index();
            seen[ch].filter(|_| s.ch[ch].on).is_some_and(|n| n.counted(s.ch[ch].range).is_some())
        };
        if self.looks == Looks::Long && ChannelId::BOTH.iter().any(counted) {
            self.looks = Looks::LongEnded;
        }
    }

    /// The time after a Setup is applied whose level blocks make one look, as their envelope
    /// (ms); None = the blocks until the look can be judged.
    pub fn envelope_ms(&self) -> Option<u32> {
        (self.looks == Looks::Long).then_some(ENVELOPE_MS)
    }

    /// One look at channel `ch` of Setup `s`. At the rail: a decade up at position 0, at the
    /// largest range `Side::pos`; there it stays once a later look misses the part at the rail,
    /// as one between two pulses does. Below the noise floor at GND: a decade down; at the smallest
    /// range left an AC channel gets its looks with DC, from `BEHIND_AC_RANGE` on, and else there
    /// is nothing. A look over `ENVELOPE_MS` goes all the way in one step. Below the floor off GND,
    /// a DC voltage: the smallest range that has its line on screen. Else `fit_range` of the
    /// height; up to `STAY_CODES` a larger range is not taken. So a look keeps its range only when
    /// no smaller one left fits, and a range left as too small is not tried again. A long look that
    /// showed nothing at the user's range sent the channel far down: with a frequency there, a look
    /// at the rail goes to a decade below the user's range, as the first press does, and any other
    /// takes the range that fits. The position puts the middle at `place`; a new range or coupling
    /// needs a look, a new position none.
    fn look(&mut self, s: &Setup, rail: Rail, ch: ChannelId, seen: Seen, place: Place) -> Fit {
        let now = s.ch[ch.index()];
        let vdiv = i64::from(vdiv_uv(now.range));
        let uv = |codes: i32| i64::from(codes) * vdiv / i64::from(PX_PER_DIV);
        let height = seen.height();
        // codes above GND; rounded the same way at every position
        let mid = (i32::from(seen.max) + i32::from(seen.min) - 2 * now.pos).div_euclid(2);
        let floor = floor_codes(now.range);
        let at_rail = rail.reached(seen.min, seen.max);
        let milli_hz = seen.counted(now.range);
        let jump = if self.looks == Looks::Long { RANGE_MAX } else { DECADE };
        let user_range = self.user_ch[ch.index()].range;
        let far_down = self.looks == Looks::LongEnded && user_range > now.range + DECADE;
        let least = &mut self.least_range[ch.index()];
        let mut fit = Fit { ch: now, found: true, again: false, milli_hz, mid_px: 0 };
        let side = &mut self.side[ch.index()];
        let missed = side.filter(|s| s.is_past(now.pos, seen, floor));
        if now.range == RANGE_MAX && at_rail {
            *least = RANGE_MAX;
            let joined = Side::of(now.pos, seen, floor).joined(*side);
            *side = Some(joined);
            fit.ch.pos = joined.pos();
        } else if let Some(shown) = missed {
            *side = Some(shown.held());
            fit.ch.pos = shown.pos();
        } else if at_rail {
            *least = now.range + 1;
            fit.ch.range =
                if far_down { user_range - DECADE } else { (now.range + jump).min(RANGE_MAX) };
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
            let shown = !far_down
                && height * ALONE_DIV / place.div <= STAY_CODES
                && (place.px - mid).abs() <= POS_SPAN;
            let fitted = fit_range(*least, uv(height), uv(mid), place);
            fit.ch.range = if shown { fitted.min(now.range) } else { fitted };
            if fit.ch.range > now.range {
                *least = now.range + 1;
            }
            fit.ch.pos = (place.px - px_at(uv(mid), fit.ch.range)).clamp(-POS_SPAN, POS_SPAN);
        }
        fit.mid_px = px_at(uv(mid), fit.ch.range);
        // a look at the rail at the largest range still needs the one at its position
        fit.again = fit.ch.range != now.range
            || fit.ch.coupling != now.coupling
            || (at_rail && now.pos != fit.ch.pos);
        fit
    }

    /// One pass: `s` and `rail` = the Setup and the rail (`RecordView::rail`) that `seen` was taken
    /// with (None = channel off or no reading),
    /// `elapsed_ms` = the time since the key. A look that could not end by `DEADLINE_MS` is not
    /// started: AUTO ends with what the last one chose.
    #[cfg_attr(target_os = "none", optimize(size))] // per look of AUTO
    pub fn step(
        &mut self,
        s: &Setup,
        rail: Rail,
        seen: [Option<Seen>; 2],
        elapsed_ms: u32,
    ) -> Step {
        let both = s.ch[0].on && s.ch[1].on;
        let mut n = *s;
        let fits = ChannelId::each(|ch| {
            let seen = seen[ch.index()].filter(|_| s.ch[ch.index()].on)?;
            let fit = self.look(s, rail, ch, seen, Place::of(ch, both));
            n.ch[ch.index()] = fit.ch;
            Some(fit)
        });
        if self.looks == Looks::LongEnded {
            self.looks = Looks::Short;
        }
        // the next look waits for the counter as a signal of the period of this one needs it
        let period_ms = |s: &Seen| 1_000_000_u64.checked_div(s.milli_hz?);
        let period_ms = seen.iter().flatten().filter_map(period_ms).max();
        let period_ms = period_ms.map_or(0, |p| p.min(u64::from(DEADLINE_MS)) as u32);
        let mut look_ms =
            self.envelope_ms().unwrap_or_else(|| counter_wait_ms(period_ms, period_ms));
        // a slow signal has its reading here before the next look has it; the range that fits it
        // needs no look then
        if needs_two_blocks(&n, s, &seen) {
            look_ms = look_ms.max(COUNTER_EMPTY_MS);
        }
        if fits.iter().flatten().any(|f| f.again) && elapsed_ms + look_ms <= DEADLINE_MS {
            return Step::Again(n);
        }
        self.done(n, fits, both)
    }

    /// The end: `n` with the channels the looks `fits` chose. Nothing on any channel: the
    /// channels of the user, which makes `n` the user's Setup. Else a channel with nothing on it
    /// gets the user's back, at its place when `both` are on. The trigger: the source of the user
    /// if it has a frequency, else the other channel; a rising edge at the middle of its
    /// extremes, held on screen (a last look at the rail can have its middle above it), Auto sweep,
    /// and the timebase of its period. No frequency: roll.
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
        let pos = n.ch[source.index()].pos;
        n.trig_level_px = mid_px.clamp(-LEVEL_SPAN_PX - pos, LEVEL_SPAN_PX - pos);
        (n.slope, n.trig_qual, n.trig_ac, n.h_pos_ps) = (Slope::Rising, TrigQual::EDGE, false, 0);
        n.trig_other_probe = ProbeRatio::ONE;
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

/// Where a channel at its rail at the largest range is, and how far from GND its looks there saw
/// it (codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Above(u8),
    Below(u8),
    /// On both sides of GND, or its nearer extreme within the noise of it.
    Ground,
    /// A later look missed a part of it: it stays at this position.
    Held(i8),
}

impl Side {
    /// Of a look at position `pos`, with `floor` codes of noise.
    fn of(pos: i32, seen: Seen, floor: i32) -> Side {
        let (above, below) = (i32::from(seen.max) - pos, pos - i32::from(seen.min));
        // at most 127 + POS_SPAN and 128 + POS_SPAN
        if below <= -floor {
            Side::Above(above as u8)
        } else if above <= -floor {
            Side::Below(below as u8)
        } else {
            Side::Ground
        }
    }

    /// The signal goes further from GND than a look at position `pos` shows, by more than the
    /// noise `floor`: the look missed a part of it.
    fn is_past(self, pos: i32, seen: Seen, floor: i32) -> bool {
        match self {
            Side::Above(far) => i32::from(seen.max) - pos + floor < i32::from(far),
            Side::Below(far) => pos - i32::from(seen.min) + floor < i32::from(far),
            Side::Ground => false,
            Side::Held(_) => true,
        }
    }

    fn held(self) -> Side {
        // at most POS_SPAN
        Side::Held(self.pos() as i8)
    }

    /// With what the looks `before` showed. `Ground` stays, so a channel goes back to position 0
    /// at most once: AUTO does not swing between two positions.
    fn joined(self, before: Option<Side>) -> Side {
        match (self, before) {
            (side, None) => side,
            (side, Some(before)) if side.pos() != before.pos() => Side::Ground,
            (Side::Above(a), Some(Side::Above(b))) => Side::Above(a.max(b)),
            (Side::Below(a), Some(Side::Below(b))) => Side::Below(a.max(b)),
            (_, Some(before)) => before,
        }
    }

    /// The end of the position span for a signal on one side of GND: it shows all that position 0
    /// shows of the signal and 3 divisions more, so it does not matter how far past the rail the
    /// signal goes.
    fn pos(self) -> i32 {
        match self {
            Side::Above(_) => -POS_SPAN,
            Side::Below(_) => POS_SPAN,
            Side::Ground => 0,
            Side::Held(pos) => i32::from(pos),
        }
    }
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
