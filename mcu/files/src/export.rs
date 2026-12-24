//! The one fixed-row export path of DECODE.CSV, BODE.CSV and FFT.CSV (`decode_csv`, `bode_csv`, `fft_csv`): every line of
//! such a file is exactly `row` bytes, so the length is known at the open and a cluster holds `SECTOR / row` lines. This
//! module owns what the three exports share: the request (accept or refuse with a note), the end-of-save checks and the
//! outcome (`poll`), the line buffer (`Line`) and the cluster fill loop (`fill_lines`, `Rows`). A kind keeps only its
//! head (what the lines are made from) and its line maker.
use crate::{FileResult, FileSave, Lend, Outcome, Pass, SECTOR, SaveTail, Source};
use core::fmt::{self, Write};
use fat::Sector;

/// Line length of the bode and fft files (decode has its own, longer row).
pub const SHORT_ROW: usize = 32;
const _: () = assert!((SECTOR as usize).is_multiple_of(SHORT_ROW));

/// An export: the save skeleton (its start time is the save deadline's) and the kind's `head`.
pub struct Export<H> {
    pub(crate) save: FileSave,
    pub(crate) head: H,
}

impl<H> Export<H> {
    pub const fn with_head(name: &'static str, head: H) -> Self {
        Export { save: FileSave::new(name), head }
    }

    /// No export, read-in or partial-file removal runs.
    #[inline(always)] // per-pass reads of pass_files / pass_power (hot calls), tiny
    pub fn idle(&self) -> bool {
        self.save.idle()
    }

    /// The save's skeleton (`FileSave::cut` before a power-off or restart).
    pub fn file_save(&self) -> &FileSave {
        &self.save
    }

    /// Progress bar percent of the export; None when idle.
    #[inline(always)]
    pub fn percent(&self) -> Option<u8> {
        self.save.percent()
    }

    /// Accept the request (`refuse` None: the lines are made in the write steps, the data is "in" at once) or refuse it
    /// with the note as the outcome at once.
    pub(crate) fn start(&mut self, ms: u32, refuse: Option<FileResult>) -> Option<Outcome> {
        start(&mut self.save, ms, refuse)
    }

    /// The save deadline: Busy while the save holds its source past `SAVE_DEADLINE_MS`.
    pub(crate) fn overdue(&self, ms: u32) -> Option<FileResult> {
        overdue(&self.save, ms)
    }
}

/// `Export::overdue` once for every head (not generic).
#[inline(never)]
fn overdue(save: &FileSave, ms: u32) -> Option<FileResult> {
    (save.holds() && fpgamap::csv::save_overdue(save.started_ms(), ms)).then_some(FileResult::Busy)
}

fn start(save: &mut FileSave, ms: u32, refuse: Option<FileResult>) -> Option<Outcome> {
    if let Some(note) = refuse {
        // a refused request leaves the export that may be running as it was (start time, lend deadline, name, step)
        return Some(Outcome::new(note, save.name(), ms, ms, SaveTail::Bytes(0)));
    }
    save.begin(save.name(), ms);
    save.source();
    save.open();
    None
}

/// A kind's pass after its early-end check: `end` = Some(note) ends the save now (a changed source or the deadline), else
/// one skeleton step (one cluster). Some = the export ended.
#[inline(never)]
pub(crate) fn step<D: Lend>(
    save: &mut FileSave,
    drive: &mut D,
    ms: u32,
    end: Option<FileResult>,
    src: &mut dyn Source,
) -> Option<Outcome> {
    if let Some(note) = end {
        // a file of this export is removed in a later granted lend (the outcome comes then), else the outcome now
        if !save.abandon(note) {
            return Some(done(save, note, ms, 0));
        }
    }
    match save.poll(drive, ms, src) {
        Pass::Pending | Pass::Abandoned => None,
        Pass::End { note, len } => Some(done(save, note, ms, len)),
    }
}

fn done(save: &mut FileSave, note: FileResult, ms: u32, len: u32) -> Outcome {
    save.end();
    save.outcome(note, ms, SaveTail::Bytes(len))
}

/// A fixed line buffer of `row` bytes; a write that does not fit is an error (nothing of it is written).
pub(crate) struct Line {
    pub(crate) b: [u8; 64],
    pub(crate) n: usize,
    row: usize,
}

impl Write for Line {
    // out of line: the kinds write a dozen pieces a line, one copy of the bounds checks and panic paths (cold slow zone)
    #[inline(never)]
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.n + s.len();
        if end > self.row {
            return Err(fmt::Error);
        }
        self.b[self.n..end].copy_from_slice(s.as_bytes());
        self.n = end;
        Ok(())
    }
}

impl Line {
    pub(crate) fn new(row: usize) -> Self {
        Line { b: [0; 64], n: 0, row }
    }

    /// What is written from `from` on, right-aligned in `width` bytes (spaces left of it).
    #[inline(never)] // cold, a few call sites share one copy
    pub(crate) fn align_right(&mut self, from: usize, width: usize) {
        let len = self.n - from;
        if len < width {
            self.b.copy_within(from..self.n, from + width - len);
            self.b[from..from + width - len].fill(b' ');
            self.n = from + width;
        }
    }

    /// The row to `out`: the text (a longer one is cut to leave room), the spaces (left of the text when `left`, else right
    /// of it), CRLF.
    #[inline(never)] // cold, a few call sites share one copy
    pub(crate) fn finish(&mut self, left: bool, out: &mut [u8]) {
        let end = self.row - 2;
        self.n = self.n.min(end);
        if left {
            self.align_right(0, end);
        } else {
            self.b[self.n..end].fill(b' ');
        }
        self.b[end..self.row].copy_from_slice(b"\r\n");
        out[..self.row].copy_from_slice(&self.b[..self.row]);
    }
}

/// The lines `r` of cluster `cluster` (file lines `lines` in all, `row` bytes each) made by `line(r, row bytes)`: the
/// bytes written.
pub(crate) fn fill_lines(
    out: &mut Sector,
    cluster: u32,
    row: usize,
    lines: usize,
    line: &mut dyn FnMut(usize, &mut [u8]),
) -> usize {
    let per = SECTOR as usize / row;
    let mut n = 0;
    for s in 0..per {
        let r = cluster as usize * per + s;
        if r >= lines {
            break;
        }
        line(r, &mut out[s * row..(s + 1) * row]);
        n += row;
    }
    n
}

/// The file text of a kind whose lines come from one function of the line number.
pub(crate) struct Rows<'a> {
    pub(crate) row: usize,
    pub(crate) lines: usize,
    pub(crate) line: &'a mut dyn FnMut(usize, &mut [u8]),
}

impl Source for Rows<'_> {
    fn len(&mut self) -> u32 {
        (self.lines * self.row) as u32
    }

    fn fill(&mut self, cluster: u32, out: &mut Sector) -> usize {
        fill_lines(out, cluster, self.row, self.lines, self.line)
    }
}
