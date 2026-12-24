//! Measurement of a held record by the MCU: the record streams through in the order of the samples
//! (`add`), without a copy, and every result is a pure function of the record.
//!
//! Read 0, `Levels`: histogram -> extremes, sums, top, base and thresholds. Read 1, `Timing`: mid
//! crossings with hysteresis (edges, widths) and 10 % / 90 % crossings (rise and fall times).
//! Times are in 1/256 of a step (`SUB`), interpolated between the two samples around the level.
//! Amplitudes are ADC codes relative to the screen centre, 1 code = 1 pixel.

/// 1/256 step units per step.
pub const SUB: i64 = 256;
/// A level plateau: the mode +- PLATEAU_CODES holds >= 1 / PLATEAU of its half's samples (Levels::finish). Ramp ~8 %,
/// sine ~18 %, coherent 12.5 samples per period sine ~23 % = flat (extreme); square >= 50 % even with tilt / ringing.
pub const PLATEAU: u32 = 3;
pub const PLATEAU_CODES: usize = 2;
/// ... AND the cluster is >= PLATEAU_DENSITY x as dense (samples per code) as its whole half: a slope segment or a
/// small signal whose half spans only a few codes fills them evenly (cluster = the half), so it is no plateau.
pub const PLATEAU_DENSITY: u32 = 2;
/// One level: the record's mode +- LEVEL_NOISE_CODES holds all but < 1/32 of the samples (noise of a DC level).
pub const LEVEL_NOISE_CODES: usize = 1;
/// ... AND the whole record spans fewer codes than this: noise that passes the share rule has a sigma below 0.7 codes,
/// so its extremes stay inside; samples farther out are narrow pulses, not noise.
pub const LEVEL_SPAN_CODES: usize = 8;

