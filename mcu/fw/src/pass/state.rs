//! Main-loop state, cut by owner. The owner structs live in the one `OWNERS` static (installed once by `main`, then used only
//! by the single-threaded main loop through `State`); the static buffers live here too, taken with `OWNERS` (`take_owners`); the drivers (`Hw`) and `State` are defined in `main.rs`.
//! Field visibility: `pub(in crate::pass)` = only the pass functions and boot's `init_*` use it; `pub(crate)` = the
//! console handlers (console_cmd/), `main` or a driver module use it too.
use crate::pass::battery::BatterySource;
use crate::pass::screen::Sweep;
use crate::{
    acquire, csv_io, display, gpio, instrument, msc, ref_io, settings_io, shadow, shot_io,
    spi_flash, tmc, uptime,
};
use console::Console;
use core::mem::{MaybeUninit, size_of};
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, Ordering};
use usb_device::prelude::UsbDevice;
use usbd_serial::SerialPort;
use usbd_storage::subclass::scsi::Scsi;

/// The USB bus driver type (usbd crate over the USBD registers).
pub(crate) type UsbBusT = usbd::UsbBus<crate::usb::UsbHw>;
/// CDC console read and write store: one 64 B bulk packet each (usbd-serial default 128 B each).
pub(crate) const CDC_STORE: usize = 64;

/// The watchdog kick of the loop: every kick also extends the uptime counter (a pass with long kicked waits must not
/// lose a DWT wrap). Borrows only these two drivers, the pass keeps the others.
fn kicker<'a>(clock: crate::clock::Clock, uptime: &'a uptime::Uptime) -> impl FnMut() + 'a {
    move || {
        clock.kick();
        uptime.update(clock.now_cycles());
    }
}

/// The loop's timebase: the DWT clock and the uptime counter (the watchdog kick needs both). Built by `main` per call.
#[derive(Clone, Copy)]
pub(crate) struct Time<'a> {
    pub(crate) clock: crate::clock::Clock,
    pub(crate) uptime: &'a uptime::Uptime,
}

impl<'a> Time<'a> {
    /// The watchdog kick (`kicker`).
    pub(crate) fn kick(self) -> impl FnMut() + 'a {
        kicker(self.clock, self.uptime)
    }
}

/// The storage drivers a file access needs (`drive::Drive::new`): the flash (None = it failed its ID check) and port A
/// (drive lines). Built by `main` per call from `Hw::flash` / `Hw::port_a`.
#[derive(Clone, Copy)]
pub(crate) struct Store<'a> {
    pub(crate) flash: Option<&'a spi_flash::SpiFlash>,
    pub(crate) port_a: &'a gpio::PortA,
}

/// The `Time` borrow of one call, cut from the `Hw` drivers (`$hw.clock`, `$hw.uptime`: disjoint from the bus, DMA and
/// the other drivers). `time!(hw).kick()` is the watchdog kick.
macro_rules! time {
    ($hw:expr) => {
        $crate::pass::state::Time { clock: $hw.clock, uptime: &$hw.uptime }
    };
}
pub(crate) use time;

/// The `Store` borrow of one call, cut from the `Hw` drivers (`$hw.flash`, `$hw.port_a`).
macro_rules! store {
    ($hw:expr) => {
        $crate::pass::state::Store { flash: $hw.flash.as_ref().ok(), port_a: &$hw.port_a }
    };
}
pub(crate) use store;

impl<'a> Store<'a> {
    /// The Drive of one file access (`drive::Drive`): these drivers + the watchdog kick + the MSC block (`usb.disk`).
    pub(crate) fn drive<'b>(
        self,
        kick: &'a mut dyn FnMut(),
        disk: &'a mut msc::Disk<'b>,
    ) -> crate::drive::Drive<'a, 'b> {
        crate::drive::Drive::new(self.flash, self.port_a, kick, disk)
    }
}

