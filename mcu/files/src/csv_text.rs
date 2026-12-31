//! CSV export, Save -> File -> Wave csv: the source channel as one text file, one text format (the
//! header `Csv::header`, rows by `Csv::row`), written front to back by one `RowCursor`; two sources
//! of the codes: the display window (`WindowRows`, sized first with `len`) and the whole record
//! (depth K32 / K64, `RecordExport`, which opens the file with an upper bound `max_len`). A
//! Peak-detect record gives two rows per pair, the minimum and then the maximum. Layout: CRLF, nine
//! 'label,value' header lines, a blank line, 'index,CHn_Voltage(V)', one row per point. More in
//! README.md, section "csv_text".

use core::fmt::{self, Write};
use scope_core::channel::ChannelId;
use scope_core::num::pow10;
use scope_core::text::{rounded, write_dec};

/// Header labels in file order (CSV layout kept compatible with the original firmware).
pub const LABELS: [&str; 9] = [
    "Channel\t\t\t  :",
    "Frequency\t\t\t  :",
    "Period \t\t\t  :",
    "PK-PK\t\t\t\t  :",
    "Average\t\t\t  :",
    "Vertical pos\t\t  :",
    "Probe attenuation\t  :",
    "Voltage per ADC value:",
    "Time interval\t\t  :",
];

/// The label in the place of `LABELS[7]` with a current probe.
const AMP_PER_CODE: &str = "Current per ADC value:";

/// One waveform export. Samples are signed ADC codes (read-out FIFO), 0 = the screen centre; GND
/// sits at the trace position, so a row prints `code * uv_per_code - pos_uv`.
#[derive(Clone, Copy)]
pub struct Csv<'a> {
    /// Source channel.
    pub ch: ChannelId,
    pub freq_milli_hz: Option<u64>,
    pub period_ps: Option<u64>,
    pub pkpk_uv: Option<i64>,
    pub mean_uv: Option<i64>,
    /// Trace position (screen offset) in uV = pos code * uv_per_code (GND's code above the centre).
    pub pos_uv: i64,
    /// Probe factor shown (10X probe only, feature decision).
    pub probe: u16,
    /// A current probe (user::AMP): the values are amperes, the header names 'Current(A)'.
    pub amp: bool,
    /// Volts per code in uV (V/div / 25 px per div; every VDIV_UV entry divides evenly).
    pub uv_per_code: u64,
    /// Time between two rows in ps (window span / points).
    pub interval_ps: u64,
    /// The rows of a display-window export; empty for a whole record (`RecordExport` reads them).
    pub samples: &'a [i8],
}

/// Counts the bytes and copies the ones inside [offset, offset + out.len()).
struct Sink<'b> {
    pos: u32,
    offset: u32,
    out: &'b mut [u8],
    copied: usize,
}

impl Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if let Some(i) = self.pos.checked_sub(self.offset) {
                if let Some(d) = self.out.get_mut(i as usize) {
                    *d = b;
                    self.copied += 1;
                }
            }
            self.pos += 1;
        }
        Ok(())
    }
}

/// Time in ps with a unit (2 decimals): nS / uS / mS / S ('uS' spelling kept for compatibility).
fn time(w: &mut dyn Write, ps: u64) -> fmt::Result {
    scaled(w, ps, &[(3, "nS"), (6, "uS"), (9, "mS")], &(12, "S"))
}

/// Frequency with a unit: below 1 Hz whole mHz with the screen's 4 significant digits ("4.000mHz",
/// "14.00mHz", "999.0mHz"); from 1 Hz up 2 decimals in Hz / KHz / MHz (0 = "0.00Hz").
fn freq(mut w: &mut dyn Write, milli_hz: u64) -> fmt::Result {
    if (1..1000).contains(&milli_hz) {
        write_dec(&mut w, milli_hz, 0)?;
        w.write_char('.')?;
        write_dec(&mut w, 0, 3 - milli_hz.ilog10() as usize)?;
        return w.write_str("mHz");
    }
    scaled(w, milli_hz, &[(3, "Hz"), (6, "KHz")], &(9, "MHz"))
}

/// 2 decimals in the first unit whose ROUNDED value stays below 1000 (999.999 us -> '1.00mS', not
/// '1000.00uS'); the last unit takes the rest.
fn scaled(
    w: &mut dyn Write,
    v: u64,
    smaller: &[(u32, &str)],
    largest: &(u32, &str),
) -> fmt::Result {
    let v = v.min(i64::MAX as u64);
    let fits = |scale: u32| {
        let div = pow10(scale - 2);
        (v + div / 2) / div < 100_000
    };
    let &(scale, unit) = smaller.iter().find(|&&(scale, _)| fits(scale)).unwrap_or(largest);
    rounded(w, v as i64, scale, 2)?;
    w.write_str(unit)
}

impl Csv<'_> {
    /// Decimals of the volts column: 2, more while one code is below one unit of the last digit
    /// (max 6).
    pub fn decimals(&self) -> u32 {
        let mut d = 2;
        while d < 6 && self.uv_per_code < pow10(6 - d) {
            d += 1;
        }
        d
    }

    fn volts(&self, w: &mut dyn Write, uv: i64) -> fmt::Result {
        rounded(w, uv, 6, self.decimals())?;
        w.write_str(if self.amp { "A" } else { "V" })
    }

    fn header(&self, w: &mut dyn Write) -> fmt::Result {
        let ch = self.ch.index() + 1;
        let opt = |w: &mut dyn Write, v: Option<i64>| match v {
            Some(uv) => self.volts(w, uv),
            None => w.write_str("?"),
        };
        write!(w, "{},CH{}\r\n", LABELS[0], ch)?;
        write!(w, "{},", LABELS[1])?;
        match self.freq_milli_hz {
            Some(f) => freq(w, f)?,
            None => w.write_str("?")?,
        }
        write!(w, "\r\n{},", LABELS[2])?;
        match self.period_ps {
            Some(t) => time(w, t)?,
            None => w.write_str("?")?,
        }
        write!(w, "\r\n{},", LABELS[3])?;
        opt(w, self.pkpk_uv)?;
        write!(w, "\r\n{},", LABELS[4])?;
        opt(w, self.mean_uv)?;
        write!(w, "\r\n{},", LABELS[5])?;
        self.volts(w, self.pos_uv)?;
        let (code_size, unit) = if self.amp { (AMP_PER_CODE, "A/A") } else { (LABELS[7], "V/A") };
        write!(w, "\r\n{},{}X\r\n{},", LABELS[6], u32::from(self.probe), code_size)?;
        rounded(w, self.uv_per_code.min(i64::MAX as u64) as i64, 6, 6)?;
        write!(w, "{unit}\r\n{},", LABELS[8])?;
        time(w, self.interval_ps)?;
        write!(
            w,
            "\r\n\r\nindex,CH{}_{}\r\n",
            ch,
            if self.amp { "Current(A)" } else { "Voltage(V)" }
        )
    }

    /// Row `i` of code `code` with `dec` decimals (`decimals`): 'index,volts' CRLF.
    fn row(&self, w: &mut dyn Write, i: u32, code: i8, dec: u32) -> fmt::Result {
        write!(w, "{i},")?;
        rounded(w, i64::from(code) * self.uv_per_code as i64 - self.pos_uv, 6, dec)?;
        w.write_str("\r\n")
    }

    /// Bytes of the whole file: the header and the rows of `samples`.
    #[expect(
        clippy::len_without_is_empty,
        reason = "len is the byte length of the whole file, not an element count; an is_empty \
                  would have no caller"
    )]
    pub fn len(&self) -> u32 {
        let mut s = Sink { pos: 0, offset: u32::MAX, out: &mut [], copied: 0 };
        let _ = self.header(&mut s);
        let dec = self.decimals();
        for (i, &code) in self.samples.iter().enumerate() {
            let _ = self.row(&mut s, i as u32, code, dec);
        }
        s.pos
    }
}

/// Points, rows and row interval of the display-window CSV (deep-depth the file is the display
/// window, <= WIN_MAX points; every save except a held K32 / K64 record, which exports the whole
/// record: `RecordExport`). Zip windows hold (max, min) pairs: one row per pair (the mean), with
/// Peak detect (`peak`) two (the minimum, then the maximum); the interval = the screen span (DIVS
/// divisions) / rows. INTERP windows: the v3 FPGA reads them as PASS (no INTERP read-out), so the
/// file holds raw samples, one row each at the sample interval: those of the window and
/// `trig_align::SPARE` more on each side, as far as the trigger alignment can move the trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRows {
    pub n: usize,
    pub zip: bool,
    /// A Zip window of a PEAK record: both values of a pair are rows.
    pub peak: bool,
    pub rows: usize,
    pub interval_ps: u64,
}

