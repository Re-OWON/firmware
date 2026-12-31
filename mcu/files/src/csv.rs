//! Save -> File -> Wave csv: WAVE<n>.CSV in the drive root (names wave1..8, kept compatible with
//! the original firmware), text = crate::csv_text of one read-out record of the source channel. Two
//! paths, one text format (crate::csv_text::Csv): whole record (depth K32 / K64, record held and
//! taken: every written sample of the source lane; a cut deep / held roll record its written part;
//! streamed by crate::csv_text::RecordExport) and display window (every other save: at most WIN_MAX
//! read-out points). A Peak-detect record gives two rows per (min, max) pair in both paths: the
//! minimum, then the maximum half the pair's time later. This file reads the record in (`Source`);
//! the write steps, the lend and the early end are the `FileSave` skeleton.

use crate::csv_text::{Csv, RecordExport, RowCursor};
use crate::{FileName, FileResult, FileSave, Lend, Outcome, Pass, SaveTail, Source};
use fat::Sector;
use fpgamap::Bus;
use scope_core::acq::READY_BASE_MS;
use scope_core::channel::ChannelId;
use scope_core::measure;
use scope_core::readout::{Claim, Holder, ReadOut};
use scope_core::record_view::RecordView;
use scope_core::setup::Setup;
use scope_core::user::{Probe, ProbeUnit};

// Popping one lane and releasing is enough: the file has the bytes of the RDUMP? dump of that lane.
// The record of a running acquisition = the screen window (window.rs).
//
// A whole-record take pops the source lane alone for the whole record (the other lane's FIFO is
// full and stalled, as the take-run's per-lane measure reads), and K64 reads its 65536 samples
// through the 0xFFFF win_len row (the fetch does not stop at the end of the window; see
// scope_core::take::record_window).

// READY deadline of the save: the setup's Acq::ready_deadline_ms (3 s + one record time, at most 60
// s). The slowest non-roll AUTO timebase is 20 ms/div (a record of ~13 div x timebase, well below
// the 3 s); Normal / Single (non-roll at every timebase) wait for a trigger event and then for the
// rest of one record, so a save at a slow timebase waits up to one record time; a roll record
// (AUTO, from 50 ms/div) is READY at once (it reads the filling record). A running record whose
// time is over the cap (`Acq::record_exceeds_ready_cap`) waits READY_BASE_MS only and ends
// StopFirst.

/// What one press of Save saves (`CsvIo::request`).
pub struct Wanted<'a> {
    /// The file: WAVE<number + 1>.CSV.
    pub number: u8,
    /// The source channel.
    pub ch: ChannelId,
    /// The channel's probe.
    pub probe: Probe,
    /// The setup of the running acquisition; None: no clean-image acquisition.
    pub setup: Option<&'a Setup>,
    /// The last measure step of the channel (header values).
    pub meas: Option<measure::Update>,
}

/// The record a save in flight reads: from CMD_TAKE until the save ends (`CsvIo::finish`).
struct Taken {
    /// The Csv claim of the read-out arbiter (it owns the window-code buffer the rows come from):
    /// the whole save.
    claim: Claim<'static>,
    /// The acquisition setup the header and `rows` come from (another setup before READY = 'No
    /// data').
    setup: Setup,
    /// Record generation of the take (acquire::record_gen; start::same_record).
    gen: u32,
    /// The ms of CMD_TAKE: the READY deadline counts from it.
    ms: u32,
    /// Points / rows of the read-out window (zip: the points are (max, min) pairs; one row per
    /// pair, two with Peak detect).
    rows: crate::csv_text::WindowRows,
    /// The display window of this save (start::display_window): the window a partly written record
    /// is read through (stale part: crate::csv_text::WindowRows::mask), and the one the take
    /// writes.
    window: scope_core::window::Window,
    /// `window` is a roll window.
    roll: bool,
    /// The record is running (not held, not roll) and one record takes longer than the READY cap:
    /// the save waits `READY_BASE_MS` only (a record not yet read comes at once) and ends
    /// `StopFirst` when none does.
    stop_first: bool,
    /// Where the window of the take was placed (window::Place); `placed_part` places it again when
    /// the record has no trigger.
    at: scope_core::window::Place,
    /// The first `head` and the last `tail` read points of the window that hold stale data
    /// (`WindowRows::mask`; set by the read-in, 0 before).
    head: u32,
    tail: u32,
}

