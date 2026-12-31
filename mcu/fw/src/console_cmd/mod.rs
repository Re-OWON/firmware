//! Main-loop pass of the CDC console: line feed and the per-domain command handlers (one file per
//! domain; cold: mcu/README.md, flash placement).
use crate::Hw;
use crate::pass::state::{DiagState, Pass, PowerState, Work};
#[cfg(feature = "debug-cmds")]
use crate::{
    acquire,
    pass::screen::ScanPage,
    pass::state::{AcqState, UiState},
};
use app::frame_hold::FrameHoldStep;
use console::{Action, Line, ScreenCmd};

// Feature `debug-cmds` (console/Cargo.toml splits the debug commands from the rescue commands that
// every build keeps): the domains below the rescue handlers exist only in a build with it; device,
// probe and flash drop their debug arms without it.
#[cfg(test)]
mod adc_link_tests;
#[cfg(test)]
mod capture_list;
mod console_scpi;
#[cfg(all(test, feature = "cosim"))]
mod cosim;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        unused_variables,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
mod device;
#[cfg(all(test, feature = "debug-cmds"))]
mod fft_frequency_tests;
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
#[cfg(test)]
mod link_tests;
#[cfg(all(test, feature = "debug-cmds"))]
mod loop_exempt_tests;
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
pub(crate) mod ram_loader;
#[cfg(feature = "debug-cmds")]
mod record;
mod reply_queue;
#[cfg(test)]
pub(crate) mod save_cut_tests;
#[cfg(feature = "debug-cmds")]
mod screen;
#[cfg(feature = "debug-cmds")]
mod selfcal;
#[cfg(test)]
mod settings_note_tests;
#[cfg(feature = "debug-cmds")]
mod setup_query;
#[cfg(feature = "debug-cmds")]
mod take_run;
#[cfg(test)]
mod tmc_tests;
use reply_queue::queue_reply;
use {
    console_scpi::console_scpi, device::console_device, flash::console_flash, probe::console_probe,
    ram_loader::console_ram_loader,
};
#[cfg(feature = "debug-cmds")]
use {
    held::console_held, keys::console_keys, loop_stat::console_loop, pages::console_pages,
    record::console_record, screen::console_screen, selfcal::console_selfcal,
    take_run::console_take_run,
};

/// The held FRAME? of `console_dispatch`: served at the first pass that sees the shown frame
/// complete or when its wait ran out. Own frame (its reply line kept console_dispatch above 1024 B
/// at opt-level z).
#[cfg(feature = "debug-cmds")]
#[inline(never)]
fn frame_hold_serve(hw: &mut Hw, w: &mut Work<'_>, power: &mut PowerState, t: Pass) {
    // not in a RAM-loader take: the frame state is in the staging buffer
    if w.acq.ram_loader.active() {
        return;
    }
    if w.pending.frame_hold.step(t.ms, w.acq.take_run.shown_all_valid()) == FrameHoldStep::Serve {
        let mut out = Line::new();
        console_screen(&mut out, ScreenCmd::Frame, hw, w, power);
        queue_reply(w.usb.cdc_tx, out.as_bytes());
    }
}

/// From the first line of a rescue RAM-loader take to the reset the staging buffer is the take's
/// (`ram_loader::take_pass`): every command but the loader's own is refused with `ERR taking image`
/// and does nothing. A parser reply (a refused line) still goes out. README: the trace freezes.
/// Returns true when the line was refused (it must not run).
fn refused_while_taking(
    action: &Action<'_>,
    taking: bool,
    out: &mut Line,
    tx: &mut crate::cdc_tx::TxQueue,
) -> bool {
    let refused = taking && !matches!(action, Action::None | Action::Reply(_) | Action::RamLoad(_));
    if refused {
        out.say(console::reply_lit(console::lit!(b"ERR taking image")));
        queue_reply(tx, out.as_bytes());
    }
    refused
}

