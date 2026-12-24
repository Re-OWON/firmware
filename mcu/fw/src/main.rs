//! HDS307S MCU application (`hds307s-fw`): the firmware of the GD32F303 (Cortex-M4F, target
//! thumbv7em-none-eabihf), started by the bootloader at the FLASH origin of fw/memory.x (flash
//! layout: fw/memory.x). It drives the FPGA over the EXMC bus (fpga_bus.rs; register interface and
//! acquisition logic: crate fpgamap), the LCD overlay (crate ui), the keys, the battery ADC, the
//! multimeter chip (dmm_link.rs) and a USB composite device: mass storage on the SPI0 flash (drive
//! `1:`, msc.rs), the CDC debug / rescue console (crate console: ARM sets the bootloader's
//! updata_flag, REBOOT, `SCPI <msg>` lines, test commands) and USBTMC with the USB488 subclass
//! (tmc.rs) with the SCPI engine (instrument.rs). Build (cwd `mcu/`): `~/.cargo/bin/cargo build
//! --release -p hds307s-fw`; stack / fast-flash check: the stack-frame budget check in
//! toolchain/flash/; flashed over SWD with the SWD app flash tool (toolchain/flash/). Update path
//! without SWD: copy REOWON.UPP to the drive, console ARM, REBOOT -> the own bootloader (mcu/boot)
//! flashes it. Without a valid app the bootloader itself offers the drive over USB (mcu/boot
//! rescue.rs).
//!
//! Main loop (`main`, single-threaded; `boot` builds the state structs, then `main_pass` = a fixed
//! schedule of pass functions; every step is bounded so one pass stays short, the watchdog is
//! kicked per pass). State = `Hw` (drivers, a local of `main`) + the six owner structs of
//! pass/state.rs (`AcqState`, `UiState`, `UsbState`, `FileState`, `PowerState`, `DiagState`, in the
//! one `OWNERS` static, taken once by `take_owners`) + `Pending` (the cross-pass hand-offs, a local
//! of `main`; each field names its producer -> consumer pass). `pass_power` returns `Pass` (the
//! time of the pass), the later passes get it by value. Each pass function takes only the owners it
//! uses (the schedule in `main` splits `State` into disjoint borrows; no function takes `State`,
//! the console handlers included). The pass functions live in `pass/`; the order below must stay
//! (hand-offs of `Pending` and of the owners rely on it), each pass:
//!  1. `pass_power` (pass/power.rs): pass heartbeat + watchdog kick + DWT time, LOOP? statistics of
//!     the pass that ended, power key / low battery / auto power-off -> settings saved, power hold
//!     dropped, battery poll (status slot);
//!  2. `pass_keys` (pass/keys.rs): key scan -> key events -> `menu_key` (menu, DMM / GEN screens,
//!     acquisition setup), DMM link;
//!  3. `pass_timed` (pass/acq.rs): menu timeout, the shadow-loop hold on the DMM / GEN screen;
//!  4. `pass_measure` (pass/measure.rs): the measure tick (readout, counter, top-bar state);
//!  5. `pass_events` (pass/diag.rs): the FPGA events register once per pass;
//!  6. `pass_tasks` (pass/acq.rs): Trigger Center wait, Self-cal and autoset passes, storing a
//!     scanned capture phase, a pending reboot (`Pending::reboot_at`, set by console REBOOT in an
//!     earlier pass);
//!  7. `pass_usb_poll` (pass/usb_io.rs): `device.poll`, the CDC bytes of the pass;
//!  8. `console_dispatch` (console_cmd/mod.rs): CDC console lines, one match over the nested
//!     `console::Action` domain, one handler per domain;
//!  9. `pass_usb_service` (pass/usb_io.rs): USBTMC service with `scpi_sync` / `scpi_apply`
//!     (pass/scpi_link.rs) around each SCPI message, a CHn? query's screen read-out start (a host
//!     read-out aborts the shadow run);
//! 10. `pass_shadow` (pass/shadow.rs): the shadow run steps within the pass budget
//!     (`fpgamap::shadow`, glue shadow.rs), the span upload, the shadow loop's run count and next
//!     start; none while a page change's redraw runs (`Sweep::page_sweep`);
//! 11. `pass_usb_resume` (pass/usb_io.rs): the suspended screen read-out resumes, CDC transmit,
//!     mass storage commands;
//! 12. `pass_menu_act` (pass/keys.rs): mass storage commands, menu actions (save / recall settings,
//!     Self-cal, file saves);
//! 13. `pass_files` (pass/files.rs): the debounced settings saver, reference, screenshot and CSV
//!     save steps (settings_io.rs, files::refs, files::shot, files::csv);
//! 14. `pass_draw` (pass/screen.rs): the band sweep: requested screen bands drawn from the current
//!     state and uploaded (`Sweep::step`). The application state (`app::command::App`: user and
//!     acquisition setup, screen mode, last measurements, AUTO passes, Trigger Center wait, GEN
//!     screen state) is owned by `AcqState.app`; keys and SCPI both reach it through `App::apply`
//!     (crate `app`).
// FWHOST: `cargo test` builds this crate for the host (console_cmd/host_harness.rs runs `boot` and `main_pass`).
#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]
// the boot and driver paths main uses are not built in the host test

