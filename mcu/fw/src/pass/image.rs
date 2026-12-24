//! FPGA image state, boot wait, lost PLL lock, About page.
use crate::pass::acq::image_loaded_start;
use crate::pass::notes::note_show;
use crate::pass::screen::{BandHw, show_busy_page};
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::shadow::{scan_gate_now, scan_preempt};
use crate::pass::state::{About, AcqState, FileState, Pending, PowerState, Time, UiState};
use crate::{Hw, acquire, clock, fpga_reload, instrument};
use app::scangate::ScanEntry;
use fpgamap::image::{Reloaded, Target};
use fpgamap::lock::{LockAction, read_lock_lost};
use ui::update_page::Page;

/// What follows the reload sequence: the image that answers is read, which sets the write gate of
/// the bus, and the
/// state that lives in the FPGA is written again. On an image that is not this fw's the bus drops
/// every write but those of
/// the image message (`fpgamap::image::Gated`), so nothing here and no job that was running needs
/// its own check.
#[inline(never)]
pub(crate) fn after_reload(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    reloaded: fpgamap::image::Reloaded,
) -> acquire::Outcome {
    let ms = hw.uptime.ms() as u32;
    let Hw { fpga, dmm, .. } = &mut *hw;
    let fresh = reloaded == fpgamap::image::Reloaded::Loaded;
    if fresh {
        load_image(&mut ui.image, &mut ui.redraw, fpga); // image state once per image load
        image_features(acq);
        // fresh REF layer, generator off (a fresh configuration = output on): image_loaded_start
        // below
        // new configuration: power-up phase; the stored phase after its check
        acq.acquire.engine.forget_phase();
        // the chip lost its power with the image: an open DMM starts again with the function and
        // range it had (the
        // image is not this fw's: the gate drops the power write, the DMM stays as it is)
        let restart = if dmm.is_open() && acquire::scope_image(fpga) {
            ui.dmm_ui.restart_after_reload()
        } else {
            None
        };
        dmm.image_loaded(fpga, restart, ms);
        // a running arbitrary-wave file load ends like an abort (the table restarts with the image)
        crate::pass::files::arb_reload_end(fpga, acq, ui, files, ms);
    } else if reloaded == fpgamap::image::Reloaded::Dead {
        // missing (no image answers until a power cycle)
        load_image(&mut ui.image, &mut ui.redraw, fpga);
    }
    // Every register may be at its power-up value: palette + overlay, then the acquisition (the
    // same image after NoTrigger restarts as it was; nothing starts on a dead FPGA). The progress
    // bar of a running file save is written again on the next pass.
    ui.redraw.request();
    ui.progress_bar = crate::display::ProgressBar::new();
    announce_phase_choice(hw, acq, ui);
    image_loaded_start(acq, &mut files.ref_io, &mut hw.fpga, fresh)
}

/// Before a start with a pending phase choice: the page that says why the scope stands still. No
/// start chooses a phase on an image that is not this fw's.
#[inline(never)]
pub(crate) fn announce_phase_choice(hw: &mut Hw, acq: &AcqState, ui: &mut UiState) {
    if ui.image.is_match() && acq.acquire.engine.choice_pending() {
        let io = BandHw { fpga: &mut hw.fpga, dma: &mut hw.dma, clock: hw.clock };
        show_busy_page(ui, io, Page::CapturePhase);
    }
}

/// The one reload of the running app: ends what runs on the loaded image, loads the image of
/// `target` through its trigger
/// (offset 0, or slot B), then `after_reload`. The caller asked `scan_gate_now` first and marks
/// the pass exempt. At most
/// fpgamap::image::RETURN_MS, with a watchdog kick every millisecond.
#[inline(never)]
pub(crate) fn reload_image(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    target: fpgamap::image::Target,
) -> (fpgamap::image::Reloaded, acquire::Outcome) {
    // the shadow run ends before acq_setup is replaced by the restart below (its restore needs
    // the setup and the old image)
    scan_preempt(&mut hw.fpga, &mut acq.shadow, &mut acq.shadow_loop);
    // The loaded image is unknown until Loaded + a started acquisition: no measure-window access.
    // before the restart
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    // a sleep-current test ends on the image it runs on (its row goes back to 0, "ABORTED")
    if ui.sleeptest.active() {
        crate::pass::timers::sleeptest_pass(ui, hw.uptime.ms() as u32, &mut hw.fpga, true);
    }
    // the last measure results and a running autoset go with the image (after_reload)
    let reloaded = fpga_reload::reload(
        &mut hw.fpga,
        &hw.gpiob,
        &mut hw.dma,
        target,
        &mut Time::new(hw.clock, &hw.uptime).kick(),
    );
    let outcome = after_reload(hw, acq, ui, files, reloaded);
    (reloaded, outcome)
}

/// Restore the normal FPGA write timing (SNWTCFG0_WRITE); returns the read-back. For paths that
/// only restore
/// (flash / image load: the loaded image is unknown; `DSET 0`).
pub(crate) fn restore_normal(bus: &mut impl fpgamap::Bus, dma: &mut crate::dma::Dma) -> (u32, u32) {
    crate::console_cmd::dset::hold(bus, dma, crate::console_cmd::dset::WRITE_DSET_NORMAL)
}

