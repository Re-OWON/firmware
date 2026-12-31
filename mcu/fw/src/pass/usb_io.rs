//! Main-loop pass of the usb_io owner.
use crate::pass::scpi_link::{remote_facts, scpi_after};
use crate::pass::state::{AcqState, FileState, ScsiT, UiState, UsbState, Work};
use crate::{Hw, instrument};
use app::scpi_tree::{Need, ScreenRead, Suspended};
use drivers::usb_drive::UsbDrive;
use usb_device::prelude::UsbDeviceState;

mod cold;
use cold::{screen_start, usb_resume_read};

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
    // a CHn? query suspended its message; the changes before it are applied (above), so the record
    // is taken from the acquisition they started. READY is polled once per pass; then the owner
    // resumes the message.
    if let Some(ch) = pass_wait_start(usb, ui, ms) {
        screen_start(fpga, acq, usb, ms, ch);
    }
}

/// After every run of a message: no suspended message (complete, device clear, USB reset) = no wait
/// left, else it starts the wait of the query that suspended just now; `usb_resume_read` ends it. A
/// record (`Need::Record`) is the caller's to take: its channel is returned. The event list's table
/// moves to the page a `:DECode:DATA?` asks (the job re-decodes); on a full reply buffer the
/// partial reply leaves (USBTMC: transfers without EOM; the CDC queue drains anyway).
/// Named pass_*: runs on every pass, hot by the memory.x pattern.
fn pass_wait_start(
    usb: &mut UsbState,
    ui: &mut UiState,
    ms: u32,
) -> Option<scope_core::channel::ChannelId> {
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
    pass_usb_send(hw, usb);
}

/// CDC transmit and one step of the running mass-storage command.
#[inline(always)]
pub(crate) fn pass_usb_send(hw: &mut Hw, usb: &mut UsbState) {
    if !usb.cdc_tx.pending().is_empty() {
        if let Ok(n) = usb.serial.write(usb.cdc_tx.pending()) {
            usb.cdc_tx.consumed(n);
        }
    }
    let store = hw.store();
    let mut kick = hw.time().kick();
    let (flash, port_a) = (store.flash(), store.port_a);
    pass_drive_step(&mut usb.scsi, &mut usb.disk, usb.device.state(), flash, port_a, &mut kick);
}

/// One step of the running mass-storage command (at most one block of the flash). It must follow
/// every `device.poll`: the main pass does it in `pass_usb_resume`, a console command that holds
/// the pass in `console_cmd::screen::HeldUsb`. (Named pass_*: runs on every pass, hot by the
/// memory.x pattern.) Without it a drive READ gets two packets per pass, so passes of seconds let
/// the host's 30 s command time run out.
pub(crate) fn pass_drive_step(
    scsi: &mut ScsiT,
    disk: &mut usb_disk::Disk<'static>,
    state: UsbDeviceState,
    flash: Option<&crate::drive_flash::SpiFlash>,
    port_a: &crate::gpio::PortA,
    kick: &mut dyn FnMut(),
) {
    // a call without the command callback (no command / dropped by a bus reset) or a non-Configured
    // device clears the READ/WRITE progress. Commands are answered even without a flash (NOT
    // READY).
    crate::drive::table_guard_session(
        state == UsbDeviceState::Configured,
        flash,
        port_a,
        kick,
        disk,
    );
    disk.bus_state(state);
    let mut callback_ran = false;
    let mut device = flash.map(|flash| UsbDrive { flash, port: port_a, kick });
    // The Err is dropped on purpose: nothing is lost, no command is left without its status.
    // - The callback (`Disk::handle`) answers every command with pass / fail (Ok), except a WRITE
    //   that waits for the next OUT packet: Usb(WouldBlock) (usb-disk `write_phase`).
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
        disk.handle(command, device.as_mut())
    });
    if !callback_ran || state != UsbDeviceState::Configured {
        disk.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::screen_start;
    use crate::console_cmd::host_harness::{Harness, drive_with};
    use scope_core::readout::Holder;

    /// The screen read-out of a CHn? that follows a `:DECode:DATA?` in one message (the resume path
    /// of `usb_resume_read`) starts while a take run holds the read-out.
    #[test]
    fn screen_start_preempts_a_running_take_run() {
        let mut h = Harness::boot(drive_with(&[]));
        let s = &mut h.s;
        assert!(s.acq.take_run.active(), "the harness runs a take_run run");
        screen_start(&mut s.hw.fpga, s.acq, s.usb, 0, scope_core::channel::ChannelId::Ch1);
        assert!(
            s.acq.acquire.readout().blocked_by(Holder::Scan, Holder::Screen),
            "the Screen claim is held"
        );
        assert!(!s.acq.take_run.active());
    }

    /// A CHn? of a Single record that has just finished, before its picture is drawn, leaves the
    /// take run alone, then is answered with the place of the trace in that picture. The fault: the
    /// read-out stops the run that draws the picture, and the host gets another curve than the
    /// screen shows.
    #[test]
    fn a_screen_read_of_a_held_record_waits_for_its_picture() {
        use fpgamap::regs::{EVENTS, STATUS, events, status};
        let mut h = Harness::boot(drive_with(&[]));
        h.line(":TRIG:SWE SING;:HOR:SCAL 5e-9");
        let setup = (*h.s.acq.app.acq_setup()).expect("started");
        assert!(setup.sweep == scope_core::acq::Sweep::Single, "the message is applied");
        let held = status::STOPPED | status::DONE_ANY | status::TAKE_READY;
        h.s.hw.fpga.ungated().0.rows.answer(STATUS.addr(), held);
        // set by the FINISH of the record (docs/developer/47-record-contract.md)
        h.s.hw.fpga.ungated().0.rows.answer(EVENTS.addr(), events::RECORD_DONE);
        let placed = |h: &Harness| {
            let rec = h.s.acq.acquire.engine.record();
            let trace = h.s.acq.take_run.held_trace(&setup, &rec);
            trace.expect("an INTERP window").crossing.is_some()
        };
        assert!(h.s.acq.take_run.active() && !placed(&h), "no picture yet");
        let (s, ms) = (&mut h.s, h.ms);
        screen_start(&mut s.hw.fpga, s.acq, s.usb, ms, scope_core::channel::ChannelId::Ch1);
        assert!(s.acq.take_run.active(), "the run that draws the picture goes on");
        assert!(!s.acq.acquire.readout().is_held(Holder::Screen));
        let reply = h.line(":DATa:WAVe:SCReen:CH1?");
        assert!(placed(&h), "answered after the picture");
        assert!(reply.len() > scope_core::window::SCREEN_POINTS, "{} bytes", reply.len());
    }
}
