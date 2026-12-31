//! Read 0 of the measurement: the sample codes, the level histogram (`LevelHistogram`,
//! `Thresholds`) and its sums, the plateau constants and the thresholds they give.

use core::ops::RangeInclusive;

/// A level plateau: the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half's samples
/// (LevelHistogram::plateau). Ramp ~8 %, sine ~18 %, coherent 12.5 samples per period sine ~23 % =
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
/// The outer eighths of a record's span, on each side, in which its top and base lie when it rests
/// between them; the quarter that is left is the middle.
const OUTER_EIGHTHS: usize = 3;
/// Least share of the samples at the rest level between two levels: below it the edges cross the
/// middle as those of a signal of two levels.
const RESTS: u32 = 16;
/// Fewest codes of an outer part: one of 2 x PLATEAU_CODES + 1 codes or little more is one cluster
/// in every signal, also in a small sine.
const OUTER_CODES: usize = 7;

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

/// `SignalLevels::variance` of `n` codes with the sum `sum` and the sum of squares `sq`.
fn variance(n: u32, sum: u64, sq: u64) -> u32 {
    let n = u64::from(n);
    let spread = (n * sq).saturating_sub(sum * sum);
    u32::try_from(spread / n.max(1) / n.max(1)).unwrap_or(u32::MAX)
}

/// The sums of one channel's codes that a Math read splits on its way, the codes + 128. A record
/// has at most 2^16 of them: 2^16 x 255^2 fits a u32.
#[derive(Clone, Copy, Debug, Default)]
pub struct CodeSums {
    n: u32,
    sum: u32,
    sq: u32,
}

impl CodeSums {
    pub const NONE: CodeSums = CodeSums { n: 0, sum: 0, sq: 0 };

    /// Two FIFO words `words` into the sums of the low (CH1) and the high bytes (CH2).
    #[inline(always)] // a few instructions of a per-sample loop
    pub fn add_words([low, high]: &mut [CodeSums; 2], words: u32) {
        let codes = words ^ 0x8080_8080;
        low.add_two(codes & 0x00FF_00FF);
        high.add_two(codes >> 8 & 0x00FF_00FF);
    }

    #[inline(always)]
    fn add_two(&mut self, codes: u32) {
        let (a, b) = (codes & 0xFFFF, codes >> 16);
        self.n += 2;
        self.sum += a + b;
        self.sq += a * a + b * b;
    }

    /// The sums of more codes of the same record.
    pub fn add(&mut self, more: &CodeSums) {
        (self.n, self.sum, self.sq) = (self.n + more.n, self.sum + more.sum, self.sq + more.sq);
    }

    /// `SignalLevels::variance` of the codes, below 2^14.
    pub fn variance(&self) -> u16 {
        variance(self.n, self.sum.into(), self.sq.into()) as u16
    }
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

    /// The code of the upper rail; the lower one is its negative.
    pub const fn code(self) -> i16 {
        self.0 as i16
    }

    /// The rail of a record taken with `fe`: `HIGHEST`, or where the samples end before it (one
    /// channel alone with a large trim or gain difference of its ADC halves).
    pub fn of(fe: &crate::fe::Fe) -> Rail {
        Rail(fe.top_code().min(i16::from(Rail::HIGHEST.0)) as i8)
    }

    /// Samples or levels from `min` to `max` reach the rail on either side.
    pub fn reached(self, min: i8, max: i8) -> bool {
        max >= self.0 || min <= -self.0
    }

    /// Four codes at once: bit 7 of a byte of the result = the magnitude of that byte of `codes` is
    /// the rail or more. The rail is above 0, so no byte carries into the next one (at most 128 +
    /// 127).
    #[inline(always)] // a few instructions of a per-sample loop
    pub fn reach(self, codes: u32) -> u32 {
        const ONE: u32 = 0x0101_0101;
        let to_bit7 = (128 - i32::from(self.0)) as u32 * ONE;
        let negative = codes >> 7 & ONE;
        (codes ^ (negative * 0xFF)) + negative + to_bit7
    }

    /// The `reach` results `bits` of words (two per u32) tell it of a low byte, of a high byte.
    #[inline(always)]
    pub fn reached_bytes(bits: u32) -> [bool; 2] {
        [bits & 0x0080_0080 != 0, bits & 0x8000_8000 != 0]
    }

    /// `reached` by the codes in the low bytes and by those in the high bytes of `words`.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path
    pub fn reached_in(self, words: &[u16]) -> [bool; 2] {
        let (pairs, last) = words.as_chunks::<2>();
        let mut bits = last.iter().fold(0, |bits, &w| bits | self.reach(w.into()));
        for &[a, b] in pairs {
            bits |= self.reach(u32::from(a) | u32::from(b) << 16);
        }
        Rail::reached_bytes(bits)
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
    /// The level in the middle at which a signal of three levels, or a burst, rests: no top and no
    /// base. The edges are timed from here to the top (`Thresholds::of`).
    pub rest: Option<i8>,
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
        variance(self.n, self.sum.unsigned_abs(), self.sq)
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
        let mut rest = None;
        let (top, base) = if low && near + u32::from(need) > self.n {
            (g, g)
        } else if low {
            let (high, deep) = self.low_levels(lo, hi, need.into());
            let top = if hi > mid { self.plateau(mid + 1..=hi, mid + 1..=hi, true) } else { None };
            (top.unwrap_or(high), self.plateau(lo..=mid, lo..=mid, false).unwrap_or(deep))
        } else {
            let outer = (hi - lo) * OUTER_EIGHTHS / 8;
            rest = self.rest_level(lo, hi, outer);
            // the first codes of the upper part and of the middle
            let (up, down) =
                if rest.is_some() { (hi - outer + 1, lo + outer) } else { (mid + 1, mid + 1) };
            (
                self.plateau(up..=hi, mid + 1..=hi, true).unwrap_or(hi),
                self.plateau(lo..=down - 1, lo..=mid, false).unwrap_or(lo),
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
            rest: rest.map(at),
            sum,
            sq,
            tone,
            rail: self.rail,
        })
    }

