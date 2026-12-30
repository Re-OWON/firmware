//! Data log of the app: the row text, the interval and the flush policy on the `log::LogWriter`.
//! Scope mode: one row per interval = elapsed seconds, then the shown auto-measure values as plain
//! numbers in the header's unit (no value = empty field); DMM mode: elapsed seconds, the reading
//! text, its unit and the range text; decode log: one row per decoded frame. Host-tested
//! (tests/logger.rs); the fw feeds it the clock, the values and the drive (fw pass files.rs) and
//! starts / stops it (keys.rs, power.rs).
use crate::log::{LogPass, LogWriter, PENDING, Push, State};
use crate::{FileResult, Lend, SECTOR};
use core::fmt::Write as _;
use dmm::Reading;
use dmm::text::{range_text, unit_text, value_text};
use scope_core::measure::{Kind, LevelUnit, Source, TYPE_NAMES, Value, chosen};
use scope_core::text::{Text24, rounded};
use scope_core::user::{SHOWN_MAX, SINGLE_KINDS};

mod cold;
pub use cold::recover;

mod hot;

/// Row interval choices (Save > File > Interval option index): option text, interval in ms.
pub const INTERVALS: [(&str, u32); 3] = [("1 s", 1_000), ("10 s", 10_000), ("60 s", 60_000)];
/// The log file of File no. 1..8 (Save > File > Type Log csv).
pub const LOG_FILE_NAMES: [&str; 8] = numbered_names!("LOG", "CSV");
/// Longest elapsed time (bytes): "4294967.295".
const ELAPSED_MAX: usize = 11;
/// The values a column has room for, in the counts of `Value`: any time to 11 days, any level to
/// 100 GV. One beyond them cannot be measured and is written as no value.
const COUNTS: core::ops::Range<i64> = 1 - 10i64.pow(17)..10i64.pow(18);
/// Longest text of a value in `COUNTS` (bytes): 18 digits and the point, or a sign less one digit.
const VALUE_MAX: usize = 19;
const LINE_END: &str = "\r\n";
/// Longest scope row of `types` columns (bytes).
const fn scope_row_max(types: usize) -> usize {
    ELAPSED_MAX + types * (1 + VALUE_MAX) + LINE_END.len()
}
/// Longest DMM row (bytes): three texts of the DMM screen.
const DMM_ROW_MAX: usize = ELAPSED_MAX + 3 * (1 + size_of::<Text24>()) + LINE_END.len();
/// Longest row of the decode log (bytes): the time with 6 decimals, the bus, type, data and error.
const DECODE_ROW_MAX: usize = ELAPSED_MAX + 4 + 4 * (1 + size_of::<Text24>()) + LINE_END.len();
/// Rows the decode log makes in one pass: their text is at most that of the data log's longest row.
const DECODE_ROWS_PER_PASS: usize = 2;
const _: () = assert!(DECODE_ROWS_PER_PASS * DECODE_ROW_MAX <= ROW_MAX);
/// Longest row (bytes): the `SINGLE_KINDS` types of Show = All. Every header is shorter.
pub const ROW_MAX: usize = scope_row_max(SINGLE_KINDS);
const _: () = assert!(SHOWN_MAX as usize <= SINGLE_KINDS && DMM_ROW_MAX <= ROW_MAX);
const _: () = assert!(ROW_MAX <= PENDING, "the writer refuses a row longer than its buffer");
/// Flush at least this often while rows wait (ms); also when the pending buffer cannot take one
/// more row.
pub const FLUSH_MS: u32 = 10_000;

/// Unit of measure type `k` (`TYPE_NAMES` order): Freq Hz, Period / Rise / Fall / +PW / -PW s,
/// levels in `level` (V, A for a current probe, W, V^2 or A^2 for Math AxB); "" = a plain ratio.
fn type_unit(k: Kind, level: LevelUnit) -> &'static str {
    match k {
        Kind::Freq => "Hz",
        Kind::Period | Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth | Kind::Delay => {
            "s"
        }
        Kind::Gain => "dB",
        Kind::Phase => "deg",
        Kind::Duty => "%",
        Kind::Apparent => "VA",
        Kind::PowerFactor => "",
        Kind::Amp | Kind::Min | Kind::Max | Kind::PkPk | Kind::Mean | Kind::Rms => level.text(),
    }
}

/// What a log records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogSource {
    /// The shown auto-measure types (mask of `UserSettings::measures_shown`) of channel `ch`;
    /// `unit` = the unit of its levels at the start (`UserSettings::level_unit`: the header's).
    Scope { mask: u32, ch: Source, unit: LevelUnit },
    /// The DMM reading.
    Dmm,
    /// The frames of the live decodes after the one of `LiveList::count` `after`.
    Decode { after: u32 },
}

