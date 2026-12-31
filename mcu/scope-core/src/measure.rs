//! Automatic measurements from the levels and the timing of the record (`meas_stream`) and from the
//! FPGA's frequency counter, which counts independently of the timebase.
//!
//! Times of the record are in 1/256 of a step, one step = one sample of the channel, so the step
//! period is 1 / `AcqDerived::rate_milli_sps`. Amplitudes are ADC codes (1 code = 1 screen pixel)
//! relative to the screen centre; level values count from the channel's GND marker
//! (`Setup::ch[c].pos`). The arithmetic is integer with rounding (`milli_code_to_uv` truncates
//! toward zero, up to 1 uV).
use crate::chan_math::Unit as MathUnit;
use crate::channel::ChannelId;
use crate::meas_stream::{SUB, SignalLevels, Sums, TimingResult};
use crate::text::Signed;
use crate::user::Probe;

mod cold;
mod counter;
mod stats;
pub use cold::{Power, pair_gain, pair_period_ps, pair_value};
pub use counter::{
    COUNTED_CODES, COUNTER_CLEAR_MS, COUNTER_EMPTY_MS, COUNTER_HOLD_MS, LEVEL_BLOCK_MS,
    LEVELS_FALSE_MS, LevelBlocks, counter_passed_ms, counter_settled_ms, counter_wait_ms,
};
pub use stats::{KindStats, MathKey, Stats};

/// Sample period in ps x rate in mSa/s: 1e12 ps per s x 1e3 mSa per Sa (period_ps = PS_MILLI_SPS /
/// rate_milli_sps).
const PS_MILLI_SPS: u64 = 1_000_000_000_000_000;

/// Lowest and highest sample of a channel in one finished level block of the FPGA (268 ms at the
/// full sample rate, whatever the timebase), as signed codes. A block without a sample (CH2 while
/// CH1 has both ADC lanes) has 0 and 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extremes {
    pub min: i8,
    pub max: i8,
}

/// One channel's FPGA counter and level block of the last snap_stats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatsRaw {
    /// Rising events in the counter window after the first and clocks from the first to the last
    /// (widths: the register table).
    pub events: u32,
    pub ticks: u32,
    /// None = the FPGA image has no row for them, or a change of the front end is too recent.
    pub extremes: Option<Extremes>,
}

/// The FPGA core clock (8 ns): the stats counter ticks (f = events x 1e9 / (ticks x 8 ns)), the
/// serial trigger's bit period and the auto timeout count it. u32: the bit period divides in u32;
/// the u64 users widen it.
pub const CLOCK_HZ: u32 = 125_000_000;

/// Frequency in mHz of the reciprocal counter (stats events / ticks: rising events after the first
/// over the clocks between the first and the last; SINGLE counts both lanes, ticks stay clocks).
/// Independent of the timebase (window ~67 ms, longer for slow signals); None without two events.
pub fn counter_milli_hz(s: &StatsRaw) -> Option<u64> {
    if s.events == 0 || s.ticks == 0 {
        return None;
    }
    // the product fits u64 for every value of the events rows (checked at compile time in
    // stats_regs)
    Some(u64::from(s.events) * (u64::from(CLOCK_HZ) * 1000) / u64::from(s.ticks))
}

/// A take time in 1/256 measure steps -> ps at `rate_milli_sps`; None for a negative time, no rate
/// or past u64. u64 only (no u128 division in the hot flash): the step is a whole number of ps at
/// every rate (8000 x div / samples per clock, acq::AcqDerived::rate_milli_sps), and an 8191-step
/// time at the slowest step (4e12 ps) x 256 still fits.
pub fn sub_steps_ps(sub: i64, rate_milli_sps: u64) -> Option<u64> {
    if sub < 0 || rate_milli_sps == 0 {
        return None;
    }
    Some((sub as u64).checked_mul(PS_MILLI_SPS / rate_milli_sps)? / SUB as u64)
}

/// Period in ps (>= 2 rising edges in the record), with the resolution of the whole record: the
/// division by the number of periods comes last, split into quotient and remainder so that a long
/// record at a slow rate stays in u64.
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub fn period_ps(t: &TimingResult, rate_milli_sps: u64) -> Option<u64> {
    let (span, periods) = t.periods()?;
    let step_ps = PS_MILLI_SPS.checked_div(rate_milli_sps)?;
    let sub_ps = (span / periods).checked_mul(step_ps)? + span % periods * step_ps / periods;
    Some(sub_ps / SUB as u64).filter(|&p| p > 0)
}

/// Mean interval length in ps (widths, 10 % / 90 % edge times); None without a complete interval.
pub fn interval_ps(s: Sums, rate_milli_sps: u64) -> Option<u64> {
    sub_steps_ps(s.mean()?, rate_milli_sps)
}

/// The shortest Rise or Fall that is a time, in sample intervals of a record: Sample, then PEAK. A
/// PEAK record is timed on the middles of its (min, max) pairs, two sample intervals each
/// (`Timing::of`), so an edge far shorter than a pair can read as two pairs and more.
pub const EDGE_LIMIT_SAMPLES: [u64; 2] = [2, 6];

/// Rise and Fall are times of an edge from this one on (ps): `EDGE_LIMIT_SAMPLES` of a record of
/// `setup`. A shorter one tells where the samples lie on the edge, not how long the edge is
/// (`below_edge_limit`).
pub fn edge_limit_ps(setup: &crate::setup::Setup) -> u64 {
    let a = setup.acq().derive();
    EDGE_LIMIT_SAMPLES[usize::from(a.peak_active())] * a.sample_ps()
}

/// True for a Rise or Fall below `limit_ps` (`edge_limit_ps`): only the limit is known of it, which
/// the screen shows with "<" before it; SCPI answers it and the data log writes it as the number.
pub fn below_edge_limit(k: Kind, v: Value, limit_ps: u64) -> bool {
    matches!((k, v), (Kind::Rise | Kind::Fall, Value::Ps(ps)) if ps < limit_ps)
}

/// Milli-codes relative to the trace position -> uV at `vdiv_uv` per division.
#[inline(never)] // one copy
pub fn milli_code_to_uv(milli_code: i64, vdiv_uv: u64) -> i64 {
    milli_code * vdiv_uv as i64 / (i64::from(crate::fe::PX_PER_DIV) * 1000)
}

/// Shortest window of the FPGA running mean (TRIG_MEAN_CH1 / _CH2): 2^22 clocks of 8 ns, used for
/// 0.4 s after a change of the front end; else 2^25 clocks, so a bound made from the short window
/// holds for both (`fpga/scope` module `trigger`). Every full-rate
/// sample (the raw stream after offset, clamp, gain, saturation = the record's code domain),
/// floored to a signed 8-bit code.
pub const RUN_MEAN_PS: u64 = 33_554_432_000;
const _: () = assert!(RUN_MEAN_PS == (1 << 22) * 8_000);

/// Half-width widening (milli-codes) of the running-mean bound for a periodic record of `pkpk`
/// codes and period `period_ps`: the window holds a partial period r < P, adding at most a x b x P
/// / pkpk <= pkpk x P / 4 code-ps (a = top - mean, b = mean - base) to its sum. Capped at 2^28
/// (beyond any code; also where pkpk x 1000 x P leaves u64).
pub fn run_mean_margin_milli(pkpk: u8, period_ps: u64) -> i32 {
    const CAP: u64 = 1 << 28;
    let margin = (u64::from(pkpk) * 1000)
        .checked_mul(period_ps)
        .map_or(CAP, |n| n.div_ceil(4 * RUN_MEAN_PS));
    margin.min(CAP) as i32
}

/// One channel's measurement of one record: the MCU take (levels, timing) + the FPGA counter at
/// that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    /// Record levels (take read 0): extremes, top / base, exact sum and sum of squares of the
    /// codes.
    pub levels: SignalLevels,
    /// Edges and widths (take read 1); None = flat record (top == base: no edges to time).
    pub timing: Option<TimingResult>,
    /// The FPGA running mean of this channel (TRIG_MEAN, codes) captured with the take of this
    /// record (fpgamap `capture_run_means`: a held record keeps the mean of its first take); None =
    /// not captured. It covers `RUN_MEAN_PS` or more, up to 2^26 clocks before that take:
    /// maybe another signal
    /// than the record.
    pub run_mean: Option<i8>,
    /// FPGA reciprocal counter of the last snap.
    pub stats: StatsRaw,
    /// The edges are those of an alias (`Update::judge_alias`): no frequency and no times.
    pub aliased: bool,
    /// The same of this channel in the record of the Math values, which can be a newer one; false
    /// with a channel source.
    pub aliased_in_math: bool,
}

impl Update {
    /// The height of the signal in codes, the noise included, that this record at
    /// `rate_milli_sps` shows; None for a record shorter than the period of the FPGA counter: the
    /// part of a slow edge in it is low, whatever the signal. The counter counts signals of 16
    /// codes and more, so without a count the signal is a low one (or slower than about 2 Hz).
    pub fn height(&self, rate_milli_sps: u64) -> Option<u8> {
        counter_milli_hz(&self.stats)
            .is_none_or(|f| u64::from(self.levels.n).saturating_mul(f) >= rate_milli_sps)
            .then(|| self.levels.pkpk())
    }

    /// From one channel's take results of the newest record, its running mean and its counter; None
    /// without levels (no finished read 0).
    pub fn of(
        levels: Option<SignalLevels>,
        timing: Option<TimingResult>,
        run_mean: Option<i8>,
        stats: StatsRaw,
    ) -> Option<Update> {
        let levels = levels.filter(|l| l.n > 0)?;
        Some(Update { levels, timing, run_mean, stats, aliased: false, aliased_in_math: false })
    }

    /// `mean_gnd_milli_code` for a ground `pos` and a sample rate (the Math stream has ground 0).
    pub fn mean_milli_code_at(&self, rate_milli_sps: u64, pos: i32) -> i32 {
        let (take, moved) = self.mean_parts(rate_milli_sps, pos);
        take + moved
    }

    /// The mean of the take and what the running-mean bound adds to it (milli-codes): 0 where the
    /// running mean is not of the signal in the record (`run_mean_is_of_the_record`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // once per finished run
    fn mean_parts(&self, rate_milli_sps: u64, pos: i32) -> (i32, i32) {
        let take = self.levels.mean_milli(pos);
        let (Some(rm), Some(period)) = (self.run_mean, self.longest_period_ps(rate_milli_sps))
        else {
            return (take, 0);
        };
        let margin = run_mean_margin_milli(self.levels.pkpk(), period);
        let lo = (i32::from(rm) - pos) * 1000 - margin;
        let moved = take.clamp(lo, lo + 1000 + 2 * margin) - take;
        let same_signal = moved == 0 || self.run_mean_is_of_the_record(take, moved, pos);
        (take, if same_signal { moved } else { 0 })
    }

    /// RMS in milli-codes about the ground `pos`, of the same signal as `mean_milli_code_at`, so
    /// never below that mean.
    #[inline(never)]
    pub fn rms_milli_code_at(&self, rate_milli_sps: u64, pos: i32) -> u32 {
        let (take, moved) = self.mean_parts(rate_milli_sps, pos);
        self.levels.rms_milli(pos, moved).max((take + moved).unsigned_abs())
    }

    /// Frequency in mHz from the record's rising edges: periods per time from the first to the
    /// last; None without two or past u64 (1e12 mSa/s x 256 x half of `LevelHistogram::MAX_N`
    /// periods fit).
    pub fn freq_milli_hz(&self, rate_milli_sps: u64) -> Option<u64> {
        let (span, periods) = self.timing?.periods()?;
        Some(rate_milli_sps.checked_mul(SUB as u64 * periods)? / span)
    }

    #[cfg_attr(target_os = "none", optimize(size))] // once per finished run
    pub fn period_ps(&self, rate_milli_sps: u64) -> Option<u64> {
        period_ps(&self.timing?, rate_milli_sps)
    }

    /// Duty cycle in 1/1000 from the mean high and low widths.
    pub fn duty_permille(&self) -> Option<u32> {
        self.timing?.duty_permille()
    }
}

/// The automatic measurement types (manual p19; order = ui::menu::MEASURE_TYPES, the menu Type
/// option index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Freq,
    Period,
    /// Top - base.
    Amp,
    Min,
    Max,
    PkPk,
    Mean,
    Rms,
    Rise,
    Fall,
    PosWidth,
    NegWidth,
    /// CH2 / CH1 at the generator frequency (tone.rs; milli-dB), whatever the Source.
    Gain,
    /// Phase of CH2 relative to CH1 at the generator frequency (milli-degrees; positive = CH2
    /// leads).
    Phase,
    /// CH1 -> CH2 delay from that phase (ps, signed: positive = CH2 later; within half a period).
    Delay,
    /// High width / period in 1/1000 (the stream's mean high and low widths); appended after the
    /// pair types so every bit of a saved measures mask keeps its type.
    Duty,
    /// RMS of CH1 x RMS of CH2 of a voltage and a current: `Power::value`.
    Apparent,
    /// Mean of the Math product over `Apparent`: `Power::value`.
    PowerFactor,
}

