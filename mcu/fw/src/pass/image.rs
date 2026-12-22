//! FPGA image state, boot wait, About page.
use crate::{clock, instrument};
use crate::pass::state::About;

/// BUNDLE (re)read the image just loaded (boot, RELOAD) with the one reader, `fpgamap::image::Loaded::read`
/// (0x49, id, map_rev, build, and the caps word only on this fw's image), kept in `UiState::image` for the panel and
/// the caps gates. The same read opens or closes the write gate of the bus (`fpgamap::image::Gated::load`).
// Cold (boot / RELOAD): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn load_image(image: &mut fpgamap::image::Loaded, redraw: &mut ui::sweep::Redraw, fpga: &mut crate::Fpga) {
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
    Some(ui::fpga_image::ImageNote { missing, ready: image.ready, id: image.id, map_rev: image.map_rev, expect: fpgamap::image::EXPECTED })
}

/// The panel `screen::with_screen` draws over the scope page (the About page beats the image panel), as the `SETUP2?` code: 0 none, 1 About, 2 image mismatch.
// Cold (console): own section.
#[inline(never)]
pub(crate) fn overlay_code(about: &About, image: &fpgamap::image::Loaded) -> u8 {
    ui::screen::overlay_kind(about.open, || image_note(image)).code()
}

/// The screenshot read-back (`shot_*` rows) exists on the loaded image (caps [11]); false on an image that is not this
/// fw's (no caps word: the addresses may be other rows there).
// Cold (console / save key path): own section.
#[inline(never)]
pub(crate) fn shot_readback(image: &fpgamap::image::Loaded) -> bool {
    image.caps.is_some_and(fpgamap::image::shot_readback)
}

/// The reply of a read-back path on an image without the screenshot buffer (product image, caps [11] clear).
#[inline(never)]
pub(crate) fn shot_caps_err(image: &fpgamap::image::Loaded) -> console::Line {
    console::reply::screen::caps_err(image.caps.unwrap_or(0))
}

/// Bound of the boot wait for 0x49 = 1 (the power-on configuration of the image at SPI1 offset 0; HYPOTHESIS: done
/// well within it, the stock app waits without a bound). No answer = the "missing" state.
pub(crate) const BOOT_READY_MS: u32 = 1500;

/// BUNDLE power-on configures the one image at SPI1 offset 0 (docs/18); the app performs no switch. It only waits
/// (bounded) for 0x49 = 1 while that configuration may still run.
// Cold (boot only): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn boot_ready_wait(fpga: &mut impl fpgamap::Bus, kick: &mut dyn FnMut()) {
    let mut waited_ms = 0;
    while fpgamap::image::read_ready(fpga) != 1 && waited_ms < BOOT_READY_MS {
        cortex_m::asm::delay(clock::CYCLES_PER_MS);
        kick();
        waited_ms += 1;
    }
}

/// The TRIG menu pages 3 / 4 follow the loaded image's caps bit trig_types; a foreign-map image (no caps word) keeps them.
// Cold (image load): own section.
#[inline(never)]
pub(crate) fn trig_types_menu(image: &fpgamap::image::Loaded, app: &mut app::command::App) {
    use fpgamap::regs::caps;
    app.set_image_caps(
        image.caps.is_none() || image.has(caps::TRIG_TYPES),
        // Caps[14] trig_serial (a foreign-map image has no serial rows)
        image.has(caps::TRIG_SERIAL),
        // Caps[3] trig_serial2 (serial engine v2 rows ser_cfg2, ser_pattern_1..3, ser_mask_1..3)
        image.has(caps::TRIG_SERIAL2),
        // Caps[13] hires (a foreign-map image has no hires field)
        image.has(caps::HIRES),
        // Caps[2] acq_lp (the low-pass in row 0x23 [7:5]; a foreign-map image has none)
        image.has(caps::ACQ_LP),
    );
}

/// The generator modulation follows the loaded image's caps bit gen_mod (a foreign-map image has no caps word
/// and no gen_mod rows): the SCPI -241 gate, the GEN screen's Mod row and the fw modulation writes.
// Cold (image load): own section.
#[inline(never)]
pub(crate) fn gen_mod_caps(image: &fpgamap::image::Loaded, app: &mut app::command::App, acquire: &mut crate::acquire::Acquire) {
    let has = image.has(fpgamap::regs::caps::GEN_MOD);
    app.set_gen_mod_caps(has);
    acquire.fw.modrun.set_caps(has);
}

/// The loaded image's caps bit span3 (span lane 2): Math and Trend draw on lane 2 (the shadow's uploads
/// carry it, the CH2 box keeps CH2 and the Math label shows); a foreign-map image (no caps word) keeps the one lane-1 owner.
// Cold (image load): own section.
#[inline(never)]
pub(crate) fn span3_caps(image: &fpgamap::image::Loaded, acq: &mut crate::pass::state::AcqState) {
    let has = image.has(fpgamap::regs::caps::SPAN3);
    acq.shadow.set_span3(has);
    acq.app.set_span3(has);
}

/// About page: open it; the FPGA rows are read now (0xBE image ID; interface v3: map_rev 0x04, build 0x06).
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn about_open(fpga: &mut impl fpgamap::Bus, about: &mut About, redraw: &mut ui::sweep::Redraw) {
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
