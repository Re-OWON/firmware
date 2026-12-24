//! Self-calibration ("Automatic Correction" in the menu): measures, with idle inputs, the
//! correction of the offset DAC that puts 0 V on the GND marker (`Correction`), per channel and
//! range. The master record (`fe::Cal`) is only read.
//!
//! Each of the `POINTS` of a range is applied, settles, and moves its cell by the error of the mean
//! until it is within the tolerance; a run that fails leaves the previous correction in force.
//! Last, each channel alone is swept over `HALF_SPOTS` positions: the gain and the trim that make
//! both ADC halves, which then sample the same input, read the same (`Correction::halves`).

use crate::acq::Sweep;
use crate::fe::{Cal, Channel, Coupling, HalfMatch, POS_SPAN, RANGE_MAX, RANGE_MIN, RANGES};
use crate::num::div_round;
use crate::start::Setup;

/// Correction in offset DAC codes. Indexing (`c[ch][range][end]`) reaches the ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Correction {
    /// [channel][range][0 = dac_lo end (pos -POS_SPAN), 1 = dac_hi end (pos +POS_SPAN)], measured with the 20 MHz
    /// limit off.
    pub ends: [[[i16; 2]; 16]; 2],
    /// [channel][range]: added to both ends while that channel's 20 MHz limit is on (measured at
    /// BW_POINT).
    /// HYPOTHESIS: the limit shifts both ends of a range alike; readings at both ends with the
    /// limit on prove it.
    pub bw_on: [[i16; 16]; 2],
    /// [channel]: the match of the other ADC half while that channel is on alone.
    /// HYPOTHESIS: one match serves every range, the difference arises behind the PGA; a sweep on a
    /// second range proves it. The time difference of the halves is not corrected.
    pub halves: [HalfMatch; 2],
    /// [channel][range - RANGE_MIN]: added at pos 0, falling to 0 at both ends (`fe::Cal::mid`),
    /// measured at MID_POINT.
    /// i8 (RAM: three static copies): 127 DAC codes are 4 trace codes on the longest span; a larger
    /// one is a fault.
    /// HYPOTHESIS: the centre's deviation from the line through both ends falls linearly to them;
    /// readings between the three points prove it.
    pub mid: [[i8; RANGES]; 2],
}
pub const ZERO: Correction = Correction {
    ends: [[[0; 2]; 16]; 2],
    bw_on: [[0; 16]; 2],
    halves: [HalfMatch::NOT_MEASURED; 2],
    mid: [[0; RANGES]; 2],
};

/// Revision of the arithmetic a stored correction was measured with: how `corrected` and `fe::front_end` turn the cells
/// into register words, and how a point is judged. Raised with every change that moves the trace of a stored
/// correction; a record of another revision asks for a new Self-cal (settings::selfcal_check). 0 = a record without the
/// field. 1 = nearest DAC code, centre cell; the halves from two points. 2 = the halves from the weighted sweep.
pub const ARITH_REV: u16 = 2;

/// Self-cal points per range in run order: 0 = dac_lo end, 1 = dac_hi end, MID_POINT = the centre (20 MHz limit off),
/// BW_POINT = the bw_on cell.
pub const POINTS: u8 = 4;
/// The sweep of the ADC halves (`SelfCal::sweep`): SWEEP_POINTS positions from SWEEP_FIRST px in steps of SWEEP_STEP px
/// (-70 to +70 px, the trace's height; HALF_TRIG_CODE keeps the trigger level at one code whatever the position).
pub const SWEEP_POINTS: u8 = 29;
const SWEEP_FIRST: i32 = -70;
const SWEEP_STEP: i32 = 5;

/// iter[1] of a sweep: the record with the probe words is due, or the one with the sum words (0 = no sweep).
const SWEEP_DIFF: u8 = 1;
const SWEEP_SUM: u8 = 2;

const SWEEP_FAILS: [Fail; 5] =
    [Fail::NoData, Fail::Signal, Fail::Clipped, Fail::Range, Fail::NoConverge];

/// The trace position (pixels) of sweep position `idx`.
pub fn sweep_pos(idx: u8) -> i32 {
    SWEEP_FIRST + SWEEP_STEP * i32::from(idx)
}

/// Steps of the ADC halves after the last range, as points POINTS..: CH1 alone, then CH2 alone, HALF_SPOTS positions each.
pub const HALF_POINTS: u8 = 2;
/// Positions of a halves step: those of the sweep from HALF_FIRST_IDX (-60 px) to +60 px. A sine of 62 pad codes does not
/// reach the outer ones, their weight is 0.
pub const HALF_SPOTS: u8 = 25;
const HALF_FIRST_IDX: u8 = 2;
/// Weight (Q15 format) of the position |pos| = 5 px x index: the part of its period a sine of 62
/// pad codes spends within half a step of that level, (asin((x + h/2) / 62) - asin((x - h/2) / 62))
/// / pi with x, h = the position and the step in pad codes at the gain word 957 (the channels'
/// words differ from it by under 1 %). A test recomputes the table.
const HALF_WEIGHTS: [i16; HALF_SPOTS as usize / 2 + 1] =
    [900, 904, 914, 932, 959, 998, 1053, 1131, 1247, 1435, 1803, 3266, 1291];
const RANGE_STEPS: u16 = (RANGE_MAX - RANGE_MIN + 1) as u16 * POINTS as u16;
/// Steps of one Self-cal run (ranges RANGE_MIN..=RANGE_MAX x POINTS, then the positions of the ADC halves): the `N` of the `SCAL?`
/// `prog=n/N` cell.
pub const PROGRESS_TOTAL: u16 = RANGE_STEPS + (HALF_POINTS * HALF_SPOTS) as u16;
/// Cell numbers of a Correction (`Correction::cell`, the console's `end`): 0 = dac_lo end, 1 = dac_hi end, BW_CELL =
/// bw_on, HALF_CELL = the ADC halves (the first two of its 16 values are the gain and the trim), MID_CELL = the centre.
/// Not the run order of the points: the numbers go over the wire to the host tools, so the older ones stay.
pub const BW_CELL: u8 = 2;
pub const HALF_CELL: u8 = 3;
pub const MID_CELL: u8 = 4;
const CELLS: u8 = 5;
/// Range of the halves steps: the one the difference of the halves was recorded at; its attenuator relay is as in the last
/// range (no relay settle).
pub const HALF_RANGE: u8 = 10;
/// Timebase of the halves steps: 1 us/div, one channel = 250 MSa/s, both halves alternate in the record.
const HALF_TB: u8 = 7;
/// Trigger level (code) of the halves steps: above both alternating levels, so the records are forced ones.
const HALF_TRIG_CODE: i32 = 100;
/// Largest accepted mismatch of the halves: gain (1/16384) and trim (codes). More is a fault, not a mismatch.
pub(crate) const HALF_GAIN_MAX: i64 = HalfMatch::ONE as i64 / 10;
/// (`SCAL TRIM` applies the same limit to a probe's reading.)
pub const HALF_TRIM_MAX: i64 = 16;
/// The point of the centre cell: measured at pos 0 with the 20 MHz limit off.
pub const MID_POINT: u8 = 2;
/// The point of the 20 MHz limit cell: measured at pos 0 with the limit on, after the centre cell, so none of the
/// centre's deviation gets into it (it would move both ends).
pub const BW_POINT: u8 = 3;

/// The cell a point sets.
pub fn point_cell(point: u8) -> u8 {
    match point {
        POINTS.. => HALF_CELL,
        MID_POINT => MID_CELL,
        BW_POINT => BW_CELL,
        end => end,
    }
}

fn sat32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The trace position (pixels) a point of a range is measured at (the halves steps: `SelfCal::half_pos`).
fn point_pos(point: u8) -> i32 {
    match point {
        0 => -POS_SPAN,
        1 => POS_SPAN,
        _ => 0,
    }
}

/// The acquisition the ADC halves are measured with: channel `c` alone at `range` and trace position `pos`, 20 MHz limit
/// off, records forced by the Auto timeout (no level reaches HALF_TRIG_CODE).
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
pub(crate) fn half_setup(c: usize, range: u8, pos: i32) -> Setup {
    let mut s = Setup::default();
    s.ch = [Channel { on: true, coupling: Coupling::Dc, range, pos, invert: false }; 2];
    s.ch[1 - c].on = false;
    s.bw_limit = [false; 2];
    s.sweep = Sweep::Auto;
    s.h_pos_ps = 0;
    s.trig_source = c as u8;
    s.trig_level_px = HALF_TRIG_CODE - pos;
    s.tb = HALF_TB;
    s
}

impl core::ops::Index<usize> for Correction {
    type Output = [[i16; 2]; 16];
    fn index(&self, ch: usize) -> &Self::Output {
        &self.ends[ch]
    }
}

impl core::ops::IndexMut<usize> for Correction {
    fn index_mut(&mut self, ch: usize) -> &mut Self::Output {
        &mut self.ends[ch]
    }
}

impl Correction {
    /// One cell by its number: 0 / 1 = that end, BW_CELL = the 20 MHz limit, HALF_CELL = the match of the ADC halves
    /// (`range` 0 = gain, 1 = trim, else 0), MID_CELL = the centre (0 outside RANGE_MIN..=RANGE_MAX).
    pub fn cell(&self, ch: usize, range: usize, cell: u8) -> i16 {
        match (cell, range) {
            (0 | 1, _) => self.ends[ch][range][cell as usize],
            (BW_CELL, _) => self.bw_on[ch][range],
            (HALF_CELL, 0) => self.halves[ch].gain,
            (HALF_CELL, 1) => self.halves[ch].trim,
            (MID_CELL, _) => self.mid[ch]
                .get(range.wrapping_sub(RANGE_MIN as usize))
                .map_or(0, |&v| i16::from(v)),
            _ => 0,
        }
    }

    /// Sets an end, BW_CELL or MID_CELL of a range RANGE_MIN..=RANGE_MAX (`code` within `cell_limit`).
    fn set_cell(&mut self, ch: usize, range: usize, cell: u8, code: i16) {
        match cell {
            0 | 1 => self.ends[ch][range][cell as usize] = code,
            MID_CELL => self.mid[ch][range - RANGE_MIN as usize] = code as i8,
            _ => self.bw_on[ch][range] = code,
        }
    }

    /// DAC codes added at end `end` of channel `ch`, range `range`, with that channel's 20 MHz limit `bw_limit`.
    pub fn applied(&self, ch: usize, range: usize, end: usize, bw_limit: bool) -> i32 {
        i32::from(self.ends[ch][range][end])
            + if bw_limit { i32::from(self.bw_on[ch][range]) } else { 0 }
    }
}

/// Converged when the mean is this close to the GND marker (milli-codes) or within half a DAC step, plus TOL_MARGIN_MC.
pub const TOL_MC: i64 = 300;
/// Margin on top of max(TOL_MC, half step) for the residual noise of the averaged mean.
pub const TOL_MARGIN_MC: i64 = 150;

/// Converged band (milli-codes) of an end point whose master DAC span is `span` (DAC codes over 2 POS_SPAN pixels).
pub fn tolerance_mc(span: i64) -> i64 {
    TOL_MC.max(half_step_mc(span)) + TOL_MARGIN_MC
}

/// Half a DAC step in milli-codes.
fn half_step_mc(span: i64) -> i64 {
    i64::from(POS_SPAN) * 1000 / span.abs()
}

/// The centre points (MID_POINT, BW_POINT) leave a first reading as it is only within this distance of their target (or
/// half a DAC step, where the next code is no closer): the noise margin of the averaged mean. Later readings of the
/// centre cell end at `tolerance_mc` as at the ends; those of the bw_on cell do not, its target is already off the marker.
const CENTRE_TOL_MC: i64 = TOL_MARGIN_MC;

/// The mean (milli-codes) the bw_on cell aims at, from what the limit-off points of that range are left with (`left`:
/// dac_lo end, dac_hi end, centre). With the limit on, all three move by the same amount; the reading at the centre that
/// puts the largest and the smallest of them equally far from their markers is the centre's own minus the middle of the
/// three. Limited so that a reading within half a DAC step of it is within `tolerance_mc` at the centre (the default
/// position) in any case.
fn bw_target_mc(left: [i16; 3], span: i64) -> i64 {
    let [lo, hi, centre] = left.map(i64::from);
    let middle = (lo.min(hi).min(centre) + lo.max(hi).max(centre)) / 2;
    let limit = tolerance_mc(span) - CENTRE_TOL_MC.max(half_step_mc(span));
    (centre - middle).clamp(-limit, limit)
}

// One DAC code can move the averaged mean by more than twice the tolerance (+0.40 / -0.35 code
// between two adjacent codes at CH2 range 4; 1.24 px for one code, 0.53 nominal, at CH2 range 9 end
// point 1), so a bracket of adjacent codes ends whatever its error (SelfCal::channel).
// HYPOTHESIS: an uneven DAC step (0.64-1.77x nominal over codes -4..+4 of CH1 range 9 end point 1);
// a plateau over those codes shows it wrong. The bracket search is the same under either cause.

/// Analog settle time (ms) after the attenuator relay switched (fe::RANGE_BITS atten, register
/// 0x2A), before the step's records count. The level drifts by -15..-20 mV (about 1.2 px at 20
/// mV/px) for ~2.5 s after the switch; a shorter wait judges the drifting level. Over every other
/// step change (offset DAC end swings, PGA gain) the level drifts <= 0.25 px across the whole step.
/// 3 s = the ~2.5 s plus margin (a rough exponential fit, tau ~0.8 s, leaves < 0.1 px).
/// HYPOTHESIS: the drift is relay thermal EMF or the attenuator divider recharging; a drift that
/// stays with the relay unswitched shows it wrong. The divider's compensation network recharges.
pub const RELAY_SETTLE_MS: u32 = 3000;
/// Measure updates averaged per step (all taken after `settle_ms`).
pub const AVG_UPDATES: u8 = 8;
/// Iterations per channel and end point before the run fails.
pub const MAX_ITER: u8 = 5;
/// Steps kept for the console readout (SCAL?).
pub const TRACE_LEN: usize = 8;
/// Largest accepted correction in trace codes (pixels) at its end point: half a division. A larger one = a DC level on
/// the input (absorbed otherwise: Fail::Signal tests p2p only) or a fault, never a calibration drift.
/// Seen on the device: range 4 -22 / range 5 -12 codes = a DC level ON THE INPUT (AC coupling -> ~0 codes, both
/// channels equal) = the generator (off) on the test wire loop, not a front-end offset -> Fail::Range there is correct.
pub const CORR_MAX_CODES: i64 = crate::fe::PX_PER_DIV as i64 / 2;
/// Trigger level distance from the trace during a step (pixels; 1.6 div).
const TRIG_AWAY_PX: i32 = 40;

/// The master calibration with a correction applied for the 20 MHz limit state `bw_limit` per channel (Setup::bw_limit;
/// saturating at the DAC word limits).
pub fn corrected(master: &Cal, c: &Correction, bw_limit: [bool; 2]) -> Cal {
    let mut cal = master.clone();
    cal.halves = c.halves;
    cal.mid = c.mid;
    for ch in 0..2 {
        for r in 0..16 {
            cal.dac_lo[ch][r] = (i32::from(cal.dac_lo[ch][r]) + c.applied(ch, r, 0, bw_limit[ch]))
                .clamp(0, 0xFFFF) as u16;
            cal.dac_hi[ch][r] = (i32::from(cal.dac_hi[ch][r]) + c.applied(ch, r, 1, bw_limit[ch]))
                .clamp(0, 0xFFFF) as u16;
        }
    }
    cal
}

