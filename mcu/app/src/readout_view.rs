//! Measure readout decisions of the measure tick: Math-source gating, the statistics push on a fresh run, the
//! MEAS_SHOW_MS latch, the chosen kinds, the Trend kind + range and the counter source. Plain inputs, no bus: the fw
//! keeps the stats snap and the bus reads. Cold, own frames (fw memory.x T4).
use fpgamap::{
    fe::Channel,
    hold::{Hold, trend_scaled},
    measure::{self, Kind, Stats, StatsRaw, Update, Value},
    shadow::MeasShadow,
    start::Setup,
};
use ui::menu::{Setting, UserSettings};

/// Measurement readout refresh at most this often (readable digits; each refresh = one frame redraw + upload).
pub const MEAS_SHOW_MS: u32 = 500;
/// The readout's stored values: (Source, one value per kind; None = no value).
pub type Values = (usize, [Option<Value>; Kind::COUNT]);

/// No counter value for this long after a change of the channel's front end: the FPGA edge levels
/// follow the new signal after at most 16 ticks and the last pair with a false event is replaced 4
/// ticks later (671 ms).
pub const COUNTER_HOLD_MS: u32 = 700;
/// One tick of the FPGA stats block (2^22 clocks): a signal with a longer period replaces a wrong pair later, after up to 3 periods more.
const COUNTER_TICK_MS: u32 = 33;

/// Holds the counter readings of a channel back after a V/div, offset, coupling, invert, on/off, 20 MHz bandwidth
/// limit or probe change, and after a change between two samples of one channel and one of each (`AcqRegs::interleave`):
/// the second ADC lane then changes its input, and its first samples can be a false edge. The readings are blanked where they are read from the FPGA, so the screen and the USB replies follow the same rule.
pub struct CounterHold {
    /// Front end, 20 MHz bandwidth limit, probe factor and `interleave` of the last look; None = none yet (a hold starts with the first one).
    seen: [Option<(Channel, bool, u64, bool)>; 2],
    since: [u32; 2],
    /// Length of the running hold; 0 = none.
    hold_ms: [u32; 2],
    /// Period of the last shown reading (0 = none): the signal at the input is the same after the change.
    period_ms: [u32; 2],
}

impl CounterHold {
    pub const NEW: CounterHold =
        CounterHold { seen: [None; 2], since: [0; 2], hold_ms: [0; 2], period_ms: [0; 2] };

    /// Each pass: a changed channel (re)starts its hold; a hold that is over ends.
    #[inline(never)]
    pub fn track(&mut self, setup: &Setup, s: &UserSettings, ms: u32) {
        let interleave = setup.acq().regs().interleave;
        for ch in 0..2 {
            let now =
                Some((setup.ch[ch], setup.bw_limit[ch], u64::from(s.probe_factor(ch)), interleave));
            if self.seen[ch] != now {
                let period = self.period_ms[ch];
                self.seen[ch] = now;
                self.since[ch] = ms;
                self.hold_ms[ch] =
                    COUNTER_HOLD_MS + if period > COUNTER_TICK_MS { 3 * period } else { 0 };
            } else if ms.wrapping_sub(self.since[ch]) >= self.hold_ms[ch] {
                self.hold_ms[ch] = 0;
            }
        }
    }

    pub fn held(&self, ch: usize) -> bool {
        self.hold_ms[ch & 1] != 0
    }

    /// The reading of channel `ch` as the firmware may use it: 0 / 0 (no value) during a hold.
    pub fn filter(&mut self, ch: usize, raw: StatsRaw) -> StatsRaw {
        if self.held(ch) {
            return StatsRaw::default();
        }
        self.period_ms[ch & 1] = raw.ticks.checked_div(raw.events).unwrap_or(0)
            / (measure::COUNTER_CLOCK_HZ / 1000) as u32;
        raw
    }
}

/// What the screen last showed of the readout: the caches the redraw compare reads (held state .. statistics).
pub struct ReadoutShown {
    /// the held state the top bar last showed (a finished Single changes it without a key).
    pub held_shown: bool,
    /// the AC trigger-level marker follows the running mean of the trigger source
    pub trig_mean_shown: Option<i32>,
    pub meas_shown_at: u32,
    /// The shown frequency counter reading (time of the last refresh ms, trigger source, mHz).
    pub counter_shown: (u32, usize, Option<u64>),
    pub counter_hold: CounterHold,
    /// Hold = Mask: the counts (tested, failed) the readout shows; None = not in Mask.
    pub mask_shown: Option<(u32, u32)>,
    /// Last measurement values of the readout's source channel (channel, values; None = no value).
    pub meas_values: Values,
    /// Statistics of the readout source's kinds over the finished runs.
    pub meas_stats: Stats,
    /// Kinds (bit = `Kind::index`) a running data log writes; they are refreshed whether shown or not (0 = no log).
    pub log_mask: u16,
}

