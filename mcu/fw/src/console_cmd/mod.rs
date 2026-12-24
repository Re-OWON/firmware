//! Main-loop pass of the CDC console: line feed and the per-domain command handlers (one file per domain, cold: memory.x slow block).
use crate::pass::state::{
    AcqState, DiagState, FileState, Pass, Pending, PowerState, UiState, UsbState,
};
use crate::{Hw, spi_flash};
use app::frame_hold::FrameHoldStep;
use console::{Action, ScreenCmd};

// debug-cmds (console/Cargo.toml: the debug set and the rescue set every build keeps): the domains below the rescue
// handlers exist only in the on build; device, probe and flash drop their debug arms.
mod device;
pub(crate) mod dset;
pub(crate) mod flash;
#[cfg(test)]
pub(crate) mod host_harness;
#[cfg(feature = "debug-cmds")]
mod keys;
#[cfg(feature = "debug-cmds")]
mod loop_stat;
#[cfg(feature = "debug-cmds")]
mod pages;
mod probe;
#[cfg(feature = "debug-cmds")]
mod record;
#[cfg(test)]
mod save_cut_tests;
#[cfg(feature = "debug-cmds")]
mod scpi;
#[cfg(feature = "debug-cmds")]
mod screen;
#[cfg(feature = "debug-cmds")]
mod selfcal;
#[cfg(test)]
mod settings_note_tests;
#[cfg(feature = "debug-cmds")]
mod shadow;
use {device::console_device, flash::console_flash, probe::console_probe};
#[cfg(feature = "debug-cmds")]
use {
    keys::console_keys, loop_stat::console_loop, pages::console_pages, record::console_record,
    scpi::console_scpi, screen::console_screen, selfcal::console_selfcal, shadow::console_shadow,
};

/// The held FRAME? of `console_dispatch`: served at the first pass that sees the shown frame complete or when its wait ran
/// out. Own frame (its reply line kept console_dispatch above 1024 B at opt-level z).
#[cfg(feature = "debug-cmds")]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn frame_hold_serve(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &mut PowerState,
    pending: &mut Pending,
    t: Pass,
) {
    if pending.frame_hold.step(t.ms, acq.shadow.shown_all_valid()) == FrameHoldStep::Serve {
        if let Action::Reply(line) =
            console_screen(ScreenCmd::Frame, hw, acq, ui, usb, files, power, pending)
        {
            let _ = usb.cdc_tx.push(line.as_bytes());
        }
    }
}

/// Feeds the CDC bytes of this pass to the console (up to a suspended SCPI line of its own) and runs each finished line:
/// one match over the command domain (`Action`), one handler per domain; a reply line goes to the CDC queue.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn console_dispatch(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &mut PowerState,
    diag: &mut DiagState,
    pending: &mut Pending,
    t: Pass,
) {
    // A held FRAME? is served at the first pass that sees the shown frame complete (the shadow pass ran after
    // the last console pass, so this is right after a run's upload), or when its wait ran out (answered with lanes 0).
    // HANG (cleanup2): a hang accepted in an earlier pass spins here, its acceptance reply already sent.
    #[cfg(feature = "debug-cmds")]
    device::hang_due(hw, usb, files, pending, t);
    #[cfg(feature = "debug-cmds")]
    frame_hold_serve(hw, acq, ui, usb, files, power, pending, t);
    while usb.cdc_pos < usb.cdc_len && usb.scpi.owner() != Some(::scpi::Transport::Cdc) {
        // one match over the command domain: one handler per domain, nothing passes on to a later handler
        let action = match console_feed(hw, usb, files, ui) {
            Action::None => Action::None,
            reply @ Action::Reply(_) => reply,
            Action::Device(c) => console_device(c, hw, acq, ui, usb, files, power, pending, t),
            Action::Probe(c) => console_probe(c, hw, ui, usb, pending),
            #[cfg(feature = "debug-cmds")]
            Action::Loop(c) => console_loop(c, acq, ui, diag),
            #[cfg(feature = "debug-cmds")]
            Action::Screen(ScreenCmd::Frame) => {
                match pending.frame_hold.request(t.ms, acq.shadow.shown_all_valid()) {
                    FrameHoldStep::Serve => {
                        console_screen(ScreenCmd::Frame, hw, acq, ui, usb, files, power, pending)
                    }
                    FrameHoldStep::Idle => Action::None, // held: other lines go on, the dump follows (step above)
                }
            }
            #[cfg(feature = "debug-cmds")]
            Action::Screen(c) => console_screen(c, hw, acq, ui, usb, files, power, pending),
            #[cfg(feature = "debug-cmds")]
            Action::Keys(c) => console_keys(c, hw, acq, ui, usb, files, power, pending, t),
            #[cfg(feature = "debug-cmds")]
            Action::Selfcal(c) => console_selfcal(c, hw, acq, ui, files, t),
            #[cfg(feature = "debug-cmds")]
            Action::Shadow(c) => console_shadow(c, hw, acq, ui, usb, files, power, pending, t),
            #[cfg(feature = "debug-cmds")]
            Action::Record(c) => console_record(c, hw, acq, pending),
            #[cfg(feature = "debug-cmds")]
            Action::Pages(c) => console_pages(c, acq),
            Action::Flash(c) => console_flash(c, hw, acq, ui, usb, files, power, pending),
            #[cfg(feature = "debug-cmds")]
            Action::Scpi(c) => console_scpi(c, hw, acq, ui, usb, files, t),
            #[cfg(not(feature = "debug-cmds"))]
            _ => Action::None, // the debug domains: never parsed in this build
        };
        if let Action::Reply(line) = action {
            let _ = usb.cdc_tx.push(line.as_bytes());
        }
    }
}

