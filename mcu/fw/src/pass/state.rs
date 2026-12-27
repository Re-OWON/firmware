//! Main-loop state, cut by owner. The owner structs live in the one `OWNERS` static (installed once
//! by `main`, then used only by the single-threaded main loop through `State`); the static buffers
//! live here too, taken with `OWNERS` (`take_owners`); the drivers (`Hw`) and `State` are defined
//! in `main.rs`. Field visibility: `pub(in crate::pass)` = only the pass functions and boot's
//! `init_*` use it; `pub(crate)` = the console handlers (console_cmd/), `main` or a driver module
//! use it too.
use crate::pass::battery::BatterySource;
use crate::pass::screen::{ScanPage, Sweep};
use crate::{
    acquire, display, drive_flash, gpio, instrument, msc, settings_io, take_run, tmc, uptime,
};
use app::acquisition::StartRefused;
use console::Console;
use core::mem::{MaybeUninit, size_of};
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, Ordering};
use files::refs::RefIo;
use fpgamap::take_run::{MathMeas, StepTag};
use scope_core::readout::ReadOut;
use scope_core::take::DeferMode;
use usb_device::prelude::UsbDevice;
use usbd_serial::SerialPort;
use usbmsc::subclass::scsi::Scsi;

/// The USB bus driver type (usbd crate over the USBD registers).
pub(crate) type UsbBusT = usbd::UsbBus<crate::usb::UsbHw>;
/// CDC console read and write store: one 64 B bulk packet each (usbd-serial default 128 B each).
pub(crate) const CDC_STORE: usize = 64;

/// The watchdog kick of the loop: every kick also extends the uptime counter (a pass with long
/// kicked waits must not lose a DWT wrap). Borrows only these two drivers, the pass keeps the
/// others.
fn kicker<'a>(clock: crate::clock::Clock, uptime: &'a uptime::Uptime) -> impl FnMut() + 'a {
    move || {
        clock.kick();
        uptime.update(clock.now_cycles());
    }
}

/// The loop's timebase: the DWT clock and the uptime counter (the watchdog kick needs both). Built
/// by `main` per call.
#[derive(Clone, Copy)]
pub(crate) struct Time<'a> {
    pub(crate) clock: crate::clock::Clock,
    pub(crate) uptime: &'a uptime::Uptime,
}

impl<'a> Time<'a> {
    /// From the two drivers of `Hw`, for a caller that keeps the others (else `Hw::time`).
    #[inline]
    pub(crate) fn new(clock: crate::clock::Clock, uptime: &'a uptime::Uptime) -> Self {
        Time { clock, uptime }
    }
    /// The watchdog kick (`kicker`).
    pub(crate) fn kick(self) -> impl FnMut() + 'a {
        kicker(self.clock, self.uptime)
    }
}

impl fpgamap::glass::readback::Waiter for Time<'_> {
    fn wait_us(&mut self, us: u32) {
        self.clock.wait_us(us);
    }

    fn kick(&mut self) {
        Time::kick(*self)();
    }
}

/// The storage drivers a file access needs (`drive::Drive::new`): the flash (None = it failed its
/// ID check) and port A (drive lines). Built per call by `Hw::store`.
#[derive(Clone, Copy)]
pub(crate) struct Store<'a> {
    pub(crate) flash: Option<&'a drive_flash::SpiFlash>,
    pub(crate) port_a: &'a gpio::PortA,
}

impl<'a> Store<'a> {
    /// From the two drivers of `Hw`, for a caller that keeps the others (else `Hw::store`).
    #[inline]
    pub(crate) fn new(
        flash: &'a Result<drive_flash::SpiFlash, drive_flash::FlashError>,
        port_a: &'a gpio::PortA,
    ) -> Self {
        Store { flash: flash.as_ref().ok(), port_a }
    }
    /// The Drive of one file access (`drive::Drive`): these drivers + the watchdog kick + the MSC
    /// block (`usb.disk`).
    pub(crate) fn drive<'b>(
        self,
        kick: &'a mut dyn FnMut(),
        disk: &'a mut msc::Disk<'b>,
    ) -> crate::drive::Drive<'a, 'b> {
        crate::drive::Drive::new(self.flash, self.port_a, kick, disk)
    }

    /// `drive` out of line, for an access that runs on an event (a key, a console command, a file
    /// step): one copy instead of one per caller. A caller that runs in every pass keeps `drive`.
    #[inline(never)]
    pub(crate) fn drive_on_event<'b>(
        self,
        kick: &'a mut dyn FnMut(),
        disk: &'a mut msc::Disk<'b>,
    ) -> crate::drive::Drive<'a, 'b> {
        self.drive(kick, disk)
    }
}

/// The FPGA bus, the timebase, the storage drivers and the battery of one call: disjoint borrows
/// of `Hw` (`Hw::io`).
pub(crate) struct Io<'a> {
    pub(crate) fpga: &'a mut crate::Fpga,
    pub(crate) dma: &'a mut crate::dma::Dma,
    pub(crate) time: Time<'a>,
    pub(crate) store: Store<'a>,
    /// not forced (`BatterySource::forced`)
    pub(crate) battery: BatterySource<'a>,
}

