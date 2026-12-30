//! Console domain handler of the rescue RAM loader (in every build, not a debug command): take a
//! loader image into the staging buffer line by line and start it. The pure take state is
//! `app::ram_loader::RamLoader` (held in `AcqState`); this handler does the byte writes into the
//! staging view (`pass::state::with_staging`) and the checks on `RAMLOADGO`. The staging buffer is
//! the take-run memory, so a take owns it from the first `RAMLOAD` to the reset: `main_pass` runs
//! `take_pass` only, and the take ends in the loader (`handover::start_loader`) or, on `RAMLOADX`,
//! the time-out or a refused `RAMLOADGO`, in the restart of console REBOOT.
use crate::console_cmd::console_dispatch;
use crate::console_cmd::device::REBOOT_DELAY_CYCLES;
use crate::console_cmd::flash::low_battery_reply;
use crate::console_cmd::reply_queue::queue_reply;
use crate::pass::acq::pass_reboot;
use crate::pass::battery::BatterySource;
use crate::pass::screen::{BandHw, show_busy_page};
use crate::pass::state::{DiagState, Pass, PowerState, Time, Work, staging_start, with_staging};
use crate::pass::usb_io::{pass_usb_poll, pass_usb_send};
use crate::{Hw, handover};
use app::ram_loader::BeginRefusal;
use console::{Line, RamLoadCmd};
use crc32::crc32;
use settings::loader_image::{self, Header, Refusal};
use settings::loader_take::LoadError;

/// The main-loop pass while a take owns the take-run memory (`RamLoader::active`), in place of
/// every pass of `main_pass` behind `pass_power`: the USB poll, the console (the loader's lines;
/// every other one is refused), the time-out, the restart of an ended take, CDC transmit and the
/// drive. No key, measure, SCPI over USBTMC, file step, take run or draw: each uses the take-run
/// memory or starts a task that does. The glass keeps its last frame.
#[inline(never)]
pub(crate) fn take_pass(
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
    diag: &mut DiagState,
    console: &mut console::Console,
    t: Pass,
) {
    pass_usb_poll(w.usb);
    console_dispatch(hw, w, power, diag, console, t);
    // A drive transfer leaves the drive free at its end until the drive step of the next pass
    // (`pass_usb_send` below), so a waiting start gets its turn here before the next transfer.
    if w.acq.ram_loader.tick(t.ms, app::ram_loader::TIMEOUT_MS, w.usb.disk.busy()) {
        waiting_start(hw, w, power, t);
    }
    // An ended take restarts the scope as console REBOOT does (the reply goes out, the files and
    // settings are flushed). REBOOT refuses to cut a drive transfer; here the restart waits for its
    // end (the drive is served below).
    if w.acq.ram_loader.ended() && w.pending.reboot_at.is_none() && !w.usb.disk.busy() {
        w.pending.reboot_at = Some(t.now.wrapping_add(REBOOT_DELAY_CYCLES));
    }
    pass_reboot(hw, w, t.now);
    pass_usb_send(hw, w.usb);
}

/// `RAMLOADGO` again for a start that waited for the drive; a refusal goes out as its reply.
#[inline(never)]
fn waiting_start(hw: &mut Hw, w: &mut Work<'_>, power: &mut PowerState, t: Pass) {
    let mut out = Line::new();
    console_ram_loader(&mut out, RamLoadCmd::Start, hw, w, power, t);
    queue_reply(w.usb.cdc_tx, out.as_bytes());
}

