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

/// The FFT view of the screen over `shown` and what its label and the cursor lines on it read: one
/// copy for the `screen_view!` builder.
#[inline(never)]
pub(crate) fn fft_shown(
    acq: &AcqState,
    shown: &scope_core::setup::Setup,
    cursors: &ui::cursor::Cursors,
) -> ui::screen::FftShown {
    let run = &acq.take_run;
    let (cfg, traces) = (run.fft_view_cfg(), run.fft_traces());
    let (table, cursors) = ui::screen::fft_read(acq.app.settings(), cursors, shown, cfg, traces);
    ui::screen::FftShown {
        cfg,
        peak: run.fft_peak(),
        lanes: run.fft_lane_peaks(),
        table,
        cursors,
        no_fft: run.fft_lacks_record(shown, &acq.acquire.engine.record()),
        table_width: core::cell::Cell::new(None),
    }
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
