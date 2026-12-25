//! The file saves of the HDS307S app: what every save to the SPI0 user drive shares, generic over
//! the drive (`Lend`) and the FPGA bus (`regs::Bus`), host-tested here (tests/mod.rs: a RAM image drive with scripted
//! refused lends, the fpga-model take).
//!
//! - `Lend`: a `fat::Disk` that lends the MSC block (fw drive.rs `Drive`: flash + port + watchdog kick + MSC block);
//! - `FileSave`: the one save skeleton: request (`begin`), the kind's own read-in steps (`Source` phase), then
//!   open (replace the file, full length) / free a replaced file's old chain / one cluster per
//!   pass / cut the file to its real length / remove a partly written file, each a lend refused at
//!   most `LEND_DEADLINE_MS`; every end = `Pass::End` -> `Outcome`;
//! - `csv::CsvIo`: Save -> File -> Wave csv on the skeleton;
//! - `shot::ShotIo`: Save -> File -> Image (IMAGE<n>.BMP written over, header last); not on the
//!   skeleton: its own phases (request / open / remove), because the capture fills every
//!   cluster and holds the Shot claim;
//! - `exports::Exports`: the owner of the saves above and of the table exports;
//! - `log::LogWriter`: a data log, rows appended to one root file (create / flush / stop, power-loss order);
//! - `arb::ArbLoad`: Gen > Type ARB<n>: ARB<n>.CSV read twice (count, then the table points streamed to the FPGA);
//! - `package::finish_update`: the app on the image of 1:/REOWON.UPP writes its FPGA part and deletes the file;
//! - `calib::CalibIo`: SYSTEM/CALIB.BIN, the copy of the factory calibration, written once at boot;
//! - `refs::RefIo`: Save -> Reference (SYSTEM/NREF.BIN slots, settings::nref) and its Display On / REF? reads.
//!
//! No path to `ui`: what a file shares with the screen is in `scope-core` (`file_result`, `ref_shown`,
//! `measure::TYPE_NAMES`, `decode_table::csv_entry`) and in `dmm::text`.
#![no_std]
#![forbid(unsafe_code)]

/// The file names of File no. 1..8 of one kind: `numbered_names!("WAVE", "CSV")` = ["WAVE1.CSV", ..., "WAVE8.CSV"].
macro_rules! numbered_names {
    ($stem:literal, $ext:literal) => {
        [
            concat!($stem, "1.", $ext),
            concat!($stem, "2.", $ext),
            concat!($stem, "3.", $ext),
            concat!($stem, "4.", $ext),
            concat!($stem, "5.", $ext),
            concat!($stem, "6.", $ext),
            concat!($stem, "7.", $ext),
            concat!($stem, "8.", $ext),
        ]
    };
}

pub mod arb;
pub mod bode_csv;
pub mod calib;
pub mod csv;
pub mod csv_text;
pub mod decode_csv;
pub mod export;
pub mod exports;
pub mod fft_csv;
pub mod fpga_update;
pub mod log;
pub mod logger;
pub mod package;
pub mod refs;
pub mod shot;
#[cfg(test)]
mod tests;

use fat::{Entry, Sector, Volume};
pub use fpgamap::file_result::FileResult;

/// Bytes per FAT cluster / MSC block (one cluster per pass).
pub const SECTOR: u32 = fat::SECTOR as u32;

/// Why `Lend::lend` did not run the closure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotLent {
    /// No SPI0 flash (failed its ID check at start): the save ends NoDrive.
    NoDrive,
    /// A host READ/WRITE holds the block (or the status page holds it, or a lend is already running): next pass.
    Busy,
}

/// The drive of one file access: the FAT layer's `fat::Disk` plus the MSC block lend (fw: drive.rs `Drive`).
pub trait Lend: fat::Disk {
    /// A flash passed its ID check at start (false: every file access ends NoDrive).
    fn present(&self) -> bool;
    /// Run `f` with the drive (as the fat::Disk) and the lent MSC block; refused while the host holds it.
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent>;
    /// The firmware changed the volume's structure (FAT / directory): UNIT ATTENTION to the host once.
    fn medium_changed(&mut self);
}