impl Kind {
    /// Number of measurement types (`ALL.len()`; the per-kind arrays and the ui drift test use it).
    pub const COUNT: usize = 18;

    /// The position of `self` in `ALL` (= the ui::menu::MEASURE_TYPES index, bit k of the measures
    /// mask).
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Every kind in `index` order; the const asserts below hold `COUNT` and the order to it.
    pub const ALL: [Kind; Kind::COUNT] = [
        Kind::Freq,
        Kind::Period,
        Kind::Amp,
        Kind::Min,
        Kind::Max,
        Kind::PkPk,
        Kind::Mean,
        Kind::Rms,
        Kind::Rise,
        Kind::Fall,
        Kind::PosWidth,
        Kind::NegWidth,
        Kind::Gain,
        Kind::Phase,
        Kind::Delay,
        Kind::Duty,
        Kind::Apparent,
        Kind::PowerFactor,
    ];

    /// A two-channel kind (CH2 against CH1, `pair_value`): not a value of one Source.
    pub const fn is_pair(self) -> bool {
        matches!(self, Kind::Gain | Kind::Phase | Kind::Delay)
    }

    /// A kind of the Math product of a voltage and a current (`Power::value`).
    pub const fn is_power(self) -> bool {
        matches!(self, Kind::Apparent | Kind::PowerFactor)
    }

    /// A level (its values are `Value::Uv`, of AxB `Value::Product`).
    pub const fn is_level(self) -> bool {
        use Kind::{Amp, Max, Mean, Min, PkPk, Rms};
        matches!(self, Amp | Min | Max | PkPk | Mean | Rms)
    }
}

const _: () = {
    assert!(Kind::PowerFactor as usize + 1 == Kind::COUNT, "COUNT = the last kind's index + 1");
    let mut k = 0;
    while k < Kind::COUNT {
        assert!(Kind::ALL[k].index() == k, "ALL in index order");
        k += 1;
    }
};

/// One measured value: levels in uV at the BNC (the caller applies the probe factor), times in ps,
/// frequency in mHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Uv(i64),
    Ps(u64),
    MilliHz(u64),
    /// Gain in milli-dB.
    MilliDb(i64),
    /// Phase in milli-degrees.
    MilliDeg(i64),
    /// A signed time (Delay) in ps.
    SignedPs(i64),
    /// Duty in 1/1000 (shown as percent).
    Permille(i64),
    /// A level of AxB at the probe tips in nano-units (nW, nV^2, nA^2: the `LevelUnit`).
    Product(i64),
    /// Apparent power at the probe tips in nVA.
    NanoVa(i64),
    /// Power factor in 1/1000 (shown as a plain ratio), -1000..=1000.
    PowerFactor(i64),
}

/// The unit of a Source's levels (`Kind::is_level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelUnit {
    /// `Value::Uv` in the unit of this probe, times its factor.
    Probe(Probe),
    /// `Value::Product` of a voltage and a current.
    Watt,
    /// `Value::Product` of two voltages.
    SquareVolt,
    /// `Value::Product` of two currents.
    SquareAmpere,
}

impl LevelUnit {
    pub fn text(self) -> &'static str {
        match self {
            LevelUnit::Probe(p) => p.unit().text(),
            LevelUnit::Watt => "W",
            LevelUnit::SquareVolt => "V^2",
            LevelUnit::SquareAmpere => "A^2",
        }
    }
}

/// The value of measurement `k` on channel `ch` from its last update; None = no value ('-' on the
/// screen: no edges, no complete interval, or the edges of an alias). Levels count from the
/// channel's GND marker (codes are screen-centre relative, the offset DAC carries the position).
pub fn value(u: &Update, setup: &crate::setup::Setup, ch: ChannelId, k: Kind) -> Option<Value> {
    let c = ch.index();
    let vdiv = u64::from(crate::fe::vdiv_uv(setup.ch[c].range));
    value_scaled(
        u,
        setup.acq().derive().rate_milli_sps(),
        setup.ch[c].pos,
        MathUnit::Uv(vdiv),
        false,
        k,
    )
}

/// The value of measurement `k` of the Math stream (take::MATH_LANE): ground 0, 1 div = `unit`. Add
/// / Sub: uV at the probe tip (the unit includes the probe factor: `UserSettings::math_level_unit`
/// has factor 1). Mul: `Value::Product`; the time kinds are as for a channel.
pub fn math_value(
    u: &Update,
    setup: &crate::setup::Setup,
    unit: MathUnit,
    k: Kind,
) -> Option<Value> {
    // The Math stream of a PEAK record is the band that holds the result, not the result: no RMS of
    // it, and no mean of A x B. The other ops are linear: the mean of the bounds holds.
    if matches!((unit, k), (_, Kind::Rms) | (MathUnit::Product(_), Kind::Mean))
        && setup.acq().derive().peak_active()
    {
        return None;
    }
    value_scaled(u, setup.acq().derive().rate_milli_sps(), 0, unit, true, k)
}

/// The Measure Source: an input channel or the Math stream.
#[derive(Clone, Copy, Debug, Eq)]
pub enum Source {
    Channel(ChannelId),
    Math,
}

/// Written out: one compare of the number, where the derived one compares variant and channel in
/// every hot caller.
impl PartialEq for Source {
    fn eq(&self, other: &Source) -> bool {
        self.index() == other.index()
    }
}

impl Source {
    pub const CH1: Self = Self::Channel(ChannelId::Ch1);
    pub const CH2: Self = Self::Channel(ChannelId::Ch2);

    /// The number a console line shows for the source, the place of its Source menu option.
    pub const fn index(self) -> u8 {
        match self {
            Self::Channel(ch) => ch as u8,
            Self::Math => 2,
        }
    }
}

/// The readout value of measurement `k` of the Measure Source `source` (`u` = that source's update,
/// None = nothing measured: '-' for every kind; `math_unit` = the Math item's unit, None = the Math
/// item is Off: '-').
pub fn source_value(
    source: Source,
    u: Option<&Update>,
    setup: &crate::setup::Setup,
    math_unit: Option<MathUnit>,
    k: Kind,
) -> Option<Value> {
    let u = u?;
    match source {
        Source::Channel(ch) => value(u, setup, ch, k),
        Source::Math => math_value(u, setup, math_unit?, k),
    }
}

/// The nano-units one milli-code of a product with the unit `Product(per_div)` stands for (exact:
/// `chan_math::VDIV_STEP_UV`); up to 4e12, so a value of 1648 codes stays in i64.
pub fn product_step(per_div: u64) -> i64 {
    per_div as i64 / (i64::from(crate::fe::PX_PER_DIV) * 1000)
}

/// The value core: ground `pos` (codes), `unit` = one division. A Math trace easily leaves the code
/// span (a product 16 div for two full-screen signals): its extremes and, when top or base is at
/// the limit, its levels and times are None then (`math`: the source is Math, not a channel); its
/// mean and RMS count the clipped part. A channel at its rail (`Rail`) has Freq and Period only.
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
fn value_scaled(
    u: &Update,
    rate: u64,
    pos: i32,
    unit: MathUnit,
    math: bool,
    k: Kind,
) -> Option<Value> {
    let level = |milli_codes: i64| {
        Some(match unit {
            MathUnit::Uv(v) => Value::Uv(milli_code_to_uv(milli_codes, v)),
            MathUnit::Product(v) => Value::Product(milli_codes * product_step(v)),
        })
    };
    let codes = |n: i64| level(n * 1000);
    let l = &u.levels;
    // one code, as `SignalLevels::clipped` asks it of both extremes
    let code_clipped = |c: i8| math && (c == i8::MIN || c == i8::MAX);
    let gnd = i64::from(pos);
    match k {
        Kind::Freq | Kind::Period if u.aliased => None,
        Kind::Freq => Some(Value::MilliHz(u.freq_milli_hz(rate)?)),
        Kind::Period => Some(Value::Ps(u.period_ps(rate)?)),
        // an overdriven channel: the signal goes on past every level of the record
        _ if !math && l.at_rail() => None,
        Kind::Amp if code_clipped(l.top) || code_clipped(l.base) => None,
        Kind::Min if code_clipped(l.min) => None,
        Kind::Max if code_clipped(l.max) => None,
        Kind::PkPk if code_clipped(l.min) || code_clipped(l.max) => None,
        Kind::Amp => codes(i64::from(l.top) - i64::from(l.base)),
        Kind::Min => codes(i64::from(l.min) - gnd),
        Kind::Max => codes(i64::from(l.max) - gnd),
        Kind::PkPk => codes(i64::from(l.pkpk())),
        Kind::Mean => level(i64::from(u.mean_milli_code_at(rate, pos))),
        Kind::Rms => level(i64::from(u.rms_milli_code_at(rate, pos))),
        Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth | Kind::Duty
            if u.aliased || code_clipped(l.top) || code_clipped(l.base) =>
        {
            None
        }
        Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth => {
            let t = u.timing.as_ref()?;
            let times = match k {
                Kind::Rise => t.rise_times(),
                Kind::Fall => t.fall_times(),
                Kind::PosWidth => t.high_widths(),
                _ => t.low_widths(),
            };
            Some(Value::Ps(interval_ps(times?, rate)?))
        }
        Kind::Duty => Some(Value::Permille(i64::from(u.duty_permille()?))),
        Kind::Gain | Kind::Phase | Kind::Delay | Kind::Apparent | Kind::PowerFactor => None,
    }
}

/// Console report of one update (fw `MEAS? <1|2>`, one line <= 158 bytes): f = frequency mHz, T =
/// period ps, d = duty permille, m / r = mean / RMS in uV at the probe tip (channel V/div x the
/// factor of `probe`), lv = top / base, mm = record min / max (codes), pp = max - min (codes), n =
/// rising edges, ev / tk = counter events / ticks, rm = the running mean captured with the take
/// (codes, screen-centre relative), g = the GND marker (position, codes): m lies in [(rm - g)
/// code - margin, (rm - g + 1) code + margin] when the record has a period (or PEAK pairs that tell
/// of missed cycles, `Update::longest_period_ps`) and rm is of the same signal
/// (`Update::run_mean_is_of_the_record`), bx = min / max of the FPGA's level block (codes,
/// `Extremes`). '-' = no value.
// Use: console MEAS? only.
pub fn report<W: core::fmt::Write>(
    w: &mut W,
    ch: ChannelId,
    u: &Update,
    setup: &crate::setup::Setup,
    probe: Probe,
) -> core::fmt::Result {
    let rate = setup.acq().derive().rate_milli_sps();
    let vdiv =
        u64::from(crate::fe::vdiv_uv(setup.ch[ch.index()].range)) * u64::from(probe.factor());
    let opt = |w: &mut W, key: &str, v: Option<u64>| match v {
        Some(v) => {
            write!(w, " {key}=")?;
            crate::text::write_dec(w, v, 0)
        }
        None => write!(w, " {key}=-"),
    };
    let l = &u.levels;
    write!(w, "MEAS{}", ch.index() + 1)?;
    opt(w, "f", u.freq_milli_hz(rate))?;
    opt(w, "T", u.period_ps(rate))?;
    opt(w, "d", u.duty_permille().map(u64::from))?;
    // m and r count from the channel's GND marker
    let mean_uv = milli_code_to_uv(i64::from(u.mean_gnd_milli_code(setup, ch)), vdiv);
    // RMS in milli-codes around the GND marker
    let rms_uv =
        milli_code_to_uv(i64::from(u.rms_milli_code_at(rate, setup.ch[ch.index()].pos)), vdiv);
    w.write_str(" m=")?;
    crate::text::rounded(w, mean_uv, 0, 0)?;
    w.write_str(" r=")?;
    crate::text::rounded(w, rms_uv, 0, 0)?;
    write!(
        w,
        " lv={}/{} mm={}/{} pp={} n={} ev={} tk={}",
        Signed(l.top.into()),
        Signed(l.base.into()),
        Signed(l.min.into()),
        Signed(l.max.into()),
        u32::from(l.pkpk()),
        u.timing.map_or(0, |t| t.rising),
        u.stats.events,
        u.stats.ticks
    )?;
    match u.run_mean {
        Some(rm) => write!(w, " rm={}", Signed(rm.into()))?,
        None => write!(w, " rm=-")?,
    }
    write!(w, " g={}", Signed(setup.ch[ch.index()].pos))?;
    match u.stats.extremes {
        Some(x) => write!(w, " bx={}/{}", Signed(x.min.into()), Signed(x.max.into())),
        None => w.write_str(" bx=-"),
    }
}

