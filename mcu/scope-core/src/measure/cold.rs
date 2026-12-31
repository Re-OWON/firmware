//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::num::cold::limit;
use core::num::NonZeroI64;

/// The tone bin of channel `c` in its update `meas`; None = the channel is off, without a bin or at
/// its rail: the amplitude and the phase of a cut signal are not those of the input.
fn tone_bin(
    meas: &[Option<Update>; 2],
    setup: &crate::setup::Setup,
    c: usize,
) -> Option<crate::tone::Bin> {
    meas[c].filter(|u| setup.ch[c].on && !u.levels.at_rail()).and_then(|u| u.levels.tone)
}

/// The frequency (uHz) of the tone both channels' bins are of, back from their phase step: f =
/// step x rate / 2^32. A channel at its rail has it too: a new generator frequency starts the
/// statistics of its Freq again. None = a channel off or without a bin, or bins of two tones.
fn pair_tone_uhz(meas: &[Option<Update>; 2], setup: &crate::setup::Setup) -> Option<u64> {
    let step_of = |c: usize| Some(meas[c].filter(|_| setup.ch[c].on)?.levels.tone?.step);
    let (a, b) = (step_of(0)?, step_of(1)?);
    let step = u64::from((a == b).then_some(a.get())?);
    let rate_uhz = setup.acq().derive().rate_milli_sps() * 1000;
    Some(((step * (rate_uhz >> 20)) >> 12) + ((step * (rate_uhz & 0xF_FFFF)) >> 32))
}

/// The period (ps) of the tone of the two-channel kinds, for `Stats::follow_tone`; None = no tone
/// (`pair_tone_uhz`).
// Use: once per measured run.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn pair_period_ps(
    meas: &[Option<Update>; 2],
    setup: &crate::setup::Setup,
) -> Option<NonZeroI64> {
    let f_uhz = i64::try_from(pair_tone_uhz(meas, setup)?).ok()?;
    NonZeroI64::new(1_000_000_000_000_000_000i64.checked_div(f_uhz)?)
}

/// Gain CH2 / CH1 from both channels' updates of one record, each with its V/div x `probe`, or its
/// bound (`tone::Gain`): the Gain readout and the Bode points.
// Use: once per readout refresh or sweep update.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn pair_gain(
    meas: &[Option<Update>; 2],
    setup: &crate::setup::Setup,
    probe: [Probe; 2],
) -> Option<crate::tone::Gain> {
    let scale = [0, 1]
        .map(|c| u64::from(crate::fe::vdiv_uv(setup.ch[c].range)) * u64::from(probe[c].factor()));
    crate::tone::gain(tone_bin(meas, setup, 0), tone_bin(meas, setup, 1), scale)
}

/// The value of a two-channel kind (`Kind::is_pair`) from both channels' updates of one record
/// (their tone bins, tone.rs): Gain = CH2 / CH1 with each channel's V/div x `probe`, Phase, Delay
/// at the bins' tone. None = a channel without a `tone_bin`, or not a pair kind.
// Use: once per readout refresh.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn pair_value(
    meas: &[Option<Update>; 2],
    setup: &crate::setup::Setup,
    probe: [Probe; 2],
    k: Kind,
) -> Option<Value> {
    let (a, b) = (tone_bin(meas, setup, 0), tone_bin(meas, setup, 1));
    match k {
        Kind::Gain => Some(Value::MilliDb(i64::from(pair_gain(meas, setup, probe)?.measured()?))),
        Kind::Phase => Some(Value::MilliDeg(i64::from(crate::tone::phase_mdeg(a, b)?))),
        Kind::Delay => {
            let f_uhz = pair_tone_uhz(meas, setup)?;
            Some(Value::SignedPs(crate::tone::delay_ps(a, b, f_uhz)?))
        }
        _ => None,
    }
}

/// What the power kinds (`Kind::is_power`) are made of, measured on one signal: codes only, V/div
/// and the probe factors come in with the unit of `value`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    /// RMS of CH1 and of CH2, milli-codes (`Update::power_rms`).
    pub rms: [u32; 2],
    /// Mean of their product (the Math stream), milli-codes.
    pub mean: i32,
    /// The number of the measurement: `Stats::push` counts each one once.
    pub seq: u32,
}

