//! Save -> File -> Wave csv: WAVE<n>.CSV in the drive root (stock file names wave1..8, stock app 0x08077224 +
//! '1:/%s.csv' 0x080240D8; the manual prints 'weve'), text = fpgamap::csv of one read-out record of the source channel.
//! Two paths, one text format (fpgamap::csv::Csv):
//!  - whole record: depth K32 / K64 and the record held (RUN/STOP stopped or a finished Single, acquire::held) and taken:
//!    every written sample of the source lane (32768 / 65536 rows, PEAK one row per pair; a cut deep / held roll
//!    record its written part), streamed by fpgamap::csv::RecordExport (steps W below);
//!  - display window: every other save (8K and below, RUN at any depth): <= WIN_MAX read-out points (steps 2-4).
//! One step per main-loop pass (USB, keys and the watchdog are served in between):
//!  1 request: header values from the running acquisition + the last measure step, CMD_TAKE (a hold with no record:
//!    no take, 'No data' at once, fpgamap::window::take_record; whole record: the record window first);
//!  W whole record: the take is held to the end: READY; read 1 sizes the file (<= 1000 pops a pass); the written
//!    part re-windowed (CMD_REWINDOW), READY; steps 3 / 3b; step 4 with read 2 formatting one cluster per pass (row
//!    cursor, <= 1000 pops); every pass first checks start::same_record (a changed record ends the save: 'No data', the
//!    partial file removed, step R); every exit = one CMD_RELEASE;
//!  2 READY polled once per pass (deadline Acq::ready_deadline_ms), then WIN_LEN pops of the source lane into SAMPLES,
//!    release; a roll record keeps only the rows TAKE_LEN says are written, a held deep record cut by a
//!    stop request only the rows TAKE_LEN / TAKE_START / TAKE_REF say are written (WindowRows::mask);
//!  3 replace the file (fat replace_len: same cluster count = entry + chain reused, one directory write;
//!    else a new chain first, so a full drive keeps the old export; FAT + root change -> msc UNIT ATTENTION);
//!  3b a replaced file's old chain is freed in the next lend (metadata work split over passes);
//!  4 one cluster per pass, formatted into the lent MSC block (fpgamap::csv::Csv::fill; whole record:
//!    RecordExport::fill), then UNIT ATTENTION again (the host drops a view it read during the save).
//!  R early end with a file (record changed, lend deadline in steps 3b / 4, total-save deadline
//!    fpgamap::csv::SAVE_DEADLINE_MS from the request at any step): the take released at once; the partly written file
//!    (+ a replaced file's old chain) removed in the first granted lend, retried every pass; then the outcome.
//! Steps 1, W, 2 are this file's read-in (`Read`, FileSave in Source); 3 / 3b / 4 / R are the FileSave skeleton.
//! HYPOTHESIS (to check on the device): the read-out record of a running acquisition = the screen window (docs/46 0x50-0x52,
//! window.rs), popping one lane only and releasing is enough (phase.rs pops both lanes of 512 words).
//! A whole-record take pops the source lane alone for the whole record (the other lane's FIFO full and stalled, as the
//! shadow's per-lane measure reads), and K64 reads its 65536 samples through the 0xFFFF win_len row (docs/47 section 7.3: the fetch
//! does not stop at the end of the window; take::record_window); the file = the record `RDUMP?` reads (first / last page, CRC).

use crate::{FileSave, Lend, Outcome, Pass, SaveTail, Source, SECTOR};
use fat::Sector;
use fpgamap::acquire::RecordView;
use fpgamap::csv::{Csv, RecordExport};
use fpgamap::readout::{Claim, Holder, ReadOut};
use fpgamap::start::Setup;
use fpgamap::{measure, Bus};

const NAMES: [&str; 8] = numbered_names!("WAVE", "CSV");
// READY deadline of the save: the setup's Acq::ready_deadline_ms (3 s + one record time, at most 60 s). The slowest
// non-roll AUTO timebase is 20 ms/div (a record of ~13 div x timebase, well below the 3 s); Normal / Single (non-roll
// at every timebase) wait for a trigger event and then for the rest of one record, so a save at a slow timebase
// waits up to one record time; a roll record (AUTO, from 50 ms/div) is READY at once (it reads the filling record).

