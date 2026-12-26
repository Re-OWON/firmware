//! Measure > Decode > page 2 Export: the decode event list of the held record as DECODE.CSV in the
//! drive root (scope_core::decode::table::CSV_HEADER, then one `csv_entry` per entry; CRLF ended
//! here).
//!
//! The list is paged by re-decode (scope_core::decode::job::DecodeJob::set_page: one job page of
//! MAX_ENTRIES entries at a time, 0 B of list storage), so the export writes page by page and never
//! holds more than the page the job has. Every entry line is exactly `ROW` bytes (the entry number
//! is left-padded with spaces, which a reader's number parse
//! trims, so the Error column keeps its empty = no fault), the header line is its text only: the
//! file length is known before the
//! first cluster (FileSave::open asks `Source::len` once) without a counting pass over every page,
//! and the clusters (SECTOR bytes = MAX_ENTRIES rows) line up with the job pages: file line r (0 =
//! the header) is entry r - 1 and starts less than one row before r x `ROW`, so cluster c > 0 holds
//! the end of entry 64c - 1, the entries 64c .. 64c + 62 and the start of entry 64c + 63. All but
//! the first lie in job page c; the first is the last entry of page c - 1: its line is formatted
//! with page c - 1 and kept (`carry`, one line) for the next cluster.
//!
//! One step per main-loop pass (the FileSave skeleton: lend, replace, one cluster a pass): before
//! each `poll` the job's page for the cluster the skeleton writes next is asked and awaited
//! (`DecodeCsvIo::poll`); a changed record or other decode options (`DecodeJob::list_id` differs
//! from the request's), no page for `PAGE_WAIT_MS`, or `crate::SAVE_DEADLINE_MS` ends the save
//! early (file removed, note), as the CSV save. The list holds at most `PAGES` x MAX_ENTRIES
//! entries; the rest of a longer record are counted, not exported.
use crate::export::{Export, Layout, Line, LineMaker, MAX_ROW, Pad, step};
use crate::{FileResult, Lend, Outcome, SECTOR, Source};
use core::fmt::Write;
use fat::Sector;
use scope_core::decode::job::DecodeJob;
use scope_core::decode::list::{Entry, MAX_ENTRIES};
use scope_core::decode::table::PAGES;
use scope_core::decode::{
    self,
    menu::{DecodeOptions, Format, PackedOptions},
};
use scope_core::setup::Setup;

/// The export file (one name: the list of the shown record).
pub const NAME: &str = "DECODE.CSV";
/// Bytes of every line of the file.
pub const ROW: usize = MAX_ROW;
/// Bytes of the line end `Line::finish` writes.
const CRLF: usize = 2;
const LINES: usize = SECTOR as usize / ROW;
const _: () = assert!(LINES == MAX_ENTRIES && (SECTOR as usize).is_multiple_of(ROW));
/// Longest wait for one page of the job (re-decode of the held record, the list key kept).
pub const PAGE_WAIT_MS: u32 = 15_000;
/// Entries one export lists at most (the job's page count).
pub const MAX_LISTED: u16 = PAGES * MAX_ENTRIES as u16;

/// What the rows are made from: copied from the record at the request, checked against every page.
#[derive(Clone, Copy)]
struct Head {
    /// The list's record and decode options (None: no request yet).
    id: Option<(u32, PackedOptions)>,
    /// Entries exported (the list's total, at most `MAX_LISTED`) and the total the job counted.
    listed: u16,
    total: u16,
    rate_milli_sps: u64,
    /// Record sample of entry sample 0 (decode::job::Page::offset).
    offset: u32,
    /// The trigger's record sample (acq::AcqDerived::trig_sample): time zero.
    trig_sample: i32,
    format: Format,
}

/// The export: its head is what the rows are made from, plus the page wait and the carried line.
pub type DecodeCsvIo = Export<State>;

pub struct State {
    request: Head,
    /// The line of the first entry of the next cluster (formatted with the previous page).
    carry: [u8; ROW],
    /// The cluster `poll` waits for and since when (the page wait).
    at: u32,
    at_ms: u32,
}

impl Default for DecodeCsvIo {
    fn default() -> Self {
        Self::new()
    }
}

/// The header line: the column names, CRLF.
fn header_line(out: &mut [u8; MAX_ROW]) -> usize {
    let mut l = Line::new(ROW);
    let _ = l.write_str(decode::table::CSV_HEADER);
    l.finish(Pad::None, out)
}

/// Entry `number` (0-based) as its `ROW`-byte line: `csv_entry` (the Time from record sample
/// `offset + start`), the index left-padded with spaces. A row longer than `ROW` (no real entry:
/// the longest is ~57 bytes) is cut and CRLF ended.
fn entry_line(out: &mut [u8; MAX_ROW], number: u16, e: &Entry, h: &Head) -> usize {
    let mut l = Line::new(ROW);
    let _ = decode::table::csv_entry(
        &mut l,
        number,
        e,
        h.offset,
        h.format,
        h.trig_sample,
        h.rate_milli_sps,
    );
    l.finish(Pad::Left, out)
}

/// The file text for the skeleton (FileSave::poll lends the cluster and calls `fill` inside the
/// lend).
struct Text<'a> {
    job: &'a DecodeJob,
    head: &'a Head,
    carry: &'a mut [u8; ROW],
}