/// Largest |correction| (DAC codes) accepted at an end point whose master DAC span is `span`: CORR_MAX_CODES trace
/// codes (1 trace code = span / (2 POS_SPAN) DAC codes). The run fails with Fail::Range beyond it; the console
/// override (`with_cell`) refuses beyond it.
#[inline(always)]
pub fn corr_limit_codes(span: i64) -> i64 {
    CORR_MAX_CODES * span.abs() / (2 * i64::from(POS_SPAN))
}

/// `corr_limit_codes` of one cell: the centre cell also stays within its i8.
fn cell_limit(cell: u8, span: i64) -> i64 {
    let limit = corr_limit_codes(span);
    if cell == MID_CELL { limit.min(i64::from(i8::MAX)) } else { limit }
}

/// One cell of a Correction: channel 0..=1, range, `end` = the cell number: 0 = dac_lo (LO), 1 = dac_hi (HI), BW_CELL
/// (BW) or MID_CELL (MI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: u8,
    pub range: u8,
    pub end: u8,
}

/// Why `with_cell` refuses a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellRefusal {
    /// Channel above 1, HALF_CELL (measured only) or no cell number, or a range outside RANGE_MIN..=RANGE_MAX (Self-cal corrects only those).
    NoSuchCell,
    /// The master DAC span of that range is 0: no correction is legal there.
    NoSpan,
    /// |code| above the legal limit (`cell_limit`, DAC codes) of that cell.
    Code { limit: i16 },
}

/// `c` with one cell set to `code` (console `SCAL SET`; the mean per code at one end point).
/// The caller applies the result as the correction in force (RAM only); the stored correction is not an input and
/// stays as it is, so the override is lost at power-off and by any Self-cal run, `SCAL CLEAR` or reboot.
// Cold (console only): own section, out of the fast-flash hot patterns (fw/memory.x).
pub fn with_cell(
    master: &Cal,
    c: &Correction,
    cell: Cell,
    code: i16,
) -> Result<Correction, CellRefusal> {
    if cell.ch > 1
        || cell.end == HALF_CELL
        || cell.end >= CELLS
        || !(RANGE_MIN..=RANGE_MAX).contains(&cell.range)
    {
        return Err(CellRefusal::NoSuchCell);
    }
    let (ch, r) = (cell.ch as usize, cell.range as usize);
    let span = master.dac_span(ch, r);
    if span == 0 {
        return Err(CellRefusal::NoSpan);
    }
    let limit = cell_limit(cell.end, span);
    if i64::from(code).abs() > limit {
        return Err(CellRefusal::Code { limit: limit.min(i64::from(i16::MAX)) as i16 });
    }
    let mut out = *c;
    out.set_cell(ch, r, cell.end, code);
    Ok(out)
}

/// One cell (end 0 = LO, 1 = HI, BW_CELL = BW, MID_CELL = MI) of one channel over the 16 ranges, as console
/// `SCAL? <1|2> <LO|HI|BW|AD|MI>` reports it; HALF_CELL = AD: gain, trim of the ADC halves, then zeros.
pub fn end_codes(c: &Correction, ch: u8, end: u8) -> [i16; 16] {
    let ch = ch as usize % 2;
    core::array::from_fn(|r| c.cell(ch, r, end))
}

/// Measured state of one channel at the current step: the mean in milli-codes relative to screen centre
/// (meas_stream::LevelResult::mean_milli(0)), the other levels as for the autoset (`autoset::LevelSample`).
pub type Sample = crate::autoset::LevelSample;

impl Sample {
    pub fn of(u: &crate::measure::Update) -> Sample {
        let l = &u.levels;
        Sample { mean_milli_code: l.mean_milli(0), p2p: l.pkpk(), top: l.top, base: l.base }
    }
}

/// The measure updates of one step, averaged (the caller feeds only updates taken after `settle_ms`: the first
/// update after a restart still shows the old level). Worst case kept for the signal / rail checks.
#[derive(Clone, Copy, Debug)]
pub struct Acc {
    n: u8,
    sum: [i32; 2],
    p2p: [u8; 2],
    top: [i8; 2],
    base: [i8; 2],
    missing: [bool; 2],
}

impl Default for Acc {
    fn default() -> Self {
        Acc {
            n: 0,
            sum: [0; 2],
            p2p: [0; 2],
            top: [i8::MIN; 2],
            base: [i8::MAX; 2],
            missing: [false; 2],
        }
    }
}

impl Acc {
    pub fn push(&mut self, m: [Option<Sample>; 2]) {
        for (c, s) in m.iter().enumerate() {
            match s {
                None => self.missing[c] = true,
                Some(s) => {
                    self.sum[c] = self.sum[c].saturating_add(s.mean_milli_code);
                    self.p2p[c] = self.p2p[c].max(s.p2p);
                    self.top[c] = self.top[c].max(s.top);
                    self.base[c] = self.base[c].min(s.base);
                }
            }
        }
        self.n = self.n.saturating_add(1);
    }

    pub fn full(&self) -> bool {
        self.n >= AVG_UPDATES
    }

    /// The averaged samples (None: a channel had no result in one of the updates, or no update yet).
    pub fn result(&self) -> [Option<Sample>; 2] {
        [0, 1].map(|c| {
            (self.n > 0 && !self.missing[c]).then(|| Sample {
                mean_milli_code: div_round(i64::from(self.sum[c]), i64::from(self.n)) as i32,
                p2p: self.p2p[c],
                top: self.top[c],
                base: self.base[c],
            })
        })
    }
}

/// One step of a run (console SCAL?): both channels' means and corrections before / after the step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trace {
    pub range: u8,
    pub point: u8,
    /// Iterations per channel after the step.
    pub iter: [u8; 2],
    /// Averaged mean (milli-codes) per channel; i32::MIN = no result.
    pub mean_mc: [i32; 2],
    pub before: [i16; 2],
    pub after: [i16; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A channel had no measure result.
    NoData,
    /// A signal on an input (p2p above autoset::FLAT_CODES): the inputs must be idle.
    Signal,
    /// The level reached the ADC rails.
    Clipped,
    /// The correction left +-half of the range's DAC span.
    Range,
    /// Not within the tolerance after MAX_ITER iterations.
    NoConverge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "the value is returned by value once per self-cal step; a Box needs an allocator (no_std, none) and the large variant carries the Correction result itself"
)]
pub enum Progress {
    /// Apply `setup()` with `corrected(master, &current())`, let it settle, call `step` again.
    Again,
    Done(Correction),
    Failed(Fail, u8),
}

/// A probe run's measured values (`SelfCal::probe_step`), unlimited: the weighted mean of other - own (milli-codes at the
/// pads), the gain word from its slope (1/16384 of the own half, `HalfMatch::ONE`) and the trim (codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfReading {
    pub centre_mc: i32,
    pub gain: i32,
    pub trim: i32,
}

/// Running sums of a halves step over its positions, of the record mean D = (own - other) / 2 in milli-codes.
#[derive(Clone, Copy, Default)]
struct HalfSums {
    /// sum(weight x D)
    level: i64,
    /// sum(weight x pos x D), pos in pixels
    slope: i64,
}

impl HalfSums {
    fn add(&mut self, pos: i32, d_mc: i64) {
        let w = half_weight(pos) * d_mc;
        self.level += w;
        self.slope += w * i64::from(pos);
    }

    /// other = k own + b, weighted: b = the mean of other - own = -2 D, trim -b; k - 1 = sum(w x (other - own)) /
    /// sum(w x^2) with x = pos * 1024 / `g` pad codes (`g` = the own half's gain word); gain 1 / k. None: k not above 0.
    fn reading(&self, g: i64) -> Option<HalfReading> {
        let (mut norm, mut square) = (0, 0);
        for i in 0..HALF_SPOTS {
            let pos = sweep_pos(HALF_FIRST_IDX + i);
            norm += half_weight(pos);
            square += half_weight(pos) * i64::from(pos * pos);
        }
        let one = square * 1000 * 1024;
        let k = one - 2 * self.slope * g;
        if k <= 0 {
            return None;
        }
        Some(HalfReading {
            centre_mc: sat32(div_round(-2 * self.level, norm)),
            gain: sat32(div_round(i64::from(HalfMatch::ONE) * one, k)),
            trim: sat32(div_round(2 * self.level, norm * 1000)),
        })
    }
}

fn half_weight(pos: i32) -> i64 {
    i64::from(HALF_WEIGHTS[(pos.abs() / SWEEP_STEP) as usize])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Again,
    Done(HalfReading),
    Failed(Fail),
}

/// One position of a sweep (`SelfCal::sweep_step`): the mean of the even and of the odd samples of the record (the ADC
/// halves A and B, sample 0 = A in a forced record) in milli-codes of the pad level, before any gain or trim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SweepPoint {
    pub idx: u8,
    pub even_mc: i32,
    pub odd_mc: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepStep {
    Again,
    /// The position is measured (the sweep stands at the next one) ...
    Point(SweepPoint),
    /// ... or has no usable record: its index and why (the sweep goes on at the next one).
    Failed(u8, Fail),
}

/// One judged reading of a channel: its correction (DAC codes) and its error against the marker
/// (milli-codes). (SelfCal lives in main's frame: its size and alignment move main's stack offsets
/// and with them main's code size and the fast-flash margin of the stack-frame check. i64 kept: i32
/// / NonZero variants cost 900..1200 B more.)
#[derive(Clone, Copy, Debug)]
struct Reading {
    corr: i16,
    err_mc: i64,
}

/// What the steps work on, and what only that keeps. The layout sets the size of `main`'s frame:
/// `done` leaves room for the tag.
#[derive(Clone, Copy, Debug)]
enum Job {
    SelfCal {
        /// Channel finished at this end point (not re-judged by later steps of the other channel).
        done: [bool; 2],
        /// Per channel the deviation (milli-codes) this range's points 0..=MID_POINT were left with
        /// (`bw_target_mc`).
        left_mc: [[i16; 3]; 2],
    },
    /// A probe or sweep, which gives the correction in force its halves back (`probe_back`).
    Probe { halves_before: [HalfMatch; 2] },
}

#[derive(Clone, Copy, Debug)]
pub struct SelfCal {
    range: u8,
    point: u8,
    /// Iterations per channel (the failing channel is the one named).
    iter: [u8; 2],
    /// Last reading per channel at this end point with the mean below the marker (error < 0) ...
    below: [Option<Reading>; 2],
    /// ... and with the mean above it (error > 0): both set = the marker lies between their codes (bracket).
    above: [Option<Reading>; 2],
    job: Job,
    corr: Correction,
    trace: [Option<Trace>; TRACE_LEN],
    trace_next: u8,
}

impl Default for SelfCal {
    fn default() -> Self {
        Self::new()
    }
}

impl SelfCal {
    /// Starts from no correction (the result does not depend on an earlier run).
    pub fn new() -> SelfCal {
        SelfCal {
            range: RANGE_MIN,
            point: 0,
            iter: [0; 2],
            below: [None; 2],
            above: [None; 2],
            job: Job::SelfCal { done: [false; 2], left_mc: [[0; 3]; 2] },
            corr: ZERO,
            trace: [None; TRACE_LEN],
            trace_next: 0,
        }
    }

    /// The correction measured so far (apply it with `corrected` for the next step).
    pub fn current(&self) -> &Correction {
        &self.corr
    }

    /// The current step (range, point in run order, iterations per channel) for the console readout (SCAL?).
    pub fn position(&self) -> (u8, u8, [u8; 2]) {
        (self.range, self.point, self.iter)
    }

    /// The last TRACE_LEN steps, oldest first.
    pub fn trace(&self) -> impl Iterator<Item = &Trace> {
        let n = self.trace_next as usize;
        self.trace[n..].iter().chain(self.trace[..n].iter()).flatten()
    }

    /// Progress as (steps done, PROGRESS_TOTAL): the ranges x points passed of RANGE_MIN..=RANGE_MAX x POINTS.
    pub fn progress(&self) -> (u16, u16) {
        let total = PROGRESS_TOTAL;
        let done = if self.point < POINTS {
            u16::from(self.range - RANGE_MIN) * u16::from(POINTS) + u16::from(self.point)
        } else {
            RANGE_STEPS
                + u16::from(self.point - POINTS) * u16::from(HALF_SPOTS)
                + u16::from(self.half_spot())
        };
        (done, total)
    }

    /// Progress 0..=100 % (ranges x points done).
    pub fn percent(&self) -> u8 {
        let (done, total) = self.progress();
        (u32::from(done) * 100 / u32::from(total)) as u8
    }

    /// Time (ms) a step waits after applying `setup()`, by step kind. / - First step at an end
    //point (the setup changed: end point, range): the first fresh record of an edge-less /   input
    //comes only after the FPGA auto timeout, then the autoset settle updates: AUTO_TIMEOUT_MS + /
    //SETTLE_UPDATE_MS (650 ms; the records after the first are ready within the 400 ms of
    //`autoset::settle_ms`, /   so the old + 400 ms of `fresh_ms` waited ~300 ms too long). After an
    //attenuator relay switch the analog /   level settles first: RELAY_SETTLE_MS on top. / -
    //Iteration step (a correction moved the offset DAC, same setup otherwise): `autoset::settle_ms`
    //alone (400 /   ms, no AUTO_TIMEOUT_MS). No trigger edge can restart the FPGA auto timeout
    //there: the level sits /   TRIG_AWAY_PX = 40 px on the far side of the centre, 115 px from the
    //trace at +-POS_SPAN = 75 px (trigger /   hysteresis edge), and a correction moves the trace <=
    //CORR_MAX_CODES = 12.5 px, so the records /   keep coming at the running Auto cadence and the
    //first update after the DAC write is a fresh one. Waiting /   the Auto timeout on every
    //iteration step would cost 550 ms for nothing (evidence: a unit run, selfcal.log). / - Halves
    //steps: the first position of a channel changes channel and timebase = a first step. Every
    //later one moves /   the offset DAC by 5 px and nothing else (test
    //`only_the_offset_moves_between_halves_positions`): the trigger level /   stays at
    //HALF_TRIG_CODE, which no level reaches, so the forced records keep coming as in an iteration
    //step. /   Shown by a unit run of the sweep with that wait: one update of the record before
    //(sum words, mean = the level) /   among the 8 averaged ones would have moved the difference by
    //up to 17 codes; all are within 0 to -4 codes.
    pub fn settle_ms(&self) -> u32 {
        let records = crate::autoset::settle_ms(&self.setup());
        if !self.first_at_point() {
            return records;
        }
        let first = (crate::autoset::AUTO_TIMEOUT_MS + crate::autoset::SETTLE_UPDATE_MS) as u32;
        if self.relay_switched() { RELAY_SETTLE_MS + first } else { first }
    }

    /// The channels finished at this end point; a probe has no end point to work on.
    fn done(&self) -> [bool; 2] {
        match self.job {
            Job::SelfCal { done, .. } => done,
            Job::Probe { .. } => [true; 2],
        }
    }

    /// The first step at an end point (no correction applied there yet).
    fn first_at_point(&self) -> bool {
        if self.point >= POINTS {
            return self.iter[0] == 0 && self.iter[1] != SWEEP_SUM;
        }
        self.iter == [0, 0] && self.done() == [false; 2]
    }

    /// This step switches the attenuator relay (fe::RANGE_BITS atten, register 0x2A): the first step of end point 0
    /// of a range whose relay state differs from the range before (in the run 8 -> 9), and the first step of the
    /// run (RANGE_MIN: the user's setup before it, unknown here, may have had the relay on). Derived from the
    /// iteration state, no own field (SelfCal's layout sets main's frame, see Reading).
    fn relay_switched(&self) -> bool {
        let atten = |r: u8| crate::fe::RANGE_BITS[r as usize].atten;
        self.first_at_point()
            && self.point == 0
            && (self.range == RANGE_MIN || atten(self.range) != atten(self.range - 1))
    }