/// A value as one i64 for the statistics: uV at the BNC, ps, mHz, nano-units of a product, nVA.
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
pub fn raw(v: Value) -> i64 {
    match v {
        Value::Uv(x) | Value::Product(x) => x,
        Value::Ps(x) | Value::MilliHz(x) => x.min(i64::MAX as u64) as i64,
        Value::MilliDb(x) | Value::MilliDeg(x) | Value::SignedPs(x) | Value::Permille(x) => x,
        Value::NanoVa(x) | Value::PowerFactor(x) => x,
    }
}

/// The kinds of one `SHADOWM? <ch> stats <page>` reply: page p = the chosen types (bit k of `mask`)
/// number 3p..3p+2.
pub fn stats_page(mask: u32, page: usize) -> impl Iterator<Item = usize> {
    chosen(mask).map(|(k, _)| k).skip(page * 3).take(3)
}

/// The measurement type names, Kind::ALL order: the Measure > Type list entries
/// (ui::menu::MEASURE_TYPES and MEASURE_LIST read this table) and the readout labels.
/// List entry and readout label of a type are one name. Peak-to-peak is "Pk-pk" ("Pk" as the FFT
/// peak; the GEN "Vpp" is a unit, so no "Vpp" name); amplitude is "Ampl" as the GEN field ("Amp" is
/// the DMM's current function). The build of ui::measure_view checks that every "<name>:<widest
/// value>" fits its cell, `names_fit_the_list_and_widest_is_the_widest_value` there that every name
/// fits the list.
pub const TYPE_NAMES: [&str; Kind::COUNT] = [
    "Freq", "Period", "Ampl", "Min", "Max", "Pk-pk", "Mean", "RMS", "Rise", "Fall", "+PW", "-PW",
    "Gain", "Phase", "Delay", "Duty", "VA", "PF",
];