impl Taken {
    /// The rows of the window read in, as the file holds them: the Csv claim's buffer (the only
    /// claim that can write it, the Screen claim is refused) without the stale head and tail.
    fn view(&self) -> &[i8] {
        self.rows.valid_samples(self.claim.view(self.rows.rows), self.head, self.tail)
    }

    /// The record of this save is still the shown one (start::same_record: same setup, no restart /
    /// since the take).
    fn same(&self, setup: Option<&Setup>, rec: &RecordView) -> bool {
        scope_core::setup::same_record(&self.setup, self.gen, setup, rec.gen)
    }
}

pub struct CsvIo {
    save: FileSave,
    /// Some = a save is in flight.
    taken: Option<Taken>,
    csv: Csv<'static>,
    text: Text,
}

/// The file text of a save by its path.
enum Text {
    /// The display window: `Csv::samples` from the read-in of its rows (`RowCursor::EMPTY` before).
    Window(RowCursor),
    /// The whole record, read through the FIFO.
    Record(RecordExport),
}

impl Text {
    fn record(&self) -> Option<&RecordExport> {
        match self {
            Text::Record(record) => Some(record),
            Text::Window(_) => None,
        }
    }

    fn record_mut(&mut self) -> Option<&mut RecordExport> {
        match self {
            Text::Record(record) => Some(record),
            Text::Window(_) => None,
        }
    }
}

/// The file text for the skeleton, one cluster after the other: the window rows
/// (`RowCursor::fill_samples`) or the whole record (`RecordExport::fill`).
struct TextSource<'a, B> {
    fpga: &'a mut B,
    csv: &'a Csv<'a>,
    text: &'a mut Text,
}

impl<B: Bus> Source for TextSource<'_, B> {
    fn len(&mut self) -> u32 {
        // whole record: an upper bound, the file is cut to `written` at its end
        self.text.record().map_or_else(|| self.csv.len(), |rec| rec.max_len(self.csv))
    }
    fn written(&self) -> Option<u32> {
        self.text.record().and_then(|rec| rec.written())
    }
    fn fill(&mut self, _cluster: u32, out: &mut Sector) -> usize {
        // the skeleton asks for every cluster once, in file order; whole record: <= 1000 pops
        match self.text {
            Text::Record(record) => record.fill(&mut *self.fpga, self.csv, out),
            Text::Window(cursor) => cursor.fill_samples(self.csv, out),
        }
    }
}

impl Default for CsvIo {
    fn default() -> Self {
        Self::new()
    }
}

impl CsvIo {
    pub const fn new() -> Self {
        let csv = Csv {
            ch: ChannelId::Ch1,
            freq_milli_hz: None,
            period_ps: None,
            pkpk_uv: None,
            mean_uv: None,
            pos_uv: 0,
            probe: 10,
            amp: false,
            uv_per_code: 0,
            interval_ps: 0,
            samples: &[],
        };
        CsvIo {
            save: FileSave::new(FileName::Wave(0)),
            taken: None,
            csv,
            text: Text::Window(RowCursor::EMPTY),
        }
    }

    /// Progress bar percent of the save; None when idle. A whole record counts its rows: the file
    /// is opened longer than it gets, so its written share of clusters would stop short of 100.
    #[inline(always)] // tiny per-pass helper, kept inside its hot caller at opt-level z (hot calls)
    pub fn percent(&self) -> Option<u8> {
        let of_file = self.save.percent()?;
        Some(self.text.record().map_or(of_file, |rec| rec.percent()))
    }