impl crate::Hw {
    /// What a pass that touches the FPGA and the drive works with.
    #[inline]
    pub(crate) fn io(&mut self) -> Io<'_> {
        Io {
            fpga: &mut self.fpga,
            dma: &mut self.dma,
            time: Time::new(self.clock, &self.uptime),
            store: Store::new(&self.flash, &self.port_a),
            battery: BatterySource { adc: &self.battery, gpiob: &self.gpiob, force: None },
        }
    }
    /// The timebase alone (`Time::kick` is the watchdog kick).
    #[inline]
    pub(crate) fn time(&self) -> Time<'_> {
        Time::new(self.clock, &self.uptime)
    }
    /// The storage drivers alone.
    #[inline]
    pub(crate) fn store(&self) -> Store<'_> {
        Store::new(&self.flash, &self.port_a)
    }
    /// The source of a battery reading; `force` = `PowerState::battery_force`.
    #[inline]
    pub(crate) fn battery_source(&self, force: Option<u32>) -> BatterySource<'_> {
        BatterySource { adc: &self.battery, gpiob: &self.gpiob, force }
    }
}

/// The owners a key, a menu action, a file step or a power-off works on, borrowed from `State` for
/// one pass. A pass that needs fewer owners takes them one by one.
pub(crate) struct Work<'a> {
    pub(crate) acq: &'a mut AcqState,
    pub(crate) ui: &'a mut UiState,
    pub(crate) usb: &'a mut UsbState,
    pub(crate) files: &'a mut FileState,
    pub(crate) pending: &'a mut Pending,
}

/// Acquisition owner: the user's setup, the running acquisition, measurements, autoset, self-cal,
/// take loop.
pub(crate) struct AcqState {
    /// The decode job (fw take_run::DECODE); fed by the loop runs' decode reads (pass::take_run)
    pub(crate) decode: &'static mut scope_core::decode::job::DecodeJob,
    /// The application state (app::command::App): the user's setup (every acquisition start uses
    /// it, the saver records it), the setup of the running acquisition (None = not started: no
    /// read-out access), the last measurement per channel, the running AUTO key passes, the Trigger
    /// Center wait, the screen mode, the DMM link request, the generator screen state.
    pub(crate) app: app::command::App,
    /// FPGA counter at the last measurement of `app.meas_last()`
    pub(in crate::pass) meas_at: u32,
    /// sequence number (take_run::LatestMeas::seq) of the last measurement counted by autoset /
    /// self-cal
    pub(in crate::pass) meas_seq: Option<u32>,
    /// the acquisition: generator trim, self-cal correction, trigger means, RUN/STOP + record
    /// generation, capture phase
    pub(crate) acquire: acquire::Acquire,
    pub(crate) take_run: take_run::TakeRunner,
    pub(crate) take_loop: app::take_loop::LoopRunner,
    /// The take loop starts no run on the DMM / GEN screen (a Self-cal lifts it)
    pub(in crate::pass) loop_hold: app::loophold::LoopHold,
    /// `TakeRunTuning::defer_spread_us`, fixed at boot
    #[cfg(feature = "debug-cmds")]
    pub(crate) defer_spread_us: u32,
    /// `TakeRunTuning::defer_mode`, fixed at boot
    #[cfg(feature = "debug-cmds")]
    pub(crate) take_run_defer: DeferMode,
    /// `TakeRunTuning::compute_chain`, fixed at boot
    #[cfg(feature = "debug-cmds")]
    pub(crate) compute_chain: bool,
    /// The take loop had an FFT take at the last pass (FftPacer::take_switched edge).
    pub(in crate::pass) loop_fft_take_on: bool,
    /// The rescue RAM loader's staging take (console_cmd::ram_loader). While it is active
    /// `pass_take_run` holds the acquisition off: the staging buffer is its memory.
    pub(crate) ram_loader: app::ram_loader::RamLoader,
}

/// How the take loop spreads its compute steps over the passes. The console's debug commands
/// change it; a build without them has `DEFAULT` alone.
#[derive(Clone, Copy)]
pub(crate) struct TakeRunTuning {
    /// Run-step time after which a deferred FFT compute step runs inside a stepping run; besides, a
    /// step runs in every pass whose run does not step and in a READY wait
    /// (app::take_loop::compute_in_wait).
    pub(crate) defer_spread_us: u32,
    pub(crate) defer_mode: DeferMode,
    /// A plan compute step chains one further one in its pass when it fits
    /// (app::take_loop::compute_again); false = one plan compute step per pass.
    pub(crate) compute_chain: bool,
}

impl TakeRunTuning {
    pub(crate) const DEFAULT: TakeRunTuning = TakeRunTuning {
        defer_spread_us: 4_500,
        defer_mode: DeferMode::Overdue,
        compute_chain: true,
    };
}

impl AcqState {
    #[cfg(feature = "debug-cmds")]
    #[inline]
    pub(in crate::pass) fn take_run_tuning(&self) -> TakeRunTuning {
        TakeRunTuning {
            defer_spread_us: self.defer_spread_us,
            defer_mode: self.take_run_defer,
            compute_chain: self.compute_chain,
        }
    }
    #[cfg(not(feature = "debug-cmds"))]
    #[inline]
    #[expect(clippy::unused_self, reason = "same call as with the debug commands")]
    pub(in crate::pass) fn take_run_tuning(&self) -> TakeRunTuning {
        TakeRunTuning::DEFAULT
    }
}

