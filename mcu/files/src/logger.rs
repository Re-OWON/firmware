//! Data log of the app: the row text, the interval and the flush policy on the `log::LogWriter`.
//! Scope mode: one row per interval = elapsed seconds, then the shown auto-measure values as plain numbers in the header's unit (no value = empty field);
//! DMM mode: elapsed seconds, the reading text, its unit and the range text. Host-tested (tests/logger.rs); the fw
//! feeds it the clock, the values and the drive (fw pass files.rs) and starts / stops it (keys.rs, power.rs).
use crate::log::{LogPass, LogWriter, PENDING, Push, State};
use crate::{FileResult, Lend, SECTOR};
use core::fmt::Write as _;
use dmm::text::{range_text, unit_text, value_text};
use dmm::{Reading, Variant};
use fpgamap::measure::{Kind, Source, TYPE_NAMES, Value, chosen};
use fpgamap::text::rounded;
use fpgamap::user::Probe;

/// Row interval choices (Save > File > Interval option index): option text, interval in ms.
pub const INTERVALS: [(&str, u32); 3] = [("1 s", 1_000), ("10 s", 10_000), ("60 s", 60_000)];
/// The log file of File no. 1..8 (Save > File > Type Log csv).
pub const LOG_FILE_NAMES: [&str; 8] = numbered_names!("LOG", "CSV");
/// Longest row (bytes): the header of the 6 longest type names and 6 values of 15 characters with the time field fit inside.
pub const ROW_MAX: usize = 128;
/// Flush at least this often while rows wait (ms); also when the pending buffer cannot take one more row.
pub const FLUSH_MS: u32 = 10_000;

/// Unit of measure type `k` (`TYPE_NAMES` order): Freq Hz, Period / Rise / Fall / +PW / -PW s, levels in
/// the unit of `probe` (V, or A for a current probe).
fn type_unit(k: Kind, probe: Probe) -> &'static str {
    match k {
        Kind::Freq => "Hz",
        Kind::Period | Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth | Kind::Delay => {
            "s"
        }
        Kind::Gain => "dB",
        Kind::Phase => "deg",
        Kind::Duty => "%",
        Kind::Amp | Kind::Min | Kind::Max | Kind::PkPk | Kind::Mean | Kind::Rms => {
            probe.unit().text()
        }
    }
}

/// What a log records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogSource {
    /// The shown auto-measure types (mask of `UserSettings::measures_shown`) of channel `ch`; `probe` = its probe at
    /// the start (`UserSettings::measure_probe`: the header's level unit).
    Scope { mask: u16, ch: Source, probe: Probe },
    /// The DMM reading.
    Dmm,
}

/// One text row under construction.
pub struct Row {
    buf: [u8; ROW_MAX],
    len: usize,
}

impl Row {
    pub const fn new() -> Row {
        Row { buf: [0; ROW_MAX], len: 0 }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap_or("")
    }
}

impl Default for Row {
    fn default() -> Self {
        Row::new()
    }
}