#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
mod acquire;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod adc;
mod cdc_tx;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        unused_variables,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
mod console_cmd;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod dma;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod dmm_link;
mod drive;
#[cfg_attr(
    test,
    expect(
        dead_code,
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod fault;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod fpga_bus;
mod fpga_reload;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod handover;
mod instrument;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod keypad;
#[cfg(test)]
mod msc_refused_tests;
#[cfg(test)]
mod msc_tests;
mod pass;
mod power;
mod readout;
mod settings_io;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod shadow;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod spi1_flash;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod stack_guard;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod status_page;
mod task;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod tmc;
mod uptime;
#[cfg_attr(
    test,
    expect(
        dead_code,
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
mod usb;
use console_cmd::console_dispatch;
use drivers::{clock, gpio, msc, nor, ports, spi_flash};
use files::{csv as csv_io, refs as ref_io, shot as shot_io};
use fpgamap::glass::display;
use pass::acq::{image_loaded_start, pass_tasks, pass_timed};
use pass::boot::{init_acq, init_decode, init_diag, init_files, init_power, init_ui, init_usb};
use pass::diag::pass_events;
use pass::files::pass_files;
use pass::image::{boot_ready_wait, image_features, load_image, lock_poll};
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use pass::keys::{pass_keys, pass_menu_act};
use pass::measure::pass_measure;
use pass::power::pass_power;
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use pass::screen::pass_draw;
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use pass::shadow::pass_shadow;
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use pass::state::{
    AcqState, Buffers, DiagState, FileState, Owners, Pending, PowerState, Time, UiState, UsbState,
    Work, take_owners,
};
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use pass::usb_io::{pass_usb_poll, pass_usb_resume, pass_usb_service};

#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use cortex_m_rt::entry;
#[cfg_attr(
    test,
    expect(
        unused_imports,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
use gd32f3::gd32f303 as pac;

use usb_device::prelude::*;

/// The FPGA bus of `Hw` behind the write gate of the loaded image (`fpgamap::image::Gated`): EXMC on the target; the host harness's FPGA double in the host test (FWHOST).
#[cfg(not(test))]
pub(crate) type Fpga = fpgamap::image::Gated<fpga_bus::FpgaBus>;
#[cfg(test)]
#[path = "../../testdata/drive.rs"]
mod test_drive;

#[cfg(test)]
pub(crate) type Fpga = fpgamap::image::Gated<console_cmd::host_harness::HostFpga>;

/// Drivers and the peripheral blocks the loop still names (moved out of the PAC peripherals after boot).
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) struct Hw {
    pub(crate) port_a: gpio::PortA,
    pub(crate) power_key: power::PowerKey,
    pub(crate) fpga: Fpga,
    pub(crate) dmm: dmm_link::DmmLink,
    pub(crate) battery: Result<adc::BatteryAdc, adc::AdcError>,
    pub(crate) uptime: uptime::Uptime,
    pub(crate) dma: dma::Dma,
    pub(crate) keys: keypad::Keypad,
    pub(crate) flash: Result<spi_flash::SpiFlash, spi_flash::FlashError>,
    pub(crate) spi1: spi1_flash::Spi1Flash,
    /// RCU_RSTSCK at reset (`UP?`)
    pub(crate) reset_flags: u32,
    pub(crate) rcu: ports::Rcu,
    pub(crate) gpiob: ports::PortB,
    pub(crate) gpioc: ports::PortC,
    pub(crate) gpiod: ports::PortD,
    pub(crate) gpioe: ports::PortE,
    pub(crate) clock: crate::clock::Clock,
}

/// The drivers and every owner: the main-loop schedule splits it into the disjoint borrows each pass takes
/// (`console_dispatch` and its handlers take explicit owners too: no function takes `State`).
pub(crate) struct State<'a> {
    pub(crate) hw: &'a mut Hw,
    pub(crate) acq: &'static mut AcqState,
    pub(crate) ui: &'static mut UiState,
    pub(crate) usb: &'static mut UsbState,
    pub(crate) files: &'static mut FileState,
    pub(crate) power: &'static mut PowerState,
    pub(crate) diag: &'static mut DiagState,
    pub(crate) pending: &'a mut Pending,
}

impl State<'_> {
    /// The drivers, the owners a key, menu, file or power step works on, and the two owners
    /// beside them.
    #[inline(always)] // part of main's loop body (main frame gate of the stack-frame check)
    pub(crate) fn split(&mut self) -> (&mut Hw, Work<'_>, &mut PowerState, &mut DiagState) {
        let work = Work {
            acq: self.acq,
            ui: self.ui,
            usb: self.usb,
            files: self.files,
            pending: self.pending,
        };
        (self.hw, work, self.power, self.diag)
    }
}

