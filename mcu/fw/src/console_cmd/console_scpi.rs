//! Console domain handler: console SCPI lines (cold: mcu/README.md, flash placement).
use super::queue_reply;
use crate::pass::scpi_link::{remote_facts, scpi_after};
use crate::pass::state::{AcqState, FileState, Pass, UiState, UsbState};
use crate::{Hw, instrument};

/// Console SCPI line (one engine with USBTMC: remote_facts, execute, scpi_after).
#[inline(never)]
pub(super) fn console_scpi(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    message: &[u8],
    t: Pass,
) {
    // a USBTMC message is suspended (screen read): the engine has one owner
    // (the console's own suspended line stops the feed, console_dispatch: a busy session here is
    // USBTMC's)
    if usb.scpi.busy() {
        queue_reply(usb.cdc_tx, console::lit!(b"ERR SCPI busy (USBTMC read in progress)\r\n"));
        return;
    }
    {
        let facts = remote_facts(&mut usb.instrument, ui, acq, &mut hw.fpga);
        // Suspended: the console owns the message (resumed in pass_usb_resume);
        // overflow: the session's rule
        usb.scpi.execute(
            scpi::Transport::Cdc,
            &mut instrument::Remote::new(&mut usb.instrument, &acq.app, &facts),
            message,
            &mut usb.cdc_tx.scpi_reply(),
        );
    }
    scpi_after(usb, ui, acq, files, t.ms, hw);
}
