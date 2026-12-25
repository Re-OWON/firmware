//! Main-loop pass of the CDC console: line feed and the per-domain command handlers (one file per domain, cold: memory.x slow block).
use crate::pass::state::{
    AcqState, DiagState, FileState, Pass, Pending, PowerState, UiState, UsbState, Work,
};
use crate::{Hw, spi_flash};
use app::frame_hold::FrameHoldStep;
use console::{Action, Line, ScreenCmd};

// debug-cmds (console/Cargo.toml: the debug set and the rescue set every build keeps): the domains below the rescue
// handlers exist only in the on build; device, probe and flash drop their debug arms.
#[cfg(feature = "debug-cmds")]
mod bus_test;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        dead_code,
        unused_imports,
        unused_variables,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
mod device;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
pub(crate) mod dset;
mod file_lines;
#[cfg(test)]
mod file_lines_tests;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
pub(crate) mod flash;
#[cfg(feature = "debug-cmds")]
mod held;
#[cfg(test)]
pub(crate) mod host_harness;
#[cfg(feature = "debug-cmds")]
mod keys;
#[cfg(feature = "debug-cmds")]
mod loop_stat;
#[cfg(feature = "debug-cmds")]
mod pages;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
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
mod setup_query;
#[cfg(feature = "debug-cmds")]
mod shadow;
use {device::console_device, flash::console_flash, probe::console_probe};
#[cfg(feature = "debug-cmds")]
use {
    keys::console_keys, loop_stat::console_loop, pages::console_pages, record::console_record,
    scpi::console_scpi, screen::console_screen, selfcal::console_selfcal, shadow::console_shadow,
};

/// What a command leaves behind: its reply line (empty = no reply) and the work of later passes.
pub(crate) struct Answer<'a> {
    pub(crate) out: &'a mut Line,
    pub(crate) pending: &'a mut Pending,
}

/// The held FRAME? of `console_dispatch`: served at the first pass that sees the shown frame complete or when its wait ran
/// out. Own frame (its reply line kept console_dispatch above 1024 B at opt-level z).
#[cfg(feature = "debug-cmds")]
#[inline(never)]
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
        let mut out = Line::new();
        console_screen(
            Answer { out: &mut out, pending },
            ScreenCmd::Frame,
            hw,
            acq,
            ui,
            usb,
            files,
            power,
        );
        let _ = usb.cdc_tx.push(out.as_bytes());
    }
}