impl core::fmt::Write for Row {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(ROW_MAX - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Elapsed time field: seconds with 3 decimals.
fn elapsed(r: &mut Row, ms: u32) {
    let _ = rounded(r, i64::from(ms), 3, 3);
}

/// Every log's first bytes (`header`; `recover` knows a log by them).
const HEADER_START: &str = "Elapsed s (interval ";

/// The header line of a log (interval, the shown type names with units / the DMM columns).
pub fn header(src: LogSource, interval: usize) -> Row {
    let mut r = Row::new();
    let _ = write!(r, "{HEADER_START}{})", INTERVALS[interval.min(INTERVALS.len() - 1)].0);
    match src {
        LogSource::Scope { mask, probe, .. } => {
            for (k, kind) in chosen(mask) {
                let _ = write!(r, ",{} ({})", TYPE_NAMES[k], type_unit(kind, probe));
            }
        }
        LogSource::Dmm => {
            let _ = r.write_str(",Reading,Unit,Range");
        }
    }
    let _ = r.write_str("\r\n");
    r
}

/// `v` as a plain number in the header's unit (`type_unit`), so a spreadsheet reads it.
fn number(r: &mut Row, v: Value, probe: Probe) {
    let (n, scale, decimals) = match v {
        Value::MilliHz(f) => (f as i64, 3, 3),
        Value::Ps(p) => (p as i64, 12, 12),
        Value::SignedPs(p) => (p, 12, 12),
        Value::Uv(u) => (u.saturating_mul(i64::from(probe.factor())), 6, 6),
        Value::MilliDb(m) => (m, 3, 2),
        Value::MilliDeg(m) => (m, 3, 1),
        Value::Permille(m) => (m, 1, 1),
    };
    let _ = rounded(r, n, scale, decimals);
}

/// One scope row at `elapsed_ms`: the values of the types of `mask` (`values` None = no values of the logged channel
/// on hand: all fields empty), levels at the probe tip with the factor of `probe` (the one set now). A level in another
/// unit than the header's (`start_probe`: the probe went from V to A during the log) is an empty field.
pub fn scope_row(
    elapsed_ms: u32,
    mask: u16,
    values: Option<&[Option<Value>; fpgamap::measure::Kind::COUNT]>,
    start_probe: Probe,
    probe: Probe,
) -> Row {
    let mut r = Row::new();
    elapsed(&mut r, elapsed_ms);
    for (k, kind) in chosen(mask) {
        let _ = r.write_char(',');
        if let Some(v) = values.and_then(|v| v[k]) {
            if type_unit(kind, probe) == type_unit(kind, start_probe) {
                number(&mut r, v, probe);
            }
        }
    }
    let _ = r.write_str("\r\n");
    r
}

/// One DMM row: the texts the DMM screen shows (overload = "OL"); no reading yet = empty fields.
pub fn dmm_row(elapsed_ms: u32, reading: Option<&Reading>, variant: Variant) -> Row {
    let mut r = Row::new();
    elapsed(&mut r, elapsed_ms);
    let _ = r.write_char(',');
    if let Some(x) = reading {
        let _ = r.write_str(value_text(x, variant).as_str());
        let _ = r.write_char(',');
        let _ = r.write_str(unit_text(x).as_str());
        let _ = r.write_char(',');
        let _ = r.write_str(range_text(x, variant).as_str());
    } else {
        let _ = r.write_str(",,");
    }
    let _ = r.write_str("\r\n");
    r
}

/// The running log: writer + interval + flush policy.
pub struct Logger {
    writer: LogWriter,
    src: LogSource,
    interval_ms: u32,
    start_ms: u32,
    next_ms: u32,
    last_flush_ms: u32,
    /// The file ran full: the log ends LogFull.
    full: bool,
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

impl Logger {
    pub const fn new() -> Logger {
        Logger {
            writer: LogWriter::new(),
            src: LogSource::Dmm,
            interval_ms: 1000,
            start_ms: 0,
            next_ms: 0,
            last_flush_ms: 0,
            full: false,
        }
    }

    /// A log runs (starting, logging or stopping): the auto power-off waits.
    pub fn active(&self) -> bool {
        self.writer.active()
    }

    /// `poll` has nothing to do (a log that ended while the drive was refused still has its file to
    /// cut).
    pub fn idle(&self) -> bool {
        self.writer.idle()
    }

    /// A log runs and takes rows.
    pub fn logging(&self) -> bool {
        self.writer.active() && !self.writer.in_state(State::Stopping)
    }

    pub fn source(&self) -> LogSource {
        self.src
    }

    pub fn written(&self) -> u32 {
        self.writer.written()
    }

    /// Request a log to root file `name` at interval option `interval`: the header is queued, the first row is due at
    /// once, the file is created by the next `poll`. Err: the writer's (Busy, BadName).
    pub fn start(
        &mut self,
        name: &str,
        interval: usize,
        src: LogSource,
        ms: u32,
    ) -> Result<(), FileResult> {
        self.writer.start(name)?;
        let interval = interval.min(INTERVALS.len() - 1);
        self.src = src;
        self.interval_ms = INTERVALS[interval].1;
        (self.start_ms, self.next_ms, self.last_flush_ms) = (ms, ms, ms);
        self.full = false;
        let _ = self.writer.push(header(src, interval).bytes());
        Ok(())
    }

    /// A row is due (cheap compare: the per-pass cost).
    pub fn due(&self, ms: u32) -> bool {
        self.logging() && ms.wrapping_sub(self.next_ms) < 1 << 31
    }

    /// Milliseconds since the start (the time field of a row).
    pub fn elapsed_ms(&self, ms: u32) -> u32 {
        ms.wrapping_sub(self.start_ms)
    }

    /// Queue the due row (call after `due`): the next row is one interval after the last one's due time. A full
    /// pending buffer keeps the row due and forces a flush; a full file ends the log (LogFull).
    pub fn push_row(&mut self, row: &Row, ms: u32) {
        match self.writer.push(row.bytes()) {
            Push::Queued => {
                self.next_ms = self.next_ms.wrapping_add(self.interval_ms);
                if ms.wrapping_sub(self.next_ms) < 1 << 31 {
                    self.next_ms = ms.wrapping_add(self.interval_ms); // behind (a long pass): no burst of rows
                }
            }
            Push::Wait => self.last_flush_ms = ms.wrapping_sub(FLUSH_MS),
            Push::FileFull => {
                self.full = true;
                self.stop();
            }
            Push::Refused => {}
        }
    }

    /// End the log: the rows waiting are flushed, the file is cut to its length (by `poll`s). False: nothing ran.
    pub fn stop(&mut self) -> bool {
        self.writer.stop()
    }

    /// Before a power-off or a restart: stop the log and end its file in one step (rows flushed, file cut to length).
    /// None: no log ran, its end is told already, or the drive refused (no retry: the caller has
    /// dropped the PC's
    /// transfer, waiting would not help).
    pub fn finish<D: Lend>(&mut self, drive: &mut D, ms: u32) -> Option<(FileResult, u32)> {
        if self.stop() { self.poll(drive, ms) } else { None }
    }

    /// One pass: a writer step only when it has work (file to create, stop to finish, or the flush policy: rows
    /// waiting and `FLUSH_MS` since the last flush / the buffer near full). Some(note, bytes) when the log ended.
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32) -> Option<(FileResult, u32)> {
        if self.writer.idle() {
            return None;
        }
        let pending = self.writer.pending_len();
        let flush = pending > 0
            && (pending + ROW_MAX > PENDING || ms.wrapping_sub(self.last_flush_ms) >= FLUSH_MS);
        if self.writer.in_state(State::Logging) && !flush {
            return None;
        }
        match self.writer.poll(drive, ms) {
            LogPass::End { note, written } => {
                let note =
                    if self.full && note == FileResult::Saved { FileResult::LogFull } else { note };
                self.full = false;
                return Some((note, written));
            }
            LogPass::Started { .. } | LogPass::Pending => {}
        }
        if self.writer.pending_len() == 0 {
            self.last_flush_ms = ms;
        }
        None
    }
}

/// At start, after `fat::recover`: a log that a power cut (or a PC's change of the drive) left at
/// its full length is
/// cut after its last whole row. Known by its name, a length of whole blocks and the header; its
/// end is the first
/// 0xFF (`log` header). A file without one, and one the drive cannot change, stays as it is.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once at boot
pub fn recover<D: fat::Disk>(disk: &mut D, buf: &mut fat::Sector) {
    let Ok(volume) = fat::Volume::mount(disk) else { return };
    for name in &LOG_FILE_NAMES {
        let Ok(Some(entry)) = volume.lookup(disk, name) else { continue };
        if !entry.is_plain() || !entry.size.is_multiple_of(SECTOR) {
            continue;
        }
        if let Some(end) = rows_end(disk, buf, &volume, &entry) {
            // an error: the next start tries again
            let _ = volume.shrink_file(disk, buf, "", &entry, end);
        }
    }
}

/// The end of the last whole row before the first 0xFF of log file `entry`; None = no log, no 0xFF
/// or a failed read.
fn rows_end<D: fat::Disk>(
    disk: &mut D,
    buf: &mut fat::Sector,
    volume: &fat::Volume,
    entry: &fat::Entry,
) -> Option<u32> {
    let (mut cursor, mut end) = (fat::Cursor::default(), 0);
    for at in (0..entry.size).step_by(SECTOR as usize) {
        volume.read_from(disk, entry, at, buf, &mut cursor).ok()?;
        if at == 0 && !buf.starts_with(HEADER_START.as_bytes()) {
            return None;
        }
        let erased = buf.iter().position(|&b| b == 0xFF);
        let rows = &buf[..erased.unwrap_or(buf.len())];
        if let Some(k) = rows.iter().rposition(|&b| b == b'\n') {
            end = at + k as u32 + 1;
        }
        if erased.is_some() {
            return Some(end);
        }
    }
    None
}
