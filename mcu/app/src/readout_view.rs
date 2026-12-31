//! Measure readout decisions of the measure tick: Math-source gating, the statistics push on a
//! fresh run, the MEAS_SHOW_MS latch, the chosen kinds, the Trend kind + range and the counter
//! source. Plain inputs, no bus: the fw keeps the stats snap and the bus reads. Cold, own frames.
use fpgamap::take_run::MathMeas;
use scope_core::chan_math::OpChoice;
use scope_core::channel::ChannelId;
use scope_core::{
    fe::Channel,
    hold::{Hold, MaskCounts, trend_scaled},
    measure::{self, Kind, LevelBlocks, LevelUnit, Power, Source, Stats, StatsRaw, Update, Value},
    setup::Setup,
};
use ui::menu::UserSettings;
use ui::screen::{CounterShown, MeasShown};

mod cold;

/// Measurement readout refresh at most this often (readable digits; each refresh is one frame
/// redraw and upload).
pub const MEAS_SHOW_MS: u32 = 500;

/// A counter reading counts after a few seconds whatever the rows read (1122 + 2 x 34 + 3 x 537 =
/// 2801 ms).
const _: () = assert!(measure::counter_settled_ms(u32::MAX, measure::LEVELS_FALSE_MS) <= 4_000);

/// What the counter readings of a channel depend on.
#[derive(Clone, Copy, PartialEq)]
struct InputSetup {
    front_end: Channel,
    bw_limit: bool,
    probe_factor: u64,
    /// The `ch_enable` that both ADC lanes sample, None = one lane each.
    joined: Option<u16>,
}

/// The counter readings that belong to the record of generation `gen`, measured as number `seq`.
#[derive(Clone, Copy)]
struct RecordCounters {
    gen: u32,
    seq: u32,
    stats: [StatsRaw; 2],
}

/// Holds the counter readings of a channel back after a V/div, offset, coupling, invert, on/off, 20
/// MHz bandwidth limit or probe change, and after a change of the channel that both ADC lanes
/// sample (`AcqRegs::interleave`; none = one lane each): a lane then changes its input, and its
/// first samples can be a false edge. The readings are blanked where they are read from the FPGA,
/// so the screen and the USB replies follow the same rule.
pub struct CounterHold {
    /// The setup of the last look, None = none yet (a hold starts with the first one).
    seen: [Option<InputSetup>; 2],
    since: [u32; 2],
    /// Length of the running hold; 0 = none.
    hold_ms: [u32; 2],
    /// Period of the last shown reading (0 = none): the signal at the input is the same after the
    /// change.
    period_ms: [u32; 2],
    /// The FPGA's count of latched pairs as last read (None = the image has none), and when (the
    /// change, until it is read after it).
    latches: [Option<u8>; 2],
    read_ms: [u32; 2],
    /// The FPGA was seen to latch a pair of the new signal (`StatsRaw::counter_replaced`).
    replaced: [bool; 2],
    levels: [LevelBlocks; 2],
    /// The last readings that `filter` gave.
    last: [StatsRaw; 2],
    /// The readings as they were when a record was measured (`of_record`).
    record: Option<RecordCounters>,
}

impl CounterHold {
    pub const NEW: CounterHold = CounterHold {
        seen: [None; 2],
        since: [0; 2],
        hold_ms: [0; 2],
        period_ms: [0; 2],
        latches: [None; 2],
        read_ms: [0; 2],
        replaced: [false; 2],
        levels: [LevelBlocks::NEW; 2],
        last: [StatsRaw { events: 0, ticks: 0, extremes: None }; 2],
        record: None,
    };

    pub fn last(&self) -> &[StatsRaw; 2] {
        &self.last
    }

    /// The usable readings of the time when the record of generation `gen` was measured as number
    /// `seq`: the last ones for a new measurement, but a held record keeps those of its first one,
    /// because the input may change after the STOP.
    pub fn of_record(&mut self, gen: u32, seq: u32, held: bool) -> [StatsRaw; 2] {
        let kept = self.record.filter(|r| r.gen == gen && (held || r.seq == seq));
        let stats = kept.map_or(self.last, |r| r.stats);
        self.record = Some(RecordCounters { gen, seq, stats });
        stats
    }

    /// The ms of the last change of each channel's front end.
    pub fn changed_ms(&self) -> &[u32; 2] {
        &self.since
    }

    pub fn held(&self, ch: ChannelId) -> bool {
        self.hold_ms[ch.index()] != 0
    }

