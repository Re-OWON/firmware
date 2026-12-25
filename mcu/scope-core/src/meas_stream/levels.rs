//! Read 0 of the measurement: the sample codes, the level histogram (`Levels`, `Levels2`) and its
//! sums, the plateau constants and the thresholds they give.

/// A level plateau: the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half's samples
/// (Levels::finish). Ramp ~8 %, sine ~18 %, coherent 12.5 samples per period sine ~23 % = flat
/// (extreme); square >= 50 % even with tilt / ringing.
const PLATEAU: u32 = 3;
const PLATEAU_CODES: usize = 2;
/// ... AND the cluster is >= PLATEAU_DENSITY x as dense (samples per code) as its whole half: a
/// slope segment or a small signal whose half spans only a few codes fills them evenly (cluster =
/// the half), so it is no plateau.
const PLATEAU_DENSITY: u32 = 2;
/// One level: the record's mode +- LEVEL_NOISE_CODES holds all but < 1/32 of the samples (noise of
/// a DC level).
const LEVEL_NOISE_CODES: usize = 1;
/// ... AND the whole record spans fewer codes than this: noise that passes the share rule has a
/// sigma below 0.7 codes, so its extremes stay inside; samples farther out are narrow pulses, not
/// noise.
pub(crate) const LEVEL_SPAN_CODES: usize = 8;

#[derive(Clone, Debug)]
pub struct Levels {
    pub(super) hist: [u16; 256],
    pub(super) n: u32,
    /// The generator-tone bin of the same pops (tone.rs; None = no tone asked for this read).
    tone: Option<crate::tone::Acc>,
}