impl WindowRows {
    /// The rows of the window that hold written samples: the first `head` and the last `tail` read
    /// points are stale data of an earlier fill (`mask`: a roll's `Window::roll_miss` = head, a cut
    /// deep record's `Window::cut_mask`), so the export leaves them out. A zip pair is dropped (its
    /// one row, or both with Peak detect) when either of its points is stale. `rows` = the row
    /// samples of the whole window (`self.rows` of them); the index column of the file counts from
    /// the first valid row.
    pub fn valid_samples<'a>(&self, rows: &'a [i8], head: u32, tail: u32) -> &'a [i8] {
        let points = |p: u32| match (self.zip, self.peak) {
            (_, true) => p.next_multiple_of(2),
            (true, false) => p.div_ceil(2),
            (false, false) => p,
        } as usize;
        let end = self.rows.min(rows.len());
        let start = points(head).min(end);
        &rows[start..end - points(tail).min(end - start)]
    }

    /// An INTERP display window `win` as the raw samples its CSV holds: `n` PASS points from
    /// `trig_align::SPARE` samples before its first one (the v3 FPGA has no INTERP read-out); any
    /// other window is itself. The one place the CSV window is built: `take_window` and `mask` both
    /// start from it. It can reach past the ends of the record: `mask` cuts it there.
    fn raw_window(&self, win: &scope_core::window::Window) -> scope_core::window::Window {
        use scope_core::trig_align::SPARE;
        use scope_core::window::{Mode, Window};
        match win.mode {
            Mode::Interp(_) => {
                Window::new(Mode::Pass, win.first() - i32::from(SPARE), self.n as u16)
            }
            _ => *win,
        }
    }

    /// The window this CSV take is written with for display window `win`: itself, an INTERP window
    /// as its raw samples (`raw_window`).
    pub fn take_window(&self, win: &scope_core::window::Window) -> scope_core::window::Window {
        self.raw_window(win)
    }

    /// The read points of this CSV take of display window `win` that hold no written sample, as
    /// (head, tail) for `valid_samples` (`Partial::mask` of the written part `part`,
    /// `take::read_part` at the take's READY): a roll record (running or held) =
    /// (`Window::roll_miss`, 0); a held deep record cut by a stop request = `Window::cut_mask` (a
    /// complete or whole record = (0, 0)). An INTERP window's CSV holds raw samples (`raw_window`):
    /// of any record, those outside its written samples.
    #[inline(never)]
    pub fn mask(
        &self,
        acq: &scope_core::acq::Acq,
        win: &scope_core::window::Window,
        part: scope_core::setup::Partial,
    ) -> (u32, u32) {
        match win.mode {
            scope_core::window::Mode::Interp(_) => self.raw_window(win).cut_mask(part.samples(acq)),
            _ => part.mask(acq, win),
        }
    }
}

/// The rows of the display window `win` of the record of `acq` (`setup::display_window`: a held
/// record's window may have another time base than the record), each the samples it stands for
/// apart.
pub fn window_rows(acq: &scope_core::acq::Acq, win: &scope_core::window::Window) -> WindowRows {
    use scope_core::trig_align::SPARE;
    use scope_core::window::{Mode, WIN_MAX};
    if let Mode::Interp(_) = win.mode {
        let n = (win.span() as usize + 2 * usize::from(SPARE)).clamp(1, WIN_MAX as usize);
        return WindowRows { n, zip: false, peak: false, rows: n, interval_ps: sample_ps(acq) };
    }
    let n = (win.win_len as usize).clamp(1, WIN_MAX as usize);
    let zip = matches!(win.mode, Mode::Zip(_)) && n >= 2;
    let peak = zip && acq.derive().peak_active();
    let rows = match (zip, peak) {
        (_, true) => n & !1,
        (true, false) => n / 2,
        (false, false) => n,
    };
    let samples = match win.mode {
        Mode::Zip(ratio) if zip => u64::from(ratio),
        _ => 1,
    };
    let interval_ps = samples * sample_ps(acq) / if peak { 2 } else { 1 };
    WindowRows { n, zip, peak, rows, interval_ps }
}

/// Most FIFO pops (= samples) of one main-loop pass of a whole-record export (`RecordExport::fill`
/// of one cluster), as many as the window path pops in its one pass.
pub const PASS_SAMPLES: u32 = scope_core::window::WIN_MAX as u32;
/// Longest row text: a 5-digit index (rows <= 65536), ',', a signed fixed-point i64 (<= 21
/// characters), CRLF.
pub const ROW_MAX: usize = 32;
/// One row's text (`Csv::row` into a fixed buffer; a longer row cannot happen, `ROW_MAX`).
#[derive(Clone, Copy)]
struct RowBuf {
    b: [u8; ROW_MAX],
    n: usize,
}

impl Write for RowBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.n + s.len();
        self.b.get_mut(self.n..end).ok_or(fmt::Error)?.copy_from_slice(s.as_bytes());
        self.n = end;
        Ok(())
    }
}

/// How far one export file is written: the text goes out front to back, each byte formatted once, a
/// row split at the end of a cluster carried into the next one. The codes of the rows come from the
/// caller's iterator, one `next` per row in row order.
pub(crate) struct RowCursor {
    dec: u32,
    header_bytes: u32,
    rows: u32,
    /// Next row to format.
    row: u32,
    /// File bytes handed out by `fill`.
    bytes: u32,
    /// The last formatted row and how much of it is out.
    carry: RowBuf,
    carry_at: usize,
}

impl RowCursor {
    /// A file with no byte and no row.
    pub const EMPTY: RowCursor = RowCursor {
        dec: 2,
        header_bytes: 0,
        rows: 0,
        row: 0,
        bytes: 0,
        carry: RowBuf { b: [0; ROW_MAX], n: 0 },
        carry_at: 0,
    };

    /// The start of the file of `csv` with `rows` rows.
    pub fn start(csv: &Csv, rows: u32) -> RowCursor {
        let header_bytes = Csv { samples: &[], ..*csv }.len();
        RowCursor { dec: csv.decimals(), header_bytes, rows, ..RowCursor::EMPTY }
    }

    /// Every byte of the file is handed out.
    fn done(&self) -> bool {
        self.row == self.rows && self.bytes >= self.header_bytes && self.carry_at == self.carry.n
    }

    /// The next file bytes into `out` (one cluster), the codes of the new rows from `codes`;
    /// returns the bytes written (< out.len() only at the end). `csv` = the one of `start`.
    fn fill(&mut self, csv: &Csv, codes: &mut dyn Iterator<Item = i8>, out: &mut [u8]) -> usize {
        let mut n = 0;
        if self.bytes < self.header_bytes {
            let mut header = Sink { pos: 0, offset: self.bytes, out: &mut *out, copied: 0 };
            let _ = csv.header(&mut header);
            n = header.copied;
        }
        loop {
            let k = (self.carry.n - self.carry_at).min(out.len() - n);
            out[n..n + k].copy_from_slice(&self.carry.b[self.carry_at..self.carry_at + k]);
            (n, self.carry_at) = (n + k, self.carry_at + k);
            if n == out.len() || self.row >= self.rows {
                break;
            }
            let Some(code) = codes.next() else { break };
            (self.carry.n, self.carry_at) = (0, 0);
            let _ = csv.row(&mut self.carry, self.row, code, self.dec); // fits ROW_MAX
            self.row += 1;
        }
        self.bytes += n as u32;
        n
    }

    /// `fill` of a display-window export: the rows are `csv.samples`.
    pub fn fill_samples(&mut self, csv: &Csv, out: &mut [u8]) -> usize {
        let mut codes = csv.samples.iter().copied().skip(self.row as usize);
        self.fill(csv, &mut codes, out)
    }
}

/// Whole-record CSV of a held K32 / K64 record. The record is read from the FPGA once and never
/// stored (no RAM for 32768 / 65536 samples): `fill` formats it cluster by cluster with the
/// `RowCursor`, so a cluster costs the same at every file offset. The length is known only after
/// the last row (`written`); the file is opened with `max_len` bytes, which no code and no row
/// index can exceed. Text = the one of a display-window export of the record's rows (same header,
/// `Csv::row` rows, index from 0); the header's 'Time interval' = one row's time
/// (`record_interval_ps`). Bus protocol: `take` = take::record_window(depth) + one CMD_TAKE
/// (window::take_record: a hold with no record takes nothing); `ready` (READY of the take; the
/// taken record's rows give the written part, `record_part`; a record without a trigger gets its
/// window placed again first, take::placed_part; a part that starts after the first sample of the
/// record gets take::part_window(lo, hi - lo) + one CMD_REWINDOW, then READY again); `fill` reads
/// the rows; `end` = the one CMD_RELEASE (only while claimed). A FIFO word holds one sample of each
/// channel, in SINGLE two samples of the one channel (`sample`); a PEAK record's samples are the
/// minimum and the maximum of a pair in turn. At most PASS_SAMPLES pops per `fill` of one 4096-byte
/// cluster: a row is one sample and >= 8 bytes (<= 512 rows; test `record_fill_pops_per_cluster`).
pub struct RecordExport {
    /// The exported channel.
    ch: ChannelId,
    /// Where the FPGA places the windows of this export (`Place`; changed by a record without a
    /// trigger).
    at: scope_core::window::Place,
    /// SINGLE: the second sample of the last word popped, not read yet.
    second: Option<i8>,
    roll: bool,
    acq: scope_core::acq::Acq,
    /// The file text (from the first READY).
    text: RowCursor,
    phase: Phase,
    claimed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// CMD_TAKE written, READY not seen.
    Taken,
    /// The window placed on the written part, CMD_REWINDOW written, READY not seen.
    Rewound,
    /// Rows into the clusters.
    Write,
}