    /// The usable reading of channel `ch`: 0 / 0 (none) and no extremes in a hold: the block they
    /// are of can have begun before the change. After it the extremes as read, the counter as
    /// `StatsRaw::counter_unsure` until it is replaced or settled (`measure::counter_settled_ms`).
    /// Without a count of latched pairs a steady one counts at once, also one of false events.
    /// `latches` = the count of latched pairs of the same snapshot: another count is another pair,
    /// also one of the same value.
    pub fn filter(
        &mut self,
        ch: ChannelId,
        raw: StatsRaw,
        latches: Option<u8>,
        ms: u32,
    ) -> StatsRaw {
        let c = ch.index();
        let before = core::mem::replace(&mut self.latches[c], latches);
        let before_ms = core::mem::replace(&mut self.read_ms[c], ms).wrapping_sub(self.since[c]);
        self.levels[c].read(&raw, before, latches, ms.wrapping_sub(self.since[c]));
        if before.zip(latches).is_some_and(|(then, now)| then != now) {
            self.replaced[c] |= raw.counter_replaced(before_ms, self.levels[c].false_until_ms());
        }
        self.last[ch.index()] = self.usable(ch, raw, ms);
        self.last[ch.index()]
    }

    fn usable(&mut self, ch: ChannelId, raw: StatsRaw, ms: u32) -> StatsRaw {
        if self.held(ch) {
            return StatsRaw::default();
        }
        let since_ms = ms.wrapping_sub(self.since[ch.index()]);
        let false_until_ms = self.levels[ch.index()].false_until_ms();
        let settled =
            since_ms >= measure::counter_settled_ms(self.period_ms[ch.index()], false_until_ms);
        let steady = self.latches[ch.index()].is_none()
            && raw.counter_steady()
            && since_ms >= measure::counter_passed_ms(self.period_ms[ch.index()]);
        if !(steady || self.replaced[ch.index()] || settled) {
            return StatsRaw { events: 0, ..raw };
        }
        self.period_ms[ch.index()] =
            raw.ticks.checked_div(raw.events).unwrap_or(0) / (measure::CLOCK_HZ / 1000);
        raw
    }
}

