//! The correction table of a Self-cal: `Correction`, its cell numbers, the corrected master `Cal`,
//! the limits of a cell and the console override of one cell.

use crate::channel::ChannelId;
use crate::fe::{
    Cal, HalfMatch, POS_SPAN, RANGE_INDICES, RANGE_MAX, RANGE_MIN, RANGES, range_slot,
};

/// Correction in offset DAC codes. Indexing (`c[ch][range_slot][end]`) reaches the ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Correction {
    /// [channel][range_slot][0 = dac_lo end (pos -POS_SPAN), 1 = dac_hi end
    /// (pos +POS_SPAN)], measured with the 20 MHz limit off. The stored record is 16 ranges wide
    /// (`settings`).
    pub ends: [[[i16; 2]; RANGES]; 2],
    /// [channel][range_slot]: added to both ends while that channel's 20 MHz limit is on
    /// (measured at
    /// BW_POINT).
    /// HYPOTHESIS: the limit shifts both ends of a range alike; readings at both ends with the
    /// limit on prove it.
    pub bw_on: [[i16; RANGES]; 2],
    /// [channel]: the match of the other ADC half while that channel is on alone.
    /// HYPOTHESIS: one match serves every range, the difference arises behind the PGA; a sweep on
    /// a second range proves it. The time difference of the halves is not corrected.
    pub halves: [HalfMatch; 2],
    /// [channel][range_slot]: added at pos 0, falling to 0 at both ends (`fe::Cal::mid`),
    /// measured at MID_POINT.
    /// i8 (RAM: three static copies): 127 DAC codes are 4 trace codes on the longest span; a
    /// larger one is a fault.
    /// HYPOTHESIS: the centre's deviation from the line through both ends falls linearly to them;
    /// readings between the three points prove it.
    pub mid: [[i8; RANGES]; 2],
}
pub const ZERO: Correction = Correction {
    ends: [[[0; 2]; RANGES]; 2],
    bw_on: [[0; RANGES]; 2],
    halves: [HalfMatch::NotMeasured; 2],
    mid: [[0; RANGES]; 2],
};

/// The cells of a Correction (`Correction::cell`): the dac_lo end, the dac_hi end, bw_on, the ADC
/// halves (the first
/// two of its 16 values are the gain and the trim) and the centre. `number` is the console's `end`:
/// not the run
/// order of the points, the numbers go over the wire to the host tools, so the older ones stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// The dac_lo end (0).
    Lo,
    /// The dac_hi end (1).
    Hi,
    /// The 20 MHz limit cell bw_on (2).
    Bw,
    /// The ADC halves, measured only (3).
    Half,
    /// The centre (4).
    Mid,
}

impl Cell {
    /// The cell of the wire number `n`, None above 4.
    pub const fn from_number(n: u8) -> Option<Cell> {
        Some(match n {
            0 => Cell::Lo,
            1 => Cell::Hi,
            2 => Cell::Bw,
            3 => Cell::Half,
            4 => Cell::Mid,
            _ => return None,
        })
    }

    /// The wire number (the console's `end`).
    pub const fn number(self) -> u8 {
        match self {
            Cell::Lo => 0,
            Cell::Hi => 1,
            Cell::Bw => 2,
            Cell::Half => 3,
            Cell::Mid => 4,
        }
    }
}

impl core::ops::Index<ChannelId> for Correction {
    type Output = [[i16; 2]; RANGES];
    fn index(&self, ch: ChannelId) -> &Self::Output {
        &self.ends[ch.index()]
    }
}

impl core::ops::IndexMut<ChannelId> for Correction {
    fn index_mut(&mut self, ch: ChannelId) -> &mut Self::Output {
        &mut self.ends[ch.index()]
    }
}

impl Correction {
    /// One cell by its number: 0 / 1 = that end, BW_CELL = the 20 MHz limit, HALF_CELL = the match
    /// of the ADC halves (`range` 0 = gain, 1 = trim, else 0), MID_CELL = the centre (0 outside
    /// RANGE_MIN..=RANGE_MAX).
    pub fn cell(&self, ch: ChannelId, range: usize, cell: Cell) -> i16 {
        match (cell, range) {
            (Cell::Lo | Cell::Hi, _) => self.ends[ch.index()]
                .get(range_slot(range))
                .map_or(0, |e| e[cell.number() as usize]),
            (Cell::Bw, _) => self.bw_on[ch.index()].get(range_slot(range)).copied().unwrap_or(0),
            (Cell::Half, 0) => self.halves[ch.index()].gain(),
            (Cell::Half, 1) => self.halves[ch.index()].trim(),
            (Cell::Mid, _) => {
                self.mid[ch.index()].get(range_slot(range)).map_or(0, |&v| i16::from(v))
            }
            _ => 0,
        }
    }

    /// Sets an end, BW_CELL or MID_CELL of a range RANGE_MIN..=RANGE_MAX (`code` within
    /// `cell_limit`). HALF_CELL is no code of a range and changes nothing (`halves` holds it).
    pub(super) fn set_cell(&mut self, ch: ChannelId, range: usize, cell: Cell, code: i16) {
        let k = range_slot(range);
        match cell {
            Cell::Lo | Cell::Hi => self.ends[ch.index()][k][cell.number() as usize] = code,
            Cell::Mid => self.mid[ch.index()][k] = code as i8,
            Cell::Bw => self.bw_on[ch.index()][k] = code,
            Cell::Half => {}
        }
    }