/// Feeds the CDC bytes of this pass to the console (up to a suspended SCPI line of its own) and
/// runs each finished line: one match over the command domain (`Action`), one handler per domain; a
/// reply line goes to the CDC queue.
#[inline(never)]
pub(crate) fn console_dispatch(
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
    diag: &mut DiagState,
    console: &mut console::Console,
    t: Pass,
) {
    // A held FRAME? is served at the first pass that sees the shown frame complete (the take-run
    // pass ran after the last console pass, so this is right after a run's upload), or when its
    // wait ran out (answered with lanes 0). A HANG accepted in an earlier pass spins here, its
    // acceptance reply already sent.
    #[cfg(feature = "debug-cmds")]
    device::hang_due(hw, w.usb, w.files, w.pending, t);
    #[cfg(feature = "debug-cmds")]
    frame_hold_serve(hw, w, power, t);
    // a terminal that opens starts clean: no half line and no reply of the one before;
    // a bus reset clears DTR
    if console.link(w.usb.serial.dtr()) {
        w.usb.cdc_tx.clear();
        // its waiting query goes too, with the lines typed behind it (nothing is read from the port
        // during the wait); `pass_usb_service` and `pass_usb_resume` end the wait itself
        if w.usb.scpi.owner() == Some(scpi::Transport::Cdc) {
            w.usb.scpi.device_clear(scpi::Transport::Cdc);
            w.usb.cdc_pos = w.usb.cdc_len;
        }
    }
    while w.usb.cdc_pos < w.usb.cdc_len && w.usb.scpi.owner() != Some(scpi::Transport::Cdc) {
        // one match over the command domain: one handler per domain, nothing passes on to a later
        // handler
        let byte = w.usb.buffer[w.usb.cdc_pos];
        w.usb.cdc_pos += 1;
        w.ui.remote_use = true; // timers: console use = activity
        let mut out = Line::new(); // the one reply line, written by the handler of the command
        let action = console.feed(byte);
        if refused_while_taking(&action, w.acq.ram_loader.active(), &mut out, w.usb.cdc_tx) {
            continue;
        }
        match action {
            Action::None => {}
            Action::Reply(r) => out.say(r),
            Action::Device(c) => {
                console_device(&mut out, c, hw, w, power, t);
            }
            Action::Probe(c) => console_probe(&mut out, c, hw, w.acq, w.ui),
            #[cfg(feature = "debug-cmds")]
            Action::Loop(c) => console_loop(&mut out, c, w.acq, w.ui, diag),
            #[cfg(feature = "debug-cmds")]
            Action::Screen(ScreenCmd::Frame) => {
                match w.pending.frame_hold.request(t.ms, w.acq.take_run.shown_all_valid()) {
                    FrameHoldStep::Serve => {
                        console_screen(&mut out, ScreenCmd::Frame, hw, w, power);
                    }
                    // held: other lines go on, the dump follows (step above)
                    FrameHoldStep::Idle => {}
                }
            }
            #[cfg(feature = "debug-cmds")]
            Action::Screen(c) => {
                console_screen(&mut out, c, hw, w, power);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Keys(c) => {
                console_keys(&mut out, c, hw, w, t);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Selfcal(c) => console_selfcal(&mut out, c, hw, w.acq, w.ui, w.files, t),
            #[cfg(feature = "debug-cmds")]
            Action::TakeRun(c) => {
                console_take_run(&mut out, c, hw, w, power, t);
            }
            #[cfg(feature = "debug-cmds")]
            Action::Held(c) => console_held(&mut out, c, hw, w.acq, t.ms),
            #[cfg(feature = "debug-cmds")]
            Action::Record(c) => console_record(&mut out, c, hw, w.acq, w.pending),
            #[cfg(feature = "debug-cmds")]
            Action::Pages(c) => console_pages(&mut out, c, w.acq),
            Action::Flash(c) => {
                console_flash(&mut out, c, hw, w);
            }
            // SCPI lines: always built, never a debug command.
            Action::Scpi(message) => console_scpi(hw, w.acq, w.ui, w.usb, w.files, message, t),
            // RAM loader (rescue): always built, never a debug command.
            Action::RamLoad(c) => console_ram_loader(&mut out, c, hw, w, power, t),
            // no parser of this build makes these (console/Cargo.toml)
            #[cfg(not(feature = "debug-cmds"))]
            Action::Loop(_)
            | Action::Screen(_)
            | Action::Keys(_)
            | Action::Selfcal(_)
            | Action::TakeRun(_)
            | Action::Held(_)
            | Action::Record(_)
            | Action::Pages(_) => {}
        }
        queue_reply(w.usb.cdc_tx, out.as_bytes());
    }
}

/// Starts the acquisition for a command. A scan before the start shows its page, and the screen is
/// drawn again after it.
#[cfg(feature = "debug-cmds")]
#[inline(never)]
fn start_acquisition(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    start: app::command::Start,
) -> acquire::Outcome {
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let outcome = app.start(start, &mut ports);
    if page.shown {
        ui.redraw.request();
    }
    outcome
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

/// The SAVE line of a finished / refused file save onto the CDC queue (fw pass::files): its Line
/// lives in this cold frame, not in files_body's.
#[inline(never)]
pub(crate) fn push_save_line(tx: &mut crate::cdc_tx::TxQueue, o: &files::Outcome) {
    let mut out = Line::new();
    file_reply(&mut out, FileReply::Save(o));
    queue_reply(tx, out.as_bytes());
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