/// The FPGA bus, the timebase, the storage drivers and the battery of one call: disjoint borrows
/// of `Hw` (`Hw::io`).
pub(crate) struct Io<'a> {
    pub(crate) fpga: &'a mut crate::Fpga,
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
            time: Time { clock: self.clock, uptime: &self.uptime },
            store: Store { flash: self.flash.as_ref().ok(), port_a: &self.port_a },
            battery: BatterySource { adc: &self.battery, gpiob: &self.gpiob, force: None },
        }
    }
    /// The timebase alone (`Time::kick` is the watchdog kick).
    #[inline]
    pub(crate) fn time(&self) -> Time<'_> {
        Time { clock: self.clock, uptime: &self.uptime }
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

/// Acquisition owner: the user's setup, the running acquisition, measurements, autoset, self-cal, shadow loop.
pub(crate) struct AcqState {
    /// The decode job (fw shadow::DECODE); fed by the loop runs' decode reads (pass::shadow)
    pub(crate) decode: &'static mut fpgamap::decode_job::DecodeJob,
    /// The application state (app::command::App): the user's setup (every acquisition start uses it, the saver
    /// records it), the setup of the running acquisition (None = not started: no read-out access), the last measurement
    /// per channel, the running AUTO key passes, the Trigger Center wait, the screen mode, the DMM link request, the
    /// generator screen state.
    pub(crate) app: app::command::App,
    /// FPGA counter at the last measurement of `app.meas_last()`
    pub(in crate::pass) meas_at: u32,
    /// sequence number (shadow::LatestMeas::seq) of the last measurement counted by autoset / self-cal
    pub(in crate::pass) meas_seq: Option<u32>,
    /// the acquisition: generator trim, self-cal correction, trigger means, RUN/STOP + record generation, capture phase
    pub(crate) acquire: acquire::Acquire,
    pub(crate) shadow: shadow::Shadow,
    pub(crate) shadow_loop: app::shadow_loop::LoopRunner,
    /// The shadow loop starts no run on the DMM / GEN screen (a Self-cal lifts it)
    pub(in crate::pass) loop_hold: app::loophold::LoopHold,
    /// Deferred FFT compute: run-step time (us) after which a deferred FFT compute step runs; besides, a step runs in
    /// every pass whose run does not step (no run, or its FFT pops wait for the pending compute: compute overlap) and
    /// in a READY wait (app::shadow_loop::compute_in_wait); default 4500, console `SHADOW SPREAD <us>` (>= 3000).
    pub(crate) defer_spread_us: u32,
    /// SHADOW DEFER (A/B switch): 0 = loop runs compute the 8K FFT in their plan; 1 = deferred (shadow::Shadow::start
    /// `defer`), a compute step every pass while the pacer wants the next FFT; 2 = deferred, every pass only when the
    /// FFT is overdue (default). In both deferred modes the next run starts over the pending compute and its FFT pops
    /// wait for it (fpgamap Shadow::fft_pop_waits).
    pub(crate) shadow_defer: u8,
    /// SHADOW CHAIN (A/B switch): true = a plan compute step chains one further one in its pass when it
    /// fits (app::shadow_loop::compute_again; default); false = one plan compute step per pass.
    pub(crate) compute_chain: bool,
    /// NB fft the shadow loop had an FFT take at the last pass (FftPacer::take_switched edge).
    pub(in crate::pass) loop_fft_take_on: bool,
}

pub(crate) use app::scpi_tree::Mode;

/// The About page: open flag and the FPGA rows read when it opened.
#[derive(Clone, Copy)]
pub(crate) struct About {
    pub(in crate::pass) open: bool,
    /// The FPGA rows read when it opened (image id 0xBE; on the v3 image ID map_rev 0x04 and build 0x06).
    pub(in crate::pass) image: fpgamap::image::Loaded,
}

/// The DMM link request of a mode change and the Trigger Center wait (app layer types).
pub(crate) use app::command::DmmRequest;