    /// The save's text header, no rows (host tests: the file bytes against crate::csv_text).
    #[cfg(test)]
    pub(crate) fn text(&self) -> Csv<'static> {
        self.csv
    }

    /// The window rows of the claim (zeros until the read-in is done; empty for a whole record).
    #[cfg(test)]
    pub(crate) fn rows(&self) -> &[i8] {
        match (&self.text, &self.taken) {
            (Text::Window(_), Some(taken)) => taken.view(),
            _ => &[],
        }
    }

    /// Start the save `wanted` of the record `rec`, the rows read through a Csv claim of `readout`;
    /// an answer at once when nothing can be read.
    pub fn request<B: Bus>(
        &mut self,
        fpga: &mut B,
        readout: &'static ReadOut,
        wanted: &Wanted,
        rec: &RecordView,
        ms: u32,
    ) -> Option<Outcome> {
        let name = FileName::Wave(wanted.number);
        let Some(claim) = readout.claim(Holder::Csv) else {
            // a press while one runs gets a note (the running save answers when done).
            return Some(Outcome::new(FileResult::Busy, name, ms, ms, SaveTail::Bytes(0)));
        };
        self.save.begin(name, ms);
        let ch = wanted.ch;
        let Some(setup) = wanted.setup else {
            // no clean-image acquisition
            return Some(self.save.outcome(FileResult::NoData, ms, SaveTail::Bytes(0)));
        };
        if !setup.ch[ch.index()].on {
            return Some(self.save.outcome(FileResult::ChannelOff, ms, SaveTail::Bytes(0)));
        }
        let acq = setup.record_acq(rec.split);
        let window = scope_core::setup::display_window(setup, rec);
        let rows = crate::csv_text::window_rows(&acq, &window);
        // a running / held roll record is valid only up to TAKE_LEN, a held deep record cut by a
        // stop request only in its written part (TAKE_LEN / TAKE_START / TAKE_REF; read once READY
        // comes): the display window tells which of its rows are stale
        let roll = acq.roll(setup.sweep, setup.xy);
        let taken = self.taken.insert(Taken {
            claim,
            setup: *setup,
            gen: rec.gen,
            ms,
            rows,
            window,
            roll,
            stop_first: false,
            at: setup.place(rec),
            head: 0,
            tail: 0,
        });
        // VDIV_UV is at the BNC; the file is in probe-tip volts (header 'Probe attenuation').
        let probe = wanted.probe.factor();
        let vdiv =
            u64::from(scope_core::fe::vdiv_uv(setup.ch[ch.index()].range)) * u64::from(probe);
        let px = scope_core::fe::PX_PER_DIV as u64;
        let rate = acq.derive().rate_milli_sps();
        let meas = wanted.meas.as_ref();
        // as on the screen: no times of an alias, no levels of a cut channel
        let timed = meas.filter(|u| !u.aliased);
        let level = meas.filter(|u| !u.levels.at_rail());
        self.csv = Csv {
            ch,
            freq_milli_hz: timed.and_then(|u| u.freq_milli_hz(rate)),
            period_ps: timed.and_then(|u| u.period_ps(rate)),
            pkpk_uv: level
                .map(|u| measure::milli_code_to_uv(i64::from(u.levels.pkpk()) * 1000, vdiv)),
            // codes count from the screen centre; GND sits at code `pos` (1 px = 1 code, start.rs
            // Y_POS 0).
            mean_uv: level.map(|u| {
                measure::milli_code_to_uv(i64::from(u.mean_gnd_milli_code(setup, ch)), vdiv)
            }),
            pos_uv: i64::from(setup.ch[ch.index()].pos) * vdiv as i64 / px as i64,
            probe,
            amp: wanted.probe.unit() == ProbeUnit::A,
            uv_per_code: vdiv / px,
            interval_ps: rows.interval_ps,
            samples: &[],
        };
        // A held K32 / K64 record exports whole (crate::csv_text::RecordExport), every other save
        // the display window
        let held =
            rec.stopped || fpgamap::start::held(rec, setup, fpga.read_row(fpgamap::regs::STATUS));
        let deep = matches!(acq.depth, scope_core::acq::Depth::K32 | scope_core::acq::Depth::K64);
        taken.stop_first = !held && !roll && acq.record_exceeds_ready_cap();
        self.text = Text::Window(RowCursor::EMPTY);
        if deep && held {
            self.text = Text::Record(RecordExport::new(&acq, roll, ch));
            // one row = one sample (PEAK: the minimum or maximum of a pair)
            self.csv.interval_ps = crate::csv_text::record_interval_ps(&acq);
        }
        // a triggered hold with no record (FPGA stopped, no DONE record): 'No data' at once, no
        // take and no READY deadline; a held roll record (scan = roll of the setup, as start.rs
        // writes SCAN) is taken
        let took = match self.text.record_mut() {
            Some(record) => record.take(&mut *fpga, rec, &mut taken.claim),
            None => {
                // every take writes its own window: the display window as this save reads it
                fpgamap::window::write(&mut *fpga, &rows.take_window(&taken.window), taken.at);
                fpgamap::start::take_record(&mut *fpga, setup, rec, &mut taken.claim)
            }
        };
        if !took {
            // no take
            return Some(self.finish(fpga, FileResult::NoData, ms, 0));
        }
        self.save.source();
        None
    }

    /// The end of a save: the take and the claim released; idle; the outcome.
    fn finish<B: Bus>(&mut self, fpga: &mut B, note: FileResult, ms: u32, len: u32) -> Outcome {
        self.end_take(fpga);
        self.save.end();
        self.taken = None;
        self.save.outcome(note, ms, SaveTail::Bytes(len))
    }

    /// A whole-record export's take released (once); every take writes its own window, so none is
    /// written back.
    fn end_take<B: Bus>(&mut self, fpga: &mut B) {
        if let Text::Record(record) = &mut self.text {
            if let Some(taken) = &mut self.taken {
                record.end(&mut *fpga, &mut taken.claim);
            }
            self.text = Text::Window(RowCursor::EMPTY);
        }
    }

    /// Early end of a save as `note` (record changed, save deadline): the take released (a
    /// window-path take still without READY, or a whole-record one); with no file of this save yet
    /// = `finish` at once; from Free / Write on = FileSave::abandon, the file removed in a later
    /// granted lend.
    #[inline(never)]
    fn end_early<B: Bus>(&mut self, fpga: &mut B, note: FileResult, ms: u32) -> Option<Outcome> {
        if self.save.reading() && self.text.record().is_none() {
            if let Some(taken) = &mut self.taken {
                fpgamap::window::release(&mut *fpga, &mut taken.claim);
            }
        }
        if !self.save.abandon(note) {
            return Some(self.finish(fpga, note, ms, 0));
        }
        self.end_take(fpga);
        None
    }

    /// No save, read-in or partial-file removal runs: `poll` has nothing to do.
    pub fn idle(&self) -> bool {
        self.save.idle()
    }

    /// The save's skeleton (`FileSave::cut` before a power-off or restart).
    pub fn file_save(&self) -> &FileSave {
        &self.save
    }

    pub fn poll<B: Bus, D: Lend>(
        &mut self,
        fpga: &mut B,
        ms: u32,
        drive: &mut D,
        setup: Option<&Setup>,
        rec: &RecordView,
    ) -> Option<Outcome> {
        // A whole-record save holds its take up to its last row; every pass until then first checks
        // that the held record is still the shown one (as `read_pass` does for the window path); a
        // save past SAVE_DEADLINE_MS ends 'Busy' the same way (no step holds the take for ever).
        // Remove holds none.
        if self.save.holds() {
            let same = self.taken.as_ref().is_some_and(|taken| taken.same(setup, rec));
            let note = if self.text.record().is_some() && !same {
                Some(FileResult::NoData)
            } else {
                crate::save_overdue(self.save.started_ms, ms).then_some(FileResult::Busy)
            };
            if let Some(note) = note {
                if let Some(o) = self.end_early(fpga, note, ms) {
                    return Some(o);
                }
                // FileSave Remove: its first lend try in this pass (below)
            }
        }
        if self.save.reading() {
            return self.read_pass(fpga, ms, setup, rec);
        }
        // the window rows come from the claim kept in `taken` (a whole record reads the FIFO)
        let samples = match (&self.text, &self.taken) {
            (Text::Window(_), Some(taken)) => taken.view(),
            _ => &[],
        };
        let csv = Csv { samples, ..self.csv };
        let mut text = TextSource { fpga: &mut *fpga, csv: &csv, text: &mut self.text };
        let pass = self.save.poll(drive, ms, &mut text);
        if !self.save.holds() {
            // every row read, or the lend deadline passed (the partial file is removed in a later
            // granted lend)
            self.end_take(fpga);
        }
        match pass {
            Pass::Pending | Pass::Abandoned => None,
            Pass::End { note, len } => Some(self.finish(fpga, note, ms, len)),
        }
    }

    /// One read-in step (steps 2 / W): READY, then the window rows; the rows in, or a whole record
    /// READY = FileSave::open.
    #[expect(
        clippy::question_mark,
        reason = "the let-else returns None on purpose at the same place as the take error branch below it; the form keeps both exits at one level"
    )]
    fn read_pass<B: Bus>(
        &mut self,
        fpga: &mut B,
        ms: u32,
        setup: Option<&Setup>,
        rec: &RecordView,
    ) -> Option<Outcome> {
        let Some(taken) = self.taken.as_mut() else {
            return Some(self.finish(fpga, FileResult::NoData, ms, 0)); // no take, no rows
        };
        let acq = taken.setup.record_acq(rec.split);
        let deadline = if taken.stop_first { READY_BASE_MS } else { acq.ready_deadline_ms() };
        let in_time = ms.wrapping_sub(taken.ms) < deadline;
        if let Some(record) = self.text.record_mut() {
            // whole record: READY of the take, then of the window on its written part
            // (`RecordExport::ready`)
            if record.ready(&mut *fpga, &self.csv, &mut taken.claim) {
                self.save.open();
            } else if !in_time {
                return Some(self.finish(fpga, FileResult::NoData, ms, 0));
            }
            return None;
        }
        if !taken.same(setup, rec) {
            // the acquisition restarted (another setup, or the same one: a new record) or stopped:
            // the take is stale.
            fpgamap::window::release(&mut *fpga, &mut taken.claim);
            return Some(self.finish(fpga, FileResult::NoData, ms, 0));
        }
        if !fpgamap::window::ready(&mut *fpga, &taken.claim) {
            if in_time {
                return None;
            }
            fpgamap::window::release(&mut *fpga, &mut taken.claim);
            let note = if taken.stop_first { FileResult::StopFirst } else { FileResult::NoData };
            return Some(self.finish(fpga, note, ms, 0));
        }
        // the window points before and after the written part of the record
        // (take::placed_part: TAKE_LEN, TAKE_START, valid from READY, read before the release); a
        // record with no trigger has its window placed again = READY once more
        let (window, roll, rows) = (taken.window, taken.roll, taken.rows);
        let take = rows.take_window(&window);
        let Some(part) = fpgamap::take::placed_part(
            &mut *fpga,
            &acq,
            roll,
            &take,
            &mut taken.at,
            &mut taken.claim,
        ) else {
            return None;
        };
        let (head, tail) = rows.mask(&acq, &window, part);
        let single = taken.at.single();
        let ch = self.csv.ch;
        let s = taken.claim.codes();
        // read k = point k, no discarded read.
        let mut k = 0;
        let n = rows.n;
        fpgamap::window::pop_points(&mut *fpga, single, n as u16, |lanes| {
            s[k] = lanes[ch.index()];
            k += 1;
        });
        fpgamap::window::release(&mut *fpga, &mut taken.claim);
        let s = taken.claim.codes();
        if rows.peak {
            // Zip = (max, min) per group; the rows are (min, max), as a whole PEAK record holds
            // them.
            for pair in s[..rows.rows].as_chunks_mut::<2>().0 {
                pair.swap(0, 1);
            }
        } else if rows.zip {
            // one row per group = the pair's mean (rounded half up).
            for i in 0..rows.rows {
                s[i] = ((i16::from(s[2 * i]) + i16::from(s[2 * i + 1]) + 1).div_euclid(2)) as i8;
            }
        }
        // the save's Csv claim (the only claim that can write the buffer, Screen refuses it) lends
        // the rows
        (taken.head, taken.tail) = (head, tail);
        let rows = taken.view().len() as u32;
        self.text = Text::Window(RowCursor::start(&self.csv, rows));
        self.save.open();
        None
    }
}