pub(crate) use app::scpi_tree::Mode;

/// The About page: open flag and the FPGA rows read when it opened.
#[derive(Clone, Copy)]
pub(crate) struct About {
    pub(in crate::pass) open: bool,
    /// The FPGA rows read when it opened (image id 0xBE; on the v3 image ID map_rev 0x04 and build
    /// 0x06).
    pub(in crate::pass) image: fpgamap::image::Loaded,
}

/// The DMM link request of a mode change and the Trigger Center wait (app layer types).
pub(crate) use app::command::DmmRequest;

/// Screen and key owner: key repeater, menu, cursors, timers, the band sweep and what the top bar
/// last showed.
pub(crate) struct UiState {
    pub(in crate::pass) key_events: app::keyrep::Repeater,
    pub(crate) menu: ui::menu::Menu,
    pub(crate) act: Option<ui::menu::Act>,
    pub(crate) cursors: ui::cursor::Cursors,
    /// The UI overlay band every draw outside the sweep's own buffer uses (`pass_draw`, SCREEN,
    /// SHOT?, FRAME?, the screenshots, XW, SHADOWC?); `Sweep` owns the second band.
    pub(crate) frame: &'static mut ui::Frame,
    /// backlight time and lamp state, auto shutdown
    pub(crate) timers: app::timers::Timers,
    /// held state of the sweep being drawn, read once at its start (draw_screen does no bus read)
    pub(crate) held_drawn: bool,
    /// Time of this pass's `sweep_step` call in us (0 = none ran); `pass_power` of the next pass
    /// reads it.
    pub(crate) pass_sw_us: u32,
    /// the progress bar of Self-cal / file saves
    pub(in crate::pass) progress_bar: display::ProgressBar,
    pub(crate) sweep: Sweep,
    pub(crate) dmm_ui: dmm::Session,
    pub(crate) about: About,
    /// Remote use (an SCPI message or a console line) since the last timers poll (= shutdown
    /// activity).
    pub(crate) remote_use: bool,
    /// The sleep-current test (console SLEEPTEST, app::sleeptest); its state line is the note.
    #[cfg(feature = "debug-cmds")]
    pub(crate) sleeptest: app::sleeptest::SleepTest,
    // what the screen last showed of the readout
    pub(crate) readout: app::readout_view::ReadoutShown,
    /// Full-screen redraw request + the `SCREEN n` test screen: a screen change only requests a
    /// redraw; `Sweep::step` at the pass end takes it and draws from the state of that moment
    /// (changed values mark their own bands).
    pub(crate) redraw: ui::sweep::Redraw,
    /// `KEY <name> HOLD <ms>`: replaces the keypad scan in the per-pass keyrep update while active.
    pub(crate) console_hold: app::keyrep::ConsoleHold,
    /// what the last FPGA image load read (image kind, id / map_rev, ready word)
    pub(crate) image: fpgamap::image::Loaded,
    /// The rule for a lost PLL lock and the time of its last poll (pass/image.rs `lock_poll`).
    pub(in crate::pass) lock_watch: fpgamap::lock::LockWatch,
    pub(crate) lock_polled_ms: u32,
    /// The note line (UX B3, ui::note): shown by the result of a save, Self-cal, a refused GEN step
    /// and the Upgrade arm; every screen draws it last (draw_screen).
    pub(crate) note: ui::note::Note,
    /// The GEN preview curve of the shown setting; `pass_draw` updates it before the band sweep
    /// (sampled once per setting change, so no band draw takes a `gen::Sampler::at`).
    pub(crate) gen_preview: ui::gen_screen::PreviewCache,
}

/// The mass-storage class of `UsbState`.
pub(crate) type ScsiT = Scsi<usbmsc::transport::bbb::BulkOnly<'static, UsbBusT, &'static mut [u8]>>;

/// USB owner: device + classes, CDC bytes, SCPI engine, mass-storage disk, pending reboot.
pub(crate) struct UsbState {
    pub(crate) usbtmc: tmc::TmcClass<'static, UsbBusT>,
    pub(crate) serial: SerialPort<'static, UsbBusT, [u8; CDC_STORE], [u8; CDC_STORE]>,
    pub(crate) scsi: ScsiT,
    pub(crate) device: UsbDevice<'static, UsbBusT>,
    pub(crate) disk: msc::Disk<'static>,
    /// the SCPI engine shared by USBTMC and the console, with the owner of a suspended message
    pub(crate) scpi: scpi::ScpiSession<instrument::Instrument>,
    pub(crate) instrument: instrument::Instrument,
    pub(crate) buffer: [u8; 64],
    /// CDC bytes not fed yet (the console's own suspended SCPI line stops the feed; the rest waits
    /// in `buffer`)
    pub(crate) cdc_pos: usize,
    pub(crate) cdc_len: usize,
    pub(in crate::pass) screen_wait: fpgamap::screen_wait::ScreenWait<'static>,
    pub(crate) cdc_tx: &'static mut crate::cdc_tx::TxQueue,
    /// host block-write count seen last pass and the ms it last changed.
    pub(in crate::pass) host_writes: u32,
    pub(in crate::pass) host_write_ms: Option<u32>,
}