/// BUNDLE (re)read the image just loaded (boot, RELOAD) with the one reader, `fpgamap::image::Loaded::read`
/// (0x49, id, map_rev, build, and the image kind only on this fw's image), kept in `UiState::image` for the panel. The same read opens or closes the write gate of the bus (`fpgamap::image::Gated::load`).
// Cold (boot / RELOAD): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn load_image(
    image: &mut fpgamap::image::Loaded,
    redraw: &mut ui::sweep::Redraw,
    fpga: &mut crate::Fpga,
) {
    *image = fpga.load();
    redraw.request(); // the panel follows the state
}

/// BUNDLE the "FPGA image mismatch / missing" panel of the last image load; None = the app's image (no panel).
// Cold (screen draw): own section.
#[inline(never)]
pub(crate) fn image_note(image: &fpgamap::image::Loaded) -> Option<ui::fpga_image::ImageNote> {
    let missing = match image.state() {
        fpgamap::image::ImageState::Match => return None,
        fpgamap::image::ImageState::Mismatch => false,
        fpgamap::image::ImageState::Missing => true,
    };
    let (id, map_rev) = image.id_rev();
    Some(ui::fpga_image::ImageNote {
        missing,
        ready: image.ready_word(),
        id,
        map_rev,
        expect: fpgamap::image::EXPECTED,
        kind: image.kind(),
    })
}

/// The panel over the page (`ui::screen::Screen::overlay`): the About page beats the image panel.
#[inline(never)] // every pass; one body for every `screen_view!`
pub(crate) fn pass_overlay(
    about: &About,
    image: &fpgamap::image::Loaded,
    menu: &ui::menu::Menu,
) -> ui::screen::Overlay<'static> {
    ui::screen::overlay_kind(about.open, || image_note(image))
        .overlay(|| about_input(about, menu.on_ms()))
}

/// The panel of `pass_overlay` as the `SETUP2?` code: 0 none, 1 About, 2 image mismatch.
// Cold (console): own section.
#[inline(never)]
pub(crate) fn overlay_code(about: &About, image: &fpgamap::image::Loaded) -> u8 {
    ui::screen::overlay_kind(about.open, || image_note(image)).code()
}

/// Bound of the boot wait for 0x49 = 1 (the power-on configuration of the image at SPI1 offset 0).
/// HYPOTHESIS: the configuration finishes well within it; the measured delay of 0x49 = 1 after
/// power-on would prove it. No answer = the "missing" state.
pub(crate) const BOOT_READY_MS: u32 = 1500;

/// BUNDLE power-on configures the one image at SPI1 offset 0; the app performs no switch. It only
/// waits (bounded) for 0x49 = 1 while that configuration may still run.
// Cold (boot only): own section, kept out of the fast-flash hot patterns (fw memory.x).
#[inline(never)]
pub(crate) fn boot_ready_wait(fpga: &mut impl fpgamap::Bus, kick: &mut dyn FnMut()) {
    let mut waited_ms = 0;
    while !fpgamap::image::read_ready(fpga) && waited_ms < BOOT_READY_MS {
        cortex_m::asm::delay(clock::CYCLES_PER_MS);
        kick();
        waited_ms += 1;
    }
}

/// A PLL of the FPGA lost its lock (0x4A; rule: fpgamap::lock): the image is loaded once more and every setting written
/// again, as by the console RELOAD; a further loss only shows the note. main_pass calls it every lock::POLL_MS. The reload
/// waits for a file save, and while slot A is being written: its image is not complete then.
// Cold (2 polls per second): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn lock_poll(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    power: &mut PowerState,
    pending: &mut Pending,
    ms: u32,
) {
    ui.lock_polled_ms = ms;
    let lost = ui.image.is_match() && read_lock_lost(&mut hw.fpga);
    let may_reload = lost
        && !power.slot_a_window.incomplete()
        && scan_gate_now(ScanEntry::Reload, acq, &mut hw.fpga).is_none();
    match ui.lock_watch.step(lost, may_reload) {
        LockAction::Nothing => {}
        LockAction::Reload => {
            pending.loop_exempt = true;
            let generator_on = acq.app.gen_settings().on;
            let (reloaded, _) = reload_image(hw, acq, ui, files, Target::A);
            // no reload: the next poll reports; no image: the image panel
            if reloaded == Reloaded::Loaded {
                note_show(&mut ui.note, |n| n.fpga_restarted(ms, generator_on));
            }
        }
        LockAction::Report => note_show(&mut ui.note, |n| n.fpga_clock_fault(ms)),
    }
}

/// What a loaded image starts: the modulation rows are at their power-up value (the next pass syncs them).
// Cold (image load): own section.
#[inline(never)]
pub(crate) fn image_features(acq: &mut crate::pass::state::AcqState) {
    acq.acquire.fw.modrun.image_loaded();
}

/// About page: open it; the FPGA rows are read now (0xBE image ID; interface v3: map_rev 0x04, build 0x06).
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn about_open(
    fpga: &mut impl fpgamap::Bus,
    about: &mut About,
    redraw: &mut ui::sweep::Redraw,
) {
    *about = About { open: true, image: fpgamap::image::Loaded::read(fpga) };
    redraw.request();
}

/// About page: close it (any key but Shot, `app::key_route::route_of`; the key does nothing else).
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn about_close(about: &mut About, redraw: &mut ui::sweep::Redraw) {
    about.open = false;
    redraw.request();
}

/// About page values: read at its opening, with the current turned-on time (ui::screen::Overlay::About).
// Cold (page open only): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn about_input(about: &About, on_ms: u64) -> ui::about::About<'static> {
    let image = &about.image;
    ui::about::About {
        model: "HDS307S",
        serial: instrument::SERIAL,
        firmware: console::VERSION,
        image_id: image.id(),
        v3: image.v3(),
        on_ms,
    }
}
