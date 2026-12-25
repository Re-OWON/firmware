#![no_std]
//! Debug / rescue console on the CDC ACM (USB serial) port: one ASCII command per line (CR or LF).
//! This crate only parses commands into `Action`s and formats reply lines (`Line`); the fw performs
//! them (`console_dispatch`, mcu/fw/src/console_cmd/mod.rs). Every command with its reply is one row
//! of the table in mcu/console/README.md, its grammar one row of mcu/console/src/parse/table.rs.
//! "Shadow" = the MCU's own analysis of a record (trace spans, measurements, FFT:
//! mcu/fpgamap/src/shadow/, mcu/fpgamap/src/take.rs). Without the feature `debug-cmds`
//! (mcu/console/Cargo.toml) only the rescue set parses.

use scope_core::channel::ChannelId;
use scope_core::fft::Fft;
use scope_core::fft::FftRequest;
use scope_core::shadow_args::ShadowLoop;

use core::fmt::Write;

mod resetcause;

/// A console literal as a named static `LIT` (`&'static [u8]`). Its rodata section carries the
/// static's path, so the mcu/fw/memory.x cold block (`.rodata.*_7console5parse*`,
/// `.rodata.*_7console4args*`, `.rodata.*_7console5reply*`, `.rodata.*11console_cmd*`: use it in
/// those modules) places it in the cold flash zone; a plain literal is anonymous rodata
/// (`.rodata..Lanon.*`, no module in its name under fat LTO) and lands in the fast-flash hot zone.
/// The grammar runs once per received line, never per pass. A reply that is one fixed text is
/// `reply_lit(lit!(b".."))` (reply::*, fw console_cmd via `console::lit!`); `reply(&str)` is for
/// built text.
#[macro_export]
macro_rules! lit {
    ($s:literal) => {{
        static LIT: [u8; $s.len()] = *$s;
        &LIT as &'static [u8]
    }};
}
mod args;
mod gate;
pub mod loop_stat;
mod parse;
pub mod reply;

pub use args::{BusWriteTest, GenModCmd, S1wData, XW_MAX_FRAMES, XwMode};
pub use gate::{ReadBack, Refusal};
use parse::*;

/// The workspace version (mcu/Cargo.toml): the `ID?` reply, the `*IDN?` version field, About.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// `HANG`: the no-kick spin bound, ms (> the ~19 s FWDGT period; < the 35.8 s DWT wrap at 120 MHz: one u32 cycle span).
pub const HANG_MS: u32 = 25_000;

/// Smallest `SHADOW SPREAD` value (us): shorter than the slowest non-compute step the loop pass limits would break.
pub const SHADOW_SPREAD_MIN_US: u32 = 3_000;

/// Room for the longest accepted line: `S1W <8 hex addr> <256 hex digits>` is 269 B (a 256-byte
/// SCPI program message `SCPI <msg>` is 261 B), 288 B leaves a margin. The buffer lives in main's
/// stack frame: S1W carries half a page per line.
const LINE_MAX: usize = 288;

/// Largest S1W payload (bytes per line, inside one 256-byte page).
pub const S1W_MAX: usize = 128;

