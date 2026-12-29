//! The AUTO key: finds range, position, trigger and timebase for an unknown signal. The app applies
//! a Setup, waits for settled measures, calls `Autoset::step` and repeats until `Step::Done`.
//!
//! Per pass, each channel that is on gets the smallest range that holds its signal within
//! `TARGET_DIV` divisions (clipped: 2 ranges up and again; noise: the user's range), its middle at
//! the screen centre. The trigger goes to the channel with edges, else the tallest. The timebase
//! shows `MIN_PERIODS` periods of it (none: slower, `end_tb` at the end). Last: a channel
//! hidden there, or too slow to count (`Levels`); two signals `apart`; `Levels::trig_level_px`.

use crate::acq::{ROLL_FROM_TB, Slope, Sweep, TrigQual};
use crate::channel::ChannelId;
use crate::fe::{Channel, POS_SPAN, RANGE_MAX, RANGE_MIN, vdiv_uv};
use crate::setup::Setup;
use crate::timebase::Tb;
use core::num::{NonZeroI8, NonZeroU8};

mod apart;
mod ch_meas;
mod channel;
mod fit;
mod levels;
mod look;
mod noise;
mod settle;
mod timebase;
pub use ch_meas::{ChMeas, ch_meas};
pub(crate) use fit::fit_range;
pub use fit::fits;
use levels::{COUNTED_CODES, Levels, MEAN_CODES, NOISY_CODES, code_uv};
use look::{Look, Seen, UNEVEN_MS};
use noise::Tallest;
pub use settle::*;
pub use timebase::*;

/// Signal height target in divisions (8 on screen: room for the trigger marker and the readouts).
pub const TARGET_DIV: u64 = 5;
/// Below this peak-to-peak (codes) a channel counts as flat: noise, or a signal too small for its
/// range. A smaller V/div separates the two: a signal grows in codes, noise keeps its few codes.
/// An input without a signal shows less at every range from 50 mV/div on; up to `SMALL_LOOK_RANGE`
/// its noise can be taller (`least_codes`).
pub const FLAT_CODES: u8 = 8;
/// The largest range where a sine of 10 mVpp, the smallest signal AUTO takes, is `FLAT_CODES` tall
/// (20 mV/div).
const SMALL_LOOK_RANGE: u8 = RANGE_MIN + 1;

/// A level this close to the rails counts as clipped (signed codes). The measure levels saturate at
/// +119 / -120 (the same on both channels), not at the ADC's -128..127: a limit of 120 would never
/// flag the top rail. 2 codes margin, still above the +-100 px screen edge a fitted signal stays
/// inside.
pub const CLIP_CODE: i8 = 117;
/// Upper bound of passes (each pass = one restart + settle in the app).
pub const MAX_PASSES: u8 = 12;

/// The level results of one channel measure that the autoset and the self-cal both judge
/// (`clipped`, `flat`); the mean is relative to the reference the producer names (autoset: the GND
/// marker; self-cal: the screen centre).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelSample {
    /// Mean in milli-codes.
    pub mean_milli_code: i32,
    /// Peak-to-peak in codes (record max - min, meas_stream::SignalLevels::pkpk).
    pub p2p: u8,
    /// Top / base level (signed codes; clipping check).
    pub top: i8,
    pub base: i8,
}

impl LevelSample {
    /// A level at or beyond CLIP_CODE on either side.
    pub fn clipped(&self) -> bool {
        self.clipped_at(CLIP_CODE)
    }

    /// A level at or beyond `limit` on either side.
    pub fn clipped_at(&self, limit: i8) -> bool {
        self.top >= limit || self.base <= -limit
    }

    /// No signal: p2p below FLAT_CODES.
    pub fn flat(&self) -> bool {
        self.p2p < FLAT_CODES
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Apply this Setup, let the measures settle, call `step` again.
    Again(Setup),
    /// Final Setup (apply it; autoset ends).
    Done(Setup),
}

/// The passes for the channel that the trigger source's timebase hides, at the timebase of its
/// period or at `TB_SLOW`.
#[derive(Clone, Copy, Debug)]
struct HiddenFit {
    ch: ChannelId,
    /// Timebase of the source: the one AUTO ends with.
    source_tb: Tb,
}

/// What a channel's new range asks of the next pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refit {
    /// Nothing: the range is the one it was measured at, or the one a look started from.
    Settled,
    /// A look: to be measured, at whatever timebase the source gets.
    Look,
    /// A look closer than the last one: the same, at the timebase of the last one when that is
    /// `TB_FAST` or faster, as a slower one can sample a fast tone flat.
    CloserLook,
    /// Another range: to be measured before the timebase is judged.
    Range,
}