/// One CDC byte into the console line editor (STAT? is answered there, from the drive and settings counters).
#[cfg_attr(target_os = "none", optimize(size))]
#[inline(never)] // own frame (parse + reply Line); inlined at opt-level z it pushed console_dispatch past 1024 B
fn console_feed(hw: &Hw, usb: &mut UsbState, files: &FileState, ui: &mut UiState) -> Action {
    let byte = usb.buffer[usb.cdc_pos];
    usb.cdc_pos += 1;
    let stat = |out: &mut console::Line| {
        use console::reply::device::{SpiState, Stat, stat};
        let spi = match &hw.flash {
            Ok(chip) => SpiState::Id(chip.id()),
            Err(spi_flash::FlashError::WrongId(id)) => SpiState::WrongId(*id),
            Err(_) => SpiState::InitFailed,
        };
        stat(
            out,
            &Stat {
                written: usb.disk.blocks_written,
                skipped: usb.disk.blocks_skipped,
                errors: usb.disk.errors,
                spi,
                set: files.saver.opened.name(),
                seq: files.saver.seq(),
                saves: files.saver.writes,
                save_errors: files.saver.errors,
                table_refused: usb.disk.table_refused,
                pc_writes_stopped: usb.disk.pc_writes_stopped(),
                prevent: usb.disk.mount.prevent,
                allow: usb.disk.mount.allow,
                suspend: usb.disk.mount.suspend,
                session: usb.disk.mount.session(),
                stale: usb.disk.mount.stale(),
                stale_refused: usb.disk.mount.refused,
                ua_opcode: usb.disk.mount.ua_opcode,
                table: files.calib.table.name(),
            },
        );
    };
    ui.remote_use = true; // timers: console use = activity
    usb.console.feed(byte, &stat)
}

/// What `file_reply` formats: a finished / refused file save (CSV, screenshot) or the `REF?` data.
pub(crate) use filereply::FileReply;

/// The fw call of the files crate's console lines (files hands plain data and has no console
/// dependency; the field-to-argument mapping is `filereply::file_reply`, host-tested): `SAVE <name>
/// <note> ms <ms> bytes <len>` / `SAVE <name> <note> ms <ms>` (screenshot) and `REF mask ..`. Not
/// inlined and cold (this module): its Line is built in the caller's reply slot (`REF?`) or in
/// `push_save_line`'s frame, never in a pass frame of the main loop (the main frame gate of the
/// stack-frame budget check).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn file_reply(r: FileReply<'_>) -> console::Action {
    filereply::file_reply(r)
}

/// The SAVE line of a finished / refused file save onto the CDC queue (fw pass::files): its Line lives in this cold
/// frame, not in files_body's.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn push_save_line(tx: &mut console::TxQueue, o: &files::Outcome) {
    if let console::Action::Reply(line) = file_reply(FileReply::Save(o)) {
        let _ = tx.push(line.as_bytes());
    }
}
