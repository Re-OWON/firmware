//! LPF: Op::Lpf1 / Op::Lpf2 low-pass one channel of the shown record instead of combining two: a
//! single-pole IIR y += (x - y) / 2^k on the ground-referenced lane value (10 fraction bits in an
//! i32, primed with the first sample it sees), k = `CUTOFF_SHIFTS[cutoff]`; the cutoff -3 dB point
//! is `CUTOFF_OPTIONS` of the sample rate (exact for alpha = 2^-k: cos w = 1 - alpha^2 / (2 (1 -
//! alpha))). State = one `Option<i32>` per PEAK bound in `Lpf` (`LpfState`, 16 B; a Sample record
//! uses the lower one; no buffer); the unit is the filtered channel's V/div. The stream must run in
//! record order (it does: `PairStream` lives over a whole record pass); a restart of the stream
//! restarts the filter.
//! Start transient (`display_read`, pre-roll): the filter starts from its priming, so the display
//! take reads min(4 << k, samples before the window) samples early; they are filtered, not drawn,
//! and the transient has decayed to e^-4 by the first drawn sample. Only a window at the very start
//! of the record (fewer samples before it) keeps a shorter pre-roll. A Sample record is filtered
//! per sample (a ZIP window is read as a PASS window of its span, an INTERP window filters per
//! source sample before the interpolation); a Peak-detect record holds min / max pairs only, so
//! each bound is filtered per pair and its cutoff is relative to the pair rate, not the sample
//! rate.
//!
//! Channel math (MATH): the paired-lane stream. Pure, no sample buffer: the caller pops up to
//! `STAGE_POPS` pops of lane A (`PairStream::lane_a`, staged here), then the same record indices of
//! lane B (`PairStream::lane_b`), which emits one ground-referenced i16 math code per index into
//! the caller's buffer. The caller feeds those codes to the existing consumers (spans, measure, FFT
//! load).
//!
//! Codes: a sample code is the low byte of a pop (i8; 1 code = 1 screen px, `fe::PX_PER_DIV` codes
//! per division, see the header of measure.rs); its ground is the channel position `pos` (the GND
//! marker code, `mean_gnd_milli_code` in measure.rs). Lane value a = code_A - pos_A, b = code_B -
//! pos_B (codes of the own V/div).
//! Math code m (0 = 0 V / 0 V^2, `fe::PX_PER_DIV` codes per division of `Math::unit`):
//! - Add / Sub: the unit is the coarser V/div vC = max(vA, vB): m = round((a vA +- b vB) / vC);
//!   equal V/div: a +- b;
//! - Mul: the unit is vA x vB per division: the product a vA/25 x b vB/25 = m (vA
//!   vB)/25, so m = round(a b / 25), independent of the V/div ratio.
//!
//! Rounding: half away from zero (`div_round`), exact integer arithmetic (i32 only: no i64 division
//! in the flash).
//! i16 range: |pos| <= fe::POS_SPAN = 75 (clamped in `Math::new`), so |a|, |b| <= 128 + 75 = 203;
//! Add/Sub scale each lane by <= 1: |m| <= 406; Mul: |m| <= round(203^2 / 25) = 1648. Both fit i16
//! with margin (clips to the screen span).
//! PEAK: each lane's pops come as (min, max) pairs; a pair of A and the same pair of B combine as
//! outer bounds: Add lo = minA+minB, hi = maxA+maxB; Sub lo = minA-maxB, hi = maxA-minB; Mul lo/hi
//! = min/max of the four corner products. The scaling + rounding is monotone in a and b, so the
//! bounds are the codes of the corners.
//! A PEAK lane = consecutive pop pairs (2i, 2i+1) of one interval, (max, min) as the ZIP window
//! holds them (window.rs); each pair is sorted before combining (so a swinging envelope with the
//! pair in the other order gives the same result) and emitted as (lo, hi).
//! Channel rule: Math on forces both channels on (`ch_on_with_math`), also for LPF1 / LPF2.

use crate::fe::{POS_SPAN, PX_PER_DIV};
use crate::meas_stream::code;

/// Pops per lane chunk (fpgamap::take_run::STAGE, the 64-pop staging of the measure / FFT loads).
pub const STAGE_POPS: usize = 64;

/// Largest scale denominator of Add / Sub (larger V/div ratios are reduced, see `Math::new`).
const Q_MAX: u32 = 1 << 14;

/// The math operation (trace = A op B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    /// Low-pass of lane A (CH1).
    Lpf1,
    /// Low-pass of lane B (CH2).
    Lpf2,
}

/// IIR shift k of each Math cutoff option (alpha = 2^-k).
pub const CUTOFF_SHIFTS: [u8; 5] = [2, 3, 4, 5, 6];
/// The cutoff menu options: the -3 dB point as a fraction of the sample rate (see the module
/// header).
pub const CUTOFF_OPTIONS: &[&str] = &["Fs/22", "Fs/47", "Fs/97", "Fs/198", "Fs/399"];
/// Fraction bits of the IIR state.
const LPF_FRAC: u32 = 10;

/// One IIR step: `acc` (the filter state with `LPF_FRAC` fraction bits, None = first sample) toward
/// `x` by 2^-shift; returns the rounded code.
#[inline(always)]
fn lpf_step(acc: &mut Option<i32>, x: i32, shift: u32) -> i32 {
    let t = x << LPF_FRAC;
    let y = match *acc {
        None => t,
        Some(y) => y + ((t - y + (1 << (shift - 1))) >> shift),
    };
    *acc = Some(y);
    (y + (1 << (LPF_FRAC - 1))) >> LPF_FRAC
}

/// One source lane: its ground code (channel position, px) and its displayed V/div in uV.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub pos: i32,
    /// u64: the tip V/div reaches 10 V x 1000 = 1e10 uV (`of_setup`).
    pub vdiv_uv: u64,
}

/// The unit of one math division (`fe::PX_PER_DIV` math codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Add / Sub: uV per division (the coarser source V/div).
    Uv(u64),
    /// Mul: nano-units (nW, nV^2 or nA^2, `UserSettings::math_level_unit`) per division: vdivA x
    /// vdivB, up to 1e17. Exact: every V/div is a multiple of `VDIV_STEP_UV`.
    Product(u64),
}

/// Every `fe::VDIV_UV` is a multiple of this; so a `Unit::Product` is a multiple of its square,
/// which is one nano-unit per milli-code (`measure`).
const VDIV_STEP_UV: u32 = 5_000;

const _: () = {
    let mut k = 0;
    while k < crate::fe::VDIV_UV.len() {
        assert!(crate::fe::VDIV_UV[k].is_multiple_of(VDIV_STEP_UV));
        k += 1;
    }
    // uV^2 -> nano-units / 1000, division -> milli-codes / (PX_PER_DIV x 1000)
    assert!(VDIV_STEP_UV * VDIV_STEP_UV / 1000 == PX_PER_DIV as u32 * 1000);
};

