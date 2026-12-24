//! Console domain handler: console SCPI lines (cold: memory.x slow block by module pattern).
use crate::pass::scpi_link::{scpi_after, scpi_sync};
use crate::pass::state::{AcqState, FileState, Pass, UiState, UsbState};
use crate::{Hw, instrument};
use console::{Action, ScpiCmd};

/// Console lines of a console SCPI line (one engine with USBTMC: scpi_sync, execute, scpi_after).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_scpi(
    cmd: ScpiCmd,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    t: Pass,
) -> Action {
    let Pass { ms, .. } = t;
    match cmd {
        // a USBTMC message is suspended (screen read): the engine has one owner
        // (the console's own suspended line stops the feed, console_dispatch: a busy session here is USBTMC's)
        ScpiCmd::Line if usb.scpi.busy() => {
            console::reply_lit(console::lit!(b"ERR SCPI busy (USBTMC read in progress)"))
        }
        ScpiCmd::Line => {
            let facts = scpi_sync(
                &mut usb.instrument,
                ui,
                &acq.app,
                &acq.acquire,
                &acq.shadow,
                &*acq.decode,
                &mut hw.fpga,
            );
            // Suspended: the console owns the message (resumed in pass_usb_service); overflow: the session's rule
            let mut run = instrument::Remote::new(&mut usb.instrument, &acq.app, &facts);
            usb.scpi.execute(
                scpi::Transport::Cdc,
                &mut run,
                usb.console.scpi_message(),
                &mut usb.cdc_tx.scpi_reply(),
            );
            scpi_after(
                &mut usb.scpi,
                &mut usb.instrument,
                ui,
                acq,
                &files.saver.saved.selfcal,
                &mut files.ref_io,
                ms,
                &mut hw.fpga,
            );
            Action::None
        }
    }
}
