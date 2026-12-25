//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// The drawn frame's held flag, read again from the FPGA while no band sweep runs (a running
/// sweep keeps the flag its bands began with); true when it was refreshed.
pub(crate) fn held_refresh(ui: &mut UiState, acq: &AcqState, fpga: &mut impl fpgamap::Bus) -> bool {
    let idle = ui.sweep.idle();
    if idle {
        ui.held_drawn = held_now(&acq.acquire.engine, acq.app.acq_setup().as_ref(), fpga);
    }
    idle
}

/// Mark the bands whose drawing changed since the last call (ui::sweep::Sweep::track over the
/// pass's screen values).
#[inline(never)] // its own stack frame (two Drawn)
pub(crate) fn sweep_track(sweep: &mut Sweep, v: &ScreenView<'_>, held: bool) {
    sweep.track(&v.screen, held);
}