/// Where the decode log stands in the last live list it saw.
#[derive(Clone, Copy)]
struct Place {
    /// `LiveList::count` of the list.
    list: u32,
    /// Its rows (one per entry, one more for a full list) and the next one to queue.
    rows: usize,
    next: usize,
    /// Rows left out or gone before they were queued, not told in the file yet.
    lost: u32,
}

impl Place {
    const fn after(list: u32) -> Place {
        Place { list, rows: 0, next: 0, lost: 0 }
    }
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
    /// All of `s`, or an error and nothing of it.
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.buf[self.len..].get_mut(..s.len()).ok_or(core::fmt::Error)?;
        room.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

/// Elapsed time field: seconds with 3 decimals.
fn elapsed(r: &mut Row, ms: u32) {
    let _ = rounded(r, i64::from(ms), 3, 3);
}

/// Every log's first bytes (`header`; `recover` knows a log by them).
const HEADER_START: &str = "Elapsed s";
/// The columns of a DMM log.
const DMM_COLUMNS: &str = ",Reading,Unit,Range";
/// The columns of a decode log.
const DECODE_COLUMNS: &str = ",Bus,Type,Data,Error";

/// The header line of a log (interval, the shown type names with units / the DMM columns).
pub fn header(src: LogSource, interval: usize) -> Row {
    let mut r = Row::new();
    let _ = r.write_str(HEADER_START);
    if !matches!(src, LogSource::Decode { .. }) {
        let _ = write!(r, " (interval {})", INTERVALS[interval.min(INTERVALS.len() - 1)].0);
    }
    match src {
        LogSource::Scope { mask, unit, .. } => {
            for (k, kind) in chosen(mask) {
                let _ = write!(r, ",{}", TYPE_NAMES[k]);
                let unit = type_unit(kind, unit);
                if !unit.is_empty() {
                    let _ = write!(r, " ({unit})");
                }
            }
        }
        LogSource::Dmm => {
            let _ = r.write_str(DMM_COLUMNS);
        }
        LogSource::Decode { .. } => {
            let _ = r.write_str(DECODE_COLUMNS);
        }
    }
    let _ = r.write_str(LINE_END);
    r
}

/// `v` as a plain number in the header's unit (`type_unit`), so a spreadsheet reads it; nothing for
/// one beyond `COUNTS`. A level of the other form than `unit` (measured before the Math choice
/// changed) writes nothing.
fn number(r: &mut Row, v: Value, unit: LevelUnit) {
    let (n, scale, decimals) = match v {
        Value::MilliHz(f) => (i64::try_from(f).unwrap_or(i64::MAX), 3, 3),
        Value::Ps(p) => (i64::try_from(p).unwrap_or(i64::MAX), 12, 12),
        Value::SignedPs(p) => (p, 12, 12),
        Value::MilliDb(m) => (m, 3, 2),
        Value::MilliDeg(m) => (m, 3, 1),
        Value::Permille(m) => (m, 1, 1),
        Value::PowerFactor(m) => (m, 3, 3),
        Value::NanoVa(n) => (n, 9, 6),
        Value::Uv(u) => match unit {
            LevelUnit::Probe(p) => (u.saturating_mul(i64::from(p.factor())), 6, 6),
            _ => return,
        },
        Value::Product(n) => match unit {
            LevelUnit::Probe(_) => return,
            _ => (n, 9, 6),
        },
    };
    if COUNTS.contains(&n) {
        let _ = rounded(r, n, scale, decimals);
    }
}

/// One scope row at `elapsed_ms`: the values of the types of `mask` (`values` None = no values of
/// the logged channel on hand: all fields empty), levels at the probe tip in `unit` (the one set
/// now). A level in another unit than the header's (`start_unit`: the probe or the Math choice
/// changed during the log) is an empty field.
pub fn scope_row(
    elapsed_ms: u32,
    mask: u32,
    values: Option<&[Option<Value>; scope_core::measure::Kind::COUNT]>,
    start_unit: LevelUnit,
    unit: LevelUnit,
) -> Row {
    let mut r = Row::new();
    elapsed(&mut r, elapsed_ms);
    for (k, kind) in chosen(mask) {
        let _ = r.write_char(',');
        if let Some(v) = values.and_then(|v| v[k]) {
            if type_unit(kind, unit) == type_unit(kind, start_unit) {
                number(&mut r, v, unit);
            }
        }
    }
    let _ = r.write_str(LINE_END);
    r
}

/// A text of the screen in the log: its micro sign (U+03BC) is an ASCII `u`.
fn log_text(r: &mut Row, screen: &str) {
    for c in screen.chars() {
        let _ = r.write_char(if c == '\u{3bc}' { 'u' } else { c });
    }
}

/// One DMM row: the texts the DMM screen shows (overload = "OL") through `log_text`; no reading yet
/// = empty fields.
pub fn dmm_row(elapsed_ms: u32, reading: Option<&Reading>) -> Row {
    let mut r = Row::new();
    elapsed(&mut r, elapsed_ms);
    let _ = r.write_char(',');
    if let Some(x) = reading {
        let _ = r.write_str(value_text(x).as_str());
        let _ = r.write_char(',');
        log_text(&mut r, unit_text(x).as_str());
        let _ = r.write_char(',');
        log_text(&mut r, range_text(x).as_str());
    } else {
        let _ = r.write_str(",,");
    }
    let _ = r.write_str(LINE_END);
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
    decoded: Place,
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
            decoded: Place::after(0),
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
        self.writer.in_state(State::Starting) || self.writer.in_state(State::Logging)
    }