/// File owner: settings saver, reference waveform file, image and CSV saves.
pub(crate) struct FileState {
    pub(crate) saver: settings_io::Saver,
    pub(crate) ref_io: RefIo,
    /// The copy of the factory calibration (SYSTEM/CALIB.BIN).
    pub(crate) calib: files::calib::CalibIo,
    /// The picture and CSV saves.
    pub(crate) exports: files::exports::Exports,
    /// The data log (Save > File > Log csv; DMM: the Save key).
    pub(crate) log: files::logger::Logger,
    /// The arbitrary-wave file load (Gen > Type ARB<n>: pass files.rs `arb_start` / `arb_step`).
    pub(crate) arb: files::arb::ArbLoad,
    /// The running screenshot came from the Shot key (`shot_mark` / `shot_advance`: File no.
    /// advances on Saved).
    pub(in crate::pass) shot_from_key: bool,
    /// The ms of the last pass that switched the power off (`pass_power`); `POWER_OFF_MS` long no
    /// file step runs.
    pub(in crate::pass) power_off_ms: Option<u32>,
}

/// How long after a power-off pass the file steps rest: the power is gone well before (renewed each
/// pass while the key is held).
pub(in crate::pass) const POWER_OFF_MS: u32 = 1_000;

impl FileState {
    /// Every file is ended now: the power drops (power key, auto / low-battery power-off) or the
    /// MCU resets next (console REBOOT, System > Unsafe drive), RAM is lost. The one "flush before
    /// power loss", bounded (each step one lend, no wait). A half-done MSC transfer would hold the
    /// buffer and skip the writes: the power goes anyway, so it is dropped.
    /// - a running data log: rows flushed, file cut to its length; its end (note, source) is
    ///   returned for a caller that goes on running to tell (`files::log_end`);
    /// - a running CSV, screenshot or export save: its unfinished file removed. Not finished
    ///   instead: a whole-record CSV or a screenshot still needs many passes of FPGA read-out, a
    ///   removal a few sector writes;
    /// - a pending settings change: written.
    pub(crate) fn flush_now(
        &mut self,
        drive: &mut crate::drive::Drive,
    ) -> Option<(files::FileResult, files::logger::LogSource)> {
        drive.abort();
        let source = self.log.source();
        let log_end = self.log.finish(drive, 0).map(|(note, _written)| (note, source));
        self.exports.cut(drive);
        self.saver.poll(0, true, drive);
        log_end
    }
}

/// Power owner: battery poll, low-battery cutoff, auto power-off, slot-A flash window.
pub(crate) struct PowerState {
    /// What the status slot shows of the power: the last battery reading (`battery_poll`; none
    /// yet: no value).
    pub(crate) input: ui::main_screen::PowerInput,
    /// Failed battery readings in a row (`ui::main_screen::battery_bars_poll`).
    pub(in crate::pass) bar_misses: u8,
    pub(in crate::pass) power_polled_ms: u32,
    pub(in crate::pass) low_battery: app::low_battery::LowBattery,
    pub(crate) battery_force: Option<u32>,
    pub(in crate::pass) low_battery_off_at: Option<u32>,
    pub(crate) auto_off_due: bool,
    pub(crate) slot_a_window: app::flashwin::SlotAWindow,
}

/// Pass time owner: the scheduler's step costs, and the diagnostics of the pass times (LOOP?) and
/// take-run step times (LOOP STEPS? / SUMS?).
pub(crate) struct DiagState {
    /// Steers which take-run step still runs in a pass; private to the passes, so no console
    /// command (LOOP CLEAR) reaches it.
    pub(in crate::pass) step_costs: app::take_loop::StepCosts,
    pub(crate) loop_stat: console::loop_stat::LoopStat,
    pub(in crate::pass) loop_prev: u32,
    pub(in crate::pass) pass_sh_us: u32,
    /// take-run step times per step tag (LOOP? slowest step + tag, LOOP STEPS / NS / SUMS)
    pub(crate) steps: app::diag::StepStats,
    pub(crate) max_pass_sh_us: u32,
    /// Sweep time (`UiState::pass_sw_us`) of the slowest pass (latched next to `max_pass_sh_us`:
    /// LOOP SWEEP? 'maxsw') and the slowest sweep time of any pass since LOOP CLEAR ('slowest').
    pub(crate) max_pass_sw_us: u32,
    pub(crate) max_sw_us: u32,
    pub(in crate::pass) defer_run_us: u32,
    pub(in crate::pass) loop_saves: (u32, u32),
    /// an exempt task (`task::list`) ran at the top of the pass that just ended (pass_power)
    pub(in crate::pass) loop_cal: bool,
    /// error events of the FPGA events register 0x0F counted since boot (`LOOP?` 'events ...'; LOOP
    /// CLEAR keeps them)
    pub(crate) events: fpgamap::events::EventCounts,
}

