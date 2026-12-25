//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// `page` on the whole glass now, for work that holds the main loop. The caller requests the live
/// screen after it.
#[inline(never)]
pub(crate) fn show_busy_page(
    sweep: &mut Sweep,
    frame: &mut ui::Frame,
    io: BandHw<'_, impl fpgamap::Bus>,
    page: ui::update_page::Page,
) {
    let mut redraw = ui::sweep::Redraw::default();
    redraw.request();
    sweep_finish(
        sweep,
        &mut redraw,
        frame,
        &mut |f| ui::update_page::draw(f, page),
        io,
        display::BACKLIGHT_MAX / 2,
    );
}

impl<'a> ScanPage<'a> {
    #[inline(never)]
    pub(crate) fn show(&mut self, fpga: &mut impl fpgamap::Bus) {
        let io = BandHw { fpga, dma: self.dma, clock: self.clock };
        show_busy_page(self.sweep, self.frame, io, ui::update_page::Page::CapturePhase);
        self.shown = true;
    }
}