/// A host that keeps the MSC busy must not freeze the save (and the held menu display) for ever: lends refused this
/// long -> 'Busy'.
pub const LEND_DEADLINE_MS: u32 = 3_000;

/// Total-save deadline: a save still running this long after its request ends as 'Busy' (the
/// partial file removed as on every early end), so no step can hold the take for ever. The longest
/// K64 export (one cluster a pass, every row ROW_MAX bytes) stays below it at 300 ms a pass (test
/// `save_deadline_covers_a_k64_export`).
/// HYPOTHESIS: one pass with a 4 KB sector write is under 300 ms; LOOP? during an export shows it.
pub const SAVE_DEADLINE_MS: u32 = 180_000;

/// The save started at `started_ms` is past SAVE_DEADLINE_MS at `ms` (wrapping ms counter).
#[inline]
pub fn save_overdue(started_ms: u32, ms: u32) -> bool {
    ms.wrapping_sub(started_ms) >= SAVE_DEADLINE_MS
}

/// The lend deadline of one save or log: the ms of the first refused lend since the last granted one.
#[derive(Clone, Copy)]
pub struct LendDeadline {
    /// The ms of the first refused lend plus 1 (NonZero: 4 bytes, the log writer static has a size budget; the one
    /// tick ms = u32::MAX is kept as 1, the deadline then 1 ms late).
    refused_since: Option<core::num::NonZeroU32>,
}

impl LendDeadline {
    pub const fn new() -> Self {
        LendDeadline { refused_since: None }
    }

    /// A lend was granted (or the request starts): the deadline restarts.
    pub fn granted(&mut self) {
        self.refused_since = None;
    }

    /// The rule of one lend at `ms`: Ok = granted (the deadline restarts); Err(false) = refused, next pass;
    /// Err(true) = refused for `LEND_DEADLINE_MS` (the caller ends; the deadline restarts).
    pub fn settle<R>(&mut self, lent: Result<R, NotLent>, ms: u32) -> Result<R, bool> {
        let Err(_) = lent else {
            self.granted();
            return lent.map_err(|_| false);
        };
        let first = self.refused_since.get_or_insert(
            core::num::NonZeroU32::new(ms.wrapping_add(1)).unwrap_or(core::num::NonZeroU32::MIN),
        );
        // the one tick ms = u32::MAX is stored as 1 (ms 0): that elapsed reads as "just before the start", not as a deadline
        let elapsed = ms.wrapping_sub(first.get().wrapping_sub(1));
        let overdue = (LEND_DEADLINE_MS..=u32::MAX / 2).contains(&elapsed);
        if overdue {
            self.granted();
        }
        Err(overdue)
    }
}

impl Default for LendDeadline {
    fn default() -> Self {
        Self::new()
    }
}

/// How a save ends on a FAT error while its file is opened or created (Exists: also another file that is never replaced).
pub(crate) fn open_error<E>(e: fat::Error<E>) -> FileResult {
    match e {
        fat::Error::Exists | fat::Error::NotAPlainFile => FileResult::Exists,
        fat::Error::NoSpace | fat::Error::NoDirSpace => FileResult::Full,
        _ => FileResult::WriteError,
    }
}

/// The end of the SAVE line: what the save kind reports besides its note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveTail {
    /// CSV: bytes written.
    Bytes(u32),
    /// Screenshot: nothing besides the note.
    None,
}

/// Result of a finished (or refused) save: plain data; the fw formats the menu note and the CDC SAVE line from it
/// (fw `file_reply`, files has no console dependency).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub note: FileResult,
    /// The file's name (WAVE3.CSV, IMAGE3.BMP), for the note line.
    pub name: &'static str,
    /// How long the save ran (request to end, ms).
    pub ms: u32,
    /// The kind's part of the SAVE line.
    pub tail: SaveTail,
}