/// The OWON vendor id 0x5345 with the USB488 product id of the OWON debug apps: the host udev rule
/// for VID 5345 covers /dev/usbtmc0; not 5345:1234 (the original firmware, class 5: the kernel
/// binds usb_serial_simple to it).
const USB_VID_PID: UsbVidPid = UsbVidPid(0x5345, 0x1235);

/// Liveness counter for the SWD host scripts: +1 per main-loop pass. The host reads it over the
/// AP without halting; unchanged over 2 s (or S_LOCKUP) = stalled -> the host halts the core (FWDGT held, PA1 kept).
#[unsafe(no_mangle)]
// static: debugger-read: liveness counter read over SWD
pub static HEARTBEAT: AtomicU32 = AtomicU32::new(0);
#[cfg(not(test))]
#[entry]
fn main() -> ! {
    let dp = pac::Peripherals::take().unwrap();
    let mut cp = cortex_m::Peripherals::take().unwrap();

    // Reset cause (recovery): the RCU_RSTSCK flags are read once, before anything else, kept for `UP?` and cleared in
    // hardware (RSTFC) so that the next reset shows only its own cause.
    let reset_flags = dp.RCU.rstsck.read().bits();
    dp.RCU.rstsck.modify(|_, w| w.rstfc().set_bit());

    // Power-hold first: while PA1 is low the unit switches itself off.
    let mut port_a = gpio::PortA::take(dp.GPIOA, &dp.RCU);
    let clock = clock::Clock::new(dp.FWDGT);
    clock.kick();
    handover::quiesce_bootloader_state(&dp.RCU, &dp.DMA0, &dp.DMA1, &mut cp);
    stack_guard::enable(&mut cp.MPU);
    // Power switch key (PA0) timing uses the DWT cycle counter.
    clock.start_counter(&mut cp);
    let mut power_key = power::PowerKey::new();

    // USB needs the 120 MHz PLL (USBD clock = PLL / 2.5). On a clock error the stub keeps running on IRC8M
    // (power held, watchdog kicked) without USB; the screen stays dark and nothing is reported.
    // On IRC8M the key hold time stretches 15x (~25 s); acceptable for this fallback.
    if clock::setup_120mhz(&dp.RCU, &dp.PMU).is_err() {
        loop {
            HEARTBEAT.fetch_add(1, Ordering::Relaxed);
            clock.kick();
            if power_key.poll(&port_a, clock.now_cycles()) {
                port_a.release_power_hold();
            }
        }
    }

    // FPGA bus (EXMC) and battery ADC: read-only bring-up (phase 1); neither can block USB.
    // the ports (no register write here), lent to the boot drivers and kept by the loop
    let (gpiob, gpioc, gpiod, gpioe) = (
        ports::PortB::new(dp.GPIOB),
        ports::PortC::new(dp.GPIOC),
        ports::PortD::new(dp.GPIOD),
        ports::PortE::new(dp.GPIOE),
    );
    let fpga = Fpga::new(fpga_bus::FpgaBus::new(dp.EXMC, &dp.RCU, &gpiod, &gpioe, || {
        spi1_flash::release_pins(&gpiob);
    }));
    let dmm = dmm_link::DmmLink::new(dp.USART1);
    let battery = adc::BatteryAdc::new(dp.ADC0, &dp.RCU, &gpiob, &gpioc);
    let uptime = uptime::Uptime::new(clock.now_cycles());
    let dma = dma::Dma::new(dp.DMA0, &dp.RCU);
    let keys = keypad::Keypad::new(&dp.RCU, &gpioc, &gpioe, clock.now_cycles());

    // SPI0 flash (drive 1:). Without it the console still runs (no mass storage).
    let flash = spi_flash::SpiFlash::new(dp.SPI0, &dp.RCU, &mut port_a, clock);
    let spi1 = spi1_flash::Spi1Flash::new(dp.SPI1, &dp.RCU, clock);
    // the drivers and the peripheral blocks the loop still names
    let mut hw = Hw {
        port_a,
        power_key,
        fpga,
        dmm,
        battery,
        uptime,
        dma,
        keys,
        flash,
        spi1,
        reset_flags,
        rcu: ports::Rcu::new(dp.RCU),
        gpiob,
        gpioc,
        gpiod,
        gpioe,
        clock,
    };
    // the owner slots and the static buffers, taken once (the sector block: lent to the file opens, then the drive's)
    let (slots, bufs) = take_owners();
    usb::pull_up_init_disconnected(&hw.rcu, &hw.gpiob);
    // Real detach: hold D+ released 100 ms so the host sees a disconnect.
    usb::hold_detached(&mut Time::new(hw.clock, &hw.uptime).kick());
    let mut pending = Pending::default();
    // the saved settings are opened (created when absent) in `boot` while the pull-up is released: the host owns the
    // drive's metadata once it mounts it.
    let mut s = boot(&mut hw, slots, bufs, &mut pending);
    // Attach only now: the host's first descriptor read must find the main loop polling; attached before the
    // boot acquisition start (CAPPHASE scan) the reads went unanswered (-71) and the host gave up (swd_app_1104).
    // USB events from here on are captured in the USBD interrupt, the poll below reads them.
    // The guard of SYSTEM/TABLE.BIN against the PC's writes is armed before the host can write (`table_guard_session`).
    drive::table_guard_session(
        true,
        s.hw.flash.as_ref().ok(),
        &s.hw.port_a,
        &mut Time::new(s.hw.clock, &s.hw.uptime).kick(),
        &mut s.usb.disk,
    );
    usb::enable_interrupt();
    usb::pull_up_connect(&s.hw.gpiob);
    loop {
        main_pass(&mut s);
    }
}