#[derive(Clone, Debug)]
pub struct Levels {
    hist: [u16; 256],
    n: u32,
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

/// A record sample as Timing reads it: 2 x its signed code (FIFO pops (u16) or the kept read-0 codes (u8)
/// of the one-read measure replay, without a u8 -> u16 stage copy).
pub trait Sample: Copy {
    fn v2(self) -> i16;
}

impl Sample for u16 {
    #[inline(always)]
    fn v2(self) -> i16 {
        i16::from(code(self)) * 2
    }
}

impl Sample for u8 {
    #[inline(always)]
    fn v2(self) -> i16 {
        i16::from(self as i8) * 2
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LevelResult {
    pub n: u32,
    pub min: i8,
    pub max: i8,
    pub top: i8,
    pub base: i8,
    /// Sum and sum of squares of the codes (exact; mean / RMS vs any ground code via `mean_milli` / `rms_milli`).
    pub sum: i64,
    pub sq: u64,
    /// The generator-tone bin of this read (tone.rs; None = no tone or too few periods).
    pub tone: Option<crate::tone::Bin>,
}

/// The derived format, `tone` only when there is one: the recorded level vectors (d7f_vectors, the golden hash) stay
/// the text of a tone-less read.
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

    /// RMS in milli-codes relative to `gnd`: sum (v - g)^2 = sq - 2 g sum + n g^2.
    pub fn rms_milli(&self, gnd: i32) -> u32 {
        if self.n == 0 {
            return 0;
        }
        let g = i64::from(gnd);
        let s2 = self.sq as i64 - 2 * g * self.sum + i64::from(self.n) * g * g;
        isqrt((s2.max(0) as u64 * 1_000_000) / u64::from(self.n)) as u32
    }

    pub fn pkpk(&self) -> u8 {
        (i16::from(self.max) - i16::from(self.min)) as u8
    }
}

/// Floor square root, digit by digit (exact for all u64; no float, no table: `u64::isqrt` and libm::sqrt each pull a
/// 256 B table into the hot region).
fn isqrt(mut v: u64) -> u64 {
    let mut root = 0u64;
    let mut bit = 1u64 << 62;
    while bit > v {
        bit >>= 2;
    }
    while bit != 0 {
        if v >= root + bit {
            v -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root
}

impl Levels {
    /// Most samples one `Levels` takes: every histogram bin stays exact (no saturation), so `finish` derives the sum
    /// and sum of squares from the bins. The measure take reads at most
    /// take::MEASURE_MAX_POPS per lane (const assert there).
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
        // mode of each half (ties -> the outer code); a plateau = the mode holds >= `need` samples AND the mode +-
        // PLATEAU_CODES holds >= 1 / PLATEAU of its half (seen on the device: coherent sampling, e.g. 12.5 samples per
        // period, fills ~25 codes equally, each >= n/32, so the bare `need` picked an arbitrary code: unit sine base 0,
        // ramp top 2; a 'mode >= 4 x mean occupied code' rule lost the device's 10 kHz square top (62 -> max 65) to its
        // edge / overshoot codes); else the extreme (ramp, sine without plateau)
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
            // density: cluster / cluster codes >= PLATEAU_DENSITY x total / half codes (device record: the
            // 1 kHz sine at 2 us/div = a 13-code slope, half 7 codes, mode +- 2 = 5 of them -> 'plateau' top 0 of max 6)
            let dense =
                cluster * (r1 - r0 + 1) as u32 >= PLATEAU_DENSITY * total * (c1 - c0 + 1) as u32;
            if self.hist[best] >= need && cluster * PLATEAU >= total && dense {
                best
            } else {
                extreme
            }
        };
        // one level (DC + noise): a span under LEVEL_SPAN_CODES and all but < 1/32 of the samples within the record's
        // mode +- LEVEL_NOISE_CODES -> top =
        // base = that mode (device record: GND CH1 -3..0, mean -1.04, sigma 0.5: the halves split at
        // the range mid put the noise peak in one half -> no plateau -> extremes 0/-3, FPGA -1/-1)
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
            tone: self.tone.and_then(|t| t.finish()),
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
    /// Half width of the line-fit band around mid (>= hyst; measured: amp/20 gave the device's 0.1 code/step
    /// ramp ~120 samples -> 1.08 steps worst period error; amp/8 -> ~310 samples).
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

    /// These levels as seen by one edge direction (`toward`): rising as is; falling negated, so lo10 / hi90 swap roles
    /// (the start level of a falling edge is -hi90, its end -lo10). Timing::cross is exact under the negation
    /// (cross_is_negation_symmetric).
    #[inline(always)]
    fn toward(self, rising: bool) -> Levels2 {
        if rising {
            self
        } else {
            Levels2 { lo10: -self.hi90, mid: -self.mid, hi90: -self.lo10, ..self }
        }
    }

    /// In a direction's frame: `x` ends that edge's fit episode (beyond the fit band, or the opposite edge confirmed).
    #[inline(always)]
    fn ends_fit(&self, x: i16) -> bool {
        x >= self.mid + self.fit || x <= self.mid - self.hyst
    }

    /// In a direction's frame: `x` is on the far side of the fit band (that edge's episode restarts).
    #[inline(always)]
    fn far(&self, x: i16) -> bool {
        x <= self.mid - self.fit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub sum: i64,
    pub count: u32,
}

impl Sums {
    fn push(&mut self, v: i64) {
        self.sum += v;
        self.count += 1;
    }

    /// Mean in 1/256 steps.
    pub fn mean(&self) -> Option<i64> {
        (self.count > 0).then(|| self.sum / i64::from(self.count))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimingResult {
    /// Rising mid crossings: count, first and last (1/256 steps).
    pub rising: u32,
    pub first_rise: i64,
    pub last_rise: i64,
    pub high: Sums,
    pub low: Sums,
    pub rise: Sums,
    pub fall: Sums,
}

impl TimingResult {
    /// Time from the first to the last rising edge (1/256 steps, > 0) and the number of periods in it (>= 1).
    /// None below 2.3 steps per period: near two steps the cycles that stay inside the hysteresis band are missed and
    /// the count is wrong (a sine of 2.08 steps read as 2.27).
    pub fn periods(&self) -> Option<(u64, u64)> {
        let (span, periods) = (
            (self.last_rise - self.first_rise).max(0) as u64,
            u64::from(self.rising).saturating_sub(1),
        );
        (periods > 0 && span * 10 >= periods * 23 * SUB as u64).then_some((span, periods))
    }

    /// Period in whole 1/256 steps (>= 2 rising edges).
    pub fn period(&self) -> Option<i64> {
        (self.rising >= 2)
            .then(|| (self.last_rise - self.first_rise) / (i64::from(self.rising) - 1))
    }

    /// Duty in 1/1000 from the mean high and low widths.
    pub fn duty_permille(&self) -> Option<u32> {
        let (h, l) = (self.high.mean()?, self.low.mean()?);
        (h + l > 0).then(|| ((h * 1000 + (h + l) / 2) / (h + l)) as u32)
    }
}

/// Band samples of one edge for a least-squares line fit (measured: the last mid crossing alone jittered by
/// noise / slope, +-2..8 steps per period on the unit's 1250-step sine / ramp; FPGA within 1). The episode starts at the
/// last sample on the far side of the fit band (mid -+ fit) and ends at the first sample beyond its near side (the edge is
/// confirmed earlier at mid +- hyst and held pending until then).
#[derive(Clone, Copy, Debug, Default)]
struct Fit {
    k0: i64,
    n: i64,
    sx: i64,
    sy: i64,
    sxx: i64,
    sxy: i64,
}

/// Fewer band samples than this (a sharp edge) -> the interpolated mid crossing.
const FIT_MIN: i64 = 4;

/// In-band sample sums with absolute x = k: both edges' fits collect exactly the same in-band
/// samples (mid - fit < v < mid + fit), so one set of sums gets every push and each edge keeps only
/// its episode start + a snapshot (Episode); its Fit = the difference re-based to k0
/// (Episode::fit), exact integers = the per-edge relative sums. Range: k, n <= 2^20 (take.rs
/// MEASURE_MAX_POPS assert): sxx <= 2^60, |sxy| <= 2^48.
#[derive(Clone, Copy, Debug, Default)]
struct Acc {
    n: i64,
    sx: i64,
    sy: i64,
    sxx: i64,
    sxy: i64,
}

impl Acc {
    /// Products as 32x32->64 (one SMULL on the M4): x = k < 2^20, y = a code.
    fn push(&mut self, k: i64, v: i16) {
        let (x, y) = (k as i32, i32::from(v));
        self.n += 1;
        self.sx += i64::from(x);
        self.sy += i64::from(y);
        self.sxx += i64::from(x) * i64::from(x);
        self.sxy += i64::from(x) * i64::from(y);
    }

    /// `push` of m consecutive samples k .. k + m - 1 (sv = sum of y, sjv = sum of j * y, j = 0 .. m - 1) in closed
    /// form: x = k + j, so sx = m k + S1, sxx = m k^2 + 2 k S1 + S2 (S1 = sum j, S2 = sum j^2) and sxy = k sv + sjv;
    /// all exact integers = the same sums as m `push` calls (acc_push_run_equals_push). m <= 2^20: S2 < 2^61.
    /// S1 / S2 of a run below 1024 samples in i32 ((m - 1) m (2 m - 1) < 2^31): the i64 `/ 6` is a library divide on the
    /// M4 (~150 cycles per run; a PEAK record's in-band runs are 1..2 samples, one per pair).
    fn push_run(&mut self, k: i64, m: i64, sv: i64, sjv: i64) {
        let (s1, s2) = if (m as u64) < 1024 {
            let m = m as i32;
            (i64::from(m * (m - 1) / 2), i64::from((m - 1) * m * (2 * m - 1) / 6))
        } else {
            (m * (m - 1) / 2, (m - 1) * m * (2 * m - 1) / 6)
        };
        self.n += m;
        self.sx += m * k + s1;
        self.sy += sv;
        self.sxx += m * k * k + 2 * k * s1 + s2;
        self.sxy += k * sv + sjv;
    }
}

/// One edge's fit episode: start k0 (last far-side sample) and the Acc sums at that point.
#[derive(Clone, Copy, Debug, Default)]
struct Episode {
    k0: i64,
    at: Acc,
}

impl Episode {
    /// Restart at k (a far-side sample). The snapshot is copied only when samples were pushed since the last one
    /// (equal n = no push since = equal sums; this runs on every far-side sample).
    fn reset(&mut self, k: i64, acc: &Acc) {
        if self.at.n != acc.n {
            self.at = *acc;
        }
        self.k0 = k;
    }

    /// The episode's sums relative to k0 (x = k - k0): n = dN, sx = dSX - k0 dN, sxx = dSXX - 2 k0 dSX + k0^2 dN,
    /// sxy = dSXY - k0 dSY.
    fn fit(&self, acc: &Acc) -> Fit {
        let k0 = self.k0;
        let (n, sx, sy) = (acc.n - self.at.n, acc.sx - self.at.sx, acc.sy - self.at.sy);
        let (sxx, sxy) = (acc.sxx - self.at.sxx, acc.sxy - self.at.sxy);
        Fit { k0, n, sx: sx - k0 * n, sy, sxx: sxx - 2 * k0 * sx + k0 * k0 * n, sxy: sxy - k0 * sy }
    }
}

impl Fit {
    /// Time (1/256 steps) where the fitted line crosses `level`, clamped to the episode [k0, k]; None below FIT_MIN
    /// samples or with a slope of the wrong sign.
    fn cross(&self, level: i16, rising: bool, k: i64) -> Option<i64> {
        if self.n < FIT_MIN {
            return None;
        }
        let rel = if self.small(level) {
            self.rel_small(level, rising)?
        } else {
            self.rel_wide(level, rising)?
        };
        Some((self.k0 * SUB + rel).clamp(self.k0 * SUB, k * SUB))
    }

    /// The sums are small enough for `rel_small`: 0 <= n < 2^9, 0 <= sx < 2^17, 0 <= sxx < 2^26, |sy| < 2^18,
    /// |sxy| < 2^25, |level| <= 2^8 (a negative n / sx / sxx is huge as u64). An episode of < 512 steps with 8-bit
    /// codes x 2 meets it (sx <= 511 * 512 / 2, sxx <= 511 * 512 * 1023 / 6); the 10 kHz sine at 1 us per pop has ~10.
    #[inline(always)]
    fn small(&self, level: i16) -> bool {
        let over = (self.n as u64 >> 9)
            | (self.sx as u64 >> 17)
            | (self.sxx as u64 >> 26)
            | (self.sy.unsigned_abs() >> 18)
            | (self.sxy.unsigned_abs() >> 25);
        over == 0 && level.unsigned_abs() <= 256
    }

    /// `rel_wide` in i64, exact under `small`: a <= n sxx < 2^35, |b| <= n |sxy| + sx |sy| < 2^34 + 2^35,
    /// |SUB sx b| < 2^61, |n level - sy| < 2^17 + 2^18, |SUB (n level - sy) a| < 2^62: the numerator stays below 2^63
    /// (fit_cross_small_equals_wide). One 64-bit divide instead of the i128 products and divide
    /// (Timing::close ~1900 -> ~540 cycles per edge on the M4 cycle proxy).
    #[inline(always)]
    fn rel_small(&self, level: i16, rising: bool) -> Option<i64> {
        let n = self.n;
        let a = n * self.sxx - self.sx * self.sx;
        let b = n * self.sxy - self.sx * self.sy;
        if a <= 0 || (b > 0) != rising || b == 0 {
            return None;
        }
        Some((SUB * self.sx * b + SUB * (n * i64::from(level) - self.sy) * a) / (n * b))
    }

    /// The crossing relative to k0 (1/256 steps) of the least-squares line through the episode's samples, in i128
    /// (k, n <= 2^20: sxx <= 2^60); None with a slope of the wrong sign. A function of its own: the long episodes
    /// only (slow slopes), off `close`'s straight line.
    #[cfg_attr(target_os = "none", optimize(size))] // flash-600: cold, slow zone
    #[inline(never)]
    fn rel_wide(&self, level: i16, rising: bool) -> Option<i64> {
        let n = i128::from(self.n);
        let a = n * i128::from(self.sxx) - i128::from(self.sx) * i128::from(self.sx);
        let b = n * i128::from(self.sxy) - i128::from(self.sx) * i128::from(self.sy);
        if a <= 0 || (b > 0) != rising || b == 0 {
            return None;
        }
        let s = i128::from(SUB);
        let rel = (s * i128::from(self.sx) * b
            + s * (n * i128::from(level) - i128::from(self.sy)) * a)
            / (n * b);
        Some(rel as i64)
    }
}

/// One edge direction's state. The falling edge is timed as the rising edge of the negated codes and levels
/// (`toward`, `Levels2::toward`), so `Timing::sample` writes the edge logic once; index `rising as usize`.
#[derive(Clone, Copy, Debug, Default)]
struct Dir {
    /// Last mid crossing in this direction (1/256 steps).
    mid: Option<i64>,
    /// Last start-level crossing (10 % rising, 90 % falling), cleared when the opposite state is entered.
    start: Option<i64>,
    /// This edge's fit episode start (Acc snapshot).
    ep: Episode,
    /// Confirmed edge waiting for the end of its fit episode: the mid-crossing fallback time (1/256 steps).
    pend: Option<i64>,
}

/// `v` as seen by one edge direction: rising as is, falling negated.
#[inline(always)]
fn toward(rising: bool, v: i16) -> i16 {
    if rising { v } else { -v }
}

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    lv: Levels2,
    k: i64,
    prev: i16,
    /// None until the first sample; true = high (above mid + hyst seen last), false = low.
    high: Option<bool>,
    last_edge: Option<(bool, i64)>,
    /// In-band sums of both edges' fits (Acc); per-direction crossings, episode start and pending edge (Dir).
    acc: Acc,
    dirs: [Dir; 2],
    r: TimingResult,
    /// PEAK record (Acq::peak_active): every (min, max) pair is timed as (m, m), m = (min + max) >> 1
    /// (`add_pairs`); `pair_min` = the pair's first code when a chunk ended inside a pair.
    pairs: bool,
    pair_min: Option<i16>,
    /// `zone_thresholds(lv)`: the zone fast path of `add_samples`.
    th: [i16; 7],
}

/// Codes per `add_pairs` stage (stack, u8 codes; Timing::add of a PEAK record).
const PAIR_STAGE: usize = 64;

/// The zone thresholds of `lv`, ascending (equal ones stay): the 10 / 90 % levels, mid, mid +- hyst, mid +- fit. Every
/// level `Timing::sample` compares a sample with is one of them (`zone_bounds`).
fn zone_thresholds(lv: &Levels2) -> [i16; 7] {
    let mut th = [
        lv.lo10,
        lv.mid - lv.fit,
        lv.mid - lv.hyst,
        lv.mid,
        lv.mid + lv.hyst,
        lv.mid + lv.fit,
        lv.hi90,
    ];
    // insertion sort (in order already unless the amplitude is a few codes: hyst / fit have a floor)
    for i in 1..th.len() {
        let (t, mut j) = (th[i], i);
        while j > 0 && th[j - 1] > t {
            th[j] = th[j - 1];
            j -= 1;
        }
        th[j] = t;
    }
    th
}

/// Inclusive value range of the zone of `a` among the ascending thresholds `th`: (a, a) when `a` equals one, else the
/// open interval between the nearest threshold below and above (Timing::add zone fast path). One scan up to the first
/// threshold >= a (the unsorted form scanned all 7 twice, ~210 cycles per zone change on the M4
/// cycle proxy = 18 % of a PEAK 10 kHz run; zone_bounds_equals_reference).
#[inline(always)]
fn zone_bounds(th: &[i16; 7], a: i16) -> (i16, i16) {
    // thresholds below a, counted without a branch (7 x load, compare, conditional add: no loop at opt-level "s")
    let below = |t: i16| usize::from(t < a);
    let i = below(th[0])
        + below(th[1])
        + below(th[2])
        + below(th[3])
        + below(th[4])
        + below(th[5])
        + below(th[6]);
    if i < th.len() && th[i] == a {
        return (a, a);
    }
    (if i > 0 { th[i - 1] + 1 } else { i16::MIN }, if i < th.len() { th[i] - 1 } else { i16::MAX })
}

/// Samples at the start of `rest` inside the zone lo ..= lo + span (`add_samples` far-zone run: no fit sums). A
/// function of its own: inlined into `add_samples` the scan kept its pointer on the stack (8 instructions per sample).
#[inline(never)]
fn run_len<T: Sample>(rest: &[T], lo: i32, span: u32) -> usize {
    rest.iter().position(|&p| (i32::from(p.v2()) - lo) as u32 > span).unwrap_or(rest.len())
}

impl Timing {
    pub fn new(lv: Levels2) -> Timing {
        Timing {
            lv,
            k: 0,
            prev: 0,
            high: None,
            last_edge: None,
            acc: Acc::default(),
            dirs: [Dir::default(); 2],
            r: TimingResult::default(),
            pairs: false,
            pair_min: None,
            th: zone_thresholds(&lv),
        }
    }

    /// Timing of a PEAK record (`pairs` = Acq::peak_active of the measured setup): the read gets
    /// (min, max) pairs (low lane, then high lane), which as plain samples alternate between the
    /// band edges and give a bogus rising crossing inside every falling edge pair (max of the pair
    /// before above mid, min of the edge pair below, its max above, the next min below). Each pair
    /// is read as (m, m) instead, m = (min + max) >> 1: one sample per half pair at the nominal
    /// rate, the levels (read 0) unchanged. The pairs are aligned: the measure take reads from
    /// record sample 0 (take::record_window) and a pair split across two `add` calls is joined
    /// (`pair_min`).
    pub fn with_pairs(lv: Levels2, pairs: bool) -> Timing {
        Timing { pairs, ..Timing::new(lv) }
    }

    /// Crossing of `level` between samples k-1 (a) and k (b), 1/256 steps.
    fn cross(&self, a: i16, b: i16, level: i16) -> i64 {
        (self.k - 1) * SUB + i64::from(level - a) * SUB / i64::from(b - a)
    }

    pub fn add<T: Sample>(&mut self, pops: &[T]) {
        if self.pairs {
            self.add_pairs(pops);
        } else {
            self.add_samples(pops);
        }
    }

    /// PEAK: the pairs of `pops` as (m, m) through `add_samples` (u8 codes, the fw's one instance), PAIR_STAGE codes at
    /// a time; an odd end keeps its min for the next call.
    // Hot like add_samples (fw/memory.x: no cold pattern): the per-pop loop of every PEAK Timing measure; from slow
    // flash it was the largest step of a PEAK run. Own frame: the stage stays off add's caller.
    // The pair loop holds no state across pops (a pair left open by the call before is closed first, an odd last pop
    // kept after): 2 loads, the mid, 2 stores per pair; the per-pop `pair_min` take / set form cost 26 cycles per pop
    // on the M4 cycle proxy. `add_samples` is chunk-invariant (chunk_invariant), so the stage cuts are free.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
    #[expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
    )]
    fn add_pairs<T: Sample>(&mut self, pops: &[T]) {
        let mid = |lo: i16, c: i16| ((lo + c) >> 1) as i8 as u8;
        let mut pops = pops;
        if let Some(lo) = self.pair_min {
            let Some((&p, rest)) = pops.split_first() else { return };
            self.pair_min = None;
            self.add_samples(&[mid(lo, p.v2() >> 1); 2]);
            pops = rest;
        }
        let mut stage = [0u8; PAIR_STAGE];
        for chunk in pops.chunks(PAIR_STAGE) {
            for (d, pair) in stage.as_chunks_mut::<2>().0.iter_mut().zip(chunk.chunks_exact(2)) {
                let m = mid(pair[0].v2() >> 1, pair[1].v2() >> 1);
                d[0] = m;
                d[1] = m;
            }
            self.add_samples(&stage[..chunk.len() & !1]);
            if chunk.len() & 1 == 1 {
                self.pair_min = Some(chunk[chunk.len() - 1].v2() >> 1);
            }
        }
    }

    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
    fn add_samples<T: Sample>(&mut self, pops: &[T]) {
        // Zone fast path (replaces an earlier beyond-every-threshold skip, which a sine left
        // for ~59 % of its samples): a sample in the same zone as the previous one (`zone_bounds`: strictly between the
        // same two thresholds, or equal to the same one) meeting no pending close changes no crossing, close or hysteresis
        // state in `sample`; it only advances k / prev, resets a fit episode (n == 0 after the first, so only k0 moves)
        // or pushes both fits inside the band. Bit-exact vs `sample` alone (zone_skip_equals_sample, golden hash).
        // Pending edges: every close threshold (mid +- fit, mid +- hyst) is in `th`, so a same-zone
        // sample meets a close condition iff `a` does; the run is taken when `a` meets none of a pending edge's.
        let (lv, th) = (self.lv, self.th);
        let mut i = 0;
        while i < pops.len() {
            let a = self.prev;
            if self.k > 0 && !self.pending_ends::<true>(lv, a) && !self.pending_ends::<false>(lv, a)
            {
                let (lo, hi) = zone_bounds(&th, a);
                let (far_up, far_down) = (Self::far::<true>(lv, a), Self::far::<false>(lv, a));
                let push = !far_up && !far_down;
                // the run of samples in a's zone, as two specialised loops (one loop with both pushes
                // inlined spilled its state to the stack, ~25 instructions per sample even without a push)
                // out of the zone as one unsigned compare, (v - lo) as u32 > hi - lo (a v below lo wraps to a huge
                // value; hi - lo <= 65535): per sample a load, a subtract, a compare (the two signed compares against
                // i16 bounds took 12 instructions per sample at opt-level "s")
                let rest = &pops[i..];
                let (lo32, span) = (i32::from(lo), (i32::from(hi) - i32::from(lo)) as u32);
                let out = |p: T| (i32::from(p.v2()) - lo32) as u32 > span;
                let m = if push {
                    // inside the band both fits get the same samples: run-local sums, added once (Acc::push_run);
                    // |v| <= 256 and m <= 2^20 (take.rs MEASURE_MAX_POPS assert) keep sv in i32; j * v = i32 x i32 -> i64 (SMLAL)
                    let (mut m, mut sv, mut sjv) = (0i32, 0i32, 0i64);
                    for &p in rest {
                        let v = i32::from(p.v2());
                        if out(p) {
                            break;
                        }
                        sv += v;
                        sjv += i64::from(m) * i64::from(v);
                        m += 1;
                    }
                    if m > 0 {
                        self.acc.push_run(self.k, i64::from(m), i64::from(sv), sjv);
                    }
                    m as usize
                } else {
                    run_len(rest, lo32, span)
                };
                if m > 0 {
                    let k = self.k + m as i64;
                    if far_up {
                        self.dirs[1].ep.reset(k - 1, &self.acc);
                    }
                    if far_down {
                        self.dirs[0].ep.reset(k - 1, &self.acc);
                    }
                    self.k = k;
                    self.prev = rest[m - 1].v2();
                    i += m;
                }
                if i == pops.len() {
                    break;
                }
            }
            self.sample(lv, pops[i].v2());
            i += 1;
        }
    }

    /// One sample through the full edge / fit logic, per direction (`Levels2::toward`, index `rising as usize`). Each
    /// step runs the rising direction first, then the falling one (the order of the mirrored form this replaces:
    /// bit-exact, golden_hash_levels_timing). the direction is a const generic (`R`) of the per-direction
    /// helpers, so each one compiles straight-line with its direction folded; a runtime `for rising in [true, false]`
    /// stays a loop at opt-level "s" with the per-direction levels and state indexed through the stack (thumbv7em:
    /// +14..47 % instructions, +60 % loads per sample against the mirrored form, LOOP? p99 5000 -> 10000 us).
    #[inline(always)]
    fn sample(&mut self, lv: Levels2, v: i16) {
        // a pending edge is timed when its fit episode ends: beyond the fit band, or the opposite edge confirmed
        if self.pending_ends::<true>(lv, v) {
            self.close(true);
        }
        if self.pending_ends::<false>(lv, v) {
            self.close(false);
        }
        // band episodes of the line fit (Fit): restart on the far side, collect inside the band
        // (both fits push the same in-band samples: one Acc push)
        let far_up = self.reset_if_far::<true>(lv, v);
        let far_down = self.reset_if_far::<false>(lv, v);
        if !far_up && !far_down {
            self.acc.push(self.k, v);
        }
        // the state v is in beyond mid +- hyst (high = rising), the rising side first as an if / else if
        if self.k == 0 {
            self.high = if Self::beyond::<true>(lv, v) {
                Some(true)
            } else if Self::beyond::<false>(lv, v) {
                Some(false)
            } else {
                None
            };
        } else {
            let a = self.prev;
            self.crossings::<true>(lv, a, v);
            self.crossings::<false>(lv, a, v);
            // hysteresis confirm of the state v enters; from the opposite state that edge pends (fallback: its mid crossing)
            if Self::beyond::<true>(lv, v) && self.high != Some(true) {
                self.confirm::<true>();
            } else if Self::beyond::<false>(lv, v) && self.high != Some(false) {
                self.confirm::<false>();
            }
        }
        self.prev = v;
        self.k += 1;
    }

    /// Direction `R`'s edge pends and `v` ends its fit episode (`Levels2::ends_fit` in that direction's frame).
    #[inline(always)]
    fn pending_ends<const R: bool>(&self, lv: Levels2, v: i16) -> bool {
        self.dirs[usize::from(R)].pend.is_some() && lv.toward(R).ends_fit(toward(R, v))
    }

    /// `v` is on the far side of direction `R`'s fit band (`Levels2::far`).
    #[inline(always)]
    fn far<const R: bool>(lv: Levels2, v: i16) -> bool {
        lv.toward(R).far(toward(R, v))
    }

    /// Restarts direction `R`'s fit episode when `v` is on its far side; true = it was.
    #[inline(always)]
    fn reset_if_far<const R: bool>(&mut self, lv: Levels2, v: i16) -> bool {
        let far = Self::far::<R>(lv, v);
        if far {
            self.dirs[usize::from(R)].ep.reset(self.k, &self.acc);
        }
        far
    }

    /// `v` is beyond mid + hyst in direction `R`'s frame (high for rising, low for falling).
    #[inline(always)]
    fn beyond<const R: bool>(lv: Levels2, v: i16) -> bool {
        toward(R, v) >= lv.toward(R).mid + lv.hyst
    }

    /// Direction `R`'s mid / start / end level crossings of the step prev `a` -> `x` (a < x in that frame holds for
    /// one direction at most).
    #[inline(always)]
    fn crossings<const R: bool>(&mut self, lv: Levels2, a: i16, x: i16) {
        let (i, l, a, x) = (usize::from(R), lv.toward(R), toward(R, a), toward(R, x));
        if a < x {
            if a < l.mid && x >= l.mid {
                self.dirs[i].mid = Some(self.cross(a, x, l.mid));
            }
            if a < l.lo10 && x >= l.lo10 {
                self.dirs[i].start = Some(self.cross(a, x, l.lo10));
            }
            if a < l.hi90 && x >= l.hi90 {
                // the last start-level crossing (cleared when the opposite state is entered)
                if let Some(t0) = self.dirs[i].start.take() {
                    let t1 = self.cross(a, x, l.hi90);
                    let sums = if R { &mut self.r.rise } else { &mut self.r.fall };
                    sums.push(t1 - t0);
                }
            }
        }
    }

    /// Hysteresis confirm of direction `R`'s state: from the opposite state its edge pends (fallback: its mid crossing).
    #[inline(always)]
    fn confirm<const R: bool>(&mut self) {
        let i = usize::from(R);
        if let (Some(t), Some(_)) = (self.dirs[i].mid, self.high) {
            self.dirs[i].pend = Some(t);
        }
        self.high = Some(R);
        self.dirs[1 - i].start = None;
    }

    /// Times the pending edge from its fit episode (fallback: the last mid crossing) and records it.
    fn close(&mut self, rising: bool) {
        let d = &mut self.dirs[usize::from(rising)];
        let (pend, ep) = (d.pend.take(), d.ep);
        let fit = ep.fit(&self.acc);
        if let Some(t) = pend {
            let t = fit.cross(self.lv.mid, rising, self.k).unwrap_or(t);
            self.edge(rising, t);
        }
    }

    fn edge(&mut self, rising: bool, t: i64) {
        if let Some((was_rising, t0)) = self.last_edge {
            if was_rising != rising {
                if was_rising {
                    self.r.high.push(t - t0);
                } else {
                    self.r.low.push(t - t0);
                }
            }
        }
        if rising {
            if self.r.rising == 0 {
                self.r.first_rise = t;
            }
            self.r.last_rise = t;
            self.r.rising += 1;
        }
        self.last_edge = Some((rising, t));
    }

    /// Result so far; an edge still pending at the record end is timed from its partial fit episode.
    pub fn finish(&self) -> TimingResult {
        // at most one edge is pending (an opposite confirm closes the other first)
        let mut t = *self;
        t.close(true);
        t.close(false);
        t.r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f64::consts::PI;

    #[test]
    fn isqrt_is_floor_sqrt() {
        for v in (0..70_000u64).chain([
            u64::MAX,
            u64::MAX - 1,
            1 << 62,
            (1 << 62) - 1,
            4_294_967_295u64.pow(2),
            4_294_967_295u64.pow(2) - 1,
        ]) {
            assert_eq!(isqrt(v), v.isqrt(), "v={v}");
        }
    }

    const N: usize = 8000;

    fn measure(x: &[i8]) -> (LevelResult, Option<TimingResult>) {
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        let mut l = Levels::default();
        for c in pops.chunks(2048) {
            l.add(c);
        }
        let lr = l.finish().unwrap();
        let t = Levels2::of(&lr).map(|lv| {
            let mut t = Timing::new(lv);
            for c in pops.chunks(2048) {
                t.add(c);
            }
            t.finish()
        });
        (lr, t)
    }

    /// Deterministic +-1 code noise.
    fn noise(n: usize) -> i8 {
        [0, 1, 0, -1, 0, 0, 1, -1, 0][(n * 7 + n / 3) % 9]
    }

    fn square(period: f64, duty: f64, base: i8, top: i8, phase: f64, noisy: bool) -> Vec<i8> {
        (0..N)
            .map(|n| {
                let f = ((n as f64 + phase) / period).fract();
                let v = if f < duty { top } else { base };
                v + if noisy { noise(n) } else { 0 }
            })
            .collect()
    }

    fn sine(period: f64, amp: f64, off: f64) -> Vec<i8> {
        (0..N).map(|n| (off + amp * (2.0 * PI * n as f64 / period).sin()).round() as i8).collect()
    }

    /// Tolerances vs the generator truth: period 1 step, levels 1 code, duty 1 %.
    fn check_period(t: &TimingResult, period: f64) {
        let p = t.period().unwrap() as f64 / SUB as f64;
        assert!((p - period).abs() <= 1.0, "period {p} vs {period}");
    }

    /// A PEAK record of a square (every pair = (min, max) over its 2 samples, a +-3 code band on
    /// both levels): read as plain samples the falling edge pair (base - 3, top + 3) after a top pair gives one bogus
    /// rising edge per period (the cause, pinned: about twice the rising count, period about half); with the pair
    /// adapter period and duty are within 1 step and 1 % at depth 4000 (one-read replay: kept u8 codes, Step::Replay
    /// chunks) and 32768 (two reads: FIFO pops, odd chunks).
    #[test]
    fn peak_pairs_time_as_their_mid() {
        fn peak_square(n: usize, period: f64, duty: f64, base: i8, top: i8) -> Vec<i8> {
            const SUBS: usize = 16; // sub-samples per pair (2 samples)
            let mut v = Vec::with_capacity(n);
            for k in 0..n / 2 {
                let (mut lo, mut hi) = (i8::MAX, i8::MIN);
                for j in 0..SUBS {
                    let t = 2.0 * k as f64 + 2.0 * j as f64 / SUBS as f64;
                    let x = if ((t + 31.0) / period).fract() < duty { top } else { base };
                    (lo, hi) = (lo.min(x), hi.max(x));
                }
                v.extend([lo - 3, hi + 3]);
            }
            v
        }
        for (depth, period, duty) in [
            (4000usize, 250.5, 0.5),
            (4000, 177.3, 0.3),
            (32768, 250.5, 0.5),
            (32768, 1234.5, 0.25),
        ] {
            let x = peak_square(depth, period, duty, -40, 60);
            let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
            let mut l = Levels::default();
            pops.chunks(2048).for_each(|c| l.add(c));
            let lr = l.finish().unwrap();
            let lv = Levels2::of(&lr).unwrap();
            let periods = depth as f64 / period;
            // the cause: plain samples
            let mut plain = Timing::new(lv);
            pops.chunks(64).for_each(|c| plain.add(c));
            let p = plain.finish();
            assert!(
                f64::from(p.rising) > 1.6 * periods,
                "{depth} {period}: plain rising {} of {periods:.1} periods",
                p.rising
            );
            let pp = p.period().unwrap() as f64 / SUB as f64;
            assert!(pp < 0.7 * period, "{depth} {period}: plain period {pp}");
            // the adapter: replay (u8 kept codes) at 4000, FIFO pops in odd chunks at 32768 (both reads of the record)
            let t = if depth == 4000 {
                let kept: Vec<u8> = pops.iter().map(|&p| p as u8).collect();
                let mut t = Timing::with_pairs(lv, true);
                kept.chunks(crate::take::CHUNK_POPS as usize).for_each(|c| t.add(c));
                t.finish()
            } else {
                let mut t = Timing::with_pairs(lv, true);
                pops.chunks(333).for_each(|c| t.add(c));
                t.finish()
            };
            let got = t.period().unwrap() as f64 / SUB as f64;
            assert!((got - period).abs() <= 1.0, "{depth}: period {got} vs {period}");
            assert!(
                (f64::from(t.rising) - periods).abs() <= 1.0,
                "{depth}: rising {} of {periods:.1}",
                t.rising
            );
            let d = f64::from(t.duty_permille().unwrap()) / 1000.0;
            assert!((d - duty).abs() <= 0.01, "{depth}: duty {d} vs {duty}");
            // chunking free: one add = many
            let mut one = Timing::with_pairs(lv, true);
            one.add(&pops);
            assert_eq!(one.finish(), t, "{depth}: chunk invariant");
        }
    }

    /// Deep depth: a 32768-sample record (depth K32, the whole record streamed, two reads) gives
    /// the same period and Vpp as 8000 samples of the same signal (depth K8) within the tolerances
    /// above (period 1 step, levels 1 code).
    #[test]
    fn k32_record_measures_as_k8() {
        const { assert!(32768 <= Levels::MAX_N) };
        for (period, sq) in [(250.0, true), (1234.5, false), (2500.0, true)] {
            let gen = |n: usize| -> i8 {
                if sq {
                    (if ((n as f64 + 7.0) / period).fract() < 0.5 { 50 } else { -30 }) + noise(n)
                } else {
                    (10.0 + 70.0 * (2.0 * PI * n as f64 / period).sin()).round() as i8
                }
            };
            let k8: Vec<i8> = (0..8000).map(gen).collect();
            let k32: Vec<i8> = (0..32768).map(gen).collect();
            let ((l8, t8), (l32, t32)) = (measure(&k8), measure(&k32));
            assert!(
                (i32::from(l8.pkpk()) - i32::from(l32.pkpk())).abs() <= 1,
                "{period}: Vpp {} vs {}",
                l8.pkpk(),
                l32.pkpk()
            );
            let (t8, t32) = (t8.unwrap(), t32.unwrap());
            check_period(&t8, period);
            check_period(&t32, period);
        }
    }

    #[test]
    fn square_levels_period_duty() {
        for &(period, duty, noisy) in
            &[(100.0, 0.5, false), (250.5, 0.3, true), (37.3, 0.5, true), (1000.0, 0.1, false)]
        {
            let x = square(period, duty, -40, 60, 13.0, noisy);
            let (l, t) = measure(&x);
            assert!(
                (i16::from(l.top) - 60).abs() <= 1 && (i16::from(l.base) + 40).abs() <= 1,
                "{period} {l:?}"
            );
            let t = t.unwrap();
            check_period(&t, period);
            let d = f64::from(t.duty_permille().unwrap()) / 1000.0;
            assert!((d - duty).abs() <= 0.01, "duty {d} vs {duty} at {period}");
        }
    }

    #[test]
    fn sine_levels_mean_rms_freq() {
        let (period, amp, off) = (400.0, 80.0, 10.0);
        let (l, t) = measure(&sine(period, amp, off));
        assert!(
            (f64::from(l.max) - (off + amp)).abs() <= 1.0
                && (f64::from(l.min) - (off - amp)).abs() <= 1.0
        );
        // 20 whole periods: mean = off, rms vs off = amp / sqrt 2 (gnd = off)
        assert!((l.mean_milli(0) - 10_000).abs() <= 100, "{}", l.mean_milli(0));
        let rms = f64::from(l.rms_milli(10)) / 1000.0;
        assert!((rms - amp / 2f64.sqrt()).abs() <= 1.0, "rms {rms}");
        let t = t.unwrap();
        check_period(&t, period);
        // 10-90 % rise of a sine: (asin 0.8 - asin -0.8) / 2 pi x period
        let rise = t.rise.mean().unwrap() as f64 / SUB as f64;
        let want = (0.8f64.asin() * 2.0) / (2.0 * PI) * period;
        assert!((rise - want).abs() <= 1.0, "rise {rise} vs {want}");
        let freq = 1_000_000_000u64 * SUB as u64 / t.period().unwrap() as u64; // 1 MSa/s -> 2.5 kHz (measure::Update::freq_milli_hz)
        assert!((freq as i64 - 2_500_000).abs() <= 2_500_000 / 400, "freq {freq}");
    }

    #[test]
    fn ramp_and_trapezoid_edges() {
        // trapezoid: 20-step linear edges, plateaus 80: rise/fall 10-90 % = 16 steps
        let x: Vec<i8> = (0..N)
            .map(|n| {
                let p = n % 200;
                let v = match p {
                    0..=19 => -50 + p as i32 * 5,
                    20..=99 => 50,
                    100..=119 => 50 - (p as i32 - 100) * 5,
                    _ => -50,
                };
                v as i8
            })
            .collect();
        let (l, t) = measure(&x);
        assert_eq!((l.top, l.base), (50, -50));
        let t = t.unwrap();
        check_period(&t, 200.0);
        for s in [t.rise, t.fall] {
            let v = s.mean().unwrap() as f64 / SUB as f64;
            assert!((v - 16.0).abs() <= 1.0, "edge {v}");
        }
        // ramp (sawtooth): top/base = max/min (no plateau)
        let saw: Vec<i8> = (0..N).map(|n| ((n % 160) as i32 - 80) as i8).collect();
        let (l, _) = measure(&saw);
        assert_eq!((l.top, l.base), (79, -80));
    }

    /// GND / DC with +-1 code noise: levels within 1 code, no edges (hysteresis >= 2 codes).
    #[test]
    fn gnd_no_edges() {
        let x: Vec<i8> = (0..N).map(|n| 5 + noise(n)).collect();
        let (l, t) = measure(&x);
        assert!(l.min >= 4 && l.max <= 6);
        assert!((l.mean_milli(5)).abs() <= 100);
        if let Some(t) = t {
            assert_eq!(t.rising, 0, "{t:?}");
        }
    }

    /// Chunking does not change any result (stream state carried across `add` calls).
    #[test]
    fn chunk_invariant() {
        let x = square(77.7, 0.4, -30, 30, 5.0, true);
        let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
        let (l, t) = measure(&x);
        let lv = Levels2::of(&l).unwrap();
        let mut one = Timing::new(lv);
        one.add(&pops);
        assert_eq!(one.finish(), t.unwrap());
        let mut odd = Timing::new(lv);
        for c in pops.chunks(7) {
            odd.add(c);
        }
        assert_eq!(odd.finish(), t.unwrap());
    }

    /// The zone fast path of `add` leaves the whole Timing state equal to `sample` per value,
    /// for sine / square / ramp / triangle / noise / flat records, both levels sources, any chunking.
    /// Acc::push_run == m Acc::push calls (every field), random k / m (0 .. 9000) / codes (absolute k).
    #[test]
    fn acc_push_run_equals_push() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for case in 0..400 {
            let mut f = Acc::default();
            for _ in 0..rnd(50) {
                f.push(i64::from(rnd(4000)), rnd(256) as i16 * 2 - 256);
            }
            let (mut a, mut b) = (f, f);
            let k = i64::from(rnd(9000));
            let m = i64::from(if case % 4 == 0 { rnd(3) } else { rnd(9000) });
            let (mut sv, mut sjv) = (0i64, 0i64);
            for j in 0..m {
                let v = rnd(256) as i16 * 2 - 256;
                a.push(k + j, v);
                sv += i64::from(v);
                sjv += j * i64::from(v);
            }
            b.push_run(k, m, sv, sjv);
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "case {case} m {m}");
        }
    }

    /// Episode::fit over the shared Acc == per-edge relative sums (reset clears, push x = k - k0),
    /// random interleaved pushes / resets of two episodes, every field after every step, k up to
    /// MEASURE_MAX_POPS.
    #[test]
    fn episode_fit_equals_relative_sums() {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        fn rel_push(f: &mut Fit, k: i64, v: i16) {
            let x = k - f.k0;
            f.n += 1;
            f.sx += x;
            f.sy += i64::from(v);
            f.sxx += x * x;
            f.sxy += x * i64::from(v);
        }
        for case in 0..200 {
            let (mut acc, mut eps) = (Acc::default(), [Episode::default(); 2]);
            let mut refs = [Fit::default(); 2];
            let mut k = i64::from(rnd(100));
            while k < i64::from(crate::take::MEASURE_MAX_POPS) {
                match rnd(8) {
                    0 | 1 => {
                        let e = rnd(2) as usize;
                        eps[e].reset(k, &acc);
                        refs[e] = Fit { k0: k, ..Fit::default() };
                    }
                    _ => {
                        let v = rnd(256) as i16 * 2 - 256;
                        acc.push(k, v);
                        refs.iter_mut().for_each(|f| rel_push(f, k, v));
                    }
                }
                for e in 0..2 {
                    assert_eq!(
                        format!("{:?}", eps[e].fit(&acc)),
                        format!("{:?}", refs[e]),
                        "case {case} k {k}"
                    );
                }
                k += 1 + i64::from(rnd(if case % 2 == 0 { 3 } else { 200 }));
            }
        }
    }

    /// `Timing::cross` is exact under negation of a, b and level (the falling edge = the rising edge of the negated codes
    /// and levels, Levels2::toward): (level - a) SUB / (b - a) truncates toward zero, so (-x) / (-y) == x / y. Edge
    /// cases: non-divisible quotients of both signs (rounding toward zero), level == a, level == b, the extreme code
    /// range (codes x 2 of i8, +-256); a == b never reaches the division (`sample` divides only after a < b in the
    /// direction's frame, which a == b fails in both frames).
    /// Fit::rel_small (i64) = Fit::rel_wide (i128) for every fit `small` admits: its corners (no i64 overflow: the
    /// test profile panics on one) and random sums inside; a fit beyond the bounds is not `small`.
    #[test]
    fn fit_cross_small_equals_wide() {
        let mut lcg = 0x2545_f491_4f6c_dd1du64;
        let mut next = |bits: u32| {
            lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (lcg >> 33) as i64 & ((1i64 << bits) - 1)
        };
        let seen = core::cell::Cell::new(0u32);
        let check = |f: Fit, level: i16| {
            assert!(f.small(level), "{f:?} {level}");
            for rising in [true, false] {
                let (s, w) = (f.rel_small(level, rising), f.rel_wide(level, rising));
                assert_eq!(s, w, "{f:?} {level} {rising}");
                seen.set(seen.get() + u32::from(s.is_some()));
            }
        };
        let (n, sx, sxx, sy, sxy) =
            (511, (1 << 17) - 1, (1 << 26) - 1, (1i64 << 18) - 1, (1i64 << 25) - 1);
        for (gy, gxy, level) in [
            (1, 1, 256),
            (1, -1, 256),
            (-1, 1, 256),
            (-1, -1, 256),
            (1, 1, -256),
            (1, -1, -256),
            (-1, 1, -256),
            (-1, -1, -256),
        ] {
            check(Fit { k0: 7, n, sx, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
            check(Fit { k0: 7, n, sx: 0, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
            check(Fit { k0: 7, n: 4, sx, sy: gy * sy, sxx, sxy: gxy * sxy }, level);
        }
        for _ in 0..20000 {
            let f = Fit {
                k0: next(20),
                n: 4 + next(9) % 508,
                sx: next(17),
                sy: next(19) - (1 << 18) + 1,
                sxx: next(26),
                sxy: next(26) - (1 << 25) + 1,
            };
            check(f, (next(9) - 256) as i16);
        }
        assert!(seen.get() > 10000, "{}", seen.get());
        // real episodes: a ramp of slope 2 codes x 2 per step through level 3, n samples from x = 1
        for n in [4i64, 10, 100, 511] {
            let mut f = Fit { k0: 100, ..Fit::default() };
            for x in 1..=n {
                let y = 2 * x - n;
                f.n += 1;
                f.sx += x;
                f.sy += y;
                f.sxx += x * x;
                f.sxy += x * y;
            }
            check(f, 3);
            assert_eq!(f.cross(3, true, 100 + n + 1), Some(100 * SUB + (n + 3) * SUB / 2));
        }
        let base = Fit { k0: 0, n: 100, sx: 5000, sy: 100, sxx: 300000, sxy: 9000 };
        assert!(base.small(0) && !base.small(257) && !base.small(-257));
        for f in [
            Fit { n: 512, ..base },
            Fit { sx: 1 << 17, ..base },
            Fit { sxx: 1 << 26, ..base },
            Fit { sy: 1 << 18, ..base },
            Fit { sy: -(1 << 18), ..base },
            Fit { sxy: 1 << 25, ..base },
            Fit { sxy: -(1 << 25), ..base },
            Fit { sx: -1, ..base },
            Fit { sxx: -1, ..base },
        ] {
            assert!(!f.small(0), "{f:?}");
        }
    }

    /// `zone_bounds` over the sorted thresholds = the definition over the unsorted ones (the form it replaces), for every
    /// code x 2 and beyond, over level sets from flat-ish (hyst / fit at their floor, thresholds out of order or equal)
    /// to full scale.
    #[test]
    fn zone_bounds_equals_reference() {
        fn reference(th: &[i16; 7], a: i16) -> (i16, i16) {
            if th.contains(&a) {
                return (a, a);
            }
            let (mut lo, mut hi) = (i16::MIN, i16::MAX);
            for &t in th {
                if t < a {
                    lo = lo.max(t + 1);
                } else {
                    hi = hi.min(t - 1);
                }
            }
            (lo, hi)
        }
        let mut sets = 0;
        for base in (-128i16..127).step_by(5) {
            for top in (base + 1..=127).step_by(3).chain([base + 1, base + 2, base + 3, 127]) {
                let l = LevelResult {
                    n: 100,
                    min: base as i8,
                    max: top as i8,
                    top: top as i8,
                    base: base as i8,
                    sum: 0,
                    sq: 0,
                    tone: None,
                };
                let lv = Levels2::of(&l).unwrap();
                let unsorted = [
                    lv.lo10,
                    lv.mid - lv.fit,
                    lv.mid - lv.hyst,
                    lv.mid,
                    lv.mid + lv.hyst,
                    lv.mid + lv.fit,
                    lv.hi90,
                ];
                let th = zone_thresholds(&lv);
                assert!(th.windows(2).all(|w| w[0] <= w[1]), "{th:?}");
                let mut both = (unsorted, th);
                both.0.sort();
                assert_eq!(both.0, both.1);
                assert_eq!(Timing::new(lv).th, th);
                for a in -300i16..=300 {
                    assert_eq!(zone_bounds(&th, a), reference(&unsorted, a), "{lv:?} a {a}");
                }
                sets += 1;
            }
        }
        assert!(sets > 1000);
    }

    /// PEAK `add` in any chunking (1 pop, odd, a stage, across stages, empty calls with a pair open) = the (m, m)
    /// stream of the whole record through the plain `add`.
    #[test]
    fn pairs_chunk_invariant() {
        let x = sine(37.3, 90.0, 5.0);
        let pops: Vec<u8> = x[..3001].iter().map(|&c| c as u8).collect();
        let mids: Vec<u8> = pops
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [((i16::from(p[0] as i8) + i16::from(p[1] as i8)) >> 1) as i8 as u8; 2])
            .collect();
        let lv = Levels2 { lo10: -144, mid: 10, hi90: 164, hyst: 18, fit: 45 };
        let mut plain = Timing::new(lv);
        plain.add(&mids);
        let want = plain.finish();
        assert!(want.rising > 50 && want.rise.count > 50);
        for size in [1usize, 2, 3, 5, 7, 63, 64, 65, 66, 127, 128, 129, 333, 3001] {
            let mut t = Timing::with_pairs(lv, true);
            for c in pops.chunks(size) {
                t.add(&c[..0]);
                t.add(c);
            }
            assert_eq!(t.finish(), want, "chunks of {size}");
            assert_eq!(
                t.pair_min,
                Some(i16::from(pops[3000] as i8)),
                "the odd last pop stays open"
            );
        }
    }

    /// `Acc::push_run` at the edge of its i32 form (m = 1023 / 1024) and at the ends of the range = the closed form
    /// in i64 (the i32 product (m - 1) m (2 m - 1) stays below 2^31: the test profile panics on an overflow).
    #[test]
    fn push_run_narrow_equals_wide() {
        for m in [0i64, 1, 2, 3, 100, 1022, 1023, 1024, 1025, 4096, 1 << 20] {
            for k in [0i64, 1, 777, (1 << 20) - 1] {
                let (sv, sjv) = (-3 * m, 5 * m * m);
                let mut a = Acc { n: 9, sx: 100, sy: -50, sxx: 4000, sxy: -700 };
                a.push_run(k, m, sv, sjv);
                let (s1, s2) = (m * (m - 1) / 2, (m - 1) * m * (2 * m - 1) / 6);
                let want = Acc {
                    n: 9 + m,
                    sx: 100 + m * k + s1,
                    sy: -50 + sv,
                    sxx: 4000 + m * k * k + 2 * k * s1 + s2,
                    sxy: -700 + k * sv + sjv,
                };
                assert_eq!(format!("{a:?}"), format!("{want:?}"), "m {m} k {k}");
            }
        }
    }

    #[test]
    fn cross_is_negation_symmetric() {
        let mut t = Timing::new(Levels2 { lo10: -80, mid: 0, hi90: 80, hyst: 10, fit: 12 });
        let mut vals: Vec<i16> = (-40..=40).collect();
        vals.extend([-256, -255, -254, -129, -128, 127, 128, 253, 254, 255, 256]);
        let mut n = 0u32;
        for k in [1i64, 2, 1000, 1 << 20] {
            t.k = k;
            for &a in &vals {
                for &b in &vals {
                    if a == b {
                        assert!(a >= b && toward(false, a) >= toward(false, b));
                        continue;
                    }
                    let (lo, hi) = (a.min(b), a.max(b));
                    for level in [
                        lo,
                        hi,
                        lo + (hi - lo) / 3,
                        lo + (hi - lo) / 2,
                        lo + 1,
                        hi - 1,
                        (a + b) / 2,
                    ] {
                        assert_eq!(
                            t.cross(a, b, level),
                            t.cross(-a, -b, -level),
                            "k={k} a={a} b={b} level={level}"
                        );
                        n += 1;
                    }
                }
            }
        }
        // the truncation side is actually exercised: a quotient with a remainder of each sign
        t.k = 1;
        assert_eq!(t.cross(0, 3, 1), 85);
        assert_eq!(t.cross(0, -3, -1), 85);
        assert_eq!(t.cross(3, 0, 1), 170);
        assert_eq!(t.cross(0, -3, 1), -85);
        assert_eq!(t.cross(0, 3, -1), -85);
        assert!(n > 100_000, "{n}");
    }

    #[test]
    #[expect(
        clippy::approx_constant,
        reason = "the literal is the documented value of this table / tolerance, not the mathematical constant; the constant of std is not stable or would change the compared value"
    )]
    fn zone_skip_equals_sample() {
        let mut rng = Lcg(12345);
        let mut recs: Vec<Vec<i8>> = Vec::new();
        // pending-path records, first so a damage names them: slow edges that dip back into the band
        // after rising past level d, and a record that ends on a slow ramp at d (edge still pending at the end)
        let seg = |r: &mut Vec<i8>, to: i32, n: usize| {
            let from = i32::from(*r.last().unwrap_or(&-100));
            r.extend((1..=n).map(|j| (from + (to - from) * j as i32 / n as i32) as i8));
        };
        for d in [2, 5, 10, 15, 20, 30, 45, 70] {
            let mut r = vec![-100i8; 400];
            seg(&mut r, d, 200);
            seg(&mut r, d / 3, 50);
            seg(&mut r, 100, 200);
            r.extend([100i8; 400]);
            seg(&mut r, -d, 200);
            seg(&mut r, -d / 3, 50);
            seg(&mut r, -100, 200);
            r.extend([-100i8; 400]);
            seg(&mut r, d, 300);
            recs.push(r);
        }
        // a jump past mid +- fit confirms and meets the close in one sample; the record ends flat after it, so a
        // stale pending edge would stay in the compared state
        for d in [-20, -10, -5, -2, 0, 3] {
            for up in [true, false] {
                let sg = if up { 1 } else { -1 };
                let mut r = vec![-100i8 * sg as i8; 400];
                seg(&mut r, -40 * sg, 50);
                seg(&mut r, d * sg, 300);
                r.extend([100i8 * sg as i8; 300]);
                recs.push(r);
            }
        }
        for i in 0..40 {
            let p = 7.0 + f64::from(i) * 13.3;
            let noise = f64::from(i % 4) * 0.7;
            recs.push(
                (0..4096)
                    .map(|k| {
                        ((f64::from(k) * 6.283 / p).sin() * (20.0 + 3.0 * f64::from(i))
                            + noise * rng.g())
                        .round()
                        .clamp(-128.0, 127.0) as i8
                    })
                    .collect(),
            );
            recs.push(square(
                p,
                0.1 + f64::from(i % 8) * 0.1,
                -40 + i as i8,
                50,
                f64::from(i),
                i % 2 == 0,
            ));
            recs.push(
                (0..4096)
                    .map(|k| {
                        (((f64::from(k) / p).fract() * 2.0 - 1.0).abs() * 120.0 - 60.0
                            + noise * rng.g())
                        .round()
                        .clamp(-128.0, 127.0) as i8
                    })
                    .collect(),
            );
            recs.push(
                (0..4096)
                    .map(|_| (rng.g() * (1.0 + f64::from(i))).round().clamp(-128.0, 127.0) as i8)
                    .collect(),
            );
        }
        recs.push(vec![5; 3000]); // DC: Levels2::of -> None, skipped (no Timing)
        recs.push((0..3000).map(|k| if k % 500 < 250 { -100 } else { 100 }).collect());
        let mut checked = 0;
        for (n, x) in recs.iter().enumerate() {
            let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
            let (l, _) = measure(x);
            let Some(lv) = Levels2::of(&l) else { continue };
            let mut slow = Timing::new(lv);
            for &p in &pops {
                slow.sample(lv, i16::from(code(p)) * 2);
            }
            let mut fast = Timing::new(lv);
            for c in pops.chunks(1 + (n * 37) % 600) {
                fast.add(c);
            }
            assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "record {n}");
            assert_eq!(fast.finish(), slow.finish(), "record {n}");
            // the u8 kept-code path (shadow Replay) equals the u16 pop path, other chunking
            let mut kept = Timing::new(lv);
            let codes: Vec<u8> = x.iter().map(|&c| c as u8).collect();
            for c in codes.chunks(1 + (n * 53) % 1000) {
                kept.add(c);
            }
            assert_eq!(format!("{kept:?}"), format!("{slow:?}"), "record {n} u8");
            checked += 1;
        }
        assert!(checked >= 180, "{checked}");
    }

    /// `finish` sums from the histogram equal the running per-pop sums (reference here) and hist /
    /// n are unchanged: random 16-bit pops (high byte garbage), chunks 0/1/odd/large, records up to
    /// MAX_N incl. MAX_N x code -128 and +127 (largest sums), lo..hi range edges.
    #[test]
    fn levels_hist_sums_match_reference() {
        let mut s = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) as u32
        };
        let max = Levels::MAX_N as usize;
        let mut records: Vec<Vec<u16>> =
            vec![vec![0x5580; max], vec![0x017f; max], vec![0x0000; 1]];
        records.push((0..max).map(|_| next() as u16).collect());
        records.push((0..8191).map(|_| (next() % 9) as u16 + 0x00fc).collect()); // codes -4..4 around 0, wrap at 0xff/0x00
        for pops in &records {
            let mut l = Levels::default();
            let (mut n, mut sum, mut sq, mut hist) = (0u32, 0i64, 0u64, [0u16; 256]);
            let mut i = 0;
            for len in [1usize, 40_001, 2, 3, 7, 0, 65_536].iter().copied().cycle() {
                if i >= pops.len() {
                    break;
                }
                let c = &pops[i..(i + len).min(pops.len())];
                l.add(c);
                for &p in c {
                    let v = i64::from(code(p));
                    let k = (v as u8 ^ 0x80) as usize;
                    hist[k] += 1;
                    n += 1;
                    sum += v;
                    sq += (v * v) as u64;
                }
                i += len.max(1);
            }
            assert_eq!((l.hist, l.n), (hist, n));
            let r = l.finish().unwrap();
            assert_eq!((r.n, r.sum, r.sq), (n, sum, sq));
        }
    }