/// One parsed console line: nothing, a finished reply, or a command of one domain.
/// The fw has one handler per domain, `fw/src/console_cmd/<domain>.rs`.
pub enum Action<'a> {
    None,
    /// A reply the parser gives itself: `ID?` and every refused line.
    Reply(Reply<'static>),
    /// Device, power and generator (`device.rs`).
    Device(DeviceCmd),
    /// FPGA image state, DMA path, register access and bus timing (`probe.rs`).
    Probe(ProbeCmd),
    /// Main-loop time statistics (`loop_stat.rs`).
    Loop(LoopCmd),
    /// Test screens, screen dumps, read-back compares and screen state (`screen.rs`).
    Screen(ScreenCmd),
    /// Keys, acquisition start, measurements, FFT view and setup queries (`keys.rs`).
    Keys(KeyCmd),
    /// Self-calibration, front end and capture phase (`selfcal.rs`).
    Selfcal(SelfcalCmd),
    /// Shadow runs, their loop and the held-record jobs (`shadow.rs`).
    Shadow(ShadowCmd),
    /// Takes and dumps of the held record (`record.rs`).
    Record(RecordCmd),
    /// Result pages of the last shadow run (`pages.rs`).
    Pages(PageCmd),
    /// Flash chips and FPGA reload (`flash.rs`).
    Flash(FlashCmd<'a>),
    /// `SCPI <message>`: a program message for the SCPI engine that USBTMC uses too (`scpi.rs`).
    Scpi(&'a [u8]),
}

/// Device, power and generator commands.
pub enum DeviceCmd {
    /// `ARM` (true) / `DISARM` (false): sets / clears the update flag of the bootloader.
    Arm(bool),
    /// `FLAG?`: the status page words.
    Flag,
    /// `STAT?`: mass storage counts, SPI flash state and settings store.
    Stat,
    /// `REBOOT`: USB detach, then a system reset.
    Reboot,
    /// `BAT?`: the battery reading.
    Battery,
    /// `BAT FORCE <mV>|OFF`: a battery reading in RAM in place of the ADC; None = the ADC again.
    BatteryForce(Option<u32>),
    /// `KEY?`: the keypad word and the press counter.
    Keypad,
    /// `UP?`: time since the start, reset cause, debugger seen.
    Uptime,
    /// `CRASH?`: the last crash record, not erased by the read.
    Crash,
    /// `HANG`: the main loop spins `HANG_MS` without a watchdog kick.
    Hang,
    /// `DMM?`: multimeter link state and the last raw frames.
    DmmRead,
    /// `DMMUI?`: hold flag and note line of the DMM screen.
    DmmUi,
    /// `DMMPWR <0|1>`: the multimeter's power line.
    DmmPwr(bool),
    /// `BL <duty>`: backlight duty, 0..=1000.
    Backlight(u16),
    /// `SLEEPTEST <delay s>`: the sleep states one after the other, for a current meter.
    SleepTest(u16),
    /// `GENZ <counts>`: generator zero trim, stored.
    GenTrim(i16),
    /// `GEN <shape> ..` / `GEN OFF` (None): the generator, through the state of the GEN screen.
    Gen(Option<fpgamap::gen::Gen>),
    /// `GEN?`: the generator state the GEN screen holds.
    GenQuery,
    /// `GEN MOD ..` sets the instrument's modulation setting, `GEN MOD?` (None) reads it.
    GenMod(Option<GenModCmd>),
    /// `GEN TRIG`: one manual burst trigger, as `*TRG`.
    GenTrig,
}

/// FPGA image state, DMA path, register access and bus timing.
pub enum ProbeCmd {
    /// `FPGA?`: the loaded image against the one this app expects.
    FpgaRead,
    /// `DMA?`: register reads and copies through the DMA paths.
    DmaRead,
    /// `DSET <0|6..10>`: EXMC write data setup in HCLK; 0 = the value of the boot init.
    WriteDset(u8),
    /// `XR <n>`: bus read test, n reads that alternate two registers (`XR_MAX_READS`).
    BusReadTest(u32),
    /// `REG? <r>`: one FPGA register read; a FIFO register pops.
    RegRead(u8),
    /// `REG <r> <v>`: one FPGA register write.
    RegWrite { register: u8, value: u16 },
}

/// Main-loop time statistics.
pub enum LoopCmd {
    /// `LOOP?`: pass times, stack reserve, sweep and FPGA event counts.
    Stat,
    /// `LOOP BINS?`: the pass-time histogram.
    Bins,
    /// `LOOP STEPS?`: the slowest shadow poll per step tag.
    Steps,
    /// `LOOP NS?`: shadow passes per step tag.
    Ns,
    /// `LOOP SUMS?`: summed shadow time per step tag.
    Sums,
    /// `LOOP STAGES?`: summed time and calls per stage of the pass (`app::diag::Stage`).
    Stages,
    /// `LOOP SWEEP?`: the band sweeps of the screen.
    Sweep,
    /// `LOOP BANDS?`: the cost of each band at its last draw.
    Bands,
    /// `LOOP EV?`: passes that saw the 'record done' event.
    Ev,
    /// `LOOP READY?`: the READY waits of the shadow takes.
    Ready,
    /// `LOOP CLEAR`: starts the statistics again.
    Clear,
}

/// Test screens, screen dumps, read-back compares and screen state.
pub enum ScreenCmd {
    /// `XE`: the next band push reads a reserved address (test of the DMA error path).
    PushFault,
    /// `SCREEN <n>`: draws test screen n of `ui::screens::ALL`.
    TestScreen(usize),
    /// `FRAME?`: the drawn screen as lines, without a read-back.
    Frame,
    /// `SCREENSHOT [FLASH]`: the read-back of the glass, to the console or into a file.
    Screenshot(ShotTarget),
    /// `SHOT? [<us>]`: compares the glass with the drawn frame; us = wait between two reads.
    Shot(u32),
    /// `XW <dset> <frames> [<seed>] [N|D]`: bus write test over random overlay frames.
    BusWriteTest(BusWriteTest),
    /// `PIX? <p>`: 16 read-back words from pixel p, row by row.
    Pixels(u32),
    /// `NOTE?`: the note line of the page that is up.
    NoteQuery,
    /// `FOCUS?`: what the arrow keys act on.
    FocusQuery,
    /// `GENUI?`: the GEN page's own state, for the host render.
    GenUiQuery,
    /// `REF?`: the shown REF waveforms and the stored slots.
    RefQuery,
    /// `CALIB?`: the factory calibration's copy on the drive against the internal flash.
    CalibQuery,
}

/// Keys, acquisition start, measurements, FFT view and setup queries.
pub enum KeyCmd {
    /// `KEY <name>`: one press of a panel key.
    Press(scope_core::key::Key),
    /// `KEY <name> HOLD <ms>`: a panel key held for ms, with the repeats of a held key.
    Hold(scope_core::key::Key, u32),
    /// `ACQ [<tb>]`: starts the acquisition; None = the timebase of the setup.
    Acquire(Option<u8>),
    /// `MEAS? <1|2>`: the channel's last measurement.
    Measure(ChannelId),
    /// `FFT <0|1>`: FFT view off / on with the default settings.
    Fft(bool),
    /// `FFT?`: scale, range and peak of the FFT view.
    FftQuery,
    /// `FFT 1 <window> <source> ..`: FFT view on with these settings.
    FftView(Fft),
    /// `SETUP?`, `SETUP2?`, `SETUP3?`, `SETUP ALL?`: the state one page is drawn from.
    SetupQuery(SetupPart),
    /// `SLOT?`: which of S1..S8 hold a saved setting.
    SlotQuery,
    /// `SLOT CLR <1..8>`: empties that slot (0-based here).
    SlotClear(u8),
}

/// What a setup query answers. Only `All` gives the three records of the same pass: between two
/// single queries the state may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupPart {
    /// `SETUP?`: the user setup and whether it is the running one.
    User,
    /// `SETUP2?`: the rest of the overlay state (FFT view, REF slots, Mask, Hold).
    Overlay,
    /// `SETUP3?`: the detail of the held states (menu path, panels, note line).
    Held,
    /// `SETUP ALL?`: `User`, `Overlay`, `Held` in this order.
    All,
}

/// One cell of one channel (`SCAL? <ch> <cell>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellQuery {
    pub ch: ChannelId,
    pub cell: scope_core::selfcal::Cell,
}

