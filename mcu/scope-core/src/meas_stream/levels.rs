//! Read 0 of the measurement: the sample codes, the level histogram (`LevelHistogram`,
//! `Thresholds`) and its sums, the plateau constants and the thresholds they give.

/// A level plateau: the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half's samples
/// (LevelHistogram::finish). Ramp ~8 %, sine ~18 %, coherent 12.5 samples per period sine ~23 % =
/// flat (extreme); square >= 50 % even with tilt / ringing.
const PLATEAU: u32 = 3;
const PLATEAU_CODES: usize = 2;
/// ... AND the cluster is >= PLATEAU_DENSITY x as dense (samples per code) as its whole half: a
/// slope segment or a small signal whose half spans only a few codes fills them evenly (cluster =
/// the half), so it is no plateau.
const PLATEAU_DENSITY: u32 = 2;
/// The top of a narrow pulse holds less than the noise share of the record. Its mode is a level
/// from this many samples on (fewer are a lone spike) if the cluster holds more than half of the
/// pulse: a few samples per period of a slope can put a third of them into one cluster.
const NARROW_MODE: u16 = 16;
/// One level: the record's mode +- LEVEL_NOISE_CODES holds all but < 1/32 of the samples (noise of
/// a DC level).
const LEVEL_NOISE_CODES: usize = 1;
/// ... AND the whole record spans fewer codes than this: noise that passes the share rule has a
/// sigma below 0.7 codes, so its extremes stay inside; samples farther out are narrow pulses, not
/// noise.
pub(crate) const LEVEL_SPAN_CODES: usize = 8;
/// Least hysteresis of an edge, each side of the middle, in half codes; so also the least distance
/// in codes of two levels that both reach their threshold.
const MIN_HYST: i16 = 4;
/// A code holds 1 / REST of the samples or more: a level a signal rests at. The outermost code of a
/// sine of 4 codes holds a quarter, a code 2 codes off the middle of noise of 1 code 1 / 16.
const REST: u32 = 8;

#[derive(Clone, Debug)]
pub struct LevelHistogram {
    pub(super) hist: [u16; 256],
    pub(super) n: u32,
    extra: Extra,
    rail: Rail,
}

/// What a read sums beside the histogram.
#[derive(Clone, Copy, Debug)]
enum Extra {
    /// A channel without a tone.
    None,
    /// The generator-tone bin of the same pops (tone.rs).
    Tone(crate::tone::Acc),
    /// The Math stream: what the clip to the code span took off the sum and the sum of squares
    /// (`chan_math::pop_excess`).
    Math { sum: i32, sq: u64 },
}

impl Default for LevelHistogram {
    fn default() -> Self {
        LevelHistogram { hist: [0; 256], n: 0, extra: Extra::None, rail: Rail::HIGHEST }
    }
}

/// FIFO pop (sign-extended 8 -> 16) -> signed code.
#[inline(always)]
pub fn code(pop: u16) -> i8 {
    pop as u8 as i8
}

/// The codes of `pops` as the held record keeps them (what `Timing` reads).
#[cfg(test)]
pub(crate) fn kept_codes(pops: &[u16]) -> std::vec::Vec<u8> {
    pops.iter().map(|&p| p as u8).collect()
}

/// 2 x a signed code: the decoders' and Timing's threshold unit.
#[inline(always)]
pub const fn v2(code: i8) -> i16 {
    code as i16 * 2
}

/// The rail of the channel lanes (codes, either side): a channel that reaches it is overdriven, and
/// the signal can be past it. The FPGA limits a channel to its clamp x gain / 1024, which moves
/// with the calibration of the scope. The Math stream has no rail but the code range
/// (`SignalLevels::clipped`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rail(i8);

impl Rail {
    /// Measured from 10 mV/div to 1 V/div on both channels, an overdriven input ends at 118 to 122
    /// codes; 3 codes below that, and above the screen edge at 100.
    pub const HIGHEST: Rail = Rail(115);

