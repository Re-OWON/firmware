//! Measure > FFT page 3 Export: the held FFT view as FFT.CSV in the drive root. The text is made
//! from what the screen shows and nothing else (no FFT run): the view columns of the shown trace(s)
//! up to half the sample rate and the peak table of the label. Every line is exactly `SHORT_ROW`
//! bytes (the two header lines without padding, CRLF ended), so the length is known at the open.
//! The layout sample and the level units are in README.md, section "fft_csv".
use crate::export::{Export, Layout, Line, MAX_ROW, Pad, Rows, SHORT_ROW, step};
use crate::{FileName, FileResult, Lend, Outcome};
use core::fmt::{self, Write};
use scope_core::fft::{self, Fft, Source, Unit};
use scope_core::fft_mcu::Columns;
use scope_core::fft_peaks::{self, PeakTable};
use scope_core::fft_view::Trace;
use scope_core::text::rounded;

/// The export file.
const NAME: FileName = FileName::Fft;

/// The channel a spectrum column is named after.
#[derive(Clone, Copy)]
enum Channel {
    Ch1,
    Ch2,
    Math,
}

impl Channel {
    const fn name(self) -> &'static str {
        match self {
            Channel::Ch1 => "CH1",
            Channel::Ch2 => "CH2",
            Channel::Math => "Math",
        }
    }
}

/// The FFT view of an export as the screen has it.
#[derive(Clone, Copy)]
pub struct Shown {
    /// None = no spectrum is shown.
    pub view: Option<Fft>,
    pub rate_milli_sps: u64,
    pub ch_on: [bool; 2],
    /// Per channel dBV - dBFS in tenths and the probe's unit
    /// (`scope_core::fft::level_offset_tenths` of the shown range and probe), used only in the dBV
    /// Unit.
    pub scale: [Scale; 2],
    /// The signal is cut at the end of its range: the file has the columns and no peaks.
    pub too_large: bool,
}

/// What the lines are made from: copied from the view at the request, the columns checked against
/// every pass.
#[derive(Clone, Copy)]
pub struct Head {
    /// The shown spectra's trace indices (`lanes` of them are used) and their channel names.
    lane: [u8; 2],
    lanes: u8,
    channel: [Channel; 2],
    /// The view columns and the sample rate their frequencies come from.
    view: Columns,
    rate_milli_sps: u64,
    /// The peak table of the first lane and its row count.
    table: PeakTable,
    rows: u8,
    /// Checksum of the shown columns at the request.
    sum: u32,
    /// Per shown spectrum: levels are dBFS + `off_tenths`, the header names `unit`. dBFS with no
    /// offset, or in the dBV Unit on a channel source the scale of the lane's channel.
    scale: [Scale; 2],
}

/// The level scale of a channel in the dBV Unit (`ui::fft_label::LevelScale`: the fw makes it from
/// the shown range and probe): dBV - dBFS in tenths of a dB, and the unit's name ("dBV", "dBA" for
/// a current probe).
#[derive(Clone, Copy)]
pub struct Scale {
    pub off_tenths: i32,
    pub unit: &'static str,
}

/// The levels as the file takes them: dBFS.
const DBFS: Scale = Scale { off_tenths: 0, unit: "dBFS" };

impl Head {
    /// Lines of the file: header, the columns, the peak section (header + rows).
    fn lines(&self) -> usize {
        let [_, peaks] = self.heads();
        peaks + if self.rows > 0 { 1 + self.rows as usize } else { 0 }
    }

    /// The header lines: of the columns, of the peak table.
    fn heads(&self) -> [usize; 2] {
        [0, self.view.shown() + 1]
    }
}