/// Self-calibration, front end and capture phase.
pub enum SelfcalCmd {
    /// `SCAL CLEAR`: drops the stored correction.
    Clear,
    /// `SCAL?`: the state of the run; `SCAL? <ch> <cell>`: that cell over the ranges.
    Query(Option<CellQuery>),
    /// `SCAL SET <ch> <range> <cell> <code>`: one cell of the correction in force, in RAM only.
    Set { ch: ChannelId, range: u8, end: scope_core::selfcal::Cell, code: i16 },
    /// `SCAL HALF? <ch> <range>`: measures the ADC halves, stores nothing.
    HalfProbe { ch: ChannelId, range: u8 },
    /// `SCAL HALF? <ch> <range> SWEEP`: the ADC halves at every sweep position, stores nothing.
    HalfSweep { ch: ChannelId, range: u8 },
    /// `SCAL GAIN <ch>`: the gain ratio of the ADC halves from the own generator, stored.
    HalfGain { ch: ChannelId },
    /// `SCAL TRIM <ch>`: the offset trim of the ADC halves, stored.
    HalfTrim { ch: ChannelId },
    /// `FE?`: the words of the last front-end write.
    FeQuery,
    /// `PHASE?`: the capture phase, how it was chosen and the last scan.
    PhaseQuery,
    /// `PHASE <0..63>`: this capture phase until the next FPGA configuration.
    PhaseSet(u8),
    /// `PHASE SCAN`: scans the capture phase again, then restarts the acquisition.
    PhaseScan,
    /// `PHASE LOG? <page>`: the records of the last scan.
    #[cfg(feature = "debug-cmds")]
    PhaseLog(u8),
}

