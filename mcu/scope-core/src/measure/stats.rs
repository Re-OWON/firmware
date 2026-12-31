//! The statistics of the measured values: current, mean, minimum, maximum and count per kind.
use super::{Kind, Source, Value, raw};
use crate::user::Probe;
use core::num::NonZeroI64;

/// Statistics of one measurement type over the finished runs (None values are not counted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindStats {
    /// The value of the last finished run; `NO_CUR` when that run had no value (no flag of its own:
    /// its byte would take `rem` out of the 40 B).
    pub(super) cur: i64,
    /// The mean of the `count` runs to within one, and `rem` what is left: the sum of the values is
    /// `mean_q * count + rem`, |rem| < count (no wide sum: nothing fills up). `min` and `max` mean
    /// nothing while `count` is 0.
    pub(super) mean_q: i64,
    pub(super) min: i64,
    pub(super) max: i64,
    /// Finished runs with a value, up to `i32::MAX` (so `rem` is an i32) and up to the one whose
    /// distance to the mean would not fit an i64.
    pub count: u32,
    pub(super) rem: i32,
}

/// `KindStats::cur` of a run without a value; no value of `raw` is that.
const NO_CUR: i64 = i64::MIN;

const _: () = assert!(size_of::<KindStats>() == 40);

impl KindStats {
    const EMPTY: KindStats = KindStats { cur: NO_CUR, mean_q: 0, min: 0, max: 0, count: 0, rem: 0 };

    /// The value of the last finished run; None = that run had no value for this type.
    pub fn cur(&self) -> Option<i64> {
        (self.cur != NO_CUR).then_some(self.cur)
    }

    /// Smallest value; None before the first.
    pub fn min(&self) -> Option<i64> {
        (self.count > 0).then_some(self.min)
    }

    /// Largest value; None before the first.
    pub fn max(&self) -> Option<i64> {
        (self.count > 0).then_some(self.max)
    }

    /// Mean over the counted runs, rounded half away from zero; None while count is 0.
    pub fn mean(&self) -> Option<i64> {
        if self.count == 0 {
            return None;
        }
        // q + rem / n, |rem| < n, rounded half away from zero: the sign of the sum is that of q
        // (that of rem when q is 0)
        let (q, r2, n) = (self.mean_q, i64::from(self.rem) * 2, i64::from(self.count));
        let negative = if q == 0 { r2 < 0 } else { q < 0 };
        let up = if negative { r2 > n } else { r2 >= n };
        let down = if negative { r2 <= -n } else { r2 < -n };
        Some(q + i64::from(up) - i64::from(down))
    }
}

/// `x` less or more by whole turns of `turn` (> 0), in (-turn / 2, turn / 2]: the range of
/// `tone::phase_mdeg` for a turn of 360 degrees, that of minus `tone::delay_ps` for a period.
#[inline(never)]
fn in_turn(x: i64, turn: i64) -> i64 {
    let half = turn / 2;
    half - (half - x).rem_euclid(turn)
}

/// The statistics of the `Kind::COUNT` kinds of the Source channel (all accumulate; the panels show
/// the chosen ones). Reset by `track` on a Setup or Source change, by `follow_tone` on a new tone
/// and by `clear` (Clear all = factory setting). Mean and count stop after `i32::MAX` runs of a
/// type (or at a value farther than i64 from the mean); current, minimum and maximum go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub(super) kinds: [KindStats; Kind::COUNT],
    /// Changes on every push / reset: the redraw key of the Stats panel.
    stamp: u32,
    /// The `stamp` the panel redraw follows: latched by `latch_shown` (a 500 ms tick) and by
    /// `clear`, so 100 ms pushes do not redraw the Stats rows each time.
    shown_stamp: u32,
    /// Counts every reset (`clear`, so `track` as well), wrapping: who keeps points of the old
    /// statistics (the Trend ring) compares it with the count it saw last, so a reset is seen even
    /// if no run is pushed on its edge.
    resets: u8,
    /// `Power::seq` of the last push (None: it had no power values).
    power_seq: Option<u32>,
    /// The last push renewed the power kinds.
    power_new: bool,
    key: Option<(crate::setup::Setup, Source, u8, [Probe; 2])>,
    /// The period (ps) of the tone the runs since the last reset were measured at; None = no run
    /// had one.
    tone_ps: Option<NonZeroI64>,
}

/// What the Math values follow beside the Setup: `UserSettings::math_packed` and both probes, whose
/// factors and units are in the values.
pub type MathKey = (u8, [Probe; 2]);

impl Stats {
    pub const fn new() -> Stats {
        Stats {
            kinds: [KindStats::EMPTY; Kind::COUNT],
            stamp: 0,
            shown_stamp: 0,
            resets: 0,
            power_seq: None,
            power_new: false,
            key: None,
            tone_ps: None,
        }
    }

    /// The statistics of kind `k` as they count, for the Trend: a Phase goes on past +-180 degrees
    /// and a Delay past half a period (`push`). `kind` has the numbers to show.
    pub fn in_line(&self, k: usize) -> &KindStats {
        &self.kinds[k.min(Kind::COUNT - 1)]
    }