impl Outcome {
    /// The outcome of a save started at `started_ms` and ended at `ms`; `tail` is the kind's part of the SAVE line.
    pub fn new(
        note: FileResult,
        name: &'static str,
        started_ms: u32,
        ms: u32,
        tail: SaveTail,
    ) -> Outcome {
        Outcome { note, name, ms: ms.wrapping_sub(started_ms), tail }
    }
}

/// What a save writes once its data is in (the kind's read-in steps done).
#[expect(
    clippy::len_without_is_empty,
    reason = "len is the byte length (or an upper bound) of the data source asked once at open, not the element count of a collection; an is_empty would have no caller"
)]
pub trait Source {
    /// The file's length in bytes, or an upper bound of it (asked once, when the file is opened: no
    /// data cluster before it).
    fn len(&mut self) -> u32;
    /// The file's real length once `fill` has given its last byte, for a source whose `len` is an
    /// upper bound: the save then cuts the file there. None: not at the end yet, or `len` is exact.
    fn written(&self) -> Option<u32> {
        None
    }
    /// Cluster `cluster` of the file into `out`; returns the bytes it wrote (FileSave zeroes the
    /// rest). FileSave asks for every cluster once, in file order.
    fn fill(&mut self, cluster: u32, out: &mut Sector) -> usize;
}

#[derive(Clone, Copy)]
enum Step {
    Idle,
    /// The kind reads its data in (its own steps); `FileSave::open` ends it.
    Source,
    /// Data in: the file is (re)created in the next lend.
    Open,
    /// Old chain (first cluster) of the replaced file, freed in the next lend.
    Free {
        volume: Volume,
        entry: Entry,
        old: u16,
    },
    Write {
        volume: Volume,
        entry: Entry,
        cluster: u32,
    },
    /// Every byte is written and the file is longer than its `len` bytes: cut in the next lend.
    Close {
        volume: Volume,
        entry: Entry,
        len: u32,
    },
    /// The save ended early with its file partly written: the file (and a replaced file's old chain) removed in the
    /// next granted lend, retried every pass, then the outcome `note`.
    Remove {
        file: fat::Partial,
        note: FileResult,
    },
}

/// What one `FileSave::poll` pass did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pass {
    /// Nothing ended (a step done, or a lend refused within the deadline).
    Pending,
    /// The lend deadline passed with a partly written file: the kind releases its source now; the file is removed in a
    /// later granted lend (`Pass::End` then).
    Abandoned,
    /// The save ended (FileSave idle): the note and the SAVE line's length (0: not saved); the
    /// kind releases its source and builds the outcome (`FileSave::outcome`).
    End { note: FileResult, len: u32 },
}

/// Before the power drops or the scope restarts (`FileSave::cut`, `shot::ShotIo::cut`): remove the unfinished file `file` of a
/// running save (and a replaced file's old chain). One lend, no retry: the caller dropped the PC's transfer, so a refusal
/// now would not end by waiting. The save's own state stays: if the scope runs on after all (power key still held), its
/// next step finds the file gone and ends it as a write error.
/// Power gone at once (battery pulled): nothing of this runs. The file then has its full length, with old drive contents
/// after the part written so far (a screenshot: no BMP header until its last block; a log: after
/// its last flushed row).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold
pub(crate) fn remove_unfinished<D: Lend>(drive: &mut D, file: &fat::Partial, name: &str) {
    let _ = drive.lend(|d, sector: &mut Sector| file.remove(d, sector, name)); // an error: FAT consistent (lost clusters at worst)
}

/// The one file-save skeleton (request / lend + deadline / open / per-cluster step / finish), owned by a save kind.
pub struct FileSave {
    step: Step,
    name: &'static str,
    started_ms: u32,
    deadline: LendDeadline,
}