/// `RAMLOAD` / `RAMLOADW` / `RAMLOADX` / `RAMLOADGO`.
#[inline(never)]
pub(super) fn console_ram_loader(
    out: &mut Line,
    cmd: RamLoadCmd<'_>,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
    t: Pass,
) {
    match cmd {
        RamLoadCmd::Begin { len } => {
            let first = !w.acq.ram_loader.active();
            match w.acq.ram_loader.begin(len, t.ms) {
                Ok(()) => {
                    if first {
                        // the run in flight is released while its buffers still stand
                        w.acq.take_run.abort(&mut hw.fpga);
                    }
                    #[cfg(feature = "debug-cmds")]
                    w.acq.acquire.forget_phase_log();
                    out.say(console::reply_lit(console::lit!(b"RAMLOAD ok")));
                }
                Err(e) => out.say(console::reply_lit(match e {
                    BeginRefusal::Length => console::lit!(b"ERR RAMLOAD length"),
                    BeginRefusal::Restarting => console::lit!(b"ERR RAMLOAD restarting"),
                })),
            }
        }
        RamLoadCmd::Write { off, data } => {
            let mut bytes = [0u8; console::RAMLOADW_MAX];
            let bytes = data.decode(&mut bytes);
            match w.acq.ram_loader.write(off, bytes.len() as u32, t.ms) {
                // the tracker took the line, so `off + bytes.len() <= len <= MAX_LEN <= staging
                // length`
                Ok(()) => {
                    with_staging(w.acq, |buf| {
                        buf[off as usize..off as usize + bytes.len()].copy_from_slice(bytes);
                    });
                    out.say(console::reply_lit(console::lit!(b"RAMLOADW ok")));
                }
                // a refused write line keeps the take: the host sends the right line again
                Err(e) => out.say(console::reply_lit(match e {
                    LoadError::NotStarted => console::lit!(b"ERR RAMLOADW not started"),
                    LoadError::Gap { .. } => console::lit!(b"ERR RAMLOADW offset"),
                    LoadError::Overrun => console::lit!(b"ERR RAMLOADW past end"),
                    LoadError::Length => console::lit!(b"ERR RAMLOADW length"),
                })),
            }
        }
        RamLoadCmd::Cancel => {
            w.acq.ram_loader.end();
            out.say(console::reply_lit(console::lit!(b"RAMLOADX ok")));
        }
        RamLoadCmd::Start => {
            // without a take nothing ends, so nothing restarts
            let Some(len) = w.acq.ram_loader.image_len() else {
                out.say(console::reply_lit(console::lit!(b"ERR RAMLOADGO not started")));
                return;
            };
            match start_checks(out, hw, w, power, len as usize, t.ms) {
                Checked::Start(header) => hand_over_to_loader(hw, w, &header),
                Checked::Waits => {} // no reply yet, `take_pass` tries again
                Checked::Refused => w.acq.ram_loader.end(),
            }
        }
    }
}

/// What the checks of `RAMLOADGO` give.
enum Checked {
    /// All passed: the header of the staged image.
    Start(Header),
    /// Only a drive transfer runs, the start waits for its end.
    Waits,
    /// One failed, its refusal is said.
    Refused,
}

/// The checks of `RAMLOADGO` on the take of `len` bytes, in order.
fn start_checks(
    out: &mut Line,
    hw: &Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    len: usize,
    ms: u32,
) -> Checked {
    // 1. every declared byte is in
    if !w.acq.ram_loader.complete() {
        out.say(console::reply_lit(console::lit!(b"ERR RAMLOADGO incomplete")));
        return Checked::Refused;
    }
    // 2. the header, link address, length, entry and CRC of the staged image
    let image_crc = |bytes: &[u8]| crc32(0, bytes);
    let header = match with_staging(w.acq, |buf| loader_image::check(&mut buf[..len], image_crc)) {
        Ok(h) => h,
        Err(r) => {
            out.say(console::reply_lit(match r {
                Refusal::NoHeader => console::lit!(b"ERR RAMLOADGO no header"),
                Refusal::LinkAddress => console::lit!(b"ERR RAMLOADGO link address"),
                Refusal::Length => console::lit!(b"ERR RAMLOADGO length"),
                Refusal::Entry => console::lit!(b"ERR RAMLOADGO entry"),
                Refusal::Crc => console::lit!(b"ERR RAMLOADGO crc"),
            }));
            return Checked::Refused;
        }
    };
    // 3. the battery floor (the jump leaves the app, so a weak cell must not brown out)
    let floor = app::low_battery::flash_floor(
        BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: power.battery_force }.mv(),
    );
    if let Err(low) = floor {
        low_battery_reply(out, "RAMLOADGO", low);
        return Checked::Refused;
    }
    // 4. no task runs: a drive transfer (the loader reuses its paths), a data log, a file save, an
    // arbitrary-wave load or a Self-cal would be cut by the jump. The transfer alone comes to its
    // end during a take, so the start waits for it.
    let tasks =
        crate::task::list(w.acq.app.selfcal(), w.files, &w.usb.disk, w.acq.acquire.readout());
    let kept_busy = tasks.busy_in_take();
    if kept_busy || w.usb.disk.busy() {
        if !kept_busy && w.acq.ram_loader.start_waits(ms) {
            return Checked::Waits;
        }
        out.say(console::reply_lit(console::lit!(b"ERR RAMLOADGO busy")));
        return Checked::Refused;
    }
    Checked::Start(header)
}

