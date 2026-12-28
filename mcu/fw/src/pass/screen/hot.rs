//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// The drawn frame's held flag, read again from the FPGA while no band sweep runs (a running sweep
/// keeps the flag its bands began with); true when it was refreshed.
pub(crate) fn held_refresh(ui: &mut UiState, acq: &AcqState, fpga: &mut impl fpgamap::Bus) -> bool {
    let idle = ui.sweep.idle();
    if idle {
        ui.held_drawn = held_now(&acq.acquire.engine, acq.app.acq_setup().as_ref(), fpga);
    }
    idle
}

/// The shown record of `shown` can have no FFT (`TakeRunner::fft_lacks_record`): one copy for the
/// `screen_view!` builder.
#[inline(never)]
pub(crate) fn fft_lacks_record(acq: &AcqState, shown: &scope_core::setup::Setup) -> bool {
    acq.take_run.fft_lacks_record(shown, &acq.acquire.engine.record())
}

/// Mark the bands whose drawing changed since the last call (ui::sweep::Sweep::track over the
/// pass's screen values).
#[inline(never)] // its own stack frame (two Drawn)
pub(crate) fn sweep_track(sweep: &mut Sweep, v: &ScreenView<'_>, held: bool) {
    sweep.track(&v.screen, held);
}

/// The draw call of a sweep or dump: the whole screen into a frame (one band of it). The closure is
/// made here, not at each caller: every band calls it through a pointer, and a closure lies in the
/// flash zone of the module that made it.
pub(crate) fn draw_screen<'a>(
    v: &'a ScreenView<'a>,
    held: bool,
) -> impl FnMut(&mut ui::Frame) + 'a {
    move |frame| ui::screen::draw(frame, &v.screen, held)
}