    pub fn source(&self) -> LogSource {
        self.src
    }

    /// Longest row of this log (bytes).
    fn row_max(&self) -> usize {
        match self.src {
            LogSource::Scope { mask, .. } => scope_row_max(mask.count_ones() as usize),
            LogSource::Dmm => DMM_ROW_MAX,
            LogSource::Decode { .. } => DECODE_ROW_MAX,
        }
    }

    pub fn written(&self) -> u32 {
        self.writer.written()
    }

    /// Request a log to root file `name` at interval option `interval`: the header is queued, the
    /// first row is due at once, the file is created by the next `poll`. Err: the writer's (Busy,
    /// BadName).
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
        if let LogSource::Decode { after } = src {
            self.decoded = Place::after(after);
        }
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

    /// Queue the due row (call after `due`): the next row is one interval after the last one's due
    /// time. A row that `queue` did not take stays due.
    pub fn push_row(&mut self, row: &Row, ms: u32) {
        if self.queue(row, ms) {
            self.next_ms = self.next_ms.wrapping_add(self.interval_ms);
            if ms.wrapping_sub(self.next_ms) < 1 << 31 {
                // behind (a long pass): no burst of rows
                self.next_ms = ms.wrapping_add(self.interval_ms);
            }
        }
    }

    /// Queue `row`; false = not taken. A full pending buffer forces a flush; a full file ends the
    /// log (LogFull).
    fn queue(&mut self, row: &Row, ms: u32) -> bool {
        match self.writer.push(row.bytes()) {
            Push::Queued => return true,
            Push::Wait => self.last_flush_ms = ms.wrapping_sub(FLUSH_MS),
            Push::FileFull => {
                self.full = true;
                self.stop();
            }
            Push::Refused => {}
        }
        false
    }

    /// End the log: the rows waiting are flushed, the file is cut to its length (by `poll`s); no
    /// file if it is not created yet. `poll` gives the end. False: nothing ran.
    pub fn stop(&mut self) -> bool {
        self.writer.stop()
    }

    /// Before a power-off or a restart: stop the log and end its file in one step (rows flushed,
    /// file cut to length). None: no log ran, its end is told already, or the drive refused (no
    /// retry: the caller has dropped the PC's transfer, waiting would not help).
    pub fn finish<D: Lend>(&mut self, drive: &mut D, ms: u32) -> Option<(FileResult, u32)> {
        if self.stop() { self.poll(drive, ms) } else { None }
    }
}

/// `block` starts with a whole header line (`header`): a unit in brackets or the DMM columns before
/// its line end. Some firmware versions cut a header or row of over 128 bytes there, line end
/// included: their first line has no end, or it is the header and a row in one and ends in a value.
fn has_whole_header(block: &[u8]) -> bool {
    let line = block.split_inclusive(|&b| b == b'\n').next().unwrap_or(&[]);
    line.strip_suffix(LINE_END.as_bytes()).is_some_and(|l| {
        l.ends_with(b")")
            || l.ends_with(DMM_COLUMNS.as_bytes())
            || l.ends_with(DECODE_COLUMNS.as_bytes())
    })
}

/// The end of the text of log file `entry`, which the first 0xFF follows: the last line end, as a
/// row without one was cut by the power loss. In a log with a cut header whole rows have none
/// either: all its text counts. None = no log, no 0xFF or a failed read.
fn rows_end<D: fat::Disk>(
    disk: &mut D,
    buf: &mut fat::Sector,
    volume: &fat::Volume,
    entry: &fat::Entry,
) -> Option<u32> {
    let (mut cursor, mut end, mut whole_lines) = (fat::Cursor::default(), 0, true);
    for at in (0..entry.size).step_by(SECTOR as usize) {
        volume.read_from(disk, entry, at, buf, &mut cursor).ok()?;
        if at == 0 {
            if !buf.starts_with(HEADER_START.as_bytes()) {
                return None;
            }
            whole_lines = has_whole_header(buf);
        }
        let erased = buf.iter().position(|&b| b == 0xFF);
        let text = &buf[..erased.unwrap_or(buf.len())];
        let last_line_end = text.iter().rposition(|&b| b == b'\n').map(|k| k + 1);
        if let Some(kept) = if whole_lines { last_line_end } else { Some(text.len()) } {
            end = at + kept as u32;
        }
        if erased.is_some() {
            return Some(end);
        }
    }
    None
}
