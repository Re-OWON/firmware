//! The commands of the console, one enum per domain. What each one answers: the table in
//! mcu/console/README.md; its grammar: one row of mcu/console/src/parse/table.rs.

use crate::Reply;
use crate::args::{BusWriteTest, GenModCmd, S1wData};
use scope_core::channel::ChannelId;
use scope_core::fft::Fft;
use scope_core::fft::FftRequest;
use scope_core::take_loop_args::TakeLoop;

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
    /// Take runs and their loop (`take_run.rs`).
    TakeRun(TakeRunCmd),
    /// State of the jobs on the held record (`held.rs`).
    Held(HeldCmd),
    /// Takes and dumps of the held record (`record.rs`).
    Record(RecordCmd),
    /// Result pages of the last take run (`pages.rs`).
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
    Gen(Option<scope_core::gen::Gen>),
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
    /// `LOOP STEPS?`: the slowest take-run poll per step tag.
    Steps,
    /// `LOOP NS?`: take-run passes per step tag.
    Ns,
    /// `LOOP SUMS?`: summed take-run time per step tag.
    Sums,
    /// `LOOP STAGES?`: summed time and calls per stage of the pass (`app::diag::Stage`).
    Stages,
    /// `LOOP SWEEP?`: the band sweeps of the screen.
    Sweep,
    /// `LOOP BANDS?`: the cost of each band at its last draw.
    Bands,
    /// `LOOP EV?`: passes that saw the 'record done' event.
    Ev,
    /// `LOOP READY?`: the READY waits of the take-run takes.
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

/// Records of one `PHASE LOG?` page (`PLOG` line).
#[cfg(feature = "debug-cmds")]
pub const PHASE_LOG_PAGE_RECORDS: usize = 12;
/// Pages of `PHASE LOG?` (0..PHASE_LOG_PAGES-1): the firmware's log of `PHASE_LOG_LEN` records, 12 per page
/// (fw console_cmd/selfcal.rs asserts that these agree).
#[cfg(feature = "debug-cmds")]
pub const PHASE_LOG_PAGES: u8 = 4;

/// TakeRunner runs and their loop.
pub enum TakeRunCmd {
    /// `SHADOW [FFT ..]`: one take run on the held record, with the FFT when given.
    Start(Option<FftRequest>),
    /// `SHADOW LOOP <0|1>` / `SHADOW LOOP FFT ..`: runs back to back.
    Loop(TakeLoop),
    /// `SHADOW LOOP END`: the loop is off when the run in flight has finished.
    LoopEnd,
    /// `SHADOW LOOP?`: the counters of the loop.
    LoopQuery,
    /// `SHADOW DEFER <0|1|2>`: when the FFT compute steps run.
    Defer(scope_core::take::DeferMode),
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

/// State of the jobs on the held record.
pub enum HeldCmd {
    /// `DECODE?`: the decode job.
    Decode,
    /// `MASK?`: the Hold mode and the Mask counts.
    Mask,
    /// `ETS?`: the state of the ETS acquisition.
    Ets,
}

/// Takes and dumps of the held record.
pub enum RecordCmd {
    /// `RTAKE? <1|2|12> <reps>`: plain takes of the whole record from the lanes (A, B).
    Takes { lanes: [bool; 2], reps: u8 },
    /// `RDUMP? <1|2> H|W|R <p>|D <p>`: what one new take of the record gives.
    Dump { lane: ChannelId, what: Dump },
}

/// Result pages of the last take run.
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

/// What `RDUMP?` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dump {
    Header,
    /// `W`: the written part of the held record (TAKE_LEN / TAKE_START / TAKE_REF of a record take,
    /// `start::Partial`).
    Written,
    Record(u16),
    Display(u16),
}

/// Where a screenshot goes (console `SCREENSHOT [FLASH]`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShotTarget {
    /// Streamed over this console (fpgamap::glass::shot_stream), no flash write.
    Usb,
    /// The BMP file of Save > File > Image (fpgamap::glass::shot).
    Flash,
}
