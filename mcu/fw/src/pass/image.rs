//! FPGA image state, boot wait, lost PLL lock, About page.
use crate::pass::acq::image_loaded_start;
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::state::{About, AcqState, FileState, Pending, Time, UiState};
use crate::pass::take_run::{scan_gate_now, scan_preempt};
use crate::{Hw, acquire, clock, fpga_reload, instrument};
use app::scangate::ScanEntry;
use fpgamap::adc_side::AdcSide;
use fpgamap::image::{Reloaded, Target};
use fpgamap::lock::{LockAction, read_lock_lost};
use ui::note::Message;

pub(crate) mod cold;
pub(crate) use cold::{reload_image, send_display_setup, start_image};

mod hot;
pub(crate) use hot::{about_input, image_note};

/// (Re)read the image just loaded (boot, RELOAD) with the one reader,
/// `fpgamap::image::Loaded::read` (0x49, id, map_rev, build, and the image kind only on this fw's
/// image), kept in `UiState::image` for the panel. The same read opens or closes the write gate of
/// the bus (`fpgamap::image::Gated::load`).
pub(crate) fn load_image(
    image: &mut fpgamap::image::Loaded,
    redraw: &mut ui::sweep::Redraw,
    fpga: &mut crate::Fpga,
) {
    *image = fpga.load();
    redraw.request(); // the panel follows the state
}

/// The panel over the page (`ui::screen::Screen::overlay`): the About page beats the image panel.
#[inline(never)] // every pass; one body for every `screen_view!`
pub(crate) fn pass_overlay(
    about: &About,
    image: &fpgamap::image::Loaded,
    menu: &ui::menu::Menu,
) -> ui::screen::Overlay<ui::about::About<'static>> {
    ui::screen::overlay_choice(about.open, || image_note(image))
        .map(|()| about_input(about, menu.on_ms()))
}

/// The panel of `pass_overlay` as the `SETUP2?` code: 0 none, 1 About, 2 image mismatch.
pub(crate) fn overlay_code(about: &About, image: &fpgamap::image::Loaded) -> u8 {
    ui::screen::overlay_choice(about.open, || image_note(image)).code()
}

/// Bound of the boot wait for 0x49 = 1 (the power-on configuration of the image at SPI1 offset 0).
/// HYPOTHESIS: the configuration finishes well within it; the measured delay of 0x49 = 1 after
/// power-on would prove it. No answer = the "missing" state.
pub(crate) const BOOT_READY_MS: u32 = 1500;

/// Power-on configures the image at SPI1 offset 0: a bounded wait for 0x49 = 1 while that may still
/// run. What the app then does about the image: `start_image`.
#[inline(never)]
fn boot_ready_wait(fpga: &mut impl fpgamap::Bus, kick: &mut dyn FnMut()) {
    let mut waited_ms = 0;
    while !fpgamap::image::read_ready(fpga) && waited_ms < BOOT_READY_MS {
        cortex_m::asm::delay(clock::CYCLES_PER_MS);
        kick();
        waited_ms += 1;
    }
}

/// A PLL of the FPGA lost its lock (0x4A; rule: fpgamap::lock): the image is loaded once more and
/// every setting written again, as by the console RELOAD; a further loss only shows the note.
/// The reload waits for a file save. main_pass calls it every lock::POLL_MS, and at once when the
/// ADC began or ceased to send samples (`adc_changed`).
#[inline(never)]
pub(crate) fn lock_poll(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    pending: &mut Pending,
    adc_changed: bool,
    ms: u32,
) {
    if adc_changed {
        cold::adc_changed(hw, acq, ui, files, ms);
    }
    ui.lock_polled_ms = ms;
    let lost = ui.image.is_match() && read_lock_lost(&mut hw.fpga);
    let may_reload = lost && scan_gate_now(ScanEntry::Reload, acq, &mut hw.fpga).is_none();
    match ui.lock_watch.step(lost, may_reload) {
        LockAction::Nothing => {}
        LockAction::Reload => {
            pending.loop_exempt = true;
            let generator_on = acq.app.gen_settings().on;
            let reload = reload_image(hw, acq, ui, files, Target::A);
            // no reload: the next poll reports; no image: the image panel
            if let Ok((Reloaded::Loaded, _)) = reload {
                ui.note.show(ms, Message::FpgaRestarted { generator_was_on: generator_on });
            }
        }
        LockAction::Report => _ = ui.note.show(ms, Message::FpgaClockFault),
    }
}

/// What a loaded image starts: the modulation rows are at their power-up value (the next pass syncs
/// them), the menu follows what the image has, and the ADC starts (main_pass polls it).
#[inline(never)]
pub(crate) fn image_features(
    image: &fpgamap::image::Loaded,
    acq: &mut crate::pass::state::AcqState,
) {
    if let Some(has) = image.has_level_qualifier() {
        acq.app.set_image_qualifier(has);
    }
    acq.acquire.fw.generator.modrun.image_loaded();
    acq.acquire.fw.adc.restart();
}

/// About page: open it; the FPGA rows are read now (0xBE image ID; interface v3: map_rev 0x04,
/// build 0x06).
#[inline(never)]
pub(crate) fn about_open(
    fpga: &mut impl fpgamap::Bus,
    about: &mut About,
    redraw: &mut ui::sweep::Redraw,
) {
    let model = instrument::model();
    *about = About {
        open: true,
        image: fpgamap::image::Loaded::read(fpga),
        model: model.profile.name,
        tag: model.tag,
        serial: instrument::serial(),
        display: instrument::display().kind,
    };
    redraw.request();
}

/// About page: close it (any key but Shot, `app::key_route::route_of`; the key does nothing else).
#[inline(never)]
pub(crate) fn about_close(about: &mut About, redraw: &mut ui::sweep::Redraw) {
    about.open = false;
    redraw.request();
}