/// The time of one row of a whole-record export: one sample (1 / rate; a PEAK pair = two samples,
/// two rows), so rows x interval = the record time.
pub fn record_interval_ps(acq: &scope_core::acq::Acq) -> u64 {
    sample_ps(acq)
}

/// One sample interval in ps: FS (ps x milli-samples/s per sample) / rate; 1e15 fits u64 whole.
fn sample_ps(acq: &scope_core::acq::Acq) -> u64 {
    scope_core::window::FS as u64 / acq.derive().rate_milli_sps().max(1)
}

/// The written samples [lo, hi) of a taken record: `part` = its written part at READY
/// (`take::placed_part`, `Partial::samples`: a roll record = its last `Acq::roll_filled` samples, a
/// deep record cut by a stop request = `window::cut_samples` clamped to the record, the rules of
/// take::Plan::set_partial; every other record = all of it). PEAK: whole pairs (record sample 0
/// starts a (min, max) pair).
pub fn record_part(acq: &scope_core::acq::Acq, part: scope_core::setup::Partial) -> (u32, u32) {
    let scope_core::window::Samples { lo, hi } = part.samples(acq);
    if acq.derive().peak_active() {
        let hi = hi & !1;
        (lo.next_multiple_of(2).min(hi), hi)
    } else {
        (lo, hi)
    }
}

impl RecordExport {
    /// Export of the held record of `acq` (`roll` = Acq::roll of the setup), source channel `ch`.
    /// The header is the caller's `Csv` (passed to `ready` / `max_len` / `fill`, the same each
    /// time: `samples` empty, `interval_ps` = `record_interval_ps`, `ch` = this `ch`).
    pub fn new(acq: &scope_core::acq::Acq, roll: bool, ch: ChannelId) -> RecordExport {
        RecordExport {
            ch,
            at: scope_core::window::Place::of(acq, roll),
            second: None,
            roll,
            acq: *acq,
            text: RowCursor::EMPTY,
            phase: Phase::Taken,
            claimed: false,
        }
    }

    /// Rows of the file (known from the first READY).
    pub fn rows(&self) -> u32 {
        self.text.rows
    }

    /// The record is claimed (taken, not released).
    pub fn claimed(&self) -> bool {
        self.claimed
    }

    /// Whole-record PASS window + CMD_TAKE (window::take_record, the ROLL row of `new`): false = no
    /// record held, nothing taken.
    #[inline(never)]
    pub fn take<B: fpgamap::Bus>(
        &mut self,
        bus: &mut B,
        rec: &scope_core::record_view::RecordView,
        claim: &mut scope_core::readout::Claim<'_>,
    ) -> bool {
        fpgamap::window::write(
            bus,
            &scope_core::take::record_window(self.acq.depth.samples()),
            self.at,
        );
        self.claimed = fpgamap::window::take_record(bus, self.roll, rec, claim);
        self.claimed
    }

    /// READY of the take (the first time: the taken record -> the rows) or of the re-window; true
    /// once the FIFO gives the rows. A record without a trigger needs one READY more: its window is
    /// placed again from the end of the record; so does a written part that does not start at the
    /// first sample of the record.
    #[inline(never)]
    pub fn ready<B: fpgamap::Bus>(
        &mut self,
        bus: &mut B,
        csv: &Csv,
        claim: &mut scope_core::readout::Claim<'_>,
    ) -> bool {
        if self.phase == Phase::Write {
            return true;
        }
        if !fpgamap::window::ready(bus, claim) {
            return false;
        }
        if self.phase == Phase::Taken {
            let window = scope_core::take::record_window(self.acq.depth.samples());
            let Some(part) =
                fpgamap::take::placed_part(bus, &self.acq, self.roll, &window, &mut self.at, claim)
            else {
                return false;
            };
            let (lo, hi) = record_part(&self.acq, part);
            let rows = hi - lo;
            self.text = RowCursor::start(csv, rows);
            // no row: no read at all (the file = the header)
            if lo > 0 && rows > 0 {
                fpgamap::window::write(bus, &scope_core::take::part_window(lo, hi - lo), self.at);
                fpgamap::window::rewindow(bus, claim);
                self.phase = Phase::Rewound;
                return false;
            }
        }
        self.phase = Phase::Write;
        true
    }

    /// Upper bound of the file bytes (from READY): the header, every row index in full, and in
    /// every row the longest value a code can give. The value text grows with the distance from 0 V
    /// on either side, so the longest one belongs to the lowest or the highest code.
    #[inline(never)]
    pub fn max_len(&self, csv: &Csv) -> u32 {
        let row_0 = |code| {
            let mut row = RowBuf { b: [0; ROW_MAX], n: 0 };
            let _ = csv.row(&mut row, 0, code, self.text.dec); // fits ROW_MAX
            row.n as u32
        };
        // row 0 has one index digit; every row from 10, 100, .. on has one more
        let more_digits: u32 =
            [10, 100, 1_000, 10_000].iter().map(|&from| self.text.rows.saturating_sub(from)).sum();
        self.text.header_bytes + self.text.rows * row_0(i8::MIN).max(row_0(i8::MAX)) + more_digits
    }

    /// The length of the file, once `fill` has handed out its last byte.
    pub fn written(&self) -> Option<u32> {
        (self.phase == Phase::Write && self.text.done()).then_some(self.text.bytes)
    }

    /// Percent of the rows written; 0 until the rows are known.
    #[inline(always)] // tiny per-pass helper, kept inside its hot caller
    pub fn percent(&self) -> u8 {
        match self.phase {
            Phase::Write => fpgamap::glass::display::percent_of(self.text.row, self.text.rows),
            _ => 0,
        }
    }

    /// The next file bytes into `out` (one cluster); returns the bytes written (< out.len() only at
    /// the end). A row is the next sample of the exported channel: its byte of a FIFO word {CH2,
    /// CH1}; in SINGLE a word holds two samples of the one channel, the low byte first.
    #[inline(never)]
    pub fn fill<B: fpgamap::Bus>(&mut self, bus: &mut B, csv: &Csv, out: &mut [u8]) -> usize {
        if self.phase != Phase::Write || !self.claimed {
            return 0;
        }
        let (single, ch, second) = (self.at.single(), self.ch, &mut self.second);
        let mut codes = core::iter::from_fn(|| {
            if second.is_some() {
                return second.take();
            }
            let word = bus.pop(fpgamap::regs::RECORD_FIFO).to_le_bytes().map(|b| b as i8);
            if single {
                *second = Some(word[1]);
                return Some(word[0]);
            }
            Some(word[ch.index()])
        });
        self.text.fill(csv, &mut codes, out)
    }