    /// Gaussian-like noise (sum of 4 uniforms), sigma ~1, deterministic.
    struct Lcg(u64);
    impl Lcg {
        fn g(&mut self) -> f64 {
            let mut s = 0.0;
            for _ in 0..4 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s += (self.0 >> 33) as f64 / (1u64 << 31) as f64 - 0.5;
            }
            s * 1.732
        }
    }

    /// 1250-step sine / ramp of +-62 codes (the unit's 1 kHz at 4K, 0.1-0.3 code/step) + sigma 0.5 noise (unit GND
    /// sigma 0.48/0.55), 40 phases: period within 1 step (measured on the device: last mid crossing 2.4-8 steps,
    /// amp/20 fit band 1.08).
    #[test]
    fn slow_slope_period_with_noise() {
        for kind in 0..2 {
            let mut r = Lcg(7);
            let mut worst: f64 = 0.0;
            for ph in 0..40 {
                let x: Vec<i8> = (0..4000)
                    .map(|n| {
                        let f = ((f64::from(n) + f64::from(ph) * 31.0) / 1250.0).fract();
                        let v =
                            if kind == 0 { 62.0 * (2.0 * PI * f).sin() } else { -62.0 + 124.0 * f };
                        (v + 0.5 * r.g()).round() as i8
                    })
                    .collect();
                let p = measure(&x).1.unwrap().period().unwrap() as f64 / SUB as f64;
                worst = worst.max((p - 1250.0).abs());
            }
            assert!(worst < 0.75, "kind {kind}: worst period error {worst:.2} steps");
        }
    }

    /// Coherent sampling (10 / 12.5 samples per period) spreads a sine / ramp over ~all codes evenly: no plateau, so
    /// top / base sit at the signal extremes: from the noise-free extreme - 1 code out to the record max / min (noise
    /// may lift the extreme), never an interior code (device records: SIN 100k base 0, RAMP 100k top 47/17 = arbitrary mode).
    #[test]
    fn coherent_sampling_levels_are_extremes() {
        for kind in 0..2 {
            for per in [12.5, 12.499, 12.5003, 10.0] {
                for sigma in [0.0, 0.5] {
                    let mut r = Lcg(3);
                    let clean: Vec<f64> = (0..4000)
                        .map(|n| {
                            let f = (f64::from(n) / per).fract();
                            if kind == 0 { 62.0 * (2.0 * PI * f).sin() } else { -62.0 + 124.0 * f }
                        })
                        .collect();
                    let x: Vec<i8> =
                        clean.iter().map(|v| (v + sigma * r.g()).round() as i8).collect();
                    // reference = the noise-free record quantised to codes
                    let (t, b) = clean.iter().fold((f64::MIN, f64::MAX), |(t, b), &v| {
                        (t.max(v.round()), b.min(v.round()))
                    });
                    let l = measure(&x).0;
                    let (top, base) = (f64::from(l.top), f64::from(l.base));
                    assert!(
                        top >= t - 1.0 && l.top <= l.max && base <= b + 1.0 && l.base >= l.min,
                        "kind {kind} per {per} sigma {sigma}: top {} base {} vs {t:.1} {b:.1}",
                        l.top,
                        l.base
                    );
                }
            }
        }
    }

    /// The device's 10 kHz square at 20 us/div (2500 steps per period, 1.6 periods, ~2.4-step edges, max 65 /
    /// min -65 vs plateau +-62): overshoot 3 codes decaying with tau 100 steps + sigma 0.5 noise. top / base = the
    /// plateau within 1 code, not the overshoot extreme.
    #[test]
    fn square_with_overshoot_levels() {
        let mut r = Lcg(11);
        for phase in [0.0, 400.0, 1300.0] {
            let x: Vec<i8> = (0..4000)
                .map(|n| {
                    let t = (f64::from(n) + phase) % 2500.0;
                    let (lvl, since) = if t < 1250.0 { (62.0, t) } else { (-62.0, t - 1250.0) };
                    let v = if since < 2.0 {
                        -lvl + lvl * since
                    } else {
                        lvl * (1.0 + 0.048 * (-(since - 2.0) / 100.0).exp())
                    };
                    (v + 0.5 * r.g()).round() as i8
                })
                .collect();
            let l = measure(&x).0;
            assert!(l.max >= 64 && l.min <= -64, "overshoot present: {} {}", l.max, l.min);
            assert!(
                (l.top - 62).abs() <= 1 && (l.base + 62).abs() <= 1,
                "phase {phase}: top {} base {}",
                l.top,
                l.base
            );
        }
    }

    /// No plateau in a slope segment or a small signal (device record SIN_1000_2us: record = a
    /// 13-code slope, own top/base 0/-1; SMALL_1000_200us: 6-code sine, top 0 of max 2): top/base = max/min.
    #[test]
    fn slope_segment_and_small_sine_levels_are_extremes() {
        let mut r = Lcg(5);
        let slope: Vec<i8> = (0..4000)
            .map(|n| (-6.5 + 12.6 * f64::from(n) / 4000.0 + 0.5 * r.g()).round() as i8)
            .collect();
        let small: Vec<i8> = (0..4000)
            .map(|n| {
                (-0.5 + 3.0 * (f64::from(n) * core::f64::consts::TAU / 500.0).sin() + 0.5 * r.g())
                    .round() as i8
            })
            .collect();
        for (name, x) in [("slope", slope), ("small", small)] {
            let l = measure(&x).0;
            assert!(
                l.top == l.max && l.base == l.min,
                "{name}: top {} base {} max {} min {}",
                l.top,
                l.base,
                l.max,
                l.min
            );
        }
    }

    /// A DC level with noise skewed inside its code range (device record GND CH1: -3..0, mean -1.04,
    /// sigma 0.5): top = base = the level, not the range extremes; a 4-code-step square is no single level.
    #[test]
    fn dc_noise_is_one_level() {
        let mut r = Lcg(9);
        let gnd: Vec<i8> = (0..4000).map(|_| (-1.04 + 0.5 * r.g()).round() as i8).collect();
        let l = measure(&gnd).0;
        assert!(l.min <= -3 || l.max >= 1, "noise reaches 2 codes off: {} {}", l.min, l.max);
        assert!(l.top == -1 && l.base == -1, "gnd: top {} base {}", l.top, l.base);
        // the longest measured record at the largest sigma the share rule accepts
        for _ in 0..20 {
            let long: Vec<u16> = (0..Levels::MAX_N)
                .map(|_| (0.65 * (r.g() + r.g() + r.g()) / 3f64.sqrt()).round() as i16 as u16)
                .collect();
            let mut l = Levels::default();
            l.add(&long);
            let l = l.finish().unwrap();
            assert!(
                l.top == 0 && l.base == 0,
                "long: top {} base {} of {}..{}",
                l.top,
                l.base,
                l.min,
                l.max
            );
        }
        let sq = square(100.0, 0.5, -2, 2, 0.0, false);
        let l = measure(&sq).0;
        assert!(l.top == 2 && l.base == -2, "square: top {} base {}", l.top, l.base);
    }

    /// Narrow pulses fill less than the noise share of a DC level but lie far from it: the levels are the rail and the
    /// pulse top, and the pulses are timed.
    #[test]
    fn narrow_pulses_have_amplitude_and_period() {
        for duty in [0.01, 0.02] {
            for (duty, rail) in [(duty, -40), (1.0 - duty, 60)] {
                let (l, t) = measure(&square(500.0, duty, -40, 60, 13.5, false));
                assert_eq!((l.top, l.base), (60, -40), "duty {duty}, rail {rail}");
                let t = t.expect("the pulses have edges");
                check_period(&t, 500.0);
                assert!(
                    (f64::from(t.duty_permille().unwrap()) / 1000.0 - duty).abs() <= 0.001,
                    "duty {duty}"
                );
            }
        }
    }

    /// Unit record shape (SQUare 100 Hz, 1 V/div = 25 codes/div, +-12.5 code levels between two codes,
    /// sigma 0.2 .. 0.8 noise, 8K record = 2.8 periods): top / base = the level modes, VAMP = top - base within 1
    /// code of the true amplitude for every level phase (the unit image, FPGA persistence top / base: ch2 1.04 auto =
    /// +1 code, 1.08 single = +2 codes; this MCU measure has no merge / hold of LevelResult between takes: auto and
    /// single feed the same pops to `finish`, which is a pure function of the record, checked here by a re-feed in
    /// other chunks). A level tilting by 4+ codes is no flat level and falls back to the
    /// extremes (the test scans only <= 3 codes of tilt).
    #[test]
    fn dithering_square_levels_are_modes() {
        for sigma in [0.2, 0.5, 0.8] {
            for seed in 0..8u64 {
                for frac in [0.0, 0.25, 0.5, 0.75] {
                    let mut r = Lcg(100 + seed);
                    let (hi, lo) = (12.0 + frac, -13.0 + frac);
                    let x: Vec<i8> = (0..8000)
                        .map(|n| {
                            let t = (f64::from(n) + 37.0 * seed as f64) % 2857.0;
                            let v = if t < 1428.5 { hi } else { lo };
                            (v + sigma * r.g()).round() as i8
                        })
                        .collect();
                    let (l, _) = measure(&x);
                    let amp = (hi - lo).round() as i16;
                    let vamp = i16::from(l.top) - i16::from(l.base);
                    let at = format!(
                        "sigma {sigma} seed {seed} frac {frac}: top {} base {} vamp {vamp} true {amp}",
                        l.top, l.base
                    );
                    assert!((vamp - amp).abs() <= 1, "{at}");
                    assert!(
                        (f64::from(l.top) - hi).abs() <= 1.0
                            && (f64::from(l.base) - lo).abs() <= 1.0,
                        "{at}"
                    );
                    // the same record in other chunks = the same levels (a held single record re-reads the same pops)
                    let mut again = Levels::default();
                    for c in x.iter().map(|&c| i16::from(c) as u16).collect::<Vec<_>>().chunks(333)
                    {
                        again.add(c);
                    }
                    let again = again.finish().unwrap();
                    assert_eq!((again.top, again.base), (l.top, l.base), "{at}");
                }
            }
        }
        // tilt 3 codes per level half (ringing / droop): still the level
        let mut r = Lcg(7);
        let x: Vec<i8> = (0..8000)
            .map(|n| {
                let t = f64::from(n) % 2857.0;
                let (v, u) =
                    if t < 1428.5 { (12.5, t / 1428.5) } else { (-12.5, (t - 1428.5) / 1428.5) };
                (v - 3.0 * u + 1.5 + 0.5 * r.g()).round() as i8
            })
            .collect();
        let l = measure(&x).0;
        assert!(
            (i16::from(l.top) - i16::from(l.base) - 25).abs() <= 1,
            "tilt: top {} base {}",
            l.top,
            l.base
        );
    }

    /// Every TimingResult field of fixed sample streams (plain and PEAK-pair mode, chunks 2048 and 333)
    /// equals the Debug text recorded on the Option<i64>-field Timing (the guard for a Timing state representation change).
    #[test]
    #[expect(
        clippy::vec_init_then_push,
        reason = "each case is pushed with its own helper call and comment so the table of waveforms reads one line per case; vec! would lose the order of the comments"
    )]
    fn timing_result_fields_recorded_on_base() {
        let mut sets: Vec<(Vec<i8>, bool)> = Vec::new();
        sets.push((sine(100.0, 60.0, 0.0), false));
        sets.push((sine(1250.0, 62.0, 3.0), false));
        sets.push((square(100.0, 0.5, -40, 60, 0.0, false), false));
        sets.push((square(250.5, 0.3, -40, 60, 7.0, true), false));
        sets.push((square(37.3, 0.5, 0, 9, 7.0, true), false));
        sets.push((square(100.0, 0.5, -40, 60, 0.0, false), true));
        sets.push((sine(400.0, 2.5, 0.0), false));
        sets.push((sine(90.0, 50.0, -5.0), true));
        sets.push((square(64.0, 0.25, -20, 20, 3.0, false), false));
        let mut got: Vec<String> = Vec::new();
        for (x, pairs) in &sets {
            let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
            let Some(lv) = Levels2::of(&{
                let mut l = Levels::default();
                pops.chunks(2048).for_each(|c| l.add(c));
                l.finish().unwrap()
            }) else {
                got.push("no levels".into());
                continue;
            };
            for chunk in [2048usize, 333] {
                let mut t = Timing::with_pairs(lv, *pairs);
                pops.chunks(chunk).for_each(|c| t.add(c));
                got.push(format!("{:?}", t.finish()));
            }
        }
        const EXPECT: [&str; 18] = [
            "TimingResult { rising: 79, first_rise: 25600, last_rise: 2022400, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 593211, count: 79 }, fall: Sums { sum: 600720, count: 80 } }",
            "TimingResult { rising: 79, first_rise: 25600, last_rise: 2022400, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 593211, count: 79 }, fall: Sums { sum: 600720, count: 80 } }",
            "TimingResult { rising: 6, first_rise: 320000, last_rise: 1920000, high: Sums { sum: 800000, count: 5 }, low: Sums { sum: 960000, count: 6 }, rise: Sums { sum: 572928, count: 6 }, fall: Sums { sum: 572928, count: 6 } }",
            "TimingResult { rising: 6, first_rise: 320000, last_rise: 1920000, high: Sums { sum: 800000, count: 5 }, low: Sums { sum: 960000, count: 6 }, rise: Sums { sum: 572928, count: 6 }, fall: Sums { sum: 572928, count: 6 } }",
            "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
            "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
            "TimingResult { rising: 31, first_rise: 62337, last_rise: 1986176, high: Sums { sum: 599044, count: 31 }, low: Sums { sum: 1388798, count: 31 }, rise: Sums { sum: 6353, count: 31 }, fall: Sums { sum: 6564, count: 32 } }",
            "TimingResult { rising: 31, first_rise: 62337, last_rise: 1986176, high: Sums { sum: 599044, count: 31 }, low: Sums { sum: 1388798, count: 31 }, rise: Sums { sum: 6353, count: 31 }, fall: Sums { sum: 6564, count: 32 } }",
            "TimingResult { rising: 214, first_rise: 7808, last_rise: 2041712, high: Sums { sum: 1024257, count: 214 }, low: Sums { sum: 1019132, count: 214 }, rise: Sums { sum: 164354, count: 214 }, fall: Sums { sum: 157065, count: 215 } }",
            "TimingResult { rising: 214, first_rise: 7808, last_rise: 2041712, high: Sums { sum: 1024257, count: 214 }, low: Sums { sum: 1019132, count: 214 }, rise: Sums { sum: 164354, count: 214 }, fall: Sums { sum: 157065, count: 215 } }",
            "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
            "TimingResult { rising: 79, first_rise: 25472, last_rise: 2022272, high: Sums { sum: 1011200, count: 79 }, low: Sums { sum: 1011200, count: 79 }, rise: Sums { sum: 16195, count: 79 }, fall: Sums { sum: 16400, count: 80 } }",
            "TimingResult { rising: 19, first_rise: 102400, last_rise: 1945600, high: Sums { sum: 972800, count: 19 }, low: Sums { sum: 972800, count: 19 }, rise: Sums { sum: 967936, count: 19 }, fall: Sums { sum: 1018880, count: 20 } }",
            "TimingResult { rising: 19, first_rise: 102400, last_rise: 1945600, high: Sums { sum: 972800, count: 19 }, low: Sums { sum: 972800, count: 19 }, rise: Sums { sum: 967936, count: 19 }, fall: Sums { sum: 1018880, count: 20 } }",
            "TimingResult { rising: 88, first_rise: 23074, last_rise: 2027554, high: Sums { sum: 1007688, count: 88 }, low: Sums { sum: 1019832, count: 88 }, rise: Sums { sum: 619520, count: 88 }, fall: Sums { sum: 603776, count: 89 } }",
            "TimingResult { rising: 88, first_rise: 23074, last_rise: 2027554, high: Sums { sum: 1007688, count: 88 }, low: Sums { sum: 1019832, count: 88 }, rise: Sums { sum: 619520, count: 88 }, fall: Sums { sum: 603776, count: 89 } }",
            "TimingResult { rising: 125, first_rise: 15488, last_rise: 2047104, high: Sums { sum: 507904, count: 124 }, low: Sums { sum: 1536000, count: 125 }, rise: Sums { sum: 25625, count: 125 }, fall: Sums { sum: 25625, count: 125 } }",
            "TimingResult { rising: 125, first_rise: 15488, last_rise: 2047104, high: Sums { sum: 507904, count: 124 }, low: Sums { sum: 1536000, count: 125 }, rise: Sums { sum: 25625, count: 125 }, fall: Sums { sum: 25625, count: 125 } }",
        ];
        if got.len() != EXPECT.len() || got.iter().zip(EXPECT).any(|(g, e)| g != e) {
            panic!("RECORD {got:#?}");
        }
    }

    /// Bit-exact guard for speed edits of Levels / Timing: FNV-1a of the Debug results over
    /// sine / square / noisy / ramp sets in 2048 and odd chunks. GOLDEN = the value of the code before the edits.
    #[test]
    fn golden_hash_levels_timing() {
        const GOLDEN: u64 = 0xa65635bf169adc9d;
        let mut timed = 0;
        let mut sets: Vec<Vec<i8>> = Vec::new();
        for &(p, a, o) in
            &[(100.0, 60.0, 0.0), (1250.0, 62.0, 3.0), (37.7, 20.0, -5.0), (400.0, 2.5, 0.0)]
        {
            sets.push(sine(p, a, o));
        }
        for &(p, d, b, t, noisy) in
            &[(100.0, 0.5, -40, 60, false), (250.5, 0.3, -40, 60, true), (37.3, 0.5, 0, 9, true)]
        {
            sets.push(square(p, d, b, t, 7.0, noisy));
        }
        let mut r = Lcg(5);
        for &(p, a, s) in &[(1250.0, 62.0, 0.5), (300.0, 100.0, 1.0), (90.0, 10.0, 0.6)] {
            sets.push(
                (0..N)
                    .map(|n| (a * (2.0 * PI * n as f64 / p).sin() + s * r.g()).round() as i8)
                    .collect(),
            );
            // ramp: rise over 3/4 period, sharp fall
            sets.push(
                (0..N)
                    .map(|n| {
                        ((n as f64 / p).fract() * 4.0 / 3.0).min(1.0) * 2.0 * a - a + s * r.g()
                    })
                    .map(|v| v.clamp(-127.0, 127.0).round() as i8)
                    .collect(),
            );
        }
        let mut h: u64 = 0xcbf29ce484222325;
        for x in &sets {
            let pops: Vec<u16> = x.iter().map(|&c| i16::from(c) as u16).collect();
            for chunk in [2048usize, 333] {
                let mut l = Levels::default();
                pops.chunks(chunk).for_each(|c| l.add(c));
                let lr = l.finish();
                let t = lr.as_ref().and_then(Levels2::of).map(|lv| {
                    let mut t = Timing::new(lv);
                    pops.chunks(chunk).for_each(|c| t.add(c));
                    t.finish()
                });
                timed += t.map_or(0, |t| usize::from(t.rising >= 2));
                for b in format!("{lr:?}{t:?}").bytes() {
                    h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
                }
            }
        }
        assert_eq!(timed, 2 * sets.len(), "sets with >= 2 rising edges");
        assert_eq!(h, GOLDEN, "golden hash {h:#x}");
    }

    /// The tone bin of `levels` over a sine of `amp` codes: 10 cycles of 100 samples, 1000 pops in chunks of 300.
    fn tone_bin(cfg: Option<crate::tone::Cfg>, amp: f64) -> Option<crate::tone::Bin> {
        let pops: Vec<u16> = (0..1000)
            .map(|n| {
                i16::from((amp * (2.0 * PI * f64::from(n) / 100.0).sin()).round() as i8) as u16
            })
            .collect();
        let mut l = Levels::with_tone(cfg);
        for c in pops.chunks(300) {
            l.add(c);
        }
        l.finish().unwrap().tone
    }

    /// A tone in the pops is binned (one bin per lane, at the asked step), so the gain of a lane at half the amplitude
    /// reads 20 log10 (0.5) = -6.02 dB; no tone asked, no bin.
    #[test]
    fn a_tone_in_the_pops_gives_a_bin_that_measures_gain() {
        use crate::tone::{Cfg, gain_mdb};
        let (rate_milli_sps, f_uhz) = (1_000_000_000, 10_000_000_000); // 1 MSa/s, 10 kHz = 100 samples per cycle
        let cfg = Cfg::of(f_uhz, rate_milli_sps, 1000);
        assert!(cfg.is_some());
        let (full, half) = (
            tone_bin(cfg, 80.0).expect("bin of the full sine"),
            tone_bin(cfg, 40.0).expect("bin of the half sine"),
        );
        assert_eq!(full.step.get(), cfg.unwrap().step);
        let db = f64::from(gain_mdb(Some(full), Some(half), [1, 1]).expect("both bins")) / 1000.0;
        assert!((db - 20.0 * 0.5f64.log10()).abs() <= 0.1, "gain {db} dB");
        assert_eq!(tone_bin(None, 80.0), None, "no tone asked, no bin");
    }

    /// Codes of a square half with its level spread over three codes: 10 % one below, 80 % the level, 10 % one above.
    fn spread(level: i8, n: usize) -> impl Iterator<Item = u16> {
        (0..n).map(move |k| {
            i16::from(
                level
                    + if k < n / 10 {
                        -1
                    } else if k >= n - n / 10 {
                        1
                    } else {
                        0
                    },
            ) as u16
        })
    }

    /// A small noisy square (levels 6 / -7, each spread over three codes): top and base are the levels, not the extremes.
    #[test]
    fn a_noisy_small_square_keeps_its_levels_as_top_and_base() {
        let mut l = Levels::default();
        let pops: Vec<u16> = spread(6, 1000).chain(spread(-7, 1000)).collect();
        for c in pops.chunks(500) {
            l.add(c);
        }
        let r = l.finish().unwrap();
        assert_eq!((r.max, r.min), (7, -8));
        assert_eq!((r.top, r.base), (6, -7));
    }

    /// A half whose samples spread over eight codes with a bump at the mode is no plateau (the mode +- 2 codes hold
    /// 430 of 730 samples, 3 440 against the 5 840 the density asks): top and base stay the extremes.
    #[test]
    fn a_half_with_a_bump_but_no_dense_plateau_keeps_its_extremes() {
        let counts = [100u32, 100, 100, 100, 100, 130, 140, 60]; // codes 0..=7, mirrored below zero as -1..=-8
        let mut l = Levels::default();
        for (k, &c) in counts.iter().enumerate() {
            let (up, down) = (k as i16 as u16, (-(k as i16) - 1) as u16);
            l.add(&std::vec![up; c as usize]);
            l.add(&std::vec![down; c as usize]);
        }
        let r = l.finish().unwrap();
        assert_eq!((r.max, r.min), (7, -8));
        assert_eq!((r.top, r.base), (7, -8));
    }

    /// High 512 and low 256 steps: duty 2/3 = 666.67 permille, rounded to 667 (not cut to 666).
    #[test]
    fn duty_rounds_to_the_nearest_permille() {
        let sums = |steps: i64| Sums { sum: steps * SUB, count: 1 };
        let t = TimingResult { high: sums(512), low: sums(256), ..TimingResult::default() };
        assert_eq!(t.duty_permille(), Some(667));
    }
}
