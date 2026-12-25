//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// What follows the reload sequence: the image that answers is read, which sets the write gate of
/// the bus, and the
/// state that lives in the FPGA is written again. On an image that is not this fw's the bus drops
/// every write but those of
/// the image message (`fpgamap::image::Gated`), so nothing here and no job that was running needs
/// its own check.
#[inline(never)]
pub(crate) fn after_reload(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    reloaded: fpgamap::image::Reloaded,
) -> acquire::Outcome {
    let ms = hw.uptime.ms32();
    let Hw { fpga, dmm, .. } = &mut *hw;
    let fresh = reloaded == fpgamap::image::Reloaded::Loaded;
    if fresh {
        load_image(&mut ui.image, &mut ui.redraw, fpga); // image state once per image load
        image_features(acq);
        // fresh REF layer, generator off (a fresh configuration = output on): image_loaded_start
        // below
        // new configuration: power-up phase; the stored phase after its check
        acq.acquire.engine.forget_phase();
        // the chip lost its power with the image: an open DMM starts again with the function and
        // range it had (the
        // image is not this fw's: the gate drops the power write, the DMM stays as it is)
        let restart = if dmm.is_open() && acquire::scope_image(fpga) {
            ui.dmm_ui.restart_after_reload()
        } else {
            None
        };
        dmm.image_loaded(fpga, restart, ms);
        // a running arbitrary-wave file load ends like an abort (the table restarts with the image)
        crate::pass::files::arb_reload_end(fpga, acq, ui, files, ms);
    } else if reloaded == fpgamap::image::Reloaded::Dead {
        // missing (no image answers until a power cycle)
        load_image(&mut ui.image, &mut ui.redraw, fpga);
    }
    // Every register may be at its power-up value: palette + overlay, then the acquisition (the
    // same image after NoTrigger restarts as it was; nothing starts on a dead FPGA). The progress
    // bar of a running file save is written again on the next pass.
    ui.redraw.request();
    ui.progress_bar = crate::display::ProgressBar::new();
    image_loaded_start(hw, acq, ui, &mut files.ref_io, fresh)
}

/// The one reload of the running app: ends what runs on the loaded image, loads the image of
/// `target` through its trigger
/// (offset 0, or slot B), then `after_reload`. The caller asked `scan_gate_now` first and marks
/// the pass exempt. At most
/// fpgamap::image::RETURN_MS, with a watchdog kick every millisecond.
#[inline(never)]
pub(crate) fn reload_image(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    target: fpgamap::image::Target,
) -> (fpgamap::image::Reloaded, acquire::Outcome) {
    // the take run ends before acq_setup is replaced by the restart below (its restore needs
    // the setup and the old image)
    scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
    // The loaded image is unknown until Loaded + a started acquisition: no measure-window access.
    // before the restart
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    // a sleep-current test ends on the image it runs on (its row goes back to 0, "ABORTED")
    #[cfg(feature = "debug-cmds")]
    if ui.sleeptest.active() {
        crate::pass::timers::sleeptest_pass(ui, hw.uptime.ms32(), &mut hw.fpga, true);
    }
    // the last measure results and a running autoset go with the image (after_reload)
    let reloaded = fpga_reload::reload(
        &mut hw.fpga,
        &hw.gpiob,
        &mut hw.dma,
        target,
        &mut Time::new(hw.clock, &hw.uptime).kick(),
    );
    let outcome = after_reload(hw, acq, ui, files, reloaded);
    (reloaded, outcome)
}