impl Default for Levels {
    fn default() -> Self {
        Levels { hist: [0; 256], n: 0, tone: None }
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

/// A record sample as Timing reads it: FIFO pops (u16) or the kept read-0 codes (u8) of the
/// one-read measure replay, without a u8 -> u16 stage copy.
pub trait Sample: Copy {
    /// The signed code.
    fn code(self) -> i8;

    /// 2 x the code: the decoders' and Timing's threshold unit.
    #[inline(always)]
    fn v2(self) -> i16 {
        i16::from(self.code()) * 2
    }
}

impl Sample for u16 {
    #[inline(always)]
    fn code(self) -> i8 {
        code(self)
    }
}

impl Sample for u8 {
    #[inline(always)]
    fn code(self) -> i8 {
        self as i8
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LevelResult {
    pub n: u32,
    pub min: i8,
    pub max: i8,
    pub top: i8,
    pub base: i8,
    /// Sum and sum of squares of the codes (exact; mean / RMS vs any ground code via `mean_milli`
    /// / `rms_milli`).
    pub sum: i64,
    pub sq: u64,
    /// The generator-tone bin of this read (tone.rs; None = no tone or too few periods).
    pub tone: Option<crate::tone::Bin>,
}

/// The derived format, `tone` only when there is one: the recorded result hashes (the golden
/// hash of meas_stream.rs, the run logs of fpgamap) stay those of a tone-less read.
impl core::fmt::Debug for LevelResult {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut d = f.debug_struct("LevelResult");
        d.field("n", &self.n)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("top", &self.top)
            .field("base", &self.base);
        d.field("sum", &self.sum).field("sq", &self.sq);
        if let Some(t) = &self.tone {
            d.field("tone", t);
        }
        d.finish()
    }
}

impl LevelResult {
    /// Mean in milli-codes relative to `gnd` (the trace position code).
    pub fn mean_milli(&self, gnd: i32) -> i32 {
        if self.n == 0 {
            return 0;
        }
        ((self.sum - i64::from(gnd) * i64::from(self.n)) * 1000 / i64::from(self.n)) as i32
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

    pub fn pkpk(&self) -> u8 {
        (i16::from(self.max) - i16::from(self.min)) as u8
    }
}

impl Levels {
    /// Most samples one `Levels` takes: every histogram bin stays exact (no saturation), so
    /// `finish` derives the sum and sum of squares from the bins. The measure take reads at
    /// most take::MEASURE_MAX_POPS per lane (const assert there).
    pub const MAX_N: u32 = u16::MAX as u32;

    /// Levels that also correlate their pops with the tone `cfg` (None = plain Levels).
    pub fn with_tone(cfg: Option<crate::tone::Cfg>) -> Levels {
        Levels { tone: cfg.map(crate::tone::Acc::new), ..Levels::default() }
    }

    pub fn add(&mut self, pops: &[u16]) {
        if let Some(t) = &mut self.tone {
            t.add(pops);
        }
        for &p in pops {
            let i = (p as u8 ^ 0x80) as usize;
            self.hist[i] = self.hist[i].saturating_add(1);
        }
        self.n += pops.len() as u32;
        debug_assert!(self.n <= Self::MAX_N);
    }

    pub fn finish(&self) -> Option<LevelResult> {
        let at = |i: usize| (i as u8 ^ 0x80) as i8;
        let lo = self.hist.iter().position(|&h| h != 0)?;
        let hi = 255 - self.hist.iter().rev().position(|&h| h != 0)?;
        let mid = (lo + hi) / 2;
        let need = (self.n / 32).max(1) as u16;
        // mode of each half (ties -> the outer code); a plateau = the mode holds >= `need` samples
        // AND the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half (seen on the
        // device: coherent sampling, e.g. 12.5 samples per period, fills ~25 codes equally,
        // each >= n/32, so the bare `need` picked an arbitrary code: unit sine base 0, ramp
        // top 2; a 'mode >= 4 x mean occupied code' rule lost the device's 10 kHz square top (62 ->
        // max 65) to its edge / overshoot codes); else the extreme (ramp, sine without
        // plateau)
        let mode = |range: core::ops::RangeInclusive<usize>, outer_hi: bool, extreme: usize| {
            let mut best = extreme;
            let mut total = 0u32;
            let (r0, r1) = (*range.start(), *range.end());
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
            // record: the 1 kHz sine at 2 us/div = a 13-code slope, half 7 codes, mode
            // +- 2 = 5 of them -> 'plateau' top 0 of max 6)
            let dense =
                cluster * (r1 - r0 + 1) as u32 >= PLATEAU_DENSITY * total * (c1 - c0 + 1) as u32;
            if self.hist[best] >= need && cluster * PLATEAU >= total && dense {
                best
            } else {
                extreme
            }
        };
        // one level (DC + noise): a span under LEVEL_SPAN_CODES and all but < 1/32 of the samples
        // within the record's mode +- LEVEL_NOISE_CODES -> top =
        // base = that mode (device record: GND CH1 -3..0, mean -1.04, sigma 0.5: the halves split
        // at the range mid put the noise peak in one half -> no plateau -> extremes 0/-3,
        // FPGA -1/-1)
        let g = (lo..=hi).fold(lo, |b, i| if self.hist[i] > self.hist[b] { i } else { b });
        let near: u32 = (g.saturating_sub(LEVEL_NOISE_CODES).max(lo)
            ..=(g + LEVEL_NOISE_CODES).min(hi))
            .map(|i| u32::from(self.hist[i]))
            .sum();
        let (top, base) = if hi - lo < LEVEL_SPAN_CODES && near + u32::from(need) > self.n {
            (g, g)
        } else {
            (if hi > mid { mode(mid + 1..=hi, true, hi) } else { hi }, mode(lo..=mid, false, lo))
        };
        // n <= MAX_N: no bin saturated, the bins give the exact sums (256 terms, |code| <= 128).
        let (mut sum, mut sq) = (0i64, 0u64);
        for (i, &h) in self.hist.iter().enumerate().take(hi + 1).skip(lo) {
            let c = i32::from(at(i));
            sum += i64::from(i32::from(h) * c);
            sq += u64::from(h) * (c * c) as u64;
        }
        Some(LevelResult {
            n: self.n,
            min: at(lo),
            max: at(hi),
            top: at(top),
            base: at(base),
            sum,
            sq,
            tone: self.tone.and_then(|t| t.finish(sum as i32 as f32 / self.n as f32)),
        })
    }
}

/// Levels of read 1 (codes x 2, so the mid of an odd span stays exact).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels2 {
    pub lo10: i16,
    pub mid: i16,
    pub hi90: i16,
    pub hyst: i16,
    /// Half width of the line-fit band around mid (>= hyst; measured: amp/20 gave the device's 0.1
    /// code/step ramp ~120 samples -> 1.08 steps worst period error; amp/8 -> ~310 samples).
    pub fit: i16,
}

impl Levels2 {
    /// None: flat record (top == base): no edges to time.
    pub fn of(l: &LevelResult) -> Option<Levels2> {
        let (t, b) = (i16::from(l.top) * 2, i16::from(l.base) * 2);
        if t <= b {
            return None;
        }
        let amp = t - b;
        Some(Levels2 {
            lo10: b + amp / 10,
            mid: (t + b) / 2,
            hi90: t - amp / 10,
            hyst: (amp / 20).max(4),
            fit: (amp / 8).max((amp / 20).max(4)),
        })
    }

    /// These levels as seen by one edge direction (`toward`): rising as is; falling negated, so
    /// lo10 / hi90 swap roles (the start level of a falling edge is -hi90, its end -lo10).
    /// Timing::cross is exact under the negation (cross_is_negation_symmetric).
    #[inline(always)]
    pub(super) fn toward(self, rising: bool) -> Levels2 {
        if rising {
            self
        } else {
            Levels2 { lo10: -self.hi90, mid: -self.mid, hi90: -self.lo10, ..self }
        }
    }

    /// In a direction's frame: `x` ends that edge's fit episode (beyond the fit band, or the
    /// opposite edge confirmed).
    #[inline(always)]
    pub(super) fn ends_fit(&self, x: i16) -> bool {
        x >= self.mid + self.fit || x <= self.mid - self.hyst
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