    /// The rail of a record taken with `fe`: `HIGHEST`, or where the samples end before it (one
    /// channel alone with a large trim or gain difference of its ADC halves).
    pub fn of(fe: &crate::fe::Fe) -> Rail {
        Rail(fe.top_code().min(i16::from(Rail::HIGHEST.0)) as i8)
    }

    /// Samples or levels from `min` to `max` reach the rail on either side.
    pub fn reached(self, min: i8, max: i8) -> bool {
        max >= self.0 || min <= -self.0
    }

    /// `reached` by the codes in the low bytes and by those in the high bytes of `words`. The rail
    /// is above 0.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path
    pub fn reached_in(self, words: &[u16]) -> [bool; 2] {
        const ONE: u32 = 0x0101_0101;
        let to_bit7 = (128 - i32::from(self.0)) as u32 * ONE;
        // four codes at once: bit 7 of a byte = its magnitude is the rail or more; no byte carries
        // into the next one (at most 128 + 127)
        let reach = |codes: u32| {
            let negative = codes >> 7 & ONE;
            (codes ^ (negative * 0xFF)) + negative + to_bit7
        };
        let (pairs, last) = words.as_chunks::<2>();
        let mut bits = last.iter().fold(0, |bits, &w| bits | reach(w.into()));
        for &[a, b] in pairs {
            bits |= reach(u32::from(a) | u32::from(b) << 16);
        }
        [bits & 0x0080_0080 != 0, bits & 0x8000_8000 != 0]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalLevels {
    pub n: u32,
    /// The extremes of all samples.
    pub min: i8,
    pub max: i8,
    /// The levels: the mode of each half, or its extreme (of a low record without rare codes).
    pub top: i8,
    pub base: i8,
    /// Sum and sum of squares of the codes (exact; mean / RMS vs any ground code via `mean_milli` /
    /// `rms_milli`). Of the Math stream: of the codes before the clip, within
    /// `chan_math::pop_excess`.
    pub sum: i64,
    pub sq: u64,
    /// The generator-tone bin of this read (tone.rs; None = no tone or too few periods).
    pub tone: Option<crate::tone::Bin>,
    /// The rail of the record (of a channel; the Math stream has none).
    pub rail: Rail,
}

impl SignalLevels {
    /// Mean in milli-codes relative to `gnd` (the trace position code).
    #[inline(never)] // once per measured run and reader: one copy
    pub fn mean_milli(&self, gnd: i32) -> i32 {
        if self.n == 0 {
            return 0;
        }
        ((self.sum - i64::from(gnd) * i64::from(self.n)) * 1000 / i64::from(self.n)) as i32
    }

    /// Variance of the codes (code squared, exact before the division): (n sq - sum^2) / n^2, the
    /// AC part of the signal. n <= 2^16 reads, Math codes below 2^15: n sq < 2^62, no overflow.
    pub fn variance(&self) -> u32 {
        let n = u64::from(self.n);
        let sum = self.sum.unsigned_abs();
        let spread = (n * self.sq).saturating_sub(sum * sum);
        u32::try_from(spread / n.max(1) / n.max(1)).unwrap_or(u32::MAX)
    }

    /// RMS in milli-codes relative to `gnd`: sum (v - g)^2 = sq - 2 g sum + n g^2. `moved` = the
    /// true mean less the mean of these samples (milli-codes): it stands for samples moved between
    /// top and base, so the mean square moves by moved x (top + base) about the ground; exact for
    /// two levels.
    pub fn rms_milli(&self, gnd: i32, moved: i32) -> u32 {
        if self.n == 0 {
            return 0;
        }
        let (g, n) = (i64::from(gnd), i64::from(self.n));
        // in i32: |moved| < 2^18 (256 codes), |levels| < 2^10
        let levels = i32::from(self.top) + i32::from(self.base) - 2 * gnd;
        let s2 =
            (self.sq as i64 - 2 * g * self.sum + n * g * g) * 1000 + n * i64::from(moved * levels);
        crate::num::isqrt(s2.max(0) as u64 * 1000 / u64::from(self.n)) as u32
    }

    /// A sample of the Math stream at an end of the code range: the result can be past it.
    pub fn clipped(&self) -> bool {
        self.min == i8::MIN || self.max == i8::MAX
    }

    /// A sample of a channel at its rail.
    pub fn at_rail(&self) -> bool {
        self.rail.reached(self.min, self.max)
    }

    /// Top or base of a channel at its rail; a few samples at the rail are no level.
    pub fn levels_at_rail(&self) -> bool {
        self.rail.reached(self.base, self.top)
    }

    pub fn pkpk(&self) -> u8 {
        (i16::from(self.max) - i16::from(self.min)) as u8
    }
}

impl LevelHistogram {
    /// Most samples one `LevelHistogram` takes: every histogram bin stays exact (no saturation), so
    /// `finish` derives the sum and sum of squares from the bins. The measure take reads at most
    /// take::MEASURE_MAX_POPS per lane (const assert there).
    pub const MAX_N: u32 = u16::MAX as u32;

    /// The levels of a channel with the rail `rail`, which also correlate their pops with the tone
    /// `cfg` (None = plain Levels).
    pub fn of_channel(rail: Rail, cfg: Option<crate::tone::Cfg>) -> LevelHistogram {
        let extra = cfg.map_or(Extra::None, |c| Extra::Tone(crate::tone::Acc::new(c)));
        LevelHistogram { extra, rail, ..LevelHistogram::default() }
    }

    /// The levels of the Math stream (`chan_math::PairStream::lane_b_pops`): mean and RMS are those
    /// of the unclipped codes, the extremes stay in the code span.
    pub fn of_math() -> LevelHistogram {
        LevelHistogram { extra: Extra::Math { sum: 0, sq: 0 }, ..LevelHistogram::default() }
    }

    pub fn add(&mut self, pops: &[u16]) {
        match &mut self.extra {
            Extra::None => {}
            Extra::Tone(t) => t.add(pops),
            Extra::Math { sum, sq } => {
                for &p in pops.iter().filter(|&&p| p > 0xFF) {
                    // |codes| <= 1648, MAX_N pops: `sum` stays below 2^27; (c + e)^2 - c^2 = e (e +
                    // 2 c)
                    let (c, e) = (i32::from(code(p)), crate::chan_math::pop_excess(p));
                    *sum += e;
                    *sq += u64::from((e * (e + 2 * c)) as u32);
                }
            }
        }
        for &p in pops {
            let i = (p as u8 ^ 0x80) as usize;
            self.hist[i] = self.hist[i].saturating_add(1);
        }
        self.n += pops.len() as u32;
        debug_assert!(self.n <= Self::MAX_N);
    }

    pub fn finish(&self) -> Option<SignalLevels> {
        let at = |i: usize| (i as u8 ^ 0x80) as i8;
        let lo = self.hist.iter().position(|&h| h != 0)?;
        let hi = 255 - self.hist.iter().rev().position(|&h| h != 0)?;
        let mid = (lo + hi) / 2;
        let need = (self.n / 32).max(1) as u16;
        // mode of each half (ties -> the outer code); a plateau = the mode holds >= `need` samples,
        // or NARROW_MODE and twice the code next to the middle, where the noise tail of the other
        // level is highest; AND the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half, more
        // than half of it below `need` (coherent sampling, e.g. 12.5 samples per period, fills ~25
        // codes equally, each >= n/32, so the bare `need` would
        // pick an arbitrary code; a 'mode >= 4 x mean occupied code' rule loses a square's top to
        // its edge / overshoot codes); else the extreme (ramp, sine without plateau) or
        // `low_levels`
        let mode = |range: core::ops::RangeInclusive<usize>, outer_hi: bool, extreme: usize| {
            let mut total = 0u32;
            let (r0, r1) = (*range.start(), *range.end());
            let mut best = if outer_hi { r1 } else { r0 };
            for i in range {
                let (h, b) = (self.hist[i], self.hist[best]);
                total += u32::from(h);
                if h > b || h == b && (i > best) == outer_hi {
                    best = i;
                }
            }
            let (c0, c1) =
                (best.saturating_sub(PLATEAU_CODES).max(r0), (best + PLATEAU_CODES).min(r1));
            let cluster: u32 = (c0..=c1).map(|i| u32::from(self.hist[i])).sum();
            // density: cluster / cluster codes >= PLATEAU_DENSITY x total / half codes (device
            // record: the 1 kHz sine at 2 us/div = a 13-code slope, half 7 codes, mode +- 2 = 5 of
            // them -> 'plateau' top 0 of max 6)
            let dense =
                cluster * (r1 - r0 + 1) as u32 >= PLATEAU_DENSITY * total * (c1 - c0 + 1) as u32;
            let inner = self.hist[if outer_hi { r0 } else { r1 }];
            let held = self.hist[best];
            let wide = held >= need && cluster * PLATEAU >= total;
            let narrow = held >= NARROW_MODE && held / 2 >= inner && cluster * 2 > total;
            if (wide || narrow) && dense { best } else { extreme }
        };
        // one level (DC + noise): a span under LEVEL_SPAN_CODES and all but < 1/32 of the samples
        // within the record's mode +- LEVEL_NOISE_CODES -> top = base = that mode (device record:
        // GND CH1 -3..0, mean -1.04, sigma 0.5: the halves split at the range mid put the noise
        // peak in one half -> no plateau -> extremes 0/-3, FPGA -1/-1)
        let g = (lo..=hi).fold(lo, |b, i| if self.hist[i] > self.hist[b] { i } else { b });
        let near: u32 = (g.saturating_sub(LEVEL_NOISE_CODES).max(lo)
            ..=(g + LEVEL_NOISE_CODES).min(hi))
            .map(|i| u32::from(self.hist[i]))
            .sum();
        let low = hi - lo < LEVEL_SPAN_CODES;
        let (top, base) = if low && near + u32::from(need) > self.n {
            (g, g)
        } else {
            let (high, deep) = if low { self.low_levels(lo, hi, need.into()) } else { (hi, lo) };
            (
                if hi > mid { mode(mid + 1..=hi, true, high) } else { high },
                mode(lo..=mid, false, deep),
            )
        };
        // n <= MAX_N: no bin saturated, the bins give the exact sums (256 terms, |code| <= 128).
        let (mut sum, mut sq) = (0i64, 0u64);
        for (i, &h) in self.hist.iter().enumerate().take(hi + 1).skip(lo) {
            let c = i32::from(at(i));
            sum += i64::from(i32::from(h) * c);
            sq += u64::from(h) * (c * c) as u64;
        }
        let tone = match &self.extra {
            Extra::None => None,
            Extra::Tone(t) => t.finish(sum as i32 as f32 / self.n as f32),
            Extra::Math { sum: over, sq: over_sq } => {
                (sum, sq) = (sum + i64::from(*over), sq + over_sq);
                None
            }
        };
        Some(SignalLevels {
            n: self.n,
            min: at(lo),
            max: at(hi),
            top: at(top),
            base: at(base),
            sum,
            sq,
            tone,
            rail: self.rail,
        })
    }

    /// Top and base (bins) of a low record `lo..=hi` without a plateau. One noise code is a large
    /// part of its height: it moves the middle, and with the hysteresis of `Thresholds::of` the
    /// signal then misses a threshold. So the outer codes that together hold less than `need`, the
    /// noise share, are no level. A pulse that holds more keeps its top, also if spread over two
    /// codes.
    fn low_levels(&self, lo: usize, hi: usize, need: u32) -> (usize, usize) {
        let (top, base) =
            (self.outer_level(hi as u8, -1, need), self.outer_level(lo as u8, 1, need));
        // Levels closer than both thresholds would leave only the noise to cross them. Noise thins
        // out to both sides; a signal rests at one of its levels at least.
        let apart = top >= base + MIN_HYST as usize;
        let rests = u32::from(self.hist[top].max(self.hist[base])) >= self.n / REST;
        if apart && rests { (top, base) } else { (hi, lo) }
    }

    /// The first bin from `bin` inward up to which `need` samples lie; the record holds as many.
    #[inline(never)] // one copy for both ends
    fn outer_level(&self, mut bin: u8, inward: i8, need: u32) -> usize {
        let mut held = u32::from(self.hist[usize::from(bin)]);
        while held < need {
            bin = bin.wrapping_add_signed(inward);
            held += u32::from(self.hist[usize::from(bin)]);
        }
        usize::from(bin)
    }
}

/// Levels of read 1 (codes x 2, so the mid of an odd span stays exact).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thresholds {
    /// The levels between which an edge is timed: 10 % and 90 %, moved out to a whole half code.
    /// Exact ones would give the same time on a slow edge, as the crossing is seen only where the
    /// code changes. `Thresholds::scale_swings` makes the time that of 10 % to 90 %.
    pub lo10: i16,
    pub mid: i16,
    pub hi90: i16,
    /// Top less base.
    pub amp: i16,
    pub hyst: i16,
    /// Half width of the line-fit band around mid (>= hyst): amp/20 gives a 0.1 code/step ramp ~120
    /// samples and 1.08 steps worst period error; amp/8 would take ~310 samples.
    pub fit: i16,
}

impl Thresholds {
    /// None: flat record (top == base): no edges to time.
    pub fn of(l: &SignalLevels) -> Option<Thresholds> {
        let (t, b) = (i16::from(l.top) * 2, i16::from(l.base) * 2);
        if t <= b {
            return None;
        }
        let amp = t - b;
        let cut = amp / 10;
        Some(Thresholds {
            lo10: b + cut,
            mid: (t + b) / 2,
            hi90: t - cut,
            amp,
            hyst: (amp / 20).max(MIN_HYST),
            fit: (amp / 8).max((amp / 20).max(MIN_HYST)),
        })
    }

