//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// The "FPGA image mismatch / missing" panel of the last image load; None = the app's image (no
/// panel).
pub(crate) fn image_note(image: &fpgamap::image::Loaded) -> Option<ui::fpga_image::ImageNote> {
    let missing = match image.state() {
        fpgamap::image::ImageState::Match => return None,
        fpgamap::image::ImageState::Mismatch => false,
        fpgamap::image::ImageState::Missing => true,
    };
    let fpgamap::image::ImageId { id, map_rev } = image.id_rev();
    Some(ui::fpga_image::ImageNote {
        missing,
        ready: image.ready_word(),
        id,
        map_rev,
        expect: fpgamap::image::EXPECTED,
        kind: image.kind(),
    })
}

/// About page values: read at its opening, with the current turned-on time
/// (ui::screen::Overlay::About).
#[inline(never)]
pub(crate) fn about_input(about: &About, on_ms: u64) -> ui::about::About<'static> {
    let image = &about.image;
    ui::about::About {
        model: about.model,
        tag: about.tag,
        serial: about.serial,
        firmware: console::VERSION,
        image_id: image.id(),
        v3: image.v3(),
        on_ms,
        display: about.display,
    }
}