/// The read-in steps (FileSave in Source).
#[derive(Clone, Copy)]
enum Read {
    /// CMD_TAKE written at `since` (record generation `CsvIo::gen`).
    Wait { since: u32 },
    /// Whole record: read 1 (file size), one pass of pops per step.
    Count,
    /// Whole record: the written part re-windowed at `since`, READY awaited.
    Rewind { since: u32 },
}

pub struct CsvIo {
    save: FileSave,
    read: Read,
    /// The Csv claim of the read-out arbiter (it owns the window-code buffer the rows come from): the whole save.
    claim: Option<Claim<'static>>,
    /// The acquisition setup the header and `rows` come from (another setup during Wait = 'No data').
    setup: Option<Setup>,
    /// Points / rows of the read-out window (zip: the record holds (max, min) pairs, one row per pair).
    rows: fpgamap::csv::WindowRows,
    /// The display window of this save (start::display_window) and whether it is roll: the window a partly written
    /// record is read through (stale part: fpgamap::csv::WindowRows::mask), and the one the take writes.
    mask_window: Option<(fpgamap::window::Window, bool)>,
    /// Where the window of the take was placed (window::Place); `placed_part` places it again when the record has no trigger.
    at: fpgamap::window::Place,
    csv: Csv<'static>,
    /// Record generation of the take (acquire::record_gen; start::same_record).
    gen: u32,
    /// Whole-record export of this save; None = the display-window path.
    record: Option<RecordExport>,
    /// Whole record: the file bytes from read 1.
    record_len: u32,
    /// RUN/STOP state and record generation, copied from the acquisition owner at each `request` / `poll`.
    rec: RecordView,
}

/// The file text for the skeleton: the window rows (Csv::fill) or the whole record (read 2, RecordExport::fill).
struct Text<'a, B> {
    fpga: &'a mut B,
    csv: &'a Csv<'static>,
    record: &'a mut Option<RecordExport>,
    record_len: u32,
}