/// Round half away from zero of n / d, d > 0. Inlined: a constant `d` (Mul) needs no division
/// instruction.
#[inline(always)]
fn div_round(n: i32, d: i32) -> i32 {
    // one unsigned division of |n| (a signed pair of divisions is twice the flash per inlined
    // site); equal to `if n >= 0 { (2n + d) / 2d } else { -((-2n + d) / 2d) }` (test
    // `div_round_matches_signed_form`)
    let r = ((2 * n.unsigned_abs() + d as u32) / (2 * d as u32)) as i32;
    if n >= 0 { r } else { -r }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The combine of one sample pair: op, grounds and the Add / Sub scale (m = round((a ka +- b kb) /
/// q)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Math {
    op: Op,
    pos: [i32; 2],
    vdiv_uv: [u64; 2],
    ka: i32,
    kb: i32,
    q: i32,
    /// LPF: the IIR shift (`CUTOFF_SHIFTS`).
    shift: u8,
}

impl Math {
    /// The V/div ratio is reduced by its gcd (fe::VDIV_UV ranges: q <= 2000 at 5 mV vs 10 V). A
    /// ratio still above Q_MAX (probe factors) halves ka, kb, q (rounded) until q <= Q_MAX: the
    /// finer lane's weight then errs by < 2 / Q_MAX (< 0.025 code at |b| <= 203; the coarser lane's
    /// weight stays 1). vdiv 0 is taken as 1 uV.
    pub fn new(op: Op, a: Lane, b: Lane) -> Math {
        let (va, vb) = (a.vdiv_uv.max(1), b.vdiv_uv.max(1));
        let g = gcd(va, vb);
        let (mut ka, mut kb) = (va / g, vb / g);
        while ka.max(kb) > u64::from(Q_MAX) {
            ka = ka.div_ceil(2);
            kb = kb.div_ceil(2);
        }
        Math {
            op,
            pos: [a.pos.clamp(-POS_SPAN, POS_SPAN), b.pos.clamp(-POS_SPAN, POS_SPAN)],
            vdiv_uv: [va, vb],
            ka: ka as i32,
            kb: kb as i32,
            q: ka.max(kb) as i32,
            shift: CUTOFF_SHIFTS[0],
        }
    }

    /// The LPF cutoff option (`CUTOFF_OPTIONS` index, clamped).
    pub fn with_cutoff(mut self, cutoff: u8) -> Math {
        self.shift = CUTOFF_SHIFTS[(cutoff as usize).min(CUTOFF_SHIFTS.len() - 1)];
        self
    }

    /// The LPF source lane (0 = A / CH1, 1 = B / CH2); None for the two-lane ops.
    fn lpf_lane(&self) -> Option<usize> {
        match self.op {
            Op::Lpf1 => Some(0),
            Op::Lpf2 => Some(1),
            _ => None,
        }
    }

    pub fn op(&self) -> Op {
        self.op
    }

    /// The unit of one math division (the readout / cursor scale of the math trace).
    pub fn unit(&self) -> Unit {
        match self.op {
            Op::Add | Op::Sub => Unit::Uv(self.vdiv_uv[0].max(self.vdiv_uv[1])),
            Op::Mul => Unit::Product(self.vdiv_uv[0] / 1000 * self.vdiv_uv[1]),
            Op::Lpf1 => Unit::Uv(self.vdiv_uv[0]),
            Op::Lpf2 => Unit::Uv(self.vdiv_uv[1]),
        }
    }

    /// The math code of one sample pair (raw codes of lane A and B at the same record index); LPF:
    /// the unfiltered lane value (the filter state lives in `PairStream`).
    pub fn code(&self, ca: i8, cb: i8) -> i16 {
        let a = i32::from(ca) - self.pos[0];
        let b = i32::from(cb) - self.pos[1];
        let m = match self.op {
            Op::Add => self.lin(false).m(a, b),
            Op::Sub => self.lin(true).m(a, b),
            Op::Mul => MulK.m(a, b),
            Op::Lpf1 => a,
            Op::Lpf2 => b,
        };
        m as i16
    }
}

/// The paired-lane stream: lane A's chunk staged, lane B's chunk combined + emitted.
pub struct PairStream {
    math: Math,
    peak: bool,
    stage: [i8; STAGE_POPS],
    n: usize,
    /// LPF: the filter of the source lane, one step per pop of a Sample record, one per bound of
    /// every pair of a PEAK one.
    lpf: Option<Lpf>,
}

/// The filter state of one record pass: one `lpf_step` accumulator per PEAK bound ([0] = the lower
/// bound, [1] = the upper). A Sample record keeps its one state in [0]; [None; 2] = no index
/// filtered yet (or no LPF op).
pub type LpfState = [Option<i32>; 2];

/// The LPF of `Op::Lpf1` / `Op::Lpf2` over one record pass in record order: one step per record
/// index of a Sample record (`step`), one step per bound of every pair of a Peak-detect record
/// (`step_pair`), on the source lane's ground-referenced value (the display read, the measure / FFT
/// takes and the INTERP source samples).
#[derive(Clone, Copy, Debug)]
pub struct Lpf {
    acc: LpfState,
    shift: u32,
    pos: i32,
    lane: usize,
}

impl Lpf {
    /// The filter of `math`; None for the two-lane ops.
    pub fn of(math: &Math) -> Option<Lpf> {
        math.lpf_lane().map(|lane| Lpf {
            acc: [None; 2],
            shift: u32::from(math.shift),
            pos: math.pos[lane],
            lane,
        })
    }

    /// One record index (the raw codes of lane A and B): the filtered value of the source lane
    /// (ground referenced).
    #[inline(always)]
    pub fn step(&mut self, ca: i8, cb: i8) -> i32 {
        let x = i32::from(if self.lane == 0 { ca } else { cb }) - self.pos;
        lpf_step(&mut self.acc[0], x, self.shift)
    }

    /// One PEAK pair (the pops (max, min) in either order of lane A and of lane B): the filtered
    /// (lo, hi) of the source lane's pair, each bound through its own state (the other kernels'
    /// `bounds` order). lo <= hi stays: the step is monotone in x and both states start from the
    /// first pair's bounds.
    #[inline(always)]
    pub fn step_pair(&mut self, pa: [i8; 2], pb: [i8; 2]) -> (i32, i32) {
        let p = if self.lane == 0 { pa } else { pb };
        let (lo, hi) = (i32::from(p[0].min(p[1])) - self.pos, i32::from(p[0].max(p[1])) - self.pos);
        (lpf_step(&mut self.acc[0], lo, self.shift), lpf_step(&mut self.acc[1], hi, self.shift))
    }

    /// The source lane's ground code: filtered value + pos = a raw code (in the lane's i8 code
    /// span: the filter output lies between its inputs), so the INTERP points interpolate filtered
    /// codes.
    pub fn pos(&self) -> i32 {
        self.pos
    }
}

impl PairStream {
    /// `peak`: the lanes are PEAK records (min/max pop pairs, module header).
    pub fn new(math: Math, peak: bool) -> PairStream {
        PairStream { math, peak, stage: [0; STAGE_POPS], n: 0, lpf: Lpf::of(&math) }
    }

    /// `new` continued at filter state `acc` (`filter_state` of the stream that combined the
    /// earlier indices of the same pass): a Math display read drawn over several plan steps
    /// (fpgamap spans::display_math_at).
    pub fn resume(math: Math, peak: bool, acc: LpfState) -> PairStream {
        let mut p = PairStream::new(math, peak);
        if let Some(f) = p.lpf.as_mut() {
            f.acc = acc;
        }
        p
    }

    /// The LPF state (both PEAK bounds) after the indices combined so far ([None; 2]: no LPF op, or
    /// no index yet); no staged chunk is kept.
    pub fn filter_state(&self) -> LpfState {
        debug_assert_eq!(self.n, 0, "a staged lane A chunk is not combined");
        self.lpf.map_or([None; 2], |f| f.acc)
    }

    pub fn math(&self) -> &Math {
        &self.math
    }

    /// Stages lane A's next chunk (<= STAGE_POPS pops, the code = the low byte; PEAK: an even
    /// count). A chunk not yet combined is replaced.
    pub fn lane_a(&mut self, pops: &[u16]) {
        debug_assert!(
            pops.len() <= STAGE_POPS && (!self.peak || pops.len() % 2 == 0),
            "chunk {}",
            pops.len()
        );
        let n = pops.len().min(STAGE_POPS);
        for (s, &p) in self.stage.iter_mut().zip(&pops[..n]) {
            *s = code(p);
        }
        self.n = n;
    }

    /// Combines lane B's chunk (the same record indices as the staged A chunk) into `out`; returns
    /// the codes written = min(staged, pops, out) (PEAK: rounded down to whole pairs). The staged
    /// chunk is consumed. The op is chosen once per chunk (`Kernel`), every code equal to
    /// `Math::code`, every PEAK bound to `Math::code` of the corner pair (test
    /// `kernels_match_code_and_peak`).
    #[expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
    )]
    pub fn lane_b(&mut self, pops: &[u16], out: &mut [i16]) -> usize {
        debug_assert_eq!(pops.len(), self.n, "lane B chunk != staged lane A chunk");
        let mut n = self.n.min(pops.len()).min(out.len());
        if self.peak {
            n &= !1;
        }
        let (a, b, out) = (&self.stage[..n], &pops[..n], &mut out[..n]);
        let m = &self.math;
        if let Some(f) = self.lpf.as_mut() {
            if self.peak {
                for ((o, pa), pb) in out
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(a.chunks_exact(2))
                    .zip(b.chunks_exact(2))
                {
                    let (lo, hi) = f.step_pair([pa[0], pa[1]], [code(pb[0]), code(pb[1])]);
                    (o[0], o[1]) = (lo as i16, hi as i16);
                }
            } else {
                for i in 0..n {
                    out[i] = f.step(a[i], code(b[i])) as i16;
                }
            }
            self.n = 0;
            return n;
        }
        match (m.op, self.peak) {
            (Op::Add, false) => codes(m.lin(false), m.pos, a, b, out),
            (Op::Sub, false) => codes(m.lin(true), m.pos, a, b, out),
            (Op::Mul, false) => codes(MulK, m.pos, a, b, out),
            (Op::Add, true) => bounds(m.lin(false), m.pos, a, b, out),
            (Op::Sub, true) => bounds(m.lin(true), m.pos, a, b, out),
            (Op::Mul, true) => bounds(MulK, m.pos, a, b, out),
            (Op::Lpf1 | Op::Lpf2, _) => {} // above
        }
        self.n = 0;
        n
    }

    /// The record-take form of `lane_b` (FFT / measure takes are PASS records: not PEAK): lane B's
    /// pops (the same record indices as the staged A chunk) are replaced in place by the math codes
    /// as `math_pop`s. The low byte is the code clipped to the i8 code span, as in a FIFO pop
    /// (meas_stream::code reads it), so the existing consumers (fft_mcu::Run::load, Timing) take
    /// them unchanged: 1 math division = PX_PER_DIV codes, 0 dBFS / full scale = +-128 codes
    /// (+-5.12 div of `Math::unit`), as a channel's ADC span. Returns the pops combined
    /// (min(staged, pops)).
    // this crate's code for the per-sample loops, not the size-first caller's (fpgamap take-run
    // `pop_each`, in fw)
    #[inline(never)]
    pub fn lane_b_pops(&mut self, pops: &mut [u16]) -> usize {
        debug_assert!(!self.peak && pops.len() == self.n, "lane B chunk != staged lane A chunk");
        let n = self.n.min(pops.len());
        let (a, b) = (&self.stage[..n], &mut pops[..n]);
        let m = &self.math;
        if let Some(f) = self.lpf.as_mut() {
            for (i, p) in b.iter_mut().enumerate() {
                *p = math_pop(f.step(a[i], code(*p)));
            }
            self.n = 0;
            return n;
        }
        match m.op {
            Op::Add => codes_in_place(m.lin(false), m.pos, a, b),
            Op::Sub => codes_in_place(m.lin(true), m.pos, a, b),
            Op::Mul => codes_in_place(MulK, m.pos, a, b),
            Op::Lpf1 | Op::Lpf2 => {} // above
        }
        self.n = 0;
        n
    }
}

