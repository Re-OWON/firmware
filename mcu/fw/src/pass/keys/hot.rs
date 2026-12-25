//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// Main loop, while the Trigger Center wait is pending: `App::centre_tick`.
#[inline(never)]
pub(crate) fn trigger_centre_pending(acq: &mut AcqState, ui: &mut UiState, hw: &mut Hw, ms: u32) {
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    if app.centre_tick(&mut ports, &mut ui.note, ms) {
        ui.redraw.request();
    }
}
