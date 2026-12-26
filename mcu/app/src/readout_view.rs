//! Measure readout decisions of the measure tick: Math-source gating, the statistics push on a
//! fresh run, the MEAS_SHOW_MS latch, the chosen kinds, the Trend kind + range and the counter
//! source. Plain inputs, no bus: the fw keeps the stats snap and the bus reads. Cold, own frames.
use fpgamap::take_run::RunMeas;
use scope_core::channel::ChannelId;
use scope_core::{
    fe::Channel,
    hold::{Hold, MaskCounts, trend_scaled},
    measure::{self, Kind, LevelUnit, Source, Stats, StatsRaw, Update, Value},
    setup::Setup,
};
use ui::menu::UserSettings;
use ui::screen::{CounterShown, MeasShown};

mod cold;

/// Measurement readout refresh at most this often (readable digits; each refresh = one frame
/// redraw + upload).
pub const MEAS_SHOW_MS: u32 = 500;

/// No counter value for this long after a change of the channel's front end: the FPGA edge levels
/// follow the new signal after at most 16 ticks and the last pair with a false event is replaced 4
/// ticks later (671 ms).
pub const COUNTER_HOLD_MS: u32 = 700;
/// One tick of the FPGA stats block (2^22 clocks): a signal with a longer period replaces a wrong
/// pair later, after up to 3 periods more.
const COUNTER_TICK_MS: u32 = 33;

/// The longest hold: the widest `ticks` the register table holds is 2^27 clocks = 1074 ms (the
/// FPGA pairs only up to 2^26 clocks = 537 ms, so a real hold is at most 700 + 3 x 537 = 2.3
/// s). `track` adds 3 periods to `COUNTER_HOLD_MS`; the sum stays a few seconds and in u32
/// (APP-84).
const _: () = assert!(
    COUNTER_HOLD_MS as u64
        + 3 * (fpgamap::regs::TICKS_CH[0].mask() / (measure::CLOCK_HZ as u64 / 1000))
        <= 4_000
);

/// Holds the counter readings of a channel back after a V/div, offset, coupling, invert, on/off, 20
/// MHz bandwidth limit or probe change, and after a change between two samples of one channel and
/// one of each (`AcqRegs::interleave`): the second ADC lane then changes its input, and its first
/// samples can be a false edge. The readings are blanked where they are read from the FPGA, so the
/// screen and the USB replies follow the same rule.
pub struct CounterHold {
    /// Front end, 20 MHz bandwidth limit, probe factor and `interleave` of the last look; None =
    /// none yet (a hold starts with the first one).
    seen: [Option<(Channel, bool, u64, bool)>; 2],
    since: [u32; 2],
    /// Length of the running hold; 0 = none.
    hold_ms: [u32; 2],
    /// Period of the last shown reading (0 = none): the signal at the input is the same after the
    /// change.
    period_ms: [u32; 2],
}

impl CounterHold {
    pub const NEW: CounterHold =
        CounterHold { seen: [None; 2], since: [0; 2], hold_ms: [0; 2], period_ms: [0; 2] };

    pub fn held(&self, ch: ChannelId) -> bool {
        self.hold_ms[ch.index()] != 0
    }

    /// The reading of channel `ch` as the firmware may use it: 0 / 0 (no value) during a hold.
    pub fn filter(&mut self, ch: ChannelId, raw: StatsRaw) -> StatsRaw {
        if self.held(ch) {
            return StatsRaw::default();
        }
        self.period_ms[ch.index()] =
            raw.ticks.checked_div(raw.events).unwrap_or(0) / (measure::CLOCK_HZ / 1000);
        raw
    }
}

/// What the screen last showed of the readout: the caches the redraw compare reads (held state ..
/// statistics).
pub struct ReadoutShown {
    /// the held state the top bar last showed (a finished Single changes it without a key).
    held: bool,
    /// the AC trigger-level marker follows the running mean of the trigger source
    trig_mean: Option<i32>,
    counter: CounterShown,
    counter_hold: CounterHold,
    /// Hold = Mask: the counts the readout shows; None = not in Mask.
    mask: Option<MaskCounts>,
    /// Last measurement values of the readout's Source.
    meas: MeasShown,
    /// Statistics of the readout source's kinds over the finished runs.
    stats: Stats,
    /// Kinds (bit = `Kind::index`) a running data log writes; they are refreshed whether shown or
    /// not (0 = no log).
    log_mask: u32,
}

/// What the measure tick brings to the statistics and the Trend.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
pub enum Fresh {
    /// No new result of the Measure Source.
    No,
    /// A new result of the Source beside older ones of the channels: nothing new for the power
    /// kinds, which need all three of one run.
    Source,
    /// New results for every kind.
    All,
}