/// Shadow runs, their loop and the held-record jobs.
pub enum ShadowCmd {
    /// `SHADOW [FFT ..]`: one shadow run on the held record, with the FFT when given.
    Start(Option<FftRequest>),
    /// `SHADOW LOOP <0|1>` / `SHADOW LOOP FFT ..`: runs back to back.
    Loop(ShadowLoop),
    /// `SHADOW LOOP END`: the loop is off when the run in flight has finished.
    LoopEnd,
    /// `SHADOW LOOP?`: the counters of the loop.
    LoopQuery,
    /// `DECODE?`: the decode job.
    DecodeQuery,
    /// `MASK?`: the Hold mode and the Mask counts.
    MaskQuery,
    /// `ETS?`: the state of the ETS acquisition.
    EtsQuery,
    /// `SHADOW DEFER <0|1|2>`: when the FFT compute steps run.
    Defer(fpgamap::take::DeferMode),
    /// `SHADOW SPREAD <us>`: run time between two deferred FFT compute steps.
    Spread(u32),
    /// `SHADOW CHAIN [0|1]`: a second FFT compute step in a pass that has room; None reads it.
    Chain(Option<bool>),
    /// `SHADOW DEPTH <0|8192|16384>`: the record depth in samples; 0 = the menu's.
    Depth(u16),
    /// `SHADOW?`: the last run; a finished one is compared with the glass.
    Query,
    /// `SHADOWM? <ch>`: the raw measure results of the newest finished run.
    Meas(ChannelId),
    /// `SHADOWM? <ch> stats <0|1>`: the statistics of the chosen measure types, one page.
    MeasStats { ch: ChannelId, page: u8 },
}

/// Takes and dumps of the held record.
pub enum RecordCmd {
    /// `RTAKE? <1|2|12> <reps>`: plain takes of the whole record from the lanes (A, B).
    Takes { lanes: [bool; 2], reps: u8 },
    /// `RDUMP? <1|2> H|W|R <p>|D <p>`: what one new take of the record gives.
    Dump { lane: ChannelId, what: Dump },
}

/// Result pages of the last shadow run.
pub enum PageCmd {
    /// `SHADOWF? [<p>]`: the FFT summary, or one page of its columns.
    Spectrum(Option<u8>),
    /// `SHADOWR? <p>`: the FFT input codes of the last RAW run.
    Raw(u8),
    /// `SHADOWS? <p>`: the trace spans the MCU computed.
    Spans(u8),
    /// `SHADOWC? <p>`: the trace spans the last `SHADOW?` read from the glass.
    Seen(u8),
}

/// Flash chips and FPGA reload.
pub enum FlashCmd<'a> {
    /// `SREAD? <sector> <page>`: `SREAD_PAGE` bytes of the USB drive's flash.
    SectorRead { sector: u16, page: u8 },
    /// `S1ID?`: JEDEC id of the FPGA configuration flash (SPI1).
    Spi1Id,
    /// `S1CRC? <addr> <len> [<crc>]`: CRC-32 of an SPI1 range (`app::flashwin`).
    Spi1Crc { addr: u32, len: u32, expected: Option<u32> },
    /// `S1E <addr>`: erases one 64 KiB block of SPI1.
    Spi1Erase(u32),
    /// `S1W <addr> <hex bytes>`: programs up to `S1W_MAX` bytes inside one page of SPI1.
    Spi1Write { addr: u32, data: S1wData<'a> },
    /// `RELOAD [A|B]`: the FPGA loads its image again, from slot A or slot B.
    Reload(fpgamap::image::Target),
}