    /// These levels as seen by one edge direction (`toward`): rising as is; falling negated, so
    /// lo10 / hi90 swap roles (the start level of a falling edge is -hi90, its end -lo10).
    /// Timing::cross is exact under the negation (cross_is_negation_symmetric).
    #[inline(always)]
    pub(super) fn toward(self, rising: bool) -> Thresholds {
        if rising {
            self
        } else {
            Thresholds { lo10: -self.hi90, mid: -self.mid, hi90: -self.lo10, ..self }
        }
    }

    /// In a direction's frame: `x` ends that edge's fit episode (beyond the fit band, or the
    /// opposite edge confirmed).
    #[inline(always)]
    pub(super) fn ends_fit(&self, x: i16) -> bool {
        x >= self.mid + self.fit || self.opposite(x)
    }

    /// In a direction's frame: `x` confirms the opposite edge.
    #[inline(always)]
    pub(super) fn opposite(&self, x: i16) -> bool {
        x <= self.mid - self.hyst
    }

    /// In a direction's frame: `x` is on the far side of the fit band (that edge's episode
    /// restarts).
    #[inline(always)]
    pub(super) fn far(&self, x: i16) -> bool {
        x <= self.mid - self.fit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub sum: i64,
    pub count: u32,
}

impl Sums {
    pub(super) fn push(&mut self, v: i64) {
        self.sum += v;
        self.count += 1;
    }

    /// Mean in 1/256 steps.
    pub fn mean(&self) -> Option<i64> {
        (self.count > 0).then(|| self.sum / i64::from(self.count))
    }
}