impl ReadoutShown {
    /// The empty readout as a constant: the boot installs it by a copy from flash into the owner
    /// slot (no stack temporary: the Stats and the value array are ~0.8 KB; the frame limit of the
    /// stack-frame budget check).
    pub const NEW: ReadoutShown = ReadoutShown {
        held_shown: false,
        trig_mean_shown: None,
        meas_shown_at: 0,
        counter_shown: (0, 0, None),
        counter_hold: CounterHold::NEW,
        mask_shown: None,
        meas_values: (0, [None; Kind::COUNT]),
        meas_stats: Stats::new(),
        log_mask: 0,
    };

    pub(crate) fn new() -> ReadoutShown {
        ReadoutShown::NEW
    }

    /// The statistics follow the Source (reset on a Setup / Source change); a fresh run pushes every kind. Every
    /// MEAS_SHOW_MS (while a measurement is chosen or the Trend is on) the Stats stamp latches and the chosen and the logged kinds' values
    /// are stored (a shown change redraws: ui::screen::dirty).
    #[inline(never)]
    pub fn readout(
        &mut self,
        s: &UserSettings,
        meas_last: &[Option<Update>; 2],
        math_take: Option<&MeasShadow>,
        setup: &Setup,
        ms: u32,
        fresh: bool,
    ) {
        let src = s.measure_source();
        self.meas_stats.track(setup, src);
        let unit = s.math_unit(setup);
        let u = source_update(src, s, setup, meas_last, math_take);
        let probe = [0, 1].map(|c| u64::from(s.probe_factor(c)));
        // Gain / Phase / Delay: CH2 against CH1 whatever the Source
        let value = |kind: Kind| match kind.is_pair() {
            true => measure::pair_value(meas_last, setup, probe, kind),
            false => measure::source_value(src, u.as_ref(), setup, unit, kind),
        };
        let fresh_values = fresh.then(|| Kind::ALL.map(value));
        if let Some(values) = &fresh_values {
            self.meas_stats.push(values);
        }
        let shown = s.measures_shown();
        let keep = shown | self.log_mask;
        if (keep != 0 || s.trend()) && ms.wrapping_sub(self.meas_shown_at) >= MEAS_SHOW_MS {
            self.meas_shown_at = ms;
            self.meas_stats.latch_shown();
            if keep != 0 {
                if self.meas_values.0 != src {
                    self.meas_values = (src, [None; Kind::COUNT]);
                }
                Kind::ALL
                    .iter()
                    .filter(|k| keep & 1 << k.index() != 0)
                    .for_each(|&k| {
                        self.meas_values.1[k.index()] = match &fresh_values {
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

/// Source Math reads `math_take` (ground 0, the Math item's unit) while the Math item is on and both channels
/// are; a channel reads its `meas_last` while it is on; else None ('-' for every value).
fn source_update(
    src: usize,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    math_take: Option<&MeasShadow>,
) -> Option<Update> {
    if src != measure::SOURCE_MATH {
        return meas_last[src].filter(|_| setup.ch[src].on);
    }
    math_take
        .filter(|_| s.measure_math() && setup.ch[0].on && setup.ch[1].on)
        .and_then(|t| Update::of(t.levels, t.timing, t.run_mean, Default::default()))
}

/// The Trend lane follows the statistics of the lowest chosen kind: a fresh value is pushed (restart = the
/// statistics were just reset) and the trace's range = the statistics' min / max (None = nothing chosen / no value).
#[inline(never)]
pub fn trend(hold: &mut Hold, stats: &Stats, s: &UserSettings, fresh: bool) {
    if !s.trend() || !hold.trend_owner() {
        return;
    }
    let chosen = s.measures();
    if chosen == 0 {
        return hold.set_trend_range(None);
    }
    let kind = chosen.trailing_zeros() as usize;
    let k = stats.kind(kind);
    if let (true, Some(cur)) = (fresh, k.cur) {
        hold.trend_push(kind as u8, trend_scaled(kind, cur), k.count == 1);
    }
    hold.set_trend_range(
        (k.count > 0).then(|| (trend_scaled(kind, k.min), trend_scaled(kind, k.max))),
    );
}

/// Frequency counter: every MEAS_SHOW_MS while Counter is on, `shown` = (time, trigger source, mHz of its stats events /
/// ticks) is refreshed. `hold`: a held source channel shows no value at once, and its first value right after the hold.
#[inline(never)]
pub fn counter(
    shown: &mut (u32, usize, Option<u64>),
    hold: &CounterHold,
    s: &UserSettings,
    setup: &Setup,
    meas_last: &[Option<Update>; 2],
    ms: u32,
) {
    let src = setup.trig_source as usize & 1;
    if s.get(Setting::Counter) == 1 && hold.held(src) {
        *shown = (ms.wrapping_sub(MEAS_SHOW_MS), src, None);
    } else if s.get(Setting::Counter) == 1 && ms.wrapping_sub(shown.0) >= MEAS_SHOW_MS {
        *shown = (
            ms,
            src,
            meas_last[src]
                .filter(|_| setup.ch[src].on)
                .and_then(|u| measure::counter_milli_hz(&u.stats)),
        );
    }
}

#[cfg(test)]
#[path = "readout_view_tests.rs"]
mod tests;