    /// The statistics of kind `k` as shown. Those of Phase and Delay are back in the range of the
    /// values: with values around 180 degrees the minimum can be 179.9 and the maximum -179.9.
    /// Values over a whole turn have the ends of the range as minimum and maximum.
    pub fn kind(&self, k: usize) -> KindStats {
        let mut s = *self.in_line(k);
        if let Some((turn, mean)) = self.turn(k).zip(s.mean()) {
            // a Delay is minus the phase, so half a period is a negative one
            let sign = if k == Kind::Delay.index() { -1 } else { 1 };
            let shown = |x: i64| sign * in_turn(sign * x, turn);
            let whole = s.max - s.min >= turn;
            (s.mean_q, s.rem) = (mean, 0);
            for x in [&mut s.cur, &mut s.mean_q, &mut s.min, &mut s.max] {
                if *x != NO_CUR {
                    *x = shown(*x);
                }
            }
            if whole {
                (s.min, s.max) = (1 - turn / 2, turn / 2);
            }
        }
        s
    }

    /// The number of resets so far (wrapping): see the field.
    pub fn resets(&self) -> u8 {
        self.resets
    }

    /// The last push renewed the value of `kind`.
    pub fn renewed(&self, kind: Kind) -> bool {
        self.power_new || !kind.is_power()
    }

    pub fn stamp(&self) -> u32 {
        self.stamp
    }

    /// The stamp as of the last `latch_shown` / `clear`: the redraw key of the Stats panel and the
    /// Trend labels.
    pub fn shown_stamp(&self) -> u32 {
        self.shown_stamp
    }

    /// The panels show the values of now: the next redraw key changes iff a push or reset happened
    /// since the last latch.
    pub fn latch_shown(&mut self) {
        self.shown_stamp = self.stamp;
    }

    /// Reset all statistics (Clear all).
    #[inline(never)] // one copy
    pub fn clear(&mut self) {
        self.kinds = [KindStats::EMPTY; Kind::COUNT];
        self.tone_ps = None;
        self.resets = self.resets.wrapping_add(1);
        self.stamp = self.stamp.wrapping_add(1);
        self.shown_stamp = self.stamp; // a reset shows at once
    }

    /// The Math key of the last `track`; None = a channel, or no call yet.
    pub fn math_key(&self) -> Option<MathKey> {
        self.key.filter(|k| k.1 == Source::Math).map(|k| (k.2, k.3))
    }

    /// Follow the shown measurement: a Setup, Source, Math or probe choice (`math`:
    /// `UserSettings::math_packed` while the Source is Math, else 0) different from the last call
    /// resets; true = reset. A pan (another h_pos alone) does not: the signal and its settings are
    /// the same. Any probe change resets: Gain and the Math levels contain the probe factors, and
    /// a probe change is rare, so the simple rule costs nothing worth keeping.
    pub fn track(
        &mut self,
        setup: &crate::setup::Setup,
        source: Source,
        math: u8,
        probe: [Probe; 2],
    ) -> bool {
        let unpanned = crate::setup::Setup { h_pos_ps: 0, ..*setup };
        let key = Some((unpanned, source, math, probe));
        if self.key == key {
            return false;
        }
        self.key = key;
        self.clear();
        true
    }

    /// The period (ps) of the tone of the run `push` counts next; None = it has none, which changes
    /// nothing. A new tone resets the statistics of all kinds: the input is another signal, and an
    /// average over two frequencies describes neither.
    pub fn follow_tone(&mut self, period_ps: Option<NonZeroI64>) {
        if period_ps.is_none() || period_ps == self.tone_ps {
            return;
        }
        if self.tone_ps.is_some() {
            self.clear();
        }
        self.tone_ps = period_ps;
    }

    /// The step after which the values of kind `k` start again: 360 degrees of a Phase, the period
    /// of the tone of a Delay. None = the kind has no such step.
    fn turn(&self, k: usize) -> Option<i64> {
        match Kind::ALL.get(k)? {
            Kind::Phase => Some(360_000),
            Kind::Delay => self.tone_ps.map(NonZeroI64::get),
            _ => None,
        }
    }

    /// One finished run's values. `power_seq` = `Power::seq` of the power values among them: the
    /// power kinds (the last two) count each number once, also over a `clear`, and keep what they
    /// have in the pushes between. None = no power values.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // once per finished run
    pub fn push(&mut self, values: &[Option<Value>; Kind::COUNT], power_seq: Option<u32>) {
        self.power_new = power_seq.is_none() || power_seq != self.power_seq;
        self.power_seq = power_seq;
        let n = if self.power_new { Kind::COUNT } else { Kind::Apparent as usize };
        for (k, v) in values[..n].iter().enumerate() {
            let turn = self.turn(k);
            let s = &mut self.kinds[k];
            s.cur = NO_CUR;
            if let Some(x) = v.map(|v| raw(v).max(NO_CUR + 1)) {
                // counts in the turn nearest to the mean: +179.9 and -179.9 degrees are close
                let x = turn.map_or(x, |turn| s.mean_q + in_turn(x - s.mean_q, turn));
                s.cur = x;
                if s.count == 0 {
                    s.min = x;
                    s.max = x;
                } else {
                    s.min = s.min.min(x);
                    s.max = s.max.max(x);
                }
                // sum = q * n + rem; n' = n + 1, d = rem + x - q, q' = q + d / n', rem' = d % n'
                let n = i64::from(s.count) + 1;
                let d = x.checked_sub(s.mean_q).and_then(|d| d.checked_add(i64::from(s.rem)));
                if let (Some(d), true) = (d, n <= i64::from(i32::MAX)) {
                    s.mean_q += d / n;
                    (s.rem, s.count) = ((d % n) as i32, s.count + 1);
                }
            }
        }
        self.stamp = self.stamp.wrapping_add(1);
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}
