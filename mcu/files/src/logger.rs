//! Data log of the app: the row text, the interval and the flush policy on the `log::LogWriter`.
//! Scope mode: one row per interval = elapsed seconds, then the shown auto-measure values as plain numbers in the header's unit (no value = empty field);
//! DMM mode: elapsed seconds, the reading text, its unit and the range text. Host-tested (tests/logger.rs); the fw
//! feeds it the clock, the values and the drive (fw pass files.rs) and starts / stops it (keys.rs, power.rs).
use crate::log::{LogPass, LogWriter, Push, State, PENDING};
use crate::{FileResult, Lend};
use core::fmt::Write as _;
use dmm::{Reading, Variant};
use fpgamap::csv::fixed;
use fpgamap::measure::Value;
use fpgamap::user::{tag_factor, tag_unit};
use ui::dmm_screen::{range_text, unit_text, value_text};
use ui::measure_view::chosen;

/// Row interval choices (Save > File > Interval option index) in ms.
pub const INTERVAL_MS: [u32; 3] = [1_000, 10_000, 60_000];
/// The Interval option texts.
pub const INTERVAL_NAMES: [&str; 3] = ["1 s", "10 s", "60 s"];
/// The log file of File no. 1..8 (Save > File > Type Log csv).
pub const LOG_FILE_NAMES: [&str; 8] = numbered_names!("LOG", "CSV");
/// Longest row (bytes): the header of the 6 longest type names and 6 values of 15 characters with the time field fit inside.
pub const ROW_MAX: usize = 128;
/// Flush at least this often while rows wait (ms); also when the pending buffer cannot take one more row.
pub const FLUSH_MS: u32 = 10_000;

/// Unit of measure type `k` (ui::menu::MEASURE_TYPES order): Freq Hz, Period / Rise / Fall / +PW / -PW s, levels in
/// the unit of `probe` (V, or A for a current probe).
fn type_unit(k: usize, probe: u16) -> &'static str {
    match k {
        0 => "Hz",
        1 | 8..=11 | 14 => "s",
        12 => "dB",
        13 => "deg",
        15 => "%",
        _ => tag_unit(probe),
    }
}

/// What a log records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// The shown auto-measure types (mask of `UserSettings::measures_shown`) of channel `ch`; `probe` = its probe tag at
    /// the start (`UserSettings::measure_probe`: the header's level unit).
    Scope { mask: u16, ch: u8, probe: u16 },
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
    let _ = fixed(r, ms as i64, 3, 3);
}

/// The header line of a log (interval, the shown type names with units / the DMM columns).
pub fn header(src: Source, interval: usize) -> Row {
    let mut r = Row::new();
    let _ = write!(r, "Elapsed s (interval {})", INTERVAL_NAMES[interval.min(2)]);
    match src {
        Source::Scope { mask, probe, .. } => {
            for (k, _) in chosen(mask) {
                let _ = write!(r, ",{} ({})", ui::menu::MEASURE_TYPES[k], type_unit(k, probe));
            }
        }
        Source::Dmm => {
            let _ = r.write_str(",Reading,Unit,Range");
        }
    }
    let _ = r.write_str("\r\n");
    r
}

/// `v` as a plain number in the header's unit (`type_unit`), so a spreadsheet reads it.
fn number(r: &mut Row, v: Value, probe: u16) {
    let (n, scale, decimals) = match v {
        Value::MilliHz(f) => (f as i64, 3, 3),
        Value::Ps(p) => (p as i64, 12, 12),
        Value::SignedPs(p) => (p, 12, 12),
        Value::Uv(u) => (u.saturating_mul(i64::from(tag_factor(probe))), 6, 6),
        Value::MilliDb(m) => (m, 3, 2),
        Value::MilliDeg(m) => (m, 3, 1),
        Value::Permille(m) => (m, 1, 1),
    };
    let _ = fixed(r, n, scale, decimals);
}

/// One scope row at `elapsed_ms`: the values of the types of `mask` (`values` None = no values of the logged channel
/// on hand: all fields empty), levels at the probe tip with the factor of `probe` (the tag now). A level in another
/// unit than the header's (`start_probe`: the probe went from V to A during the log) is an empty field.
pub fn scope_row(elapsed_ms: u32, mask: u16, values: Option<&[Option<Value>; fpgamap::measure::Kind::COUNT]>, start_probe: u16, probe: u16) -> Row {
    let mut r = Row::new();
    elapsed(&mut r, elapsed_ms);
    for (k, _) in chosen(mask) {
        let _ = r.write_char(',');
        if let Some(v) = values.and_then(|v| v[k]) {
            if type_unit(k, probe) == type_unit(k, start_probe) {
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
    src: Source,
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
            src: Source::Dmm,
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

    /// A log runs and takes rows.
    pub fn logging(&self) -> bool {
        self.writer.active() && !self.writer.in_state(State::Stopping)
    }

    pub fn source(&self) -> Source {
        self.src
    }

    pub fn written(&self) -> u32 {
        self.writer.written()
    }

    /// Request a log to root file `name` at interval option `interval`: the header is queued, the first row is due at
    /// once, the file is created by the next `poll`. Err: the writer's (Busy, BadName).
    pub fn start(&mut self, name: &str, interval: usize, src: Source, ms: u32) -> Result<(), FileResult> {
        self.writer.start(name)?;
        let interval = interval.min(INTERVAL_MS.len() - 1);
        self.src = src;
        self.interval_ms = INTERVAL_MS[interval];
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

    /// Before a power-off (power key, auto-off, low battery): stop the log and poll it to its end (rows flushed, file
    /// cut to length); `now` reads the ms clock (a refused lend ends the log after `LEND_DEADLINE_MS`). None: no log ran.
    pub fn finish<D: Lend>(&mut self, drive: &mut D, mut now: impl FnMut() -> u32) -> Option<(FileResult, u32)> {
        if !self.stop() {
            return None;
        }
        for _ in 0..1_000_000 {
            if let Some(end) = self.poll(drive, now()) {
                return Some(end);
            }
        }
        None
    }

    /// One pass: a writer step only when it has work (file to create, stop to finish, or the flush policy: rows
    /// waiting and `FLUSH_MS` since the last flush / the buffer near full). Some(note, bytes) when the log ended.
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32) -> Option<(FileResult, u32)> {
        if !self.writer.active() {
            return None;
        }
        let pending = self.writer.pending_len();
        let flush = pending > 0 && (pending + ROW_MAX > PENDING || ms.wrapping_sub(self.last_flush_ms) >= FLUSH_MS);
        if self.writer.in_state(State::Logging) && !flush {
            return None;
        }
        match self.writer.poll(drive, ms) {
            LogPass::End { note, written } => {
                let note = if self.full && note == FileResult::Saved { FileResult::LogFull } else { note };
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