impl FileSave {
    pub const fn new(name: &'static str) -> Self {
        FileSave { step: Step::Idle, name, started_ms: 0, deadline: LendDeadline::new() }
    }

    /// A request is accepted: file `name`, started at `ms` (the step stays Idle until `source`).
    pub fn begin(&mut self, name: &'static str, ms: u32) {
        self.deadline.granted();
        self.name = name;
        self.started_ms = ms;
    }

    /// The kind's read-in steps run (`reading`) until `open`.
    pub(crate) fn source(&mut self) {
        debug_assert!(self.idle(), "the read-in starts from a request");
        self.step = Step::Source;
    }

    /// Data in: the file is opened in the next pass.
    pub(crate) fn open(&mut self) {
        debug_assert!(
            matches!(self.step, Step::Idle | Step::Source),
            "data in once, before the file is open"
        );
        self.step = Step::Open;
    }

    /// Back to idle (every end of a save).
    pub fn end(&mut self) {
        self.step = Step::Idle;
    }

    /// The ms of the accepted request (the save deadline counts from it).
    pub fn started_ms(&self) -> u32 {
        self.started_ms
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn idle(&self) -> bool {
        matches!(self.step, Step::Idle)
    }

    /// The kind's read-in steps run.
    pub fn reading(&self) -> bool {
        matches!(self.step, Step::Source)
    }

    /// A save in flight that still needs its source (not idle, not cutting a file that has all its
    /// bytes, not removing a partial one): the kind's record and save deadline checks apply.
    pub fn holds(&self) -> bool {
        !matches!(self.step, Step::Idle | Step::Close { .. } | Step::Remove { .. })
    }

    /// The cluster the next write step asks `Source::fill` for (0 before the file is written): a kind whose clusters
    /// come from data it must first bring in (the decode export's pages) checks that before each `poll`.
    pub fn next_cluster(&self) -> u32 {
        match self.step {
            Step::Write { cluster, .. } => cluster,
            _ => 0,
        }
    }

    /// Progress bar percent: 0 until the file is open, then file bytes written / file bytes (one cluster per pass);
    /// None when idle or removing.
    #[inline(always)] // tiny per-pass helper, kept inside its hot caller at opt-level z (hot calls)
    pub fn percent(&self) -> Option<u8> {
        match &self.step {
            Step::Idle | Step::Remove { .. } => None,
            Step::Write { entry, cluster, .. } => {
                Some(fpgamap::glass::display::percent_of(cluster * SECTOR, entry.size))
            }
            Step::Source | Step::Open | Step::Free { .. } => Some(0),
            Step::Close { .. } => Some(100),
        }
    }

    /// The file of this save while it is not finished (from Free / Write on, also one waiting for its removal).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold
    pub(crate) fn unfinished(&self) -> Option<fat::Partial> {
        let (volume, entry, old) = match self.step {
            Step::Free { volume, entry, old } => (volume, entry, old),
            Step::Write { volume, entry, .. } | Step::Close { volume, entry, .. } => {
                (volume, entry, 0)
            }
            Step::Remove { file, .. } => return Some(file),
            Step::Idle | Step::Source | Step::Open => return None,
        };
        Some(fat::Partial { volume, entry, old })
    }

    /// The power drops or the scope restarts: no unfinished file stays (`remove_unfinished`).
    pub fn cut<D: Lend>(&self, drive: &mut D) {
        if let Some(file) = self.unfinished() {
            remove_unfinished(drive, &file, self.name);
        }
    }

    /// Early end as `note` (the kind's record changed, save deadline): a file of this save (from Free / Write on)
    /// -> Remove, true (the kind releases its source; the outcome comes from a later `poll`); no file yet = false
    /// (the kind ends at once).
    pub fn abandon(&mut self, note: FileResult) -> bool {
        let Some(file) = self.unfinished() else { return false };
        self.deadline.granted();
        self.step = Step::Remove { file, note };
        true
    }

    /// The outcome of this save ended at `ms` (`tail`: the kind's part of the SAVE line).
    pub fn outcome(&self, note: FileResult, ms: u32, tail: SaveTail) -> Outcome {
        Outcome::new(note, self.name, self.started_ms, ms, tail)
    }

    /// One file step a pass (Open / Free / Write / Close / Remove; Idle and Source: Pending).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32, src: &mut dyn Source) -> Pass {
        match self.step {
            Step::Idle | Step::Source => Pass::Pending,
            Step::Remove { file, note } => self.remove_step(drive, file, note),
            Step::Open => self.open_step(drive, ms, src),
            Step::Free { volume, entry, old } => self.free_step(drive, ms, volume, entry, old),
            Step::Write { volume, entry, cluster } => {
                self.write_step(drive, ms, volume, entry, cluster, src)
            }
            Step::Close { volume, entry, len } => self.close_step(drive, ms, volume, entry, len),
        }
    }