/// Write a pending settings change (the flush of REBOOT; no task runs, no drive transfer), draw the
/// note line and start the loader. The source is the whole staging buffer (`staging_start`, at or
/// above `LINK_ADDR` by the memory.x assert); `words` rounds the image length up to words; the
/// entry is `LINK_ADDR + entry_offset` and carries the Thumb bit. Never returns.
fn hand_over_to_loader(hw: &mut Hw, w: &mut Work<'_>, header: &Header) -> ! {
    {
        let mut kick = hw.time().kick();
        // the loader follows: no end of a log to tell
        let _ = w.files.flush_now(&mut hw.store().drive(&mut kick, &mut w.usb.disk));
    }
    let io = BandHw { fpga: &mut hw.fpga, dma: &mut hw.dma, clock: hw.clock };
    show_busy_page(&mut w.ui.sweep, w.ui.frame, io, ui::busy_page::Page::RamLoader);
    let src = staging_start();
    let words = header.image_length.div_ceil(4) as usize;
    let entry = loader_image::LINK_ADDR + header.entry_offset;
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    handover::start_loader(&hw.gpiob, &mut kick, src, words, entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_cmd::host_harness::{
        Harness, PASS_MS, PASSES_PER_LINE, StagingLock, drive_with, staging_lock,
    };
    use console::{Action, Console};
    use settings::loader_image::{LEN, LINK_ADDR, MAX_LEN};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::{format, string::String, vec, vec::Vec};

    /// Passes in which an ended take must have restarted the scope (the reply leaves first).
    const RESTART_PASSES: u32 = 20;

    /// A scope on the fw's own `STAGING` with a battery that passes the floor: what the take
    /// overwrites is what the passes would use.
    fn scope(lock: &StagingLock) -> Harness {
        let h = Harness::boot_on_staging(lock, drive_with(&[]));
        h.s.power.battery_force = Some(3600);
        h
    }

    /// `len` bytes with `header` in front and the CRC that fits them.
    fn image_of(header: Header, len: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..len).map(|n| n as u8).collect();
        bytes[..LEN].copy_from_slice(&header.pack(0));
        let crc = crc32(0, &bytes);
        bytes[..LEN].copy_from_slice(&header.pack(crc));
        bytes
    }

    /// The header of a loadable image of `len` bytes.
    fn header(len: usize) -> Header {
        Header {
            link_addr: LINK_ADDR,
            entry_offset: 0x41,
            image_length: len as u32,
            loader_version: 7,
        }
    }

    /// A whole valid loader image of `len` bytes.
    fn image(len: usize) -> Vec<u8> {
        image_of(header(len), len)
    }

    /// Runs one `RamLoadCmd` through the handler on the harness state (no passes, so the test keeps
    /// control of the battery and the drive) and returns the reply line, trimmed.
    fn run(h: &mut Harness, cmd: RamLoadCmd<'_>) -> String {
        let mut out = Line::new();
        let crate::State { hw, acq, ui, usb, files, power, pending, .. } = &mut h.s;
        let mut w = Work { acq, ui, usb, files, pending };
        let t = Pass { now: 0, ms: 0 };
        console_ram_loader(&mut out, cmd, hw, &mut w, power, t);
        String::from_utf8_lossy(out.as_bytes()).trim_end().into()
    }

    /// The text of one `RAMLOADW <off> <hex bytes>` line.
    fn write_text(off: usize, bytes: &[u8]) -> String {
        let mut text = format!("RAMLOADW {off:x} ");
        for b in bytes {
            text.push_str(&format!("{b:02x}"));
        }
        text
    }

    /// One `RAMLOADW` line through the handler.
    fn write_line(h: &mut Harness, off: usize, bytes: &[u8]) -> String {
        let mut c = Console::new();
        for &b in write_text(off, bytes).as_bytes() {
            c.feed(b);
        }
        match c.feed(b'\n') {
            Action::RamLoad(cmd) => run(h, cmd),
            other => panic!("not a RAMLOADW: {:?}", core::mem::discriminant(&other)),
        }
    }

    /// `RAMLOAD <len>` and then `bytes` in `RAMLOADW` lines of up to 128 bytes; every line must be
    /// taken. `bytes` shorter than `len` leaves the take incomplete.
    fn stage(h: &mut Harness, len: usize, bytes: &[u8]) {
        assert_eq!(run(h, RamLoadCmd::Begin { len: len as u32 }), "RAMLOAD ok");
        for (i, chunk) in bytes.chunks(console::RAMLOADW_MAX).enumerate() {
            assert_eq!(write_line(h, i * console::RAMLOADW_MAX, chunk), "RAMLOADW ok", "chunk {i}");
        }
    }

    /// Answers the harness FPGA so one record is granted (as `fwhost_a_granted_record_becomes_a_
    /// trace`): a take run would read the FIFO.
    fn grant_a_record(h: &mut Harness) {
        use fpgamap::regs;
        let fpga = &mut h.s.hw.fpga.ungated().0;
        for (reg, value) in [
            (regs::STATUS.addr(), regs::status::TAKE_READY),
            (regs::TAKE_LEN.addr(), 0x4000),
            (regs::RECORD_FIFO.dma_source(), 0x8080),
        ] {
            fpga.rows.answer(reg, value);
        }
        fpga.clear_log();
    }

    /// True when the passes since `grant_a_record` read the record FIFO (a take run ran).
    fn took_a_record(h: &mut Harness) -> bool {
        use fpgamap::regs;
        h.s.hw.fpga.ungated().0.ops().iter().any(|op| *op == ('r', regs::RECORD_FIFO.dma_source()))
    }

    /// The next `passes` passes end in the restart of the scope (the host double of the reset
    /// panics "restart") and none of them runs the take loop on the staged bytes.
    fn restarts_within(h: &mut Harness, passes: u32) {
        grant_a_record(h);
        let end = catch_unwind(AssertUnwindSafe(|| h.passes(passes)));
        let panic = end.expect_err("the scope ran on after the take ended");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"restart"), "a pass failed on staged bytes");
        assert!(!took_a_record(h), "a record was taken on the staged bytes");
    }

    #[test]
    fn fwhost_a_take_over_many_passes_keeps_every_image_byte_and_starts_the_loader() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        let img = image(MAX_LEN);
        grant_a_record(&mut h);
        assert_eq!(h.line(&format!("RAMLOAD {}", img.len())).trim(), "RAMLOAD ok");
        for (i, chunk) in img.chunks(console::RAMLOADW_MAX).enumerate() {
            let reply = h.line(&write_text(i * console::RAMLOADW_MAX, chunk));
            assert_eq!(reply.trim(), "RAMLOADW ok", "chunk {i}");
        }
        assert!(!took_a_record(&mut h), "a record was taken while the image was staged");
        let staged = with_staging(h.s.acq, |buf| buf[..img.len()].to_vec());
        let differ: Vec<usize> = (0..img.len()).filter(|&n| staged[n] != img[n]).collect();
        assert!(differ.is_empty(), "staged bytes changed by a pass at offsets {differ:?}");
        // every check passes: the host double of the handover panics (it never returns)
        let start = catch_unwind(AssertUnwindSafe(|| h.line("RAMLOADGO")));
        assert_eq!(start.unwrap_err().downcast_ref::<&str>(), Some(&"ram loader start"));
    }

    #[test]
    fn fwhost_a_cancelled_take_of_ff_bytes_restarts_the_scope() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        stage(&mut h, MAX_LEN, &vec![0xFF; MAX_LEN]);
        assert_eq!(run(&mut h, RamLoadCmd::Cancel), "RAMLOADX ok");
        restarts_within(&mut h, RESTART_PASSES);
    }

    #[test]
    fn fwhost_a_take_of_ff_bytes_that_gets_no_line_for_the_time_out_restarts_the_scope() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        stage(&mut h, MAX_LEN, &vec![0xFF; MAX_LEN]); // the lines came at 0 ms (`run`)
        grant_a_record(&mut h);
        h.passes((app::ram_loader::TIMEOUT_MS - h.ms) / PASS_MS - 1);
        assert!(!took_a_record(&mut h), "a record was taken while the take waited");
        restarts_within(&mut h, 1 + RESTART_PASSES);
    }

    #[test]
    fn fwhost_each_refused_start_has_its_reply_and_restarts_the_scope() {
        let lock = staging_lock();
        let bad = |edit: fn(&mut Header)| {
            let mut h = header(256);
            edit(&mut h);
            image_of(h, 256)
        };
        let mut flipped = image(256);
        flipped[200] ^= 1;
        // (declared length, staged bytes, forced battery mV, the refusal)
        let cases: [(usize, Vec<u8>, Option<u32>, &str); 7] = [
            (256, vec![0xFF; 128], Some(3600), "ERR RAMLOADGO incomplete"),
            (MAX_LEN, vec![0xFF; MAX_LEN], Some(3600), "ERR RAMLOADGO no header"),
            (256, bad(|h| h.link_addr = 0x2000_0000), Some(3600), "ERR RAMLOADGO link address"),
            (256, bad(|h| h.image_length = 252), Some(3600), "ERR RAMLOADGO length"),
            (256, bad(|h| h.entry_offset = 0x40), Some(3600), "ERR RAMLOADGO entry"),
            (256, flipped, Some(3600), "ERR RAMLOADGO crc"),
            // the ADC of the harness reads nothing: the %LOWBAT record, as the flash commands
            (256, image(256), None, "%LOWBAT 9 RAMLOADGO 0 0 0"),
        ];
        let mut failed = Vec::new();
        for (len, bytes, battery, refusal) in cases {
            let mut h = scope(&lock);
            h.s.power.battery_force = battery;
            let case = catch_unwind(AssertUnwindSafe(|| {
                stage(&mut h, len, &bytes);
                assert_eq!(run(&mut h, RamLoadCmd::Start), refusal);
                restarts_within(&mut h, RESTART_PASSES);
            }));
            if case.is_err() {
                failed.push(refusal);
            }
        }
        assert!(failed.is_empty(), "no clean restart after: {failed:?}");
    }

    /// A scope with a whole image; the PC has begun a read of its drive and takes no data yet.
    fn scope_read_by_the_pc(lock: &StagingLock) -> Harness {
        let mut h = scope(lock);
        stage(&mut h, 256, &image(256));
        h.pc_starts_a_drive_read();
        h.passes(2);
        assert!(h.s.usb.disk.busy(), "the transfer runs");
        h
    }

    #[test]
    fn fwhost_a_start_waits_for_the_drive_and_gets_its_turn_between_two_reads_of_the_pc() {
        let lock = staging_lock();
        let mut h = scope_read_by_the_pc(&lock);
        assert_eq!(h.line("RAMLOADGO"), "", "no refusal while the PC reads");
        h.passes(app::ram_loader::TIMEOUT_MS / PASS_MS); // the wait outlasts the time-out
        assert_eq!(h.heard(), "");
        let end = catch_unwind(AssertUnwindSafe(|| {
            for _ in 0..RESTART_PASSES * 10 {
                if h.pc_takes_drive_data() {
                    h.pc_starts_a_drive_read(); // the PC asks for the next block at once
                }
                h.passes(1);
            }
        }));
        let end = end.expect_err("the PC kept the loader from its start");
        assert_eq!(end.downcast_ref::<&str>(), Some(&"ram loader start"));
    }

    #[test]
    fn fwhost_a_start_is_refused_after_its_wait_and_the_restart_does_not_cut_the_transfer() {
        let lock = staging_lock();
        let mut h = scope_read_by_the_pc(&lock);
        assert_eq!(h.line("RAMLOADGO"), "");
        h.passes(app::ram_loader::START_WAIT_MS / PASS_MS - 2 * PASSES_PER_LINE);
        assert_eq!(h.heard(), "", "it still waits");
        grant_a_record(&mut h);
        h.passes(3 * PASSES_PER_LINE);
        assert_eq!(h.heard().trim(), "ERR RAMLOADGO busy");
        // no restart while the transfer runs, no take run and no new take
        assert!(h.s.usb.disk.busy() && !took_a_record(&mut h));
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 256 }), "ERR RAMLOAD restarting");
        while h.s.usb.disk.busy() {
            h.pc_takes_drive_data();
            h.passes(1);
        }
        restarts_within(&mut h, RESTART_PASSES);
    }

    /// The take keeps a save from its end, so waiting would only hold back the refusal.
    #[test]
    fn fwhost_a_start_during_a_file_save_is_refused_at_once_also_while_the_pc_reads() {
        use scope_core::readout::Holder;
        let lock = staging_lock();
        let mut h = scope_read_by_the_pc(&lock);
        core::mem::forget(h.s.acq.acquire.readout().claim(Holder::Csv).expect("free"));
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO busy");
    }

    #[test]
    fn fwhost_cancel_and_start_without_a_take_do_not_restart_the_scope() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        assert_eq!(h.line("RAMLOADX").trim(), "RAMLOADX ok");
        assert_eq!(h.line("RAMLOADGO").trim(), "ERR RAMLOADGO not started");
        grant_a_record(&mut h);
        h.passes(RESTART_PASSES + PASSES_PER_LINE);
        assert!(h.s.pending.reboot_at.is_none(), "a restart is due");
        assert!(took_a_record(&mut h), "the acquisition stopped");
    }

    #[test]
    fn fwhost_a_missing_or_doubled_write_line_is_refused() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 300 }), "RAMLOAD ok");
        assert_eq!(write_line(&mut h, 0, &[1; 128]), "RAMLOADW ok");
        // a doubled line (offset 0 again) and a missing line (offset jumps ahead): both refused,
        // the take is kept
        assert_eq!(write_line(&mut h, 0, &[2; 128]), "ERR RAMLOADW offset");
        assert_eq!(write_line(&mut h, 256, &[3; 44]), "ERR RAMLOADW offset");
        assert_eq!(write_line(&mut h, 128, &[3; 128]), "RAMLOADW ok");
        // a write without a take is refused
        let mut h = scope(&lock);
        assert_eq!(write_line(&mut h, 0, &[1; 4]), "ERR RAMLOADW not started");
    }

    #[test]
    fn fwhost_a_guarded_command_does_nothing_while_a_take_runs() {
        let lock = staging_lock();
        let mut h = scope(&lock);
        assert_eq!(h.line("RAMLOAD 300").trim(), "RAMLOAD ok");
        // a guarded command is refused and does nothing (S1CRC? is a rescue command the harness
        // routes; it never runs while a take is active)
        grant_a_record(&mut h);
        assert_eq!(h.line("S1CRC? 0 100").trim(), "ERR taking image");
        assert!(!took_a_record(&mut h), "a guarded command let a record through");
        assert_eq!(h.line("RAMLOADW 0 00").trim(), "RAMLOADW ok", "the take was dropped");
    }
}
