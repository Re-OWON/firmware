//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// Starts the read-out a `:DATa:WAVe:SCReen:CHn?` waits for. A host read-out preempts the take-run
/// run (take.rs abort; Failed): the claim is refused while a run holds the read-out.
pub(super) fn screen_start(
    fpga: &mut impl fpgamap::Bus,
    acq: &mut AcqState,
    usb: &mut UsbState,
    ms: u32,
    ch: scope_core::channel::ChannelId,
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

/// The suspended screen read-out of `pass_usb_resume` (a CHn? waits for its record): polled while a
/// message is suspended, resumed when the record is READY. Not named pass_*: cold
/// (mcu/fw/memory.x); the architecture gate keeps every main-loop pass_* function hot.
#[inline(never)]
pub(super) fn usb_resume_read(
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
            // the page of the options and the record of now: the job holds the list of the options
            // before a set until its next take run (`DecodeJob::lists_of`)
            let options = acq.app.settings().decode();
            let list = acq.app.settings().decode_list();
            let rec = acq.acquire.engine.record();
            let now = acq.app.acq_setup().as_ref().map(|s| (s, &rec));
            Some(
                acq.decode.lists_of(rec.gen, options, list, now)
                    && acq.decode.remote_page(Some(page)).is_some(),
            )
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
        // a READY record is already popped and released (poll), so a dropped message leaves nothing
        // taken the owner resumes (busy = an owner; the session keeps no suspension without one)
        if usb.scpi.owner() == Some(scpi::Transport::Cdc) {
            let facts = remote_facts(&mut usb.instrument, ui, acq, fpga);
            // an overflow drops only what the resume wrote (ScpiReply's mark)
            let mut run = instrument::Remote::resumed(&mut usb.instrument, &acq.app, &facts, read);
            // the console reads no byte while it owns a waiting message (the feed loop in
            // console_cmd/mod.rs stops), so the message is still in the line buffer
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
        if let Some(ch) = pass_wait_start(usb, ui, ms) {
            screen_start(fpga, acq, usb, ms, ch); // the next CHn? of the same message
        }
    }
}