impl Refit {
    /// The next pass has the timebase `tb` of this one, whatever the source shows.
    fn keeps_tb(self, tb: Tb) -> bool {
        self == Refit::Range || self == Refit::CloserLook && tb <= TB_FAST
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Autoset {
    pass: u8,
    /// The timebase the search goes back to from a faster one, that of a period or of the look at
    /// `TB_FAST`, unless that shows a signal; None = no such pass is running.
    resume_tb: Option<Tb>,
    /// The look at `TB_FAST` is taken. It comes once: after the first slower record without a
    /// period, whatever pass that is.
    fast_look: bool,
    /// Clip limit of the running pass (`set_top_code`); None = CLIP_CODE.
    clip: Option<NonZeroI8>,
    /// Per channel: the timebase of the slowest period that proved to be noise (`or_noise`).
    floor_tb: [Option<Tb>; 2],
    /// Per channel: the tallest record of this AUTO.
    tallest: [Tallest; 2],
    /// Per channel: a record that shows its period confirmed the range it has.
    fitted: [bool; 2],
    /// Per channel: the smallest range left for its signal (`fit_from`).
    least_range: [u8; 2],
    look: [Look; 2],
    /// Per channel: those of its records without a period, or of its signal (`Levels::signal`).
    levels: [Option<Levels>; 2],
    /// A pass showed CH1 and CH2 at two levels: not one signal on both.
    differ: bool,
    /// Set while the hidden channel is fitted; everything else is final then.
    hidden_fit: Option<HiddenFit>,
    /// The number of passes judged before the one that waits `UNEVEN_MS` longer.
    uneven_after: Option<NonZeroU8>,
}

impl Autoset {
    pub fn new() -> Autoset {
        Autoset::default()
    }

    /// The code the front end's ADC halves reach (`Fe::top_code` of the pass's start): the clip
    /// limit becomes 2 codes below it, at most CLIP_CODE. A one-channel record with the halves
    /// trim ends below the rail CLIP_CODE assumes.
    pub fn set_top_code(&mut self, top: i16) {
        self.clip = NonZeroI8::new((top - 2).clamp(1, i16::from(CLIP_CODE)) as i8);
    }

    /// The clip limit of the running pass.
    fn clip_limit(&self) -> i8 {
        self.clip.map_or(CLIP_CODE, NonZeroI8::get)
    }

    /// Another pass may follow the running one.
    fn passes_left(&self) -> bool {
        self.pass < MAX_PASSES
    }

    /// `fit_channel`; a record at a roll timebase that shows the period and both ends of the signal
    /// sets a smaller range without a pass that only confirms it: that one takes seconds.
    fn fit_sure(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        beside_signal: bool,
    ) -> (Channel, Refit) {
        let (n, refit) = self.fit_channel(s, ch, cm, beside_signal);
        let whole = cm.periodic() && !cm.hidden && !cm.level.clipped_at(self.clip_limit());
        let sure = whole && s.tb >= ROLL_FROM_TB && n.range < s.ch[ch.index()].range;
        (n, if sure { Refit::Settled } else { refit })
    }

    /// The next pass waits `UNEVEN_MS` longer.
    fn next_waits_longer(&mut self) {
        self.uneven_after = NonZeroU8::new(self.pass);
    }

    /// The Setup the first pass measures with: the user's channels and ranges, Auto sweep (records
    /// without a trigger). Also an edge trigger without holdoff: a pulse, runt or serial trigger
    /// finds nothing in a plain signal and a long holdoff hides edges, so every pass and the Setup
    /// AUTO ends with carry them.
    pub fn begin(user: &Setup) -> Setup {
        let mut s = *user;
        s.trig_qual = TrigQual::EDGE;
        s.sweep = Sweep::Auto;
        s.h_pos_ps = 0;
        // A slow user timebase would make the first pass wait minutes; the no-edge search goes
        // slower.
        s.tb = s.tb.min(TB_DEFAULT);
        s
    }

    /// Time (ms) the pass that applies `s` waits before its measures are read.
    pub fn pass_ms(&self, s: &Setup) -> u32 {
        let uneven = self.uneven_after.is_some_and(|after| after.get() == self.pass);
        fresh_ms(s).saturating_add(if uneven { UNEVEN_MS } else { 0 })
    }

    /// The source is final in `n`: true = the other channel `ch` needs another pass, at the
    /// timebase `own_tb` that shows its signal, or channel `longer` needs one, a longer time after
    /// this one.
    fn last_look(
        &mut self,
        ch: ChannelId,
        own_tb: Option<Tb>,
        longer: Option<ChannelId>,
        n: &mut Setup,
    ) -> bool {
        let Some(own_tb) = own_tb else {
            return longer.is_some_and(|ch| self.uneven_look(ch, &mut n.ch[ch.index()]));
        };
        self.hidden_fit = Some(HiddenFit { ch, source_tb: n.tb });
        n.tb = own_tb;
        true
    }

    /// The trigger of `n`, the ranges of which are chosen, from the pass measured as `m` at Setup
    /// `s`. Source: a channel with edges first, before all one with a period (`periodic`) that is
    /// not that of noise, then one that needed no closer look (the hum of an open input does), then
    /// the taller signal in divisions at the new ranges; a tie keeps CH1.
    /// Of two channels with the same edges CH2 needs 3/2 the volts of CH1: at 10 mV/div the noise
    /// makes one of two equal signals up to 1.3 times as tall.
    fn set_trigger(&self, s: &Setup, m: &[Option<ChMeas>; 2], periodic: [bool; 2], n: &mut Setup) {
        // V/div of channel `c`'s range when `m` was taken
        let old_vdiv = |c: usize| u64::from(vdiv_uv(s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX)));
        let rank = |c: usize| {
            m[c].filter(|cm| s.ch[c].on && (cm.hidden || !cm.level.flat())).map(|cm| {
                let edges = u8::from(periodic[c]) + u8::from(cm.period_ps.is_some());
                let height = u64::from(cm.level.p2p) * old_vdiv(c);
                let divisions = height / u64::from(vdiv_uv(n.ch[c].range));
                ((edges, self.look[c].taken == 0, divisions), height)
            })
        };
        n.trig_source = match (rank(0), rank(1)) {
            (Some((a, ch1)), Some((b, ch2))) if b > a && (b.0 > a.0 || 2 * ch2 > 3 * ch1) => {
                ChannelId::Ch2
            }
            (None, Some(_)) => ChannelId::Ch2,
            (Some(_), _) => ChannelId::Ch1,
            (None, None) => source_of_no_signal(s),
        };
        // from the new GND marker
        let src = n.trig_source.index();
        n.trig_level_px = m[src].filter(|_| s.ch[src].on).map_or(0, |cm| {
            let new_vdiv = u64::from(vdiv_uv(n.ch[src].range));
            let mean = mean_px(cm.level.mean_milli_code, old_vdiv(src), new_vdiv) as i32;
            self.low_level_px(s, src, &cm).unwrap_or(mean)
        });
        n.slope = Slope::Rising;
        n.sweep = Sweep::Auto;
        n.trig_ac = false;
        n.h_pos_ps = 0;
    }

    /// One pass: `s` = the Setup the measures `m` were taken with (None = channel off / no result).
    pub fn step(&mut self, s: &Setup, m: [Option<ChMeas>; 2]) -> Step {
        self.pass += 1;
        let m = ChannelId::each(|ch| m[ch.index()].map(|cm| self.or_noise(s, ch, cm)));
        if let Some(h) = self.hidden_fit {
            return self.step_hidden(s, m[h.ch.index()], h);
        }
        let mut n = *s;
        let mut refit = [Refit::Settled; 2];
        let periodic = [0, 1].map(|c| s.ch[c].on && m[c].is_some_and(|cm| cm.periodic()));
        let seen = ChannelId::each(|ch| self.look[ch.index()].seen(s, ch, m[ch.index()]));
        // Beside a channel with a period: a signal too slow for the counter, fitted last.
        let mut slow = [false; 2];
        let mut moves = [false; 2];
        let both_slow = self.both_slow(s, &m);
        for ch in [ChannelId::Ch1, ChannelId::Ch2] {
            let c = ch.index();
            let Some(cm) = m[c].filter(|_| s.ch[c].on) else { continue };
            if periodic[c] {
                self.levels[c] = self.levels[c].filter(|l| l.signal);
            }
            moves[c] = !periodic[c] && self.levels_move(s, ch, &cm);
            slow[c] = moves[c] && periodic[ch.other().index()];
            if both_slow || slow[c] {
                (n.ch[c], refit[c]) = self.fit_slow_beside(s, ch, &cm, both_slow);
            } else if periodic[ch.other().index()] && self.look_again(ch, &cm)
                || self.look_waits(s, ch, &cm, &seen)
            {
                refit[c] = Refit::Look;
            } else {
                let fit = self.fit_sure(s, ch, &cm, Seen::one_look(&seen, ch));
                (n.ch[c], refit[c]) = if moves[c] { self.fit_part(s, ch, &cm, fit) } else { fit };
            }
        }
        self.set_trigger(s, &m, periodic, &mut n);
        let src = n.trig_source.index();
        let end_tb = end_tb(s.tb, m[src].filter(|_| moves[src]));
        // Timebase from the source's period once its range is final (a re-ranged pass repeats).
        let mut again = refit != [Refit::Settled; 2];
        if !refit.iter().any(|r| r.keeps_tb(s.tb)) {
            if let Some(cm) = m[src].filter(|_| s.ch[src].on) {
                let (tb, moves) = self.next_tb(s.tb, &cm);
                // a look at the end of the search stays at its timebase
                if moves || !again {
                    again |= moves && (tb != s.tb && tb <= TB_SLOW || cm.unsure(s, &n, src));
                    n.tb = if moves { tb } else { end_tb };
                }
            }
        }
        if again {
            if self.passes_left() {
                return Step::Again(self.slow_look(s, &m, n));
            }
            if let Some(cm) = m[src] {
                n.tb = last_tb(&cm, n.tb, end_tb);
            }
        } else if self.passes_left() {
            let ch = n.trig_source.other();
            let own_tb = m[ch.index()].filter(|_| s.ch[ch.index()].on).and_then(|cm| {
                let hidden = cm.hidden_until(s.tb).filter(|_| !self.fitted[ch.index()]);
                hidden.or(slow[ch.index()].then_some(TB_SLOW))
            });
            // The period of a flat record can be that of the noise on a part of a slow signal.
            let noise = |cm: ChMeas| cm.level.flat() && cm.period_ps.is_some();
            let doubtful = both_slow && m[src].is_some_and(noise);
            let longer = if periodic[src] { Some(ch) } else { doubtful.then_some(n.trig_source) };
            if self.last_look(ch, own_tb, longer, &mut n) {
                return Step::Again(n);
            }
        }
        self.done(n)
    }

    /// A pass at the timebase for the hidden channel, measured as `m`: only its range and position
    /// change. The source's timebase comes back when they are final or no pass is left (the
    /// channel then keeps the range the last pass chose).
    fn step_hidden(&mut self, s: &Setup, m: Option<ChMeas>, h: HiddenFit) -> Step {
        let mut n = *s;
        if let Some(cm) = m {
            let c = h.ch.index();
            let slow = !cm.hidden && self.still(h.ch).is_some() && self.levels_move(s, h.ch, &cm);
            let refit;
            (n.ch[c], refit) = if slow {
                self.fit_slow(s, h.ch, &cm)
            } else {
                self.fit_channel(s, h.ch, &cm, true)
            };
            // the counter reads another period than before: judged at that timebase
            n.tb = cm.hidden_until(s.tb).unwrap_or(s.tb);
            if (refit, n.tb) != (Refit::Settled, s.tb) && self.passes_left() {
                return Step::Again(n);
            }
        }
        n.tb = h.source_tb;
        self.done(n)
    }
}

/// The user's trigger source at Setup `s`, unless only the other channel is on.
fn source_of_no_signal(s: &Setup) -> ChannelId {
    let user = s.trig_source;
    let other = user.other();
    if s.ch[user.index()].on || !s.ch[other.index()].on { user } else { other }
}

/// A mean of `mean_milli_code` (measured at `vdiv_old`) in screen px at `vdiv_new`, truncated.
fn mean_px(mean_milli_code: i32, vdiv_old: u64, vdiv_new: u64) -> i64 {
    i64::from(mean_milli_code) * vdiv_old as i64 / vdiv_new as i64 / 1000
}

/// Position (px of the GND marker) that puts a level of `milli_code` (measured at `vdiv_old`)
/// at screen centre at `vdiv_new`, clamped to the position span.
pub fn centre_pos(milli_code: i32, vdiv_old: u64, vdiv_new: u64) -> i32 {
    let px = mean_px(milli_code, vdiv_old, vdiv_new);
    (-px).clamp(-i64::from(POS_SPAN), i64::from(POS_SPAN)) as i32
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::look::MAX_LOOKS;
    use super::*;
    use crate::fe::{PX_PER_DIV, VDIV_UV};
    use model::*;

    mod model;
    mod pair;
    mod pulse;
    mod pulse_dc;
    mod replay;
    mod single;
    mod slow;
    mod small;
}