impl DiagState {
    /// A take-run step of `tag` took `us`: the scheduler's estimate and the console statistic.
    #[inline]
    pub(in crate::pass) fn step_ran(&mut self, tag: StepTag, us: u32) {
        self.step_costs.ran(tag, us);
        self.steps.record(tag, us);
    }

    /// `LOOP CLEAR`: the pass, step and sweep statistics start again.
    #[cfg(feature = "debug-cmds")]
    pub(crate) fn clear_statistics(&mut self) {
        self.loop_stat = console::loop_stat::LoopStat::new();
        self.steps = app::diag::StepStats::new();
        (self.max_pass_sh_us, self.max_pass_sw_us, self.max_sw_us) = (0, 0, 0);
    }
}

// AcqState stays within reach of the OWNERS address (see `Owners`), except the user's choices
// (App::settings) and at most 464 B more. A new member raises the constant by its size and padding.
#[cfg(not(test))] // FWHOST: 32-bit sizes (the host build has 64-bit pointers)
const _: () = assert!(size_of::<AcqState>() < 4096 + size_of::<ui::menu::UserSettings>() + 481);
#[cfg(not(test))]
const _: () = assert!(size_of::<UiState>() < 4096 && size_of::<UsbState>() < 4096);
#[cfg(not(test))]
const _: () = assert!(
    size_of::<FileState>() < 4096
        && size_of::<PowerState>() < 4096
        && size_of::<DiagState>() < 4096
);

/// The six owner slots + the decode job in one static (each installed once by `boot::init_*`;
/// `size_of::<Owners>()` is the buffer-size reason of the static below). Repr(C) fixes the slot
/// order: a field within 4095 B of the OWNERS address is one load with an immediate offset, one
/// further out costs an extra `movw` per access, so `acq` (the take loop's state) comes first and a
/// size change of another owner does not move it.
#[repr(C)]
pub(crate) struct Owners {
    pub(crate) acq: MaybeUninit<AcqState>,
    pub(crate) ui: MaybeUninit<UiState>,
    pub(crate) files: MaybeUninit<FileState>,
    pub(crate) power: MaybeUninit<PowerState>,
    pub(crate) diag: MaybeUninit<DiagState>,
    /// The held-record decode job (written in place by `boot::init_decode`, so the static stays
    /// in.bss and no install temp lands on the boot stack); `AcqState::decode` borrows it (main
    /// loop only)
    pub(crate) decode: MaybeUninit<scope_core::decode::job::DecodeJob>,
    pub(crate) usb: MaybeUninit<UsbState>,
    pub(crate) console: MaybeUninit<Console>,
}

const _: () = assert!(size_of::<Owners>() >= 1024);

// static: buffer >= 1 KB (the owners + the decode job, asserted above)
static mut OWNERS: Owners = Owners {
    acq: MaybeUninit::uninit(),
    ui: MaybeUninit::uninit(),
    usb: MaybeUninit::uninit(),
    console: MaybeUninit::uninit(),
    files: MaybeUninit::uninit(),
    power: MaybeUninit::uninit(),
    diag: MaybeUninit::uninit(),
    decode: MaybeUninit::uninit(),
};

/// The USB bus allocator: every class borrows it for the life of the fw.
// static: static-lifetime: the USB bus allocator the classes and the UsbDevice borrow as
// `&'static`; no ISR touches it (the USBD_LP interrupt uses only the `usb::USBD` peripheral static)
static mut USB_BUS: MaybeUninit<usb_device::bus::UsbBusAllocator<UsbBusT>> = MaybeUninit::uninit();
/// Mass storage buffers (statics: the stack guard is 1 KB, no large locals).
// static: static-lifetime: mass-storage transport buffer the Scsi class borrows as `&'static` (512
// B: >= CBW and one 64 B packet; stack guard is 1 KB)
static mut MSC_TRANSPORT_BUFFER: [u8; 512] = [0; 512];
// static: buffer >= 1 KB: one flash sector
static mut MSC_BLOCK: [u8; drive_flash::SECTOR_SIZE] = [0; drive_flash::SECTOR_SIZE];
// static: buffer >= 1 KB: USBTMC transfer buffers
static mut TMC_STATE: MaybeUninit<tmc::State> = MaybeUninit::uninit();
// static: buffer >= 1 KB: console transmit queue
static mut CDC_TX: crate::cdc_tx::TxQueue = crate::cdc_tx::TxQueue::new();
/// The UI overlay band (band renderer: one 8-row band, 1,280 B, instead of a 38,400 B full frame;
/// display.rs).
// static: buffer >= 1 KB: the 1,280 B overlay band
static mut FRAME: ui::Frame = ui::Frame::new();
/// The second band buffer (Sweep::back; DMA source while FRAME is drawn, and the other way round).
// static: buffer >= 1 KB: the 1,280 B second band
static mut FRAME_BACK: ui::Frame = ui::Frame::new();
/// The take-run memory and the RAM loader's staging view in one `#[repr(C)]` static, side by side
/// with no padding before the first field, so a byte view can span all of it: the RAM loader image
/// may be `settings::loader_image::MAX_LEN` bytes (`staging_view`). Only two writers touch it, both
/// in the main loop: the TakeRunner's run buffers (span frames, compare extents, measure states,
/// FFT view trace) and the O3/O4 arena (take::ARENA_BYTES = 16 KB: FFT points, kept read-0 codes, a
/// RAW record or the REF words, as `arena_owner` says). The RAM loader stops both before it stages.
#[repr(C)]
struct Staging {
    /// The TakeRunner's run buffers (uninit = .bss, written in place by `take_run::new`).
    bufs: MaybeUninit<fpgamap::take_run::TakeRunBufs>,
    /// The O3/O4 arena.
    arena: [[i16; 2]; scope_core::take::ARENA_POINTS],
    /// Reserve so the staging view spans a whole image even when the two buffers above pack shorter
    /// than `MAX_LEN` (today they do, by `STAGING_RESERVE` bytes). `.bss`: no flash cost, only RAM
    /// the stack would hold; 0 bytes once the two buffers reach `MAX_LEN` on their own.
    reserve: MaybeUninit<[u8; STAGING_RESERVE]>,
}