/// Reply line capacity incl. "\r\n", the one place that states it. The longest reply is `LOOP?`
/// with every field at its maximum (reply/loop_stat.rs `loop_status_record_and_worst_case`); a
/// larger `Line` pushes the stack frames of its users over the 1 KB frame gate of the build
/// checks. A longer reply is split into several queries.
pub const LINE_CAP: usize = 336;

/// RDUMP? page size (codes) and the last page of the deepest record (64K single, deep-depth).
pub const DUMP_PAGE: usize = 128;

pub const DUMP_PAGES_MAX: u32 = 65536 / DUMP_PAGE as u32 - 1;

/// SREAD? geometry (= spi_flash SECTOR_SIZE / CAPACITY, checked by a const assert in the fw): 2048 sectors of 4096 B, 32 pages of 128 B.
pub const SREAD_SECTORS: u32 = 2048;

pub const SREAD_PAGE: usize = 128;

pub const SREAD_PAGES: u32 = 4096 / SREAD_PAGE as u32;

/// What `RDUMP?` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dump {
    Header,
    /// `W`: the written part of the held record (TAKE_LEN / TAKE_START / TAKE_REF of a record take, `start::Partial`).
    Written,
    Record(u16),
    Display(u16),
}

/// Ends a reply cut at LINE_CAP: `~` glued to the last token (a cut number never parses) + the line end, so the
/// host never waits for a "\r\n" that did not fit (SCAL? idle with a long trace, 320 B and no line end).
pub const CUT_TAIL: &[u8] = b"~\r\n";

/// One reply line (fixed capacity, no allocation). Content up to LINE_CAP; a write past it ends the
/// line with CUT_TAIL (over the last content bytes if needed) and every later write is refused. The
/// array is LINE_CAP bytes: its size is the stack frame of every function that holds a `Line`.
pub struct Line {
    /// Written up to `len` (no zero-fill: a reply line is built per command, its unwritten tail is never read).
    bytes: [core::mem::MaybeUninit<u8>; LINE_CAP],
    len: usize,
    cut: bool,
}

impl Line {
    pub fn new() -> Self {
        Line { bytes: [core::mem::MaybeUninit::uninit(); LINE_CAP], len: 0, cut: false }
    }
    /// Ends the line with CUT_TAIL (out of line: the hot write! sites stay small, fast-flash budget).
    #[cold]
    #[inline(never)]
    fn cut_here(&mut self) -> core::fmt::Result {
        let at = self.len.min(LINE_CAP - CUT_TAIL.len());
        self.write_at(at, CUT_TAIL);
        self.len = at + CUT_TAIL.len();
        self.cut = true;
        Err(core::fmt::Error)
    }
    /// True when a write did not fit (the line ends with CUT_TAIL).
    pub fn is_cut(&self) -> bool {
        self.cut
    }
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: bytes[..len] were all written (`write_at` is the only writer, len never passes its end).
        unsafe { core::slice::from_raw_parts(self.bytes.as_ptr().cast::<u8>(), self.len) }
    }
    /// Writes `s` at `at` (`at + s.len() <= LINE_CAP`, checked by the slice index).
    fn write_at(&mut self, at: usize, s: &[u8]) {
        for (d, &b) in self.bytes[at..at + s.len()].iter_mut().zip(s) {
            d.write(b);
        }
    }
    /// Writes the reply `r` at the end of the line.
    #[inline(always)] // the code of a reply stays under its own `console::reply` name (cold: memory.x)
    pub fn say(&mut self, r: impl ReplyText) {
        r.write(self);
    }
    /// Appends bytes (the `Write` rules: a write past LINE_CAP ends the line with CUT_TAIL, later writes refused).
    pub(crate) fn put(&mut self, s: &[u8]) -> core::fmt::Result {
        if self.cut {
            return Err(core::fmt::Error);
        }
        let room = LINE_CAP - self.len;
        if s.len() > room {
            return self.cut_here();
        }
        self.write_at(self.len, s);
        self.len += s.len();
        Ok(())
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.put(s.as_bytes())
    }
}

pub struct Console {
    line: [u8; LINE_MAX],
    len: usize,
    overflow: bool,
    /// The program message in `line` when the last byte ended a `SCPI <m>` line.
    message: Option<core::ops::Range<usize>>,
    /// The terminal was open at the last `link` call (DTR of the CDC port).
    open: bool,
}