/// Feeds the CDC bytes of this pass to the console (up to a suspended SCPI line of its own) and runs each finished line:
/// one match over the command domain (`Action`), one handler per domain; a reply line goes to the CDC queue.
#[inline(never)]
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
        let byte = usb.buffer[usb.cdc_pos];
        usb.cdc_pos += 1;
        ui.remote_use = true; // timers: console use = activity
        let mut out = Line::new(); // the one reply line, written by the handler of the command
        let stat = |l: &mut Line| stat_line(l, hw, &usb.disk, files);
        let a = Answer { out: &mut out, pending };
        match usb.console.feed(byte, &stat) {
            Action::None => {}
            Action::Reply(r) => a.out.say(r),
            Action::Device(c) => {
                let mut w = Work { acq, ui, usb, files, pending: a.pending };
                console_device(a.out, c, hw, &mut w, power, t);
            }
            Action::Probe(c) => console_probe(a.out, c, hw, ui, usb, a.pending),
            #[cfg(feature = "debug-cmds")]
            Action::Loop(c) => console_loop(a.out, c, acq, ui, diag),
            #[cfg(feature = "debug-cmds")]
            Action::Screen(ScreenCmd::Frame) => {
                match a.pending.frame_hold.request(t.ms, acq.shadow.shown_all_valid()) {
                    FrameHoldStep::Serve => {
                        console_screen(a, ScreenCmd::Frame, hw, acq, ui, usb, files, power);
                    }
                    FrameHoldStep::Idle => {} // held: other lines go on, the dump follows (step above)
                }
            }
            #[cfg(feature = "debug-cmds")]
            Action::Screen(c) => {
                console_screen(a, c, hw, acq, ui, usb, files, power);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Keys(c) => {
                let mut w = Work { acq, ui, usb, files, pending: a.pending };
                console_keys(a.out, c, hw, &mut w, power, t);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Selfcal(c) => console_selfcal(a.out, c, hw, acq, ui, files, t),
            #[cfg(feature = "debug-cmds")]
            Action::Shadow(c) => {
                let mut w = Work { acq, ui, usb, files, pending: a.pending };
                console_shadow(a.out, c, hw, &mut w, power, t);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Record(c) => console_record(a.out, c, hw, acq, a.pending),
            #[cfg(feature = "debug-cmds")]
            Action::Pages(c) => console_pages(a.out, c, acq),
            Action::Flash(c) => {
                let mut w = Work { acq, ui, usb, files, pending: a.pending };
                console_flash(a.out, c, hw, &mut w, power);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Scpi(c) => console_scpi(c, hw, acq, ui, usb, files, t),
            // no parser of this build makes these (console/Cargo.toml)
            #[cfg(not(feature = "debug-cmds"))]
            Action::Loop(_)
            | Action::Screen(_)
            | Action::Keys(_)
            | Action::Selfcal(_)
            | Action::Shadow(_)
            | Action::Record(_)
            | Action::Pages(_)
            | Action::Scpi(_) => {}
        }
        let _ = usb.cdc_tx.push(out.as_bytes());
    }
}

/// The `STAT?` line, from the drive and settings counters.
#[inline(never)]
fn stat_line(out: &mut Line, hw: &Hw, disk: &crate::msc::Disk, files: &FileState) {
    use console::reply::device::{SpiState, Stat, stat};
    let spi = match &hw.flash {
        Ok(chip) => SpiState::Id(chip.id()),
        Err(spi_flash::FlashError::WrongId(id)) => SpiState::WrongId(*id),
        Err(_) => SpiState::InitFailed,
    };
    stat(
        out,
        &Stat {
            written: disk.blocks_written(),
            skipped: disk.blocks_skipped(),
            errors: disk.errors,
            spi,
            set: files.saver.opened.name(),
            seq: files.saver.seq(),
            saves: files.saver.writes,
            save_errors: files.saver.errors,
            table_refused: disk.table_refused,
            pc_writes_stopped: disk.pc_writes_stopped(),
            prevent: disk.mount.prevent,
            allow: disk.mount.allow,
            suspend: disk.mount.suspend,
            session: disk.mount.session(),
            stale: disk.mount.stale(),
            stale_refused: disk.mount.refused,
            ua_opcode: disk.mount.ua_opcode,
            table: files.calib.table.name(),
        },
    );
}

pub(crate) use file_lines::FileReply;

/// The words of a `PHASE SCAN` / `RELOAD` refusal after `ERR <command>`.
fn scan_busy_text(busy: app::scangate::Busy) -> &'static str {
    match busy {
        app::scangate::Busy::Readout => "read-out busy",
        app::scangate::Busy::Screenshot => "busy",
        app::scangate::Busy::Held => "held",
    }
}

/// The fw call of the files crate's console lines (files hands plain data and has no console
/// dependency; the field mapping is `file_lines::file_reply`, host-tested): `SAVE <name>
/// <note> ms <ms> bytes <len>` / `SAVE <name> <note> ms <ms>` (screenshot) and `REF mask ..`. Not
/// inlined and cold (this module): its Line is built in the caller's reply slot (`REF?`) or in
/// `push_save_line`'s frame, never in a pass frame of the main loop (the main frame gate of the
/// stack-frame budget check).
#[inline(never)]
pub(crate) fn file_reply(out: &mut Line, r: FileReply<'_>) {
    out.say(file_lines::file_reply(r));
}

/// The SAVE line of a finished / refused file save onto the CDC queue (fw pass::files): its Line lives in this cold
/// frame, not in files_body's.
#[inline(never)]
pub(crate) fn push_save_line(tx: &mut crate::cdc_tx::TxQueue, o: &files::Outcome) {
    let mut out = Line::new();
    file_reply(&mut out, FileReply::Save(o));
    let _ = tx.push(out.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::scan_busy_text;
    use app::scangate::Busy;

    #[test]
    fn a_refused_scan_or_reload_says_why() {
        let line = |command: &'static str, busy| {
            let mut out = console::Line::new();
            out.say(console::reply::record::err(command, &scan_busy_text(busy)));
            std::string::String::from_utf8(out.as_bytes().to_vec()).unwrap()
        };
        assert_eq!(line("PHASE SCAN", Busy::Readout), "ERR PHASE SCAN read-out busy\r\n");
        assert_eq!(line("PHASE SCAN", Busy::Screenshot), "ERR PHASE SCAN busy\r\n");
        assert_eq!(line("PHASE SCAN", Busy::Held), "ERR PHASE SCAN held\r\n");
        assert_eq!(line("RELOAD", Busy::Readout), "ERR RELOAD read-out busy\r\n");
        assert_eq!(line("RELOAD", Busy::Screenshot), "ERR RELOAD busy\r\n");
    }
}