/// Screen and key owner: key repeater, menu, cursors, timers, the band sweep and what the top bar last showed.
pub(crate) struct UiState {
    pub(in crate::pass) key_events: app::keyrep::Repeater,
    pub(crate) menu: ui::menu::Menu,
    pub(crate) act: Option<ui::menu::Act>,
    pub(crate) cursors: ui::cursor::Cursors,
    /// The UI overlay band every draw outside the sweep's own buffer uses (`pass_draw`, SCREEN, SHOT?, FRAME?, the
    /// screenshots, XW, SHADOWC?); `Sweep` owns the second band.
    pub(crate) frame: &'static mut ui::Frame,
    /// backlight time, auto shutdown
    pub(in crate::pass) timers: app::timers::Timers,
    /// held state of the sweep being drawn, read once at its start (draw_screen does no bus read)
    pub(crate) held_drawn: bool,
    /// Time of this pass's `sweep_step` call in us (0 = none ran); `pass_power` of the next pass reads it.
    pub(crate) pass_sw_us: u32,
    /// the progress bar of Self-cal / file saves
    pub(in crate::pass) progress_bar: display::ProgressBar,
    pub(crate) sweep: Sweep,
    pub(crate) dmm_ui: dmm::Session,
    pub(crate) about: About,
    /// The backlight state: Dark (Backlight time passed without a key: brightness() = 0 until a key wakes it) or Dim
    /// (Auto dim on battery: low duty until a key).
    pub(crate) lamp: crate::pass::timers::Lamp,
    /// Remote use (an SCPI message or a console line) since the last timers poll (= shutdown activity).
    pub(crate) remote_use: bool,
    /// The sleep-current test (console SLEEPTEST, app::sleeptest); its state line is the note.
    pub(crate) sleeptest: app::sleeptest::SleepTest,
    pub(crate) readout: app::readout_view::ReadoutShown, // what the screen last showed of the readout
    /// Full-screen redraw request + the `SCREEN n` test screen: a screen change only requests a redraw; `Sweep::step`
    /// at the pass end takes it and draws from the state of that moment (changed values mark their own bands).
    pub(crate) redraw: ui::sweep::Redraw,
    /// `KEY <name> HOLD <ms>`: replaces the keypad scan in the per-pass keyrep update while active.
    pub(crate) console_hold: app::keyrep::ConsoleHold,
    /// what the last FPGA image load read (image kind, id / map_rev, ready word)
    pub(crate) image: fpgamap::image::Loaded,
    /// The rule for a lost PLL lock and the time of its last poll (pass/image.rs `lock_poll`).
    pub(in crate::pass) lock_watch: fpgamap::lock::LockWatch,
    pub(crate) lock_polled_ms: u32,
    /// The note line (UX B3, ui::note): shown by the result of a save, Self-cal, a refused GEN step and the Upgrade arm;
    /// every screen draws it last (draw_screen).
    pub(crate) note: ui::note::Note,
    /// The GEN preview curve of the shown setting; `pass_draw` updates it before the band sweep
    /// (sampled once per setting change, so no band draw takes a `gen::Sampler::at`).
    pub(crate) gen_preview: ui::gen_screen::PreviewCache,
}

/// The mass-storage class of `UsbState`.
pub(crate) type ScsiT =
    Scsi<usbd_storage::transport::bbb::BulkOnly<'static, UsbBusT, &'static mut [u8]>>;

/// USB owner: device + classes, CDC console feed, SCPI engine, mass-storage disk, pending reboot.
pub(crate) struct UsbState {
    /// first in every class list: DATA0 after CLEAR_FEATURE(ENDPOINT_HALT) and SET_CONFIGURATION
    pub(crate) toggles: usbd::ToggleReset<'static, crate::usb::UsbHw>,
    pub(crate) usbtmc: tmc::TmcClass<'static, UsbBusT>,
    pub(crate) serial: SerialPort<'static, UsbBusT, [u8; CDC_STORE], [u8; CDC_STORE]>,
    pub(crate) scsi: ScsiT,
    pub(crate) device: UsbDevice<'static, UsbBusT>,
    pub(crate) disk: msc::Disk<'static>,
    pub(crate) console: Console,
    /// the SCPI engine shared by USBTMC and the console, with the owner of a suspended message
    pub(crate) scpi: scpi::ScpiSession<instrument::Instrument>,
    pub(crate) instrument: instrument::Instrument,
    pub(crate) buffer: [u8; 64],
    /// CDC bytes not fed yet (the console's own suspended SCPI line stops the feed; the rest waits in `buffer`)
    pub(crate) cdc_pos: usize,
    pub(crate) cdc_len: usize,
    pub(in crate::pass) screen_wait: fpgamap::start::ScreenWait<'static>,
    pub(crate) cdc_tx: &'static mut console::TxQueue,
    /// host block-write count seen last pass and the ms it last changed.
    pub(in crate::pass) host_writes: u32,
    pub(in crate::pass) host_write_ms: Option<u32>,
}