/// The chosen types' kinds, in order.
pub fn chosen(mask: u32) -> impl Iterator<Item = (usize, Kind)> {
    Kind::ALL.into_iter().enumerate().filter(move |(k, _)| mask & 1 << k != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timebase::Tb;
    extern crate std;
    use std::vec::Vec;

    fn levels(min: i8, max: i8, top: i8, base: i8, n: u32, sum: i64, sq: u64) -> SignalLevels {
        SignalLevels {
            n,
            min,
            max,
            top,
            base,
            rest: None,
            sum,
            sq,
            tone: None,
            rail: crate::meas_stream::Rail::HIGHEST,
        }
    }

    #[test]
    fn counter_frequency_from_events_and_ticks() {
        let s = |events, ticks| StatsRaw { events, ticks, extremes: None };
        assert_eq!(counter_milli_hz(&s(0, 0)), None, "no event at all");
        assert_eq!(counter_milli_hz(&s(5, 0)), None);
        assert_eq!(counter_milli_hz(&s(0, 1000)), None);
        // counter window: P = 1000 clocks -> 125 kHz; 1 kHz: 66 events over 66 x 125000 clocks
        assert_eq!(counter_milli_hz(&s(8388, 8_388_000)), Some(125_000_000));
        assert_eq!(counter_milli_hz(&s(66, 66 * 125_000)), Some(1_000_000));
        // 10 MHz: 838860 events of 12.5 clocks
        assert_eq!(counter_milli_hz(&s(838_860, 10_485_750)), Some(10_000_000_000));
        // widest counters do not overflow
        assert_eq!(counter_milli_hz(&s(0x3FF_FFFF, 0x7FF_FFFF)), Some(62_499_999_534));
    }

    #[test]
    fn times_from_sub_steps() {
        let rate = 1_000_000_000_000; // 1 GSa/s in mSa/s: step = 1000 ps
        assert_eq!(sub_steps_ps(256, rate), Some(1000));
        assert_eq!(sub_steps_ps(128, rate), Some(500), "1/256-step resolution kept");
        assert_eq!(sub_steps_ps(-1, rate), None);
        assert_eq!(sub_steps_ps(256, 0), None);
        // the step is a whole number of ps at every timebase, one or two channels, every depth (u64
        // math exact)
        for tb in Tb::ALL {
            for (on, depth) in
                [([true, true], crate::acq::Depth::K4), ([true, false], crate::acq::Depth::K8)]
            {
                let mut s = crate::setup::Setup { tb, depth, ..Default::default() };
                s.ch[0].on = on[0];
                s.ch[1].on = on[1];
                let r = s.acq().derive().rate_milli_sps();
                assert_eq!(PS_MILLI_SPS % r, 0, "tb {tb:?} rate {r}");
            }
        }
        // slowest rate (0.25 Sa/s = 250 mSa/s), longest record: no overflow
        assert_eq!(sub_steps_ps(8191 * 256, 250), Some(8191 * 4_000_000_000_000));
        let t = TimingResult {
            rising: 11,
            first_rise: 0,
            last_rise: 10 * 100 * 256,
            ..Default::default()
        };
        assert_eq!(period_ps(&t, rate), Some(100_000), "10 periods of 100 steps");
        assert_eq!(period_ps(&TimingResult { rising: 1, ..t }, rate), None, "one edge: no period");
        assert_eq!(interval_ps(Sums { sum: 3 * 100 * 256, count: 3 }, rate), Some(100_000));
        assert_eq!(interval_ps(Sums { sum: 300, count: 0 }, rate), None);
    }

    /// Few samples per period: the reading keeps the resolution of the whole record, not that of
    /// one period.
    #[test]
    fn frequency_and_period_use_the_whole_record() {
        const RATE: u64 = 125_000_000_000; // 125 MSa/s in mSa/s
        for f_hz in [30_000_000u64, 40_000_000, 12_345_678] {
            let step = core::f64::consts::TAU * f_hz as f64 / 125e6;
            let pops: Vec<u16> = (0..8000)
                .map(|n| (80.0 * (step * f64::from(n) + 0.3).sin()).round() as i16 as u16)
                .collect();
            let mut l = crate::meas_stream::LevelHistogram::default();
            l.add(&pops);
            let l = l.finish().unwrap();
            let mut t =
                crate::meas_stream::Timing::new(crate::meas_stream::Thresholds::of(&l).unwrap());
            t.add(&crate::meas_stream::kept_codes(&pops));
            let u = Update::of(Some(l), Some(t.finish()), None, StatsRaw::default()).unwrap();
            let (f, p) = (u.freq_milli_hz(RATE).unwrap(), u.period_ps(RATE).unwrap());
            assert!(f.abs_diff(f_hz * 1000) <= f_hz / 10, "{f_hz} Hz reads {f} mHz");
            assert!(
                p.abs_diff(1_000_000_000_000 / f_hz) <= 1 + 100_000_000 / f_hz,
                "{f_hz} Hz: period {p} ps"
            );
        }
        // more periods x rate than u64 holds: no value, never a wrong one
        let past = TimingResult { rising: 100_001, last_rise: 1 << 40, ..TimingResult::default() };
        let l = levels(-80, 80, 80, -80, 100, 0, 0);
        let u = Update::of(Some(l), Some(past), None, StatsRaw::default()).unwrap();
        assert_eq!(u.freq_milli_hz(1 << 50), None);
        // the longest measured record at the slowest rate: every product stays in u64
        let t = TimingResult {
            rising: 16_384,
            first_rise: 0,
            last_rise: 65_532 * 256,
            ..Default::default()
        };
        assert_eq!(period_ps(&t, 250), Some(16_000_000_000_000));
    }

    /// Close to half the sample rate whole cycles stay inside the hysteresis band and are not
    /// counted (60 MHz at 125 MSa/s gave 55.0 MHz), and above it the signal folds back: no value
    /// instead of a wrong one, for the widths, the duty and the times of the edges between the same
    /// edges, too.
    #[test]
    fn frequency_near_half_the_sample_rate_is_not_shown() {
        const RATE: u64 = 125_000_000_000; // 125 MSa/s in mSa/s
        let read = |f_hz: u64| {
            let step = core::f64::consts::TAU * f_hz as f64 / 125e6;
            let pops: Vec<u16> = (0..8000)
                .map(|n| (80.0 * (step * f64::from(n) + 0.3).sin()).round() as i16 as u16)
                .collect();
            let mut l = crate::meas_stream::LevelHistogram::default();
            l.add(&pops);
            let l = l.finish().unwrap();
            let mut t =
                crate::meas_stream::Timing::new(crate::meas_stream::Thresholds::of(&l).unwrap());
            t.add(&crate::meas_stream::kept_codes(&pops));
            let u = Update::of(Some(l), Some(t.finish()), None, StatsRaw::default()).unwrap();
            [Kind::Freq, Kind::Period, Kind::PosWidth, Kind::NegWidth, Kind::Duty]
                .into_iter()
                .chain([Kind::Rise, Kind::Fall])
                .map(|k| value_scaled(&u, RATE, 0, MathUnit::Uv(1), false, k))
                .collect::<Vec<_>>()
        };
        for f_hz in [59_000_000, 60_000_000, 61_000_000, 65_000_000, 70_000_000] {
            assert_eq!(read(f_hz), [None; 7], "{f_hz} Hz");
        }
        let below = read(54_000_000);
        assert!(below.iter().all(Option::is_some), "below the limit: {below:?}");
        let Some(Value::MilliHz(f)) = below[0] else { panic!("{below:?}") };
        assert!(f.abs_diff(54_000_000_000) <= 5_400_000, "54 MHz reads {f} mHz");
    }

    /// A PEAK record whose pairs tell of missed cycles shows no time of its edges: a sine of 3.2
    /// steps per period, whose pair middles change with a period of 16.
    #[test]
    fn times_of_a_peak_record_with_missed_cycles_are_not_shown() {
        const RATE: u64 = 500_000_000;
        let read = |period: f64| {
            let at = |t: f64| (60.0 * (core::f64::consts::TAU * t / period).sin()).round() as i8;
            let codes: Vec<i8> = (0..2000)
                .flat_map(|k| {
                    let cell = || (0..16).map(|j| at(2.0 * f64::from(k) + f64::from(j) / 8.0));
                    [cell().min().unwrap(), cell().max().unwrap()]
                })
                .collect();
            let u = record_update(&codes, true, None);
            [
                Kind::Freq,
                Kind::Period,
                Kind::PosWidth,
                Kind::NegWidth,
                Kind::Duty,
                Kind::Rise,
                Kind::Fall,
            ]
            .map(|k| value_scaled(&u, RATE, 0, MathUnit::Uv(1), false, k))
        };
        assert_eq!(read(3.2), [None; 7]);
        assert!(read(25.3).iter().all(Option::is_some), "{:?}", read(25.3));
    }

    /// One rising edge gives no period; the width of that pulse is complete and stays.
    #[test]
    fn a_single_pulse_keeps_its_width() {
        const RATE: u64 = 125_000_000_000; // 125 MSa/s in mSa/s: a step = 8000 ps
        let pops: Vec<u16> =
            (0..4000).map(|n| if (1000..1002).contains(&n) { 80 } else { 0 }).collect();
        let mut l = crate::meas_stream::LevelHistogram::default();
        l.add(&pops);
        let l = l.finish().unwrap();
        let mut t =
            crate::meas_stream::Timing::new(crate::meas_stream::Thresholds::of(&l).unwrap());
        t.add(&crate::meas_stream::kept_codes(&pops));
        let u = Update::of(Some(l), Some(t.finish()), None, StatsRaw::default()).unwrap();
        let read = |k| value_scaled(&u, RATE, 0, MathUnit::Uv(1), false, k);
        assert_eq!(read(Kind::PosWidth), Some(Value::Ps(16_000)));
        assert_eq!([Kind::Freq, Kind::Period, Kind::NegWidth, Kind::Duty].map(read), [None; 4]);
    }

    /// No levels (read 0 not finished, empty record) = no update: the readout shows '-', not a zero
    /// level.
    #[test]
    fn update_needs_levels() {
        assert_eq!(Update::of(None, None, None, StatsRaw::default()), None);
        assert_eq!(
            Update::of(Some(levels(0, 0, 0, 0, 0, 0, 0)), None, Some(0), StatsRaw::default()),
            None
        );
        let l = levels(-1, 1, 1, -1, 2, 0, 2);
        assert_eq!(
            Update::of(Some(l), None, Some(-3), StatsRaw::default())
                .map(|u| (u.levels, u.run_mean)),
            Some((l, Some(-3)))
        );
    }

    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn report_fits_one_console_line() {
        struct Buf(std::string::String);
        impl core::fmt::Write for Buf {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.0.push_str(s);
                Ok(())
            }
        }
        // Worst case: every field at its widest (extremes -128, 8191-step record of 1-step periods,
        // longest widths, 26/27-bit counters, 10 V/div, slowest and fastest timebases, probe 10X).
        let n = 8191u32;
        let l = levels(-128, -128, -128, -128, n, -128 * i64::from(n), 128 * 128 * u64::from(n));
        let wide = Sums { sum: i64::from(n) * 256, count: 1 };
        let t = TimingResult {
            rising: n,
            first_rise: 0,
            last_rise: i64::from(n) * 256,
            high: wide,
            low: Sums { sum: 1, count: n },
            rise: wide,
            fall: wide,
            no_period: None,
        };
        let u = Update {
            aliased: false,
            aliased_in_math: false,
            levels: l,
            timing: Some(t),
            run_mean: Some(-128),
            stats: StatsRaw {
                events: 0x3FF_FFFF,
                ticks: 0x7FF_FFFF,
                extremes: Some(Extremes { min: -128, max: -128 }),
            },
        };
        let mut worst = 0;
        for tb in Tb::ALL {
            for range in [crate::fe::RANGE_MIN, crate::fe::RANGE_MAX] {
                for pos in [-128, 127] {
                    let mut setup = crate::setup::Setup::default();
                    setup.tb = tb;
                    setup.ch[1].range = range;
                    setup.ch[1].pos = pos;
                    for probe in [Probe::X1, Probe::X10] {
                        let mut b = Buf(std::string::String::new());
                        report(&mut b, ChannelId::Ch2, &u, &setup, probe).unwrap();
                        worst = worst.max(b.0.len());
                    }
                }
            }
        }
        assert!(worst <= 158, "{worst}"); // console::LINE_CAP 160 incl. "\r\n"
        // The 1-step periods above read no period ('-' for f, T, d). One period of the whole record
        // has the digits: the widest f, T and d of a real line.
        let measured = Update {
            timing: Some(TimingResult { rising: 2, last_rise: i64::from(n - 1) * 256, ..t }),
            ..u
        };
        for tb in [Tb::FASTEST, Tb::SLOWEST] {
            let mut setup = crate::setup::Setup::default();
            setup.tb = tb;
            let mut b = Buf(std::string::String::new());
            report(&mut b, ChannelId::Ch2, &measured, &setup, Probe::X10).unwrap();
            assert!(!b.0.contains("f=-") && !b.0.contains("T=-"), "tb {tb:?}: {}", b.0);
            assert!(b.0.len() <= 158, "tb {tb:?}: {}", b.0.len());
        }
        let flat = Update {
            aliased: false,
            aliased_in_math: false,
            levels: levels(0, 0, 0, 0, 100, 0, 0),
            timing: None,
            run_mean: None,
            stats: StatsRaw::default(),
        };
        let mut b = Buf(std::string::String::new());
        report(&mut b, ChannelId::Ch1, &flat, &crate::setup::Setup::default(), Probe::X1).unwrap();
        assert_eq!(b.0, "MEAS1 f=- T=- d=- m=0 r=0 lv=0/0 mm=0/0 pp=0 n=0 ev=0 tk=0 rm=- g=0 bx=-");
        // GND marker 1 div below centre, record mean at centre -> m = +1 div (GND-relative).
        let mut s = crate::setup::Setup::default();
        s.ch[0].pos = -crate::fe::PX_PER_DIV;
        let vdiv = i64::from(crate::fe::VDIV_UV[s.ch[0].range as usize]);
        let mut b = Buf(std::string::String::new());
        report(&mut b, ChannelId::Ch1, &flat, &s, Probe::X1).unwrap();
        assert!(b.0.contains(&std::format!(" m={vdiv} ")), "{}", b.0);
        // menu PROBE 10X -> m at the probe tip = 10 x the BNC value.
        let mut b = Buf(std::string::String::new());
        report(&mut b, ChannelId::Ch1, &flat, &s, Probe::X10).unwrap();
        assert!(b.0.contains(&std::format!(" m={} ", 10 * vdiv)), "{}", b.0);
    }

    #[test]
    fn values_per_kind() {
        // GND marker 1 div below centre; square of 400 samples: top +25 (40 %) / base -25 (60 %)
        // codes, extremes +27 / -26, 4 periods of 100 steps, high 40 / low 60 steps, edges 2 steps
        // each.
        let mut s = crate::setup::Setup::default();
        s.ch[1].pos = -25;
        let rate = s.acq().derive().rate_milli_sps();
        let step_ps = 1_000_000_000_000_000 / rate;
        let n = 400u32;
        let sum = 160 * 25 - 240 * 25; // mean -5 codes
        let raw_sq = (160 * 25 * 25 + 240 * 25 * 25) as u64; // sum of v^2
        let l = levels(-26, 27, 25, -25, n, sum, raw_sq);
        let st = |steps: i64, count: u32| Sums { sum: steps * 256 * i64::from(count), count };
        let t = TimingResult {
            rising: 5,
            first_rise: 0,
            last_rise: 400 * 256,
            high: st(40, 4),
            low: st(60, 4),
            rise: st(2, 4),
            fall: st(3, 4),
            no_period: None,
        };
        let u = Update {
            aliased: false,
            aliased_in_math: false,
            levels: l,
            timing: Some(t),
            run_mean: None,
            stats: StatsRaw::default(),
        };
        let vdiv = i64::from(crate::fe::VDIV_UV[s.ch[1].range as usize]);
        let v = |k| value(&u, &s, ChannelId::Ch2, k);
        assert_eq!(v(Kind::Freq), Some(Value::MilliHz(rate / 100)));
        assert_eq!(v(Kind::Period), Some(Value::Ps(100 * step_ps)));
        assert_eq!(v(Kind::Amp), Some(Value::Uv(2 * vdiv)));
        assert_eq!(v(Kind::Max), Some(Value::Uv(52 * vdiv / 25)), "GND-relative: 27 + 25 codes");
        assert_eq!(v(Kind::Min), Some(Value::Uv(-vdiv / 25)));
        assert_eq!(v(Kind::PkPk), Some(Value::Uv(53 * vdiv / 25)), "record max - min");
        assert_eq!(
            v(Kind::Mean),
            Some(Value::Uv(20 * vdiv / 25)),
            "mean -5 codes = 20 codes above GND"
        );
        // RMS around GND: sqrt(0.4 x 50^2) = 31.62 codes
        assert_eq!(v(Kind::Rms), Some(Value::Uv(milli_code_to_uv(31_622, vdiv as u64))));
        assert_eq!(v(Kind::Rise), Some(Value::Ps(2 * step_ps)));
        assert_eq!(v(Kind::Fall), Some(Value::Ps(3 * step_ps)), "fall is not rise");
        assert_eq!(v(Kind::PosWidth), Some(Value::Ps(40 * step_ps)));
        assert_eq!(v(Kind::NegWidth), Some(Value::Ps(60 * step_ps)));
        assert_eq!(u.duty_permille(), Some(400));
        assert_eq!(v(Kind::Duty), Some(Value::Permille(400)), "Duty = the stream's duty_permille");
        // No edges (flat record: no timing): no time values; levels stay.
        let flat = Update {
            aliased: false,
            aliased_in_math: false,
            levels: levels(3, 3, 3, 3, n, 3 * i64::from(n), 9 * u64::from(n)),
            timing: None,
            run_mean: None,
            stats: StatsRaw::default(),
        };
        for k in [Kind::Freq, Kind::Period, Kind::Rise, Kind::Fall, Kind::PosWidth, Kind::NegWidth]
        {
            assert_eq!(value(&flat, &s, ChannelId::Ch1, k), None, "{k:?}");
        }
        assert_eq!(
            value(&flat, &s, ChannelId::Ch1, Kind::Rms),
            Some(Value::Uv(milli_code_to_uv(
                3000,
                u64::from(crate::fe::VDIV_UV[s.ch[0].range as usize])
            )))
        );
        assert_eq!(Kind::ALL.len(), Kind::COUNT);
        assert!(
            Kind::ALL.iter().enumerate().all(|(i, k)| k.index() == i),
            "index = the position in ALL"
        );
    }

    /// The update of AxB over 8 periods of two sines of `div` divisions peak each, CH2 `phase_deg`
    /// behind CH1.
    fn product_of_sines(div: f64, phase_deg: f64) -> Update {
        use crate::chan_math::{Lane, Math, Op, PairStream, STAGE_POPS};
        let lane = Lane { pos: 0, vdiv_uv: 1_000_000 };
        let mut stream = PairStream::new(Math::new(Op::Mul, lane, lane), false);
        let mut levels = crate::meas_stream::LevelHistogram::of_math();
        let pop = |i: usize, deg: f64| {
            let t = i as f64 / 400.0 * std::f64::consts::TAU - deg.to_radians();
            u16::from((div * f64::from(crate::fe::PX_PER_DIV) * t.sin()).round() as i8 as u8)
        };
        for i in (0..3200).step_by(STAGE_POPS) {
            let a: Vec<u16> = (i..i + STAGE_POPS).map(|i| pop(i, 0.0)).collect();
            let mut b: Vec<u16> = (i..i + STAGE_POPS).map(|i| pop(i, phase_deg)).collect();
            stream.lane_a(&a);
            assert_eq!(stream.lane_b_pops(&mut b), STAGE_POPS);
            levels.add(&b);
        }
        Update::of(levels.finish(), None, None, StatsRaw::default()).unwrap()
    }

    /// The product of two sines within the screen leaves the code span (4 div each: 16 div); its
    /// mean and RMS are those of the whole product: A^2 / 2 in phase, 0 at 90 degrees, RMS A^2 x
    /// sqrt(3 / 8).
    #[test]
    fn a_product_beyond_the_code_span_keeps_its_mean_and_rms() {
        for div in [2.0, 3.0, 4.0] {
            let peak = div * div * 25_000.0; // milli-codes
            let u = product_of_sines(div, 0.0);
            let near = |got: f64, want: f64| (got - want).abs() <= 0.01 * peak;
            let mean = f64::from(u.levels.mean_milli(0));
            assert!(near(mean, peak / 2.0), "{div} div: mean {mean} of {peak}");
            let rms = f64::from(u.levels.rms_milli(0, 0));
            assert!(near(rms, peak * 0.375f64.sqrt()), "{div} div: RMS {rms} of {peak}");
            let mean = f64::from(product_of_sines(div, 90.0).levels.mean_milli(0));
            assert!(near(mean, 0.0), "{div} div at 90 degrees: mean {mean}");
        }
    }

    /// Math of a trace beyond the code span (A + B: two DC +3 div, 150 codes, clip at 127): the
    /// clip limit is no measured level for any operation.
    fn clipped_math_update() -> Update {
        let n = 400u32;
        let st = |steps: i64, count: u32| Sums { sum: steps * 256 * i64::from(count), count };
        let t = TimingResult {
            rising: 5,
            first_rise: 0,
            last_rise: 400 * 256,
            high: st(40, 4),
            low: st(60, 4),
            rise: st(2, 4),
            fall: st(2, 4),
            no_period: None,
        };
        let l = levels(0, 127, 127, 0, n, 63 * i64::from(n), 63 * 63 * u64::from(n));
        Update {
            aliased: false,
            aliased_in_math: false,
            levels: l,
            timing: Some(t),
            run_mean: None,
            stats: StatsRaw::default(),
        }
    }

    #[test]
    fn math_extremes_at_the_clip_limit_are_none_for_every_operation() {
        use crate::chan_math::Unit;
        let s = crate::setup::Setup::default();
        let u = clipped_math_update();
        for unit in [Unit::Uv(2_000_000), Unit::Product(4_000_000_000)] {
            for k in [Kind::Max, Kind::PkPk, Kind::Amp] {
                assert_eq!(math_value(&u, &s, unit, k), None, "{unit:?} {k:?}");
            }
            assert!(math_value(&u, &s, unit, Kind::Min).is_some(), "{unit:?}: min 0 is no clip");
            assert!(math_value(&u, &s, unit, Kind::Mean).is_some(), "{unit:?} mean");
        }
    }

    /// Measured: an overdriven channel ends at 118 to 122 codes, not at the code limit. A trace off
    /// the screen (100) and below the rail keeps its values.
    #[test]
    fn a_channel_at_the_rail_has_its_frequency_only() {
        let s = crate::setup::Setup::default();
        let mut u = clipped_math_update();
        let some = |u: &Update| Kind::ALL.map(|k| value(u, &s, ChannelId::Ch1, k).is_some());
        for (min, max) in [(0, 119), (-118, 0)] {
            u.levels = levels(min, max, max, min, 400, 0, 0);
            for (k, some) in Kind::ALL.into_iter().zip(some(&u)) {
                assert_eq!(some, matches!(k, Kind::Freq | Kind::Period), "{k:?} at {min}, {max}");
            }
        }
        u.levels = levels(-110, 110, 110, -110, 400, 0, 0);
        assert!(value(&u, &s, ChannelId::Ch1, Kind::Max).is_some());
    }

    #[test]
    fn math_times_at_clipped_levels_are_none_for_every_operation() {
        use crate::chan_math::Unit;
        let s = crate::setup::Setup::default();
        let u = clipped_math_update();
        for unit in [Unit::Uv(2_000_000), Unit::Product(4_000_000_000)] {
            for k in [Kind::Rise, Kind::Fall, Kind::PosWidth, Kind::NegWidth, Kind::Duty] {
                assert_eq!(math_value(&u, &s, unit, k), None, "{unit:?} {k:?}");
            }
            for k in [Kind::Freq, Kind::Period] {
                assert!(math_value(&u, &s, unit, k).is_some(), "{unit:?} {k:?} stay");
            }
        }
    }

    /// Two sines of 2 V amplitude, CH2 with a 1 V/A probe: the mean of AxB is the real power, 2.00
    /// W in phase and 0 at 90 degrees, also at 500 mV/div where the product (16 div) leaves the
    /// code span; its extremes read '-' there.
    #[test]
    fn mean_of_the_product_is_the_real_power() {
        use crate::chan_math::Unit;
        let s = crate::setup::Setup::default();
        for (vdiv_uv, div, max_known) in [(1_000_000u64, 2.0, true), (500_000, 4.0, false)] {
            let unit = Unit::Product(vdiv_uv / 1000 * vdiv_uv);
            let watts = |u: &Update, k| match math_value(u, &s, unit, k) {
                Some(Value::Product(nano)) => Some(nano as f64 / 1e9),
                None => None,
                v => panic!("{k:?}: {v:?}"),
            };
            let u = product_of_sines(div, 0.0);
            let mean = watts(&u, Kind::Mean).unwrap();
            assert!((mean - 2.0).abs() <= 0.04, "{vdiv_uv} uV/div: {mean} W");
            let rms = watts(&u, Kind::Rms).unwrap();
            assert!((rms - 6f64.sqrt()).abs() <= 0.05, "{vdiv_uv} uV/div: RMS {rms} W");
            for k in [Kind::Amp, Kind::Max, Kind::PkPk] {
                assert_eq!(watts(&u, k).is_some(), max_known, "{k:?} at {vdiv_uv} uV/div");
            }
            let mean = watts(&product_of_sines(div, 90.0), Kind::Mean).unwrap();
            assert!(mean.abs() <= 0.04, "{vdiv_uv} uV/div at 90 degrees: {mean} W");
        }
    }

    /// The Math source's values: ground 0 (the channel positions do not shift them), 1 div = the
    /// Math unit, the levels of AxB as `Value::Product`; Math Off (no unit) and no update = '-'.
    #[test]
    fn math_source_values() {
        use crate::chan_math::Unit;
        let mut s = crate::setup::Setup::default();
        s.ch[0].pos = -25; // not used by the Math stream
        let rate = s.acq().derive().rate_milli_sps();
        let step_ps = 1_000_000_000_000_000 / rate;
        let n = 400u32;
        // the square of values_per_kind (top +25, base -25, extremes +27 / -26, mean -5 codes),
        // ground 0 for Math
        let l = levels(
            -26,
            27,
            25,
            -25,
            n,
            160 * 25 - 240 * 25,
            (160 * 25 * 25 + 240 * 25 * 25) as u64,
        );
        let st = |steps: i64, count: u32| Sums { sum: steps * 256 * i64::from(count), count };
        let t = TimingResult {
            rising: 5,
            first_rise: 0,
            last_rise: 400 * 256,
            high: st(40, 4),
            low: st(60, 4),
            rise: st(2, 4),
            fall: st(2, 4),
            no_period: None,
        };
        let u = Update {
            aliased: false,
            aliased_in_math: false,
            levels: l,
            timing: Some(t),
            run_mean: None,
            stats: StatsRaw::default(),
        };
        let vdiv = 2_000_000u64; // the unit: 2 V per math division (Add / Sub at the probe tip)
        let m = |k| math_value(&u, &s, Unit::Uv(vdiv), k);
        assert_eq!(m(Kind::Amp), Some(Value::Uv(2 * vdiv as i64)));
        assert_eq!(
            m(Kind::Max),
            Some(Value::Uv(27 * vdiv as i64 / 25)),
            "ground 0: no position offset"
        );
        assert_eq!(m(Kind::Min), Some(Value::Uv(-26 * vdiv as i64 / 25)));
        assert_eq!(m(Kind::PkPk), Some(Value::Uv(53 * vdiv as i64 / 25)));
        assert_eq!(
            m(Kind::Mean),
            Some(Value::Uv(-5 * vdiv as i64 / 25)),
            "mean -5 codes around ground 0"
        );
        assert_eq!(
            m(Kind::Rms),
            Some(Value::Uv(milli_code_to_uv(i64::from(l.rms_milli(0, 0)), vdiv)))
        );
        assert_eq!(m(Kind::Freq), Some(Value::MilliHz(rate / 100)));
        assert_eq!(m(Kind::NegWidth), Some(Value::Ps(60 * step_ps)));
        // AxB, 4 V^2 per division: the levels in nano-units, the time kinds as for a channel
        let mul = |k| math_value(&u, &s, Unit::Product(4_000_000_000), k);
        for (k, codes) in [
            (Kind::Amp, 50),
            (Kind::Min, -26),
            (Kind::Max, 27),
            (Kind::PkPk, 53),
            (Kind::Mean, -5),
            (Kind::Rms, 25),
        ] {
            let got = match mul(k) {
                Some(Value::Product(n)) => n,
                v => panic!("{k:?}: {v:?}"),
            };
            assert!((got - codes * 160_000_000).abs() <= 80_000_000, "{k:?}: {got}");
        }
        assert_eq!(mul(Kind::Period), Some(Value::Ps(100 * step_ps)));
        assert_eq!(mul(Kind::PosWidth), Some(Value::Ps(40 * step_ps)));
        // the source selector: Math Off (no unit) and no update show '-', a channel source ignores
        // the unit
        let unit = Some(Unit::Uv(vdiv));
        assert_eq!(source_value(Source::Math, Some(&u), &s, unit, Kind::PkPk), m(Kind::PkPk));
        assert_eq!(
            source_value(Source::Math, Some(&u), &s, None, Kind::PkPk),
            None,
            "Math item Off"
        );
        assert_eq!(
            source_value(Source::Math, Some(&u), &s, None, Kind::Freq),
            None,
            "Math item Off: no times either"
        );
        assert_eq!(source_value(Source::Math, None, &s, unit, Kind::PkPk), None, "no Math run yet");
        assert_eq!(
            source_value(Source::CH1, Some(&u), &s, None, Kind::Max),
            value(&u, &s, ChannelId::Ch1, Kind::Max)
        );
    }

    /// A sine far above the sample rate folds into a clean slow one: its seven times read `-`. A
    /// slow sine under spikes that the counter counts keeps them, and so does a PEAK record.
    #[test]
    fn a_signal_faster_than_the_record_shows_no_times_of_its_alias() {
        let mut s = crate::setup::Setup { tb: crate::timebase::Tb::Ms5, ..Default::default() };
        let rate = s.acq().derive().rate_milli_sps();
        // 37 Hz above a multiple of the rate
        let fast = 1_000_037_000u64;
        let steps = (rate as f64) / 1000.0;
        let sine = |hz: f64, amp: f64| -> Vec<i8> {
            let turn = |n: usize| (n as f64 * hz / steps).fract() * core::f64::consts::TAU;
            (0..4000).map(|n| (amp * turn(n).sin()).round() as i8).collect()
        };
        let events = 67_000;
        let ticks = (u64::from(events) * 125_000_000_000 / fast) as u32;
        let counted =
            |top: i8| StatsRaw { events, ticks, extremes: Some(Extremes { min: -top, max: top }) };
        const TIMES: [Kind; 7] = [
            Kind::Freq,
            Kind::Period,
            Kind::Rise,
            Kind::Fall,
            Kind::PosWidth,
            Kind::NegWidth,
            Kind::Duty,
        ];
        let shown = |u: &Update| TIMES.map(|k| value(u, &s, ChannelId::Ch1, k));
        let mut u = record_update(&sine(fast as f64 / 1000.0, 50.0), false, None);
        assert!(u.levels.pkpk() >= 98 && u.freq_milli_hz(rate).is_some(), "a clean alias");
        u.judge_alias(&counted(50), &s.acq().derive());
        assert_eq!(shown(&u), [None; 7]);
        assert!(value(&u, &s, ChannelId::Ch1, Kind::PkPk).is_some());

        let mut slow = record_update(&sine(steps / 200.0, 50.0), false, None);
        slow.judge_alias(&counted(100), &s.acq().derive());
        assert!(shown(&slow).iter().all(Option::is_some), "{:?}", shown(&slow));
        s.mode = crate::acq::AcqMode::Peak;
        assert!(s.acq().derive().peak_active());
        slow.judge_alias(&counted(50), &s.acq().derive());
        assert!(!slow.aliased);
    }

    /// The PEAK record (400 pairs) of a square of `-amp` and `amp` with 40 pairs per period, whose
    /// edges last `edge` and start `phase` after a pair border (both in clocks): the scope takes
    /// one value per clock and keeps the (min, max) of every `2 * div` clocks.
    fn peak_square(amp: i8, div: usize, edge: f64, phase: f64) -> Update {
        let pair = 2 * div;
        let half = (20 * pair) as f64;
        let ramp = |t: f64| if t <= 0.0 { 0.0 } else { (t / edge).min(1.0) };
        let at = |clock: usize| {
            let t = (clock as f64 - phase).rem_euclid(2.0 * half);
            let up = ramp(t) - ramp(t - half);
            (f64::from(amp) * (2.0 * up - 1.0)).round() as i8
        };
        let codes: Vec<i8> = (0..400)
            .flat_map(|k| {
                let of = || (k * pair..(k + 1) * pair).map(at);
                [of().min().unwrap(), of().max().unwrap()]
            })
            .collect();
        record_update(&codes, true, None)
    }

    /// A step reads below the limit of a Peak setup wherever it lies in its pair: inside, on a
    /// border, or over it. An edge clearly longer than the limit reads its time, within one sample
    /// interval. A step that reads as a plain time tells the user of a slow edge he does not have.
    #[test]
    fn a_step_of_a_peak_record_is_below_the_edge_limit() {
        use crate::acq::AcqMode;
        let peak = crate::setup::Setup { mode: AcqMode::Peak, tb: Tb::Ms1, ..Default::default() };
        let a = peak.acq().derive();
        assert!(a.peak_active());
        let limit_ps = edge_limit_ps(&peak);
        let sample = crate::setup::Setup { mode: AcqMode::Sample, ..peak };
        assert_eq!(edge_limit_ps(&sample), 2 * sample.acq().derive().sample_ps());
        const DIV: usize = 2;
        // `clocks` from 0 % to 100 %, at every quarter of a clock of a pair
        let check = |clocks: u8, want: &dyn Fn(Kind, Value) -> bool| {
            for amp in [100, 12, 3] {
                for quarter in 0..8 * DIV {
                    let phase = quarter as f64 / 4.0;
                    let u = peak_square(amp, DIV, f64::from(clocks), phase);
                    for k in [Kind::Rise, Kind::Fall] {
                        let v = value(&u, &peak, ChannelId::Ch1, k).unwrap();
                        assert!(
                            want(k, v),
                            "{clocks} clocks, amp {amp}, phase {phase}: {k:?} {v:?}"
                        );
                    }
                }
            }
        };
        for clocks in [0, 1, 2] {
            check(clocks, &|k, v| below_edge_limit(k, v, limit_ps));
        }
        // 15 sample intervals, 12 of them from 10 % to 90 %
        check(15 * DIV as u8, &|k, v| {
            let Value::Ps(ps) = v else { return false };
            !below_edge_limit(k, v, limit_ps) && ps.abs_diff(12 * a.sample_ps()) < a.sample_ps()
        });
    }

    /// The update of a clipped square phase-locked to the sample clock (sampling aliases the
    /// period): 4000 samples of `high` x code 119 then `low` x code -120 per period, through
    /// meas_stream Levels / Timing as the fw take.
    fn phase_locked_square(high: usize, low: usize, run_mean: Option<i8>) -> Update {
        let period: Vec<i8> = (0..high + low).map(|i| if i < high { 119 } else { -120 }).collect();
        let codes: Vec<i8> = period.iter().copied().cycle().take(4000).collect();
        record_update(&codes, false, run_mean)
    }

    /// The update of the record `codes` through meas_stream Levels / Timing as the fw take (`pairs`
    /// = a PEAK record).
    fn record_update(codes: &[i8], pairs: bool, run_mean: Option<i8>) -> Update {
        use crate::meas_stream::{LevelHistogram, Timing};
        let pops: Vec<u16> = codes.iter().map(|&c| u16::from(c as u8)).collect();
        let mut lv = LevelHistogram::default();
        pops.chunks(64).for_each(|c| lv.add(c));
        let levels = lv.finish();
        let timing = levels.as_ref().and_then(|l| Timing::of(l, pairs)).map(|mut t| {
            pops.chunks(64).for_each(|c| t.add(&crate::meas_stream::kept_codes(c)));
            t.finish()
        });
        Update::of(levels, timing, run_mean, StatsRaw::default()).unwrap()
    }

    /// `u` shows the mean and the RMS of its record as taken.
    fn assert_as_taken(u: &Update, what: &str) {
        for pos in [0, -50] {
            assert_eq!(u.mean_milli_code_at(500_000_000, pos), u.levels.mean_milli(pos), "{what}");
            let rms = u.levels.rms_milli(pos, 0).max(u.levels.mean_milli(pos).unsigned_abs());
            assert_eq!(u.rms_milli_code_at(500_000_000, pos), rms, "{what}");
        }
    }

    /// A PEAK record of ground with one short pulse (pair `at` of 2000 reads (0, `top`)) shows the
    /// take mean and RMS of that record, not a running mean of a signal that ended before it (one
    /// crossed pair proves nothing about the whole record, R3P4).
    #[test]
    fn a_peak_record_with_one_pulse_does_not_take_the_running_mean() {
        for (top, at, rm) in
            [(100, 0, 30), (100, 1000, 30), (100, 1999, 30), (50, 700, 20), (120, 5, -30)]
        {
            let mut codes = vec![0i8; 4000];
            codes[2 * at + 1] = top;
            let u = record_update(&codes, true, Some(rm));
            assert_as_taken(&u, &format!("pulse {top} at {at} over running mean {rm}"));
            let missed = u.timing.and_then(|t| t.missed());
            assert!(missed.is_none_or(|m| !m.throughout), "{missed:?}");
        }
    }

    /// `before` samples of idle input (-120), then a square of `high` samples of 119 and `low` of
    /// -120.
    fn burst(before: usize, high: usize, low: usize, len: usize) -> Vec<i8> {
        let on = |k: usize| k >= before && (k - before) % (high + low) < high;
        (0..len).map(|k| if on(k) { 119 } else { -120 }).collect()
    }

    /// A Single or Normal record of a burst: the running mean is that of the idle input around it.
    /// Half the record idle, and a burst over the whole of a short record (3 periods of 10 % duty).
    #[test]
    fn mean_and_rms_of_a_burst_are_those_of_its_record() {
        let half = record_update(&burst(2000, 250, 250, 4000), false, Some(-113));
        assert_eq!(half.levels.mean_milli(-120), 59_750, "a quarter of 239 codes");
        assert_as_taken(&half, "idle before the burst");
        let short = record_update(&burst(20, 130, 1170, 4000), false, Some(-118));
        assert!(short.timing.is_some_and(|t| t.rising >= 3));
        assert_as_taken(&short, "3 periods of 10 %");
    }

    /// Edges in a part of the record only, of so few samples per period that the difference of the
    /// means alone is within what sampling can do: idle before, idle after.
    #[test]
    fn mean_of_a_record_with_edges_in_a_part_of_it_is_as_taken() {
        let before = burst(3000, 2, 3, 4000);
        let after: Vec<i8> = before.iter().rev().copied().collect();
        for (codes, what) in [(before, "idle before"), (after, "idle after")] {
            assert_as_taken(&record_update(&codes, false, Some(-119)), what);
        }
    }

    /// A record held longer than its input lasted (Normal without a new trigger, STOP long after
    /// the last one), and a record longer than the mean window whose duty changes.
    #[test]
    fn mean_of_a_record_whose_input_changed_is_as_taken() {
        for rm in [-120, -105, 60, 119] {
            assert_as_taken(&phase_locked_square(13, 12, Some(rm)), "another input");
        }
        let duty = |k: usize| if k < 2000 { 25 } else { 75 };
        let codes: Vec<i8> =
            (0..4000).map(|k| if k % 100 < duty(k) { 119 } else { -120 }).collect();
        assert_as_taken(&record_update(&codes, false, Some(59)), "the last half only");
    }

    /// A periodic input that did not change always reads the running mean +- its margin, whatever
    /// its period, duty and phase to the samples, in a Sample and in a PEAK record. A PEAK record
    /// of three periods or more does so without a period, too, and so does its RMS. A pulse of 0.45
    /// step in 4.9 (period 98, duty 10) read -95.5 codes for -98.05 in a record without pairs: the
    /// samples that hit it leave holes of 2.7 read periods.
    #[test]
    fn mean_of_an_unchanged_periodic_input_is_always_bounded() {
        const FINE: usize = 20;
        let (rate, len) = (500_000_000u64, 2000usize);
        let (mut moved, mut unread) = (0, 0);
        for (period, duty, phase) in
            [47, 50, 61, 98, 100, 110, 120, 123, 250, 333, 1000, 4870, 20_000, 39_000]
                .into_iter()
                .flat_map(|p| [5, 10, 33, 50, 65, 75, 90, 95].map(|d| (p, d)))
                .flat_map(|(p, d)| [0, 3, 7, 10, 13, 17].map(|k| (p, d, k * p / 20)))
        {
            let high = period * duty / 100;
            if high.min(period - high) == 0 {
                continue;
            }
            // time in 1/FINE of a sample
            let at = |t: usize| if (t + phase) % period < high { 119i8 } else { -120 };
            let mean = -120_000 + (239_000 * high / period) as i32;
            for pairs in [false, true] {
                let codes: Vec<i8> = if pairs {
                    let pair = |k: usize| {
                        let cell = || (0..2 * FINE).map(|t| at(k * 2 * FINE + t));
                        [cell().min().unwrap(), cell().max().unwrap()]
                    };
                    (0..len / 2).flat_map(pair).collect()
                } else {
                    (0..len).map(|k| at(k * FINE)).collect()
                };
                let u = record_update(&codes, pairs, Some(fpga_run_mean(mean)));
                let name = format!("period {period} duty {duty} phase {phase} pairs {pairs}");
                let shown = u.mean_milli_code_at(rate, 0);
                // no period to bound with: less than three in the record, or none read in samples
                if u.period_ps(rate).is_none() && !(pairs && 3 * period <= len * FINE) {
                    assert_as_taken(&u, &name);
                    continue;
                }
                let margin = run_mean_margin_milli(239, (period * 2_000_000 / FINE) as u64);
                assert!(
                    (shown - mean).abs() <= 1000 + 2 * margin + 10,
                    "{name}: {shown}, input {mean}"
                );
                // about the base the mean square of two levels is 239 x mean
                let (rms, base_mean) =
                    (u.rms_milli_code_at(rate, -120), u.mean_milli_code_at(rate, -120));
                let want = libm::sqrt(239_000.0 * f64::from(base_mean)) as u32;
                assert!(rms.abs_diff(want) <= 10, "{name}: RMS {rms}, of the mean {want}");
                unread += usize::from(u.period_ps(rate).is_none());
                moved += usize::from(shown != u.levels.mean_milli(0));
            }
        }
        assert!(moved > 100, "{moved} records with a wrong sum");
        assert!(unread > 100, "{unread} PEAK records without a period");
    }

    /// Mean and RMS name one signal: of a 10 % pulse on the ground, 2.5 samples of 25 high, a
    /// record that holds 3 in each period reads the RMS of its bounded mean, sqrt(239 x mean), and
    /// the plain sums without a running mean.
    #[test]
    fn rms_follows_the_bounded_mean() {
        let rate = 500_000_000;
        let taken = phase_locked_square(3, 22, None);
        assert_eq!(taken.mean_milli_code_at(rate, -120), 28_680);
        assert_eq!(taken.rms_milli_code_at(rate, -120), taken.levels.rms_milli(-120, 0));
        let u = phase_locked_square(3, 22, Some(-97));
        let mean = u.mean_milli_code_at(rate, -120);
        assert_eq!(mean, 24_090, "at the edge of the bound");
        let rms = u.rms_milli_code_at(rate, -120);
        let want = libm::sqrt(239_000.0 * f64::from(mean)) as u32;
        assert!(rms.abs_diff(want) <= 2, "RMS {rms}, of the mean {want}");
        // the ground between the levels: the RMS of +-119.5 codes hardly depends on the duty
        let even = phase_locked_square(13, 12, Some(-1));
        assert!(even.rms_milli_code_at(rate, 0).abs_diff(119_500) <= 10);
    }

    /// The exact take mean of a square with a whole number of samples per period is biased by the
    /// duty step (20 kHz at 500 kSa/s: 13 / 12 samples -> +4.28 codes on screen, 50.24 mV at 200
    /// mV/div, GND at -2); the running-mean bound (rm = -1) brings it to its edge. Rows: 20k 16 720
    /// uV, 4k 4 432 uV (both at an edge), 10k 12 000 uV (25 / 25, inside). Without a period or a
    /// running mean the take mean stays.
    #[test]
    fn mean_bounded_phase_locked_square() {
        let mut s = crate::setup::Setup { tb: Tb::Us500, ..Default::default() };
        s.ch[0].range = 8;
        s.ch[0].pos = -2;
        assert_eq!(s.acq().derive().rate_milli_sps(), 500_000_000, "500 kSa/s");
        assert_eq!(crate::fe::VDIV_UV[8], 200_000);
        let mean_uv = |u: &Update| {
            milli_code_to_uv(i64::from(u.mean_gnd_milli_code(&s, ChannelId::Ch1)), 200_000)
        };

        // 20 kHz: the bias reproduced unbounded (no running mean), then bounded.
        let raw = phase_locked_square(13, 12, None);
        assert_eq!(raw.levels.mean_milli(0), 4280);
        assert_eq!(raw.duty_permille(), Some(520));
        assert_eq!(raw.period_ps(s.acq().derive().rate_milli_sps()), Some(50_000_000));
        assert_eq!(raw.levels.pkpk(), 239);
        assert_eq!(raw.mean_gnd_milli_code(&s, ChannelId::Ch1), 6280);
        assert_eq!(mean_uv(&raw), 50_240);
        assert_eq!(run_mean_margin_milli(239, 50_000_000), 90);
        let k20 = phase_locked_square(13, 12, Some(-1));
        assert_eq!(k20.mean_gnd_milli_code(&s, ChannelId::Ch1), 2090, "(rm - g + 1) code + margin");
        assert_eq!(mean_uv(&k20), 16_720);
        let mut below = k20; // the readout has no mean at the rail
        (below.levels.min, below.levels.max) = (-114, 114);
        assert_ne!(mean_uv(&below), 50_240);
        assert_eq!(
            value(&below, &s, ChannelId::Ch1, Kind::Mean),
            Some(Value::Uv(mean_uv(&below))),
            "the readout uses the same bound"
        );
        // 4 kHz: 62 / 63 of 125, margin 446 -> the lower edge.
        let k4 = phase_locked_square(62, 63, Some(-1));
        assert_eq!(k4.levels.mean_milli(0), -1456);
        assert_eq!(run_mean_margin_milli(239, 250_000_000), 446);
        assert_eq!(k4.mean_gnd_milli_code(&s, ChannelId::Ch1), 554);
        assert_eq!(mean_uv(&k4), 4_432);
        // 10 kHz: 25 / 25, the take mean inside the bound.
        let k10 = phase_locked_square(25, 25, Some(-1));
        assert_eq!(k10.duty_permille(), Some(500));
        assert_eq!(mean_uv(&k10), 12_000);

        // No period (flat record, no edges): the take mean as is, whatever the running mean.
        let flat = Update::of(
            Some(levels(30, 30, 30, 30, 4000, 30 * 4000, 900 * 4000)),
            None,
            Some(-1),
            StatsRaw::default(),
        )
        .unwrap();
        assert_eq!(flat.mean_gnd_milli_code(&s, ChannelId::Ch1), 32_000);
        // A 1 s period (2 edges 500 000 steps apart): a margin beyond any code, no overflow, the
        // take mean stays.
        let slow_t = TimingResult {
            rising: 2,
            first_rise: 0,
            last_rise: 500_000 * SUB,
            ..k20.timing.unwrap()
        };
        let slow = Update { timing: Some(slow_t), ..k20 };
        assert_eq!(slow.period_ps(s.acq().derive().rate_milli_sps()), Some(1_000_000_000_000));
        assert_eq!(run_mean_margin_milli(239, 1_000_000_000_000), 1_780_689);
        assert_eq!(slow.mean_gnd_milli_code(&s, ChannelId::Ch1), 6280);
        assert_eq!(run_mean_margin_milli(255, u64::MAX), 1 << 28, "capped, no overflow");
    }

    /// The FPGA running mean as fw gets it: the FPGA keeps `total[nb:nb+16]` of the two's
    /// complement sum = floor(mean x 256) as signed 8.8; capture_run_means (fpgamap
    /// take_run/pops.rs) takes `(raw as i16 >> 8) as i8`, an arithmetic shift = floor again.
    /// `mean_milli` = the true mean in milli-codes.
    fn fpga_run_mean(mean_milli: i32) -> i8 {
        let raw = (i64::from(mean_milli) * 256).div_euclid(1000) as i16;
        (raw >> 8) as i8
    }

    /// The running mean is the FLOOR (also below 0), so the true mean lies in [rm, rm + 1) codes,
    /// the window `mean_milli_code_at` clamps to (+- margin). Mean just below / above a code step,
    /// ground 0 and ground -2.
    #[test]
    fn run_mean_floor_matches_clamp_window() {
        let rate = 500_000_000u64;
        let k20 = phase_locked_square(13, 12, Some(0));
        let margin = run_mean_margin_milli(239, k20.period_ps(rate).unwrap());
        assert_eq!(margin, 90);
        // true mean (milli-codes, ground 0) -> (floor rm); the model itself: negative values round
        // down
        for (m, rm) in [
            (-1500, -2),
            (-1001, -2),
            (-1000, -1),
            (-1, -1),
            (0, 0),
            (1, 0),
            (999, 0),
            (1000, 1),
            (1001, 1),
        ] {
            assert_eq!(fpga_run_mean(m), rm, "mean {m} milli-codes");
        }
        // levels of 4000 samples (pkpk 239) with take mean `m` relative to ground `pos`: sum = (m /
        // 1000 + pos) x 4000
        let upd = |m: i32, pos: i32| {
            let l = SignalLevels {
                sum: i64::from(m) * 4 + i64::from(pos) * 4000,
                ..levels(-120, 119, 119, -120, 4000, 0, 0)
            };
            let rm = fpga_run_mean(m + pos * 1000);
            Update { levels: l, run_mean: Some(rm), ..k20 }
        };
        for pos in [0, -2, 3] {
            // each side of every step: the take mean (= true mean of an ideal take) passes the
            // clamp unchanged
            for m in [-2001, -2000, -1001, -1000, -1, 0, 1, 999, 1000, 1001] {
                let u = upd(m, pos);
                assert_eq!(
                    u.mean_milli_code_at(rate, pos),
                    m,
                    "pos {pos} mean {m}: inside [rm, rm + 1) codes"
                );
            }
        }
        // the window is [rm, rm + 1000) milli-codes, widened by the margin on both sides; the clamp
        // edges (ground 0)
        let u = upd(-1, 0);
        assert_eq!(u.run_mean, Some(-1), "-0.001 codes floors to -1, not 0");
        assert_eq!(u.mean_milli_code_at(rate, 0), -1);
        let off = |take: i32, rm: i8| Update {
            levels: SignalLevels { sum: i64::from(take) * 4, ..u.levels },
            run_mean: Some(rm),
            ..u
        };
        assert_eq!(
            off(-1000 - margin - 1, -1).mean_milli_code_at(rate, 0),
            -1000 - margin,
            "below rm - margin: clamped up"
        );
        assert_eq!(off(-1000 - margin, -1).mean_milli_code_at(rate, 0), -1000 - margin);
        assert_eq!(off(margin, -1).mean_milli_code_at(rate, 0), margin);
        assert_eq!(
            off(margin + 1, -1).mean_milli_code_at(rate, 0),
            margin,
            "above rm + 1 + margin: clamped down"
        );
        // a ROUNDED rm would be wrong: true mean 0.6 codes floors to 0; round-to-nearest gives 1
        // and clamps it by 400 - margin
        assert_eq!(off(600, 0).mean_milli_code_at(rate, 0), 600);
        assert_eq!(off(600, 1).mean_milli_code_at(rate, 0), 1000 - margin);
    }

    fn vals(f: Option<u64>, v: Option<i64>) -> [Option<Value>; Kind::COUNT] {
        let mut a = [None; Kind::COUNT];
        a[0] = f.map(Value::MilliHz);
        a[6] = v.map(Value::Uv);
        a
    }

    #[test]
    fn stats_exact_on_a_fixed_sequence() {
        let mut s = Stats::new();
        for (f, v) in
            [(Some(1000), Some(-5)), (None, Some(10)), (Some(3000), Some(-4)), (Some(2000), None)]
        {
            s.push(&vals(f, v), None);
        }
        let f = s.kind(0);
        assert_eq!(
            (f.cur(), f.mean(), f.min(), f.max(), f.count),
            (Some(2000), Some(2000), Some(1000), Some(3000), 3),
            "None not counted"
        );
        let v = s.kind(6);
        assert_eq!(
            (v.cur(), v.mean(), v.min(), v.max(), v.count),
            (None, Some(0), Some(-5), Some(10), 3),
            "sum 1 / 3 = 0, last run None"
        );
        assert_eq!(s.kind(3).mean(), None);
        assert_eq!(s.kind(3).count, 0);
        let mut n = Stats::new();
        n.push(&vals(None, Some(-5)), None);
        n.push(&vals(None, Some(-6)), None);
        assert_eq!(n.kind(6).mean(), Some(-6), "-11 / 2 = -5.5 rounds away from zero");
        n.push(&vals(None, Some(i64::MAX - 1)), None);
        let mean = n.kind(6).mean();
        n.push(&vals(None, Some(i64::MAX)), None);
        assert_eq!(
            (n.kind(6).mean(), n.kind(6).count),
            (mean, 2),
            "a value i64 away is not counted"
        );
        assert_eq!((n.kind(6).cur(), n.kind(6).max()), (Some(i64::MAX), Some(i64::MAX)));
    }

    /// 1e15 nano-units per run (A x B at 500 V/div): the mean and the count of 1e4 runs (an i64 sum
    /// is full after 9223 of them).
    #[test]
    fn stats_of_large_products_keep_counting() {
        let mut s = Stats::new();
        for _ in 0..10_000 {
            s.push(
                &{
                    let mut a = [None; Kind::COUNT];
                    a[6] = Some(Value::Product(1_000_000_000_000_000));
                    a
                },
                None,
            );
        }
        let k = s.kind(6);
        assert_eq!((k.count, k.mean()), (10_000, Some(1_000_000_000_000_000)), "count, mean");
    }

    /// The mean of mixed-sign products equals the rounded i128 sum over the run, after every push
    /// (half away from zero), far beyond the runs an i64 sum holds.
    #[test]
    fn stats_mean_equals_an_i128_sum() {
        let mut state = 0x1234_5678_9abc_def1u64;
        let (mut s, mut sum, mut n) = (Stats::new(), 0i128, 0i128);
        for run in 0..30_000u32 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            // up to +-5e15 as the products, a bias that changes sign now and then
            let bias =
                if run / 7_000 % 2 == 0 { 1_000_000_000_000_000 } else { -2_000_000_000_000_000 };
            let x = (state >> 33) as i64 % 5_000_000_000_000_000 + bias;
            let mut a = [None; Kind::COUNT];
            a[6] = Some(Value::Product(x));
            s.push(&a, None);
            (sum, n) = (sum + i128::from(x), n + 1);
            let half = n / 2;
            let want = if sum >= 0 { (sum + half) / n } else { (sum - half) / n };
            assert_eq!(i128::from(s.kind(6).mean().unwrap()), want, "run {run}");
            assert_eq!(i128::from(s.kind(6).count), n);
        }
    }

    /// The count goes on to i32::MAX runs (`rem` an i32), then stops with the mean as it was; the
    /// other fields go on.
    #[test]
    fn stats_count_stops_at_i32_max() {
        let mut s = Stats::new();
        let near = i64::from(i32::MAX) - 2;
        // a state after `near` runs of 7e15 (mean 7e15, remainder 0), then values off the mean
        s.kinds[6] = KindStats { mean_q: 7_000_000_000_000_000, count: near as u32, ..s.kinds[6] };
        s.kinds[6].min = 7_000_000_000_000_000;
        s.kinds[6].max = 7_000_000_000_000_000;
        for x in [7_000_000_000_000_000 + near, 7_000_000_000_000_000 - 1, 1] {
            s.push(&vals(None, Some(x)), None);
        }
        let k = s.kind(6);
        // sum = 7e15 * (n - 2) + 7e15 + near + 7e15 - 1 = 7e15 * n + near - 1 over n = i32::MAX
        assert_eq!(k.count, i32::MAX as u32);
        let max = i128::from(i32::MAX);
        let want = 7_000_000_000_000_000i128 + (i128::from(near) - 1 + max / 2) / max;
        assert_eq!(i128::from(k.mean().unwrap()), want);
        s.push(&vals(None, Some(0)), None);
        assert_eq!(
            (s.kind(6).count, s.kind(6).cur(), s.kind(6).min()),
            (i32::MAX as u32, Some(0), Some(0))
        );
    }

    /// The Phase of an inverting amplifier reads +179.9 and -179.9 degrees in turn: the average is
    /// near 180, not near 0, and no number leaves the range of Phase. A Phase that takes every
    /// value has the whole circle as its minimum and maximum, not a part of it.
    #[test]
    fn stats_of_a_phase_around_180_degrees() {
        let shown = |phases: &[i64]| {
            let mut s = Stats::new();
            for &p in phases {
                let mut a = [None; Kind::COUNT];
                a[Kind::Phase.index()] = Some(Value::MilliDeg(p));
                s.push(&a, None);
            }
            let k = s.kind(Kind::Phase.index());
            [k.cur(), k.mean(), k.min(), k.max()].map(Option::unwrap)
        };
        assert_eq!(
            shown(&[179_900, -179_900, 179_700, -179_900]),
            [-179_900, 179_950, 179_700, -179_900]
        );
        assert_eq!(shown(&[-179_900, 179_900, -179_700]), [-179_700, -179_900, 179_900, -179_700]);
        assert_eq!(shown(&[-90_000, 80_000, -20_000]), [-20_000, -10_000, -90_000, 80_000]);
        let around = [0, 179_000, -91_000, -32_000, 13_000];
        assert_eq!(shown(&around)[2..], [-179_999, 180_000]);
    }

    #[test]
    fn stats_reset_rows() {
        let mut s = Stats::new();
        let setup = crate::setup::Setup::default();
        assert!(s.track(&setup, Source::CH1, 0, [Probe::X1; 2]), "first call = new key");
        s.push(&vals(Some(5), None), None);
        assert!(!s.track(&setup, Source::CH1, 0, [Probe::X1; 2]));
        assert_eq!(s.kind(0).count, 1, "same setup + source keeps");
        assert!(s.track(&setup, Source::CH2, 0, [Probe::X1; 2]), "Source change resets");
        assert_eq!((s.kind(0).count, s.kind(0).cur()), (0, None));
        s.push(&vals(Some(5), None), None);
        assert!(s.track(&setup, Source::Math, 3, [Probe::X1; 2]), "Math source resets");
        assert_eq!(s.math_key(), Some((3, [Probe::X1; 2])));
        s.push(&vals(Some(5), None), None);
        assert!(!s.track(&setup, Source::Math, 3, [Probe::X1; 2]));
        assert!(s.track(&setup, Source::Math, 4, [Probe::X1; 2]), "another Math choice resets");
        assert_eq!(s.kind(0).count, 0);
        let mut other = setup;
        other.trig_source = other.trig_source.other();
        assert!(s.track(&other, Source::CH2, 0, [Probe::X1; 2]), "Setup change resets");
        s.push(&vals(Some(5), None), None);
        assert!(s.track(&other, Source::CH2, 0, [Probe::X1, Probe::X10]), "a probe change resets");
        assert_eq!(s.kind(0).count, 0);
        assert_eq!(s.kind(0).count, 0);
        let st = s.stamp();
        s.push(&vals(Some(7), None), None);
        assert_ne!(s.stamp(), st);
        s.clear();
        assert_eq!(
            (s.kind(0).count, s.kind(0).min(), s.kind(0).max()),
            (0, None, None),
            "Clear all"
        );
    }

    #[test]
    fn stats_pages() {
        assert_eq!(stats_page(0b1111_1111, 0).collect::<std::vec::Vec<_>>(), [0, 1, 2]);
        assert_eq!(stats_page(0b1010_0101, 1).collect::<std::vec::Vec<_>>(), [7]);
        assert_eq!(stats_page(0b1, 1).count(), 0);
    }

    /// The power kinds count each number of `Power::seq` once, also when a reset lies between two
    /// pushes of it; no power values take the current value away and count nothing.
    #[test]
    fn power_statistics_count_each_measurement_once() {
        let mut s = Stats::new();
        let push = |s: &mut Stats, seq: Option<u32>| {
            let of_kind =
                |k: Kind| (!k.is_power() || seq.is_some()).then_some(Value::PowerFactor(7));
            s.push(&Kind::ALL.map(of_kind), seq);
            let k = [Kind::Mean, Kind::PowerFactor].map(|k| s.kind(k.index()));
            (k[0].count, k[1].count, k[1].cur().is_some(), s.renewed(Kind::PowerFactor))
        };
        assert_eq!(push(&mut s, None), (1, 0, false, true));
        assert_eq!(push(&mut s, Some(4)), (2, 1, true, true));
        assert_eq!(push(&mut s, Some(4)), (3, 1, true, false));
        assert_eq!(push(&mut s, Some(6)), (4, 2, true, true));
        s.clear();
        assert_eq!(push(&mut s, Some(6)), (1, 0, false, false), "counted before the reset");
        assert_eq!(push(&mut s, Some(7)), (2, 1, true, true));
        assert_eq!(push(&mut s, None), (3, 1, false, true));
    }

    /// The updates of a record of 4000 samples of both channels (`a`, `b`: code of a sample) and
    /// the mean of their product, whose trace is limited to the code span (None = clipped).
    fn power_record(
        a: impl Fn(f64) -> f64,
        b: impl Fn(f64) -> f64,
    ) -> ([Option<Update>; 2], Option<i32>) {
        let code = |v: f64| v.round().clamp(-128.0, 127.0) as i8;
        let (a, b): (Vec<i8>, Vec<i8>) =
            (0..4000).map(|i| (code(a(f64::from(i))), code(b(f64::from(i))))).unzip();
        let product: Vec<i8> =
            a.iter().zip(&b).map(|(&a, &b)| code(f64::from(a) * f64::from(b) / 25.0)).collect();
        let of = |codes: &[i8]| record_update(codes, false, None);
        let math = Some(of(&product).levels).filter(|l| !l.clipped());
        ([&a, &b].map(|codes| Some(of(codes))), math.map(|l| l.mean_milli(0)))
    }

    /// The value of the power kind `k` of a record.
    fn power_value(
        (meas, mean): &([Option<Update>; 2], Option<i32>),
        s: &crate::setup::Setup,
        unit: MathUnit,
        k: Kind,
    ) -> Option<Value> {
        let rms = |ch: ChannelId| meas[ch.index()]?.power_rms(s, ch);
        let rms = [rms(ChannelId::Ch1)?, rms(ChannelId::Ch2)?];
        Power { rms, mean: (*mean)?, seq: 0 }.value(unit, k)
    }

    /// A sine of `amp` codes and 310 samples per period (12.9 periods in the record).
    fn sine(amp: f64, phase_deg: f64) -> impl Fn(f64) -> f64 {
        move |i| amp * (i / 310.0 * std::f64::consts::TAU + phase_deg.to_radians()).sin()
    }

    fn both_on() -> crate::setup::Setup {
        let mut s = crate::setup::Setup::default();
        (s.ch[0].on, s.ch[1].on) = (true, true);
        s
    }

    /// Apparent = RMS of CH1 x RMS of CH2 as their readouts show them, at the largest unit too.
    #[test]
    fn apparent_power_is_the_product_of_both_rms_values() {
        let s = both_on();
        let meas = power_record(sine(50.0, 0.0), sine(40.0, 60.0));
        let rms = [0, 1].map(|c| {
            match value_scaled(
                meas.0[c].as_ref().unwrap(),
                s.acq().derive().rate_milli_sps(),
                s.ch[c].pos,
                MathUnit::Uv(1_000_000),
                false,
                Kind::Rms,
            ) {
                Some(Value::Uv(uv)) => uv as f64 / 1e6,
                v => panic!("{v:?}"),
            }
        });
        assert!((rms[0] - 2.0 / 2f64.sqrt()).abs() < 0.03, "{rms:?}");
        for per_div in [1_000_000_000u64, 100_000_000_000_000_000] {
            let unit = MathUnit::Product(per_div);
            let Some(Value::NanoVa(n)) = power_value(&meas, &s, unit, Kind::Apparent) else {
                panic!("no value")
            };
            let (got, want) = (n as f64 / per_div as f64, rms[0] * rms[1]);
            assert!((got - want).abs() <= 1e-4 * want, "{got} of {want}");
        }
    }

    /// The power factor over 12.9 periods: 1 in phase, 0 at 90 degrees, negative with one input
    /// inverted, never past 1.
    #[test]
    fn power_factor_follows_the_phase() {
        let s = both_on();
        let pf = |phase, amp| {
            let meas = power_record(sine(50.0, 0.0), sine(amp, phase));
            match power_value(&meas, &s, MathUnit::Product(1_000_000_000), Kind::PowerFactor) {
                Some(Value::PowerFactor(m)) => m,
                v => panic!("{v:?}"),
            }
        };
        assert!((950..=1000).contains(&pf(0.0, 40.0)), "{}", pf(0.0, 40.0));
        assert!(pf(90.0, 40.0).abs() <= 20, "{}", pf(90.0, 40.0));
        assert!((pf(60.0, 40.0) - 500).abs() <= 20, "{}", pf(60.0, 40.0));
        assert!((-1000..=-950).contains(&pf(0.0, -40.0)), "{}", pf(0.0, -40.0));
    }

    /// No apparent power and no power factor: a channel off or missing, a DC or flat input, a
    /// channel at the rail, a clipped product, a PEAK record, a sum instead of a product.
    #[test]
    fn power_values_are_none_without_a_whole_signal() {
        let (s, unit) = (both_on(), MathUnit::Product(1_000_000_000));
        let none =
            |r: &([Option<Update>; 2], Option<i32>), s: &crate::setup::Setup, unit, what: &str| {
                for k in [Kind::Apparent, Kind::PowerFactor] {
                    assert_eq!(power_value(r, s, unit, k), None, "{what} {k:?}");
                }
            };
        let good = power_record(sine(50.0, 0.0), sine(40.0, 0.0));
        assert!(power_value(&good, &s, unit, Kind::PowerFactor).is_some());
        assert_eq!(power_value(&good, &s, unit, Kind::Mean), None, "no power kind");
        none(&good, &s, MathUnit::Uv(1_000_000), "sum");
        for c in 0..2 {
            let mut off = s;
            off.ch[c].on = false;
            none(&good, &off, unit, "channel off");
            let mut missing = good;
            missing.0[c] = None;
            none(&missing, &s, unit, "no update");
        }
        let peak = crate::setup::Setup { mode: crate::acq::AcqMode::Peak, ..s };
        assert!(peak.acq().derive().peak_active());
        none(&good, &peak, unit, "PEAK");
        none(&power_record(sine(50.0, 0.0), |_| 30.0), &s, unit, "DC");
        none(&power_record(|_| 0.0, sine(50.0, 0.0)), &s, unit, "flat");
        let at_rail = |i: f64| sine(200.0, 0.0)(i).clamp(-120.0, 119.0);
        none(&power_record(sine(20.0, 0.0), at_rail), &s, unit, "channel at the rail");
        none(&power_record(sine(100.0, 0.0), sine(100.0, 0.0)), &s, unit, "clipped product");
    }

    /// pair_value: CH2 against CH1 from the two updates' bins (CH2 = half amplitude, +90 degrees at
    /// 1 kHz): Gain -6.02 dB, Phase +90 deg, Delay -250 us; a channel off, a missing bin, or a
    /// single-channel kind gives None; the probe factor scales the channel's amplitude (CH2 x10
    /// probe = +14 dB).
    #[test]
    fn pair_value_from_two_updates() {
        let mut setup = crate::setup::Setup::default();
        setup.ch[0].on = true;
        setup.ch[1].on = true;
        let step = crate::bode::step_of(1_000_000_000, setup.acq().derive().rate_milli_sps());
        let step = core::num::NonZeroU32::new(step).unwrap();
        let upd = |re, im| {
            let mut l = levels(-10, 10, 8, -8, 1000, 0, 0);
            l.tone = Some(crate::tone::Bin { re, im, step });
            Some(Update {
                aliased: false,
                aliased_in_math: false,
                levels: l,
                timing: None,
                run_mean: None,
                stats: StatsRaw::default(),
            })
        };
        let meas = [upd(16384, 0), upd(0, 8192)];
        let at =
            |meas: &[Option<Update>; 2], probe: [Probe; 2], k| pair_value(meas, &setup, probe, k);
        let Some(Value::MilliDb(g)) = at(&meas, [Probe::X1; 2], Kind::Gain) else { panic!() };
        assert!((g + 6021).abs() <= 2, "{g}");
        let Some(Value::MilliDeg(p)) = at(&meas, [Probe::X1; 2], Kind::Phase) else { panic!() };
        assert!((p - 90_000).abs() <= 10, "{p}");
        let Some(Value::SignedPs(d)) = at(&meas, [Probe::X1; 2], Kind::Delay) else { panic!() };
        assert!((d + 250_000_000).abs() <= 250_000, "{d} ps");
        let Some(Value::MilliDb(g10)) = at(&meas, [Probe::X1, Probe::X10], Kind::Gain) else {
            panic!()
        };
        assert!((g10 - g - 20_000).abs() <= 2, "CH2 x10 probe: +20 dB");
        assert_eq!(at(&[meas[0], None], [Probe::X1; 2], Kind::Gain), None, "no CH2 update");
        assert_eq!(at(&meas, [Probe::X1; 2], Kind::Freq), None, "not a pair kind");
        let mut weak = meas;
        weak[1] = upd(0, 1);
        assert_eq!(
            at(&weak, [Probe::X1; 2], Kind::Phase),
            None,
            "tone below the minimum amplitude"
        );
        setup.ch[1].on = false;
        assert_eq!(pair_value(&meas, &setup, [Probe::X1; 2], Kind::Gain), None, "CH2 off");
    }

    /// The delay of a quarter period at the slowest tone: 10 Hz at 250 Sa/s, CH2 90 degrees ahead =
    /// -1 / (4 x 10 Hz) = -25 ms. The tone is rebuilt from the bin's phase step and the rate, which
    /// at a low rate needs both parts of the rate split (the part above bit 20 and the part below).
    #[test]
    fn pair_delay_at_a_low_rate_is_a_quarter_period() {
        let mut setup = crate::setup::Setup::default();
        setup.ch[0].on = true;
        setup.ch[1].on = true;
        let tb = Tb::ALL
            .into_iter()
            .find(|&tb| {
                crate::setup::Setup { tb, ..setup }.acq().derive().rate_milli_sps() == 250_000
            })
            .expect("a timebase of 250 Sa/s");
        setup.tb = tb;
        let step = core::num::NonZeroU32::new(crate::bode::step_of(10_000_000, 250_000)).unwrap();
        let upd = |re, im| {
            let mut l = levels(-10, 10, 8, -8, 1000, 0, 0);
            l.tone = Some(crate::tone::Bin { re, im, step });
            Some(Update {
                aliased: false,
                aliased_in_math: false,
                levels: l,
                timing: None,
                run_mean: None,
                stats: StatsRaw::default(),
            })
        };
        let meas = [upd(16384, 0), upd(0, 16384)];
        let Some(Value::SignedPs(d)) = pair_value(&meas, &setup, [Probe::X1; 2], Kind::Delay)
        else {
            panic!()
        };
        let want = -25_000_000_000i64;
        assert!((d - want).abs() <= want.abs() / 2000, "{d} ps, want {want} +-0.05 %");
    }

    /// The console report scales each channel with its own V/div: the same codes (mean 10 codes)
    /// read 0.4 V on CH1 at 1 V/div and 0.8 V on CH2 at 2 V/div, the RMS likewise.
    #[test]
    fn report_scales_each_channel_with_its_own_range() {
        struct Buf(std::string::String);
        impl core::fmt::Write for Buf {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.0.push_str(s);
                Ok(())
            }
        }
        let mut setup = crate::setup::Setup::default();
        setup.ch[0].range = 10; // 1 V/div
        setup.ch[1].range = 11; // 2 V/div
        let u = Update {
            aliased: false,
            aliased_in_math: false,
            levels: levels(-50, 75, 50, -25, 1000, 10_000, 400_000),
            timing: None,
            run_mean: None,
            stats: StatsRaw::default(),
        };
        let field = |ch: ChannelId, key: &str| -> i64 {
            let mut b = Buf(std::string::String::new());
            report(&mut b, ch, &u, &setup, Probe::X1).unwrap();
            let text =
                b.0.split(' ')
                    .find_map(|f| f.strip_prefix(key))
                    .unwrap_or_else(|| panic!("no {key} in {}", b.0))
                    .to_owned();
            text.parse().unwrap()
        };
        assert_eq!((field(ChannelId::Ch1, "m="), field(ChannelId::Ch2, "m=")), (400_000, 800_000));
        assert_eq!(
            (field(ChannelId::Ch1, "r="), field(ChannelId::Ch2, "r=")),
            (800_000, 1_600_000)
        );
    }
}