/// What the screen shows of the readout: the values its redraw compare reads.
pub struct ReadoutShown {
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

impl ReadoutShown {
    /// The empty readout as a constant: the boot installs it by a copy from flash into the owner
    /// slot (no stack temporary: the Stats and the value array are ~0.8 KB; the frame limit of the
    /// stack-frame budget check).
    pub const NEW: ReadoutShown = ReadoutShown {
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

    /// The counts (failed, tested) of Hold = Mask, None = another Hold.
    #[inline]
    pub fn show_mask(&mut self, counts: Option<MaskCounts>) {
        self.mask = counts;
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

    /// The counter reading's refresh (`counter`), after the tick's `CounterHold::filter`.
    #[inline]
    pub fn refresh_counter(&mut self, s: &UserSettings, setup: &Setup, loop_held: bool, ms: u32) {
        counter(&mut self.counter, &self.counter_hold, s, setup, loop_held, ms);
    }

    /// The statistics follow the Source (reset on a Setup / Source change); a fresh run pushes
    /// every kind. Every MEAS_SHOW_MS (while a measurement is chosen or the Trend is on) the Stats
    /// stamp latches and the chosen and the logged kinds' values are stored (a shown change
    /// redraws: ui::screen::dirty). The other kinds have no value.
    #[inline(never)]
    pub fn readout(
        &mut self,
        s: &UserSettings,
        meas_last: &[Option<Update>; 2],
        math_take: Option<&MathMeas>,
        setup: &Setup,
        ms: u32,
        fresh: bool,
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
        let power = math_take.and_then(|t| t.power.as_ref());
        // Gain / Phase / Delay: CH2 against CH1 whichever channel is the Source; a Math source has
        // none (its statistics count the measurements of the Math stream)
        let value = |kind: Kind| match src {
            Source::Math => math_value(kind, s, setup, power, u.as_ref()?),
            Source::Channel(_) if kind.is_pair() => {
                measure::pair_value(meas_last, setup, probe, kind)
            }
            Source::Channel(ch) => measure::value(u.as_ref()?, setup, ch, kind),
        };
        let fresh_values = fresh.then(|| Kind::ALL.map(value));
        if let Some(values) = &fresh_values {
            self.stats.follow_tone(measure::pair_period_ps(meas_last, setup));
            self.stats.push(values, power.map(|p| p.seq));
        }
        let shown = s.measures_shown();
        let keep = shown | self.log_mask;
        // a kind marked again later must not show the value it had before
        for k in Kind::ALL.iter().filter(|k| keep & 1 << k.index() == 0) {
            self.meas.values[k.index()] = None;
        }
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

/// Source Math reads `math_take` (ground 0, the Math item's unit) while the Math item is on, both
/// channels are and none that the op reads is at its rail in that record (`MathMeas::at_rail`); a
/// channel reads its `meas_last` while it is on; else None ('-' for every value). Edges made of an
/// alias are no edges of the result: Math has the `aliased_in_math` of the channels the op reads.
pub(crate) fn source_update(
    src: Source,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    math_take: Option<&MathMeas>,
) -> Option<Update> {
    if let Source::Channel(ch) = src {
        return meas_last[ch.index()].filter(|_| setup.ch[ch.index()].on);
    }
    let reads = OpChoice::of(s.math_packed())?.op().reads();
    let is_alias = |c: usize| reads[c] && meas_last[c].is_some_and(|u| u.aliased_in_math);
    math_take
        .filter(|t| s.measure_math() && setup.ch[0].on && setup.ch[1].on && !t.at_rail)
        .and_then(|t| Update::of(t.run.levels, t.run.timing, t.run.run_mean, Default::default()))
        .map(|u| Update { aliased: is_alias(0) || is_alias(1), ..u })
}

/// The value of `kind` with Measure Source Math (`math` = its `source_update`), the one way for the
/// readout and SCPI, `power` = the power values beside it. The power kinds need one voltage and one
/// current probe: other products have no apparent power.
pub(crate) fn math_value(
    kind: Kind,
    s: &UserSettings,
    setup: &Setup,
    power: Option<&Power>,
    math: &Update,
) -> Option<Value> {
    let unit = s.math_unit(setup)?;
    if !kind.is_power() {
        measure::math_value(math, setup, unit, kind)
    } else if s.math_level_unit() == LevelUnit::Watt {
        power?.value(unit, kind)
    } else {
        None
    }
}

/// The Trend lane follows the statistics of the lowest chosen kind: a fresh value is pushed (a
/// reset of the statistics empties the ring first) and the trace's range = the statistics' min /
/// max (None = nothing chosen / no value).
#[inline(never)]
pub fn trend(hold: &mut Hold, stats: &Stats, s: &UserSettings, setup: &Setup, fresh: bool) {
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
    let k = stats.in_line(kind);
    let unit = s.math_unit(setup).filter(|_| s.measure_source() == Source::Math);
    let of_kind = Kind::ALL[kind.min(Kind::COUNT - 1)];
    let scaled = |raw| trend_scaled(of_kind, raw, unit);
    if let (true, Some(cur)) = (fresh && stats.renewed(of_kind), k.cur()) {
        hold.trend_push(kind as u8, scaled(cur), false);
    }
    // the ring's points are of its own kind: a chosen kind without points (no value yet since the
    // ring took another kind) shows an empty lane, never the other kind's points on this kind's
    // scale
    let range = k.min().zip(k.max()).filter(|_| hold.trend_has_points_of(kind as u8));
    hold.set_trend_range(range.map(|(min, max)| (scaled(min), scaled(max))));
}

/// Frequency counter: every MEAS_SHOW_MS while Counter is on, `shown` (the mHz = the source's stats
/// events / ticks) is refreshed. The FPGA counts without a record, so a slow time base or a trigger
/// that does not come still has a value. `hold`: a held source channel, or an unsure reading, shows
/// no value at once, and the first value right after it: none is of the front end before a change.
/// `loop_held` (`LoopHold::held`) shows none in the same way.
#[inline(never)]
fn counter(
    shown: &mut CounterShown,
    hold: &CounterHold,
    s: &UserSettings,
    setup: &Setup,
    loop_held: bool,
    ms: u32,
) {
    let ch = setup.trig_source;
    let reading = &hold.last()[ch.index()];
    if s.counter_on() && (loop_held || hold.held(ch) || reading.counter_unsure()) {
        *shown = CounterShown { at_ms: ms.wrapping_sub(MEAS_SHOW_MS), ch, milli_hz: None };
    } else if s.counter_on() && ms.wrapping_sub(shown.at_ms) >= MEAS_SHOW_MS {
        let on = setup.ch[ch.index()].on;
        let milli_hz = on.then(|| measure::counter_milli_hz(reading)).flatten();
        *shown = CounterShown { at_ms: ms, ch, milli_hz };
    }
}

#[cfg(test)]
#[path = "readout_view_tests.rs"]
mod tests;