impl Text<'_> {
    fn layout(&self) -> Layout<'static> {
        Layout { row: ROW, lines: 1 + usize::from(self.head.listed), heads: &[0] }
    }
}

impl Source for Text<'_> {
    fn len(&mut self) -> u32 {
        (decode::table::CSV_HEADER.len() + CRLF + usize::from(self.head.listed) * ROW) as u32
    }

    fn fill(&mut self, cluster: u32, out: &mut Sector) -> usize {
        let first = cluster as usize * LINES;
        let page = self.job.page().filter(|p| p.first as usize == cluster as usize * MAX_ENTRIES);
        let (head, carry) = (self.head, &self.carry);
        let line: &mut LineMaker = &mut |r, dst| {
            if r == 0 {
                header_line(dst)
            } else if r == first {
                *dst = **carry;
                ROW
            } else if let Some(e) = page.and_then(|p| p.entries.get(r - 1 - p.first as usize)) {
                entry_line(dst, (r - 1) as u16, e, head)
            } else {
                // not reachable (`poll` lends only with the page loaded): a blank row, CRLF ended
                debug_assert!(false, "a row of a page that is not loaded");
                Line::new(ROW).finish(Pad::Left, dst)
            }
        };
        let n = self.layout().fill(out, cluster, line);
        // the next cluster's first line: the last entry of this page
        let next = first + LINES - 1;
        if next < head.listed as usize {
            if let Some(e) = page.and_then(|p| p.entries.get(LINES - 1)) {
                entry_line(self.carry, next as u16, e, head);
            }
        }
        n
    }
}

impl DecodeCsvIo {
    pub const fn new() -> Self {
        let head = Head {
            id: None,
            listed: 0,
            total: 0,
            rate_milli_sps: 0,
            offset: 0,
            trig_sample: 0,
            format: Format::Hex,
        };
        Export::with_head(NAME, State { request: head, carry: [0; ROW], at: 0, at_ms: 0 })
    }

    /// Start the export of the list `job` shows (its page is done) in the Format of `options`;
    /// `setup` = the shown acquisition (time zero). The outcome at once when it cannot start:
    /// "Busy" (an export runs), "No list" (no done list or no entries), "No data" (nothing
    /// started).
    pub fn request(
        &mut self,
        job: &DecodeJob,
        options: DecodeOptions,
        shown: Option<(&Setup, i16)>,
        ms: u32,
    ) -> Option<Outcome> {
        let refuse = if !self.idle() {
            Some(FileResult::Busy)
        } else if let Some((setup, split)) = shown {
            match job.page().filter(|p| p.total > 0) {
                Some(p) => {
                    self.head.request = Head {
                        id: job.list_id(),
                        listed: p.total.min(MAX_LISTED),
                        total: p.total,
                        rate_milli_sps: p.rate_milli_sps,
                        offset: p.offset,
                        trig_sample: setup.record_acq(split).derive().trig_sample,
                        format: decode::menu::format(options),
                    };
                    (self.head.at, self.head.at_ms) = (0, ms);
                    None
                }
                None => Some(FileResult::NoList),
            }
        } else {
            Some(FileResult::NoData)
        };
        self.start(ms, refuse)
    }

    /// One pass: the page of the cluster the skeleton writes next asked of the job and awaited (the
    /// skeleton polls only with it loaded), then one skeleton step. Some = the export ended.
    pub fn poll<D: Lend>(
        &mut self,
        drive: &mut D,
        job: &mut DecodeJob,
        ms: u32,
    ) -> Option<Outcome> {
        if self.idle() {
            return None;
        }
        let mut end = self.overdue(ms);
        if end.is_none() && self.save.holds() {
            let c = self.save.next_cluster();
            if c != self.head.at {
                (self.head.at, self.head.at_ms) = (c, ms);
            }
            end = if ms.wrapping_sub(self.head.at_ms) > PAGE_WAIT_MS {
                // the listed record is still there: the page was late, a retry can work
                Some(if job.lists() { FileResult::Busy } else { FileResult::NoData })
            } else {
                match self.page_for(job, c) {
                    Page::Ready => None,
                    Page::Wait => return None,
                    Page::Changed => Some(FileResult::NoData),
                }
            };
        }
        let st = &mut self.head;
        let cut = st.request.listed < st.request.total;
        let mut text = Text { job, head: &st.request, carry: &mut st.carry };
        let mut o = step(&mut self.save, drive, ms, end, &mut text)?;
        if cut && o.note == FileResult::Saved {
            o.note = FileResult::ListCut;
        }
        Some(o)
    }

    /// The job's page for cluster `c`: asked (a different page re-decodes), `Ready` when it is the
    /// done one of this record.
    fn page_for(&self, job: &mut DecodeJob, c: u32) -> Page {
        let head = &self.head.request;
        // the last cluster of a full list holds only the carried line
        if c as usize * MAX_ENTRIES >= head.listed as usize {
            return Page::Ready;
        }
        if !job.set_page(c as u8) {
            return Page::Wait;
        }
        match job.page() {
            Some(p) if p.first as usize == c as usize * MAX_ENTRIES => {
                if job.list_id() == head.id {
                    Page::Ready
                } else {
                    Page::Changed
                }
            }
            _ => Page::Wait,
        }
    }
}

enum Page {
    Ready,
    Wait,
    Changed,
}