/// File owner: settings saver, reference waveform file, image and CSV saves.
pub(crate) struct FileState {
    pub(crate) saver: settings_io::Saver,
    pub(crate) ref_io: ref_io::RefIo,
    /// The copy of the factory calibration (SYSTEM/CALIB.BIN).
    pub(crate) calib: files::calib::CalibIo,
    pub(crate) shot: shot_io::ShotIo,
    pub(crate) csv: csv_io::CsvIo,
    /// The decode event list export (Measure > Decode > page 2 Export: DECODE.CSV).
    pub(crate) decode_csv: files::decode_csv::DecodeCsvIo,
    /// The Bode points export (Measure > Bode > page 2 Export: BODE.CSV).
    pub(crate) bode_csv: files::bode_csv::BodeCsvIo,
    /// The FFT view export (Measure > FFT page 3 Export: FFT.CSV).
    pub(crate) fft_csv: files::fft_csv::FftCsvIo,
    /// The data log (Save > File > Log csv; DMM: the Save key).
    pub(crate) log: files::logger::Logger,
    /// The arbitrary-wave file load (Gen > Type ARB<n>: pass files.rs `arb_start` / `arb_step`).
    pub(crate) arb: files::arb::ArbLoad,
    /// The running screenshot came from the Shot key (`shot_mark` / `shot_advance`: File no. advances on Saved).
    pub(in crate::pass) shot_from_key: bool,
    /// The ms of the last pass that switched the power off (`pass_power`); `POWER_OFF_MS` long no file step runs.
    pub(in crate::pass) power_off_ms: Option<u32>,
}

/// How long after a power-off pass the file steps rest: the power is gone well before (renewed each pass while the key is held).
pub(in crate::pass) const POWER_OFF_MS: u32 = 1_000;

impl FileState {
    /// Every file is ended now: the power drops (power key, auto / low-battery power-off) or the MCU resets next (console
    /// REBOOT, System > Unsafe drive), RAM is lost. The one "flush before power loss", bounded (each step one lend, no
    /// wait). A half-done MSC transfer would hold the buffer and skip the writes: the power goes anyway, so it is dropped.
    /// - a running data log: rows flushed, file cut to its length;
    /// - a running CSV, screenshot or export save: its unfinished file removed. Not finished instead: a whole-record CSV or a
    ///   screenshot still needs many passes of FPGA read-out, a removal a few sector writes;
    /// - a pending settings change: written.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold
    pub(crate) fn flush_now(&mut self, drive: &mut crate::drive::Drive) {
        drive.abort();
        self.log.finish(drive, 0);
        for save in [
            self.csv.file_save(),
            self.decode_csv.file_save(),
            self.bode_csv.file_save(),
            self.fft_csv.file_save(),
        ] {
            save.cut(drive);
        }
        self.shot.cut(drive);
        self.saver.poll(0, true, drive);
    }
}

/// Power owner: battery poll, low-battery cutoff, auto power-off, slot-A flash window.
pub(crate) struct PowerState {
    /// What the status slot shows of the power: the last battery reading (`battery_poll`; none
    /// yet: no value).
    pub(crate) input: ui::main_screen::PowerInput,
    pub(in crate::pass) power_polled_ms: u32,
    pub(in crate::pass) low_battery: app::low_battery::LowBattery,
    pub(crate) battery_force: Option<u32>,
    pub(in crate::pass) low_battery_off_at: Option<u32>,
    pub(crate) auto_off_due: bool,
    pub(crate) slot_a_window: app::flashwin::SlotAWindow,
}