/// One op of `Math::code` on the ground-referenced lane values (a = code_A - pos_A, b = code_B -
/// pos_B), the op chosen once per chunk instead of per sample (the Math step's per-sample cost,
/// TODO_later).
trait Kernel: Copy {
    /// `Math::code` of one pair.
    fn m(self, a: i32, b: i32) -> i32;
    /// The (lo, hi) outer bounds of one PEAK pair: `m` of the corners of the sorted lane values
    /// (al <= ah, bl <= bh).
    fn bounds(self, al: i32, ah: i32, bl: i32, bh: i32) -> (i32, i32);
}

/// Add / Sub: m = round((a ka +- b kb) / q); q = 1 (equal V/div) = a +- b exactly (div_round(n, 1)
/// = n). One instance for both (flash size): Sub is Add with kb negated (a ka - b kb = a ka + b
/// (-kb), exact in i32).
#[derive(Clone, Copy)]
struct LinK {
    ka: i32,
    kb: i32,
    q: i32,
}

impl Kernel for LinK {
    #[inline(always)]
    fn m(self, a: i32, b: i32) -> i32 {
        let n = a * self.ka + b * self.kb;
        if self.q == 1 { n } else { div_round(n, self.q) }
    }
    /// Add (kb > 0): (lo, lo), (hi, hi); Sub (kb < 0): (lo, hi), (hi, lo) (ka, kb come from V/div
    /// ratios, > 0).
    #[inline(always)]
    fn bounds(self, al: i32, ah: i32, bl: i32, bh: i32) -> (i32, i32) {
        let (b0, b1) = if self.kb < 0 { (bh, bl) } else { (bl, bh) };
        (self.m(al, b0), self.m(ah, b1))
    }
}

/// Mul: m = round(a b / PX_PER_DIV) (a constant divisor: no division instruction).
#[derive(Clone, Copy)]
struct MulK;

impl Kernel for MulK {
    #[inline(always)]
    fn m(self, a: i32, b: i32) -> i32 {
        div_round(a * b, PX_PER_DIV)
    }
    /// The min / max of the four corner products, then rounded: div_round is non-decreasing in its
    /// numerator (d > 0), so round(min p) = min round(p) and round(max p) = max round(p) (= `m` of
    /// the four corners, 2 roundings instead of 4).
    #[inline(always)]
    fn bounds(self, al: i32, ah: i32, bl: i32, bh: i32) -> (i32, i32) {
        let (p0, p1, p2, p3) = (al * bl, al * bh, ah * bl, ah * bh);
        let lo = p0.min(p1).min(p2.min(p3));
        let hi = p0.max(p1).max(p2.max(p3));
        (div_round(lo, PX_PER_DIV), div_round(hi, PX_PER_DIV))
    }
}

impl Math {
    /// The Add / Sub kernel (Sub: kb negated).
    #[inline(always)]
    fn lin(&self, sub: bool) -> LinK {
        LinK { ka: self.ka, kb: if sub { -self.kb } else { self.kb }, q: self.q }
    }
}

/// `out[i] = Math::code(a[i], b[i])` (b = pops: the low byte), equal lengths.
fn codes<K: Kernel>(k: K, pos: [i32; 2], a: &[i8], b: &[u16], out: &mut [i16]) {
    for ((o, &ca), &cb) in out.iter_mut().zip(a).zip(b) {
        *o = k.m(i32::from(ca) - pos[0], i32::from(code(cb)) - pos[1]) as i16;
    }
}

/// The codes one step of the high byte of a `math_pop` stands for.
const EXCESS_STEP: u32 = 8;

/// Math code `m` as a pop: the low byte = `m` clipped to the i8 code span (`span_code`), the high
/// byte = what the clip took off, in `EXCESS_STEP` codes (0 = not clipped; at most 190, see the i16
/// range in the header). `pop_excess` reads it.
#[inline(always)]
fn math_pop(m: i32) -> u16 {
    let c = span_code(m as i16);
    let off = (m - i32::from(c)).unsigned_abs();
    u16::from_le_bytes([c as u8, ((off + EXCESS_STEP / 2) / EXCESS_STEP) as u8])
}

/// What the clip of `math_pop` took off the math code of `pop`, within half an `EXCESS_STEP`:
/// code(pop) + this is the math code. A product of two full-screen signals reaches 16 div; its mean
/// is wrong without it.
#[inline(always)]
pub fn pop_excess(pop: u16) -> i32 {
    let off = i32::from(pop >> 8) * EXCESS_STEP as i32;
    if code(pop) < 0 { -off } else { off }
}

/// `b[i] = math_pop(Math::code(a[i], b[i]))` (`PairStream::lane_b_pops`), equal lengths.
fn codes_in_place<K: Kernel>(k: K, pos: [i32; 2], a: &[i8], b: &mut [u16]) {
    for (p, &ca) in b.iter_mut().zip(a) {
        *p = math_pop(k.m(i32::from(ca) - pos[0], i32::from(code(*p)) - pos[1]));
    }
}

/// `Kernel::bounds` per PEAK pair (2i, 2i + 1) of `a` and `b` into out[2i] = lo, out[2i + 1] = hi;
/// even lengths.
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
)]
fn bounds<K: Kernel>(k: K, pos: [i32; 2], a: &[i8], b: &[u16], out: &mut [i16]) {
    for ((o, pa), pb) in
        out.as_chunks_mut::<2>().0.iter_mut().zip(a.chunks_exact(2)).zip(b.chunks_exact(2))
    {
        let (a0, a1) = (i32::from(pa[0]), i32::from(pa[1]));
        let (b0, b1) = (i32::from(code(pb[0])), i32::from(code(pb[1])));
        let (lo, hi) = k.bounds(
            a0.min(a1) - pos[0],
            a0.max(a1) - pos[0],
            b0.min(b1) - pos[1],
            b0.max(b1) - pos[1],
        );
        o[0] = lo as i16;
        o[1] = hi as i16;
    }
}