impl Power {
    /// The value of the power kind `k` of a voltage and a current, `unit` = the unit of their
    /// product. Apparent = RMS of CH1 x RMS of CH2; the power factor = mean of the product / that,
    /// where V/div and probe factors cancel. None = no product, a flat input, or not a power kind.
    // Use: once per measured run and readout refresh.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn value(&self, unit: MathUnit, k: Kind) -> Option<Value> {
        let MathUnit::Product(per_div) = unit else { return None };
        let product = i64::from(self.rms[0]) * i64::from(self.rms[1]);
        // one milli-code of the Math product is `DIV` of them (its code = a x b / PX_PER_DIV)
        const DIV: i64 = crate::fe::PX_PER_DIV as i64 * 1000;
        match k {
            Kind::Apparent => {
                // quotient and remainder apart: the whole product x step does not fit an i64
                let step = product_step(per_div);
                Some(Value::NanoVa(product / DIV * step + product % DIV * step / DIV))
            }
            Kind::PowerFactor => {
                // |mean| <= 1648 codes (`product_step`): x DIV x 1000 fits an i64
                let real = i64::from(self.mean) * DIV;
                let permille = (real * 1000).checked_div(product)?;
                Some(Value::PowerFactor(limit(permille, -1000, 1000).into()))
            }
            _ => None,
        }
    }
}

impl Update {
    /// Sets `aliased` from `counter`, the reading of the time of the record (`is_alias`).
    pub fn judge_alias(&mut self, counter: &StatsRaw, acq: &crate::acq::AcqDerived) {
        self.aliased = Update::is_alias(counter, self.levels.variance(), acq);
    }

