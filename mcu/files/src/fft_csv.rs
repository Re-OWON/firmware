//! Measure > FFT page 3 Export: the held FFT view as FFT.CSV in the drive root.
//!
//! The text is made from what the screen shows and nothing else (no FFT run, no read-out claim): the 300 view columns of
//! the shown trace(s) (`fft_view::Trace`, the column codes the plot draws) and the peak table (`fft_peaks::build` of the
//! same trace, the five peaks of the label). Layout (every line exactly `ROW` bytes, left-padded with spaces which a
//! reader's number parse trims, CRLF ended: the length is known at the open, as DECODE.CSV):
//!
//! ```text
//! Hz,CH1 dBFS            header: one level field per shown spectrum (CH1+CH2: both shown lanes); dBV with the dBV Unit
//! 16.500,-62.3           300 rows: the centre of column c in the shown span, the level of the column; empty level = the
//!                        column at the code floor
//! Peak,Hz,dBFS           peak table header (only with a peak)
//! 1,10000.000,-1.2       rows 1..5, strongest first (row 1 = the exact bin frequency)
//! ```
//!
//! The level is dBFS tenths (the unit of the label's `Pk` line and the peak table in both the dB and the Linear view unit) or,
//! with the dBV Unit and a channel source (no volt scale on Math), dBV: the dBFS tenths plus the channel's
//! `ui::fft_label::level_offset_tenths` (the fw passes it per channel at the request, as the label adds it); the header
//! names the unit. A trace that changes while the file is written (a new FFT run on a live
//! record) ends the export "No data" (checksum of the shown columns, as DECODE.CSV ends on a changed record); a held view
//! never changes.
use crate::export::{Export, Line, Rows, step};
use crate::{FileResult, Lend, Outcome, SECTOR};
use core::fmt::{self, Write};
use fpgamap::csv::fixed;
use fpgamap::fft::{self, Fft};
use fpgamap::fft_mcu::COLUMNS;
use fpgamap::fft_peaks::{self, PeakTable};
use fpgamap::fft_view::Trace;

/// The export file.
pub const NAME: &str = "FFT.CSV";
/// Bytes of every line of the file.
pub const ROW: usize = 32;
const _: () = assert!((SECTOR as usize).is_multiple_of(ROW));

/// What the lines are made from: copied from the view at the request, the columns checked against every pass.
#[derive(Clone, Copy)]
pub struct Head {
    /// The shown spectra's trace indices (`lanes` of them are used) and the view's Source option (the header names).
    lane: [u8; 2],
    lanes: u8,
    source: u8,
    /// Shown span in mHz.
    start_mhz: u64,
    stop_mhz: u64,
    /// The peak table of the first lane and its row count.
    table: PeakTable,
    rows: u8,
    /// Checksum of the shown columns at the request.
    sum: u32,
    /// dBV Unit on a channel source: levels are dBFS + `off` (tenths of a dB, per shown spectrum), the header names dBV.
    dbv: bool,
    off: [i32; 2],
}

impl Head {
    /// Lines of the file: header, the columns, the peak section (header + rows).
    fn lines(&self) -> usize {
        1 + COLUMNS + if self.rows > 0 { 1 + self.rows as usize } else { 0 }
    }
}

impl Head {
    /// The head of the view `f`: the shown spectra (CH1+CH2 = every channel that is on and has a run, the screen's lanes,
    /// else trace 0), the shown span, the peak table of the first lane. None = no spectrum shown (FFT off, no run).
    fn new(
        f: Option<Fft>,
        rate_milli_sps: u64,
        ch_on: [bool; 2],
        off: [i32; 2],
        traces: &[Trace; 2],
    ) -> Option<Head> {
        let f = f.filter(|f| f.on)?;
        let mut lane = [0u8; 2];
        let mut lanes = 0;
        for i in 0..2 {
            if traces[i].is_valid() && if f.source.is_both() { ch_on[i] } else { i == 0 } {
                lane[lanes] = i as u8;
                lanes += 1;
            }
        }
        if lanes == 0 {
            return None;
        }
        let (start_mhz, stop_mhz) = fft::range_milli_hz(&f, rate_milli_sps);
        let table = fft_peaks::build(&traces[lane[0] as usize], &f, rate_milli_sps);
        let mut head = Head {
            lane,
            lanes: lanes as u8,
            source: f.source.option(),
            start_mhz,
            stop_mhz,
            table,
            rows: table.len(),
            sum: 0,
            dbv: false,
            off: [0; 2],
        };
        if f.dbv && !f.source.is_math() {
            // the lane's channel as the header names it
            head.dbv = true;
            head.off = [0, 1]
                .map(|k| off[if head.source > 2 { head.lane[k] } else { head.source } as usize]);
        }
        head.sum = checksum(traces, &head);
        Some(head)
    }
}

/// The export: its head is what the lines are made from.
pub type FftCsvIo = Export<Head>;