impl Console {
    pub fn new() -> Self {
        Console { line: [0; LINE_MAX], len: 0, overflow: false, message: None, open: false }
    }

    /// Feed one received byte; a complete line returns the action.
    pub fn feed(&mut self, byte: u8) -> Action<'_> {
        self.message = None;
        if byte != b'\r' && byte != b'\n' {
            if self.len < LINE_MAX {
                self.line[self.len] = byte;
                self.len += 1;
            } else {
                self.overflow = true;
            }
            return Action::None;
        }
        let len = core::mem::replace(&mut self.len, 0);
        if core::mem::replace(&mut self.overflow, false) {
            return err_line_too_long();
        }
        let line = &self.line[..len];
        if line.is_empty() {
            return Action::None;
        }
        let action = parse_line(line);
        if let Action::Scpi(message) = &action {
            self.message = Some(len - message.len()..len);
        }
        action
    }

    /// The program message of the `Action::Scpi` line, for a query that waits after `feed`
    /// returned: None as soon as another byte is fed or a terminal opens.
    pub fn waiting_message(&self) -> Option<&[u8]> {
        self.message.clone().map(|m| &self.line[m])
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

/// The `FFT?` reply: `FFT off`, or `FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz> peak_hz <Hz|-> peak_db <dB|->` printed
/// by ui::fft_label::FftLabel::query, the same values the screen label and range text show.
/// `label` = `FftLabel::new(fft, AcqDerived::rate_milli_sps, shown_peak(..))` (no view = no peak).
pub fn fft_query_reply(label: Option<&ui::fft_label::FftLabel>) -> impl ReplyText + '_ {
    reply::line(move |out| {
        let _ = match label {
            Some(l) => l.query(out),
            None => out.write_str("FFT off"),
        };
    })
}

/// The reply line `text` (the text, then "\r\n").
pub fn reply(text: &str) -> Reply<'_> {
    reply_lit(text.as_bytes())
}

/// `reply` for a `lit!` byte literal.
pub fn reply_lit(text: &[u8]) -> Reply<'_> {
    Reply::Text(text)
}

/// A reply not written yet: the values it prints, no text. A reply builder returns one, only the
/// owner of the `Line` writes it (`Line::say`), so no line is passed or copied by value.
pub trait ReplyText {
    fn write(self, out: &mut Line);
}

impl<F: FnOnce(&mut Line)> ReplyText for F {
    #[inline(always)]
    fn write(self, out: &mut Line) {
        self(out);
    }
}

/// The reply of a line the parser answers itself, or of a fixed text.
#[derive(Clone, Copy)]
pub enum Reply<'a> {
    /// This text, then "\r\n".
    Text(&'a [u8]),
    /// `ID?`
    Id,
}

impl ReplyText for Reply<'_> {
    #[inline(never)]
    fn write(self, out: &mut Line) {
        let _ = match self {
            Reply::Text(text) => out.put(text),
            Reply::Id => {
                out.put(lit!(b"ID Re:OWON HDS307S ")).and_then(|()| out.write_str(VERSION))
            }
        }
        .and_then(|()| out.put(lit!(b"\r\n")));
    }
}

#[cfg(test)]
impl Reply<'_> {
    /// The bytes sent.
    pub(crate) fn as_bytes(&self) -> reply::std::vec::Vec<u8> {
        let mut l = Line::new();
        l.say(*self);
        l.as_bytes().to_vec()
    }
}

/// Where a screenshot goes (console `SCREENSHOT [FLASH]`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShotTarget {
    /// Streamed over this console (fpgamap::glass::shot_stream), no flash write.
    Usb,
    /// The BMP file of Save > File > Image (fpgamap::glass::shot).
    Flash,
}

/// Most reads per `XR` command: 250000 reads at ~0.15 us take ~37.5 ms, longer than one main-loop
/// pass (the host sends
/// 4 commands for 10^6 reads).
pub const XR_MAX_READS: u32 = 250_000;

mod link;
#[cfg(all(test, feature = "debug-cmds"))]
mod tests;
#[cfg(test)]
mod tests_garbage;
#[cfg(all(test, not(feature = "debug-cmds")))]
mod tests_rescue;
#[cfg(test)]
mod tests_words;