    /// End of the export on every exit: CMD_RELEASE once (while claimed). Every take writes its own
    /// window, so there is none to write back.
    #[inline(never)]
    pub fn end<B: fpgamap::Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut scope_core::readout::Claim<'_>,
    ) {
        if self.claimed {
            fpgamap::window::release(bus, claim);
            self.claimed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::{SAVE_DEADLINE_MS, save_overdue};
    use fpga_model::{Fmt, Record};
    use scope_core::acq::AcqMode;
    use scope_core::setup::Partial;
    use scope_core::timebase::Tb;
    use std::string::String;

    fn leaked_claim() -> scope_core::readout::Claim<'static> {
        use scope_core::readout::{Holder, ReadOut};
        std::boxed::Box::leak(std::boxed::Box::new(ReadOut::new())).claim(Holder::Console).unwrap()
    }

    /// The part of a record that a stop cut after its trigger: written in the samples [lo, hi).
    fn cut_part((lo, hi): (i32, i32)) -> Partial {
        let samples = scope_core::window::Samples::within(lo, hi, i32::MAX as u32);
        Partial::Cut { samples, triggered: true }
    }

    /// The start of the display-window file of `c`.
    fn cursor(c: &Csv) -> RowCursor {
        RowCursor::start(c, c.samples.len() as u32)
    }

    fn text(c: &Csv) -> String {
        let mut b = std::vec![0u8; c.len() as usize];
        assert_eq!(cursor(c).fill_samples(c, &mut b), b.len());
        String::from_utf8(b).unwrap()
    }

    fn base(samples: &[i8]) -> Csv<'_> {
        Csv {
            ch: ChannelId::Ch1,
            freq_milli_hz: Some(1_000_000),
            period_ps: Some(1_000_000_000),
            pkpk_uv: Some(2_000_000),
            mean_uv: Some(-12_345),
            pos_uv: 0,
            probe: 10,
            amp: false,
            uv_per_code: 40_000,
            interval_ps: 400_000_000,
            samples,
        }
    }

    /// The progress test of ui (tests/display_mock.rs) counts with this length.
    #[test]
    fn a_full_display_window_is_10497_bytes() {
        let samples: std::vec::Vec<i8> =
            (0..scope_core::window::WIN_MAX).map(|i| (i % 200) as i8).collect();
        let pkpk_uv = Some(1_000_000);
        let csv = Csv { pkpk_uv, mean_uv: Some(0), interval_ps: 10_000, ..base(&samples) };
        assert_eq!(csv.len(), 10_497);
    }

    #[test]
    fn layout_and_rows() {
        let s = [0i8, 25, -25, 127, -128, -1];
        let t = text(&base(&s));
        let lines: std::vec::Vec<&str> = t.split("\r\n").collect();
        assert_eq!(lines[0], "Channel\t\t\t  :,CH1");
        assert_eq!(lines[1], "Frequency\t\t\t  :,1.00KHz");
        assert_eq!(lines[2], "Period \t\t\t  :,1.00mS");
        assert_eq!(lines[3], "PK-PK\t\t\t\t  :,2.00V");
        assert_eq!(lines[4], "Average\t\t\t  :,-0.01V");
        assert_eq!(lines[5], "Vertical pos\t\t  :,0.00V");
        assert_eq!(lines[6], "Probe attenuation\t  :,10X");
        assert_eq!(lines[7], "Voltage per ADC value:,0.040000V/A");
        assert_eq!(lines[8], "Time interval\t\t  :,400.00uS");
        assert_eq!(lines[9], "");
        assert_eq!(lines[10], "index,CH1_Voltage(V)");
        assert_eq!(&lines[11..17], ["0,0.00", "1,1.00", "2,-1.00", "3,5.08", "4,-5.12", "5,-0.04"]);
        assert_eq!(lines[17], "", "file ends with CRLF");
        assert_eq!(lines.len(), 18);
        assert!(t.ends_with("5,-0.04\r\n"));
    }

    #[test]
    fn missing_measurements_and_ch2() {
        let c = Csv {
            ch: ChannelId::Ch2,
            freq_milli_hz: None,
            period_ps: None,
            pkpk_uv: None,
            mean_uv: None,
            ..base(&[1])
        };
        let t = text(&c);
        assert!(t.contains(
            "Frequency\t\t\t  :,?\r\nPeriod \t\t\t  :,?\r\n\
             PK-PK\t\t\t\t  :,?\r\nAverage\t\t\t  :,?\r\n"
        ));
        assert!(t.starts_with("Channel\t\t\t  :,CH2\r\n"));
        assert!(t.ends_with("index,CH2_Voltage(V)\r\n0,0.04\r\n"));
    }

    #[test]
    fn rows_count_from_gnd() {
        // trace moved up 25 codes (1 div at 40 mV/code): code 25 = GND = 0 V, code 0 = -1 V.
        let t = text(&Csv { pos_uv: 1_000_000, ..base(&[25, 0, 50, -103]) });
        assert!(t.contains("Vertical pos\t\t  :,1.00V\r\n"));
        assert!(t.ends_with("0,0.00\r\n1,-1.00\r\n2,1.00\r\n3,-5.12\r\n"), "{t}");
    }

    #[test]
    fn decimals_follow_the_code_size() {
        // 5 mV/div: 200 uV per code -> 4 decimals; 50 mV/div: 2 mV -> 3; 0.5 V/div: 20 mV -> 2
        for (uv, d) in [(200u64, 4u32), (2_000, 3), (20_000, 2), (400_000, 2), (1, 6)] {
            assert_eq!(Csv { uv_per_code: uv, ..base(&[]) }.decimals(), d, "{uv}");
        }
        let t = text(&Csv { uv_per_code: 200, ..base(&[-3, 3]) });
        assert!(t.ends_with("0,-0.0006\r\n1,0.0006\r\n"));
        assert!(t.contains("Voltage per ADC value:,0.000200V/A\r\n"));
    }

    /// With a current probe the values are amperes, so the code size is too.
    #[test]
    fn a_current_probe_states_amperes_per_adc_value() {
        let t = text(&Csv { amp: true, ..base(&[25]) });
        assert!(t.contains("\r\nCurrent per ADC value:,0.040000A/A\r\n"), "{t}");
        assert!(!t.contains("V/A"), "{t}");
    }

    /// Below 1 Hz in mHz with the digits of the screen; 0 Hz and 1 Hz and up are written in Hz.
    #[test]
    fn slow_frequencies_are_written_in_millihertz() {
        let text = |milli_hz| {
            let mut s = String::new();
            freq(&mut s, milli_hz).unwrap();
            s
        };
        assert_eq!(text(4), "4.000mHz");
        assert_eq!(text(14), "14.00mHz");
        assert_eq!(text(999), "999.0mHz");
        assert_eq!(text(100), "100.0mHz");
        assert_eq!(text(1_000), "1.00Hz");
        assert_eq!(text(1_500), "1.50Hz");
        assert_eq!(text(0), "0.00Hz");
    }

    #[test]
    fn units_and_rounding() {
        let mut s = String::new();
        time(&mut s, 4_000).unwrap(); // 4 ns
        s.push(' ');
        time(&mut s, 999_999_999).unwrap(); // rounds to 1000.00 uS -> next unit
        s.push(' ');
        time(&mut s, 999_994_999).unwrap(); // stays 999.99 uS
        s.push(' ');
        freq(&mut s, 999_996).unwrap(); // 999.996 Hz rounds up -> KHz
        s.push(' ');
        time(&mut s, 5_000_000_000_000).unwrap();
        s.push(' ');
        freq(&mut s, 1_000).unwrap();
        s.push(' ');
        freq(&mut s, 12_345_678_901).unwrap();
        assert_eq!(s, "4.00nS 1.00mS 999.99uS 1.00KHz 5.00S 1.00Hz 12.35MHz");
        let mut n = String::new();
        rounded(&mut n, -4, 6, 2).unwrap(); // -0.000004 -> no '-0.00'
        assert_eq!(n, "0.00");
    }

    #[test]
    fn fill_windows_match_the_whole_text() {
        let s: std::vec::Vec<i8> = (0..1000).map(|i| (i % 256) as u8 as i8).collect();
        let c = base(&s);
        let whole = text(&c).into_bytes();
        assert_eq!(whole.len() as u32, c.len());
        let mut joined = std::vec::Vec::new();
        let mut at = cursor(&c);
        loop {
            let mut cl = [0u8; 4096];
            let n = at.fill_samples(&c, &mut cl);
            joined.extend_from_slice(&cl[..n]);
            if n < 4096 {
                break;
            }
        }
        assert_eq!(joined, whole);
        assert!(c.len() < 4 * 4096, "1000 points fit 4 clusters: {}", c.len());
    }

    #[test]
    fn every_split_of_header_and_rows_joins_to_the_formatted_text() {
        let s: std::vec::Vec<i8> = (0..120).map(|i| (i * 37 % 256) as u8 as i8).collect();
        let c = base(&s);
        let mut want = String::new();
        c.header(&mut want).unwrap();
        for (i, &code) in s.iter().enumerate() {
            c.row(&mut want, i as u32, code, c.decimals()).unwrap();
        }
        for size in [1, 2, 7, 13, 64, want.len() - 1, want.len(), want.len() + 1] {
            let (mut at, mut joined) = (cursor(&c), std::vec::Vec::new());
            while !at.done() {
                let mut part = std::vec![0u8; size];
                let n = at.fill_samples(&c, &mut part);
                assert!(n == size || at.done(), "{size}: a short part ends the file");
                joined.extend_from_slice(&part[..n]);
            }
            assert_eq!(String::from_utf8(joined).unwrap(), want, "parts of {size} bytes");
            assert_eq!(at.fill_samples(&c, &mut [0; 8]), 0, "nothing after the end");
        }
    }

    /// A running roll record exports its written rows only. The stale rows (an earlier fill, here
    /// code 127 = '5.08') never reach the text: take_len 0 = no data row, partial = the written
    /// tail, full = every row; Zip pairs are dropped whole.
    #[test]
    fn roll_record_exports_written_rows_only() {
        use scope_core::acq::{Acq, Depth};
        use scope_core::window::Window;
        let mut seen_partial = false;
        for (tb, depth) in [(scope_core::acq::ROLL_FROM_TB, Depth::K32), (Tb::SLOWEST, Depth::K32)]
        {
            let a = Acq {
                tb,
                depth,
                ch_on: [true, true],
                mode: AcqMode::Sample,
                split: 0,
                seg_choice: 0,
                lp: 0,
            };
            assert!(a.roll(scope_core::acq::Sweep::Auto, false));
            let win = Window::roll(&a);
            let wr = window_rows(&a, &win);
            for take_len in [0u16, 1, 100, 20_000, 32_768] {
                let miss = win.roll_miss(&a, take_len);
                let stale_rows =
                    (if wr.zip { miss.div_ceil(2) } else { miss } as usize).min(wr.rows);
                let rows: std::vec::Vec<i8> =
                    (0..wr.rows).map(|i| if i < stale_rows { 127 } else { 1 }).collect();
                let kept = wr.valid_samples(&rows, miss, 0);
                assert_eq!(kept.len(), wr.rows - stale_rows, "tb {tb:?} take_len {take_len}");
                let t = text(&base(kept));
                assert!(
                    !t.contains("5.08"),
                    "stale row in the file: tb {tb:?} take_len {take_len}"
                );
                let data: std::vec::Vec<&str> =
                    t.split("\r\n").skip(11).filter(|l| !l.is_empty()).collect();
                assert_eq!(data.len(), kept.len());
                assert!(data.iter().all(|l| l.ends_with(",0.04")), "{data:?}");
                seen_partial |= !kept.is_empty() && kept.len() < wr.rows;
            }
            // a full record keeps every row; saturated take_len 0xFFFF too
            assert_eq!(
                wr.valid_samples(&std::vec![1i8; wr.rows], win.roll_miss(&a, 0xFFFF), 0).len(),
                wr.rows
            );
        }
        assert!(seen_partial, "no partially written case: the test checks nothing");
        // zip pair: one stale point drops its whole pair (odd miss rounds up)
        let zip = WindowRows { n: 8, zip: true, peak: false, rows: 4, interval_ps: 1 };
        assert_eq!(zip.valid_samples(&[9, 9, 1, 1], 3, 0), &[1, 1]);
        assert_eq!(zip.valid_samples(&[9, 1, 1, 1], 1, 0), &[1, 1, 1]);
        assert_eq!(zip.valid_samples(&[9, 9, 9, 9], 8, 0), &[] as &[i8]);
        // a tail drops the last rows the same way
        assert_eq!(zip.valid_samples(&[9, 1, 1, 9], 1, 1), &[1, 1]);
        assert_eq!(zip.valid_samples(&[1, 1, 1, 9], 0, 3), &[1, 1]);
        assert_eq!(zip.valid_samples(&[9, 9, 9, 9], 5, 5), &[] as &[i8]);
        // Peak detect: a pair is two rows, both dropped with one stale point
        let peak = WindowRows { peak: true, rows: 8, ..zip };
        let rows = [0, 1, 2, 3, 4, 5, 6, 7];
        assert_eq!(peak.valid_samples(&rows, 0, 0), &rows);
        assert_eq!(peak.valid_samples(&rows, 3, 1), &[4, 5]);
        assert_eq!(peak.valid_samples(&rows, 2, 2), &[2, 3, 4, 5]);
        assert_eq!(peak.valid_samples(&rows, 7, 0), &[] as &[i8]);
    }

    /// A cut ZIP record's CSV keeps exactly the rows (one row = one (max, min) pair) whose bin
    /// [first + r x zip, first + (r + 1) x zip) lies inside the written samples, over
    /// `window::zip_cut_cases` (every ZIP timebase of K32 DUAL / PEAK and K64 SINGLE, win_len 600
    /// and others, ends of every kind); the bin is tested against the written samples, not against
    /// `cut_mask`.
    #[test]
    fn cut_zip_record_exports_whole_bins_only() {
        use scope_core::window::zip_cut_cases;
        let mut cases = 0;
        for c in zip_cut_cases::all() {
            let wr = window_rows(&c.acq, &scope_core::window::Window::of(&c.acq));
            let rows_per_pair = if wr.peak { 2 } else { 1 };
            assert_eq!(wr.peak, c.acq.derive().peak_active());
            assert!(wr.zip && wr.rows * 2 == c.win.win_len as usize * rows_per_pair, "{:?}", c.win);
            let rows: std::vec::Vec<i8> = (0..wr.rows)
                .map(|r| if c.point_written(2 * (r / rows_per_pair)) { 1 } else { 127 })
                .collect();
            let (head, tail) =
                wr.mask(&c.acq, &c.win, cut_part((c.written.0 as i32, c.written.1 as i32)));
            let kept = wr.valid_samples(&rows, head, tail);
            let ctx = std::format!(
                "{:?} {:?} len {} short {} -> ({head}, {tail})",
                c.acq,
                c.win,
                c.take_len,
                c.take_short
            );
            assert!(kept.iter().all(|&code| code == 1), "{ctx}: stale row kept");
            let written = rows.iter().filter(|&&code| code == 1).count();
            assert_eq!(kept.len(), written, "{ctx}: {} of {written} written rows kept", kept.len());
            assert!(!text(&base(kept)).contains("5.08"), "{ctx}: stale row in the file");
            cases += 1;
        }
        assert!(cases > 1000, "{cases}");
    }

    /// A plain `Acq` of the cut tests: no split, no segment choice, no low-pass.
    fn acq_of(
        tb: Tb,
        depth: scope_core::acq::Depth,
        ch_on: [bool; 2],
        mode: AcqMode,
    ) -> scope_core::acq::Acq {
        scope_core::acq::Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 }
    }

    /// The first timebase of `depth` where one channel runs interleaved: a single-channel record.
    /// None on the HDS2202, which has no such record.
    fn single_channel_acq(depth: scope_core::acq::Depth) -> Option<scope_core::acq::Acq> {
        let found = Tb::ALL
            .into_iter()
            .map(|tb| acq_of(tb, depth, [true, false], AcqMode::Sample))
            .find(|a| a.derive().regs.interleave);
        assert_eq!(found.is_none(), crate::tests::is_hds2202(), "{depth:?}");
        found
    }

    /// Counts of `cut_deep_record_exports_written_rows_only`: cases, those with a partly kept
    /// record, INTERP windows.
    #[derive(Default)]
    struct CutCounts {
        cases: u32,
        partial: u32,
        interp: u32,
    }

    /// The cuts of one deep record in the three windows (centred, both `h_pos` ends): each row
    /// whose read point reaches outside the written part is code 127 and never reaches the text.
    fn cut_deep_record_in_every_window(a: &scope_core::acq::Acq, counts: &mut CutCounts) {
        use scope_core::window::{Mode, Window};
        let depth = i64::from(a.depth.samples());
        let dom = i64::from(a.derive().sample_dom());
        let cap = (depth / dom) as u16;
        let post = ((depth - i64::from(a.derive().trig_sample)) / dom) as u16;
        let wr = window_rows(a, &Window::of(a));
        let (lo_ps, hi_ps) = Window::h_range_ps(a);
        for win in [Window::of(a), Window::at(a, lo_ps), Window::at(a, hi_ps)] {
            // read point j covers the record samples [s0(j), s1(j)) of the window the take reads
            let read = wr.take_window(&win);
            let (first, n, span) = (i64::from(read.first()), wr.n as i64, i64::from(read.span()));
            let interp = matches!(win.mode, Mode::Interp(_));
            let s0 = |j: i64| first + j * span / n;
            let s1 = |j: i64| first + ((j + 1) * span + n - 1) / n;
            counts.interp += u32::from(interp);
            for short in [0u16, post / 2, post] {
                for len in [cap, cap / 2, 1000, 1, 0] {
                    let written = scope_core::window::written_until(a, len, short);
                    // the range can reach past the ends of the record, a row cannot
                    let (lo, hi) = (i64::from(written.0).max(0), i64::from(written.1).min(depth));
                    let stale = |j: i64| s0(j) < lo || s1(j) > hi;
                    let row_stale = |r: usize| {
                        let pair = if wr.peak { r / 2 } else { r } as i64;
                        if wr.zip {
                            stale(2 * pair) || stale(2 * pair + 1)
                        } else {
                            stale(r as i64)
                        }
                    };
                    let rows: std::vec::Vec<i8> =
                        (0..wr.rows).map(|r| if row_stale(r) { 127 } else { 1 }).collect();
                    let (head, tail) = wr.mask(a, &win, cut_part(written));
                    let kept = wr.valid_samples(&rows, head, tail);
                    let ctx =
                        std::format!("{a:?} {win:?} len {len} short {short} -> ({head}, {tail})");
                    assert!(kept.iter().all(|&c| c == 1), "{ctx}: stale row kept");
                    let t = text(&base(kept));
                    assert!(!t.contains("5.08"), "{ctx}: stale row in the file");
                    let written = rows.iter().filter(|&&c| c == 1).count();
                    // at most one written row (Peak detect: pair) dropped at each edge (rounding of
                    // the point mask)
                    assert!(
                        kept.len() + if wr.peak { 4 } else { 2 } >= written || written == 0,
                        "{ctx}: {} of {written} kept",
                        kept.len()
                    );
                    if (short, len) == (0, cap) {
                        // an INTERP take at an end of the record reaches past it
                        let whole = if interp { written } else { wr.rows };
                        assert_eq!(kept.len(), whole, "{ctx}: complete record");
                    }
                    counts.partial += u32::from(!kept.is_empty() && kept.len() < wr.rows);
                    counts.cases += 1;
                }
            }
        }
    }

    /// The records smaller than a slot (S16K DUAL / SINGLE / PEAK) are never cut: no register read,
    /// no row of a sample of the record masked.
    fn records_smaller_than_a_slot_are_never_cut() {
        use scope_core::acq::Depth;
        use scope_core::window::Window;
        let s16p = acq_of(Tb::Ms1, Depth::S16K, [true, true], AcqMode::Peak);
        assert!(s16p.derive().peak_active(), "{s16p:?}");
        let dual = acq_of(Tb::Us10, Depth::S16K, [true, true], AcqMode::Sample);
        for a in [dual, s16p].into_iter().chain(single_channel_acq(Depth::S16K)) {
            assert!(!a.derive().deep(), "{a:?}");
            let part = Partial::of(&a, false, || panic!("{a:?}: a whole record reads nothing"));
            let wr = window_rows(&a, &Window::of(&a));
            let (lo_ps, hi_ps) = Window::h_range_ps(&a);
            for win in [Window::of(&a), Window::at(&a, lo_ps), Window::at(&a, hi_ps)] {
                // only an INTERP take reaches past the record, at its ends
                let read = wr.take_window(&win);
                let after = read.first() + read.span() as i32 - a.depth.samples() as i32;
                let outside = ((-read.first()).max(0) as u32, after.max(0) as u32);
                assert_eq!(wr.mask(&a, &win, part), outside, "{a:?} {win:?}");
            }
        }
    }

    /// The CSV of a held non-roll deep record cut by a stop request holds its written rows only.
    /// Table K32 DUAL, K32 PEAK and K64 SINGLE at every timebase where the record is deep (PASS,
    /// ZIP and INTERP windows) x windows centred and at both h_pos ends x end 0 / half the post
    /// part / the whole post part before the record's x take_len full / half / 1000 / 1 / 0: a row
    /// whose read point reaches a sample outside `window::written_until` [lo, hi) is code 127
    /// ('5.08') and never reaches the text; the kept rows are contiguous; a complete record keeps
    /// every row of a sample it has. The records smaller than a slot (S16K DUAL / SINGLE / PEAK)
    /// are never cut: no register read, no written row masked. K32 SINGLE fills its slot: one
    /// sample less than the record.
    #[test]
    fn cut_deep_record_exports_written_rows_only() {
        use scope_core::acq::{Acq, Depth};
        use scope_core::window::Window;
        let mut counts = CutCounts::default();
        for tb in Tb::ALL {
            let k32 = acq_of(tb, Depth::K32, [true, true], AcqMode::Sample);
            let k32p = acq_of(tb, Depth::K32, [true, true], AcqMode::Peak);
            let k64 = acq_of(tb, Depth::K64, [true, false], AcqMode::Sample);
            for a in [k32, k32p, k64] {
                if !a.derive().deep() || (a.mode.is_peak() && !a.derive().peak_active()) {
                    continue;
                }
                cut_deep_record_in_every_window(&a, &mut counts);
            }
        }
        let CutCounts { cases, partial, interp } = counts;
        assert!(
            cases >= 3 * 3 * 5 * 3 && partial > 0 && interp > 0,
            "cases {cases} partial {partial} interp {interp}"
        );
        records_smaller_than_a_slot_are_never_cut();
        // 16384 elements round the ring, the trigger element 8192 of them: the trigger is sample
        // 16384 or 16385 and at least 16384 samples are before it, 16383 from it on
        let full = scope_core::window::TakenRecord {
            len: 16384,
            start: 0,
            reference: 8192,
            triggered: true,
        };
        if let Some(k32_single) = single_channel_acq(Depth::K32) {
            assert_eq!(Partial::of(&k32_single, false, || full), cut_part((0, 32767)));
        }
        // a roll record keeps its roll mask (head only, from take_len)
        let r = Acq {
            tb: scope_core::acq::ROLL_FROM_TB,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::roll(&r);
        let wr = window_rows(&r, &win);
        assert_eq!(wr.mask(&r, &win, Partial::Roll { take_len: 100 }), (win.roll_miss(&r, 100), 0));
    }

    /// Deep-depth a K32 zip window exports the display window: rows = win_len / 2, and the row
    /// interval = zip samples at the K32 rate (exact at every K32 zip timebase); the same for K64
    /// (one channel).
    #[test]
    fn k32_zip_window_rows() {
        use scope_core::acq::{Acq, Depth};
        use scope_core::window::{Mode, Window};
        let mut seen = 0;
        for tb in Tb::ALL {
            for (depth, ch_on) in [
                (Depth::K32, [true, true]),
                (Depth::K32, [true, false]),
                (Depth::K64, [false, true]),
            ] {
                let a =
                    Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
                let w = Window::of(&a);
                let Mode::Zip(z) = w.mode else { continue };
                let r = window_rows(&a, &Window::of(&a));
                assert!(r.zip && r.rows == w.win_len as usize / 2 && r.rows <= 500, "{a:?} {r:?}");
                let zip_ps =
                    u128::from(z) * 1_000_000_000_000_000 / u128::from(a.derive().rate_milli_sps());
                assert_eq!(u128::from(r.interval_ps), zip_ps, "{a:?} {r:?}");
                seen += 1;
            }
        }
        assert!(seen > 0);
    }

    /// The rows of `r` that lie in the picture of `win` at its nominal place: an INTERP window has
    /// `SPARE` more on each side.
    fn picture_rows(r: &WindowRows, win: &scope_core::window::Window) -> u64 {
        let interp = matches!(win.mode, scope_core::window::Mode::Interp(_));
        r.rows as u64 - if interp { 2 * u64::from(scope_core::trig_align::SPARE) } else { 0 }
    }

    /// A stopped record looked at closer: rows x interval is the time of the picture (within one
    /// row and one sample), and a row is a whole number of samples of the record.
    #[test]
    fn rows_of_a_closer_view_have_the_time_of_the_picture() {
        use scope_core::acq::{Acq, Depth};
        use scope_core::window::{DIVS, Window};
        let mut seen = 0;
        for own in Tb::ALL {
            for (depth, mode) in Depth::ALL
                .into_iter()
                .flat_map(|d| [AcqMode::Sample, AcqMode::Peak].map(|m| (d, m)))
            {
                let ch_on = [true, depth != Depth::K64];
                let a = Acq { tb: own, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                for tb in Tb::ALL.into_iter().filter(|&t| t != own && Window::view_fits(&a, t)) {
                    let win = Window::viewed(&a, tb, 0);
                    let r = window_rows(&a, &win);
                    let picture_ps = u64::from(DIVS) * tb.ns() * 1000;
                    let one = r.interval_ps * if r.peak { 2 } else { 1 } + sample_ps(&a);
                    assert!(
                        (picture_rows(&r, &win) * r.interval_ps).abs_diff(picture_ps) <= one,
                        "{a:?} {tb:?} {r:?}"
                    );
                    seen += 1;
                }
            }
        }
        assert!(seen > 0);
    }

    /// An INTERP timebase exports raw samples (the FPGA reads it as PASS) at the sample interval:
    /// at 5 ns/div K4 CH1 only (250 MSa/s, the HDS2202 125) the rows of the picture x interval are
    /// within one sample (4 or 8 ns) of the screen's 60 ns, and 4 rows more on each side; the same
    /// for every INTERP acquisition (one sample of the 12-division span).
    #[test]
    fn interp_window_rows_are_samples() {
        use scope_core::acq::{Acq, Depth};
        use scope_core::window::{DIVS, Mode, Window};
        let a = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let r = window_rows(&a, &Window::of(&a));
        let (rows, sample_ps) = if crate::tests::is_hds2202() { (16, 8000) } else { (23, 4000) };
        assert_eq!((r.n, r.rows, r.zip, r.interval_ps), (rows, rows, false, sample_ps), "{r:?}");
        let mut seen = 0;
        for tb in Tb::ALL {
            for depth in Depth::ALL {
                for ch_on in [[true, true], [true, false], [false, true]] {
                    let a = Acq {
                        tb,
                        depth,
                        ch_on,
                        mode: AcqMode::Sample,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    };
                    let Mode::Interp(_) = Window::of(&a).mode else { continue };
                    let r = window_rows(&a, &Window::of(&a));
                    let sample_ps = 1_000_000_000_000_000 / a.derive().rate_milli_sps();
                    let span_ps = u64::from(DIVS) * a.tb.ns() * 1000;
                    assert_eq!((r.n, r.interval_ps), (r.rows, sample_ps), "{a:?}");
                    assert!(
                        (picture_rows(&r, &Window::of(&a)) * r.interval_ps).abs_diff(span_ps)
                            <= sample_ps,
                        "{a:?} {r:?}"
                    );
                    seen += 1;
                }
            }
        }
        assert!(seen >= 2);
    }

    /// The whole-record export reads through the shared take model (fpga-model Take): one record
    /// held (STOPPED | DONE_ANY), each claim / re-window pops from the written window, a pop
    /// without a READY claim fails the test; the CMD_TAKE / CMD_REWINDOW / CMD_RELEASE writes and
    /// the FIFO pops are counted.
    type RecBus = fpga_model::RegFile<fpga_model::Take>;

    fn rec_bus(record: Record) -> RecBus {
        use fpgamap::regs::status::{DONE_ANY, STOPPED};
        fpga_model::RegFile::with(fpga_model::Take::held(std::vec![record], STOPPED | DONE_ANY))
    }

    /// The elements [lo, hi) of the record `acq` with the samples `ch`, written across the end of
    /// its ring; lane 0 of the element `pre` triggered if `triggered`. SINGLE: the samples `ch[0]`.
    fn record(
        acq: &scope_core::acq::Acq,
        ch: [&[i8]; 2],
        (lo, hi): (usize, usize),
        triggered: bool,
    ) -> Record {
        let regs = acq.derive().regs;
        let fmt = if acq.derive().peak_active() {
            Fmt::Peak
        } else if regs.single() {
            Fmt::Single
        } else {
            Fmt::Dual
        };
        let part = |c: usize| &ch[c][lo * fmt.per_elem()..hi * fmt.per_elem()];
        let n = regs.ring_log2();
        Record::new(
            fmt,
            n,
            Record::capacity(fmt, n) - 1000,
            [part(0), if fmt == Fmt::Single { &[] } else { part(1) }],
            triggered.then(|| (regs.pre as usize - lo, 0)),
        )
    }

    /// One whole-record save as files::csv runs it (take, READY, one cluster per pass, end), on
    /// `bus`; `stop_after` = the record changes after that many clusters (files::csv: same_record
    /// false -> end).
    struct Saved {
        file: std::vec::Vec<u8>,
        rows: u32,
        max_fill_pops: u32,
        pops_after_end: u32,
    }

    fn save(
        bus: &mut RecBus,
        acq: &scope_core::acq::Acq,
        roll: bool,
        csv: Csv<'static>,
        stop_after: Option<u32>,
    ) -> Saved {
        use scope_core::window::Window;
        fpgamap::window::write(bus, &Window::of(acq), scope_core::window::Place::of(acq, roll));
        fpgamap::Bus::set(bus, fpgamap::regs::ROLL, u16::from(roll));
        let csv = Csv { interval_ps: record_interval_ps(acq), samples: &[], ..csv };
        let (mut r, mut claim) = (RecordExport::new(acq, roll, csv.ch), leaked_claim());
        assert!(r.take(bus, &scope_core::record_view::RecordView::STOPPED, &mut claim));
        // a record without a trigger is placed again, then the window on its written part: READY
        // twice more
        assert!((0..3).any(|_| r.ready(bus, &csv, &mut claim)));
        let max_len = r.max_len(&csv);
        let (mut file, mut max_fill_pops, mut cluster) = (std::vec::Vec::new(), 0, 0);
        while r.written().is_none() && stop_after != Some(cluster) {
            let mut sector = [0u8; 4096];
            let p = bus.pops;
            let n = r.fill(bus, &csv, &mut sector);
            max_fill_pops = max_fill_pops.max(bus.pops - p);
            file.extend_from_slice(&sector[..n]);
            cluster += 1;
        }
        assert_eq!(r.written(), stop_after.is_none().then_some(file.len() as u32));
        assert!(file.len() as u32 <= max_len, "{} bytes in a file of {max_len}", file.len());
        r.end(bus, &mut claim);
        assert!(!r.claimed());
        // nothing pops after the end (a later pass of a stale save)
        let p = bus.pops;
        let mut sector = [0u8; 4096];
        assert_eq!(r.fill(bus, &csv, &mut sector), 0);
        Saved { file, rows: r.rows(), max_fill_pops, pops_after_end: bus.pops - p }
    }

    fn ramp(n: usize, seed: usize) -> std::vec::Vec<i8> {
        let mut v: std::vec::Vec<i8> = (0..n).map(|i| ((i * 7 + seed) % 256) as u8 as i8).collect();
        (v[1], v[n - 2]) = (-128, 127); // both sign extremes
        v
    }

    /// A complete K32 DUAL (CH2 source) and K64 SINGLE record: the clusters joined equal byte for
    /// byte the text of `Csv { samples }` over the record, rows = record length (SINGLE round the
    /// whole ring: one less); 'Time interval' = 1 / rate; the FIFO words of the rows once, two rows
    /// in a SINGLE word; one CMD_TAKE, one CMD_RELEASE, no CMD_REWINDOW.
    #[test]
    fn record_export_is_the_csv_text_of_the_record() {
        use scope_core::acq::{Acq, Depth};
        let k32 = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k64 = Acq {
            tb: Tb::Us50,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        for (acq, ch, interval) in
            [(k32, 1usize, "Time interval\t\t  :,"), (k64, 0, "Time interval\t\t  :,")]
        {
            let n = acq.depth.samples() as usize;
            let (a, b) = (ramp(n, 3), ramp(n, 101));
            let single = acq.derive().regs.single();
            let mut bus = rec_bus(record(&acq, [&a, &b], (0, 32768), true));
            let rows = if single { n - 1 } else { n };
            let samples = if ch == 0 { &a[..rows] } else { &b[..rows] };
            let csv = Csv { ch: ChannelId::BOTH[ch], ..base(&[]) };
            let s = save(&mut bus, &acq, false, csv, None);
            let want = text(&Csv {
                ch: ChannelId::BOTH[ch],
                interval_ps: record_interval_ps(&acq),
                ..base(samples)
            });
            assert!(s.file == want.as_bytes(), "{acq:?}: text differs");
            assert_eq!(s.rows as usize, rows, "{acq:?}");
            assert_eq!(want.split("\r\n").skip(11).filter(|l| !l.is_empty()).count(), rows);
            assert_eq!((single, bus.pops), (ch == 0, 32768), "{acq:?}: 32768 words");
            let w = |reg| bus.writes_to(reg);
            use fpgamap::regs::addr::{CMD_RELEASE, CMD_REWINDOW, CMD_TAKE};
            assert_eq!((w(CMD_TAKE), w(CMD_REWINDOW), w(CMD_RELEASE)), (1, 0, 1), "{acq:?}");
            assert!(s.max_fill_pops <= PASS_SAMPLES, "{acq:?}");
            // 'Time interval' = 1 / sample rate
            let ps = record_interval_ps(&acq);
            assert_eq!(
                u128::from(ps) * u128::from(acq.derive().rate_milli_sps()),
                scope_core::window::FS as u128,
                "{acq:?}: exact 1 / rate"
            );
            let mut line = String::from(interval);
            time(&mut line, ps).unwrap();
            assert!(want.contains(&(line.clone() + "\r\n")), "{acq:?}: {line}");
        }
        // the two sample interval texts
        let mut t = String::new();
        time(&mut t, record_interval_ps(&k32)).unwrap();
        t.push(' ');
        time(&mut t, record_interval_ps(&k64)).unwrap();
        // K32 DUAL 125 MSa/s, K64 SINGLE 62.5 MSa/s at these timebases
        assert_eq!(t, "8.00nS 16.00nS");
        assert_eq!(
            (k32.derive().rate_milli_sps(), k64.derive().rate_milli_sps()),
            (125_000_000_000, 62_500_000_000)
        );
    }

    /// A record of `n` samples: code 127 ('5.08' at 40 mV per code) outside the written samples
    /// [lo, hi), a ramp within [-100, 100] inside.
    fn written_record(n: usize, lo: usize, hi: usize) -> std::vec::Vec<i8> {
        (0..n)
            .map(
                |i| if (lo..hi).contains(&i) { (((i * 13) % 201) as i16 - 100) as i8 } else { 127 },
            )
            .collect()
    }

    /// A held K32 record exports its written samples only, index from 0: a deep record cut by a
    /// stop request (with its trigger, and before it) and a held roll record (`Plan::set_partial`:
    /// its last `roll_filled` samples); rows = written samples, the text = `Csv` over exactly those
    /// samples, no stale row.
    #[test]
    fn record_export_cut_and_roll_rows_are_the_written_samples() {
        use scope_core::acq::{Acq, Depth};
        let cut = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let roll = Acq {
            tb: scope_core::acq::ROLL_FROM_TB,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(
            cut.derive().deep()
                && !cut.derive().peak_active()
                && roll.roll(scope_core::acq::Sweep::Auto, false)
        );
        // (acq, roll, triggered, written [lo, hi)): DUAL, an element is a sample; the trigger is
        // sample 16384. Without a trigger the record ends where its last element is.
        let depth = 32768usize;
        let cases = [
            (cut, false, true, (depth - 21_000, depth - 1_000)),
            (cut, false, false, (depth - 9_000, depth)),
            (roll, true, false, (depth - 5_000, depth)),
        ];
        for (acq, is_roll, triggered, (lo, hi)) in cases {
            let rec = written_record(depth, lo, hi);
            let mut bus = rec_bus(record(&acq, [&rec, &rec], (lo, hi), triggered));
            bus.live = is_roll.then(|| bus.records[0].clone());
            let s = save(&mut bus, &acq, is_roll, base(&[]), None);
            assert_eq!(s.rows as usize, hi - lo, "{acq:?}: rows = written samples");
            let want = text(&Csv { interval_ps: record_interval_ps(&acq), ..base(&rec[lo..hi]) });
            assert!(s.file == want.as_bytes(), "{acq:?}");
            assert!(
                !want.contains("5.08") && want.contains("\r\n0,"),
                "{acq:?}: stale row or index not from 0"
            );
            assert_eq!(bus.pops as usize, hi - lo, "{acq:?}: the samples before lo are not read");
        }
        // the record_part rule = the Plan's rules (set_partial): clamped to the record, saturated
        // take_len
        assert_eq!(record_part(&cut, cut_part((0, 32768))), (0, 32768), "complete deep record");
        assert_eq!(
            record_part(&cut, cut_part((-232, 32000))),
            (0, 32000),
            "a full ring holds older samples"
        );
        assert_eq!(
            record_part(&roll, Partial::Roll { take_len: 0xFFFF }),
            (0, 32768),
            "full roll record"
        );
        assert_eq!(
            record_part(&roll, Partial::Roll { take_len: 0 }),
            (32768, 32768),
            "nothing written"
        );
    }

    /// A PEAK K32 record (PASS read = (min, max) pairs from record sample 0, PEAK bytes minimum
    /// first, meas_stream::Timing::of) exports every sample, two rows per pair: rows = depth, rows
    /// x 'Time interval' = the record time; a cut PEAK record keeps whole pairs.
    #[test]
    fn record_export_peak_rows_are_min_and_max() {
        use scope_core::acq::{Acq, Depth};
        let a = Acq {
            tb: Tb::Ms1,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(
            a.derive().peak_active() && a.derive().deep() && a.derive().sample_dom() == 2,
            "{a:?}"
        );
        let depth = a.depth.samples() as usize;
        let rec: std::vec::Vec<i8> = (0..depth)
            .map(|i| {
                let k = (i / 2 % 120) as i8;
                if i % 2 == 0 { -k } else { k + 1 }
            })
            .collect();
        let mut bus = rec_bus(record(&a, [&rec, &rec], (0, depth / 2), true));
        let s = save(&mut bus, &a, false, base(&[]), None);
        assert_eq!(s.rows as usize, depth);
        let want = text(&Csv { interval_ps: record_interval_ps(&a), ..base(&rec) });
        assert!(s.file == want.as_bytes());
        assert_eq!(bus.pops as usize, depth, "one pop a row");
        let record_ps = depth as u128 * scope_core::window::FS as u128
            / u128::from(a.derive().rate_milli_sps());
        assert_eq!(
            u128::from(s.rows) * u128::from(record_interval_ps(&a)),
            record_ps,
            "rows x interval = record time"
        );
        // cut PEAK: [lo, hi) in whole pairs elements [lo, hi), the trigger element is 8192; without
        // a trigger the record ends at its last element
        for (lo, hi, triggered) in
            [(6_050usize, 16_051usize, true), (16_284, 16_384, false), (0, 16_377, true)]
        {
            let mut bus = rec_bus(record(&a, [&rec, &rec], (lo, hi), triggered));
            let s = save(&mut bus, &a, false, base(&[]), None);
            let want =
                text(&Csv { interval_ps: record_interval_ps(&a), ..base(&rec[2 * lo..2 * hi]) });
            assert!(s.file == want.as_bytes() && s.rows as usize == 2 * (hi - lo), "{lo}..{hi}");
        }
    }

    /// The record changes after cluster 3 (csv_io: `start::same_record` false in a write pass): the
    /// save ends with one CMD_RELEASE and no further pop.
    #[test]
    fn record_export_abort_releases_once_and_pops_no_more() {
        use scope_core::acq::{Acq, Depth};
        let a = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let mut bus = rec_bus(record(&a, [&ramp(32768, 0), &ramp(32768, 1)], (0, 32768), true));
        let s = save(&mut bus, &a, false, base(&[]), Some(3));
        assert_eq!(s.file.len(), 3 * 4096);
        assert_eq!(bus.writes_to(fpgamap::regs::addr::CMD_RELEASE), 1);
        assert_eq!(s.pops_after_end, 0);
        assert!(bus.pops < 32768);
    }

    /// Pass limit: the shortest rows (code 0 at 0 V, 2 decimals: '0,0.00') and the shortest header
    /// ('?' measurements) give the most pops per cluster; a PEAK row is one pop, a SINGLE pop gives
    /// two rows. A pass stays <= PASS_SAMPLES, also at K64.
    #[test]
    fn record_fill_pops_per_cluster() {
        use scope_core::acq::{Acq, Depth};
        let peak = Acq {
            tb: Tb::Ms1,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k64 = Acq {
            tb: Tb::Us50,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let short =
            Csv { freq_milli_hz: None, period_ps: None, pkpk_uv: None, mean_uv: None, ..base(&[]) };
        for (a, half_pops_per_row) in [(peak, 2u32), (k64, 1)] {
            assert_eq!(a.derive().peak_active(), half_pops_per_row == 2);
            let n = a.depth.samples() as usize;
            let mut bus = rec_bus(record(
                &a,
                [&std::vec![0; n], &std::vec![0; n]],
                (0, n / a.derive().sample_dom() as usize),
                true,
            ));
            let s = save(&mut bus, &a, false, short, None);
            assert!(s.max_fill_pops <= PASS_SAMPLES, "{a:?}: {}", s.max_fill_pops);
            assert!(s.max_fill_pops >= half_pops_per_row * 4096 / 24, "{a:?}: {}", s.max_fill_pops);
        }
    }

    /// `max_len` is not passed by any code or row index: records of one code each (every code), 0
    /// to 65536 rows, with the trace centred, moved up and moved down and the smallest and the
    /// largest volts per code. The record of the longest code fills it to the byte, so it is no
    /// longer than it has to be.
    #[test]
    fn max_len_is_the_text_of_the_longest_code_in_every_row() {
        use scope_core::acq::{Acq, Depth};
        let k32 = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        for rows in [0u32, 1, 9, 10, 11, 32_768, 65_535, 65_536] {
            for uv_per_code in [200u64, 40_000, 400_000, 40_000_000_000] {
                for pos_code in [0i64, 200, -200] {
                    let pos_uv = pos_code * uv_per_code as i64;
                    let csv = Csv { uv_per_code, pos_uv, ..base(&[]) };
                    let mut x = RecordExport::new(&k32, false, ChannelId::Ch1);
                    x.text = RowCursor::start(&csv, rows);
                    // bytes of each row beside its value text are the same for every code: one row
                    // per code, then all indexes
                    let row_len = |i: u32, code: i8| {
                        let mut row = String::new();
                        csv.row(&mut row, i, code, x.text.dec).unwrap();
                        assert!(row.len() <= ROW_MAX, "{row:?}");
                        row.len() as u32
                    };
                    let longest = (i8::MIN..=i8::MAX).max_by_key(|&code| row_len(0, code)).unwrap();
                    let file: u32 = csv.len() + (0..rows).map(|i| row_len(i, longest)).sum::<u32>();
                    let what = std::format!(
                        "{rows} rows of code {longest}, {uv_per_code} uV, at {pos_code}"
                    );
                    assert_eq!(x.max_len(&csv), file, "{what}");
                }
            }
        }
    }

    /// The total-save deadline ends a save at SAVE_DEADLINE_MS after its request (also across the
    /// ms counter wrap), and the longest K64 export (worst-case rows of ROW_MAX bytes, header <=
    /// one cluster, two READY passes, open, free, cut) fits in it at 300 ms a pass.
    #[test]
    fn save_deadline_covers_a_k64_export() {
        assert!(!save_overdue(1_000, 1_000 + SAVE_DEADLINE_MS - 1));
        assert!(save_overdue(1_000, 1_000 + SAVE_DEADLINE_MS));
        let start = u32::MAX - 5_000;
        assert!(!save_overdue(start, start.wrapping_add(SAVE_DEADLINE_MS - 1)));
        assert!(save_overdue(start, start.wrapping_add(SAVE_DEADLINE_MS)));
        assert!(save_overdue(start, start.wrapping_add(SAVE_DEADLINE_MS + 60_000)));
        let rows = scope_core::acq::Depth::K64.samples();
        let write = (4096 + rows * ROW_MAX as u32).div_ceil(4096);
        let passes = write + 5;
        let ms_a_pass = SAVE_DEADLINE_MS / passes;
        std::println!("K64 export: {passes} passes ({write} clusters), {ms_a_pass} ms a pass");
        assert!(passes * 300 <= SAVE_DEADLINE_MS, "{passes} passes");
    }
}