impl Default for FftCsvIo {
    fn default() -> Self {
        Self::new()
    }
}

/// Level of column `c` of a trace in tenths of a dBFS; None = at the code floor.
#[inline(never)]
fn level(t: &Trace, c: usize) -> Option<i32> {
    t.dbfs_code(c).map(|code| fft::code_db_tenths(code as i16))
}

/// Checksum of the shown columns of the lanes.
fn checksum(traces: &[Trace; 2], h: &Head) -> u32 {
    let mut s = 0x9E37_79B9u32;
    for &i in &h.lane[..h.lanes as usize] {
        for c in 0..COLUMNS {
            s = s.rotate_left(5) ^ traces[i as usize].code(c) as u32;
        }
    }
    s
}

/// Line `r` of the file as its `ROW` bytes (`fixed` = fpgamap::csv::fixed: mHz as Hz with 3 decimals, tenths of a dB with 1).
fn line(out: &mut [u8], r: usize, h: &Head, traces: &[Trace; 2]) {
    let mut l = Line::new(ROW);
    let lanes = &h.lane[..h.lanes as usize];
    let unit = if h.dbv { "dBV" } else { "dBFS" };
    let _ = (|| -> fmt::Result {
        if r == 0 {
            l.write_str("Hz")?;
            for &i in lanes {
                // CH1+CH2 (option 3) names the lane's channel, else the view's source
                l.write_str(",")?;
                l.write_str(
                    ["CH1", "CH2", "Math"][if h.source > 2 { i } else { h.source }.min(2) as usize],
                )?;
                l.write_str(" ")?;
                l.write_str(unit)?;
            }
        } else if r <= COLUMNS {
            fixed(&mut l, fft_peaks::centre((r - 1) as u16, h.start_mhz, h.stop_mhz) as i64, 3, 3)?;
            for (k, &i) in lanes.iter().enumerate() {
                l.write_str(",")?;
                if let Some(t) = level(&traces[i as usize], r - 1) {
                    fixed(&mut l, i64::from(t + h.off[k]), 1, 1)?;
                }
            }
        } else if r == COLUMNS + 1 {
            l.write_str("Peak,Hz,")?;
            l.write_str(unit)?;
        } else if let Some((mhz, t)) = h.table.row(r - COLUMNS - 2, h.start_mhz, h.stop_mhz) {
            fixed(&mut l, (r - COLUMNS - 1) as i64, 0, 0)?;
            l.write_str(",")?;
            fixed(&mut l, mhz as i64, 3, 3)?;
            l.write_str(",")?;
            fixed(&mut l, i64::from(t + h.off[0]), 1, 1)?;
        }
        Ok(())
    })();
    l.finish(true, out);
}

impl FftCsvIo {
    pub const fn new() -> Self {
        let head = Head {
            lane: [0; 2],
            lanes: 0,
            source: 0,
            start_mhz: 0,
            stop_mhz: 0,
            table: PeakTable::EMPTY,
            rows: 0,
            sum: 0,
            dbv: false,
            off: [0; 2],
        };
        Export::with_head(NAME, head)
    }

    /// Start the export of the shown FFT view `f` (the shadow's view config) at `rate_milli_sps` (the shown setup's
    /// acq::Acq::rate_milli_sps), `ch_on` = the shown setup's channel enables. The outcome at once when it cannot start:
    /// "Busy" (an export runs), "No data" (FFT off, no spectrum shown). `off` = dBV - dBFS per channel in tenths
    /// (`ui::fft_label::level_offset_tenths` of the shown range and probe), used only in the dBV Unit.
    pub fn request(
        &mut self,
        f: Option<Fft>,
        rate_milli_sps: u64,
        ch_on: [bool; 2],
        off: [i32; 2],
        traces: &[Trace; 2],
        ms: u32,
    ) -> Option<Outcome> {
        let refuse = if !self.idle() {
            Some(FileResult::Busy)
        } else {
            match Head::new(f, rate_milli_sps, ch_on, off, traces) {
                Some(head) => {
                    self.head = head;
                    None
                }
                None => Some(FileResult::NoData),
            }
        };
        self.start(ms, refuse)
    }

    /// One pass: a changed view or the save deadline ends the export early, else one skeleton step (one cluster).
    /// Some = the export ended.
    pub fn poll<D: Lend>(
        &mut self,
        drive: &mut D,
        traces: &[Trace; 2],
        ms: u32,
    ) -> Option<Outcome> {
        if self.idle() {
            return None;
        }
        let end = self.overdue(ms).or_else(|| {
            (self.save.holds() && checksum(traces, &self.head) != self.head.sum)
                .then_some(FileResult::NoData)
        });
        let head = &self.head;
        let line = &mut |r: usize, dst: &mut [u8]| line(dst, r, head, traces);
        let mut text = Rows { row: ROW, lines: head.lines(), line };
        step(&mut self.save, drive, ms, end, &mut text)
    }
}
