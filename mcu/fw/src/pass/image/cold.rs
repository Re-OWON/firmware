//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use fpgamap::image::ImageState;
use fpgamap::start_image::{StartAction, judge};

/// What follows the reload sequence: the image that answers is read, which sets the write gate of
/// the bus, and the state that lives in the FPGA is written again. On an image that is not this
/// fw's the bus drops every write but those of the image message (`fpgamap::image::Gated`), so
/// nothing here and no job that was running needs its own check.
#[inline(never)]
pub(crate) fn after_reload(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    reloaded: fpgamap::image::Reloaded,
) -> acquire::Outcome {
    let fresh = reloaded == fpgamap::image::Reloaded::Loaded;
    if fresh {
        ui.power_cycle_needed = false;
        load_image(&mut ui.image, &mut ui.redraw, &mut hw.fpga); // image state once per image load
        send_display_setup(hw, ui);
    }
    let ms = hw.uptime.ms32(); // the DMM's times count from here, not from before the setup
    let Hw { fpga, dmm, .. } = &mut *hw;
    if fresh {
        image_features(&ui.image, acq);
        // fresh REF layer, generator off (a fresh configuration = output on): image_loaded_start
        // below
        // new configuration: power-up phase; the stored phase after its check
        acq.acquire.engine.forget_phase();
        // the chip lost its power with the image: an open DMM starts again with the function and
        // range it had (the image is not this fw's: the gate drops the power write, the DMM stays
        // as it is)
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
    // Every register may be at its power-up value: palette + overlay + backlight, then the
    // acquisition (the same image after NoTrigger restarts as it was; nothing starts on a dead
    // FPGA). The progress bar of a running file save is written again on the next pass.
    ui.sweep.image_loaded();
    ui.redraw.request();
    ui.progress_bar = crate::display::ProgressBar::new();
    image_loaded_start(hw, acq, ui, &mut files.ref_io, fresh)
}

/// The image at the start of the app: waits for the one of the power-on, then the rule of
/// `fpgamap::start_image`. An update restarts the main chip only, so a changed slot A is loaded
/// here, once; a running image without the trigger is reported (`FPGA?`, SCPI error queue).
#[inline(never)]
pub(crate) fn start_image(hw: &mut Hw, ui: &mut UiState) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    boot_ready_wait(&mut hw.fpga, &mut kick);
    load_image(&mut ui.image, &mut ui.redraw, &mut hw.fpga);
    if ui.image.state() == ImageState::Missing {
        return; // the FPGA may be reading its flash
    }
    let slot_a = fpga_reload::slot_a(&hw.spi1, &hw.gpiob, &mut kick);
    let power_on = console::resetcause::is_power_on(hw.reset_flags);
    match judge(&ui.image, power_on, slot_a, hw.loaded_image.get()) {
        StartAction::Keep => {
            if power_on {
                hw.loaded_image.keep(slot_a);
            }
        }
        StartAction::Reload => {
            let flash = (&hw.spi1, &hw.gpiob);
            let Ok(slot) = fpga_reload::loadable(&mut hw.fpga, flash, Target::A) else {
                return;
            };
            ui.lock_watch.reloaded_at_start();
            let reloaded =
                fpga_reload::reload(&mut hw.fpga, flash, &mut hw.loaded_image, slot, &mut kick);
            ui.power_cycle_needed = reloaded == Reloaded::NoTrigger;
            load_image(&mut ui.image, &mut ui.redraw, &mut hw.fpga);
        }
        StartAction::PowerCycle => ui.power_cycle_needed = true,
    }
}

/// Sends the setup of this scope's display after every image load, before anything is drawn: the
/// backlight comes on after the first page (`ui::sweep::Sweep`). A new image holds the pad lcd_18
/// low for a moment.
/// HYPOTHESIS: that may reset the display controller; the use of the line on the LCD connector
/// proves it.
#[inline(never)]
pub(crate) fn send_display_setup(hw: &mut Hw, ui: &mut UiState) {
    let (clock, mut kick) = (hw.clock, Time::new(hw.clock, &hw.uptime).kick());
    let mut wait_ms = || {
        clock.wait_us(1000);
        kick();
    };
    let display = instrument::display();
    ui.display_frames =
        fpgamap::glass::panel_setup::send(&mut hw.fpga, &ui.image, &display, &mut wait_ms);
}

/// The ADC began or ceased to send samples, or its start failed (`fpgamap::adc_side`). A held
/// record (STOP, a finished Single) stays on the screen and the scope stays stopped: RUN tells what
/// is wrong and starts an ADC again that has given up. Else what runs on the record ends, then a
/// start with the user Setup. While the ADC is down that start is refused, so no trace is drawn and
/// the note says why.
pub(crate) fn adc_changed(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
) {
    // `held`, not `held_or_stopping`: a record a STOP still waits for would end without samples
    let engine = &acq.acquire.engine;
    if acq.app.acq_setup().is_some_and(|shown| engine.held(&mut hw.fpga, &shown)) {
        return;
    }
    // before the start, as in `reload_image`
    scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    image_loaded_start(hw, acq, ui, &mut files.ref_io, false);
    acq.app.show_start_note(&mut ui.note, ms);
    ui.redraw.request();
}

/// The one reload of the running app: ends what runs on the loaded image, loads the image of
/// `target` through its trigger (offset 0, or slot B), then `after_reload`. The caller asked
/// `scan_gate_now` first and marks the pass exempt. At most fpgamap::image::RETURN_MS and, on a
/// loaded image, the display setup (330 ms), with a watchdog kick every millisecond. Err = the
/// slot holds no whole bitstream: nothing was written, what ran goes on.
pub(crate) fn reload_image(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    target: fpgamap::image::Target,
) -> Result<(fpgamap::image::Reloaded, acquire::Outcome), fpgamap::image::NotLoadable> {
    let slot = fpga_reload::loadable(&mut hw.fpga, (&hw.spi1, &hw.gpiob), target)?;
    // the take run ends before acq_setup is replaced by the restart below (its restore needs the
    // setup and the old image)
    scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
    // The loaded image is unknown until Loaded + a started acquisition: no measure-window access.
    // before the restart
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    // the last measure results and a running autoset go with the image (after_reload)
    let reloaded = fpga_reload::reload(
        &mut hw.fpga,
        (&hw.spi1, &hw.gpiob),
        &mut hw.loaded_image,
        slot,
        &mut Time::new(hw.clock, &hw.uptime).kick(),
    );
    let outcome = after_reload(hw, acq, ui, files, reloaded);
    Ok((reloaded, outcome))
}