    /// The partial file removed (one lend try a pass), then the outcome `note`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn remove_step<D: Lend>(
        &mut self,
        drive: &mut D,
        file: fat::Partial,
        note: FileResult,
    ) -> Pass {
        let name = self.name;
        // one lend try a pass; granted = the partial file removed (fat::Partial::remove: a file the host put
        // under the name is kept), UNIT ATTENTION
        if drive.present() {
            let lent = drive.lend(|d, sector: &mut Sector| {
                let _ = file.remove(d, sector, name); // an error: FAT consistent (lost clusters at worst, fsck)
            });
            if lent.is_err() {
                return Pass::Pending;
            }
            drive.medium_changed();
        }
        self.ended(note, 0)
    }

    /// The file (re)created with its full length: `Free` when it replaced one, else `Write`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn open_step<D: Lend>(&mut self, drive: &mut D, ms: u32, src: &mut dyn Source) -> Pass {
        let name = self.name;
        if !drive.present() {
            return self.ended(FileResult::NoDrive, 0);
        }
        // The full file length before any data cluster is written
        let len = src.len();
        let r = drive.lend(|d, sector| -> Result<(Volume, Entry, u16), FileResult> {
            let volume = Volume::mount(d).map_err(|_| FileResult::NotUsable)?;
            // Exists: a directory / read-only file, never replaced; Full: the old export is kept
            volume
                .replace_len(d, sector, name, len)
                .map(|(e, old)| (volume, e, old))
                .map_err(open_error)
        });
        let r = match self.deadline.settle(r, ms) {
            Ok(r) => r,
            // MSC transfer in progress: next pass, up to the lend deadline (no file yet: ends at once)
            Err(false) => return Pass::Pending,
            Err(true) => return self.ended(FileResult::Busy, 0),
        };
        // the host's view is dropped only when the drive may have changed: a volume that does not
        // mount, an Exists and a Full leave it as found (tests/csv.rs, tests/csv_record.rs)
        if !matches!(r, Err(FileResult::NotUsable | FileResult::Exists | FileResult::Full)) {
            drive.medium_changed();
        }
        match r {
            Ok((volume, entry, old)) => {
                self.step = if old >= 2 {
                    Step::Free { volume, entry, old }
                } else {
                    Step::Write { volume, entry, cluster: 0 }
                };
                Pass::Pending
            }
            Err(note) => self.ended(note, len),
        }
    }

    /// The replaced file's old chain `old` freed.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn free_step<D: Lend>(
        &mut self,
        drive: &mut D,
        ms: u32,
        volume: Volume,
        entry: Entry,
        old: u16,
    ) -> Pass {
        let name = self.name;
        let r = drive.lend(|d, sector: &mut Sector| {
            // the host may have written to the drive since the open: `old` is freed only while this save's file
            // is still the one on the drive (same volume, entry and chain), else it could hold live clusters
            let r =
                volume.check_entry(d, "", &entry).and_then(|()| volume.free_chain(d, sector, old));
            if r.is_err() {
                // no full-size file of stale clusters: this save's own file only (a file the host put under the name stays)
                let _ = fat::Partial { volume, entry, old: 0 }.remove(d, sector, name);
            }
            r
        });
        let r = match self.deadline.settle(r, ms) {
            Ok(r) => r,
            Err(overdue) => return self.refused(overdue), // next pass; past the deadline removed later
        };
        drive.medium_changed();
        if r.is_err() {
            return self.ended(FileResult::WriteError, entry.size);
        }
        self.step = Step::Write { volume, entry, cluster: 0 };
        Pass::Pending
    }

    /// Cluster `cluster` of the file written from `src`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn write_step<D: Lend>(
        &mut self,
        drive: &mut D,
        ms: u32,
        volume: Volume,
        entry: Entry,
        cluster: u32,
        src: &mut dyn Source,
    ) -> Pass {
        let name = self.name;
        let r = drive.lend(|d, sector: &mut Sector| {
            let n = src.fill(cluster, sector);
            sector[n..].fill(0);
            let r = volume.write_block(d, "", &entry, cluster, sector);
            if r.is_err() {
                // No full-size file of stale clusters left behind: this save's own file only (write_block fails
                // with Changed exactly when the host replaced the file or the volume; that file stays)
                let _ = fat::Partial { volume, entry, old: 0 }.remove(d, sector, name);
            }
            r
        });
        let note = match self.deadline.settle(r, ms) {
            Err(overdue) => return self.refused(overdue), // next pass; past the deadline removed later
            Ok(Ok(())) if let Some(len) = src.written().filter(|&len| len < entry.size) => {
                self.step = Step::Close { volume, entry, len };
                return Pass::Pending;
            }
            Ok(Ok(())) if cluster + 1 < entry.size.div_ceil(SECTOR) => {
                self.step = Step::Write { volume, entry, cluster: cluster + 1 };
                return Pass::Pending;
            }
            Ok(Ok(())) => FileResult::Saved,
            Ok(Err(_)) => FileResult::WriteError,
        };
        drive.medium_changed();
        self.ended(note, entry.size)
    }

    /// The file cut to its real length `len`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn close_step<D: Lend>(
        &mut self,
        drive: &mut D,
        ms: u32,
        volume: Volume,
        entry: Entry,
        len: u32,
    ) -> Pass {
        let name = self.name;
        let r = drive.lend(|d, sector: &mut Sector| {
            let r = volume.shrink_file(d, sector, "", &entry, len);
            if r.is_err() {
                // this save's own file only, with the size before or after the cut
                for size in [entry.size, len] {
                    let own = fat::Partial { volume, entry: Entry { size, ..entry }, old: 0 };
                    let _ = own.remove(d, sector, name);
                }
            }
            r
        });
        let r = match self.deadline.settle(r, ms) {
            Ok(r) => r,
            Err(overdue) => return self.refused(overdue), // next pass; past the deadline removed later
        };
        drive.medium_changed();
        self.ended(if r.is_ok() { FileResult::Saved } else { FileResult::WriteError }, len)
    }

    /// The save is over: `len` is the file's length, 0 when it was not saved.
    #[inline(never)] // cold, one copy for its call sites
    fn ended(&mut self, note: FileResult, len: u32) -> Pass {
        self.step = Step::Idle;
        let len = if note == FileResult::Saved { len } else { 0 };
        Pass::End { note, len }
    }

    /// A refused lend in Free / Write / Close (MSC transfer): next pass, or `overdue` the partial
    /// file removed later.
    fn refused(&mut self, overdue: bool) -> Pass {
        if !overdue {
            return Pass::Pending;
        }
        self.abandon(FileResult::Busy);
        Pass::Abandoned
    }
}

#[cfg(test)]
#[path = "../../testdata/drive.rs"]
mod test_drive;
