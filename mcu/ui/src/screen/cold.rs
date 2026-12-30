//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

// Each widget view is built on its own frame, so screen::draw stays in the 1 KB stack frame limit
// (fw stack-frame check)
#[inline(never)] // own stack frame (fw stack-frame check)
pub(super) fn draw_dmm(frame: &mut Frame, v: &Screen<'_>) {
    dmm_screen::draw(
        frame,
        &dmm_screen::view(v.dmm_ui).with_power(main_screen::PowerShown::of(v.power)),
    );
}

#[inline(never)] // own stack frame (fw stack-frame check)
pub(super) fn draw_gen(frame: &mut Frame, v: &Screen<'_>, work: impl BandWork) {
    // Only the rows of this band are formatted the preview curve from the cache (no
    // gen::Sampler::at in the band draw)
    let mut view = gen_screen::view_in(v.gen, v.gen_ui, frame, v.menu.is_open())
        .with_power(main_screen::PowerShown::of(v.power));
    view.out_of_spec = v.gen.out_of_spec(v.generator);
    gen_screen::draw_cached(frame, &view, v.arb_table, v.gen_preview, work);
}
