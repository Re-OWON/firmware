//! Main-loop pass of the usb_io owner.
use crate::pass::scpi_link::{remote_facts, scpi_after};
use crate::pass::state::{AcqState, FileState, ScsiT, Store, UiState, UsbState, Work};
use crate::{Hw, instrument};
use app::scpi_tree::{Need, ScreenRead, Suspended};
use usb_device::prelude::UsbDeviceState;

#[inline(never)]
pub(crate) fn pass_usb_poll(usb: &mut UsbState) {
    let polled = usb.device.poll(&mut [&mut usb.usbtmc, &mut usb.serial, &mut usb.scsi]);
    if polled && usb.cdc_pos == usb.cdc_len && usb.scpi.owner() != Some(scpi::Transport::Cdc) {
        if let Ok(count) = usb.serial.read(&mut usb.buffer) {
            (usb.cdc_pos, usb.cdc_len) = (0, count);
        }
    }
}

#[inline(never)]
pub(crate) fn pass_usb_service(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    ms: u32,
) {
    let fpga = &mut hw.fpga;
    usb.usbtmc.service(&mut usb.scpi, |scpi, message, out| {
        let facts = remote_facts(&mut usb.instrument, ui, acq, fpga);
        scpi.execute(
            scpi::Transport::Usbtmc,
            &mut instrument::Remote::new(&mut usb.instrument, &acq.app, &facts),
            message,
            out,
        )
    });
    scpi_after(usb, ui, acq, files, ms, hw);
    let fpga = &mut hw.fpga;
    // a CHn? query suspended its message; the changes before it are applied (above), so the record is
    // taken from the acquisition they started. READY is polled once per pass; then the owner resumes the message.
    if let Some(ch) = wait_start(usb, ui, ms) {
        screen_start(fpga, acq, usb, ms, ch);
    }
}

/// Starts the read-out a `:DATa:WAVe:SCReen:CHn?` waits for. A host read-out preempts the take-run
/// run (take.rs abort; B4 Failed): the claim is refused while a run holds the read-out (FWA-112).
fn screen_start(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    usb: &mut UsbState,
    ms: u32,
    ch: usize,
) {
    acq.take_run.abort(&mut *fpga);
    usb.screen_wait.start(
        fpga,
        acq.app.acq_setup().as_ref(),
        acq.acquire.engine.record(),
        ms,
        ch,
        acq.acquire.readout(),
    );
}

/// After every run of a message: no suspended message (complete, device clear, USB reset) = no wait
/// left, else it starts the wait of the query that suspended just now; `usb_resume_read` ends it. A
/// record (`Need::Record`) is the caller's to take: its channel is returned. The event list's table
/// moves to the page a `:DECode:DATA?` asks (the job re-decodes); on a full reply buffer the
/// partial reply leaves (USBTMC: transfers without EOM; the CDC queue drains anyway).
fn wait_start(usb: &mut UsbState, ui: &mut UiState, ms: u32) -> Option<usize> {
    if !usb.scpi.busy() {
        usb.instrument.suspended = Suspended::Idle;
    }
    match usb.instrument.suspended.start(ms) {
        Some(Need::Record { ch }) => return Some(ch),
        Some(Need::Page { page, list: true }) => {
            let list_cursor = scope_core::decode::table::Cursor::first_of(page);
            ui.menu.set_inputs(ui.menu.inputs().with_list_cursor(list_cursor));
        }
        Some(Need::Room { .. }) if usb.scpi.owner() == Some(scpi::Transport::Usbtmc) => {
            usb.usbtmc.flush();
        }
        _ => {}
    }
    None
}

/// The USB service pass after the take-run steps: the suspended screen read-out resumes, CDC
/// transmit, mass storage.
#[inline(never)]
pub(crate) fn pass_usb_resume(hw: &mut Hw, w: &mut Work, console: &console::Console, ms: u32) {
    let Work { acq, ui, usb, files, .. } = w;
    if usb.scpi.busy() {
        usb_resume_read(hw, acq, ui, usb, files, console, ms);
    } else {
        usb.screen_wait.abort(&mut hw.fpga); // the message was dropped (device clear)
    }
    if !usb.cdc_tx.pending().is_empty() {
        if let Ok(n) = usb.serial.write(usb.cdc_tx.pending()) {
            usb.cdc_tx.consumed(n);
        }
    }
    let Store { flash, port_a } = hw.store();
    let mut kick = hw.time().kick();
    pass_drive_step(&mut usb.scsi, &mut usb.disk, usb.device.state(), flash, port_a, &mut kick);
}