/// The channel enables with Math on: both forced on (the stream reads both lanes); Math off:
/// unchanged.
pub fn ch_on_with_math(ch_on: [bool; 2], math_on: bool) -> [bool; 2] {
    if math_on { [true, true] } else { ch_on }
}

/// The Math menu options (CH menu page 2, `Item::Field`, not saved): index 0 = Off, else
/// `op_of(index)`.
pub const MATH_OPTIONS: &[&str] = &["Off", "A+B", "A-B", "AxB", "LPF1", "LPF2"];

/// The packed Math choice the take-run keeps (`UserSettings::math_packed`): option index in the low
/// nibble, LPF cutoff option (`CUTOFF_OPTIONS`) in the high nibble; 0 = Off.
pub const fn pack(option: u8, cutoff: u8) -> u8 {
    if option >= 4 { option | cutoff << 4 } else { option }
}

/// The op of Math option `index` (the low nibble of a packed choice; None = Off).
pub const fn op_of(index: u8) -> Option<Op> {
    match index & 15 {
        1 => Some(Op::Add),
        2 => Some(Op::Sub),
        3 => Some(Op::Mul),
        4 => Some(Op::Lpf1),
        5 => Some(Op::Lpf2),
        _ => None,
    }
}

/// A chosen Math option: its op and the LPF cutoff option (0 for the two-lane ops).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpChoice {
    op: Op,
    cutoff: u8,
}

impl OpChoice {
    /// The choice `pack` packed; None = Off.
    pub fn of(packed: u8) -> Option<OpChoice> {
        op_of(packed).map(|op| OpChoice { op, cutoff: packed >> 4 })
    }

    /// The math of the choice over the lanes of `setup`: ground = channel position, V/div at the
    /// probe tip (the BNC V/div x `probe`, the menu factor as ui::screen::tip_vdiv_uv).
    pub fn math(self, setup: &crate::setup::Setup, probe: [u16; 2]) -> Math {
        let lane = |c: usize| Lane {
            pos: setup.ch[c].pos,
            vdiv_uv: u64::from(crate::fe::vdiv_uv(setup.ch[c].range)) * u64::from(probe[c].max(1)),
        };
        Math::new(self.op, lane(0), lane(1)).with_cutoff(self.cutoff)
    }
}

/// `OpChoice::math` of the packed Math choice `index` (`pack`); None = Off.
pub fn of_setup(index: u8, setup: &crate::setup::Setup, probe: [u16; 2]) -> Option<Math> {
    OpChoice::of(index).map(|c| c.math(setup, probe))
}

/// The display take of window `display` with the Math trace `math` on: (the window the display take
/// reads, the lead samples at its start that are filtered but not drawn).
/// LPF: a ZIP window of a Sample record is read as a PASS window of its span (the filter runs per
/// record sample, `ColumnSpans` bins the span to the columns; a Peak-detect record holds (max, min)
/// pairs only: its ZIP window stays, the filter runs over its pops). Pre-roll: the read starts
/// min(4 << k, samples before it) samples early (the start transient decays to e^-4 before the
/// first drawn sample); those `lead` samples are filtered, not drawn. The other ops:
/// `window::take_window`, no lead.
pub fn display_read(
    math: &Math,
    display: &crate::window::Window,
    acq: &crate::acq::Acq,
) -> (crate::window::Window, u16) {
    use crate::window::{Mode, Window, take_window};
    let read = take_window(display);
    if math.lpf_lane().is_none() {
        return (read, 0);
    }
    let base = match display.mode {
        Mode::Zip(_) if acq.derive().peak_active() => return (read, 0),
        Mode::Zip(_) => {
            Window::new(Mode::Pass, display.first(), display.span().min(u32::from(u16::MAX)) as u16)
        }
        _ => read,
    };
    let lead = (4u32 << math.shift)
        .min(base.first().max(0) as u32)
        .min(u32::from(u16::MAX - base.win_len)) as u16;
    (Window::new(base.mode, base.first() - i32::from(lead), base.win_len + lead), lead)
}