    /// A record whose codes have the variance `variance` has the edges of an alias, by `counter`,
    /// the reading of its time: steady, with too few
    /// samples per period (`TimingResult::shows_periods_of`), and of the signal in the record. The
    /// counter also counts noise or spikes on a slow signal, whose edges are right: its edge levels
    /// are half the height of a level block apart, so what is slow under them has at most the other
    /// half, and a variance of height^2 / 16 at most. An alias keeps the height: height^2 / 12 for
    /// a triangle, / 8 for a sine. The limit between them is / 14.
    ///
    /// False in a PEAK record, whose pairs tell it (`TimingResult::missed`), and in a HiRes one: it
    /// shows the mean of a fast signal, for example the slow one that a PWM carries.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn is_alias(counter: &StatsRaw, variance: u32, acq: &crate::acq::AcqDerived) -> bool {
        let (Some(f), Some(block)) = (counter_milli_hz(counter), counter.extremes) else {
            return false;
        };
        let height = u32::from(block.max.abs_diff(block.min));
        let averaged = acq.regs.hires_log2() != 0;
        counter.counter_steady()
            && !acq.peak_active()
            && !averaged
            && !TimingResult::shows_periods_of(f, acq.rate_milli_sps())
            && variance * 14 >= height * height
    }

    /// The RMS of channel `ch` for `Power`; None = the channel is off, at its rail or without a
    /// full period (a DC or flat input), or a PEAK record (`math_value`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn power_rms(&self, setup: &crate::setup::Setup, ch: ChannelId) -> Option<u32> {
        let (ch, acq) = (&setup.ch[ch.index()], setup.acq().derive());
        if !ch.on || acq.peak_active() || self.levels.at_rail() {
            return None;
        }
        self.timing.as_ref()?.periods()?;
        Some(self.rms_milli_code_at(acq.rate_milli_sps(), ch.pos))
    }

    /// Mean in milli-codes relative to the GND marker `pos` (px = codes): the take mean, bounded by
    /// the running mean when the record has a period or a bound of it (`longest_period_ps`). The
    /// record is decimated from the same clock as a phase-locked input (e.g. the own generator): a
    /// period of a whole number of samples puts the edges at one fixed phase in every record, so
    /// the exact take sum is off by (duty step) x pkpk (20 kHz square at 500 kSa/s: 13 / 12
    /// samples, +4.8 codes, aliasing) and no averaging helps. The running mean sums every full-rate
    /// sample, so the true mean lies in [rm, rm + 1) codes (rm = floor of the FPGA's 8.8 mean, also
    /// below 0; test run_mean_floor_matches_clamp_window), widened by run_mean_margin_milli. The
    /// take mean as is: no period (DC, no edges: no such bias), no running mean, or a running mean
    /// of another signal (`run_mean_is_of_the_record`).
    // Use: once per measure tick and reader.
    #[inline(never)]
    pub fn mean_gnd_milli_code(&self, setup: &crate::setup::Setup, ch: ChannelId) -> i32 {
        self.mean_milli_code_at(setup.acq().derive().rate_milli_sps(), setup.ch[ch.index()].pos)
    }

    /// The period of the record, or an upper bound of it for a PEAK record with missed cycles all
    /// over it (`MissedCycles::longest_period`); None = no edges that repeat.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn longest_period_ps(&self, rate_milli_sps: u64) -> Option<u64> {
        let missed = || self.timing?.missed().filter(|m| m.throughout);
        self.period_ps(rate_milli_sps).or_else(|| {
            let steps = missed()?.longest_period(self.levels.n);
            sub_steps_ps(i64::from(steps) * SUB, rate_milli_sps)
        })
    }

    /// The record and the running mean can be of one stationary signal: then the bound may move the
    /// mean `take` of the record (milli-codes about `pos`) by `moved`. The running mean covers
    /// `RUN_MEAN_PS` or more before the take, a record may cover a burst in it, an input that went
    /// away or a duty that changes. Two facts of the record decide, whatever the sweep and held or
    /// not:
    /// - Its edges cover it: no more than four times the mean distance of the rising edges
    ///   (record steps / count) before the first or after the last one (a stationary signal has
    ///   one there, and the part of an edge at the end of the record; a pulse shorter than a step
    ///   is hit by some samples only and leaves holes of 2.7 periods), or crossed pairs all over
    ///   it (`MissedCycles::throughout`, the same distance of the crossed pairs).
    /// - `moved` is not more than what the sampling of a periodic signal can do to the mean. Of
    ///   each period a sample time at each edge can count for the wrong level: pkpk x 1 step /
    ///   period, in a PEAK record x 2, as an element there is two steps; with missed cycles
    ///   pkpk x 1 step for each crossed pair. And a record of `end`
    ///   that holds a partial period is off by a x b / pkpk x period / end at most (a = max -
    ///   mean, b = mean - min).
    ///
    /// So a wrong decision moves the mean by no more than the record leaves open itself.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn run_mean_is_of_the_record(&self, take: i32, moved: i32, pos: i32) -> bool {
        let Some(timing) = self.timing else { return false };
        let l = &self.levels;
        let (n, pkpk) = (l.n.max(1), i64::from(l.pkpk().max(1)) * 1000);
        let end = i64::from(n) * SUB;
        let (period, edges) = match (timing.missed(), timing.periods()) {
            (Some(m), _) if m.throughout => {
                let period = i64::from(m.longest_period(n)) * SUB;
                (period, pkpk * i64::from(m.crossed) / i64::from(n))
            }
            (None, Some((span, periods))) => {
                let period = (span / periods) as i64;
                // as with pairs: four times the mean distance of the rising edges
                let gap = 4 * end / i64::from(timing.rising.max(1));
                if timing.first_rise.max(end - timing.last_rise) > gap {
                    return false;
                }
                (period, pkpk * 2 * SUB / period)
            }
            _ => return false,
        };
        // a x b / pkpk is at most pkpk / 4, so its product with a period of the record fits
        let sides = |mean: i32| {
            let mean = i64::from(mean + pos * 1000);
            (i64::from(l.max) * 1000 - mean).max(0) * (mean - i64::from(l.min) * 1000).max(0)
        };
        let partial = sides(take).max(sides(take + moved)) / pkpk * period / end;
        i64::from(moved.abs()) <= edges + partial
    }
}
