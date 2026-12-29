//! The AUTO key: range, position, trigger and timebase from looks at the block extremes and the
//! frequency counter of the FPGA stats block (docs/37-stats.md); no record is judged. The app
//! applies a Setup, waits for the counter and calls `Autoset::step` with what each channel that is
//! on shows, until `Step::Done`. A look changes the channels only: range and position, and the
//! coupling of an AC channel that shows nothing (one look with DC; it stays DC with a find).
//! The second press (`long`) is the same with looks over `ENVELOPE_MS`, for signals too slow
//! for one level block, and a look that shows nothing goes to the smallest range at once.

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
/// A look of this height (codes, for `ALONE_DIV`; in proportion for `BOTH_DIV`) keeps its range.
/// Every height `fit_range` chooses is inside (ranges step by 2.5 at most), so a fit never flips.
const STAY_CODES: core::ops::RangeInclusive<i32> = 40..=162;
/// Ranges in a factor 10 of V/div: the step of a look that clips or shows nothing.
const DECADE: u8 = 3;
/// AUTO ends within this time of the key (ms): no look starts that would end later.
pub const DEADLINE_MS: u32 = 5000;
/// Second press: a look is the envelope of the level blocks read in this time (ms) after the Setup
/// is applied, from the end of the counter hold on; the full height from 0.8 Hz.
pub const ENVELOPE_MS: u32 = 2000;
/// The timebase of a height or a voltage without a frequency (roll).
const ROLL_TB: Tb = Tb::Ms100;
/// The extremes of a level block reach this code on a clipped input (the rails are +119 / -120).
/// HYPOTHESIS: the block extremes end where the record levels do; the extremes of an overdriven
/// input per range, both channels, prove it and give the value that replaces this one.
const CLIP_CODE: i8 = 117;
/// Per range from `RANGE_MIN`: below this height (codes) a look shows the noise of the input only.
/// HYPOTHESIS: the tallest record of an open input (28, 16, 6, then 4 codes) + 4; the block
/// extremes of an open input per range and channel prove it and give the table that replaces
/// this one.
const FLOOR_CODES: [u8; RANGES] = [32, 20, 10, 8, 8, 8, 8, 8, 8, 8];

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
    /// floor at GND: a decade down, in the second press, which has the time of two looks, to the
    /// smallest range left; there an AC channel gets its look with
    /// DC, and else there is nothing. Below the floor off GND, a DC voltage: the smallest range
    /// that has its line on screen. Else `fit_range` of the height, unless it is within
    /// `STAY_CODES`. The position puts the middle at `place`; a new range or coupling needs a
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
        let least = &mut self.least_range[ch.index()];
        let mut fit = Fit { ch: now, found: true, again: false, milli_hz, mid_px: 0 };
        if clipped {
            *least = (now.range + 1).min(RANGE_MAX);
            fit.ch.range = (now.range + DECADE).min(RANGE_MAX);
            fit.ch.pos = 0;
        } else if height < floor && mid.abs() <= floor {
            fit.found = false;
            if now.range > *least {
                let down = if self.long { RANGE_MAX } else { DECADE };
                fit.ch.range = now.range.saturating_sub(down).max(*least);
            } else if now.coupling == Coupling::Ac {
                fit.ch.coupling = Coupling::Dc;
            }
        } else {
            // a line has no height to hold
            let height = if height < floor { 0 } else { height };
            let stays = STAY_CODES.contains(&(height * ALONE_DIV / place.div))
                && (place.px - mid).abs() <= POS_SPAN;
            if !stays {
                fit.ch.range = fit_range(*least, uv(height), uv(mid), place);
            }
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
mod tests {
    extern crate std;
    use super::*;
    use crate::measure::COUNTER_HOLD_MS;

    /// A signal at the inputs: peak to peak and middle in uV, frequency in mHz (0 = none).
    #[derive(Clone, Copy)]
    struct Signal {
        pp_uv: i64,
        mid_uv: i64,
        milli_hz: u64,
    }

    const OPEN: Signal = Signal { pp_uv: 0, mid_uv: 0, milli_hz: 0 };

    /// What the stats block shows of `sig` on channel `c` of `s`: AC coupling takes the middle
    /// away, the extremes end at the rails, the counter needs 16 codes (docs/37-stats.md, edge
    /// level).
    fn seen(sig: Signal, s: &Setup, c: usize) -> Option<Seen> {
        let mid_uv = if s.ch[c].coupling == Coupling::Ac { 0 } else { sig.mid_uv };
        let code = |uv: i64| {
            (i64::from(s.ch[c].pos) + uv * 25 / i64::from(vdiv_uv(s.ch[c].range))).clamp(-120, 119)
        };
        let (max, min) = (code(mid_uv + sig.pp_uv / 2), code(mid_uv - sig.pp_uv / 2));
        let milli_hz = Some(sig.milli_hz).filter(|f| *f != 0 && max - min >= 16);
        s.ch[c].on.then_some(Seen { max: max as i8, min: min as i8, milli_hz })
    }

    /// AUTO from `user` with `sig` on each channel: the end and its time. The first press looks
    /// at once and then every `COUNTER_HOLD_MS`, the second after each envelope.
    fn auto(user: &Setup, sig: [Signal; 2], long: bool) -> (Setup, Found, u32) {
        let (mut model, mut s) = Autoset::begin(user, long);
        for look in 0..20 {
            let ms = model.envelope_ms().map_or(look * COUNTER_HOLD_MS, |e| (look + 1) * e);
            match model.step(&s, [seen(sig[0], &s, 0), seen(sig[1], &s, 1)], ms) {
                Step::Again(n) => s = n,
                Step::Done(n, found) => return (n, found, ms),
            }
        }
        panic!("AUTO does not end");
    }

    /// CH1 alone at `range`.
    fn user(range: u8) -> Setup {
        let mut s = Setup::default();
        s.ch[0].range = range;
        s.ch[1].on = false;
        s
    }

    const V1: u8 = 10;

    /// Fault: a signal far taller than the screen stays clipped, or AUTO takes more than 3 s.
    #[test]
    fn a_clipped_signal_is_fitted_from_two_decades_below() {
        let sine = Signal { pp_uv: 8_000_000, mid_uv: 1_000_000, milli_hz: 1_000_000 };
        let (s, found, ms) = auto(&user(RANGE_MIN), [sine, OPEN], false);
        // 8 Vpp: 4 div at 2 V/div, its middle of 1 V (12 px) at the screen centre
        assert_eq!((s.ch[0].range, s.ch[0].pos, found), (V1 + 1, -12, Found::Signal));
        assert!(ms <= 3000, "{ms}");
    }

    /// Fault: 20 mVpp, the smallest signal promised, reads as nothing from a large range.
    #[test]
    fn twenty_millivolts_are_found_from_ten_volts_per_division() {
        let sine = Signal { pp_uv: 20_000, mid_uv: 0, milli_hz: 1_000_000 };
        let (s, found, ms) = auto(&user(RANGE_MAX), [sine, OPEN], false);
        assert_eq!((s.ch[0].range, found), (RANGE_MIN, Found::Signal));
        assert!(ms <= 3000, "{ms}");
    }

    /// Fault: AUTO on an open input leaves the user at 10 mV/div with a screen of noise, or an
    /// AC channel on DC.
    #[test]
    fn an_open_input_ends_with_the_setup_of_the_user() {
        let mut u = user(V1);
        u.ch[0].pos = 30;
        let (s, found, ms) = auto(&u, [OPEN; 2], false);
        assert!(s == u && found == Found::Nothing, "{:?} {found:?}", s.ch[0]);
        assert_eq!(ms, 1400);
        u.ch[0].coupling = Coupling::Ac;
        let (s, found, ms) = auto(&u, [OPEN; 2], false);
        assert!(s == u && found == Found::Nothing, "{:?} {found:?}", s.ch[0]);
        // one more look, with DC
        assert_eq!(ms, 2100);
    }

    /// Fault: a supply rail is off screen or a thin line near GND after AUTO, or it has a
    /// timebase that draws nothing for seconds.
    #[test]
    fn a_dc_voltage_gets_the_smallest_range_that_holds_its_line() {
        let rail = Signal { pp_uv: 0, mid_uv: 3_300_000, milli_hz: 0 };
        for start in [RANGE_MIN, V1, RANGE_MAX] {
            let (s, found, _) = auto(&user(start), [rail, OPEN], false);
            // 3.3 V: 1.65 div at 2 V/div, beyond the position span at 1 V/div
            assert_eq!((s.ch[0].range, s.ch[0].pos), (V1 + 1, -41), "from {start}");
            assert_eq!((found, s.tb, s.sweep), (Found::NoFrequency, ROLL_TB, Sweep::Auto));
        }
    }

    /// Fault: a rail behind AC coupling reads as nothing, or its search runs past 5 s.
    #[test]
    fn a_dc_voltage_behind_ac_coupling_is_found_with_dc_within_five_seconds() {
        for (mid_uv, start, range, last_ms) in
            [(3_300_000, V1, V1 + 1, 4200), (12_000_000, RANGE_MAX, V1 + 2, 4900)]
        {
            let mut u = user(start);
            u.ch[0].coupling = Coupling::Ac;
            let rail = Signal { pp_uv: 0, mid_uv, milli_hz: 0 };
            let (s, found, ms) = auto(&u, [rail, OPEN], false);
            assert_eq!((s.ch[0].coupling, s.ch[0].range), (Coupling::Dc, range), "{mid_uv}");
            assert_eq!((found, ms), (Found::NoFrequency, last_ms), "{mid_uv}");
        }
    }

    /// Fault: two ranges that each send the look to the other make AUTO run until its time is
    /// over.
    #[test]
    fn a_range_shown_too_small_is_not_tried_again() {
        let line = |code: i8| [Some(Seen { max: code, min: code, milli_hz: None }), None];
        let (mut model, at_2v) = Autoset::begin(&user(V1 + 1), false);
        // 37 px off GND at 2 V/div: 74 px at 1 V/div, inside the position span
        let Step::Again(at_1v) = model.step(&at_2v, line(37), 0) else { panic!() };
        assert_eq!((at_1v.ch[0].range, at_1v.ch[0].pos), (V1, -74));
        // 1 V/div shows it 76 px off GND: outside
        let Step::Again(back) = model.step(&at_1v, line(2), 700) else { panic!() };
        assert_eq!(back.ch[0].range, V1 + 1);
        let Step::Done(end, _) = model.step(&back, line(0), 1400) else { panic!() };
        assert_eq!(end.ch[0].range, V1 + 1);
    }

    /// Fault: with a signal on CH2 only the trigger stays on CH1 (no stable picture), the two
    /// traces lie on each other, or the timebase shows less than 2 periods.
    #[test]
    fn two_channels_get_their_halves_and_the_trigger_the_one_with_a_frequency() {
        let mut u = Setup::default();
        (u.ch[1].on, u.slope, u.sweep) = (true, Slope::Falling, Sweep::Normal);
        assert_eq!(u.trig_source, ChannelId::Ch1);
        u.ch[0].range = V1 - 1;
        let square = Signal { pp_uv: 2_000_000, mid_uv: 500_000, milli_hz: 1_000_000 };
        let (s, found, _) = auto(&u, [OPEN, square], false);
        // CH2: 2 Vpp is 2 div at 1 V/div, its middle 12 px above GND, 2 div below the centre
        assert_eq!((s.ch[1].range, s.ch[1].pos), (V1, -62));
        // CH1 shows nothing: the range of the user, 2 div above the centre
        assert_eq!((s.ch[0].range, s.ch[0].pos), (V1 - 1, 50));
        assert_eq!((found, s.trig_source, s.trig_level_px), (Found::Signal, ChannelId::Ch2, 12));
        // 1 ms period: 2.4 periods on 12 div of 200 us
        assert_eq!((s.tb, s.slope, s.sweep), (Tb::Us200, Slope::Rising, Sweep::Auto));
    }

    /// Fault: a small slow signal at 1 V/div stays unseen, because the two looks the second press
    /// has time for end above its range.
    #[test]
    fn the_second_press_looks_at_the_smallest_range_next() {
        let slow = Signal { pp_uv: 20_000, mid_uv: 0, milli_hz: 0 };
        let (s, found, ms) = auto(&user(V1), [slow, OPEN], true);
        assert_eq!((s.ch[0].range, found, ms), (RANGE_MIN, Found::NoFrequency, 4000));
    }

    /// Fault: the second press starts a look that ends after 5 s.
    #[test]
    fn the_second_press_ends_within_five_seconds() {
        let u = user(RANGE_MAX);
        let (s, found, ms) = auto(&u, [OPEN; 2], true);
        assert!(s == u && found == Found::Nothing);
        // the envelopes end at 2 s and 4 s; a third would end at 6 s
        assert_eq!(ms, 4000);
    }
}