/// Bytes the staging view would miss `MAX_LEN` by without `Staging::reserve`.
const STAGING_RESERVE: usize = settings::loader_image::MAX_LEN.saturating_sub(
    size_of::<MaybeUninit<fpgamap::take_run::TakeRunBufs>>()
        + size_of::<[[i16; 2]; scope_core::take::ARENA_POINTS]>(),
);

// static: buffer >= 1 KB: the merged take-run memory (~24 KB). `#[unsafe(no_mangle)]`: the forward
// copy of the RAM loader (console_cmd::ram_loader) is correct only when the source lies at or above
// its target `settings::loader_image::LINK_ADDR`; mcu/fw/memory.x asserts that at link time on this
// symbol's address. The fields are borrowed as `&'static mut` for the life of the fw (take_owners).
#[unsafe(no_mangle)]
static mut STAGING: Staging = Staging {
    bufs: MaybeUninit::uninit(),
    arena: [[0; 2]; scope_core::take::ARENA_POINTS],
    reserve: MaybeUninit::uninit(),
};

/// A raw pointer to all of `STAGING` and its byte length, the RAM loader's staging view. The loader
/// writes the image here, checks it (`settings::loader_image::check`) and copies it to its link
/// address. Sound only while the acquisition is stopped, so neither the TakeRunner nor the arena
/// owner touches the two fields; `console_cmd::ram_loader` holds that off before the first line.
fn staging_view() -> (*mut u8, usize) {
    (addr_of_mut!(STAGING).cast::<u8>(), size_of::<Staging>())
}

/// The address of `STAGING`, the source of the RAM loader's start copy (`handover::start_loader`).
/// `memory.x` asserts it is at or above `settings::loader_image::LINK_ADDR`, so a forward word copy
/// to that link address is correct. Only caller: the RAM loader start.
pub(crate) fn staging_start() -> *const u32 {
    addr_of_mut!(STAGING).cast::<u32>()
}

/// The RAM loader's whole staging buffer as a byte slice, for as long as `f` runs. Takes
/// `&mut AcqState` so no acquisition owner can reach the same bytes meanwhile: the take-run owner
/// (the other writer of `STAGING`) lives under `AcqState`, so this exclusive borrow bars it, and
/// `console_cmd::ram_loader` holds the acquisition off (`acq.ram_loader.active()`) before the first
/// byte is written. Only caller: the RAM loader.
pub(crate) fn with_staging<R>(_acq: &mut AcqState, f: impl FnOnce(&mut [u8]) -> R) -> R {
    let (ptr, len) = staging_view();
    // SAFETY: `_acq: &mut AcqState` is the one path to the take-run owner that also touches
    // `STAGING`; this exclusive borrow means no other code reads or writes it now.
    f(unsafe { core::slice::from_raw_parts_mut(ptr, len) })
}
/// The staging view spans at least a whole image: a longer one could not be staged here.
const _: () = assert!(size_of::<Staging>() >= settings::loader_image::MAX_LEN);

/// The read-out arbiter with the window codes of the screen read-out and the CSV save. Everything
/// reaches it through `Acquire::readout` (main loop only).
// static: buffer >= 1 KB: the window codes of the arbiter
static mut READOUT: ReadOut = ReadOut::new();

/// The USB buffers: the bus allocator (written by `boot::init_usb`), the mass-storage transport
/// buffer, the USBTMC state (written in place by `boot::init_usb`) and the console transmit queue;
/// the classes keep them for the life of the fw.
pub(crate) struct UsbBufs {
    pub(crate) bus: &'static mut MaybeUninit<usb_device::bus::UsbBusAllocator<UsbBusT>>,
    pub(crate) transport: &'static mut [u8; 512],
    pub(crate) tmc_state: &'static mut MaybeUninit<tmc::State>,
    pub(crate) cdc_tx: &'static mut crate::cdc_tx::TxQueue,
}