impl<B: Bus> Source for Text<'_, B> {
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn len(&mut self) -> u32 {
        // Whole record = read 1's length
        if self.record.is_some() { self.record_len } else { self.csv.len() }
    }
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn fill(&mut self, cluster: u32, out: &mut Sector) -> usize {
        // whole record: read 2, the next cluster from the row cursor (<= 1000 pops); else the window text
        match self.record.as_mut() {
            Some(rec) => rec.fill(&mut *self.fpga, self.csv, out),
            None => self.csv.fill(cluster * SECTOR, out),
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
            ch: 0,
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
        CsvIo { save: FileSave::new(NAMES[0]), read: Read::Wait { since: 0 }, claim: None, setup: None, rows: fpgamap::csv::WindowRows { n: 0, zip: false, rows: 0, interval_ps: 0 }, mask_window: None, at: fpgamap::window::Place { zero: 0, single: false }, csv, gen: 0, record: None, record_len: 0, rec: RecordView { stopped: false, gen: 0, gain: [1024; 2] } }
    }

    /// Progress bar percent of the save (FileSave::percent); None when idle.
    #[inline(always)] // tiny per-pass helper, kept inside its hot caller at opt-level z (hot_calls.py)
    pub fn percent(&self) -> Option<u8> {
        self.save.percent()
    }

    /// The save's text header + rows (host tests: the file bytes against fpgamap::csv).
    #[cfg(test)]
    pub(crate) fn text(&self) -> Csv<'static> {
        self.csv
    }

    /// Start a save of channel `ch` (0/1) as file `number` (0-based), `probe` = the channel's tagged probe factor (`UserSettings::probe_tag`),
    /// the rows read through a Csv claim of `readout`; an answer at once when nothing can be read.
    #[allow(clippy::too_many_arguments)]
    pub fn request<B: Bus>(
        &mut self,
        fpga: &mut B,
        readout: &'static ReadOut,
        number: u8,
        ch: usize,
        probe: u16,
        setup: Option<&Setup>,
        meas: Option<measure::Update>,
        ms: u32,
        rec: RecordView,
    ) -> Option<Outcome> {
        self.rec = rec;
        let name = NAMES[(number as usize).min(NAMES.len() - 1)];
        let Some(claim) = readout.claim(Holder::Csv) else {
            // a press while one runs gets a note (the running save answers when done).
            return Some(Outcome::new("Busy", name, ms, ms, SaveTail::Bytes(0)));
        };
        self.save.begin(name, ms);
        let ch = ch & 1;
        let Some(setup) = setup else {
            return Some(self.save.outcome("No data", ms, SaveTail::Bytes(0))); // no clean-image acquisition
        };
        if !setup.ch[ch].on {
            return Some(self.save.outcome("CH off", ms, SaveTail::Bytes(0)));
        }
        self.claim = Some(claim);
        self.setup = Some(*setup);
        let acq = setup.acq();
        let wr = fpgamap::csv::window_rows(&acq);
        self.rows = wr;
        // a running / held roll record is valid only up to TAKE_LEN, a held deep record cut by a stop request only in
        // its written part (TAKE_LEN / TAKE_START / TAKE_REF; read once READY comes): the display window tells which of its rows are stale
        let roll = acq.roll(setup.sweep, setup.xy);
        self.mask_window = Some((fpgamap::start::display_window(setup, &self.rec), roll));
        self.at = setup.place();
        // V/div (VDIV_UV) is at the BNC; the file is in probe-tip volts (header 'Probe attenuation').
        let amp = probe & fpgamap::user::AMP != 0;
        let probe = fpgamap::user::tag_factor(probe);
        let vdiv = fpgamap::fe::vdiv_uv(setup.ch[ch].range) as u64 * probe as u64;
        let px = fpgamap::fe::PX_PER_DIV as u64;
        let rate = acq.rate_milli_sps();
        self.csv = Csv {
            ch,
            freq_milli_hz: meas.as_ref().and_then(|u| u.freq_milli_hz(rate)),
            period_ps: meas.as_ref().and_then(|u| u.period_ps(rate)),
            pkpk_uv: meas.as_ref().map(|u| measure::milli_code_to_uv(u.levels.pkpk() as i64 * 1000, vdiv)),
            // codes count from the screen centre; GND sits at code `pos` (1 px = 1 code, start.rs Y_POS 0).
            mean_uv: meas.as_ref().map(|u| measure::milli_code_to_uv(u.mean_gnd_milli_code(setup, ch) as i64, vdiv)),
            pos_uv: setup.ch[ch].pos as i64 * vdiv as i64 / px as i64,
            probe,
            amp,
            uv_per_code: vdiv / px,
            interval_ps: wr.interval_ps,
            samples: &[],
        };
        // A held K32 / K64 record exports whole (fpgamap::csv::RecordExport), every other save the
        // display window
        let held = self.rec.stopped || fpgamap::start::held(&self.rec, setup, fpga.read_row(fpgamap::regs::STATUS));
        self.record = (matches!(acq.depth, fpgamap::acq::Depth::K32 | fpgamap::acq::Depth::K64) && held)
            .then(|| RecordExport::new(&acq, roll, ch));
        if self.record.is_some() {
            self.csv.interval_ps = fpgamap::csv::record_interval_ps(&acq); // one row = one sample (PEAK: one pair)
        }
        // a triggered hold with no record (FPGA stopped, no DONE record): 'No data' at once, no take and no READY
        // deadline; a held roll record (scan = roll of the setup, as start.rs writes SCAN) is taken
        let claim = self.claim.as_mut().expect("claimed above");
        let took = match self.record.as_mut() {
            Some(rec) => rec.take(&mut *fpga, roll, claim),
            None => {
                // every take writes its own window: the display window as this save reads it
                if let Some((win, _)) = self.mask_window {
                    fpgamap::window::write(&mut *fpga, &self.rows.take_window(&win), self.at);
                }
                fpgamap::start::take_record(&mut *fpga, setup, claim)
            }
        };
        if !took {
            // no take
            return Some(self.finish(fpga, "No data", ms, 0));
        }
        self.gen = self.rec.gen;
        self.save.source();
        self.read = Read::Wait { since: ms };
        None
    }

    /// The record of this save is still the shown one (start::same_record: same setup, no restart / since
    /// the take).
    fn same(&self, setup: Option<&Setup>) -> bool {
        self.setup.is_some_and(|s| fpgamap::start::same_record(&s, self.gen, setup, self.rec.gen))
    }

    /// of the shown setup back (start::display_window, as the shadow's restore); idle; the outcome.
    fn finish<B: Bus>(&mut self, fpga: &mut B, note: &'static str, ms: u32, len: u32) -> Outcome {
        self.end_take(fpga);
        self.save.end();
        self.csv.samples = &[]; // the rows borrow the claim's buffer (Read::Wait)
        self.claim = None;
        self.save.outcome(note, ms, SaveTail::Bytes(len))
    }

    /// A whole-record export's take released (once); every take writes its own window, so none is written back.
    fn end_take<B: Bus>(&mut self, fpga: &mut B) {
        if let Some(mut rec) = self.record.take() {
            rec.end(&mut *fpga);
        }
    }

    /// Early end of a save as `note` (record changed, save deadline): the take released (a
    /// window-path take still in Wait, or a whole-record one); with no file of this save
    /// yet = `finish` at once; from Free / Write on = FileSave::abandon, the file removed in a later granted lend.
    #[inline(never)]
    fn end_early<B: Bus>(&mut self, fpga: &mut B, note: &'static str, ms: u32) -> Option<Outcome> {
        if self.save.reading() && matches!(self.read, Read::Wait { .. }) && self.record.is_none() {
            fpgamap::window::release(&mut *fpga);
        }
        if !self.save.abandon(note) {
            return Some(self.finish(fpga, note, ms, 0));
        }
        self.end_take(fpga);
        None
    }

    /// No save, read-in or partial-file removal runs: `poll` has nothing to do (the record view is set by `request`).
    pub fn idle(&self) -> bool {
        self.save.idle()
    }

    pub fn poll<B: Bus, D: Lend>(
        &mut self,
        fpga: &mut B,
        ms: u32,
        drive: &mut D,
        setup: Option<&Setup>,
        rec: RecordView,
    ) -> Option<Outcome> {
        self.rec = rec;
        // A whole-record save holds its take from Wait to the end; every pass after the take first
        // checks that the held record is still the shown one (as the Wait arm does for the window path)
        // a save past SAVE_DEADLINE_MS ends 'Busy' the same way (no step holds the take for ever); Remove holds none
        if self.save.holds() {
            let note = if self.record.is_some() && !self.same(setup) {
                Some("No data")
            } else {
                fpgamap::csv::save_overdue(self.save.started_ms, ms).then_some("Busy")
            };
            if let Some(note) = note {
                if let Some(o) = self.end_early(fpga, note, ms) {
                    return Some(o);
                }
                // FileSave Remove: its first lend try in this pass (below)
            }
        }
        if self.save.reading() {
            return self.read_pass(fpga, ms, setup);
        }
        let mut text = Text { fpga: &mut *fpga, csv: &self.csv, record: &mut self.record, record_len: self.record_len };
        match self.save.poll(drive, ms, &mut text) {
            Pass::Pending => None,
            // lend deadline passed: the take released now, the partial file removed in a later granted lend
            Pass::Abandoned => {
                self.end_take(fpga);
                None
            }
            Pass::End { note, len } => Some(self.finish(fpga, note, ms, len)),
        }
    }

    /// One read-in step (steps 2 / W): READY, the window rows or read 1 / re-window; the rows in = FileSave::open.
    fn read_pass<B: Bus>(&mut self, fpga: &mut B, ms: u32, setup: Option<&Setup>) -> Option<Outcome> {
        let deadline = |s: &Option<Setup>| s.map_or(0, |s| s.acq().ready_deadline_ms());
        match self.read {
            Read::Wait { .. } if !self.same(setup) => {
                // the acquisition restarted (another setup, or the same one: a new record) or stopped: the take is stale.
                fpgamap::window::release(&mut *fpga);
                Some(self.finish(fpga, "No data", ms, 0))
            }
            Read::Wait { since } if self.record.is_some() => {
                // whole record: READY of the take (TAKE_LEN / TAKE_START / TAKE_REF -> the written part), then read 1
                if self.record.as_mut().is_some_and(|rec| rec.ready(&mut *fpga, &self.csv)) {
                    self.read = Read::Count;
                    None
                } else if ms.wrapping_sub(since) < deadline(&self.setup) {
                    None
                } else {
                    Some(self.finish(fpga, "No data", ms, 0))
                }
            }
            Read::Wait { since } => {
                if !fpgamap::window::ready(&mut *fpga) {
                    if ms.wrapping_sub(since) < deadline(&self.setup) {
                        return None;
                    }
                    fpgamap::window::release(&mut *fpga);
                    return Some(self.finish(fpga, "No data", ms, 0));
                }
                // roll / cut deep record: the window points before and after the written part (take::placed_part:
                // TAKE_LEN, TAKE_START, valid from READY, read before the release); a record with no trigger has its
                // window placed again = READY once more
                let (head, tail) = match (self.mask_window, self.setup) {
                    (Some((win, roll)), Some(s)) => {
                        let acq = s.acq();
                        let take = self.rows.take_window(&win);
                        let Some(part) = fpgamap::take::placed_part(&mut *fpga, &acq, roll, &take, &mut self.at) else {
                            return None;
                        };
                        if roll || acq.deep() { self.rows.mask(&acq, &win, part) } else { (0, 0) }
                    }
                    _ => (0, 0),
                };
                let single = self.at.single;
                let ch = self.csv.ch;
                let s = self.claim.as_mut().expect("a save in flight holds its claim").codes();
                // read k = point k, no discarded read.
                let mut k = 0;
                let n = self.rows.n;
                fpgamap::window::pop_points(&mut *fpga, single, n as u16, |lanes| {
                    s[k] = lanes[ch];
                    k += 1;
                });
                fpgamap::window::release(&mut *fpga);
                if self.rows.zip {
                    // Zip = (max, min) per group; one row per group = the pair's mean (rounded half up).
                    for i in 0..self.rows.rows {
                        s[i] = ((s[2 * i] as i16 + s[2 * i + 1] as i16 + 1).div_euclid(2)) as i8;
                    }
                }
                // the save's Csv claim (the only claim that can write the buffer, Screen refuses it) lends the rows
                let codes: *const [i8] = self.rows.valid_samples(self.claim.as_ref().expect("a save in flight holds its claim").view(self.rows.rows), head, tail);
                // SAFETY: `Csv::samples` is `&'static`; the rows stay in the buffer of the Csv claim kept in `self.claim`
                // (no other claim can write it, `codes` is not called again this save) until `finish`, which empties
                // `samples` before it releases the claim.
                self.csv.samples = unsafe { &*codes };
                self.save.open();
                None
            }
            Read::Count => {
                // whole record, read 1: <= 1000 pops a pass; the length known = the written part re-windowed
                if let Some(len) = self.record.as_mut().and_then(|rec| rec.count(&mut *fpga, &self.csv)) {
                    self.record_len = len;
                    self.read = Read::Rewind { since: ms };
                }
                None
            }
            Read::Rewind { since } => {
                if self.record.as_mut().is_some_and(|rec| rec.ready(&mut *fpga, &self.csv)) {
                    self.save.open();
                    None
                } else if ms.wrapping_sub(since) < deadline(&self.setup) {
                    None
                } else {
                    Some(self.finish(fpga, "No data", ms, 0))
                }
            }
        }
    }
}