    /// The acquisition setup of the current step: the 20 MHz limit on at BW_POINT only (the ends and the centre are
    /// measured with it off, the boot default).
    pub fn setup(&self) -> Setup {
        let mut s = Setup::default();
        let pos = point_pos(self.point);
        s.ch = [Channel { on: true, coupling: Coupling::Dc, range: self.range, pos, invert: false };
            2];
        s.bw_limit = [self.point == BW_POINT; 2];
        s.sweep = Sweep::Auto;
        s.h_pos_ps = 0;
        // The trigger level 40 px off the converging trace (toward the centre; at pos 0, 40 px below it):
        // idle noise must not fire edges that restart the FPGA auto timeout (settle_ms assumes forced records after it).
        s.trig_level_px = if self.point == 0 { TRIG_AWAY_PX } else { -TRIG_AWAY_PX };
        if self.point >= POINTS {
            return half_setup(self.half_channel(), self.range, self.half_pos());
        }
        s
    }

    /// One step: `m` = both channels' results (averaged over AVG_UPDATES, see Acc) measured with
    /// `setup()` and the master corrected by `current()`. Own frame (stack frame limit of the flash
    /// toolchain's check).
    #[inline(never)]
    // Cold (Self-cal only, once per measurement update): own section, out of the fast-flash hot patterns (fw/memory.x).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    pub fn step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> Progress {
        if self.point >= POINTS {
            return self.half_step(master, m);
        }
        let (r, p) = (self.range as usize, point_cell(self.point));
        let before = [self.corr.cell(0, r, p), self.corr.cell(1, r, p)];
        let mut fail = None;
        for c in 0..2 {
            if let Err(f) = self.channel(master, c, m[c]) {
                fail = Some((f, c as u8));
                break;
            }
        }
        self.trace[self.trace_next as usize] = Some(Trace {
            range: self.range,
            point: self.point,
            iter: self.iter,
            mean_mc: m.map(|s| s.map_or(i32::MIN, |s| s.mean_milli_code)),
            before,
            after: [self.corr.cell(0, r, p), self.corr.cell(1, r, p)],
        });
        self.trace_next = ((self.trace_next as usize + 1) % TRACE_LEN) as u8;
        if let Some((f, c)) = fail {
            return Progress::Failed(f, c);
        }
        if self.done() != [true; 2] {
            return Progress::Again;
        }
        self.iter = [0; 2];
        if let Job::SelfCal { done, .. } = &mut self.job {
            *done = [false; 2];
        }
        self.below = [None; 2];
        self.above = [None; 2];
        if self.point + 1 < POINTS {
            self.point += 1;
        } else if self.range < RANGE_MAX {
            self.point = 0;
            self.range += 1;
        } else {
            self.range = HALF_RANGE;
            self.point = POINTS;
            self.corr.halves = [HalfMatch::PROBE; 2];
        }
        Progress::Again
    }

    /// The channel that is on alone in a halves step.
    fn half_channel(&self) -> usize {
        (self.point - POINTS) as usize
    }

    /// The position index of a halves step (Self-cal, probe: 0..HALF_SPOTS) or of a sweep (0..SWEEP_POINTS). It is kept in
    /// iter[0]; the sums of a halves step are kept in `below` and `above` (`half_sums`): no fields of their own (SelfCal's
    /// layout sets main's frame, see Reading). A new point starts with all of them clear.
    fn half_spot(&self) -> u8 {
        self.iter[0]
    }

    /// The trace position (pixels) of the current halves or sweep step.
    fn half_pos(&self) -> i32 {
        sweep_pos(self.half_spot() + if self.is_sweep() { 0 } else { HALF_FIRST_IDX })
    }

    fn half_sums(&self) -> HalfSums {
        let c = self.half_channel();
        let of = |r: Option<Reading>| r.map_or(0, |r| r.err_mc);
        HalfSums { level: of(self.below[c]), slope: of(self.above[c]) }
    }

    fn set_half_sums(&mut self, s: HalfSums) {
        let c = self.half_channel();
        self.below[c] = Some(Reading { corr: 0, err_mc: s.level });
        self.above[c] = Some(Reading { corr: 0, err_mc: s.slope });
    }

    /// A halves step: one position; after the channel's last one its match.
    fn half_step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> Progress {
        let c = self.half_channel();
        self.trace[self.trace_next as usize] = Some(Trace {
            range: self.range,
            point: self.point,
            iter: self.iter,
            mean_mc: m.map(|s| s.map_or(i32::MIN, |s| s.mean_milli_code)),
            before: [0; 2],
            after: [0; 2],
        });
        self.trace_next = ((self.trace_next as usize + 1) % TRACE_LEN) as u8;
        match self.half(master, c, m[c]) {
            Err(f) => return Progress::Failed(f, c as u8),
            Ok(Some(h)) => self.corr.halves[c] = h,
            Ok(None) => return Progress::Again,
        }
        if self.point + 1 == POINTS + HALF_POINTS {
            return Progress::Done(self.corr);
        }
        self.point += 1;
        self.iter = [0; 2];
        Progress::Again
    }

    /// `half_measure` within the limits of a match.
    fn half(
        &mut self,
        master: &Cal,
        c: usize,
        m: Option<Sample>,
    ) -> Result<Option<HalfMatch>, Fail> {
        let Some(h) = self.half_measure(master, c, m)? else {
            return Ok(None);
        };
        if (i64::from(h.gain) - i64::from(HalfMatch::ONE)).abs() > HALF_GAIN_MAX
            || i64::from(h.trim).abs() > HALF_TRIM_MAX
        {
            return Err(Fail::Range);
        }
        Ok(Some(HalfMatch { gain: h.gain as i16, trim: h.trim as i16 }))
    }

    /// One position of a halves step: None before the channel's last one, then its reading without the limits.
    fn half_measure(
        &mut self,
        master: &Cal,
        c: usize,
        m: Option<Sample>,
    ) -> Result<Option<HalfReading>, Fail> {
        let d_mc = self.sweep_read(master, c, m)?;
        let mut sums = self.half_sums();
        sums.add(self.half_pos(), d_mc);
        if self.half_spot() + 1 < HALF_SPOTS {
            self.set_half_sums(sums);
            self.iter[0] += 1;
            return Ok(None);
        }
        sums.reading(i64::from(master.gain[c][self.range as usize])).ok_or(Fail::Range).map(Some)
    }

    /// A probe run (console `SCAL HALF?`): the halves step of channel `ch` at `range` on the correction in force
    /// `corr` (its halves replaced by `HalfMatch::PROBE`, as in the run). `probe_step` ends it after the last position.
    pub fn probe(corr: &Correction, ch: u8, range: u8) -> SelfCal {
        let mut p = SelfCal::new();
        p.range = range;
        p.point = POINTS + ch;
        p.corr = *corr;
        p.corr.halves = [HalfMatch::PROBE; 2];
        p.job = Job::Probe { halves_before: corr.halves };
        p
    }

    /// A probe run (`probe`), not a Self-cal.
    pub fn is_probe(&self) -> bool {
        matches!(self.job, Job::Probe { .. })
    }

    /// A probe's channel (0-based).
    pub fn probe_channel(&self) -> u8 {
        self.half_channel() as u8
    }

    /// The correction in force before a probe: `current()` with the halves it had. None for a Self-cal.
    pub fn probe_back(&self) -> Option<Correction> {
        match self.job {
            Job::Probe { halves_before } => Some(Correction { halves: halves_before, ..self.corr }),
            Job::SelfCal { .. } => None,
        }
    }

    /// One step of a probe run (nothing is traced or stored): Again before the last position, the measured values
    /// after it, or the failure. Out-of-limit gain and trim are returned as measured.
    pub fn probe_step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> Probe {
        let c = self.half_channel();
        match self.half_measure(master, c, m[c]) {
            Err(f) => Probe::Failed(f),
            Ok(Some(h)) => Probe::Done(h),
            Ok(None) => Probe::Again,
        }
    }

    /// A sweep (console `SCAL HALF? <ch> <range> SWEEP`): channel `ch` alone at `range`, SWEEP_POINTS positions, nothing
    /// stored. A probe (`is_probe`) whose `iter` is its state: iter[0] = the position,
    /// iter[1] = 1 while the record with the probe words (`HalfMatch::PROBE`: own - other) is due, 2 while the one with
    /// the sum words (`HalfMatch::SUM`: own + other) is due. The first record's mean is kept in `below`.
    pub fn sweep(corr: &Correction, ch: u8, range: u8) -> SelfCal {
        let mut p = SelfCal::probe(corr, ch, range);
        p.iter = [0, SWEEP_DIFF];
        p
    }

    /// A sweep, not a `probe`.
    pub fn is_sweep(&self) -> bool {
        self.is_probe() && self.iter[1] != 0
    }

    /// One step of a sweep: Again after the first record of a position; after the second (or a failed record) the
    /// position's means or its failure, kept in the model until `sweep_take` (the sweep stands at the next position then:
    /// apply `setup()` with `corrected(master, &current())` after the take). A flat record has no more spread than the
    /// swing of the pad levels (2 x |pos| codes at the probe words) plus 2 x FLAT_CODES (the noise of both halves is in the record).
    pub fn sweep_step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> SweepStep {
        let (c, idx) = (self.half_channel(), self.iter[0]);
        let first = self.iter[1] == SWEEP_DIFF;
        let r = self.sweep_read(master, c, m[c]);
        match r {
            Err(f) => self.sweep_fail(f),
            Ok(mc) if first => {
                self.below[c] = Some(Reading { corr: 0, err_mc: mc });
                self.iter[1] = SWEEP_SUM;
                self.corr.halves = [HalfMatch::SUM; 2];
                SweepStep::Again
            }
            Ok(sum) => {
                let diff = self.below[c].map_or(0, |r| r.err_mc);
                // the means are D = (own - other) / 2 (probe words) and S = (own + other) / 2 (sum words)
                let (own, other) = (sat32(sum + diff), sat32(sum - diff));
                let (even_mc, odd_mc) = if c == 0 { (own, other) } else { (other, own) };
                self.sweep_keep(0, even_mc, odd_mc);
                SweepStep::Point(SweepPoint { idx, even_mc, odd_mc })
            }
        }
    }

    /// The position's result is kept: below = (position, even mean), above = (0 = measured, else the failure + 1, odd mean);
    /// the sweep stands at the next position, with the probe words.
    fn sweep_keep(&mut self, kind: i16, even: i32, odd: i32) {
        let (c, idx) = (self.half_channel(), self.iter[0]);
        self.iter = [idx + 1, SWEEP_DIFF];
        self.corr.halves = [HalfMatch::PROBE; 2];
        self.below[c] = Some(Reading { corr: i16::from(idx), err_mc: i64::from(even) });
        self.above[c] = Some(Reading { corr: kind, err_mc: i64::from(odd) });
    }

    /// The position fails with `f` (no usable record): kept like a result.
    pub fn sweep_fail(&mut self, f: Fail) -> SweepStep {
        let idx = self.iter[0];
        self.sweep_keep(SWEEP_FAILS.iter().position(|&x| x == f).unwrap_or(0) as i16 + 1, 0, 0);
        SweepStep::Failed(idx, f)
    }

    /// A sweep position is done and not yet taken.
    pub fn sweep_pending(&self) -> bool {
        self.above[self.half_channel()].is_some()
    }

    /// The finished position kept by `sweep_step` (None: none ready); the next one is then due.
    pub fn sweep_take(&mut self) -> Option<SweepStep> {
        let c = self.half_channel();
        let a = self.above[c].take()?; // below also holds the first record's mean while a position is measured
        let b = self.below[c].take()?;
        let idx = b.corr as u8;
        Some(match a.corr {
            0 => SweepStep::Point(SweepPoint {
                idx,
                even_mc: b.err_mc as i32,
                odd_mc: a.err_mc as i32,
            }),
            k => SweepStep::Failed(idx, SWEEP_FAILS[k as usize - 1]),
        })
    }

    /// The record's mean (milli-codes) of a halves or sweep step, or why it is no flat level.
    fn sweep_read(&self, master: &Cal, c: usize, m: Option<Sample>) -> Result<i64, Fail> {
        let s = m.ok_or(Fail::NoData)?;
        let g = i64::from(master.gain[c][self.range as usize]);
        if g == 0 {
            return Err(Fail::Range);
        }
        let swing_codes = 2 * i64::from(self.half_pos().abs()) * 1024 / g;
        if i64::from(s.p2p)
            > swing_codes + swing_codes / 10 + 2 * i64::from(crate::autoset::FLAT_CODES)
        {
            return Err(Fail::Signal);
        }
        if s.clipped() {
            return Err(Fail::Clipped);
        }
        Ok(i64::from(s.mean_milli_code))
    }

    /// Channel `c` is done at this point, its cell leaving the deviation `err_mc`.
    fn finish(&mut self, c: usize, err_mc: i64) {
        if let Job::SelfCal { done, left_mc } = &mut self.job {
            done[c] = true;
            if let Some(left) = left_mc[c].get_mut(self.point as usize) {
                *left = err_mc.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            }
        }
    }

    /// Judges channel `c` at the current end point: done, or its correction moved by the error.
    fn channel(&mut self, master: &Cal, c: usize, m: Option<Sample>) -> Result<(), Fail> {
        let (r, p) = (self.range as usize, point_cell(self.point));
        let s = m.ok_or(Fail::NoData)?;
        if !s.flat() {
            return Err(Fail::Signal);
        }
        if s.clipped() {
            return Err(Fail::Clipped);
        }
        let span = master.dac_span(c, r);
        if span == 0 {
            return Err(Fail::Range);
        }
        if self.done()[c] {
            return Ok(());
        }
        // Error vs the GND marker (BW_POINT: vs its target) in milli-codes; 1 code of trace = span / (2 POS_SPAN) DAC codes.
        let pos = i64::from(point_pos(self.point));
        let target = match self.job {
            Job::SelfCal { left_mc, .. } if self.point == BW_POINT => {
                bw_target_mc(left_mc[c], span)
            }
            _ => 0,
        };
        let err = i64::from(s.mean_milli_code) - pos * 1000 - target;
        let model_delta = div_round(-err * span, 2 * i64::from(POS_SPAN) * 1000);
        let cur = i64::from(self.corr.cell(c, r, p));
        let first_at_centre =
            self.point == MID_POINT && self.below[c].is_none() && self.above[c].is_none();
        let tolerance = if first_at_centre || self.point == BW_POINT {
            CENTRE_TOL_MC.max(half_step_mc(span))
        } else {
            tolerance_mc(span)
        };
        // within the tolerance, or no DAC code closer by the record's slope (nearer than half a DAC step).
        if err.abs() <= tolerance || model_delta == 0 {
            self.finish(c, err);
            return Ok(());
        }
        // Keep the reading on its side of the marker; a reading on the other side = bracket.
        let reading = Reading { corr: cur as i16, err_mc: err };
        let other_side = if err < 0 {
            self.below[c] = Some(reading);
            self.above[c]
        } else {
            self.above[c] = Some(reading);
            self.below[c]
        };
        let next = match other_side {
            // no bracket yet: the model step (the record's slope).
            None => cur + model_delta,
            Some(other) => {
                let (lo, hi) = (cur.min(i64::from(other.corr)), cur.max(i64::from(other.corr)));
                if hi - lo <= 1 {
                    // Adjacent codes (or one code read on both sides): terminal, the better of the
                    // two, accepted whatever its error. No code lies between them, so further steps
                    // cannot find a closer one and a Fail would reject a run whose code is already
                    // the closest (one code can move the mean by more than twice the tolerance, see
                    // the hypothesis under tolerance_mc). An unsettled reading that fakes a bracket
                    // is a settle defect, fixed at its cause, not here.
                    let best = if other.err_mc.abs() < err.abs() { other } else { reading };
                    self.corr.set_cell(c, r, p, best.corr);
                    self.finish(c, best.err_mc);
                    return Ok(());
                }
                // Where the line through the two ends crosses the marker (their measured slope, not the record's),
                // kept strictly inside the bracket. The errors have opposite signs: the fraction is within 0..1.
                // (Not the record's model step: off by the local slope it can land on or past an end; on the
                // monotone property board, 5000 runs, it needed up to 16 moves, bisection 6, this 5 = MAX_ITER.)
                let crossing =
                    cur + div_round((i64::from(other.corr) - cur) * err, err - other.err_mc);
                crossing.clamp(lo + 1, hi - 1)
            }
        };
        self.iter[c] += 1;
        if self.iter[c] > MAX_ITER {
            return Err(Fail::NoConverge);
        }
        if next.abs() > cell_limit(p, span) {
            return Err(Fail::Range);
        }
        self.corr.set_cell(c, r, p, next as i16);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fe::front_end;

    use crate::test_record::{TABLE, device_table};
    use recorded::recorded;

    /// The first step at an end point waits past the FPGA auto timeout (idle inputs = no edge) plus one update.
    #[test]
    fn settle_covers_auto_timeout() {
        let sc = SelfCal { point: 1, ..SelfCal::new() };
        assert_eq!(
            sc.settle_ms(),
            (crate::autoset::AUTO_TIMEOUT_MS + crate::autoset::SETTLE_UPDATE_MS) as u32
        );
        assert!(sc.settle_ms() > 537 + 8, "past 2^26 + 2^20 clocks at 125 MHz");
        // The level stays off the trace at both ends.
        assert_eq!(SelfCal::new().setup().trig_level_px, TRIG_AWAY_PX);
        // Self-cal measures Sample records (its own Setup, the user's Peak not taken over)
        assert!(
            !SelfCal::new().setup().mode.is_peak()
                && !sc.setup().mode.is_peak()
                && !sc.setup().acq().peak_active()
        );
    }

    /// On the board: after the relay switch to range 9 the idle level starts above its settled
    /// value and decays (scale: CH1 +1.15 px, CH2 +1.85 px still at +0.6 s). The settled error (-0.94 /
    /// -0.80 px, as the unit's r9 p0) must be corrected; judged on the drifting level (fresh_ms alone) the run accepted
    /// it uncorrected. With RELAY_SETTLE_MS every end point ends within the tolerance of its settled level.
    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn relay_transient_is_not_judged() {
        let master = Cal::parse(TABLE).unwrap();
        let mut b = Noisy::new(master.clone());
        b.bias_mc = [-940.0, -800.0];
        b.relay_mc = [2400.0, 3900.0];
        b.noise_mc = [60.0, 60.0];
        let (p, _) = b.run();
        let Progress::Done(c) = p else { panic!("{p:?}") };
        for r in RANGE_MIN..=RANGE_MAX {
            for pos in [-POS_SPAN, POS_SPAN] {
                let mut s = Setup::default();
                s.ch =
                    [Channel { on: true, coupling: Coupling::Dc, range: r, pos, invert: false }; 2];
                for (ch, m) in b.clean(&s, &c).iter().enumerate() {
                    let span = master.dac_span(ch, r as usize);
                    let err = m - f64::from(pos) * 1000.0;
                    let tol = tolerance_mc(span) as f64;
                    assert!(err.abs() <= tol, "r{r} pos {pos} ch{ch} settled err {err:.0}");
                }
            }
        }
    }

    /// A 0.6 px transient that decays within 300 ms after every correction step is not judged (the
    /// iteration wait of 400 ms is past it): same final codes as the board without it, on the relay board.
    #[test]
    fn step_transient_is_not_judged() {
        let master = Cal::parse(TABLE).unwrap();
        let board = |step_mc: [f64; 2]| {
            let mut b = Noisy::new(master.clone());
            b.bias_mc = [-940.0, -800.0];
            b.relay_mc = [2400.0, 3900.0];
            b.noise_mc = [60.0, 60.0];
            b.step_mc = step_mc;
            b
        };
        let (p0, _) = board([0.0; 2]).run();
        let (p1, _) = board([600.0, -600.0]).run();
        assert!(matches!(p0, Progress::Done(_)), "{p0:?}");
        assert_eq!(p0, p1, "final codes with the step transient");
    }

    /// The wait per step kind (first at an end point 650 ms, + RELAY_SETTLE_MS on a relay step;
    /// iteration steps the 400 ms of autoset::settle_ms).
    #[test]
    fn settle_ms_per_step_kind() {
        let at = |range: u8, point: u8, iter: [u8; 2]| {
            SelfCal { range, point, iter, ..SelfCal::new() }.settle_ms()
        };
        assert_eq!(at(4, 0, [0, 0]), 3650, "r4 p0 first (relay of the run's first step)");
        assert_eq!(at(4, 0, [1, 0]), 400, "r4 p0 iteration");
        assert_eq!(at(4, 1, [0, 0]), 650, "r4 p1 first");
        assert_eq!(at(9, 0, [0, 0]), 3650, "r9 p0 first (relay 0 -> 1)");
        assert_eq!(at(9, 0, [0, 1]), 400, "r9 p0 iteration");
        assert_eq!(at(10, 0, [0, 0]), 650, "r10 p0 first");
        // a done flag alone (the other channel still iterating at iter [0, 0]) is not a first step either
        let mut done = SelfCal { range: 9, ..SelfCal::new() };
        done.finish(0, 0);
        assert_eq!(done.settle_ms(), 400);
    }

    /// The relay settle wait: on the first step of the run and of range 9 end point 0 (relay 0 -> 1), on no other step.
    #[test]
    fn relay_switch_waits_for_the_analog_settle() {
        let fresh = |_: &SelfCal| {
            (crate::autoset::AUTO_TIMEOUT_MS + crate::autoset::SETTLE_UPDATE_MS) as u32
        };
        let waits = |sc: &SelfCal| sc.settle_ms() == RELAY_SETTLE_MS + fresh(sc);
        let relay_ranges: Vec<u8> = (RANGE_MIN..=RANGE_MAX)
            .filter(|&r| {
                r == RANGE_MIN
                    || crate::fe::RANGE_BITS[r as usize].atten
                        != crate::fe::RANGE_BITS[r as usize - 1].atten
            })
            .collect();
        assert_eq!(relay_ranges, [RANGE_MIN, 9], "relay switches inside the run");
        for range in RANGE_MIN..=RANGE_MAX {
            for point in 0..POINTS {
                let sc = SelfCal { range, point, ..SelfCal::new() };
                assert_eq!(
                    waits(&sc),
                    point == 0 && relay_ranges.contains(&range),
                    "r{range} p{point}"
                );
                if !waits(&sc) {
                    assert_eq!(sc.settle_ms(), fresh(&sc), "r{range} p{point}");
                }
            }
        }
        // Later steps at the same end point (the relay is already settled) wait the records only.
        let master = Cal::parse(TABLE).unwrap();
        let mut sc = SelfCal { range: 9, ..SelfCal::new() };
        assert_eq!(sc.step(&master, [flat(-75959), flat(-75000)]), Progress::Again);
        assert_eq!(sc.position(), (9, 0, [1, 0]));
        assert!(!waits(&sc));
    }

    /// A simulated front end: the ADC mean (milli-codes) for an offset DAC word = (dac - dac_true_gnd(pos)) / slope, the
    /// true word with its fraction, with an offset error of `err_dac` DAC codes per channel/end against the master record.
    struct Board {
        master: Cal,
        /// Offset error per channel at its two end points in trace codes (as a DC level on the input would add).
        err_codes: [[i32; 2]; 2],
        /// Level shift per channel and range in trace codes while that channel's 20 MHz limit is on (both ends).
        bw_shift: [[i32; 16]; 2],
        p2p: u8,
    }

    /// The halves steps on a board whose ADC halves are equal: the difference is 0.
    fn equal_halves(s: &Setup) -> Option<[Option<Sample>; 2]> {
        (s.ch[0].on != s.ch[1].on).then(|| {
            [0, 1].map(|c| {
                s.ch[c].on.then_some(Sample { mean_milli_code: 0, p2p: 2, top: 1, base: -1 })
            })
        })
    }

    const EQUAL: Correction =
        Correction { halves: [HalfMatch { gain: HalfMatch::ONE as i16, trim: 0 }; 2], ..ZERO };

    const NO_SHIFT: [[i32; 16]; 2] = [[0; 16]; 2];

    impl Board {
        fn measure(&self, s: &Setup, corr: &Correction) -> [Option<Sample>; 2] {
            if let Some(m) = equal_halves(s) {
                return m;
            }
            let cal = corrected(&self.master, corr, s.bw_limit);
            let fe = front_end(&cal, &s.ch);
            [0, 1].map(|c| {
                let r = s.ch[c].range as usize;
                let (lo, hi) =
                    (i64::from(self.master.dac_lo[c][r]), i64::from(self.master.dac_hi[c][r]));
                let span = hi - lo;
                // True DAC word that puts 0 V at the marker of `pos`: the master line shifted by the error (linear
                // between the two ends).
                let pos = i64::from(s.ch[c].pos);
                let (x, s2) = (pos + i64::from(POS_SPAN), 2 * i64::from(POS_SPAN));
                let shift = if s.bw_limit[c] { i64::from(self.bw_shift[c][r]) } else { 0 };
                let (e0, e1) = (
                    i64::from(self.err_codes[c][0]) + shift,
                    i64::from(self.err_codes[c][1]) + shift,
                );
                // The true word keeps its fraction (in 1 / s2^2 words): cut to whole words the limit's shift would differ
                // between the ends and the centre by up to 2 words, which no single bw_on cell can correct.
                let true_word = lo * s2 * s2 + x * span * s2 + (e0 * (s2 - x) + e1 * x) * span;
                let code_mc = pos * 1000
                    + div_round((i64::from(fe.offset[c]) * s2 * s2 - true_word) * 1000, span * s2);
                let code = (code_mc / 1000) as i8;
                Some(Sample {
                    mean_milli_code: code_mc as i32,
                    p2p: self.p2p,
                    top: code,
                    base: code,
                })
            })
        }
    }

    fn run(board: &Board) -> (Progress, u32) {
        let mut sc = SelfCal::new();
        let mut steps = 0;
        loop {
            steps += 1;
            let m = board.measure(&sc.setup(), sc.current());
            match sc.step(&board.master, m) {
                Progress::Again => {}
                p => return (p, steps),
            }
            assert!(steps < 1000);
        }
    }

    #[test]
    fn zero_error_needs_one_step_per_point() {
        let b = Board {
            master: Cal::parse(TABLE).unwrap(),
            err_codes: [[0; 2]; 2],
            bw_shift: NO_SHIFT,
            p2p: 2,
        };
        let (p, steps) = run(&b);
        assert_eq!(p, Progress::Done(EQUAL));
        assert_eq!(steps, u32::from(PROGRESS_TOTAL));
    }

    /// The `SCAL?` `prog=n/N` cell: 0/N at the start, never falling during a run, N = PROGRESS_TOTAL, percent from it.
    #[test]
    fn progress_rises_from_zero_to_the_total() {
        let b = Board {
            master: Cal::parse(TABLE).unwrap(),
            err_codes: [[8, -5], [-11, 3]],
            bw_shift: NO_SHIFT,
            p2p: 2,
        };
        let mut sc = SelfCal::new();
        assert_eq!(sc.progress(), (0, PROGRESS_TOTAL));
        assert_eq!(PROGRESS_TOTAL, 90);
        let (mut last, mut n) = (0, 0);
        loop {
            let m = b.measure(&sc.setup(), sc.current());
            let end = !matches!(sc.step(&b.master, m), Progress::Again);
            let (done, total) = sc.progress();
            assert_eq!(total, PROGRESS_TOTAL);
            assert!(done >= last && done <= total, "progress {done} after {last}");
            assert_eq!(u32::from(sc.percent()), u32::from(done) * 100 / u32::from(total));
            if done > last {
                n += 1;
            }
            last = done;
            if end {
                break;
            }
        }
        assert!(n >= 5, "progress moved only {n} times");
    }

    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn offset_error_is_corrected_on_every_range() {
        let master = Cal::parse(TABLE).unwrap();
        let b = Board {
            master: master.clone(),
            err_codes: [[8, -5], [-11, 3]],
            bw_shift: NO_SHIFT,
            p2p: 2,
        };
        let (p, steps) = run(&b);
        let Progress::Done(c) = p else { panic!("{p:?}") };
        assert!(
            steps <= u32::from(RANGE_MAX - RANGE_MIN + 1) * u32::from(POINTS) * 3,
            "steps {steps}"
        );
        // With the correction every range reads 0 V on its marker within the tolerance at pos -SPAN, 0, +SPAN.
        for r in RANGE_MIN..=RANGE_MAX {
            for pos in [-POS_SPAN, 0, POS_SPAN] {
                let mut s = Setup::default();
                s.ch =
                    [Channel { on: true, coupling: Coupling::Dc, range: r, pos, invert: false }; 2];
                for (c, m) in b.measure(&s, &c).iter().enumerate() {
                    let span = (master.dac_span(c, r as usize)).abs();
                    let tol = TOL_MC.max(2 * i64::from(POS_SPAN) * 1000 / span) + 1;
                    let err = i64::from(m.unwrap().mean_milli_code) - i64::from(pos) * 1000;
                    assert!(err.abs() <= tol, "range {r} pos {pos} ch {c} err {err}");
                }
            }
        }
    }

    use crate::half_gain::model::{Diff, other_of, record, sine_ratio, staircase};

    /// B - A on a straight line: B = `k` x A + `b` codes.
    fn line(k: f64, b: f64) -> Diff {
        core::array::from_fn(|i| (k - 1.0) * (i as f64 - 128.0) + b)
    }

    /// The jumps of the unit (1.2 codes at -32 and +30) on a line of slope 0.4 % and offset -2.1.
    fn stairs() -> Diff {
        staircase(0.004, -2.1)
    }

    fn idle_record(cal: &Cal, s: &Setup, d: &Diff, seed: &mut u64) -> ([f64; 2], Sample) {
        let (mean, u) = record(cal, s, d, |_| 0.0, seed);
        (mean, Sample::of(&u))
    }

    /// (gain error, offset error) of B against A on the trace with `corr` in force and channel `c` alone, as a sine of
    /// HALF_WEIGHTS' amplitude sees them.
    fn residual(
        master: &Cal,
        corr: &Correction,
        c: usize,
        invert: bool,
        d: &Diff,
        seed: &mut u64,
    ) -> (f64, f64) {
        let cal = corrected(master, corr, [false; 2]);
        let mut s = half_setup(c, HALF_RANGE, 0);
        // Five trace positions per weight: at one level the rounding after the gain is off by up to half a code.
        let mut sum = [0.0; 4]; // weight, weight x (B - A), weight x pos x (B - A), weight x pos x (A + B) / 2
        for pos in -62..=62i32 {
            s.ch[c] = Channel { pos, invert, ..s.ch[c] };
            let w = f64::from(HALF_WEIGHTS[(pos.unsigned_abs() as usize + 2) / 5]);
            let [a, b] = idle_record(&cal, &s, d, seed).0;
            for (sum, v) in sum.iter_mut().zip([
                1.0,
                b - a,
                f64::from(pos) * (b - a),
                f64::from(pos) * (a + b) / 2.0,
            ]) {
                *sum += w * v;
            }
        }
        (sum[2] / sum[3], sum[1] / sum[0])
    }

    /// The record's made-up gains are 768 / 640 at range 10 or like; the unit's are near 960 (levels end at 119 = 127 x gain).
    fn unit_like_master() -> Cal {
        let mut master = Cal::parse(TABLE).unwrap();
        master.gain = [[963; 16], [951; 16]];
        master
    }

    fn halves_run(master: &Cal, d: &Diff, seed: &mut u64) -> Progress {
        let mut sc = SelfCal { range: RANGE_MAX, point: BW_POINT, ..SelfCal::new() };
        assert_eq!(sc.step(master, [flat(0), flat(0)]), Progress::Again);
        for n in 0.. {
            let s = sc.setup();
            assert!(!sc.is_probe());
            assert_eq!(sc.progress().0, RANGE_STEPS + n);
            assert_eq!(s.ch[n as usize / 25].pos, -60 + 5 * (i32::from(n) % 25));
            assert_eq!(
                sc.settle_ms() > crate::autoset::settle_ms(&s),
                n % 25 == 0,
                "a channel's first position waits longer"
            );
            assert_eq!(
                (s.acq().regs().interleave, s.acq().regs().sample_div),
                (true, 1),
                "250 MSa/s"
            );
            let c = s.trig_source as usize;
            let mut m = [None; 2];
            m[c] = Some(idle_record(&corrected(master, sc.current(), s.bw_limit), &s, d, seed).1);
            match sc.step(master, m) {
                Progress::Again => {}
                p => return p,
            }
        }
        unreachable!()
    }

    fn halves_matched(c: usize, invert: bool) {
        let master = unit_like_master();
        let mut seed = 7;
        for d in [line(1.018, -1.7), line(0.985, 2.3), stairs()] {
            let (g, o) = residual(&master, &ZERO, c, invert, &d, &mut seed);
            assert!(g.abs() > 0.012 && o.abs() > 0.5, "before: gain {g} offset {o}");
            let Progress::Done(corr) = halves_run(&master, &d, &mut seed) else { panic!() };
            let (g1, o1) = residual(&master, &corr, c, invert, &d, &mut seed);
            eprintln!(
                "ch {c} gain {g:+.5} -> {g1:+.5} offset {o:+.3} -> {o1:+.3} {:?}",
                corr.halves[c]
            );
            // 0.35 %: the rounding of the gain words on the shown codes is in here (`half_gain`); at the pads see
            // `sweep_meets_the_sine_ratio_where_a_chord_depends_on_its_ends`.
            assert!(
                g1.abs() <= 0.0035 && o1.abs() <= 0.6,
                "after: gain {g1} offset {o1} {:?}",
                corr.halves
            );
        }
    }

    #[test]
    fn halves_match_ch1_alone() {
        halves_matched(0, false);
    }

    #[test]
    fn halves_match_ch2_alone() {
        halves_matched(1, false);
    }

    #[test]
    fn halves_match_inverted_channel() {
        halves_matched(0, true);
        halves_matched(1, true);
    }

    #[test]
    fn halves_not_stored_leave_every_output_unchanged() {
        let master = Cal::parse(TABLE).unwrap();
        assert_eq!(corrected(&master, &ZERO, [false; 2]), master);
    }

    /// The weights are those of a sine of 62 pad codes at the gain word 957 and add up to 1.
    #[test]
    fn halves_weights_are_the_dwell_of_a_sine() {
        let pad = |px: f64| (px * 1024.0 / 957.0 / 62.0).clamp(-1.0, 1.0).asin();
        let mut sum = 0;
        for i in 0..HALF_SPOTS {
            let pos = sweep_pos(HALF_FIRST_IDX + i);
            let want = (pad(f64::from(pos) + 2.5) - pad(f64::from(pos) - 2.5))
                / core::f64::consts::PI
                * 32768.0;
            assert_eq!(half_weight(pos), want.round() as i64, "{pos} px");
            sum += half_weight(pos);
        }
        assert!((sum - 32768).abs() <= 13, "{sum}");
        assert_eq!(
            (sweep_pos(HALF_FIRST_IDX), sweep_pos(HALF_FIRST_IDX + HALF_SPOTS - 1)),
            (-60, 60)
        );
        assert_eq!(pad(65.0 - 2.5), pad(65.0 + 2.5), "the outer positions weigh nothing");
    }

    /// B - A (1/100 code) of one unit at -60..=+60 px, range 10, inputs idle, mean of two rounds: CH1 alone, CH2 alone.
    const RECORDED: [[i32; 25]; 2] = [
        [
            -327, -275, -240, -295, -351, -345, -303, -201, -218, -267, -279, -249, -253, -195,
            -151, -227, -293, -165, -41, -121, -128, -130, -209, -150, -14,
        ],
        [
            -281, -250, -308, -302, -309, -387, -219, -275, -285, -219, -301, -288, -219, -166,
            -213, -233, -286, -164, -176, -116, -208, -158, -185, -218, -165,
        ],
    ];

    #[test]
    fn halves_match_of_the_recorded_sweep() {
        for (c, (centre, k, trim)) in
            [(-2.16, 1.0152, 2), (2.37, 0.9905, -2)].into_iter().enumerate()
        {
            let mut s = HalfSums::default();
            for (i, b_a) in RECORDED[c].iter().enumerate() {
                let own_other = if c == 0 { -b_a } else { *b_a };
                s.add(sweep_pos(HALF_FIRST_IDX + i as u8), i64::from(own_other) * 5); // (own - other) / 2, milli-codes
            }
            let r = s.reading([963, 951][c]).unwrap();
            eprintln!("ch {c}: {r:?} k {:.4}", 16384.0 / f64::from(r.gain));
            assert!((f64::from(r.centre_mc) / 1000.0 - centre).abs() < 0.02, "{r:?}");
            assert!((16384.0 / f64::from(r.gain) - k).abs() < 0.0003, "{r:?}");
            assert_eq!(r.trim, trim);
        }
        // the chord between +-50 px of the same curve: CH1 1.2 % off the weighted slope
        let chord =
            1.0 + f64::from(RECORDED[0][22] - RECORDED[0][2]) / 100.0 / (100.0 * 1024.0 / 963.0);
        assert!((chord - 1.0152).abs() > 0.01, "{chord}");
    }

    /// On halves whose difference has the unit's two jumps the weighted slope of the sweep meets the ratio a sine of 62
    /// codes shows within 0.25 %. The chord between two positions depends on where they are: +-50 px lies 0.12 % off,
    /// +-35 px 1.1 %. True for this model only: on the unit the ratio also depends on the frequency (module header), so
    /// the stored gain of `half_gain` replaces the slope.
    #[test]
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn sweep_meets_the_sine_ratio_where_a_chord_depends_on_its_ends() {
        let (master, d) = (unit_like_master(), stairs());
        let Progress::Done(corr) = halves_run(&master, &d, &mut 11) else { panic!() };
        for c in 0..2 {
            let sine = sine_ratio(&d, c, 62.0);
            let chord = |px: f64| {
                let p = px * 1024.0 / 957.0;
                (other_of(&d, c, p) - other_of(&d, c, -p)) / (2.0 * p)
            };
            let sweep = f64::from(HalfMatch::ONE) / f64::from(corr.halves[c].gain);
            eprintln!(
                "ch {c}: sine {sine:.5} chord 35 {:.5} 50 {:.5} sweep {sweep:.5}",
                chord(35.0),
                chord(50.0)
            );
            assert!(
                (chord(35.0) / sine - 1.0).abs() > 0.0025
                    && (chord(35.0) - chord(50.0)).abs() > 0.0025
            );
            assert!((sweep / sine - 1.0).abs() < 0.0025, "sweep {sweep} sine {sine}");
        }
    }

    /// Between two positions of a channel only the offset DAC moves (and the zero marker), so no trigger edge and no
    /// changed acquisition restarts the Auto timeout (`settle_ms`).
    #[test]
    fn only_the_offset_moves_between_halves_positions() {
        let cal = corrected(
            &unit_like_master(),
            &Correction { halves: [HalfMatch::PROBE; 2], ..ZERO },
            [false; 2],
        );
        for c in 0..2 {
            let at = |pos| {
                let s = half_setup(c, HALF_RANGE, pos);
                let fe = front_end(&cal, &s.ch);
                (
                    s.trig_level_px + pos,
                    Setup { ch: Setup::default().ch, trig_level_px: 0, ..s },
                    crate::fe::Fe { offset: [0; 2], gnd_pos: [0; 2], ..fe },
                )
            };
            for i in 1..HALF_SPOTS {
                assert_eq!(at(sweep_pos(HALF_FIRST_IDX)), at(sweep_pos(HALF_FIRST_IDX + i)));
            }
        }
    }

    /// A mismatch no ADC has, a signal and a missing result end the run on the channel that shows them.
    #[test]
    fn halves_faults_fail_the_run() {
        let master = unit_like_master();
        assert_eq!(halves_run(&master, &line(0.85, 0.0), &mut 3), Progress::Failed(Fail::Range, 0));
        let sc = SelfCal { range: HALF_RANGE, point: POINTS + 1, ..SelfCal::new() };
        let s = Sample { mean_milli_code: 0, p2p: 200, top: 100, base: -100 };
        assert_eq!({ sc }.step(&master, [None, Some(s)]), Progress::Failed(Fail::Signal, 1));
        assert_eq!({ sc }.step(&master, [Some(s), None]), Progress::Failed(Fail::NoData, 1));
    }

    /// The probe run of channel `ch` at `range`: its setup is the halves step's at that range, its result the run's own
    /// gain and trim (unlimited), the Correction it started with is neither changed nor part of the result.
    fn probe_run(
        master: &Cal,
        corr: &Correction,
        ch: u8,
        range: u8,
        d: &Diff,
        seed: &mut u64,
    ) -> (Probe, SelfCal) {
        let mut sc = SelfCal::probe(corr, ch, range);
        assert!(sc.is_probe() && sc.probe_channel() == ch);
        assert_eq!(sc.probe_back(), Some(*corr));
        for n in 0..HALF_SPOTS {
            let s = sc.setup();
            assert_eq!(
                (s.trig_source, s.ch[ch as usize].range, s.ch[1 - ch as usize].on),
                (ch, range, false)
            );
            assert_eq!(s.ch[ch as usize].pos, -60 + 5 * i32::from(n));
            let mut m = [None; 2];
            m[ch as usize] =
                Some(idle_record(&corrected(master, sc.current(), s.bw_limit), &s, d, seed).1);
            match sc.probe_step(master, m) {
                Probe::Again => assert!(n < HALF_SPOTS - 1),
                p => {
                    assert_eq!(n, HALF_SPOTS - 1);
                    return (p, sc);
                }
            }
        }
        unreachable!()
    }

    #[test]
    fn probe_measures_one_channel_at_the_asked_range_and_changes_nothing() {
        let master = unit_like_master();
        let mut stored = ZERO;
        stored.ends = [[[3, -2]; 16], [[-4, 5]; 16]];
        stored.bw_on = [[1; 16]; 2];
        stored.mid = [[2; RANGES]; 2];
        stored.halves = [HalfMatch { gain: 16000, trim: 3 }, HalfMatch { gain: 16500, trim: -2 }];
        let Progress::Done(run) = halves_run(&master, &line(1.018, -1.7), &mut 7) else { panic!() };
        let run_halves = run.halves;
        for range in [4, 9, 10, 13] {
            for ch in 0..2u8 {
                let before = stored;
                let (p, sc) = probe_run(&master, &stored, ch, range, &line(1.018, -1.7), &mut 7);
                let Probe::Done(h) = p else { panic!("range {range} ch {ch}: {p:?}") };
                // the full run's own result (same board, flat master gains: any range) for this channel
                let want = run_halves[ch as usize];
                assert!(
                    (h.gain - i32::from(want.gain)).abs() <= 30
                        && (h.trim - i32::from(want.trim)).abs() <= 1,
                    "range {range} ch {ch}: {h:?} run {want:?}"
                );
                assert_eq!(stored, before);
                let mut want = stored;
                want.halves = [HalfMatch::PROBE; 2]; // only the halves are replaced, as in the run
                assert_eq!(*sc.current(), want);
            }
        }
        // out of the run's limits: printed as measured, not a failure (the run fails Range here)
        let (p, _) = probe_run(&master, &ZERO, 0, 10, &line(0.85, 0.0), &mut 3);
        let Probe::Done(h) = p else { panic!("{p:?}") };
        assert!((h.gain - HalfMatch::ONE).abs() > HALF_GAIN_MAX as i32, "{h:?}");
        // the faults of the run
        let sc = SelfCal::probe(&ZERO, 1, 10);
        let s = Sample { mean_milli_code: 0, p2p: 200, top: 100, base: -100 };
        assert_eq!({ sc }.probe_step(&master, [None, Some(s)]), Probe::Failed(Fail::Signal));
        assert_eq!({ sc }.probe_step(&master, [Some(s), None]), Probe::Failed(Fail::NoData));
    }

    /// The sweep of channel `ch` at `range`: SWEEP_POINTS positions, two records each (probe words, then sum words), every
    /// position taken at once; the points as the sweep reports them.
    fn sweep_run(
        master: &Cal,
        corr: &Correction,
        ch: u8,
        range: u8,
        d: &Diff,
        seed: &mut u64,
    ) -> (Vec<SweepStep>, SelfCal) {
        let mut sc = SelfCal::sweep(corr, ch, range);
        assert!(sc.is_probe() && sc.is_sweep() && sc.probe_channel() == ch);
        assert_eq!(sc.probe_back(), Some(*corr));
        let mut out = vec![];
        for idx in 0..SWEEP_POINTS {
            for rec in 0..2 {
                let s = sc.setup();
                assert_eq!(
                    (s.trig_source, s.ch[ch as usize].range, s.ch[1 - ch as usize].on),
                    (ch, range, false)
                );
                assert_eq!(s.ch[ch as usize].pos, -70 + 5 * i32::from(idx));
                assert_eq!(
                    sc.current().halves,
                    [if rec == 0 { HalfMatch::PROBE } else { HalfMatch::SUM }; 2]
                );
                let mut m = [None; 2];
                m[ch as usize] =
                    Some(idle_record(&corrected(master, sc.current(), s.bw_limit), &s, d, seed).1);
                match sc.sweep_step(master, m) {
                    SweepStep::Again => assert_eq!(rec, 0),
                    p => {
                        assert_eq!(rec, 1, "ch {ch} range {range} idx {idx}: {p:?} on {m:?}");
                        assert!(sc.sweep_pending());
                        assert_eq!(sc.sweep_take(), Some(p));
                        assert!(!sc.sweep_pending());
                        out.push(p);
                    }
                }
            }
        }
        (out, sc)
    }

    /// A planted difference of the halves (B = 1.018 A - 1.7 codes) comes out as odd - even with its sign at every
    /// position, whichever channel is on alone; the Correction in force is not changed and every Self-cal cell stays.
    #[test]
    fn sweep_prints_the_planted_difference_and_changes_nothing() {
        let master = unit_like_master();
        let mut stored = ZERO;
        stored.ends = [[[3, -2]; 16], [[-4, 5]; 16]];
        stored.bw_on = [[1; 16]; 2];
        stored.mid = [[2; RANGES]; 2];
        stored.halves = [HalfMatch { gain: 16000, trim: 3 }, HalfMatch { gain: 16500, trim: -2 }];
        for (ch, range) in [(0u8, 10u8), (1, 10), (0, 9)] {
            let before = stored;
            let (pts, sc) = sweep_run(&master, &stored, ch, range, &line(1.018, -1.7), &mut 5);
            assert_eq!(stored, before);
            let mut want = stored;
            want.halves = [HalfMatch::PROBE; 2];
            assert_eq!(sc.probe_back(), Some(stored));
            assert_eq!(pts.len(), SWEEP_POINTS as usize);
            for (i, p) in pts.iter().enumerate() {
                let SweepStep::Point(p) = p else { panic!("{ch} {range} {i}: {p:?}") };
                assert_eq!(p.idx as usize, i);
                let (even, odd) = (f64::from(p.even_mc) / 1000.0, f64::from(p.odd_mc) / 1000.0);
                let pad = f64::from(-70 + 5 * i as i32) * 1024.0
                    / f64::from(master.gain[ch as usize][range as usize]);
                let a = if ch == 0 { pad } else { (pad + 1.7) / 1.018 }; // half A at that level
                assert!(
                    (even - a).abs() < 2.0, // the offset DAC step and the ADC rounding
                    "{ch} {range} {i}: even {even} want {a}"
                );
                let diff = odd - even;
                let want = 0.018 * even - 1.7;
                assert!((diff - want).abs() < 0.2, "{ch} {range} {i}: B - A {diff} want {want}");
            }
            let diff = |i: usize| match pts[i] {
                SweepStep::Point(p) => f64::from(p.odd_mc - p.even_mc) / 1000.0,
                _ => unreachable!(),
            };
            assert!(
                diff(0) < -2.5 && diff(14) < -1.4 && diff(14) > -2.0 && diff(28) > -0.7,
                "negative, rising with the level: {} {} {}",
                diff(0),
                diff(14),
                diff(28)
            );
        }
    }

    /// A position without a flat signal prints its own reason and the sweep goes on at the next one.
    #[test]
    fn sweep_fails_a_position_and_goes_on() {
        let master = unit_like_master();
        let mut sc = SelfCal::sweep(&ZERO, 0, 10);
        let loud = Sample { mean_milli_code: 0, p2p: 250, top: 120, base: -120 };
        assert_eq!(sc.sweep_step(&master, [Some(loud), None]), SweepStep::Failed(0, Fail::Signal));
        assert_eq!(sc.sweep_take(), Some(SweepStep::Failed(0, Fail::Signal)));
        assert_eq!(sc.sweep_take(), None);
        assert_eq!((sc.setup().ch[0].pos, sc.current().halves), (-65, [HalfMatch::PROBE; 2]));
        assert_eq!(sc.sweep_step(&master, [None, None]), SweepStep::Failed(1, Fail::NoData));
        assert_eq!(sc.sweep_take(), Some(SweepStep::Failed(1, Fail::NoData)));
        // the first record fine, the second one loud: the position fails, the next one starts with the probe words
        assert_eq!(sc.sweep_step(&master, [flat(-3000), None]), SweepStep::Again);
        assert_eq!(sc.current().halves, [HalfMatch::SUM; 2]);
        assert_eq!(sc.sweep_step(&master, [Some(loud), None]), SweepStep::Failed(2, Fail::Signal));
        assert_eq!((sc.setup().ch[0].pos, sc.current().halves), (-55, [HalfMatch::PROBE; 2]));
        assert_eq!(sc.sweep_take(), Some(SweepStep::Failed(2, Fail::Signal)));
        // at the centre (idx 14) a flat record has 2 x FLAT_CODES of room only
        sc.iter = [14, 1];
        let wide = Sample { p2p: 40, ..flat(0).unwrap() };
        assert_eq!(sc.sweep_step(&master, [Some(wide), None]), SweepStep::Failed(14, Fail::Signal));
        assert_eq!(sc.sweep_take(), Some(SweepStep::Failed(14, Fail::Signal)));
    }

    /// `corrected` adds a channel's bw_on cell to both ends of each range only while that channel's 20 MHz
    /// limit is on; with it off the ends alone apply.
    #[test]
    fn correction_is_chosen_per_bw_limit() {
        let master = Cal::parse(TABLE).unwrap();
        let mut c = ZERO;
        c[0][4] = [1, 2];
        c[1][4] = [-3, 4];
        c.bw_on[0][4] = 5;
        c.bw_on[1][4] = -7;
        let at = |cal: &Cal, ch: usize| {
            (
                i32::from(cal.dac_lo[ch][4]) - i32::from(master.dac_lo[ch][4]),
                i32::from(cal.dac_hi[ch][4]) - i32::from(master.dac_hi[ch][4]),
            )
        };
        let off = corrected(&master, &c, [false; 2]);
        assert_eq!((at(&off, 0), at(&off, 1)), ((1, 2), (-3, 4)));
        let ch1_on = corrected(&master, &c, [true, false]);
        assert_eq!((at(&ch1_on, 0), at(&ch1_on, 1)), ((6, 7), (-3, 4)));
        let both_on = corrected(&master, &c, [true; 2]);
        assert_eq!((at(&both_on, 0), at(&both_on, 1)), ((6, 7), (-10, -3)));
        // the other ranges carry no correction in either state
        assert_eq!(corrected(&master, &c, [true; 2]).dac_lo[0][5], master.dac_lo[0][5]);
        // the BW cell reads and writes like an end (console SCAL? / SCAL SET <ch> <range> BW)
        assert_eq!(end_codes(&c, 1, BW_CELL)[4], -7);
        let set = with_cell(&master, &c, Cell { ch: 0, range: 5, end: BW_CELL }, -2).unwrap();
        assert_eq!((set.bw_on[0][5], set.ends, set.bw_on[1]), (-2, c.ends, c.bw_on[1]));
        assert_eq!(
            with_cell(&master, &c, Cell { ch: 0, range: 5, end: HALF_CELL }, 0),
            Err(CellRefusal::NoSuchCell)
        );
    }

    /// A front end whose 20 MHz limit shifts the level per range (as r4 / r5 more than the rest).
    /// The run measures the ends with the limit off and the bw_on cells with it on; with the stored correction the
    /// marker is within the tolerance at -SPAN, 0 and +SPAN in BOTH limit states, while the ends alone (the cal from before the bandwidth cell,
    /// applied in both states) leave the r4 shift with the limit on.
    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn bw_limit_shift_is_corrected_in_both_states() {
        let master = Cal::parse(TABLE).unwrap();
        let mut bw_shift = NO_SHIFT;
        bw_shift[0][4] = 3;
        bw_shift[1][4] = 2;
        bw_shift[0][5] = 2;
        bw_shift[1][5] = -2;
        let b = Board { master: master.clone(), err_codes: [[4, -2], [-3, 1]], bw_shift, p2p: 2 };
        let (p, _) = run(&b);
        let Progress::Done(c) = p else { panic!("{p:?}") };
        let miss = |corr: &Correction, bw: bool| {
            let mut worst = (0i64, 0u8, 0i32, 0usize);
            for r in RANGE_MIN..=RANGE_MAX {
                for pos in [-POS_SPAN, 0, POS_SPAN] {
                    let mut s = Setup::default();
                    s.ch = [Channel {
                        on: true,
                        coupling: Coupling::Dc,
                        range: r,
                        pos,
                        invert: false,
                    }; 2];
                    s.bw_limit = [bw; 2];
                    for (ch, m) in b.measure(&s, corr).iter().enumerate() {
                        let span = (master.dac_span(ch, r as usize)).abs();
                        let tol = TOL_MC.max(2 * i64::from(POS_SPAN) * 1000 / span) + 1;
                        let over = (i64::from(m.unwrap().mean_milli_code) - i64::from(pos) * 1000)
                            .abs()
                            - tol;
                        if over > worst.0 {
                            worst = (over, r, pos, ch);
                        }
                    }
                }
            }
            worst
        };
        assert_eq!(miss(&c, false), (0, 0, 0, 0), "limit off");
        assert_eq!(miss(&c, true), (0, 0, 0, 0), "limit on");
        assert!(
            c.bw_on[0][4] != 0 && c.bw_on[1][4] != 0 && c.bw_on[0][5] != 0 && c.bw_on[1][5] != 0,
            "{:?}",
            c.bw_on
        );
        let ends_only = Correction { bw_on: ZERO.bw_on, ..c };
        assert!(miss(&ends_only, true).0 > 0, "the ends alone miss the r4 limit shift");
    }

    #[test]
    fn signal_and_rails_fail() {
        let master = Cal::parse(TABLE).unwrap();
        let b =
            Board { master: master.clone(), err_codes: [[0; 2]; 2], bw_shift: NO_SHIFT, p2p: 40 };
        assert_eq!(run(&b).0, Progress::Failed(Fail::Signal, 0));
        // A flat DC level beyond CORR_MAX_CODES (30 mV was absorbed with a span/2 bound) fails; one just
        // inside is corrected.
        let over = CORR_MAX_CODES as i32 + 3;
        let b = Board {
            master: master.clone(),
            err_codes: [[0, 0], [over, over]],
            bw_shift: NO_SHIFT,
            p2p: 2,
        };
        assert!(matches!(run(&b).0, Progress::Failed(Fail::Range, 1)));
        let inside = CORR_MAX_CODES as i32 - 2;
        let b = Board {
            master: master.clone(),
            err_codes: [[inside, inside], [0, 0]],
            bw_shift: NO_SHIFT,
            p2p: 2,
        };
        assert!(matches!(run(&b).0, Progress::Done(_)));
        // Far beyond: range or rail.
        let b = Board { master, err_codes: [[0, 0], [110, 0]], bw_shift: NO_SHIFT, p2p: 2 };
        assert!(matches!(run(&b).0, Progress::Failed(Fail::Range | Fail::Clipped, 1)));
        let mut sc = SelfCal::new();
        assert_eq!(sc.step(&b.master, [None, None]), Progress::Failed(Fail::NoData, 0));
    }

    /// The next value of a seeded LCG, uniform in -1..1 (deterministic tests, no crate).
    fn lcg(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }

    /// The device's behaviour: uneven steps per DAC code (even codes `even` x the nominal step, odd
    /// codes 2 - `even`), a marker offset between two codes (`bias_mc`), low-frequency noise
    /// (AR(1), `noise_mc` innovation), a response slope factor (`gain`), the first update after a
    /// restart still the old level and an exponential settle (tau 90 ms).
    /// HYPOTHESIS: the uneven step is a DAC property (counter PWM) or analog path; a unit trace
    /// with a plateau over codes -4..+4 shows it wrong (steps of 0.64-1.77x nominal, not the
    /// staircase of the floored 8-bit mean, were seen). `even` stands for it as an uneven local
    /// slope.
    struct Noisy {
        master: Cal,
        err_codes: [[i32; 2]; 2],
        bias_mc: [f64; 2],
        /// Local slope of even DAC codes (x nominal; odd codes 2 - `even`): see the hypothesis
        /// above.
        even: f64,
        noise_mc: [f64; 2],
        gain: [f64; 2],
        /// Level drift per step (milli-codes; an unsettled level that moves on while the search corrects it).
        drift_mc: [f64; 2],
        /// Transient after an attenuator relay switch (milli-codes at the switch, decaying with RELAY_TAU_MS; the
        /// user's setup before the run is taken as relay off, so the run switches it once, at range 9).
        relay_mc: [f64; 2],
        /// Transient after every correction step (milli-codes at the DAC write, linear to 0 at STEP_TRANSIENT_MS).
        step_mc: [f64; 2],
        seed: u64,
    }

    /// Duration of the transient after a correction step (gone before the 400 ms iteration wait).
    const STEP_TRANSIENT_MS: f64 = 300.0;

    /// Decay of the relay transient: a rough exponential fit of the settle curve (see RELAY_SETTLE_MS).
    const RELAY_TAU_MS: f64 = 800.0;

    impl Noisy {
        fn new(master: Cal) -> Noisy {
            Noisy {
                master,
                err_codes: [[0; 2]; 2],
                bias_mc: [0.0; 2],
                even: 1.0,
                noise_mc: [0.0; 2],
                gain: [1.0; 2],
                drift_mc: [0.0; 2],
                relay_mc: [0.0; 2],
                step_mc: [0.0; 2],
                seed: 1,
            }
        }

        /// The settled, noise-free mean (milli-codes) per channel.
        fn clean(&self, s: &Setup, corr: &Correction) -> [f64; 2] {
            let fe = front_end(&corrected(&self.master, corr, s.bw_limit), &s.ch);
            [0, 1].map(|c| {
                let r = s.ch[c].range as usize;
                let (lo, hi) =
                    (f64::from(self.master.dac_lo[c][r]), f64::from(self.master.dac_hi[c][r]));
                let span = hi - lo;
                let s2 = 2.0 * f64::from(POS_SPAN);
                let pos = f64::from(s.ch[c].pos);
                let x = pos + f64::from(POS_SPAN);
                let (e0, e1) = (f64::from(self.err_codes[c][0]), f64::from(self.err_codes[c][1]));
                let true_word = lo + x * span / s2 + (e0 * (s2 - x) + e1 * x) * span / (s2 * s2);
                // mc per DAC word (signed like the span); uneven: pairs of words keep the nominal slope.
                let nom = s2 * 1000.0 / span;
                let w = f64::from(fe.offset[c]);
                let pair = (w / 2.0).floor();
                let uneven = nom * (2.0 * pair + if w as i64 % 2 == 1 { self.even } else { 0.0 });
                pos * 1000.0 + self.gain[c] * (uneven - nom * true_word) + self.bias_mc[c]
            })
        }

        fn rand(&mut self) -> f64 {
            lcg(&mut self.seed)
        }

        /// A full run as the firmware drives it: updates every 100 ms, only those after settle_ms averaged.
        fn run(&mut self) -> (Progress, SelfCal) {
            let mut sc = SelfCal::new();
            let mut old: Option<[f64; 2]> = None;
            let mut noise = [0.0; 2];
            let atten = |r: u8| crate::fe::RANGE_BITS[r as usize].atten;
            let (mut relay, mut since_relay_ms) = (atten(RANGE_MIN), f64::INFINITY);
            for n in 1..=1000 {
                // a transient follows every step that applies a correction (all but the run's first)
                let step_after = if n > 1 { 1.0 } else { 0.0 };
                let clean = self.clean(&sc.setup(), sc.current());
                let target = [0, 1].map(|c| clean[c] + self.drift_mc[c] * f64::from(n));
                let from = old.unwrap_or(target);
                if atten(sc.range) != relay {
                    (relay, since_relay_ms) = (atten(sc.range), 0.0);
                }
                let mut acc = Acc::default();
                let (mut t, mut k) = (0u32, 0);
                while !acc.full() {
                    t += 100;
                    let mut m = [None; 2];
                    let relay_decay = (-(since_relay_ms + f64::from(t)) / RELAY_TAU_MS).exp();
                    let step_decay = (1.0 - f64::from(t) / STEP_TRANSIENT_MS).max(0.0);
                    for c in 0..2 {
                        noise[c] = 0.8 * noise[c] + self.noise_mc[c] * self.rand();
                        let lvl = if k == 0 {
                            from[c]
                        } else {
                            target[c] + (from[c] - target[c]) * (-f64::from(t) / 90.0).exp()
                        };
                        let mc = (lvl
                            + self.relay_mc[c] * relay_decay
                            + step_after * self.step_mc[c] * step_decay
                            + noise[c])
                            .round() as i32;
                        m[c] = Some(Sample {
                            mean_milli_code: mc,
                            p2p: 2,
                            top: (mc / 1000) as i8,
                            base: (mc / 1000) as i8,
                        });
                    }
                    k += 1;
                    if t >= sc.settle_ms() {
                        acc.push(m);
                    }
                }
                old = Some(target);
                since_relay_ms += f64::from(t);
                match sc.step(&self.master, equal_halves(&sc.setup()).unwrap_or(acc.result())) {
                    Progress::Again => {}
                    p => return (p, sc),
                }
            }
            panic!("no end");
        }
    }

    /// The device's CH2 range 4 limit cycle (+0.40 / -0.35 code between two adjacent codes) and noise sd ~0.19 code: a
    /// simpler loop (one update, tol 300, no bracket) fails; averaging + margin + bracket converge on every seed, and the
    /// stored correction puts every range's marker within the tolerance or half the longer code step, plus
    /// TOL_MARGIN_MC for the averaged-mean noise (noise-free check).
    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn noisy_uneven_board_converges() {
        let master = Cal::parse(TABLE).unwrap();
        let (mut worst, mut worst_over) = (0f64, 0f64);
        for seed in 1..=24u64 {
            let mut b = Noisy::new(master.clone());
            b.err_codes = [[8, -5], [-11, 3]];
            b.bias_mc = [310.0, -470.0];
            b.even = 0.6;
            b.noise_mc = [130.0, 200.0];
            b.seed = seed;
            let (p, _) = b.run();
            let Progress::Done(c) = p else { panic!("seed {seed} {p:?}") };
            for r in RANGE_MIN..=RANGE_MAX {
                for pos in [-POS_SPAN, POS_SPAN] {
                    let mut s = Setup::default();
                    s.ch = [Channel {
                        on: true,
                        coupling: Coupling::Dc,
                        range: r,
                        pos,
                        invert: false,
                    }; 2];
                    for (ch, m) in b.clean(&s, &c).iter().enumerate() {
                        let err = m - f64::from(pos) * 1000.0;
                        worst = worst.max(err.abs());
                        // The accepted measured error (tolerance, or the better end of a 1-code bracket over the
                        // longer step) plus the averaged-mean noise (seeds 1..=24: worst 151 mc over the accepted).
                        let span = master.dac_span(ch, r as usize);
                        let nominal_step_mc =
                            2.0 * f64::from(POS_SPAN) * 1000.0 / span.abs() as f64;
                        let longer_step_mc = b.even.max(2.0 - b.even) * nominal_step_mc;
                        let accepted = (tolerance_mc(span) as f64).max(longer_step_mc / 2.0);
                        worst_over = worst_over.max(err.abs() - accepted);
                        let lim = accepted + 2.0 * TOL_MARGIN_MC as f64;
                        assert!(err.abs() <= lim, "seed {seed} r{r} pos {pos} ch{ch} err {err}");
                    }
                }
            }
        }
        eprintln!("worst residual {worst:.0} mc, {worst_over:.0} mc over the accepted");
    }

    /// Noise-free limit cycle on CH2 (the marker in the middle of a long DAC step) ends in a bracket.
    #[test]
    fn limit_cycle_ends_in_bracket() {
        let mut b = Noisy::new(Cal::parse(TABLE).unwrap());
        b.err_codes = [[0, 0], [-11, 3]];
        b.even = 0.6;
        b.bias_mc = [0.0, -470.0];
        let (p, sc) = b.run();
        assert!(matches!(p, Progress::Done(_)), "{p:?}");
        assert!(sc.trace().count() == TRACE_LEN);
    }

    /// A slope twice the record (the model step overshoots to the mirror code: the old search's limit cycle) converges
    /// in a bracket. A level that never settles (it drifts by 1 code per step, as fast as each step corrects it, so the
    /// error keeps its sign) fails NoConverge naming that channel; the trace holds its iterations with the corrections
    /// before / after.
    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn no_converge_names_the_channel() {
        let master = Cal::parse(TABLE).unwrap();
        let mut b = Noisy::new(master.clone());
        b.err_codes = [[0, 0], [4, 0]];
        b.gain = [1.0, 2.0];
        let (p, _) = b.run();
        let Progress::Done(c) = p else { panic!("{p:?}") };
        for r in RANGE_MIN..=RANGE_MAX {
            for pos in [-POS_SPAN, POS_SPAN] {
                let mut s = Setup::default();
                s.ch =
                    [Channel { on: true, coupling: Coupling::Dc, range: r, pos, invert: false }; 2];
                let span = master.dac_span(1, r as usize);
                // the better end of a 1-code bracket is within half of the doubled step.
                let lim =
                    tolerance_mc(span).max(2 * i64::from(POS_SPAN) * 1000 / span.abs()) as f64;
                let err = b.clean(&s, &c)[1] - f64::from(pos) * 1000.0;
                assert!(err.abs() <= lim, "r{r} pos {pos} err {err}");
            }
        }

        let mut b = Noisy::new(master);
        b.drift_mc = [0.0, -1000.0];
        let (p, sc) = b.run();
        assert_eq!(p, Progress::Failed(Fail::NoConverge, 1));
        let (r, pt, it) = sc.position();
        assert_eq!((r, pt), (RANGE_MIN, 0));
        assert_eq!(it, [0, MAX_ITER + 1]);
        let t: Vec<_> = sc.trace().collect();
        assert_eq!(t.len(), MAX_ITER as usize + 1);
        assert!(
            t.iter().all(|e| e.before[0] == 0 && e.after[0] == 0),
            "ch1 done at its first step"
        );
        assert!(t[..MAX_ITER as usize].iter().all(|e| e.before[1] != e.after[1]));
        assert_eq!(t[1].before[1], t[0].after[1]);
    }

    /// An idle-input averaged sample with mean `mean_mc` (milli-codes).
    fn flat(mean_mc: i32) -> Option<Sample> {
        let code = (mean_mc / 1000) as i8;
        Some(Sample { mean_milli_code: mean_mc, p2p: 2, top: code, base: code })
    }

    /// The first two steps of the unit trace at range 9 end point 1 (marker
    /// +75 000 mc). CH1: span -284 = 528 mc per code by the record, 865 measured locally; err -802 at 0 and +928 at -2
    /// both round to a 2-code model step, so the old search cycled 0 <-> -2 into NoConverge. Bracket [-2, 0]: the line
    /// through both ends crosses at -0.93, so -1 is next (the model step from -2 would land on the end 0). CH2: bracket
    /// [-1, 0] of adjacent codes ends at 0 (|-496| < |+744|).
    fn r9_p1_unit_0707_two_steps() -> (Cal, SelfCal) {
        r9_p1_two_steps(&device_table(), -284, 74198)
    }

    /// The same two steps with the made-up record: span -280 = 536 mc per code, so CH1 starts at 74190 (err -810 = 1.51
    /// codes, rounded to 2 as above; the line through -810 at 0 and +928 at -2 crosses at -0.93 as well).
    fn r9_p1_made_up_two_steps() -> (Cal, SelfCal) {
        r9_p1_two_steps(TABLE, -280, 74190)
    }

    fn r9_p1_two_steps(table: &[u8], span: i32, ch1_first: i32) -> (Cal, SelfCal) {
        let master = Cal::parse(table).unwrap();
        assert_eq!(i32::from(master.dac_hi[0][9]) - i32::from(master.dac_lo[0][9]), span);
        let mut sc = SelfCal { range: 9, point: 1, ..SelfCal::new() };
        assert_eq!(sc.step(&master, [flat(ch1_first), flat(74504)]), Progress::Again);
        assert_eq!((sc.current()[0][9][1], sc.current()[1][9][1]), (-2, -1));
        assert_eq!(sc.step(&master, [flat(75928), flat(75744)]), Progress::Again);
        assert_eq!(
            (sc.current()[0][9][1], sc.current()[1][9][1]),
            (-1, 0),
            "CH1 inside the bracket, CH2 done"
        );
        assert_eq!(sc.position(), (9, 1, [2, 1]));
        (master, sc)
    }

    /// The unit trace converges: CH1 0 -> -2 -> -1 -> done (74 778 = -222 mc), CH2 done at 0.
    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn r9_p1_trace_0707() {
        r9_p1_trace(r9_p1_unit_0707_two_steps());
    }

    #[test]
    fn r9_p1_trace_made_up_record() {
        r9_p1_trace(r9_p1_made_up_two_steps());
    }

    fn r9_p1_trace((master, mut sc): (Cal, SelfCal)) {
        assert_eq!(sc.step(&master, [flat(74778), flat(74700)]), Progress::Again);
        assert_eq!(
            sc.position(),
            (9, MID_POINT, [0, 0]),
            "range 9 end point 1 done, on to its centre point"
        );
        assert_eq!((sc.current()[0][9][1], sc.current()[1][9][1]), (-1, 0));
        let t: Vec<_> = sc.trace().map(|e| (e.iter, e.before, e.after)).collect();
        assert_eq!(
            t,
            [([1, 1], [0, 0], [-2, -1]), ([2, 1], [-2, -1], [-1, 0]), ([2, 1], [-1, 0], [-1, 0])]
        );
    }

    /// The second unit Fail conv (unit trace, range 11 end point 1): the old
    /// search swung CH1 -7 <-> -3 and CH2 -5 <-> -1/0 into NoConverge. Recorded: (74121, 74340) at (0, 0) -> (-7, -5);
    /// (75549, 75535) at (-7, -5). The search now goes inside both brackets: CH1 [-7, 0] crossing -4.3 -> -4, CH2
    /// [-5, 0] crossing -2.8 -> -3. The readings there were not recorded (the old search tried -3 / -1): two scripted
    /// cases, the line through the recorded ends, and the worst staircase (each code reads the recorded level of its
    /// side: CH1 -484 / +549, CH2 -473 / +535 mc), where CH1 tries -5 and CH2 -4 before both end in a 1-code bracket.
    #[test]
    fn r11_p1_trace_v1912() {
        let master = Cal::parse(TABLE).unwrap();
        let start = || {
            let mut sc = SelfCal { range: 11, point: 1, ..SelfCal::new() };
            assert_eq!(sc.step(&master, [flat(74121), flat(74340)]), Progress::Again);
            assert_eq!(
                (sc.current()[0][11][1], sc.current()[1][11][1]),
                (-7, -5),
                "as on the unit"
            );
            assert_eq!(sc.step(&master, [flat(75549), flat(75535)]), Progress::Again);
            assert_eq!(
                (sc.current()[0][11][1], sc.current()[1][11][1]),
                (-4, -3),
                "inside both brackets"
            );
            sc
        };
        // on the line: CH1 at -4 -226 mc, CH2 at -3 +31 mc -> both done.
        let mut sc = start();
        assert_eq!(sc.step(&master, [flat(74774), flat(75031)]), Progress::Again);
        assert_eq!(sc.position(), (11, MID_POINT, [0, 0]));
        assert_eq!((sc.current()[0][11][1], sc.current()[1][11][1]), (-4, -3));
        // staircase: the lower level again -> CH1 tries -5, CH2 -4; the upper level there -> 1-code brackets end on
        // the lower |error| (CH1 -4: 484 < 549, CH2 -3: 473 < 535).
        let mut sc = start();
        assert_eq!(sc.step(&master, [flat(74516), flat(74527)]), Progress::Again);
        assert_eq!((sc.current()[0][11][1], sc.current()[1][11][1]), (-5, -4));
        assert_eq!(sc.step(&master, [flat(75549), flat(75535)]), Progress::Again);
        assert_eq!(sc.position(), (11, MID_POINT, [0, 0]));
        assert_eq!((sc.current()[0][11][1], sc.current()[1][11][1]), (-4, -3));
        let iters: Vec<_> = sc.trace().map(|e| e.iter).collect();
        assert_eq!(iters, [[1, 1], [2, 2], [3, 3], [3, 3]], "no NoConverge: 3 moves each");

        // Range 10 end point 1 of the same run (reference, unchanged): 0 -> -2 / -4, then both within the tolerance.
        let mut sc = SelfCal { range: 10, point: 1, ..SelfCal::new() };
        assert_eq!(sc.step(&master, [flat(74374), flat(73937)]), Progress::Again);
        assert_eq!((sc.current()[0][10][1], sc.current()[1][10][1]), (-2, -4));
        assert_eq!(sc.step(&master, [flat(74853), flat(75386)]), Progress::Again);
        assert_eq!(sc.position(), (10, MID_POINT, [0, 0]));
        assert_eq!((sc.current()[0][10][1], sc.current()[1][10][1]), (-2, -4));
    }

    /// CH1 at -1 still 700 mc off (2.65 half steps, past the old bracket's 600 mc acceptance) on either side of the
    /// marker: the bracket of adjacent codes ends at once on the better code, no further iteration.
    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn r9_p1_adjacent_bracket_ends_at_once() {
        adjacent_bracket_ends_at_once(r9_p1_unit_0707_two_steps);
    }

    #[test]
    fn r9_p1_adjacent_bracket_made_up_record() {
        adjacent_bracket_ends_at_once(r9_p1_made_up_two_steps);
    }

    fn adjacent_bracket_ends_at_once(two_steps: fn() -> (Cal, SelfCal)) {
        for ch1_at_minus_1 in [74300, 75700] {
            let (master, mut sc) = two_steps();
            assert_eq!(sc.step(&master, [flat(ch1_at_minus_1), flat(74700)]), Progress::Again);
            assert_eq!(sc.position(), (9, MID_POINT, [0, 0]), "{ch1_at_minus_1}");
            assert_eq!((sc.current()[0][9][1], sc.current()[1][9][1]), (-1, 0), "{ch1_at_minus_1}");
            assert_eq!(
                sc.trace().last().unwrap().iter,
                [2, 1],
                "{ch1_at_minus_1}: no iteration added"
            );
        }
    }

    /// A monotone, noise-free front end: per channel, range and end point the mean moves by its own factor of the
    /// record's slope per DAC code (drawn 0.3..2.5), the marker crossing at a random fractional correction.
    struct MonotoneTable {
        /// [channel][range][end point] -> (reach, mean relative to the marker in milli-codes for the corrections
        /// -reach..=reach; reach is past the Fail::Range bound of that range).
        rel_mc: Vec<(i64, Vec<f64>)>,
    }

    impl MonotoneTable {
        fn index(c: usize, r: u8, p: u8) -> usize {
            (c * 16 + r as usize) * POINTS as usize + p as usize
        }

        fn new(master: &Cal, seed: &mut u64) -> MonotoneTable {
            let mut rel_mc = vec![(0, Vec::new()); 2 * 16 * POINTS as usize];
            for c in 0..2 {
                for r in RANGE_MIN..=RANGE_MAX {
                    let span = master.dac_span(c, r as usize);
                    let nominal_mc = 2.0 * f64::from(POS_SPAN) * 1000.0 / span as f64; // signed, per DAC code
                    // Fail::Range bound in DAC codes; the crossing stays where a first overshoot of 2.5x stays inside.
                    let bound = (CORR_MAX_CODES * span.abs()) as f64 / f64::from(2 * POS_SPAN);
                    let reach = bound.ceil() as i64 + 2;
                    for p in 0..POINTS {
                        let mut level = vec![0.0; 2 * reach as usize + 1];
                        for k in 1..level.len() {
                            let slope = 0.3 + 2.2 * (lcg(seed) + 1.0) / 2.0;
                            level[k] = level[k - 1] + slope * nominal_mc;
                        }
                        let bound = bound.min(cell_limit(point_cell(p), span) as f64); // the centre cell's is lower
                        let cross = lcg(seed) * (bound - 2.0) / 2.6 + reach as f64;
                        let (k0, frac) = (cross.floor() as usize, cross.fract());
                        let at_cross = level[k0] + frac * (level[k0 + 1] - level[k0]);
                        rel_mc[Self::index(c, r, p)] =
                            (reach, level.iter().map(|l| l - at_cross).collect());
                    }
                }
            }
            MonotoneTable { rel_mc }
        }

        /// Mean relative to the marker (milli-codes) at correction `corr`.
        fn rel(&self, c: usize, r: u8, p: u8, corr: i64) -> f64 {
            let (reach, rel) = &self.rel_mc[Self::index(c, r, p)];
            rel[(corr + reach) as usize]
        }
    }

    /// On any monotone front end (per-code slope 0.3..2.5x the record) every run ends Done, and every end point's
    /// code is within the tolerance or no worse than both neighbour codes. (Inside the tolerance a neighbour can be
    /// closer when the local slope is < 1x: the tolerance accepts by design.)
    #[test]
    fn monotone_board_always_converges() {
        let master = Cal::parse(TABLE).unwrap();
        let mut seed = 7u64;
        let (mut most_steps, mut steps_sum, mut points) = (0u32, 0u32, 0u32);
        for run in 0..1000 {
            let board = MonotoneTable::new(&master, &mut seed);
            let mut sc = SelfCal::new();
            let (mut at, mut steps) = ((sc.range, sc.point), 0u32);
            let corr = loop {
                let (r, p) = (sc.range, sc.point);
                if (r, p) != at {
                    (most_steps, steps_sum, points) =
                        (most_steps.max(steps), steps_sum + steps, points + 1);
                    (at, steps) = ((r, p), 0);
                }
                steps += 1;
                let pos = f64::from(point_pos(p));
                let m = [0, 1].map(|c| {
                    let rel = board.rel(
                        c,
                        r,
                        p,
                        i64::from(sc.current().cell(c, r as usize, point_cell(p))),
                    );
                    flat((pos * 1000.0 + rel).round() as i32)
                });
                match sc.step(&master, equal_halves(&sc.setup()).unwrap_or(m)) {
                    Progress::Again => {}
                    Progress::Done(c) => break c,
                    f => panic!(
                        "run {} r{} p{} {:?} trace {:?}",
                        run,
                        r,
                        p,
                        f,
                        sc.trace().collect::<Vec<_>>()
                    ),
                }
            };
            for c in 0..2 {
                for r in RANGE_MIN..=RANGE_MAX {
                    let span = master.dac_span(c, r as usize);
                    let code = |p: u8| i64::from(corr.cell(c, r as usize, point_cell(p)));
                    let left =
                        [0, 1, MID_POINT].map(|p| board.rel(c, r, p, code(p)).round() as i16);
                    for p in 0..POINTS {
                        let k = code(p);
                        // the bw_on cell aims at its target, the others at the marker
                        let target =
                            if p == BW_POINT { bw_target_mc(left, span) as f64 } else { 0.0 };
                        let off = |k: i64| (board.rel(c, r, p, k) - target).abs();
                        let err = off(k);
                        // (+1 mc: the search sees the mean rounded to whole milli-codes)
                        let no_worse = |n: i64| err <= off(n) + 1.0;
                        let best_of_neighbours = no_worse(k - 1) && no_worse(k + 1);
                        assert!(
                            err <= tolerance_mc(span) as f64 + 0.5 || best_of_neighbours,
                            "run {run} ch{c} r{r} p{p} code {k} err {err}"
                        );
                    }
                }
            }
        }
        eprintln!(
            "steps per end point: most {} mean {:.2}",
            most_steps,
            f64::from(steps_sum) / f64::from(points)
        );
    }

    #[test]
    fn acc_averages_and_keeps_worst() {
        let mut a = Acc::default();
        assert_eq!(a.result(), [None, None]);
        for (mean, top) in [(1000, 1i8), (2001, 3), (-30, -2)] {
            a.push([
                Some(Sample { mean_milli_code: mean, p2p: top.unsigned_abs(), top, base: -top }),
                None,
            ]);
        }
        assert!(!a.full());
        assert_eq!(a.result()[0], Some(Sample { mean_milli_code: 990, p2p: 3, top: 3, base: -3 }));
        assert_eq!(a.result()[1], None);
    }

    #[test]
    fn corrected_applies_and_saturates() {
        let master = Cal::parse(TABLE).unwrap();
        let mut c = ZERO;
        c[0][10][0] = 5;
        c[1][10][1] = -7;
        let k = corrected(&master, &c, [false; 2]);
        assert_eq!(i32::from(k.dac_lo[0][10]), i32::from(master.dac_lo[0][10]) + 5);
        assert_eq!(i32::from(k.dac_hi[1][10]), i32::from(master.dac_hi[1][10]) - 7);
        assert_eq!(k.dac_lo[1][10], master.dac_lo[1][10]);
        c[0][4][1] = i16::MIN;
        assert_eq!(corrected(&master, &c, [false; 2]).dac_hi[0][4], 0);
        assert_eq!(SelfCal::new().percent(), 0);
        assert_eq!(SelfCal::new().trace().count(), 0);
    }

    /// Console SCAL SET: one cell changes in the correction in force, every other cell and the
    /// stored correction stay; SCAL? <ch> LO|HI then reports the new code; codes beyond the run's own limit refused.
    #[test]
    fn console_override_sets_one_cell_within_the_run_limit() {
        let master = Cal::parse(TABLE).unwrap();
        let mut stored = ZERO;
        stored[0][9][1] = -2;
        stored[1][9][1] = 1;
        let stored_before = stored;
        let cell = Cell { ch: 0, range: 9, end: 1 };
        let span = master.dac_span(0, 9);
        let limit = corr_limit_codes(span);
        assert!(limit >= 4, "D7 sweeps -4..+4 at CH1 r9 HI (limit {limit})");
        for code in -4..=4i16 {
            let c = with_cell(&master, &stored, cell, code).unwrap();
            assert_eq!(end_codes(&c, 0, 1)[9], code);
            let mut expect = stored;
            expect[0][9][1] = code;
            assert_eq!(c, expect, "only the one cell changes");
            assert_eq!(
                i32::from(corrected(&master, &c, [false; 2]).dac_hi[0][9]),
                i32::from(master.dac_hi[0][9]) + i32::from(code)
            );
        }
        assert_eq!(stored, stored_before, "the stored correction is not written");
        // the limit is the run's own Fail::Range bound, both signs
        let l = limit as i16;
        assert!(with_cell(&master, &stored, cell, l).is_ok());
        assert!(with_cell(&master, &stored, cell, -l).is_ok());
        assert_eq!(with_cell(&master, &stored, cell, l + 1), Err(CellRefusal::Code { limit: l }));
        assert_eq!(with_cell(&master, &stored, cell, -l - 1), Err(CellRefusal::Code { limit: l }));
        assert_eq!(
            with_cell(&master, &stored, cell, i16::MIN),
            Err(CellRefusal::Code { limit: l })
        );
        // cells Self-cal does not correct
        for bad in [
            Cell { range: RANGE_MIN - 1, ..cell },
            Cell { range: RANGE_MAX + 1, ..cell },
            Cell { range: 15, ..cell },
            Cell { ch: 2, ..cell },
            Cell { end: HALF_CELL, ..cell },
            Cell { end: CELLS, ..cell },
        ] {
            assert_eq!(
                with_cell(&master, &stored, bad, 0),
                Err(CellRefusal::NoSuchCell),
                "{bad:?}"
            );
        }
        let mut flat = master.clone();
        flat.dac_hi[1][9] = flat.dac_lo[1][9];
        assert_eq!(with_cell(&flat, &stored, Cell { ch: 1, ..cell }, 0), Err(CellRefusal::NoSpan));
        assert_eq!(end_codes(&stored, 1, 1)[9], 1);
        assert_eq!(end_codes(&stored, 0, 0), [0; 16]);
    }

    /// A front end whose level at the centre is `BOW_MC` below the line of its ends (both limit states, falling linearly
    /// to the ends), plus end errors and a limit shift.
    const BOW_MC: i64 = -500;
    fn bowed(b: &Board, bow_mc: i64, s: &Setup, corr: &Correction) -> [Option<Sample>; 2] {
        let mut m = b.measure(s, corr);
        if s.ch[0].on && s.ch[1].on {
            for (c, m) in m.iter_mut().enumerate() {
                let bow = bow_mc * i64::from(POS_SPAN - s.ch[c].pos.abs()) / i64::from(POS_SPAN);
                m.as_mut().unwrap().mean_milli_code += bow as i32;
            }
        }
        m
    }

    fn bowed_run(b: &Board, bow_mc: i64) -> Correction {
        let mut sc = SelfCal::new();
        for _ in 0..1000 {
            let m = bowed(b, bow_mc, &sc.setup(), sc.current());
            match sc.step(&b.master, m) {
                Progress::Again => {}
                Progress::Done(c) => return c,
                p => panic!("{p:?}"),
            }
        }
        panic!("no end")
    }

    /// The centre 0.5 code below the line of the ends: limit off at -75, 0, +75 and limit on at 0 end inside the tolerance
    /// on every range; the words at both ends are those of the same front end without the deviation. Without the centre
    /// cell (a stored correction from before it) the centre misses.
    #[test]
    #[expect(
        clippy::field_reassign_with_default,
        reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
    )]
    fn centre_below_the_line_of_the_ends_is_corrected() {
        let master = Cal::parse(TABLE).unwrap();
        let mut bw_shift = NO_SHIFT;
        (bw_shift[0][4], bw_shift[1][5]) = (2, -2);
        for err_codes in [[[0; 2]; 2], [[4, -2], [-3, 1]]] {
            let b = Board { master: master.clone(), err_codes, bw_shift, p2p: 2 };
            let (c, straight) = (bowed_run(&b, BOW_MC), bowed_run(&b, 0));
            let old = Correction { mid: ZERO.mid, ..c };
            assert_eq!(c.ends, straight.ends);
            let mut old_misses = 0;
            for range in RANGE_MIN..=RANGE_MAX {
                for (pos, bw) in [(-POS_SPAN, false), (0, false), (POS_SPAN, false), (0, true)] {
                    let mut s = Setup::default();
                    s.ch = [Channel { on: true, coupling: Coupling::Dc, range, pos, invert: false };
                        2];
                    s.bw_limit = [bw; 2];
                    let words = |k: &Correction| {
                        front_end(&corrected(&master, k, s.bw_limit), &s.ch).offset
                    };
                    if pos != 0 {
                        assert_eq!(words(&c), words(&straight), "r{range} pos {pos}");
                        assert_eq!(words(&c), words(&old), "r{range} pos {pos}");
                    }
                    for ch in 0..2 {
                        let tol = tolerance_mc(master.dac_span(ch, range as usize));
                        let err = |k: &Correction| {
                            i64::from(bowed(&b, BOW_MC, &s, k)[ch].unwrap().mean_milli_code)
                                - i64::from(pos) * 1000
                        };
                        assert!(
                            err(&c).abs() <= tol,
                            "r{} pos {} bw {} ch {}: {} > {}",
                            range,
                            pos,
                            bw,
                            ch,
                            err(&c),
                            tol
                        );
                        old_misses += u32::from(pos == 0 && !bw && err(&old).abs() > tol);
                    }
                }
            }
            assert!(
                old_misses >= 3,
                "the front end shows the fault without the cell: {old_misses}"
            );
        }
    }

    /// The centre cell: full at pos 0, half at half way, none at the ends, either sign of the span; a first centre
    /// reading just inside the end tolerance is corrected; SCAL? / SCAL SET reach the cell within its i8.
    #[test]
    fn centre_cell_applies_and_is_set() {
        let mut master = Cal::parse(TABLE).unwrap();
        for (lo, hi) in [(1000, 3000), (3000, 1000)] {
            (master.dac_lo[0][10], master.dac_hi[0][10]) = (lo, hi);
            let c =
                with_cell(&master, &ZERO, Cell { ch: 0, range: 10, end: MID_CELL }, -8).unwrap();
            assert_eq!(
                (end_codes(&c, 0, MID_CELL)[10], c.mid[1], c.ends),
                (-8, ZERO.mid[1], ZERO.ends)
            );
            let word = |k: &Correction, pos: i32, bw: bool| {
                let on =
                    Channel { on: true, coupling: Coupling::Dc, range: 10, pos, invert: false };
                i32::from(front_end(&corrected(&master, k, [bw; 2]), &[on; 2]).offset[0])
            };
            for bw in [false, true] {
                let added = [-75, 0, 75].map(|pos| word(&c, pos, bw) - word(&ZERO, pos, bw));
                assert_eq!(added, [0, -8, 0]);
            }
            assert!([-5, -4, -3].contains(&(word(&c, 38, false) - word(&ZERO, 38, false))));
        }
        let cell = Cell { ch: 0, range: 8, end: MID_CELL };
        (master.dac_lo[0][8], master.dac_hi[0][8]) = (10_000, 14_500);
        assert!(with_cell(&master, &ZERO, cell, -127).is_ok());
        assert_eq!(with_cell(&master, &ZERO, cell, 128), Err(CellRefusal::Code { limit: 127 }));
        assert_eq!(end_codes(&ZERO, 1, MID_CELL), [0; 16]);
        let mut sc = SelfCal { range: 8, point: MID_POINT, ..SelfCal::new() };
        assert_eq!(sc.step(&master, [flat(-400), flat(100)]), Progress::Again);
        assert_eq!(
            (sc.position(), sc.current().mid[0][4], sc.current().mid[1][4]),
            ((8, MID_POINT, [1, 0]), 12, 0)
        );
        assert_eq!(sc.step(&master, [flat(-160), flat(100)]), Progress::Again);
        assert_eq!(sc.position(), (8, BW_POINT, [0, 0]), "a later reading ends at tolerance_mc");
    }

    /// The whole correction of a run whose ends stay off their markers: the bandwidth limit cells
    /// follow the deviations each range was left with, so the digest over every cell pins them.
    #[test]
    fn run_result_with_deviations_left_at_every_range() {
        let mut bw_shift = NO_SHIFT;
        for r in RANGE_MIN as usize..=RANGE_MAX as usize {
            bw_shift[0][r] = 3 - r as i32 % 7;
            bw_shift[1][r] = r as i32 % 5 - 2;
        }
        let master = Cal::parse(TABLE).unwrap();
        let b = Board { master, err_codes: [[4, -2], [-3, 1]], bw_shift, p2p: 2 };
        let (p, _) = run(&b);
        let Progress::Done(c) = p else { panic!("{p:?}") };
        let bw = c.bw_on.iter().flatten().fold(0i64, |d, &v| d * 31 % 1_000_003 + i64::from(v));
        let ends =
            c.ends.iter().flatten().flatten().fold(0i64, |d, &v| d * 31 % 1_000_003 + i64::from(v));
        assert_eq!((bw, ends), (823_057, -922_725));
    }

    /// A probe gives back the halves it replaced, whatever they were; a Self-cal has none.
    #[test]
    fn probe_gives_back_any_halves() {
        let h = |gain, trim| HalfMatch { gain, trim };
        for halves in [
            [HalfMatch::PROBE; 2],
            [h(0, 0); 2],
            [h(i16::MIN, i16::MAX), h(i16::MAX, i16::MIN)],
            [h(16_089, 2), h(16_679, -2)],
        ] {
            let stored = Correction { halves, ..ZERO };
            for sc in [SelfCal::probe(&stored, 1, 9), SelfCal::sweep(&stored, 0, 3)] {
                assert!(sc.is_probe());
                assert_eq!(sc.current().halves, [HalfMatch::PROBE; 2]);
                assert_eq!(sc.probe_back(), Some(stored));
            }
        }
        assert_eq!((SelfCal::new().is_probe(), SelfCal::new().probe_back()), (false, None));
    }

    /// The bw_on target: the middle of the three deviations goes to 0, so ends left on one side of their markers pull the
    /// centre to the other side, but never beyond the centre's own tolerance.
    #[test]
    fn bw_cell_aims_at_the_smallest_worst_deviation() {
        for span in [280, -280, 5600] {
            assert_eq!(bw_target_mc([0, 0, 0], span), 0);
            assert_eq!(bw_target_mc([-100, 60, 60], span), 80);
            assert_eq!(
                bw_target_mc([200, 200, 200], span),
                0,
                "all three left alike: a reading of 0 clears them all"
            );
            assert_eq!(
                bw_target_mc([-90, 90, 40], span),
                40,
                "nothing gained by a move: the centre stays where it is"
            );
            for left in [[450, 450, -450], [-450, -450, 450]] {
                let reach = bw_target_mc(left, span).abs() + CENTRE_TOL_MC.max(half_step_mc(span));
                assert_eq!(reach, tolerance_mc(span));
            }
        }
    }

    /// The cell numbers of the wire stay, whatever the run order.
    #[test]
    fn points_map_to_cells() {
        assert_eq!(
            [0, 1, MID_POINT, BW_POINT, POINTS, POINTS + HALF_POINTS - 1].map(point_cell),
            [0, 1, 4, 2, 3, 3]
        );
    }
}