/// Pass time owner: the scheduler's step costs, and the diagnostics of the pass times (LOOP?) and
/// shadow step times (LOOP STEPS? / SUMS?).
pub(crate) struct DiagState {
    /// Steers which shadow step still runs in a pass; private to the passes, so no console command
    /// (LOOP CLEAR) reaches it.
    pub(in crate::pass) step_costs: app::shadow_loop::StepCosts,
    pub(crate) loop_stat: app::diag::LoopStat,
    pub(in crate::pass) loop_prev: u32,
    pub(in crate::pass) pass_sh_us: u32,
    /// shadow step times per step tag (LOOP? slowest step + tag, LOOP STEPS / NS / SUMS)
    pub(crate) steps: app::diag::StepStats,
    /// cycle sums + calls per main-loop pass stage (main.rs `main_pass`; LOOP STAGES?, reset by LOOP CLEAR)
    pub(crate) stages: app::diag::StageStats,
    pub(crate) max_pass_sh_us: u32,
    /// Sweep time (`UiState::pass_sw_us`) of the slowest pass (latched next to `max_pass_sh_us`: LOOP SWEEP?
    /// 'maxsw') and the slowest sweep time of any pass since LOOP CLEAR ('slowest').
    pub(crate) max_pass_sw_us: u32,
    pub(crate) max_sw_us: u32,
    pub(in crate::pass) defer_run_us: u32,
    pub(in crate::pass) loop_saves: (u32, u32),
    /// an exempt task (`task::list`) ran at the top of the pass that just ended (pass_power)
    pub(in crate::pass) loop_cal: bool,
    /// error events of the FPGA events register 0x0F counted since boot (`LOOP?` 'events ...'; LOOP CLEAR keeps them)
    pub(crate) events: fpgamap::events::EventCounts,
}

impl DiagState {
    /// A shadow step of `tag` took `us`: the scheduler's estimate and the console statistic.
    #[inline]
    pub(in crate::pass) fn step_ran(&mut self, tag: u8, us: u32) {
        self.step_costs.ran(tag, us);
        self.steps.record(tag, us);
    }
}

// AcqState size bound: below 4096 B + size_of UserSettings + 465 B. The user's choices
// (App::settings) are part of AcqState, hence the UserSettings term; the 465 B are the measured
// excess of the rest over 4096 B (464 B, +1 for the strict `<`), made of the larger members with
// their alignment padding: the Setup copies (56 B each, with the trigger qualifier, serial value
// and decode options), GenMod / ModRun / the generator rows of the last apply (GenMod 20 B, ModRun
// 24 B), the last console GEN write and front-end write (console read-backs), the shadow
// measure-renew times (8 B), the sub-sample alignment and window placement of the shadow run
// (Run::align_skip, Run::at 8 B), the stepped Math display read (Run::disp, 56 B), the Bode tone
// bin (LevelResult copies, 40 B each, Shadow::tone_uhz) and the Self-cal correction copies
// (Correction::halves, ::mid, SelfCal::job) and the second Math filter state
// (MathResume::acc, LpfState 16 B). A new member raises the constant by its size plus padding.
#[cfg(not(test))] // FWHOST: 32-bit sizes (the host build has 64-bit pointers)
const _: () = assert!(size_of::<AcqState>() < 4096 + size_of::<ui::menu::UserSettings>() + 465);
#[cfg(not(test))]
const _: () = assert!(size_of::<UiState>() < 4096 && size_of::<UsbState>() < 4096);
#[cfg(not(test))]
const _: () = assert!(
    size_of::<FileState>() < 4096
        && size_of::<PowerState>() < 4096
        && size_of::<DiagState>() < 4096
);