/// The owners on the drivers `hw` (after the driver bring-up and the USB detach of `main`): the slots and the static
/// buffers handed to `boot::init_*`, the saved settings and SYSTEM/NREF.BIN opened on the drive, the FPGA image read
/// (caps, menus) and the first acquisition started; the main screen requested. FWHOST: the host harness
/// (console_cmd/host_harness.rs `Harness::boot`) boots through this function on its host doubles.
#[inline(always)] // main's boot code, inlined into main (main frame gate of the stack-frame check)
pub(crate) fn boot<'a>(
    hw: &'a mut Hw,
    slots: &'static mut Owners,
    bufs: Buffers,
    pending: &'a mut Pending,
) -> State<'a> {
    let Buffers { msc_block, usb: usb_bufs, frame, frame_back, shadow: shadow_mem } = bufs;
    let clock = hw.clock;
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let files = init_files(&mut slots.files);
    drive::recover(hw.flash.as_ref().ok(), &hw.port_a, &mut kick, msc_block); // a power cut inside a FAT / directory write
    kick();
    files.saver.open(
        &mut drive::Drive::boot(hw.flash.as_ref().ok(), &hw.port_a, &mut kick),
        msc_block,
        acquire::master_settings_crc(),
    );
    kick();
    // the reference waveform file SYSTEM/NREF.BIN (8.x-REF): same rules, same call site, same lent block
    files
        .ref_io
        .open(&mut drive::Drive::boot(hw.flash.as_ref().ok(), &hw.port_a, &mut kick), msc_block);
    kick();
    // the copy of the factory calibration (SYSTEM/CALIB.BIN), written when absent or damaged; the internal flash is only read
    files.calib.open(
        &mut drive::Drive::boot(hw.flash.as_ref().ok(), &hw.port_a, &mut kick),
        msc_block,
        acquire::calibration(),
    );
    kick();
    let usb = init_usb(&mut slots.usb, usb_bufs, msc_block);
    let ui = init_ui(&mut slots.ui, frame, frame_back);
    let acq = init_acq(
        &mut slots.acq,
        init_decode(&mut slots.decode),
        &files.saver,
        &mut files.ref_io,
        shadow_mem,
        clock,
    );
    let power = init_power(&mut slots.power);
    // BUNDLE power-on configured the one image at SPI1 offset 0; no switch here (bounded wait for 0x49 = 1 only)
    boot_ready_wait(&mut hw.fpga, &mut kick);
    load_image(&mut ui.image, &mut ui.redraw, &mut hw.fpga); // image state once per image load
    image_features(acq);
    // the update file of this app (1:/REOWON.UPP): its FPGA part is written and the file deleted,
    // one attempt per start
    drop(kick);
    let updated = pass::fpga_update::finish(hw, ui, &mut usb.disk);
    // 8.x-REF no REF shown (an MCU reset keeps a running image's layer); power-up configuration: generator output on
    // (acquire::start keeps the gen as set) -> off.
    // first trace at power-up on the interface v3 image (no write on any other image; console ACQ restarts it).
    image_loaded_start(acq, &mut files.ref_io, &mut hw.fpga, true); // acq_setup was None
    // Boot: draw the main screen + palette + backlight from the loaded settings once (before: only on the first key/menu
    // event, so the boot overlay stayed up and the backlight unset until then).
    ui.redraw.request();
    hw.uptime.update(clock.now_cycles()); // the note's time counts from here
    pass::selfcal::boot_notes(ui, acq, files, hw.uptime.ms32());
    pass::fpga_update::report(updated, hw, ui, power);
    let diag = init_diag(&mut slots.diag, &files.saver, clock);
    State { hw, acq, ui, usb, files, power, diag, pending }
}

