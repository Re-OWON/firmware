//! Data log writer: rows of text appended to one root file of the SPI0 user drive while the scope runs.
//! Drive-layer part only; the menu item, the row text, the interval and the power-off hooks are the caller's.
//!
//! Life of a log (one lend of the MSC block per step, each refused at most `LEND_DEADLINE_MS`):
//!  - `start(name)`: the next `poll` creates the file (fat `create_log`): min(largest free run, `LOG_BLOCKS`)
//!    blocks of 4096 bytes in contiguous clusters, entry full length; no free cluster = end Full,
//!    nothing written;
//!  - `push(row)`: the row waits in RAM (`PENDING` bytes at most; the only state between flushes: the lent block is
//!    the MSC block and cannot hold a half-filled cluster between passes);
//!  - `poll` with rows waiting: one flush = fat `append` (read-modify-write of the current cluster, through
//!    `write_cluster`'s host-change re-check); the FAT and the directory are not written;
//!  - `stop()`: the next `poll` flushes the rows still waiting, then fat `shrink_file` (entry length = bytes
//!    written, then the unused chain freed).
//!
//! A failed re-check (the host changed the drive over USB) or a lend refused for `LEND_DEADLINE_MS` ends the log with
//! end LogStopped and no further write: the file stays full length (its unwritten part = old drive contents).
//!
//! Power-loss order (each step one 4 KB sector write; a cut between two steps):
//!  1 FAT (chain allocated)      -> cut: lost clusters only (fsck reclaims them), no file;
//!  2 directory (entry, full length) -> cut: a full-length file, its logged rows + old drive contents after them;
//!  3.. data clusters (flushes)  -> cut: a full-length file (the rows of the last flush done);
//!  n-1 directory (length = bytes written) -> cut: the chain longer than the entry (fsck truncates: lost clusters);
//!  n FAT (chain cut, tail freed) -> clean.
//! Never an entry pointing at free clusters or past its chain.
use crate::{FileResult, Lend, LendDeadline};
use fat::{Entry, Sector, Volume};

/// Pending row buffer (bytes): rows wait here between flushes.
pub const PENDING: usize = 256;
/// Largest log file (blocks of 4096 bytes, whatever the cluster size: 1 MB).
pub const LOG_BLOCKS: u32 = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Idle,
    /// The file is created in the next granted lend (`entry.name` holds the 8.3 name).
    Starting,
    Logging,
    /// Rows still waiting are flushed, then the file is cut to its length, in the next granted lend.
    Stopping,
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
    /// The log ended (writer idle): Saved (stopped, length set), Full, Exists, NoDrive, NotUsable, WriteError,
    /// Busy (start lend refused for the deadline), LogStopped (a failed re-check / write, or a lend refused for the
    /// deadline while logging).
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

    /// Request the stop: true = the next `poll`s flush and cut the file (`LogPass::End`); false = no file (idle now).
    pub fn stop(&mut self) -> bool {
        match self.state {
            State::Logging => {
                self.state = State::Stopping;
                self.deadline.granted();
                true
            }
            State::Stopping => true,
            State::Starting | State::Idle => {
                self.state = State::Idle;
                self.pending_len = 0;
                false
            }
        }
    }

    /// A log is requested, running or stopping.
    pub fn active(&self) -> bool {
        self.state != State::Idle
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
    /// (Stopping). Idle / Logging with nothing waiting: Pending, no lend.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        match self.state {
            State::Idle => LogPass::Pending,
            State::Logging if self.pending_len == 0 => LogPass::Pending,
            State::Starting => self.create(drive, ms),
            State::Logging => self.flush(drive, ms),
            State::Stopping => self.finish(drive, ms),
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
                .create_log(d, sector, "", name, LOG_BLOCKS)
                .map(|e| (volume, e))
                .map_err(crate::open_error)
        });
        match self.deadline.settle(r, ms) {
            Ok(Ok((volume, entry))) => {
                drive.medium_changed();
                (self.volume, self.entry, self.written) = (volume, entry, 0);
                self.state = State::Logging;
                LogPass::Started { capacity: entry.size }
            }
            Ok(Err(note)) => self.ended(note),
            Err(true) => self.ended(FileResult::Busy),
            Err(false) => LogPass::Pending,
        }
    }

    /// The waiting rows appended at `written` (in the lent block).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn append<D: Lend>(&self, d: &mut D, sector: &mut Sector) -> Result<(), fat::Error<D::Error>> {
        let mut text = [0u8; 12];
        let name = fat::name83_text(&self.entry.name, &mut text);
        let rows = &self.pending[..self.pending_len as usize];
        self.volume.append(d, sector, name, &self.entry, self.written, rows)
    }

    fn flush<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        let r = drive.lend(|d, sector| self.append(d, sector));
        match self.deadline.settle(r, ms) {
            Ok(Ok(())) => {
                self.written += u32::from(self.pending_len);
                self.pending_len = 0;
                LogPass::Pending
            }
            Ok(Err(_)) | Err(true) => self.ended(FileResult::LogStopped),
            Err(false) => LogPass::Pending,
        }
    }

    fn finish<D: Lend>(&mut self, drive: &mut D, ms: u32) -> LogPass {
        let r = drive.lend(|d, sector| -> Result<u32, ()> {
            let mut written = self.written;
            if self.pending_len > 0 {
                self.append(d, sector).map_err(|_| ())?;
                written += u32::from(self.pending_len);
            }
            let mut text = [0u8; 12];
            let name = fat::name83_text(&self.entry.name, &mut text);
            self.volume.shrink_file(d, sector, name, &self.entry, written).map_err(|_| ())?;
            Ok(written)
        });
        let r = match self.deadline.settle(r, ms) {
            Ok(r) => r,
            Err(overdue) => {
                return if overdue { self.ended(FileResult::LogStopped) } else { LogPass::Pending };
            }
        };
        drive.medium_changed();
        match r {
            Ok(written) => {
                (self.written, self.pending_len) = (written, 0);
                self.ended(FileResult::Saved)
            }
            Err(()) => self.ended(FileResult::LogStopped),
        }
    }

    fn ended(&mut self, note: FileResult) -> LogPass {
        self.state = State::Idle;
        self.deadline.granted();
        self.pending_len = 0;
        LogPass::End { note, written: self.written }
    }
}