/// The six owner slots + the decode job in one static (each installed once by `boot::init_*`; `size_of::<Owners>()` is the buffer-size
/// reason of the static below).
/// Repr(C) fixes the slot order (acq at offset 0). LLVM folds the OWNERS address into the hot
/// passes, so a field within 4095 B of it is one `ldr rX, [base, #imm12]` while one further out costs an extra
/// `movw` + register offset per access. Under the default repr, rustc orders the slots by size and alignment, so the
/// 150 B UiState change (PreviewCache u16 -> u8) re-laid OWNERS out and cost +712 B fast code (pass_draw, pass_keys,
/// Drawn::update). With acq first the shadow loop's AcqState fields are in that window: fast margin 8472 B (u16 cache,
/// default repr: 7544 B; u8 cache, default repr: 6832 B). usb last (its 424 B shrink moved files/power/diag/decode
/// and cost 8 B fast; last: fast 8504 B dirty-tree build vs 8472 B).
#[repr(C)]
pub(crate) struct Owners {
    pub(crate) acq: MaybeUninit<AcqState>,
    pub(crate) ui: MaybeUninit<UiState>,
    pub(crate) files: MaybeUninit<FileState>,
    pub(crate) power: MaybeUninit<PowerState>,
    pub(crate) diag: MaybeUninit<DiagState>,
    /// The held-record decode job (written in place by `boot::init_decode`, so the static stays in.bss and
    /// no install temp lands on the boot stack); `AcqState::decode` borrows it (main loop only)
    pub(crate) decode: MaybeUninit<fpgamap::decode_job::DecodeJob>,
    pub(crate) usb: MaybeUninit<UsbState>,
}

const _: () = assert!(size_of::<Owners>() >= 1024);

// static: buffer >= 1 KB (the six owners + the decode job, asserted above)
static mut OWNERS: Owners = Owners {
    acq: MaybeUninit::uninit(),
    ui: MaybeUninit::uninit(),
    usb: MaybeUninit::uninit(),
    files: MaybeUninit::uninit(),
    power: MaybeUninit::uninit(),
    diag: MaybeUninit::uninit(),
    decode: MaybeUninit::uninit(),
};

/// The USB bus allocator: every class borrows it for the life of the fw.
// static: static-lifetime: the USB bus allocator the classes and the UsbDevice borrow as `&'static`; no ISR touches it (the USBD_LP interrupt uses only the `usb::USBD` peripheral static)
static mut USB_BUS: MaybeUninit<usb_device::bus::UsbBusAllocator<UsbBusT>> = MaybeUninit::uninit();
/// Mass storage buffers (statics: the stack guard is 1 KB, no large locals).
// static: static-lifetime: mass-storage transport buffer the Scsi class borrows as `&'static` (512 B: >= CBW and one 64 B packet; stack guard is 1 KB)
static mut MSC_TRANSPORT_BUFFER: [u8; 512] = [0; 512];
// static: buffer >= 1 KB: one flash sector
static mut MSC_BLOCK: [u8; spi_flash::SECTOR_SIZE] = [0; spi_flash::SECTOR_SIZE];
// static: buffer >= 1 KB: USBTMC transfer buffers
static mut TMC_STATE: MaybeUninit<tmc::State> = MaybeUninit::uninit();
// static: buffer >= 1 KB: console transmit queue
static mut CDC_TX: console::TxQueue = console::TxQueue::new();
/// The UI overlay band (band renderer: one 8-row band, 1,280 B, instead of a 38,400 B full frame; display.rs).
// static: buffer >= 1 KB: the 1,280 B overlay band
static mut FRAME: ui::Frame = ui::Frame::new();
/// The second band buffer (Sweep::back; DMA source while FRAME is drawn, and the other way round).
// static: buffer >= 1 KB: the 1,280 B second band
static mut FRAME_BACK: ui::Frame = ui::Frame::new();
/// O3/O4 arena (take::ARENA_BYTES = 16 KB): FFT points, kept read-0 codes, a RAW record or the REF words, as
/// `arena_owner` says (main loop only).
// static: buffer >= 1 KB: the 16 KB RAM arena
static mut ARENA: [[i16; 2]; fpgamap::take::ARENA_POINTS] = [[0; 2]; fpgamap::take::ARENA_POINTS];
/// The run buffers of the Shadow (fpgamap::shadow::ShadowBufs: span frames, compare extents, measure states, FFT view
/// trace); only the Shadow borrows them (main loop only).
// static: buffer >= 1 KB: the shadow run buffers (8.3 KB; uninit = .bss, written in place by `shadow::new`)
static mut SHADOW_BUFS: MaybeUninit<fpgamap::shadow::ShadowBufs> = MaybeUninit::uninit();

