//! Data log writer: rows of text appended to one root file of the SPI0 user drive while the scope runs.
//! Drive-layer part only; the menu item, the row text, the interval and the power-off hooks are the caller's.
//!
//! Life of a log (one lend of the MSC block per step, each refused at most `LEND_DEADLINE_MS`):
//!  - `start(name)`: the next `poll` creates the file (fat `create_log`): min(largest free run, `LOG_BLOCKS`)
//!    blocks of 4096 bytes in contiguous clusters, the rows waiting in the first one, entry full
//!    length; no free cluster = end Full, nothing written;
//!  - `push(row)`: the row waits in RAM (`PENDING` bytes at most; the only state between flushes: the lent block is
//!    the MSC block and cannot hold a half-filled cluster between passes);
//!  - `poll` with rows waiting: one flush = fat `append` after a host-change re-check; the FAT and
//!    the directory are not written;
//!  - `stop()`: the next `poll` flushes the rows still waiting, then fat `shrink_file` (entry length = bytes
//!    written, then the unused chain freed). Before the file is created: no file, end LogStopped.
//!
//! A lend refused for `LEND_DEADLINE_MS` ends the log with end LogStopped, once; the rows waiting
//! and the cut follow in the first lend granted after it (`State::Cutting`). A failed re-check (the
//! host changed the drive over USB) or a failed write ends it with no further write: the file stays
//! full length.
//!
//! Power-loss order (a cut between two steps); from the rows' end to the end of its block the file
//! is 0xFF, so `logger::recover` finds the end of a full-length file at the next start:
//!  1 FAT (chain allocated)      -> cut: lost clusters only (fsck reclaims them), no file;
//!  2 first block (header)       -> cut: as 1;
//!  3 directory (entry, full length) -> cut: a full-length file;
//!  4.. data (flushes)           -> cut: a full-length file (the rows of the last flush done);
//!  n-1 directory (length = bytes written) -> cut: the chain longer than the entry (fsck truncates: lost clusters);
//!  n FAT (chain cut, tail freed) -> clean.
//! Never an entry pointing at free clusters or past its chain.
use crate::{FileResult, Lend, LendDeadline};
use fat::{Entry, Volume};

/// Pending row buffer (bytes): rows wait here between flushes.
pub const PENDING: usize = 256;
/// Largest log file (blocks of 4096 bytes, whatever the cluster size: 1 MB).
pub const LOG_BLOCKS: u32 = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Idle,
    /// The file is created in the next granted lend (`entry.name` holds the 8.3 name).
    Starting,
    /// Stopped before the file was created: the next `poll` tells the end, without the drive.
    Cancelled,
    Logging,
    /// Rows still waiting are flushed, then the file is cut to its length, in the next granted lend.
    Stopping,
    /// The log has ended for its user (LogStopped told): Stopping's work is done in the next
    /// granted lend.
    Cutting,
}

/// What `push` did with a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Push {
    Queued,
    /// The pending buffer has no room for the row: `poll` (a flush) first, then push it again.
    Wait,
    /// The file has no room for the row: the log is full (the caller stops it).
    FileFull,
    /// No log running (or the row is longer than `PENDING`).
    Refused,
}

/// What one `poll` pass did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogPass {
    /// Nothing ended (a step done, nothing to do, or a lend refused within the deadline).
    Pending,
    /// The file was created: `capacity` bytes.
    Started { capacity: u32 },
    /// The log ended: Saved (stopped, length set), Full, Exists, NoDrive, NotUsable, WriteError,
    /// Busy (start lend refused for the deadline), LogStopped (stopped before the file was created:
    /// no file; a failed re-check / write; or a lend refused for the deadline while logging: the
    /// file is cut later, `idle` is false until then).
    End { note: FileResult, written: u32 },
}

/// The log writer (one static in the fw: `size_of` <= 320 B, host-tested).
pub struct LogWriter {
    volume: Volume,
    /// The log file's entry as created (full length); its name = the file name while Starting.
    entry: Entry,
    /// File bytes on the drive (flushed).
    written: u32,
    deadline: LendDeadline,
    state: State,
    pending_len: u16,
    pending: [u8; PENDING],
}

const NO_VOLUME: Volume = Volume {
    base: 0,
    fat: 0,
    fats: 0,
    cluster_sectors: 0,
    root: 0,
    root_entries: 0,
    data: 0,
    clusters: 0,
};
const NO_ENTRY: Entry = Entry { at: 0, name: [b' '; 11], attr: 0, cluster: 0, size: 0 };

impl Default for LogWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl LogWriter {
    pub const fn new() -> Self {
        LogWriter {
            volume: NO_VOLUME,
            entry: NO_ENTRY,
            written: 0,
            deadline: LendDeadline::new(),
            state: State::Idle,
            pending_len: 0,
            pending: [0; PENDING],
        }
    }

    /// Request a log to root file `name` (8.3): created by the next `poll`. Err: Busy (a log runs), BadName.
    pub fn start(&mut self, name: &str) -> Result<(), FileResult> {
        if self.state != State::Idle {
            return Err(FileResult::Busy);
        }
        let n = fat::name83(name).ok_or(FileResult::BadName)?;
        *self = LogWriter::new();
        self.entry.name = n;
        self.state = State::Starting;
        Ok(())
    }