/// The screen code of math code `m` for the span lane (1 div = `Math::unit`, zero at the screen
/// centre: the lane's ChanY is identity, position 0); clipped to i8 (the ChanY clamp to rows
/// -100..=99 follows).
pub fn span_code(m: i16) -> i8 {
    m.clamp(i16::from(i8::MIN), i16::from(i8::MAX)) as i8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fe::{RANGE_MAX, RANGE_MIN, VDIV_UV};
    use crate::timebase::Tb;

    /// The oracle of the PEAK kernels: the outer bounds (lo, hi) of one PEAK pair of A and the same
    /// pair of B (either extreme order).
    impl Math {
        pub fn peak(&self, pa: (i8, i8), pb: (i8, i8)) -> (i16, i16) {
            let (al, ah) = (pa.0.min(pa.1), pa.0.max(pa.1));
            let (bl, bh) = (pb.0.min(pb.1), pb.0.max(pb.1));
            match self.op {
                Op::Add => (self.code(al, bl), self.code(ah, bh)),
                Op::Sub => (self.code(al, bh), self.code(ah, bl)),
                Op::Mul => {
                    let c = [
                        self.code(al, bl),
                        self.code(al, bh),
                        self.code(ah, bl),
                        self.code(ah, bh),
                    ];
                    (c.iter().copied().min().unwrap_or(0), c.iter().copied().max().unwrap_or(0))
                }
                Op::Lpf1 => (self.code(al, 0), self.code(ah, 0)),
                Op::Lpf2 => (self.code(0, bl), self.code(0, bh)),
            }
        }
    }

    const OPS: [Op; 3] = [Op::Add, Op::Sub, Op::Mul];

    /// `div_round` (one unsigned division) = the signed two-branch form, for every n in the Add /
    /// Sub / Mul range and every divisor the kernels use (q <= Q_MAX, PX_PER_DIV).
    #[test]
    fn div_round_matches_signed_form() {
        for d in (1..=40).chain([PX_PER_DIV, 99, 2000, 4095, Q_MAX as i32]) {
            for n in (-300_000..=300_000).step_by(7).chain(-3 * d..=3 * d) {
                let old = if n >= 0 { (2 * n + d) / (2 * d) } else { -((-2 * n + d) / (2 * d)) };
                assert_eq!(div_round(n, d), old, "n {n} d {d}");
            }
        }
    }

    const POS: [(i32, i32); 4] = [(0, 0), (-75, 75), (75, -75), (12, -3)];

    fn lane(pos: i32, vdiv_uv: u64) -> Lane {
        Lane { pos, vdiv_uv }
    }

    /// Independent reference: exact rational value in f64 (all magnitudes < 2^40, exact), rounded
    /// half away from 0.
    fn reference(op: Op, a: i32, b: i32, va: u64, vb: u64) -> i32 {
        let (va, vb) = (va as f64, vb as f64);
        let vc = va.max(vb);
        let v = match op {
            Op::Add => (f64::from(a) * va + f64::from(b) * vb) / vc,
            Op::Sub => (f64::from(a) * va - f64::from(b) * vb) / vc,
            Op::Mul => f64::from(a * b) / f64::from(PX_PER_DIV),
            Op::Lpf1 => f64::from(a),
            Op::Lpf2 => f64::from(b),
        };
        v.round() as i32
    }

    /// Exhaustive 256 x 256 codes at equal V/div: Add = a + b, Sub = a - b, Mul = round(a b / 25)
    /// (i32 reference).
    #[test]
    fn equal_vdiv_exhaustive() {
        for op in OPS {
            for (pa, pb) in POS {
                for v in [10_000, 1_000_000] {
                    let m = Math::new(op, lane(pa, v), lane(pb, v));
                    for ca in -128..=127i32 {
                        for cb in -128..=127i32 {
                            let (a, b) = (ca - pa, cb - pb);
                            let want = match op {
                                Op::Add => a + b,
                                Op::Sub => a - b,
                                Op::Mul => reference(Op::Mul, a, b, v, v),
                                Op::Lpf1 | Op::Lpf2 => unreachable!(),
                            };
                            assert_eq!(
                                i32::from(m.code(ca as i8, cb as i8)),
                                want,
                                "{op:?} pos {pa},{pb} codes {ca},{cb}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Every V/div ratio of the HDS307S ranges (both orders), exhaustive codes, against the f64
    /// reference.
    #[test]
    fn every_vdiv_ratio_exhaustive() {
        let mut ratios: Vec<(u64, u64)> = Vec::new();
        for ra in RANGE_MIN..=RANGE_MAX {
            for rb in RANGE_MIN..=RANGE_MAX {
                let (va, vb) = (u64::from(VDIV_UV[ra as usize]), u64::from(VDIV_UV[rb as usize]));
                let g = gcd(va, vb);
                if !ratios.contains(&(va / g, vb / g)) {
                    ratios.push((va / g, vb / g));
                    for op in OPS {
                        let (pa, pb) = (-20, 33);
                        let m = Math::new(op, lane(pa, va), lane(pb, vb));
                        for ca in -128..=127i32 {
                            for cb in -128..=127i32 {
                                let want = reference(op, ca - pa, cb - pb, va, vb);
                                assert_eq!(
                                    i32::from(m.code(ca as i8, cb as i8)),
                                    want,
                                    "{op:?} {va}/{vb} codes {ca},{cb}"
                                );
                            }
                        }
                    }
                }
            }
        }
        // 1:1 + both orders of 2, 2.5, 4, 5, 10, 20, 25, 40, 50, 100, 200, 250, 500, 1000 (10 mV ..
        // 10 V)
        assert_eq!(ratios.len(), 29, "{ratios:?}");
    }

    /// One pinned row per V/div ratio (vdivA = 1 V/div, vdivB = 1 V / ratio): a = 100, b = 37 at
    /// pos 0.
    #[test]
    fn ratio_rows() {
        // (vB uV, Add, Sub), vA = 1 V; vB finer: Add = round(100 + 37 vB / 1 V)
        let rows: [(u64, i16, i16); 10] = [
            (1_000_000, 137, 63),
            (500_000, 119, 82),    // 118.5 -> 119; 81.5 -> 82
            (200_000, 107, 93),    // 107.4, 92.6
            (100_000, 104, 96),    // 103.7, 96.3
            (50_000, 102, 98),     // 101.85, 98.15
            (20_000, 101, 99),     // 100.74, 99.26
            (10_000, 100, 100),    // 100.37, 99.63
            (5_000_000, 57, -17),  // vB coarser: (100 x 0.2 + 37) = 57, 20 - 37
            (2_000_000, 87, 13),   // 50 + 37, 50 - 37
            (10_000_000, 47, -27), // 10 + 37, 10 - 37
        ];
        for (vb, add, sub) in rows {
            let a = lane(0, 1_000_000);
            assert_eq!(Math::new(Op::Add, a, lane(0, vb)).code(100, 37), add, "Add vB {vb}");
            assert_eq!(Math::new(Op::Sub, a, lane(0, vb)).code(100, 37), sub, "Sub vB {vb}");
            assert_eq!(Math::new(Op::Add, a, lane(0, vb)).unit(), Unit::Uv(vb.max(1_000_000)));
            let mul = Math::new(Op::Mul, a, lane(0, vb));
            assert_eq!(mul.code(100, 37), 148, "Mul vB {vb}: 3700 / 25");
            assert_eq!(mul.unit(), Unit::Product(1000 * vb));
        }
    }

    /// The tip V/div of `of_setup` is the exact range x probe product for every range and every
    /// menu probe factor (up to 10 V x 1000 = 1e10 uV, beyond u32), and the unit and the Add / Sub
    /// ratio follow it.
    #[test]
    fn tip_vdiv_exact_for_every_range_and_probe() {
        let probes = crate::user::PROBE_FACTOR;
        for ra in crate::fe::RANGE_MIN..=crate::fe::RANGE_MAX {
            for rb in crate::fe::RANGE_MIN..=crate::fe::RANGE_MAX {
                for &pa in &probes {
                    for &pb in &probes {
                        let mut s = crate::setup::Setup::default();
                        (s.ch[0].range, s.ch[1].range) = (ra, rb);
                        let (va, vb) = (
                            u64::from(crate::fe::vdiv_uv(ra)) * u64::from(pa),
                            u64::from(crate::fe::vdiv_uv(rb)) * u64::from(pb),
                        );
                        let tip = |op, p| of_setup(op, &s, p).unwrap();
                        let m = tip(1, [pa, pb]);
                        assert_eq!(m.vdiv_uv, [va, vb], "ranges {ra} {rb} probes {pa} {pb}");
                        assert_eq!(m.unit(), Unit::Uv(va.max(vb)), "Add unit {ra} {rb} {pa} {pb}");
                        assert_eq!(
                            tip(3, [pa, pb]).unit(),
                            Unit::Product(va / 1000 * vb),
                            "Mul unit {ra} {rb} {pa} {pb}"
                        );
                        assert_eq!(tip(4, [pa, pb]).unit(), Unit::Uv(va), "Lpf1 unit");
                        assert_eq!(tip(5, [pa, pb]).unit(), Unit::Uv(vb), "Lpf2 unit");
                        // Add / Sub ratio: the finer lane's weight is vfine / vcoarse within the
                        // Q_MAX rounding, the coarser one's 1
                        let (ka, kb) =
                            (f64::from(m.ka) / f64::from(m.q), f64::from(m.kb) / f64::from(m.q));
                        let (ea, eb) =
                            (va as f64 / va.max(vb) as f64, vb as f64 / va.max(vb) as f64);
                        assert!(
                            (ka - ea).abs() <= 2.0 / f64::from(Q_MAX)
                                && (kb - eb).abs() <= 2.0 / f64::from(Q_MAX),
                            "ratio {ra} {rb} {pa} {pb}: {ka} {kb} vs {ea} {eb}"
                        );
                        let coarse_is_a = va >= vb;
                        assert_eq!(
                            if coarse_is_a { m.ka } else { m.kb },
                            m.q,
                            "the coarser lane's weight stays 1"
                        );
                    }
                }
            }
        }
        // 10 V/div x 1000 = 10_000 V/div: 1e10 uV, the text of the unit as the screen prints it (uV
        // -> V)
        let mut s = crate::setup::Setup::default();
        s.ch[0].range = crate::fe::RANGE_MAX;
        s.ch[1].range = crate::fe::RANGE_MAX;
        let m = of_setup(1, &s, [1000, 1000]).unwrap();
        assert_eq!(m.unit(), Unit::Uv(10_000_000_000));
        assert_eq!(
            format!(
                "{} V/div",
                match m.unit() {
                    Unit::Uv(v) => v / 1_000_000,
                    Unit::Product(_) => 0,
                }
            ),
            "10000 V/div"
        );
        // both lanes: Add code at the equal 1e10 V/div is a + b
        assert_eq!(m.code(100, 37), 137);
    }

    /// A ratio beyond Q_MAX (probe factors): within 0.5 + 2/Q_MAX x 203 codes of the exact value.
    #[test]
    fn huge_ratio_reduced() {
        let (va, vb) = (100_000_000, 5_000);
        for op in [Op::Add, Op::Sub] {
            let m = Math::new(op, lane(0, va), lane(0, vb));
            assert!(m.q as u32 <= Q_MAX);
            for ca in -128..=127i32 {
                for cb in [-128i32, -1, 0, 1, 127] {
                    let exact = match op {
                        Op::Add => f64::from(ca) + f64::from(cb) * vb as f64 / va as f64,
                        _ => f64::from(ca) - f64::from(cb) * vb as f64 / va as f64,
                    };
                    assert!(
                        (f64::from(m.code(ca as i8, cb as i8)) - exact).abs()
                            <= 0.5 + 406.0 / f64::from(Q_MAX)
                    );
                }
            }
        }
    }

    /// i16 range: the extremes of every op stay within the documented bounds.
    #[test]
    fn i16_bounds() {
        for op in OPS {
            for (pa, pb) in [(-75, -75), (75, 75), (-75, 75), (75, -75), (-500, 500)] {
                let m = Math::new(op, lane(pa, 10_000), lane(pb, 10_000));
                for ca in [-128i8, 127] {
                    for cb in [-128i8, 127] {
                        let c = i32::from(m.code(ca, cb));
                        assert!(c.abs() <= if op == Op::Mul { 1648 } else { 406 }, "{op:?} {c}");
                    }
                }
            }
        }
    }

    /// One row per PEAK op + a sweep: lo/hi bound every pair inside the intervals and are attained.
    #[test]
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn peak_outer_bounds() {
        let v = 1_000_000;
        let rows: [(Op, (i8, i8), (i8, i8), (i16, i16)); 3] = [
            (Op::Add, (-10, 20), (5, -3), (-13, 25)),
            (Op::Sub, (20, -10), (-3, 5), (-15, 23)),
            // products -10x-3 = 30, -10x5 = -50, 20x-3 = -60, 20x5 = 100 -> /25: 1.2, -2, -2.4, 4
            // -> 1, -2, -2, 4
            (Op::Mul, (-10, 20), (-3, 5), (-2, 4)),
        ];
        for (op, pa, pb, want) in rows {
            assert_eq!(Math::new(op, lane(0, v), lane(0, v)).peak(pa, pb), want, "{op:?}");
        }
        let mut s = 0x1234_5678u32;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s as i8
        };
        for op in OPS {
            let m = Math::new(op, lane(7, 200_000), lane(-30, 500_000));
            for _ in 0..300 {
                let (pa, pb) = ((rnd(), rnd()), (rnd(), rnd()));
                let (lo, hi) = m.peak(pa, pb);
                let (mut min, mut max) = (i16::MAX, i16::MIN);
                for x in pa.0.min(pa.1)..=pa.0.max(pa.1) {
                    for y in pb.0.min(pb.1)..=pb.0.max(pb.1) {
                        let c = m.code(x, y);
                        (min, max) = (min.min(c), max.max(c));
                    }
                }
                assert_eq!((lo, hi), (min, max), "{op:?} {pa:?} {pb:?}");
            }
        }
    }

    fn pops(codes: &[i8], high: u16) -> Vec<u16> {
        codes.iter().map(|&c| high | u16::from(c as u8)).collect()
    }

    /// The stream in 64-pop chunks (and a short tail) equals the per-sample combine; the pop's high
    /// byte is ignored.
    #[test]
    fn stream_chunks() {
        let a: Vec<i8> = (0..1000).map(|i| ((i * 37) % 256) as u8 as i8).collect();
        let b: Vec<i8> = (0..1000).map(|i| ((i * 91 + 5) % 256) as u8 as i8).collect();
        let (pa, pb) = (pops(&a, 0xAB00), pops(&b, 0x5500));
        for op in OPS {
            for peak in [false, true] {
                let m = Math::new(op, lane(10, 100_000), lane(-5, 50_000));
                let mut st = PairStream::new(m, peak);
                let mut got = Vec::new();
                for (ca, cb) in pa.chunks(STAGE_POPS).zip(pb.chunks(STAGE_POPS)) {
                    let mut out = [0i16; STAGE_POPS];
                    st.lane_a(ca);
                    let n = st.lane_b(cb, &mut out);
                    assert_eq!(n, ca.len());
                    got.extend_from_slice(&out[..n]);
                }
                let want: Vec<i16> = if peak {
                    (0..500)
                        .flat_map(|i| {
                            let (lo, hi) =
                                m.peak((a[2 * i], a[2 * i + 1]), (b[2 * i], b[2 * i + 1]));
                            [lo, hi]
                        })
                        .collect()
                } else {
                    a.iter().zip(&b).map(|(&x, &y)| m.code(x, y)).collect()
                };
                assert_eq!(got, want, "{op:?} peak {peak}");
            }
        }
    }

    #[test]
    fn math_forces_both_channels() {
        for ch in [[false, false], [true, false], [false, true], [true, true]] {
            assert_eq!(ch_on_with_math(ch, true), [true, true]);
            assert_eq!(ch_on_with_math(ch, false), ch);
        }
    }

    /// The per-op kernels of `PairStream::lane_b` (plain + PEAK) and `lane_b_pops` give exactly
    /// `Math::code` / `Math::peak` (span_code + the excess for the pops form): every (A, B) code
    /// pair, every op, equal V/div
    /// (q = 1) at several grounds, unequal ratios (q > 1) and a reduced huge ratio; PEAK pairs
    /// exhaustive over the sorted extremes on a 17-code grid incl. both ends plus pseudo-random raw
    /// (unsorted) pairs.
    #[test]
    fn kernels_match_code_and_peak() {
        let mut maths = std::vec::Vec::new();
        for op in OPS {
            for (pa, pb) in POS {
                maths.push(Math::new(op, lane(pa, 1_000_000), lane(pb, 1_000_000)));
                maths.push(Math::new(op, lane(pa, 5_000), lane(pb, 2_000_000)));
                maths.push(Math::new(op, lane(pa, 3_000_000), lane(pb, 20_000)));
            }
            maths.push(Math::new(op, lane(7, 5_000), lane(-9, 2_000_000_000)));
        }
        assert!(maths.iter().any(|m| m.q == 1) && maths.iter().any(|m| m.q > 1));
        let all: std::vec::Vec<(i8, i8)> = (-128..=127i32)
            .flat_map(|a| (-128..=127i32).map(move |b| (a as i8, b as i8)))
            .collect();
        let grid: std::vec::Vec<i8> = (0..=16).map(|i| (i * 255 / 16 - 128) as i8).collect();
        let mut x = 0x1234_5678u32;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8 as i8
        };
        let random: std::vec::Vec<[i8; 4]> =
            (0..20_000).map(|_| [rnd(), rnd(), rnd(), rnd()]).collect();
        for m in maths {
            // plain + pops form: every pair, chunks of STAGE_POPS (the last one shorter: 65536 =
            // 1024 x 64)
            for chunk in all.chunks(STAGE_POPS - 1) {
                let a: std::vec::Vec<u16> =
                    chunk.iter().map(|p| u16::from(p.0 as u8) | 0x5A00).collect();
                let b: std::vec::Vec<u16> =
                    chunk.iter().map(|p| u16::from(p.1 as u8) | 0xA500).collect();
                let mut ps = PairStream::new(m, false);
                ps.lane_a(&a);
                let mut out = [0i16; STAGE_POPS];
                assert_eq!(ps.lane_b(&b, &mut out), chunk.len());
                ps.lane_a(&a);
                let mut pops = b.clone();
                assert_eq!(ps.lane_b_pops(&mut pops), chunk.len());
                for (i, &(ca, cb)) in chunk.iter().enumerate() {
                    assert_eq!(out[i], m.code(ca, cb), "{m:?} code({ca}, {cb})");
                    let (want, pop) = (m.code(ca, cb), pops[i]);
                    assert_eq!(code(pop), span_code(want), "{m:?} pops({ca}, {cb})");
                    let off = i32::from(want) - i32::from(code(pop)) - pop_excess(pop);
                    assert!(
                        off.unsigned_abs() <= EXCESS_STEP / 2,
                        "{m:?} excess({ca}, {cb}): {off}"
                    );
                }
            }
            // PEAK: sorted grid quads (al <= ah, bl <= bh, both orders of each pair) + raw random
            // quads
            let mut quads = std::vec::Vec::new();
            for &al in &grid {
                for &ah in grid.iter().filter(|&&h| h >= al) {
                    for &bl in &grid {
                        for &bh in grid.iter().filter(|&&h| h >= bl) {
                            quads.push([al, ah, bl, bh]);
                            quads.push([ah, al, bh, bl]);
                        }
                    }
                }
            }
            quads.extend_from_slice(&random);
            for chunk in quads.chunks(STAGE_POPS / 2) {
                let a: std::vec::Vec<u16> = chunk
                    .iter()
                    .flat_map(|q| [u16::from(q[0] as u8), u16::from(q[1] as u8)])
                    .collect();
                let b: std::vec::Vec<u16> = chunk
                    .iter()
                    .flat_map(|q| [u16::from(q[2] as u8), u16::from(q[3] as u8)])
                    .collect();
                let mut ps = PairStream::new(m, true);
                ps.lane_a(&a);
                let mut out = [0i16; STAGE_POPS];
                assert_eq!(ps.lane_b(&b, &mut out), a.len());
                for (i, q) in chunk.iter().enumerate() {
                    let want = m.peak((q[0], q[1]), (q[2], q[3]));
                    assert_eq!((out[2 * i], out[2 * i + 1]), want, "{m:?} peak {q:?}");
                }
            }
        }
    }

    // ---- LPF ----

    fn lpf_math(op: Op, cutoff: u8) -> Math {
        Math::new(op, lane(0, 1_000_000), lane(0, 2_000_000)).with_cutoff(cutoff)
    }

    /// Runs `codes` (lane A = the input of Lpf1) through a PairStream in chunks of `chunk`, lane B
    /// = `other`.
    fn run_lpf(m: Math, a: &[i8], b: &[i8], chunk: usize, peak: bool) -> Vec<i16> {
        let mut ps = PairStream::new(m, peak);
        let mut out = Vec::new();
        for (ca, cb) in a.chunks(chunk).zip(b.chunks(chunk)) {
            let pa: Vec<u16> = ca.iter().map(|&c| u16::from(c as u8)).collect();
            let pb: Vec<u16> = cb.iter().map(|&c| u16::from(c as u8)).collect();
            let mut o = vec![0i16; ca.len()];
            ps.lane_a(&pa);
            let n = ps.lane_b(&pb, &mut o);
            out.extend_from_slice(&o[..n]);
        }
        out
    }

    /// f64 reference: y += (x - y) / 2^k, primed with the first sample.
    fn lpf_reference(x: &[i32], k: u32) -> Vec<f64> {
        let mut y = f64::from(x[0]);
        x.iter()
            .map(|&v| {
                y += (f64::from(v) - y) / f64::from(1u32 << k);
                y
            })
            .collect()
    }

    /// A Peak-detect record's pops are (max, min) pairs in either order; each bound has its own
    /// filter state (header), the output pair is (lo, hi) like the other kernels (`bounds`).
    /// Reference: the Sample-record filter (`lpf_step`, one state) run over the lo sequence and
    /// over the hi sequence alone.
    #[test]
    fn lpf_peak_pairs_filter_each_bound_with_its_own_state() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = |m: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as i32 % m
        };
        for op in [Op::Lpf1, Op::Lpf2] {
            for cutoff in 0..CUTOFF_SHIFTS.len() as u8 {
                let m = lpf_math(op, cutoff);
                let pos = m.pos[if op == Op::Lpf1 { 0 } else { 1 }];
                // pairs: a swinging envelope, the pop order of a pair alternates (max, min) / (min,
                // max)
                let pairs: Vec<(i8, i8)> = (0..300)
                    .map(|i| {
                        let c = if (i / 40) % 2 == 0 { -40 } else { 50 };
                        let (lo, hi) = (c + rnd(20) - 30, c + rnd(20) + 5);
                        if i % 3 == 0 { (hi as i8, lo as i8) } else { (lo as i8, hi as i8) }
                    })
                    .collect();
                let other: Vec<(i8, i8)> =
                    pairs.iter().map(|_| (rnd(60) as i8, rnd(60) as i8 - 60)).collect();
                let (pa, pb) = if op == Op::Lpf1 { (&pairs, &other) } else { (&other, &pairs) };
                let (mut lo_acc, mut hi_acc) = (None, None);
                let want: Vec<i16> = pairs
                    .iter()
                    .flat_map(|&(x, y)| {
                        let (lo, hi) = (i32::from(x.min(y)) - pos, i32::from(x.max(y)) - pos);
                        [
                            lpf_step(&mut lo_acc, lo, u32::from(m.shift)) as i16,
                            lpf_step(&mut hi_acc, hi, u32::from(m.shift)) as i16,
                        ]
                    })
                    .collect();
                let flat =
                    |v: &[(i8, i8)]| v.iter().flat_map(|&(x, y)| [x, y]).collect::<Vec<i8>>();
                for chunk in [2, 8, 62] {
                    assert_eq!(
                        run_lpf(m, &flat(pa), &flat(pb), chunk, true),
                        want,
                        "{op:?} cutoff {cutoff} chunk {chunk}"
                    );
                }
                assert!(want.chunks(2).all(|p| p[0] <= p[1]), "lo <= hi");
                // the state after the first half resumes the second: both bounds carried
                let (a, b) = (flat(pa), flat(pb));
                let half = 2 * (pairs.len() / 2);
                let mut first = PairStream::new(m, true);
                let run = |ps: &mut PairStream, a: &[i8], b: &[i8]| {
                    let mut out = Vec::new();
                    for (ca, cb) in a.chunks(62).zip(b.chunks(62)) {
                        let (xa, xb): (Vec<u16>, Vec<u16>) = (
                            ca.iter().map(|&c| u16::from(c as u8)).collect(),
                            cb.iter().map(|&c| u16::from(c as u8)).collect(),
                        );
                        let mut o = vec![0i16; ca.len()];
                        ps.lane_a(&xa);
                        let n = ps.lane_b(&xb, &mut o);
                        out.extend_from_slice(&o[..n]);
                    }
                    out
                };
                let head = run(&mut first, &a[..half], &b[..half]);
                let mut rest = PairStream::resume(m, true, first.filter_state());
                let tail = run(&mut rest, &a[half..], &b[half..]);
                assert_eq!([head, tail].concat(), want, "{op:?} cutoff {cutoff} resumed");
            }
        }
    }

    /// A Sample record keeps the one state per sample (the filter of `lpf_step` over the lane, as
    /// before).
    #[test]
    fn lpf_sample_record_is_one_state_per_sample() {
        let x: Vec<i8> = (0..500).map(|i| ((i * 37 % 201) - 100) as i8).collect();
        for cutoff in 0..CUTOFF_SHIFTS.len() as u8 {
            let m = lpf_math(Op::Lpf1, cutoff);
            let mut acc = None;
            let want: Vec<i16> = x
                .iter()
                .map(|&v| lpf_step(&mut acc, i32::from(v) - m.pos[0], u32::from(m.shift)) as i16)
                .collect();
            for chunk in [1, 7, 64] {
                assert_eq!(run_lpf(m, &x, &x, chunk, false), want, "cutoff {cutoff} chunk {chunk}");
            }
            let mut ps = PairStream::new(m, false);
            let pops: Vec<u16> = x.iter().map(|&c| u16::from(c as u8)).collect();
            ps.lane_a(&pops[..64]);
            ps.lane_b(&pops[..64], &mut [0i16; 64]);
            assert_eq!(
                ps.filter_state(),
                [acc_after(&x[..64], m), None],
                "the Sample state is bound 0 only"
            );
        }
    }

    /// The header's state size: two `Option<i32>` (16 B).
    #[test]
    fn lpf_state_size() {
        assert_eq!(core::mem::size_of::<LpfState>(), 16);
    }

    fn acc_after(x: &[i8], m: Math) -> Option<i32> {
        let mut acc = None;
        for &v in x {
            lpf_step(&mut acc, i32::from(v) - m.pos[0], u32::from(m.shift));
        }
        acc
    }

    #[test]
    fn lpf_constant_input_passes_unchanged_and_step_follows_the_iir() {
        for (cutoff, &k) in CUTOFF_SHIFTS.iter().enumerate() {
            let m = lpf_math(Op::Lpf1, cutoff as u8);
            let dc = vec![57i8; 300];
            assert!(run_lpf(m, &dc, &dc, 64, false).iter().all(|&v| v == 57), "DC k {k}");
            // step 0 -> 100 at sample 10: within 1 code of the f64 first-order response
            let x: Vec<i8> = (0..600).map(|i| if i < 10 { 0 } else { 100 }).collect();
            let y = run_lpf(m, &x, &x, 64, false);
            let r =
                lpf_reference(&x.iter().map(|&v| i32::from(v)).collect::<Vec<_>>(), u32::from(k));
            // the reference starts primed at x[0] = 0 too, but steps its first sample: compare
            // after the step only
            for i in 10..600 {
                assert!(
                    (f64::from(y[i]) - r[i]).abs() <= 1.6,
                    "k {k} i {i}: {} vs {:.2}",
                    y[i],
                    r[i]
                );
            }
            assert!(y.windows(2).all(|w| w[1] >= w[0]), "monotonic, no overshoot (k {k})");
            assert!(*y.last().unwrap() >= 99, "settles (k {k})");
        }
    }

    #[test]
    #[expect(
        clippy::approx_constant,
        reason = "the literal is the documented value of this table / tolerance, not the mathematical constant; the constant of std is not stable or would change the compared value"
    )]
    fn lpf_cutoff_options_are_the_minus_3_db_points() {
        // (option, fs / fc) as labelled
        for (cutoff, ratio) in [22.0f64, 47.0, 97.0, 198.0, 399.0].into_iter().enumerate() {
            let n = 3000usize;
            let x: Vec<i8> = (0..n)
                .map(|i| {
                    (100.0 * (2.0 * core::f64::consts::PI * i as f64 / ratio).sin()).round() as i8
                })
                .collect();
            let y = run_lpf(lpf_math(Op::Lpf1, cutoff as u8), &x, &x, 64, false);
            let peak =
                f64::from(y[n - 2 * ratio as usize..].iter().map(|&v| v.abs()).max().unwrap());
            let gain = peak / 100.0;
            assert!((gain - 0.7071).abs() < 0.05, "option {cutoff} Fs/{ratio}: gain {gain:.3}");
        }
    }

    #[test]
    fn lpf_attenuates_a_high_frequency_and_keeps_a_low_one() {
        let m = lpf_math(Op::Lpf1, 2); // Fs/97
        let tone = |ratio: f64| -> Vec<i8> {
            (0..2000)
                .map(|i| {
                    (100.0 * (2.0 * core::f64::consts::PI * f64::from(i) / ratio).sin()).round()
                        as i8
                })
                .collect()
        };
        let hi = run_lpf(m, &tone(8.0), &tone(8.0), 64, false);
        assert!(hi[1000..].iter().all(|&v| v.abs() <= 12), "Fs/8 is cut");
        let lo = run_lpf(m, &tone(1000.0), &tone(1000.0), 64, false);
        assert!(lo[1000..].iter().map(|&v| v.abs()).max().unwrap() >= 95, "Fs/1000 passes");
    }

    #[test]
    fn lpf_is_chunk_invariant_and_picks_its_own_lane() {
        let a: Vec<i8> = (0..257).map(|i| ((i * 37) % 200 - 100) as i8).collect();
        let b: Vec<i8> = (0..257).map(|i| ((i * 11) % 150 - 70) as i8).collect();
        for op in [Op::Lpf1, Op::Lpf2] {
            let m = Math::new(op, lane(5, 1_000_000), lane(-9, 2_000_000)).with_cutoff(1);
            let whole = run_lpf(m, &a, &b, 64, false);
            for chunk in [1, 7, 33, 64] {
                assert_eq!(run_lpf(m, &a, &b, chunk, false), whole, "{op:?} chunk {chunk}");
            }
            // the other lane does not matter
            let other: Vec<i8> = vec![3; 257];
            let (a2, b2) = if op == Op::Lpf1 { (&a, &other) } else { (&other, &b) };
            assert_eq!(run_lpf(m, a2, b2, 64, false), whole, "{op:?} ignores the other lane");
        }
        // ground-referenced: DC at the channel position is 0
        let m = Math::new(Op::Lpf2, lane(5, 1_000_000), lane(-9, 2_000_000));
        assert!(run_lpf(m, &a, &vec![-9; 257], 64, false).iter().all(|&v| v == 0));
    }

    /// Every display read of the Math LPF fits the u16 window length unsaturated (the drawn span +
    /// its lead), a ZIP window of a Sample record reads PASS, a Peak-detect one keeps its ZIP read;
    /// the largest read and the 200 us/div 4K read (pops per lane and frame) are printed
    /// (`--nocapture`).
    #[test]
    fn lpf_display_reads_fit_the_window_length() {
        use crate::acq::{Acq, AcqMode, Depth};
        use crate::window::{Mode, Window, take_window};
        let mut most = (0u16, Tb::Ns5, Depth::K4);
        for tb in Tb::ALL {
            for depth in Depth::ALL {
                for mode in [AcqMode::Sample, AcqMode::Peak] {
                    for ch_on in [[true, true], [true, false]] {
                        let acq = Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                        let win = Window::of(&acq);
                        let m = lpf_math(Op::Lpf1, 4);
                        let (read, lead) = display_read(&m, &win, &acq);
                        let base = take_window(&win);
                        match win.mode {
                            Mode::Zip(_) if acq.derive().peak_active() => {
                                assert_eq!((read, lead), (win, 0), "{acq:?}");
                            }
                            Mode::Zip(_) => {
                                assert_eq!(read.mode, Mode::Pass, "{acq:?}");
                                assert_eq!(
                                    u32::from(read.win_len),
                                    win.span() + u32::from(lead),
                                    "{acq:?}: unsaturated"
                                );
                            }
                            _ => assert_eq!(read.win_len, base.win_len + lead, "{acq:?}"),
                        }
                        assert_eq!(
                            read.first() + i32::from(lead),
                            if matches!(win.mode, Mode::Zip(_)) {
                                win.first()
                            } else {
                                base.first()
                            }
                        );
                        assert!(lead <= 4 << 6 && read.first() >= 0.min(base.first()), "{acq:?}");
                        // the pre-roll is all the samples before the window up to 4 << shift (a
                        // display_read that returned lead 0 would draw the start transient)
                        if !matches!(win.mode, Mode::Zip(_)) || !acq.derive().peak_active() {
                            let first = if matches!(win.mode, Mode::Zip(_)) {
                                win.first()
                            } else {
                                base.first()
                            };
                            let want = (4u32 << m.shift).min(first.max(0) as u32);
                            assert_eq!(u32::from(lead), want, "{acq:?}: lead");
                        }
                        if read.win_len > most.0 {
                            most = (read.win_len, tb, depth);
                        }
                        if tb == Tb::Us200
                            && depth == Depth::K4
                            && mode == AcqMode::Sample
                            && ch_on == [true, true]
                        {
                            std::println!(
                                "200 us/div 4K: {win:?} -> read {read:?} lead {lead}: {} pops per lane",
                                read.win_len
                            );
                        }
                    }
                }
            }
        }
        std::println!(
            "largest read: {} pops per lane (tb {:?} = {} ns/div, {:?})",
            most.0,
            most.1,
            most.1.ns(),
            most.2
        );
    }

    #[test]
    fn lpf_unit_is_the_filtered_channels_vdiv() {
        assert_eq!(lpf_math(Op::Lpf1, 0).unit(), Unit::Uv(1_000_000));
        assert_eq!(lpf_math(Op::Lpf2, 0).unit(), Unit::Uv(2_000_000));
    }

    #[test]
    fn lpf_pops_path_equals_the_code_path() {
        let a: Vec<i8> = (0..130).map(|i| ((i * 29) % 240 - 120) as i8).collect();
        for op in [Op::Lpf1, Op::Lpf2] {
            let m = Math::new(op, lane(2, 1_000_000), lane(-4, 1_000_000)).with_cutoff(3);
            let want = run_lpf(m, &a, &a, 64, false);
            let mut ps = PairStream::new(m, false);
            let mut got = Vec::new();
            for c in a.chunks(64) {
                let p: Vec<u16> = c.iter().map(|&v| u16::from(v as u8)).collect();
                ps.lane_a(&p);
                let mut q = p.clone();
                let n = ps.lane_b_pops(&mut q);
                got.extend(q[..n].iter().map(|&v| i16::from(v as i16 as i8)));
            }
            let clip: Vec<i16> = want.iter().map(|&v| i16::from(span_code(v))).collect();
            assert_eq!(got, clip, "{op:?}");
        }
    }

    #[test]
    fn math_pack_and_options() {
        assert_eq!(pack(0, 3), 0, "Off carries no cutoff");
        assert_eq!(pack(2, 3), 2, "A-B carries no cutoff");
        assert_eq!(pack(4, 3), 4 | 3 << 4);
        assert_eq!(op_of(pack(5, 4)), Some(Op::Lpf2));
        assert_eq!(MATH_OPTIONS.len(), 6);
        assert_eq!(CUTOFF_OPTIONS.len(), CUTOFF_SHIFTS.len());
    }

    /// `OpChoice::of` reads back what `pack` packed, for every option and cutoff.
    #[test]
    fn op_choice_round_trip() {
        let ops =
            [None, Some(Op::Add), Some(Op::Sub), Some(Op::Mul), Some(Op::Lpf1), Some(Op::Lpf2)];
        for (option, op) in ops.into_iter().enumerate() {
            for cutoff in 0..CUTOFF_OPTIONS.len() as u8 {
                let kept = if matches!(op, Some(Op::Lpf1 | Op::Lpf2)) { cutoff } else { 0 };
                let want = op.map(|op| OpChoice { op, cutoff: kept });
                assert_eq!(OpChoice::of(pack(option as u8, cutoff)), want);
            }
        }
    }
}
