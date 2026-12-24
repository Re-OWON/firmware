//! FPGA image state, boot wait, lost PLL lock, About page.
use crate::console_cmd::flash::reload_image;
use crate::pass::notes::note_show;
use crate::pass::shadow::scan_gate_now;
use crate::pass::state::{About, AcqState, FileState, Pending, PowerState, UiState};
use crate::{Hw, clock, instrument};
use app::scangate::{ScanEntry, ScanGate};
use fpgamap::image::{Reloaded, Target};
use fpgamap::lock::{LockAction, read_lock_lost};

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
    Some(ui::fpga_image::ImageNote {
        missing,
        ready: image.ready,
        id: image.id,
        map_rev: image.map_rev,
        expect: fpgamap::image::EXPECTED,
        kind: image.kind,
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
    while fpgamap::image::read_ready(fpga) != 1 && waited_ms < BOOT_READY_MS {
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
#[cfg_attr(target_os = "none", optimize(size))]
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
        && !matches!(
            scan_gate_now(
                ScanEntry::Reload,
                acq.app.acq_setup(),
                acq.acquire.engine.record(),
                &mut hw.fpga
            ),
            ScanGate::Refuse(_)
        );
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

/// About page: close it (any key but Shot, `app::key_route::key_route`; the key does nothing else).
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
        image_id: image.id,
        v3: image.build.map(|build| (image.map_rev, build)),
        on_ms,
    }
}