    /// Queue one row (its bytes as written to the file, line end included).
    pub fn push(&mut self, row: &[u8]) -> Push {
        let p = self.pending_len as usize;
        match self.state {
            State::Starting | State::Logging if row.len() <= PENDING => {}
            _ => return Push::Refused,
        }
        if self.state == State::Logging && self.written + (p + row.len()) as u32 > self.entry.size {
            return Push::FileFull;
        }
        if p + row.len() > PENDING {
            return Push::Wait;
        }
        self.pending[p..p + row.len()].copy_from_slice(row);
        self.pending_len = (p + row.len()) as u16;
        Push::Queued
    }

    /// Request the stop: true = the next `poll`s end the log (`LogPass::End`) and cut its file, if
    /// it is created; false = none ran.
    pub fn stop(&mut self) -> bool {
        match self.state {
            State::Logging => {
                self.state = State::Stopping;
                self.deadline.granted();
                true
            }
            State::Starting => {
                self.state = State::Cancelled;
                true
            }
            State::Cancelled | State::Stopping | State::Cutting => true,
            State::Idle => false,
        }
    }

    /// A log is requested, running or stopping.
    pub fn active(&self) -> bool {
        !matches!(self.state, State::Idle | State::Cutting)
    }

    /// `poll` has nothing to do and a log can start.
    pub fn idle(&self) -> bool {
        self.state == State::Idle
    }

    /// The writer is in `state` (Logging: the file is created and no stop is asked).
    pub(crate) fn in_state(&self, state: State) -> bool {
        self.state == state
    }

    /// File bytes flushed to the drive.
    pub fn written(&self) -> u32 {
        self.written
    }

    /// Bytes waiting for the next flush.
    pub fn pending_len(&self) -> usize {
        self.pending_len as usize
    }

    /// One drive step a pass: create the file (Starting), flush waiting rows (Logging, rows waiting), flush + cut
    /// (Stopping, Cutting). Idle / Logging with nothing waiting: Pending, no lend.
    /// Cancelled: the end, no lend.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        match self.state {
            State::Idle => LogPass::Pending,
            State::Logging if self.pending_len == 0 => LogPass::Pending,
            State::Starting => self.create(drive, ms),
            State::Cancelled => self.ended(FileResult::LogStopped),
            State::Logging | State::Stopping | State::Cutting => self.write(drive, ms),
        }
    }

    fn create<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        if !drive.present() {
            return self.ended(FileResult::NoDrive);
        }
        let mut text = [0u8; 12];
        let name = fat::name83_text(&self.entry.name, &mut text);
        let r = drive.lend(|d, sector| -> Result<(Volume, Entry), FileResult> {
            let volume = Volume::mount(d).map_err(|_| FileResult::NotUsable)?;
            volume
                .create_log(
                    d,
                    sector,
                    "",
                    name,
                    LOG_BLOCKS,
                    &self.pending[..self.pending_len as usize],
                )
                .map(|e| (volume, e))
                .map_err(crate::open_error)
        });
        match self.deadline.settle(r, ms) {
            Ok(Ok((volume, entry))) => {
                drive.medium_changed();
                (self.volume, self.entry) = (volume, entry);
                self.flushed();
                self.state = State::Logging;
                LogPass::Started { capacity: entry.size }
            }
            Ok(Err(note)) => self.ended(note),
            Err(true) => self.ended(FileResult::Busy),
            Err(false) => LogPass::Pending,
        }
    }

    /// The waiting rows written at the end of the file; a log that stops or has ended is then cut
    /// to its length.
    fn write<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        let last = self.state != State::Logging;
        let r = drive.lend(|d, sector| -> Result<(), fat::Error<D::Error>> {
            let rows = &self.pending[..self.pending_len as usize];
            self.volume.append(d, sector, "", &self.entry, self.written, rows)?;
            if last {
                let written = self.written + u32::from(self.pending_len);
                self.volume.shrink_file(d, sector, "", &self.entry, written)?;
            }
            Ok(())
        });
        let r = match self.deadline.settle(r, ms) {
            Ok(r) => r,
            Err(true) if self.state != State::Cutting => {
                self.state = State::Cutting;
                return LogPass::End { note: FileResult::LogStopped, written: self.written };
            }
            Err(_) => return LogPass::Pending,
        };
        if last {
            drive.medium_changed();
        }
        if r.is_ok() {
            self.flushed();
            if !last {
                return LogPass::Pending;
            }
        }
        let told = self.state == State::Cutting;
        let end = self.ended(if r.is_ok() { FileResult::Saved } else { FileResult::LogStopped });
        if told { LogPass::Pending } else { end }
    }

    /// The waiting rows are on the drive.
    fn flushed(&mut self) {
        self.written += u32::from(self.pending_len);
        self.pending_len = 0;
    }

    fn ended(&mut self, note: FileResult) -> LogPass {
        self.state = State::Idle;
        self.deadline.granted();
        self.pending_len = 0;
        LogPass::End { note, written: self.written }
    }
}
