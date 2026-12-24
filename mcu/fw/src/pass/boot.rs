//! Boot-time installation of the main-loop owners: each `init_*` fn writes its owner slot (from
//! `take_owners()`) field by field (`install!`), so no owner-sized temporary lands in `main`'s
//! frame (the bottom frame, limit 2048 B, stack-frame budget check). Called once by `main` in boot
//! order; the owners are pure state here, every hardware step stays in `main`.
use crate::pass::screen::{SWEEP_CYCLES_PER_US, Sweep};
use crate::pass::state::{
    About, AcqState, CDC_STORE, DiagState, FileState, PowerState, ShadowTuning, UiState, UsbBufs,
    UsbState,
};
use crate::{
    USB_VID_PID, acquire, csv_io, display, instrument, msc, pass::power::POWER_POLL_MS, ref_io,
    settings_io, shadow, shot_io, spi_flash, tmc, usb,
};
use console::Console;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use usb_device::prelude::{StringDescriptors, UsbDeviceBuilder};
use usbd_serial::SerialPort;
use usbd_storage::subclass::scsi::Scsi;

/// Writes the owner slot `$slot` (a `&'static mut MaybeUninit<$ty>` out of `take_owners()`) field
/// by field, each value built straight into its slot, and yields `&'static mut $ty`. Optional
/// `placed: [field: constructor, ..]`: these fields are written first, in place, each by its
/// constructor (`place`); a big field value built in the caller's frame would cost its size there.
/// The never-called closure destructures `$ty` without `..`, placed fields too: a field left out
/// does not compile.
/// A `#[cfg(..)]` of a field stands before it here too.
/// SAFETY (caller): the slot is the unique `&mut` that `take_owners()` hands out once, so it is installed once, and
/// nothing reads it before this write.
macro_rules! install {
    ($slot:expr, $ty:ident { placed: [$($placed:ident: $constructor:expr),*], $($(#[$cfg:meta])* $field:ident: $value:expr),* $(,)? }) => {{
        let owner: *mut $ty = $slot.as_mut_ptr();
        $( place(addr_of_mut!((*owner).$placed), $constructor); )*
        $( $(#[$cfg])* { addr_of_mut!((*owner).$field).write($value); } )*
        let _all_fields = |v: $ty| { let $ty { $($placed: _,)* $($(#[$cfg])* $field: _),* } = v; };
        &mut *owner
    }};
    ($slot:expr, $ty:ident { $($(#[$cfg:meta])* $field:ident: $value:expr),* $(,)? }) => {
        install!($slot, $ty { placed: [], $($(#[$cfg])* $field: $value),* })
    };
}

/// Has `constructor` write the field `dst` of an owner slot in place. The `&mut T` it returns is
/// the proof of the write: safe code gets it for the slot only from `MaybeUninit::write`, and its
/// lifetime, open to the constructor, rejects any other `T` that is not `'static`. A constructor
/// that leaves the slot unwritten does not compile. It is `#[inline(never)]`: the value lives in
/// its frame, not in the caller's.
///
/// # Safety
/// `dst` is valid for writes and aligned, and nothing else refers to it during the call.
unsafe fn place<T>(
    dst: *mut T,
    constructor: impl for<'a> FnOnce(&'a mut MaybeUninit<T>) -> &'a mut T,
) {
    // SAFETY: the caller's condition; `MaybeUninit<T>` has the layout of `T` and needs no initialised value.
    constructor(unsafe { &mut *dst.cast::<MaybeUninit<T>>() });
}

/// File owner: settings saver, reference waveform file, image and CSV saves (opened by `main` afterwards).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
pub(crate) fn init_files(slot: &'static mut MaybeUninit<FileState>) -> &'static mut FileState {
    // SAFETY: see install!
    unsafe {
        install!(
            slot,
            FileState {
                saver: settings_io::Saver::new(),
                ref_io: ref_io::RefIo::new(),
                calib: files::calib::CalibIo::new(),
                // Save -> File -> Image.
                shot: shot_io::ShotIo::new(),
                // Save -> File -> Wave csv.
                csv: csv_io::CsvIo::new(),
                decode_csv: files::decode_csv::DecodeCsvIo::new(),
                bode_csv: files::bode_csv::BodeCsvIo::new(),
                fft_csv: files::fft_csv::FftCsvIo::new(),
                log: files::logger::Logger::new(),
                arb: files::arb::ArbLoad::new(),
                shot_from_key: false,
                power_off_ms: None,
            }
        )
    }
}

/// The USBTMC state, written in place into its .bss static (its own frame: no 1.6 KB temp in `init_usb`'s).
#[inline(never)]
fn init_tmc_state(slot: &'static mut MaybeUninit<tmc::State>) -> &'static mut tmc::State {
    slot.write(tmc::State::new())
}

/// The held-record decode job, written in place into its slot of the owners (its own frame: `DecodeJob` is up to 900 B).
#[inline(never)]
pub(crate) fn init_decode(
    slot: &'static mut MaybeUninit<fpgamap::decode_job::DecodeJob>,
) -> &'static mut fpgamap::decode_job::DecodeJob {
    slot.write(fpgamap::decode_job::DecodeJob::new())
}

/// USB owner: the bus allocator, then the classes in interface order, the device, the drive, the console and SCPI.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
pub(crate) fn init_usb(
    slot: &'static mut MaybeUninit<UsbState>,
    bufs: UsbBufs,
    msc_block: &'static mut [u8; spi_flash::SECTOR_SIZE],
) -> &'static mut UsbState {
    let UsbBufs { bus, transport: transport_buffer, tmc_state, cdc_tx } = bufs;
    let tmc_state = init_tmc_state(tmc_state);
    let usb_bus: &'static _ = bus.write(usbd::UsbBus::new(&usb::USBD));
    // SAFETY: see install!
    unsafe {
        install!(
            slot,
            UsbState {
                toggles: usbd::ToggleReset::new(&usb::USBD),
                // USBTMC first = interface 0: Linux usbtmc sends GET_CAPABILITIES / INITIATE_CLEAR / CHECK_CLEAR_STATUS
                // with wIndex 0 whatever the interface number (Linux usbtmc.c). Allocation order = interface and endpoint
                // numbers.
                usbtmc: tmc::TmcClass::new(usb_bus, tmc_state),
                serial: SerialPort::new_with_store(usb_bus, [0; CDC_STORE], [0; CDC_STORE]),
                scsi: Scsi::new(usb_bus, 64, 0, transport_buffer as &'static mut [u8]).unwrap(),
                device: UsbDeviceBuilder::new(usb_bus, USB_VID_PID)
                    .composite_with_iads()
                    .strings(&[StringDescriptors::default()
                        .manufacturer("Re:OWON")
                        .product("HDS307S")
                        .serial_number(instrument::SERIAL)])
                    .unwrap()
                    .build(),
                disk: msc::Disk::new(msc_block),
                console: Console::new(),
                scpi: scpi::ScpiSession::new(instrument::engine()),
                instrument: instrument::new(),
                buffer: [0u8; 64],
                // CDC bytes not fed yet (the console's own suspended SCPI line stops the feed; the rest waits in
                // `buffer`). A USBTMC message suspended on a screen read does not stop it: console KEY lines land as key
                // presses do; a console SCPI line then
                // is refused (one SCPI client).
                cdc_pos: 0,
                cdc_len: 0,
                // the suspended message is the CDC console's (resumed in the pass)
                screen_wait: fpgamap::start::ScreenWait::new(),
                cdc_tx: cdc_tx,
                // host block-write count seen last pass and the ms it last changed.
                host_writes: 0,
                host_write_ms: None,
            }
        )
    }
}

/// Writes the empty readout caches into `slot` (a field of the UI owner): the Stats and the value
/// array (~0.8 KB, 15 measure kinds) are copied from the constant, not built in `init_ui`'s frame
/// (the frame limit of the stack-frame budget check).
#[inline(never)]
fn new_readout(
    slot: &mut MaybeUninit<app::readout_view::ReadoutShown>,
) -> &mut app::readout_view::ReadoutShown {
    slot.write(app::readout_view::ReadoutShown::NEW)
}

/// Screen and key owner: the menu (closed), cursors, timers, the band sweep.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // at crate opt-level z this frame exceeds 1024 B
pub(crate) fn init_ui(
    slot: &'static mut MaybeUninit<UiState>,
    frame: &'static mut ui::Frame,
    frame_back: &'static mut ui::Frame,
) -> &'static mut UiState {
    // Both band buffers time their Frame::text calls on the DWT cycle counter (LOOP SWEEP? text)
    frame.set_text_clock(cortex_m::peripheral::DWT::cycle_count);
    frame_back.set_text_clock(cortex_m::peripheral::DWT::cycle_count);
    // SAFETY: see install!
    unsafe {
        let ui = install!(
            slot,
            UiState {
                placed: [readout: new_readout],
                key_events: app::keyrep::Repeater::new(),
                menu: ui::menu::Menu::new(),
                act: None,
                cursors: ui::cursor::Cursors::default(),
                frame: frame,
                // timers: backlight time, auto shutdown (due = power-off at the next pass top, the key path).
                timers: app::timers::Timers::new(0),
                // held state of the sweep being drawn, read once at its start (draw_screen does no bus read),
                // so all bands of one sweep and the SHOT? compare re-render agree with what was uploaded.
                held_drawn: false,
                pass_sw_us: 0,
                // the progress bar of Self-cal / file saves (hidden by the first pass).
                progress_bar: display::ProgressBar::new(),
                sweep: Sweep::new(frame_back, SWEEP_CYCLES_PER_US),
                dmm_ui: dmm::Session::new(),
                about: About { open: false, image: fpgamap::image::Loaded::NONE },
                lamp: crate::pass::timers::Lamp::Lit,
                remote_use: false,
                sleeptest: app::sleeptest::SleepTest::new(),
                redraw: ui::sweep::Redraw::default(),
                gen_preview: ui::gen_screen::PreviewCache::EMPTY,
                console_hold: app::keyrep::ConsoleHold::new(),
                image: fpgamap::image::Loaded::NONE,
                lock_watch: fpgamap::lock::LockWatch::new(),
                lock_polled_ms: 0,
                note: ui::note::Note::new(),
            }
        );
        ui
    }
}

/// The user's choices from the saved settings (loaded or default): option values clamped to the menu ranges, Reference >
/// Display = runtime (8.x-REF Off at boot, not the saved value), the chosen measures.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn loaded_settings(
    saver: &settings_io::Saver,
    ref_io: &mut ref_io::RefIo,
) -> ui::menu::UserSettings {
    let mut u = ui::menu::UserSettings::new();
    app::command::load_settings(&mut u, &saver.saved.current, |u| ref_io.sync_menu(u));
    u
}

/// Writes the App (saved setup, loaded choices) into `slot`; the settings value and the App
/// temporary live in this frame, not in `init_acq`'s (the frame limit of the stack-frame budget
/// check).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn new_app<'a>(
    slot: &'a mut MaybeUninit<app::command::App>,
    saver: &settings_io::Saver,
    ref_io: &mut ref_io::RefIo,
) -> &'a mut app::command::App {
    let settings = loaded_settings(saver, ref_io);
    slot.write(app::command::App::new(saver.saved.current.setup, settings))
}

/// Applies the menu choices to the App's setup (menu_apply); the choices record lives in this frame, not in `init_acq`'s.
#[inline(never)]
fn apply_menu(acq: &mut AcqState) {
    acq.app.menu_apply(&acq.shadow, acq.acquire.engine.trig_means());
}

/// Acquisition owner: the user's choices and setup (loaded or default; the Setup's menu fields derived from the
/// choices, App::new), the stored self-cal correction, generator trim and capture phase; no acquisition started yet.
#[inline(never)]
pub(crate) fn init_acq(
    slot: &'static mut MaybeUninit<AcqState>,
    decode: &'static mut fpgamap::decode_job::DecodeJob,
    saver: &settings_io::Saver,
    ref_io: &mut ref_io::RefIo,
    shadow_mem: shadow::Mem,
    clock: crate::clock::Clock,
) -> &'static mut AcqState {
    // SAFETY: see install!.
    unsafe {
        let acq = install!(
            slot,
            AcqState {
                // the user's setup (loaded or default); every acquisition start uses it, the saver records it.
                placed: [app: |app| new_app(app, saver, ref_io)],
                meas_at: 0,
                meas_seq: None,
                acquire: acquire::Acquire::new(clock),
                shadow: shadow::new(shadow_mem, clock),
                decode: decode,
                // on by default: the loop's take of the newest record is the measurement path (interface v3 has no FPGA
                // measure engine); console SHADOW LOOP 0 switches it off (no measurements then)
                shadow_loop: app::shadow_loop::LoopRunner::new(
                    fpgamap::shadow_args::ShadowLoop::On(None),
                    0
                ),
                // The shadow loop starts no run on the DMM / GEN screen (a Self-cal lifts it)
                loop_hold: app::loophold::LoopHold::new(),
                #[cfg(feature = "debug-cmds")]
                defer_spread_us: ShadowTuning::DEFAULT.defer_spread_us,
                #[cfg(feature = "debug-cmds")]
                shadow_defer: ShadowTuning::DEFAULT.defer_mode,
                #[cfg(feature = "debug-cmds")]
                compute_chain: ShadowTuning::DEFAULT.compute_chain,
                loop_fft_take_on: false,
            }
        );
        // the stored self-cal correction applies to every start (before the first one in main).
        acq.acquire.set_correction(&saver.saved.selfcal.unwrap_or(fpgamap::selfcal::ZERO));
        acq.acquire.load_gen_trim(saver.saved.gen_zero.unwrap_or(0)); // before the first gen write
        // the first start() checks the stored phase of its image instead of scanning
        acq.acquire.set_stored_phase(saver.saved.phase);
        // the generator opens with the saved shape, frequency, levels and load (output off, modulation Off as before)
        if let Some(g) = &saver.saved.gen {
            acq.app.restore_gen(g);
        }
        // the menu the user sees wins over a setup saved before the menu drove it (seen: Normal shown 'Auto'), and the
        // horizontal position / trigger level are clamped to the choices' record (put_choices + clamp_ranges, as before)
        apply_menu(acq);
        acq
    }
}

/// Power owner: first battery poll in the first pass, no low-battery or auto power-off pending.
#[inline(never)]
pub(crate) fn init_power(slot: &'static mut MaybeUninit<PowerState>) -> &'static mut PowerState {
    // SAFETY: see install!
    unsafe {
        install!(
            slot,
            PowerState {
                input: ui::main_screen::PowerInput::default(),
                power_polled_ms: 0u32.wrapping_sub(POWER_POLL_MS), // first poll in the first pass
                // 8.x-LOWBAT: cutoff decision, console-forced reading (unit row), power-off time after the note.
                low_battery: app::low_battery::LowBattery::new(),
                battery_force: None,
                low_battery_off_at: None,
                auto_off_due: false,
                // recovery no power key / auto power-off between the first S1E of slot A and the matching S1CRC?
                slot_a_window: app::flashwin::SlotAWindow::new(),
            }
        )
    }
}

/// Diagnostics owner, installed last: the first pass time counts from here; the boot's saves are not loop saves.
#[inline(never)]
pub(crate) fn init_diag(
    slot: &'static mut MaybeUninit<DiagState>,
    saver: &settings_io::Saver,
    clock: crate::clock::Clock,
) -> &'static mut DiagState {
    // SAFETY: see install!
    unsafe {
        install!(
            slot,
            DiagState {
                // pass times of this loop (LOOP?); a pass with save (settings or file), self-cal, SPI1 erase/write or FPGA
                // reload = exempt
                loop_stat: app::diag::LoopStat::new(),
                loop_prev: clock.now_cycles(),
                // slowest-pass source: shadow.poll time per pass; slowest poll + its step tag; shadow share of the
                // slowest pass
                pass_sh_us: 0,
                step_costs: app::shadow_loop::StepCosts::new(),
                // per step tag (tags 0..=19, Compute n = 10 + n, 18 deferred compute, 19 span upload) since LOOP CLEAR:
                // slowest step (LOOP STEPS?), passes (LOOP NS?: where a shadow run's wall time goes), summed time (LOOP
                // SUMS?, us); the slowest step overall + its tag (LOOP?)
                steps: app::diag::StepStats::new(),
                // per main_pass stage since LOOP CLEAR: cycles + calls (LOOP STAGES?)
                stages: app::diag::StageStats::new(),
                max_pass_sh_us: 0,
                max_pass_sw_us: 0,
                max_sw_us: 0,
                defer_run_us: 0,
                loop_saves: (saver.writes, saver.errors),
                loop_cal: false,
                events: fpgamap::events::EventCounts::new(),
            }
        )
    }
}