/// One main-loop pass: the schedule of the module doc (the order must stay). Each pass takes `Work` or the owners it
/// uses (disjoint borrows of `s`'s fields); `pending` carries the cross-pass hand-offs (state.rs
/// `Pending`). FWHOST: the host harness (console_cmd/host_harness.rs `Harness::pass`) runs this function; a pass marked
/// `host: no double` is not built there (its driver has no host double; the harness writes the console bytes into
/// `UsbState::buffer` and reads the CDC queue in place of the USB passes).
#[inline(always)] // main's loop body, inlined into main (main frame gate of the stack-frame check)
pub(crate) fn main_pass(s: &mut State) {
    let (hw, mut work, power, diag) = s.split();
    let w = &mut work;
    // LOOP STAGES?: one cycle-counter read per stage boundary, each stage's span summed per stage
    // (app::diag::StageStats); a stage built out of the host harness keeps 0
    let mut lap = hw.clock.now_cycles();
    macro_rules! lap {
        ($stage:ident) => {
            diag.stages.lap(app::diag::Stage::$stage, &mut lap, hw.clock.now_cycles())
        };
    }
    let t = pass_power(hw, w, power, diag);
    // before the passes that use the FPGA
    if t.ms.wrapping_sub(w.ui.lock_polled_ms) >= fpgamap::lock::POLL_MS {
        lock_poll(hw, w.acq, w.ui, w.files, power, w.pending, t.ms);
    }
    lap!(Power);
    #[cfg(not(test))] // host: no double (keypad scan, DMM USART)
    {
        pass_keys(hw, w, power.battery_force, t);
        lap!(Keys);
    }
    pass_timed(&mut hw.fpga, w.acq, w.ui, &mut w.files.ref_io, t.ms);
    lap!(Timed);
    pass_measure(&mut hw.fpga, w.acq, w.ui, t.ms);
    lap!(Measure);
    pass_events(&mut hw.fpga, w.ui, diag);
    lap!(Events);
    pass_tasks(hw, w, t);
    lap!(Tasks);
    #[cfg(not(test))] // host: no double (USB device)
    {
        pass_usb_poll(w.usb);
        lap!(UsbPoll);
    }
    console_dispatch(hw, w.acq, w.ui, w.usb, w.files, power, diag, w.pending, t);
    lap!(Console);
    #[cfg(not(test))] // host: no double (USB device)
    {
        pass_usb_service(&mut hw.fpga, w.acq, w.ui, w.usb, w.files, t.ms);
        lap!(UsbService);
    }
    // a page change's redraw has the pass (no shadow steps) unless a screenshot holds the sweep (pass_draw)
    #[cfg(not(test))] // host: no double (DMA)
    {
        let page_sweep = w.ui.sweep.page_sweep() && !w.files.shot.active();
        pass_shadow(hw, w.acq, diag, t.ms, page_sweep);
        lap!(Shadow);
    }
    #[cfg(not(test))] // host: no double (USB device)
    {
        pass_usb_resume(hw, w, t.ms);
        lap!(UsbResume);
    }
    #[cfg(not(test))] // host: no double (DMA)
    {
        pass_menu_act(hw, w, power, t.ms);
        lap!(MenuAct);
    }
    pass_files(hw, w, t.ms);
    lap!(Files);
    #[cfg(not(test))] // host: no double (LCD band upload over DMA)
    {
        pass_draw(hw, w, power, diag);
        lap!(Draw);
    }
}