/// The static buffers, taken with the owner slots (`take_owners`): `main` lends the sector block to
/// the file opens and the drive, and hands the rest to the `boot::init_*` of their owner.
pub(crate) struct Buffers {
    /// one flash sector (the file opens at boot, then the drive's)
    pub(crate) msc_block: &'static mut [u8; drive_flash::SECTOR_SIZE],
    pub(crate) usb: UsbBufs,
    /// the overlay band (`UiState::frame`) and the second band (`Sweep::back`)
    pub(crate) frame: &'static mut ui::Frame,
    pub(crate) frame_back: &'static mut ui::Frame,
    /// the read-out arbiter (`acquire::Acquire::new`, `take_run::new`)
    pub(crate) readout: &'static ReadOut,
    /// the arena and the run buffers of the TakeRunner (`take_run::new`)
    pub(crate) take_run: take_run::Mem,
}

// static: taken-flag of `OWNERS` and the buffers (one bit that has to outlive every call; no
// buffer)
static OWNERS_TAKEN: AtomicBool = AtomicBool::new(false);

/// The one way to the `OWNERS` slots and the static buffers: `&'static mut` to each, once. A second
/// call panics (taken-flag), so no aliased `&'static mut` to an owner or a buffer can exist; `main`
/// hands each slot and buffer to its `boot::init_*`.
pub(crate) fn take_owners() -> (&'static mut Owners, Buffers) {
    assert!(!OWNERS_TAKEN.swap(true, Ordering::Relaxed), "take_owners called twice");
    // SAFETY: the flag above lets this block run once, so these are the only references to OWNERS
    // and the buffers.
    unsafe {
        let bufs = Buffers {
            msc_block: &mut *addr_of_mut!(MSC_BLOCK),
            usb: UsbBufs {
                bus: &mut *addr_of_mut!(USB_BUS),
                transport: &mut *addr_of_mut!(MSC_TRANSPORT_BUFFER),
                tmc_state: &mut *addr_of_mut!(TMC_STATE),
                cdc_tx: &mut *addr_of_mut!(CDC_TX),
            },
            frame: &mut *addr_of_mut!(FRAME),
            frame_back: &mut *addr_of_mut!(FRAME_BACK),
            readout: &*addr_of!(READOUT),
            take_run: take_run::Mem {
                arena: &mut *addr_of_mut!((*addr_of_mut!(STAGING)).arena),
                bufs: &mut *addr_of_mut!((*addr_of_mut!(STAGING)).bufs),
            },
        };
        (&mut *addr_of_mut!(OWNERS), bufs)
    }
}

/// Cross-pass hand-offs: a value one pass leaves for a later pass (same main-loop pass or the next
/// one), so the producer borrows nothing of the consumer's owner. A local of `main`, held by
/// `State`; the schedule passes it explicitly to each producer and consumer below.
#[derive(Default)]
pub(crate) struct Pending {
    /// LOOP? exemption of the running pass (a file write, a REF upload, a test command that holds
    /// the pass): `pass_keys`, `console_dispatch`, `pass_menu_act`, `pass_files` -> `pass_power` of
    /// the next pass (LOOP? statistics of the pass that ended; cleared there).
    pub(crate) loop_exempt: bool,
    /// DWT cycle count of a due reset (console REBOOT): `console_dispatch` -> `pass_tasks`
    /// (settings flushed, then reset).
    pub(crate) reboot_at: Option<u32>,
    /// The due reset goes into the bootloader's USB drive (System > Unsafe drive), not a plain
    /// restart.
    pub(crate) rescue_drive: bool,
    /// DWT cycle count of a due no-kick hang (console `HANG`): `console_device` ->
    /// `console_dispatch` of a later pass (console_cmd/device.rs `hang_due`: the reply is sent
    /// first).
    pub(crate) hang_at: Option<u32>,
    /// FRAME? requests held until the shown frame is complete (app::frame_hold): `console_dispatch`
    /// takes and serves them (at the top of each console pass, right after the pass that uploaded
    /// the run).
    pub(crate) frame_hold: app::frame_hold::FrameHold,
}

/// The time of one main-loop pass (`pass_power` takes it at the pass top; the later passes get it
/// by value).
#[derive(Clone, Copy)]
pub(crate) struct Pass {
    /// DWT cycle count at the pass top
    pub(crate) now: u32,
    /// uptime ms at the pass top
    pub(crate) ms: u32,
}

/// The engine ports of the application layer (app::command::Ports): the acquisition engine and the
/// take loop's FFT view, borrowed from AcqState for one command.
pub(crate) struct AppPorts<'p, 'q, B: fpgamap::Bus> {
    pub(crate) ac: &'p mut acquire::Acquire,
    pub(crate) take_run: &'p mut take_run::TakeRunner,
    pub(crate) bus: &'p mut B,
    /// The page a start shows before a scan; None = the scan runs without it (the console, a key
    /// that cancels a Self-cal).
    pub(crate) scan_page: Option<&'p mut ScanPage<'q>>,
}

impl<B: fpgamap::Bus> app::command::FftView for AppPorts<'_, '_, B> {
    fn fft_view(&self) -> Option<scope_core::fft::Fft> {
        self.take_run.fft_view_cfg()
    }
    fn set_fft_view(&mut self, view: &scope_core::fft::Fft) {
        self.take_run.set_fft_view(view);
    }
    fn depth(&self) -> Option<scope_core::acq::Depth> {
        self.take_run.depth()
    }
}

