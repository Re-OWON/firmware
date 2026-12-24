//! Main-loop pass of the usb_io owner.
use crate::instrument;
use crate::pass::scpi_link::{scpi_after, scpi_sync};
use crate::pass::state::{AcqState, FileState, ScsiT, Store, Time, UiState, UsbState};
use usb_device::prelude::UsbDeviceState;

#[inline(never)]
pub(crate) fn pass_usb_poll(usb: &mut UsbState) {
    let polled =
        usb.device.poll(&mut [&mut usb.toggles, &mut usb.usbtmc, &mut usb.serial, &mut usb.scsi]);
    if polled && usb.cdc_pos == usb.cdc_len && usb.scpi.owner() != Some(scpi::Transport::Cdc) {
        if let Ok(count) = usb.serial.read(&mut usb.buffer) {
            (usb.cdc_pos, usb.cdc_len) = (0, count);
        }
    }
}

#[inline(never)]
pub(crate) fn pass_usb_service(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    if !usb.scpi.busy() {
        usb.instrument.decode_next = None; // a dropped message's streamed page (device clear) never continues
    }
    usb.usbtmc.service(&mut usb.scpi, |scpi, message, out| {
        let facts = scpi_sync(
            &mut usb.instrument,
            ui,
            &acq.app,
            &acq.acquire,
            &acq.shadow,
            &*acq.decode,
            fpga,
        );
        scpi.execute(
            scpi::Transport::Usbtmc,
            &mut instrument::Remote::new(&mut usb.instrument, &acq.app, &facts),
            message,
            out,
        )
    });
    scpi_after(
        &mut usb.scpi,
        &mut usb.instrument,
        ui,
        acq,
        &files.saver.saved.selfcal,
        &mut files.ref_io,
        ms,
        fpga,
    );
    // a CHn? query suspended its message; the changes before it are applied (above), so the record is
    // taken from the acquisition they started. READY is polled once per pass; then the owner resumes the message.
    if let Some(ch) = usb.instrument.screen_request.take() {
        acq.shadow.abort(&mut *fpga); // a host read-out preempts the shadow (take.rs abort; B4 Failed)
        usb.screen_wait.start(
            fpga,
            acq.app.acq_setup().as_ref(),
            acq.acquire.engine.record(),
            ms,
            ch,
            crate::readout::get(),
        );
    }
    // only a new wait: the running one keeps its start time until the page is held or its deadline (`usb_resume_read`)
    if let Some(page) = usb.instrument.decode_wait.take() {
        usb.decode_wait = Some((page, ms));
    }
    drain_start(usb, ms);
}

/// A `:DECode:DATA?` suspended on a full reply buffer (`decode_drain`): the owner transport sends the partial reply
/// (USBTMC: transfers without EOM; the CDC queue drains anyway), `usb_resume_read` resumes the query once it left.
fn drain_start(usb: &mut UsbState, ms: u32) {
    if !core::mem::take(&mut usb.instrument.decode_drain) {
        return;
    }
    usb.decode_drain = Some(ms);
    if usb.scpi.owner() == Some(scpi::Transport::Usbtmc) {
        usb.usbtmc.flush();
    }
}

/// The USB service pass after the shadow steps: the suspended screen read-out resumes, CDC transmit, mass storage.
#[inline(never)]
pub(crate) fn pass_usb_resume(
    fpga: &mut impl fpgamap::Bus,
    time: Time<'_>,
    store: Store<'_>,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let mut kick = time.kick();
    if usb.scpi.busy() {
        usb_resume_read(fpga, acq, ui, usb, files, ms);
    } else {
        usb.screen_wait.abort(fpga); // the message was dropped (device clear)
        usb.decode_wait = None;
        usb.decode_drain = None;
    }
    if !usb.cdc_tx.pending().is_empty() {
        if let Ok(n) = usb.serial.write(usb.cdc_tx.pending()) {
            usb.cdc_tx.consumed(n);
        }
    }
    pass_drive_step(
        &mut usb.scsi,
        &mut usb.disk,
        usb.device.state(),
        store.flash,
        store.port_a,
        &mut kick,
    );
}