/// The USB buffers: the bus allocator (written by `boot::init_usb`), the mass-storage transport buffer, the USBTMC state
/// (written in place by `boot::init_usb`) and the console transmit queue; the classes keep them for the life of the fw.
pub(crate) struct UsbBufs {
    pub(crate) bus: &'static mut MaybeUninit<usb_device::bus::UsbBusAllocator<UsbBusT>>,
    pub(crate) transport: &'static mut [u8; 512],
    pub(crate) tmc_state: &'static mut MaybeUninit<tmc::State>,
    pub(crate) cdc_tx: &'static mut console::TxQueue,
}

/// The static buffers, taken with the owner slots (`take_owners`): `main` lends the sector block to the file opens and
/// the drive, and hands the rest to the `boot::init_*` of their owner.
pub(crate) struct Buffers {
    /// one flash sector (the file opens at boot, then the drive's)
    pub(crate) msc_block: &'static mut [u8; spi_flash::SECTOR_SIZE],
    pub(crate) usb: UsbBufs,
    /// the overlay band (`UiState::frame`) and the second band (`Sweep::back`)
    pub(crate) frame: &'static mut ui::Frame,
    pub(crate) frame_back: &'static mut ui::Frame,
    /// the arena and the run buffers of the Shadow (`shadow::new`)
    pub(crate) shadow: shadow::Mem,
}

// static: taken-flag of `OWNERS` and the buffers (one bit that has to outlive every call; no buffer)
static OWNERS_TAKEN: AtomicBool = AtomicBool::new(false);

/// The one way to the `OWNERS` slots and the static buffers: `&'static mut` to each, once. A second call panics
/// (taken-flag), so no aliased `&'static mut` to an owner or a buffer can exist; `main` hands each slot and buffer to
/// its `boot::init_*`.
pub(crate) fn take_owners() -> (&'static mut Owners, Buffers) {
    assert!(!OWNERS_TAKEN.swap(true, Ordering::Relaxed), "take_owners called twice");
    // SAFETY: the flag above lets this block run once, so these are the only references to OWNERS and the buffers.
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
            shadow: shadow::Mem {
                arena: &mut *addr_of_mut!(ARENA),
                bufs: &mut *addr_of_mut!(SHADOW_BUFS),
            },
        };
        (&mut *addr_of_mut!(OWNERS), bufs)
    }
}

/// Cross-pass hand-offs: a value one pass leaves for a later pass (same main-loop pass or the next one), so the
/// producer borrows nothing of the consumer's owner. A local of `main`, held by `State`; the schedule passes it
/// explicitly to each producer and consumer below.
#[derive(Default)]
pub(crate) struct Pending {
    /// LOOP? exemption of the running pass (a file write, a REF upload, a test command that holds the pass):
    /// `pass_keys`, `console_dispatch`, `pass_menu_act`, `pass_files` -> `pass_power` of the next pass (LOOP? statistics
    /// of the pass that ended; cleared there).
    pub(crate) loop_exempt: bool,
    /// DWT cycle count of a due reset (console REBOOT): `console_dispatch` -> `pass_tasks` (settings flushed, then reset).
    pub(crate) reboot_at: Option<u32>,
    /// The due reset goes into the bootloader's USB drive (System > Unsafe drive), not a plain
    /// restart.
    pub(crate) rescue_drive: bool,
    /// DWT cycle count of a due no-kick hang (console `HANG`): `console_device` -> `console_dispatch` of a later pass
    /// (console_cmd/device.rs `hang_due`: the reply is sent first).
    pub(crate) hang_at: Option<u32>,
    /// FRAME? requests held until the shown frame is complete (app::frame_hold): `console_dispatch` takes and serves
    /// them (at the top of each console pass, right after the pass that uploaded the run).
    pub(crate) frame_hold: app::frame_hold::FrameHold,
}

/// The time of one main-loop pass (`pass_power` takes it at the pass top; the later passes get it by value).
#[derive(Clone, Copy)]
pub(crate) struct Pass {
    /// DWT cycle count at the pass top
    pub(crate) now: u32,
    /// uptime ms at the pass top
    pub(crate) ms: u32,
}