impl<B: fpgamap::Bus> app::command::Ports for AppPorts<'_, '_, B> {
    /// The one caller of the engine's start is App::start_shown (app/src/acquisition.rs).
    type Outcome = acquire::Outcome;
    fn start(&mut self, setup: &scope_core::setup::Setup) -> acquire::Outcome {
        if self.scan_page.is_some() && self.ac.engine.phase().state().is_none() {
            self.ac.engine.pause_before_scan();
        }
        loop {
            let outcome = self.ac.start(&mut *self.bus, setup);
            match &mut self.scan_page {
                Some(page) if matches!(outcome, acquire::Outcome::ScanDue) => {
                    page.show(&mut *self.bus);
                }
                _ => return outcome,
            }
        }
    }
    fn refused(outcome: &acquire::Outcome) -> Option<StartRefused> {
        match outcome {
            acquire::Outcome::Started => None,
            acquire::Outcome::NotClean { .. } => Some(StartRefused::Image),
            acquire::Outcome::NoCal => Some(StartRefused::Calibration),
            acquire::Outcome::ScanDue => Some(StartRefused::ScanDue),
        }
    }
    fn pan(
        &mut self,
        shown: &scope_core::setup::Setup,
        user: &scope_core::setup::Setup,
    ) -> Option<i64> {
        self.ac.engine.pan(&mut *self.bus, shown, user)
    }
    fn record_split(&self) -> i16 {
        self.ac.engine.record().split
    }
    fn force(&mut self) {
        fpgamap::start::force(&mut *self.bus);
    }
    fn trig_means(&self) -> app::controls::Means {
        self.ac.engine.trig_means()
    }
    fn held(&mut self, shown: &scope_core::setup::Setup) -> bool {
        self.ac.engine.held(&mut *self.bus, shown)
    }
    fn run_stop(&mut self, shown: &scope_core::setup::Setup) {
        self.ac.engine.run_stop(&mut *self.bus, shown);
    }
    /// A Console claim (it preempts the take loop's run, as RTAKE / RDUMP do; the record generation
    /// bump of the step would end that run anyway), then `Acquire::select_segment`.
    #[inline(never)] // rare: kept out of the frame and the fast flash of App::apply_inner
    fn select_segment(&mut self, shown: &scope_core::setup::Setup, k: u8) -> bool {
        let (take_run, fpga) = (&mut *self.take_run, &mut *self.bus);
        match self
            .ac
            .readout()
            .claim_preempting(scope_core::readout::Holder::Console, |_| take_run.abort(&mut *fpga))
        {
            Ok(mut claim) => self.ac.engine.select_segment(fpga, shown, k, &mut claim),
            Err(_) => false,
        }
    }
    fn gen_cal(&self) -> Option<scope_core::gen::GenCal> {
        self.ac.gen_cal()
    }
    fn set_gen(
        &mut self,
        g: Option<&scope_core::gen::Gen>,
    ) -> Result<Option<scope_core::gen::GenRegs>, app::command::GenError> {
        self.ac.set_gen(&mut *self.bus, g)
    }
    fn retune_gen(&mut self, g: &scope_core::gen::Gen) -> Result<(), app::command::GenError> {
        self.ac.retune_gen(&mut *self.bus, g).map(|_| ())
    }
    fn arb_loading(&self) -> bool {
        self.ac.arb_loading()
    }
    fn cal_master(&self) -> Option<scope_core::fe::Cal> {
        self.ac.master()
    }
    fn top_code(&self) -> Option<i16> {
        self.ac.engine.last_fe().map(|fe| fe.top_code())
    }
    fn set_correction(&mut self, c: &scope_core::selfcal::Correction) {
        self.ac.set_correction(c);
    }
}

impl AcqState {
    /// The Math measure result of the shown record of acquisition `setup`; None = no such run, or a
    /// console loop hold keeps the engine still.
    pub(in crate::pass) fn math_take(&self, setup: &scope_core::setup::Setup) -> Option<&MathMeas> {
        self.take_run
            .latest_math(Some(setup), self.acquire.engine.record())
            .filter(|_| !self.loop_hold.held())
    }

    /// The application state and its engine ports; `bus` is the bus the port writes through.
    #[inline]
    pub(crate) fn app_view<'p, B: fpgamap::Bus>(
        &'p mut self,
        bus: &'p mut B,
    ) -> (&'p mut app::command::App, AppPorts<'p, 'static, B>) {
        let (ac, take_run) = (&mut self.acquire, &mut self.take_run);
        (&mut self.app, AppPorts { ac, take_run, bus, scan_page: None })
    }

    /// `app_view` for work that can start the acquisition: its start shows `page` before a scan.
    pub(crate) fn app_view_paged<'p, 'q, B: fpgamap::Bus>(
        &'p mut self,
        bus: &'p mut B,
        page: &'p mut ScanPage<'q>,
    ) -> (&'p mut app::command::App, AppPorts<'p, 'q, B>) {
        let (ac, take_run) = (&mut self.acquire, &mut self.take_run);
        (&mut self.app, AppPorts { ac, take_run, bus, scan_page: Some(page) })
    }
}