/// One step of the running mass-storage command (at most one block of the flash). It must follow every `device.poll`:
/// the main pass does it in `pass_usb_resume`, a console command that holds the pass in `console_cmd::screen::HeldUsb`.
/// (Named pass_*: runs on every pass, hot by the memory.x pattern.) Without it a drive READ gets two packets per pass, so passes of seconds let the host's 30 s command time run out.
#[inline(never)]
pub(crate) fn pass_drive_step(
    scsi: &mut ScsiT,
    disk: &mut crate::msc::Disk<'static>,
    state: UsbDeviceState,
    flash: Option<&crate::spi_flash::SpiFlash>,
    port_a: &crate::gpio::PortA,
    kick: &mut dyn FnMut(),
) {
    // a call without the command callback (no command / dropped by a bus reset) or a non-Configured device
    // clears the READ/WRITE progress. Commands are answered even without a flash (NOT READY).
    #[cfg(table_guard)]
    crate::drive::table_guard_session(
        state == UsbDeviceState::Configured,
        flash,
        port_a,
        kick,
        disk,
    );
    #[cfg(table_guard)]
    disk.bus_state(state == UsbDeviceState::Suspend);
    let mut callback_ran = false;
    let _ = scsi.poll_command(|command| {
        callback_ran = true;
        disk.handle(command, flash, port_a, kick)
    });
    if !callback_ran || state != UsbDeviceState::Configured {
        disk.abort();
    }
}

/// The suspended screen read-out of `pass_usb_resume` (a CHn? waits for its record): polled while
/// a message is suspended, resumed when the record is READY. Not named pass_*: cold
/// (mcu/fw/memory.x); check 6 of the architecture gate keeps every main-loop pass_* hot.
#[cfg_attr(target_os = "none", optimize(size))] // flash-600: cold, slow zone
#[inline(never)]
fn usb_resume_read(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let read = if let Some(since) = usb.decode_drain {
        // the partial `:DECode:DATA?` reply leaves first (bounded like a CHn? record: READY_MAX_MS; then -230)
        let drained = if usb.scpi.owner() == Some(scpi::Transport::Cdc) {
            usb.cdc_tx.pending().is_empty()
        } else {
            usb.usbtmc.drained()
        };
        if !drained && ms.wrapping_sub(since) < fpgamap::acq::READY_MAX_MS {
            return;
        }
        usb.decode_drain = None;
        usb.instrument.decode_resumed = !drained;
        Some(app::scpi_tree::ScreenRead::Idle)
    } else if let Some((page, since)) = usb.decode_wait {
        // a `:DECode:DATA? p` waits for the job to hold the page the table moved to (bounded like a CHn? record: READY_MAX_MS)
        if acq.decode.remote_page(Some(page)).is_none()
            && ms.wrapping_sub(since) < fpgamap::acq::READY_MAX_MS
        {
            return;
        }
        usb.decode_wait = None;
        usb.instrument.decode_resumed = true;
        Some(app::scpi_tree::ScreenRead::Idle) // a later CHn? of the message takes its own record
    } else {
        usb.screen_wait
            .poll(fpga, acq.app.acq_setup().as_ref(), acq.acquire.engine.record(), ms)
            .map(|codes| {
                codes
                    .map_or(app::scpi_tree::ScreenRead::NoRecord, app::scpi_tree::ScreenRead::Ready)
            })
    };
    if let Some(read) = read {
        let mut prepare = |i: &mut instrument::Instrument| {
            let mut facts =
                scpi_sync(i, ui, &acq.app, &acq.acquire, &acq.shadow, &*acq.decode, fpga);
            if let app::scpi_tree::ScreenRead::Ready(codes) = read {
                facts.screen_len = codes.len(); // HEAD DATALEN = the popped points (the sync read it before the pop took the record)
            }
            facts
        };
        // a READY record is already popped and released (poll), so a dropped message leaves nothing taken
        // the owner resumes (busy = an owner; the session keeps no suspension without one)
        if usb.scpi.owner() == Some(scpi::Transport::Cdc) {
            let facts = prepare(&mut usb.instrument);
            // NB2: an overflow drops only what the resume wrote (ScpiReply's mark)
            let mut run = instrument::Remote::resumed(&mut usb.instrument, &acq.app, &facts, read);
            usb.scpi.resume(&mut run, usb.console.scpi_message(), &mut usb.cdc_tx.scpi_reply());
        } else {
            usb.usbtmc.resume(&mut usb.scpi, |scpi, message, out| {
                let facts = prepare(&mut usb.instrument);
                scpi.resume(
                    &mut instrument::Remote::resumed(&mut usb.instrument, &acq.app, &facts, read),
                    message,
                    out,
                )
            });
        }
        usb.screen_wait.reply_done(); // the reply read the codes: the Screen claim's buffer is free
        scpi_after(
            &mut usb.scpi,
            &mut usb.instrument,
            ui,
            acq,
            &files.saver.saved.selfcal,
            &mut files.ref_io,
            ms,
            fpga,
        );
        if let Some(ch) = usb.instrument.screen_request.take() {
            usb.screen_wait.start(
                fpga,
                acq.app.acq_setup().as_ref(),
                acq.acquire.engine.record(),
                ms,
                ch,
                crate::readout::get(),
            ); // the next CHn? of the same message
        }
        usb.decode_wait = usb.instrument.decode_wait.take().map(|p| (p, ms)); // a later `:DECode:DATA?` of the message
        drain_start(usb, ms); // the next part of a streamed page
    }
}