/// The engine ports of the application layer (app::command::Ports): the acquisition engine and the shadow loop's
/// FFT view, borrowed from AcqState for one command.
pub(crate) struct AppPorts<'p, B: fpgamap::Bus> {
    pub(crate) ac: &'p mut acquire::Acquire,
    pub(crate) shadow: &'p mut shadow::Shadow,
    pub(crate) bus: &'p mut B,
}

impl<B: fpgamap::Bus> app::command::FftView for AppPorts<'_, B> {
    fn fft_view(&self) -> Option<fpgamap::fft::Fft> {
        self.shadow.fft_view_cfg()
    }
    fn set_fft_view(&mut self, view: &fpgamap::fft::Fft) {
        self.shadow.set_fft_view(view);
    }
    fn depth(&self) -> Option<fpgamap::acq::Depth> {
        self.shadow.depth()
    }
}

impl<B: fpgamap::Bus> app::command::Ports for AppPorts<'_, B> {
    /// The one caller of the engine's start is App::start_shown (app/src/acquisition.rs).
    type Outcome = acquire::Outcome;
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    fn start(&mut self, setup: &fpgamap::start::Setup) -> acquire::Outcome {
        self.ac.start(&mut *self.bus, setup)
    }
    fn started(outcome: &acquire::Outcome) -> bool {
        matches!(outcome, acquire::Outcome::Started)
    }
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    fn pan(
        &mut self,
        shown: &fpgamap::start::Setup,
        user: &mut fpgamap::start::Setup,
    ) -> Option<fpgamap::start::Setup> {
        self.ac.engine.pan(&mut *self.bus, shown, user)
    }
    fn force(&mut self) {
        fpgamap::start::force(&mut *self.bus);
    }
    fn trig_means(&self) -> app::controls::Means {
        self.ac.engine.trig_means()
    }
    fn held(&mut self, shown: &fpgamap::start::Setup) -> bool {
        self.ac.engine.held(&mut *self.bus, shown)
    }
    fn run_stop(&mut self, shown: &mut fpgamap::start::Setup) {
        self.ac.engine.run_stop(&mut *self.bus, shown);
    }
    /// A Console claim (it preempts the shadow loop's run, as RTAKE / RDUMP do; the record generation bump of
    /// the step would end that run anyway), then `Acquire::select_segment`.
    fn select_segment(&mut self, shown: &fpgamap::start::Setup, k: u8) -> bool {
        let (shadow, fpga) = (&mut *self.shadow, &mut *self.bus);
        match crate::readout::get()
            .claim_preempting(fpgamap::readout::Holder::Console, |_| shadow.abort(&mut *fpga))
        {
            Ok(mut claim) => self.ac.engine.select_segment(fpga, shown, k, &mut claim),
            Err(_) => false,
        }
    }
    fn gen_cal(&self) -> Option<fpgamap::gen::GenCal> {
        self.ac.gen_cal()
    }
    fn set_gen(
        &mut self,
        g: Option<&fpgamap::gen::Gen>,
    ) -> Result<Option<fpgamap::gen::GenRegs>, app::command::GenError> {
        self.ac.set_gen(&mut *self.bus, g)
    }
    fn retune_gen(&mut self, g: &fpgamap::gen::Gen) -> Result<(), app::command::GenError> {
        self.ac.retune_gen(&mut *self.bus, g).map(|_| ())
    }
    fn arb_loading(&self) -> bool {
        self.ac.arb_loading()
    }
    fn cal_master(&self) -> Option<fpgamap::fe::Cal> {
        self.ac.master()
    }
    fn set_correction(&mut self, c: &fpgamap::selfcal::Correction) {
        self.ac.set_correction(c);
    }
}

/// The application state (`$acq.app`) and its engine ports, as field borrows of `$acq` (AcqState): the other fields stay
/// free for the caller; `$bus` is the bus the port writes through.
macro_rules! app_view {
    ($acq:ident, $bus:expr) => {
        (
            &mut $acq.app,
            $crate::pass::state::AppPorts {
                ac: &mut $acq.acquire,
                shadow: &mut $acq.shadow,
                bus: $bus,
            },
        )
    };
}
pub(crate) use app_view;