impl Head {
    /// The head of the view `f`: the shown spectra (CH1+CH2 = every channel that is on and has a
    /// run, the screen's lanes, else trace 0), the shown span, the peak table of the first lane.
    /// None = no spectrum shown (FFT off, no run).
    fn new(shown: &Shown, traces: &[Trace; 2]) -> Option<Head> {
        let Shown { rate_milli_sps, ch_on, scale, .. } = *shown;
        let f = shown.view.filter(|f| f.on)?;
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
        let table = fft_peaks::build(&traces[lane[0] as usize], &f, rate_milli_sps);
        let mut head = Head {
            lane,
            lanes: lanes as u8,
            channel: [0, 1].map(|k| match f.source {
                Source::Ch2 => Channel::Ch2,
                Source::Math => Channel::Math,
                // CH1+CH2: each lane is its own channel's spectrum
                Source::Both { .. } if lane[k] == 1 => Channel::Ch2,
                Source::Ch1 | Source::Both { .. } => Channel::Ch1,
            }),
            view: fft::columns(&f),
            rate_milli_sps,
            table,
            rows: if shown.too_large { 0 } else { table.len() },
            sum: 0,
            scale: [DBFS; 2],
        };
        if f.unit == Unit::DbV && !f.source.is_math() {
            // the lane's channel as the header names it dBV is never set on Math (guard above), so
            // the column is CH1 or CH2
            head.scale = head.channel.map(|c| scale[usize::from(matches!(c, Channel::Ch2))]);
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

/// Checksum of the shown columns of the lanes. The multiply keeps equal changes in two columns from
/// cancelling.
fn checksum(traces: &[Trace; 2], h: &Head) -> u32 {
    let mut s = 0x9E37_79B9u32;
    for &i in &h.lane[..h.lanes as usize] {
        for c in 0..h.view.shown() {
            s = (s.rotate_left(5) ^ traces[i as usize].code(c) as u32).wrapping_mul(0x9E37_79B1);
        }
    }
    s
}

/// Line `r` of the file: `SHORT_ROW` bytes, a header line (`Head::heads`) its text only (`fixed` =
/// scope_core::text::rounded: mHz as Hz with 3 decimals, tenths of a dB with 1).
fn line(out: &mut [u8; MAX_ROW], r: usize, h: &Head, traces: &[Trace; 2]) -> usize {
    let mut l = Line::new(SHORT_ROW);
    let lanes = &h.lane[..h.lanes as usize];
    let heads = h.heads();
    let [_, peaks] = heads;
    let fits = (|| -> fmt::Result {
        if r == 0 {
            l.write_str("Hz")?;
            for (k, c) in h.channel[..lanes.len()].iter().enumerate() {
                l.write_str(",")?;
                l.write_str(c.name())?;
                l.write_str(" ")?;
                l.write_str(h.scale[k].unit)?;
            }
        } else if r < peaks {
            rounded(&mut l, h.view.centre_milli_hz(r - 1, h.rate_milli_sps) as i64, 3, 3)?;
            for (k, &i) in lanes.iter().enumerate() {
                l.write_str(",")?;
                if let Some(t) = level(&traces[i as usize], r - 1) {
                    rounded(&mut l, i64::from(t + h.scale[k].off_tenths), 1, 1)?;
                }
            }
        } else if r == peaks {
            l.write_str("Peak,Hz,")?;
            l.write_str(h.scale[0].unit)?;
        } else if let Some(p) = h.table.row(r - peaks - 1) {
            rounded(&mut l, (r - peaks) as i64, 0, 0)?;
            l.write_str(",")?;
            rounded(&mut l, p.milli_hz as i64, 3, 3)?;
            l.write_str(",")?;
            rounded(&mut l, i64::from(p.tenth_db + h.scale[0].off_tenths), 1, 1)?;
        }
        Ok(())
    })();
    // a row that does not fit is cut by `finish` (CRLF kept); no spectrum has such a value
    debug_assert!(fits.is_ok(), "FFT row does not fit");
    l.finish(if heads.contains(&r) { Pad::None } else { Pad::Left }, out)
}

impl FftCsvIo {
    pub const fn new() -> Self {
        let head = Head {
            lane: [0; 2],
            lanes: 0,
            channel: [Channel::Ch1; 2],
            view: Columns::NONE,
            rate_milli_sps: 0,
            table: PeakTable::EMPTY,
            rows: 0,
            sum: 0,
            scale: [DBFS; 2],
        };
        Export::with_head(NAME, head)
    }

    /// Start the export of the shown FFT view `f` (the take-run's view config) at `rate_milli_sps`
    /// (the shown setup's acq::AcqDerived::rate_milli_sps), `ch_on` = the shown setup's channel
    /// enables. The outcome at once when it cannot start:
    /// "Busy" (an export runs), "No data" (FFT off, no spectrum shown).
    pub fn request(&mut self, shown: &Shown, traces: &[Trace; 2], ms: u32) -> Option<Outcome> {
        let refuse = if !self.idle() {
            Some(FileResult::Busy)
        } else {
            match Head::new(shown, traces) {
                Some(head) => {
                    self.head = head;
                    None
                }
                None => Some(FileResult::NoData),
            }
        };
        self.start(ms, refuse)
    }

    /// One pass: a changed view or the save deadline ends the export early, else one skeleton step
    /// (one cluster). Some = the export ended.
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
        let line = &mut |r: usize, dst: &mut [u8; MAX_ROW]| line(dst, r, head, traces);
        let layout = Layout { row: SHORT_ROW, lines: head.lines(), heads: &head.heads() };
        let mut text = Rows { layout, line };
        step(&mut self.save, drive, ms, end, &mut text)
    }
}