    /// DAC codes added at end `end` of channel `ch`, range `range`, with that channel's 20 MHz
    /// limit `bw_limit`.
    pub fn applied(&self, ch: ChannelId, range: usize, end: usize, bw_limit: bool) -> i32 {
        let k = range_slot(range);
        i32::from(self.ends[ch.index()][k][end])
            + if bw_limit { i32::from(self.bw_on[ch.index()][k]) } else { 0 }
    }
}

/// Largest accepted correction in trace codes (pixels) at its end point: half a division. A larger
/// one = a DC level on the input (absorbed otherwise: Fail::Signal tests p2p only) or a fault,
/// never a calibration drift. Seen on the device: range 4 -22 / range 5 -12 codes = a DC level ON
/// THE INPUT (AC coupling -> ~0 codes, both channels equal) = the generator (off) on the test wire
/// loop, not a front-end offset -> Fail::Range there is correct.
pub const CORR_MAX_CODES: i64 = crate::fe::PX_PER_DIV as i64 / 2;

/// The master calibration with a correction applied for the 20 MHz limit state `bw_limit` per
/// channel (Setup::bw_limit; saturating at the DAC word limits).
pub fn corrected(master: &Cal, c: &Correction, bw_limit: [bool; 2]) -> Cal {
    let mut cal = master.clone();
    cal.halves = c.halves;
    cal.mid = c.mid;
    for id in ChannelId::BOTH {
        let ch = id.index();
        for r in RANGE_MIN as usize..=RANGE_MAX as usize {
            cal.dac_lo[ch][r] = (i32::from(cal.dac_lo[ch][r]) + c.applied(id, r, 0, bw_limit[ch]))
                .clamp(0, 0xFFFF) as u16;
            cal.dac_hi[ch][r] = (i32::from(cal.dac_hi[ch][r]) + c.applied(id, r, 1, bw_limit[ch]))
                .clamp(0, 0xFFFF) as u16;
        }
    }
    cal
}

/// Largest |correction| (DAC codes) accepted at an end point whose master DAC span is `span`:
/// CORR_MAX_CODES trace codes (1 trace code = span / (2 POS_SPAN) DAC codes). The run fails with
/// Fail::Range beyond it; the console override (`with_cell`) refuses beyond it.
#[inline(always)]
pub fn corr_limit_codes(span: i32) -> i64 {
    CORR_MAX_CODES * i64::from(span.abs()) / (2 * i64::from(POS_SPAN))
}

/// `corr_limit_codes` of one cell: the centre cell also stays within its i8.
pub(super) fn cell_limit(cell: Cell, span: i32) -> i64 {
    let limit = corr_limit_codes(span);
    if cell == Cell::Mid { limit.min(i64::from(i8::MAX)) } else { limit }
}

/// Where a cell of a Correction is: channel 0..=1, range, and which cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellAt {
    pub ch: ChannelId,
    pub range: u8,
    pub cell: Cell,
}

/// Why `with_cell` refuses a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellRefusal {
    /// The halves cell (measured only), or a range outside
    /// RANGE_MIN..=RANGE_MAX (Self-cal corrects only those).
    NoSuchCell,
    /// The master DAC span of that range is 0: no correction is legal there.
    NoSpan,
    /// |code| above the legal limit (`cell_limit`, DAC codes) of that cell.
    Code { limit: i16 },
}

/// `c` with one cell set to `code` (console `SCAL SET`; the mean per code at one end point).
/// The caller applies the result as the correction in force (RAM only); the stored correction is
/// not an input and stays as it is, so the override is lost at power-off and by any Self-cal run
/// or reboot.
// Use: console only.
pub fn with_cell(
    master: &Cal,
    c: &Correction,
    cell: CellAt,
    code: i16,
) -> Result<Correction, CellRefusal> {
    if cell.cell == Cell::Half || !(RANGE_MIN..=RANGE_MAX).contains(&cell.range) {
        return Err(CellRefusal::NoSuchCell);
    }
    let (ch, r) = (cell.ch, cell.range as usize);
    let span = master.dac_span(ch, r);
    if span == 0 {
        return Err(CellRefusal::NoSpan);
    }
    let limit = cell_limit(cell.cell, span);
    if i64::from(code).abs() > limit {
        return Err(CellRefusal::Code { limit: limit.min(i64::from(i16::MAX)) as i16 });
    }
    let mut out = *c;
    out.set_cell(ch, r, cell.cell, code);
    Ok(out)
}

/// One cell of one channel over the 16 ranges, as console `SCAL? <1|2> <LO|HI|BW|AD|MI>` reports
/// it;
/// `Cell::Half` = AD: gain, trim of the ADC halves, then zeros.
pub fn end_codes(c: &Correction, ch: ChannelId, cell: Cell) -> [i16; RANGE_INDICES] {
    core::array::from_fn(|r| c.cell(ch, r, cell))
}