    /// The mode of `part` (ties -> the outer code), if it is a plateau. `part` = the samples of
    /// one `half`, or what the rest level in the middle leaves of them. A plateau holds `need` =
    /// 1/32 of the samples, or NARROW_MODE and twice the code next to the middle, where the noise
    /// tail of the other level is highest; AND the mode +- PLATEAU_CODES holds 1 / PLATEAU of the
    /// part, more than half of it below `need`. Coherent sampling, e.g. 12.5 samples per period,
    /// fills ~25 codes equally with more than `need` each, which alone would pick an arbitrary
    /// code; a rule 'mode at least 4 x the mean occupied code' loses a square's top to its edge /
    /// overshoot codes. None: the extreme is the level (ramp, sine without plateau), or that of
    /// `low_levels`.
    #[inline(never)] // one copy for all parts
    fn plateau(
        &self,
        part: RangeInclusive<usize>,
        half: RangeInclusive<usize>,
        outer_hi: bool,
    ) -> Option<usize> {
        let need = (self.n / 32).max(1) as u16;
        let (r0, r1) = (*part.start(), *part.end());
        let (best, total) = self.mode(part.clone(), outer_hi);
        let (cluster, codes) = self.cluster(best, &part);
        // density: cluster / cluster codes >= PLATEAU_DENSITY x total / half codes (device
        // record: the 1 kHz sine at 2 us/div = a 13-code slope, half 7 codes, mode +- 2 = 5 of
        // them -> 'plateau' top 0 of max 6)
        let dense = cluster * half.clone().count() as u32 >= PLATEAU_DENSITY * total * codes;
        let inner = self.hist[if outer_hi { r0 } else { r1 }];
        let held = self.hist[best];
        let stands_out = held / 2 >= inner;
        let wide = held >= need && cluster * PLATEAU >= total && (part == half || stands_out);
        let narrow = held >= NARROW_MODE && stands_out && cluster * 2 > total;
        ((wide || narrow) && dense).then_some(best)
    }

    /// The level at which the signal rests between the `outer` codes at each end of `lo..=hi`:
    /// the mode there is at least twice the codes next to the middle, its cluster holds more than
    /// half of the middle and 1 / RESTS of the record, if each outer part is one level too. If
    /// none is (a burst) it holds more than a sine leaves in the middle: at most a quarter from 7
    /// samples per period on.
    fn rest_level(&self, lo: usize, hi: usize, outer: usize) -> Option<usize> {
        if outer < OUTER_CODES {
            return None;
        }
        let middle = lo + outer..=hi - outer;
        let (best, total) = self.mode(middle.clone(), false);
        let (cluster, _) = self.cluster(best, &middle);
        let beside = self.hist[middle.start() - 1].max(self.hist[middle.end() + 1]);
        if self.hist[best] / 2 < beside || cluster * 2 <= total || cluster < self.n / RESTS {
            return None;
        }
        let outer_part = |part: RangeInclusive<usize>, inner: usize| {
            let (level, total) = self.mode(part.clone(), false);
            let sharp = self.cluster(level, &part).0 * 8 >= total * 7;
            // not the noise of a level in the middle, and more samples than the peaks of an
            // overshoot, the noise share
            let is_level = self.hist[level] / 2 >= self.hist[inner] && total >= self.n / 32;
            (sharp, is_level)
        };
        let (low, high) = (lo + outer - 1, hi - outer + 1);
        let rests = match (outer_part(lo..=low, low), outer_part(high..=hi, high)) {
            ((true, low_is), (true, high_is)) => low_is && high_is,
            ((false, _), (false, _)) => cluster * 16 >= self.n * 5,
            // two levels, one of them in the middle under a large overshoot
            _ => false,
        };
        rests.then_some(best)
    }

    /// The bin of `part` with the most samples (ties -> the upper or the lower one) and the samples
    /// of `part`.
    fn mode(&self, part: RangeInclusive<usize>, ties_up: bool) -> (usize, u32) {
        let mut best = if ties_up { *part.end() } else { *part.start() };
        let mut total = 0u32;
        for i in part {
            let (h, b) = (self.hist[i], self.hist[best]);
            total += u32::from(h);
            if h > b || h == b && (i > best) == ties_up {
                best = i;
            }
        }
        (best, total)
    }

    /// The samples of `mode` +- PLATEAU_CODES inside `part` and how many codes these are.
    fn cluster(&self, mode: usize, part: &RangeInclusive<usize>) -> (u32, u32) {
        let c0 = mode.saturating_sub(PLATEAU_CODES).max(*part.start());
        let c1 = (mode + PLATEAU_CODES).min(*part.end());
        ((c0..=c1).map(|i| u32::from(self.hist[i])).sum(), (c1 - c0 + 1) as u32)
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
    /// Top less base, or less the rest level.
    pub amp: i16,
    pub hyst: i16,
    /// Half width of the line-fit band around mid (>= hyst): amp/20 gives a 0.1 code/step ramp ~120
    /// samples and 1.08 steps worst period error; amp/8 would take ~310 samples.
    pub fit: i16,
}

impl Thresholds {
    /// None: flat record (top == base): no edges to time. A signal that rests in the middle is
    /// timed on its part above the rest level: halfway between top and base its noise alone would
    /// cross.
    pub fn of(l: &SignalLevels) -> Option<Thresholds> {
        let (t, b) = (i16::from(l.top) * 2, i16::from(l.rest.unwrap_or(l.base)) * 2);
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