/// One step of the running mass-storage command (at most one block of the flash). It must follow every `device.poll`:
/// the main pass does it in `pass_usb_resume`, a console command that holds the pass in `console_cmd::screen::HeldUsb`.
/// (Named pass_*: runs on every pass, hot by the memory.x pattern.) Without it a drive READ gets two packets per pass, so passes of seconds let the host's 30 s command time run out.
#[inline(never)]
pub(crate) fn pass_drive_step(
    scsi: &mut ScsiT,
    disk: &mut crate::msc::Disk<'static>,
    state: UsbDeviceState,
    flash: Option<&crate::drive_flash::SpiFlash>,
    port_a: &crate::gpio::PortA,
    kick: &mut dyn FnMut(),
) {
    // a call without the command callback (no command / dropped by a bus reset) or a non-Configured device
    // clears the READ/WRITE progress. Commands are answered even without a flash (NOT READY).
    crate::drive::table_guard_session(
        state == UsbDeviceState::Configured,
        flash,
        port_a,
        kick,
        disk,
    );
    disk.bus_state(state);
    let mut callback_ran = false;
    // The Err is dropped on purpose: nothing is lost, no command is left without its status.
    // - The callback (`Disk::handle`) answers every command with pass / fail (Ok), except a WRITE
    //   that waits for the next OUT packet: Usb(WouldBlock) (drivers msc.rs `write_phase`).
    //   `poll_command` skips its transport poll then and calls the callback again on the next pass,
    //   as the command has no status yet (`has_status`). The other Err of `write_phase` is
    //   `read_data`'s, only InvalidState (bbb.rs `read_data`; tests
    //   `host_expects_no_data_device_wants_to_receive` and
    //   `host_expects_data_in_device_wants_to_receive`), which is caught before: the PC gets the
    //   failed status (SENSE_WRITE_ERROR).
    // - The Err of the transport poll (WouldBlock of a busy IN / empty OUT endpoint,
    //   IoBufferOverflow of a full buffer, Short / FullPacketExpected of data not yet staged)
    //   leaves the state as it was: the next `device.poll` (`Scsi::poll` drops it the same way) or
    //   pass retries.
    // - A bad CBW is no Err: the transport stalls both endpoints (`handle_cbw_invalid`) and the
    //   host's reset recovery ends it; a bus reset drops the command (`abort` below).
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
#[inline(never)]
fn usb_resume_read(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    console: &console::Console,
    ms: u32,
) {
    let fpga = &mut hw.fpga;
    let met = match usb.instrument.suspended {
        Suspended::Waiting { need: Need::Page { page, .. }, .. } => {
            Some(acq.decode.remote_page(Some(page)).is_some())
        }
        Suspended::Waiting { need: Need::Room { .. }, .. } => {
            Some(if usb.scpi.owner() == Some(scpi::Transport::Cdc) {
                usb.cdc_tx.pending().is_empty()
            } else {
                usb.usbtmc.drained()
            })
        }
        _ => None, // a record: the read-out has its own deadline
    };
    let read = if let Some(met) = met {
        if !usb.instrument.suspended.poll(ms, met) {
            return;
        }
        Some(ScreenRead::Idle) // a later CHn? of the message takes its own record
    } else {
        usb.screen_wait
            .poll(fpga, acq.app.acq_setup().as_ref(), acq.acquire.engine.record(), ms)
            .map(|codes| codes.map_or(ScreenRead::NoRecord, ScreenRead::Ready))
    };
    if let Some(read) = read {
        // a READY record is already popped and released (poll), so a dropped message leaves nothing taken
        // the owner resumes (busy = an owner; the session keeps no suspension without one)
        if usb.scpi.owner() == Some(scpi::Transport::Cdc) {
            let facts = remote_facts(&mut usb.instrument, ui, acq, fpga);
            // NB2: an overflow drops only what the resume wrote (ScpiReply's mark)
            let mut run = instrument::Remote::resumed(&mut usb.instrument, &acq.app, &facts, read);
            // no byte is fed while the console's message waits, so it is still in the line buffer
            if let Some(message) = console.waiting_message() {
                usb.scpi.resume(&mut run, message, &mut usb.cdc_tx.scpi_reply());
            }
        } else {
            usb.usbtmc.resume(&mut usb.scpi, |scpi, message, out| {
                let facts = remote_facts(&mut usb.instrument, ui, acq, fpga);
                scpi.resume(
                    &mut instrument::Remote::resumed(&mut usb.instrument, &acq.app, &facts, read),
                    message,
                    out,
                )
            });
        }
        usb.screen_wait.reply_done(); // the reply read the codes: the Screen claim's buffer is free
        scpi_after(usb, ui, acq, files, ms, hw);
        let fpga = &mut hw.fpga;
        if let Some(ch) = wait_start(usb, ui, ms) {
            screen_start(fpga, acq, usb, ms, ch); // the next CHn? of the same message
        }
    }
}

#[cfg(test)]
mod tests {
    use super::screen_start;
    use crate::console_cmd::host_harness::{Harness, drive_with};
    use scope_core::readout::Holder;

    /// FWA-112: the screen read-out of a CHn? that follows a `:DECode:DATA?` in one message (the
    /// resume path of `usb_resume_read`) starts while a take run holds the read-out.
    #[test]
    fn screen_start_preempts_a_running_take_run() {
        let mut h = Harness::boot(drive_with(&[]));
        let s = &mut h.s;
        assert!(s.acq.take_run.active(), "the harness runs a take_run run");
        screen_start(&mut s.hw.fpga, s.acq, s.usb, 0, 0);
        assert!(
            s.acq.acquire.readout().blocked_by(Holder::Scan, Holder::Screen),
            "the Screen claim is held"
        );
        assert!(!s.acq.take_run.active());
    }
}