/// The new value is the shown one; true = it differs from the last (the caller redraws).
#[inline]
fn show<T: PartialEq>(shown: &mut T, now: T) -> bool {
    let changed = *shown != now;
    *shown = now;
    changed
}

impl ReadoutShown {
    /// The empty readout as a constant: the boot installs it by a copy from flash into the owner
    /// slot (no stack temporary: the Stats and the value array are ~0.8 KB; the frame limit of the
    /// stack-frame budget check).
    pub const NEW: ReadoutShown = ReadoutShown {
        held: false,
        trig_mean: None,
        counter: CounterShown::NEW,
        counter_hold: CounterHold::NEW,
        mask: None,
        meas: MeasShown::NEW,
        stats: Stats::new(),
        log_mask: 0,
    };

    pub(crate) fn new() -> ReadoutShown {
        ReadoutShown::NEW
    }

    /// The held state of the top bar; true = it changed.
    #[inline]
    pub fn show_held(&mut self, held: bool) -> bool {
        show(&mut self.held, held)
    }

    /// The mean the AC trigger-level marker follows (None = DC); true = it changed.
    #[inline]
    pub fn show_trig_mean(&mut self, mean: Option<i32>) -> bool {
        show(&mut self.trig_mean, mean)
    }

    /// The counts (failed, tested) of Hold = Mask, None = another Hold; true = they changed.
    #[inline]
    pub fn show_mask(&mut self, counts: Option<MaskCounts>) -> bool {
        show(&mut self.mask, counts)
    }

    /// The shown mask counts.
    #[inline]
    pub fn mask(&self) -> Option<MaskCounts> {
        self.mask
    }

    #[inline]
    pub fn counter(&self) -> &CounterShown {
        &self.counter
    }

    /// The hold of the counter readings: the measure tick tracks it and filters what it reads.
    #[inline]
    pub fn counter_hold(&mut self) -> &mut CounterHold {
        &mut self.counter_hold
    }

    #[inline]
    pub fn meas(&self) -> &MeasShown {
        &self.meas
    }

    #[inline]
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Clear all resets the measurement statistics.
    #[inline]
    pub fn clear_stats(&mut self) {
        self.stats.clear();
    }

    /// The kinds a running data log writes (0 = no log).
    #[inline]
    pub fn set_log_mask(&mut self, kinds: u32) {
        self.log_mask = kinds;
    }

    /// The counter reading's refresh (`counter`), after `readout`.
    #[inline]
    pub fn refresh_counter(
        &mut self,
        s: &UserSettings,
        setup: &Setup,
        meas_last: &[Option<Update>; 2],
        ms: u32,
    ) {
        counter(&mut self.counter, &self.counter_hold, s, setup, meas_last, ms);
    }

    /// The statistics follow the Source (reset on a Setup / Source change); a fresh run pushes
    /// every kind. Every MEAS_SHOW_MS (while a measurement is chosen or the Trend is on) the Stats
    /// stamp latches and the chosen and the logged kinds' values are stored (a shown change
    /// redraws: ui::screen::dirty).
    #[inline(never)]
    pub fn readout(
        &mut self,
        s: &UserSettings,
        meas_last: &[Option<Update>; 2],
        math_take: Option<&RunMeas>,
        setup: &Setup,
        ms: u32,
        fresh: Fresh,
    ) {
        let src = s.measure_source();
        let probe = ChannelId::each(|c| s.probe(c));
        // the values of another Math choice are no statistics of this one, and have another unit
        let math = (src == Source::Math).then(|| (s.math_packed(), probe));
        if self.stats.math_key() != math {
            self.meas.values = [None; Kind::COUNT];
        }
        self.stats.track(setup, src, math.map_or(0, |m| m.0), probe);
        let u = source_update(src, s, setup, meas_last, math_take);
        // Gain / Phase / Delay: CH2 against CH1 whichever channel is the Source; a Math source has
        // none (its statistics count the measurements of the Math stream)
        let value = |kind: Kind| match src {
            Source::Math => math_value(kind, s, setup, meas_last, u.as_ref()?),
            Source::Channel(_) if kind.is_pair() => {
                measure::pair_value(meas_last, setup, probe, kind)
            }
            Source::Channel(ch) => measure::value(u.as_ref()?, setup, ch, kind),
        };
        let fresh_values = (fresh != Fresh::No).then(|| Kind::ALL.map(value));
        if let Some(values) = &fresh_values {
            self.stats.push(values, fresh == Fresh::All);
        }
        let shown = s.measures_shown();
        let keep = shown | self.log_mask;
        if (keep != 0 || s.trend()) && ms.wrapping_sub(self.meas.at_ms) >= MEAS_SHOW_MS {
            self.meas.at_ms = ms;
            self.stats.latch_shown();
            if keep != 0 {
                if self.meas.source != src {
                    self.meas.source = src;
                    self.meas.values = [None; Kind::COUNT];
                }
                Kind::ALL.iter().filter(|k| keep & 1 << k.index() != 0).for_each(|&k| {
                    self.meas.values[k.index()] = match &fresh_values {
                        Some(values) => values[k.index()],
                        None => value(k),
                    }
                });
            }
        }
    }
}

impl Default for ReadoutShown {
    fn default() -> Self {
        Self::new()
    }
}

/// Source Math reads `math_take` (ground 0, the Math item's unit) while the Math item is on and
/// both channels are; a channel reads its `meas_last` while it is on; else None ('-' for every
/// value).
pub(crate) fn source_update(
    src: Source,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    math_take: Option<&RunMeas>,
) -> Option<Update> {
    if let Source::Channel(ch) = src {
        return meas_last[ch.index()].filter(|_| setup.ch[ch.index()].on);
    }
    math_take
        .filter(|_| s.measure_math() && setup.ch[0].on && setup.ch[1].on)
        .and_then(|t| Update::of(t.levels, t.timing, t.run_mean, Default::default()))
}

/// The value of `kind` with Measure Source Math (`math` = its `source_update`), the one way for the
/// readout and SCPI. The power kinds need one voltage and one current probe: other products have no
/// apparent power.
pub(crate) fn math_value(
    kind: Kind,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    math: &Update,
) -> Option<Value> {
    let unit = s.math_unit(setup)?;
    if !kind.is_power() {
        measure::math_value(math, setup, unit, kind)
    } else if s.math_level_unit() == LevelUnit::Watt {
        measure::power_value(meas_last, setup, unit, kind)
    } else {
        None
    }
}

/// The Trend lane follows the statistics of the lowest chosen kind: a fresh value is pushed (a
/// reset of the statistics empties the ring first) and the trace's range = the statistics' min /
/// max (None = nothing chosen / no value).
#[inline(never)]
pub fn trend(hold: &mut Hold, stats: &Stats, s: &UserSettings, setup: &Setup, fresh: Fresh) {
    // before every return: a reset empties the ring even while no kind is chosen or Trend is off
    hold.trend_follow_resets(stats.resets());
    if !s.trend() || !hold.trend_owner() {
        return;
    }
    let chosen = s.measures();
    if chosen == 0 {
        return hold.set_trend_range(None);
    }
    let kind = chosen.trailing_zeros() as usize;
    let k = stats.kind(kind);
    let unit = s.math_unit(setup).filter(|_| s.measure_source() == Source::Math);
    let of_kind = Kind::ALL[kind.min(Kind::COUNT - 1)];
    let scaled = |raw| trend_scaled(of_kind, raw, unit);
    let new = fresh > if of_kind.is_power() { Fresh::Source } else { Fresh::No };
    if let (true, Some(cur)) = (new, k.cur()) {
        hold.trend_push(kind as u8, scaled(cur), false);
    }
    // the ring's points are of its own kind: a chosen kind without points (no value yet since the
    // ring took another kind) shows an empty lane, never the other kind's points on this kind's
    // scale
    let range = k.min().zip(k.max()).filter(|_| hold.trend_has_points_of(kind as u8));
    hold.set_trend_range(range.map(|(min, max)| (scaled(min), scaled(max))));
}

/// Frequency counter: every MEAS_SHOW_MS while Counter is on, `shown` (the mHz = the
/// source's stats events / ticks) is refreshed. `hold`: a held source channel shows no value at
/// once, and its first value right after the hold.
#[inline(never)]
fn counter(
    shown: &mut CounterShown,
    hold: &CounterHold,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    ms: u32,
) {
    let ch = setup.trig_source;
    if s.counter_on() && hold.held(ch) {
        *shown = CounterShown { at_ms: ms.wrapping_sub(MEAS_SHOW_MS), ch, milli_hz: None };
    } else if s.counter_on() && ms.wrapping_sub(shown.at_ms) >= MEAS_SHOW_MS {
        let milli_hz = meas_last[ch.index()]
            .filter(|_| setup.ch[ch.index()].on)
            .and_then(|u| measure::counter_milli_hz(&u.stats));
        *shown = CounterShown { at_ms: ms, ch, milli_hz };
    }
}

#[cfg(test)]
#[path = "readout_view_tests.rs"]
mod tests;
