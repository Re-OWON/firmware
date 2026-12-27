//! Console domain handler of the rescue RAM loader (in every build, not a debug command): take a
//! loader image into the staging buffer line by line and start it. The pure take state is
//! `app::ram_loader::RamLoader` (held in `AcqState`); this handler does the byte writes into the
//! staging view (`pass::state::with_staging`) and the checks on `RAMLOADGO`. On a passed check it
//! draws the note line and hands over to the loader (`handover::start_loader`); nothing returns. A
//! failed check cancels the take, so the buffer is given back and the acquisition runs again. While
//! a take is active `pass_take_run` holds the acquisition off and `console_dispatch` refuses every
//! other command.
use crate::console_cmd::flash::low_battery_reply;
use crate::pass::battery::BatterySource;
use crate::pass::screen::{BandHw, show_busy_page};
use crate::pass::state::{Pass, PowerState, Time, Work, staging_start, with_staging};
use crate::{Hw, handover};
use console::{Line, RamLoadCmd};
use settings::loader_image::{self, Refusal};
use settings::loader_take::LoadError;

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
        RamLoadCmd::Begin { len } => match w.acq.ram_loader.begin(len, t.ms) {
            Ok(()) => {
                #[cfg(feature = "debug-cmds")]
                w.acq.acquire.forget_phase_log();
                out.say(console::reply_lit(console::lit!(b"RAMLOAD ok")));
            }
            Err(_) => out.say(console::reply_lit(console::lit!(b"ERR RAMLOAD length"))),
        },
        RamLoadCmd::Write { off, data } => {
            let mut bytes = [0u8; console::S1W_MAX];
            let bytes = data.decode(&mut bytes);
            match w.acq.ram_loader.write(off, bytes.len() as u32, t.ms) {
                // SAFETY of the copy: the tracker took the line, so `off + bytes.len() <= len <=
                // MAX_LEN <= staging length`; the acquisition is held off while the take is active.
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
            w.acq.ram_loader.cancel();
            out.say(console::reply_lit(console::lit!(b"RAMLOADX ok")));
        }
        RamLoadCmd::Start => ram_load_start(out, hw, w, power),
    }
}

/// `RAMLOADGO`: the image is whole, run every check, then draw the note and hand over to the loader
/// (`handover::start_loader`; never returns). A failed check cancels the take, so the buffer is
/// given back and the acquisition runs again.
fn ram_load_start(out: &mut Line, hw: &mut Hw, w: &mut Work<'_>, power: &mut PowerState) {
    // 1. every declared byte is in
    let Some(len) = w.acq.ram_loader.image_len().filter(|_| w.acq.ram_loader.complete()) else {
        w.acq.ram_loader.cancel();
        out.say(console::reply_lit(console::lit!(b"ERR RAMLOADGO incomplete")));
        return;
    };
    // 2. the header, link address, length, entry and CRC of the staged image
    let header =
        match with_staging(w.acq, |buf| loader_image::check(&mut buf[..len as usize], crc32)) {
            Ok(h) => h,
            Err(r) => {
                w.acq.ram_loader.cancel();
                out.say(console::reply_lit(match r {
                    Refusal::NoHeader => console::lit!(b"ERR RAMLOADGO no header"),
                    Refusal::LinkAddress => console::lit!(b"ERR RAMLOADGO link address"),
                    Refusal::Length => console::lit!(b"ERR RAMLOADGO length"),
                    Refusal::Entry => console::lit!(b"ERR RAMLOADGO entry"),
                    Refusal::Crc => console::lit!(b"ERR RAMLOADGO crc"),
                }));
                return;
            }
        };
    // 3. the battery floor (as S1E: the jump leaves the app, so a weak cell must not brown out)
    let floor = app::low_battery::flash_floor(
        BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: power.battery_force }.mv(),
    );
    if let Err(low) = floor {
        w.acq.ram_loader.cancel();
        low_battery_reply(out, "RAMLOADGO", low);
        return;
    }
    // 4. no mass-storage transfer may hold the drive (the loader reuses its paths)
    if w.usb.disk.lend_keep(|_, held| ((), held)).is_none() {
        w.acq.ram_loader.cancel();
        out.say(console::reply_lit(console::lit!(b"ERR RAMLOADGO drive busy")));
        return;
    }
    // every check passed: the note on the glass, then the handover (never returns).
    hand_over_to_loader(hw, w, &header);
}

/// Draw the note line and start the loader. The source is the whole staging buffer
/// (`staging_start`, at or above `LINK_ADDR` by the memory.x assert); `words` rounds the image
/// length up to words; the entry is `LINK_ADDR + entry_offset` and carries the Thumb bit. Never
/// returns.
fn hand_over_to_loader(hw: &mut Hw, w: &mut Work<'_>, header: &loader_image::Header) -> ! {
    let io = BandHw { fpga: &mut hw.fpga, dma: &mut hw.dma, clock: hw.clock };
    show_busy_page(&mut w.ui.sweep, w.ui.frame, io, ui::update_page::Page::RamLoader);
    let src = staging_start();
    let words = header.image_length.div_ceil(4) as usize;
    let entry = loader_image::LINK_ADDR + header.entry_offset;
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    handover::start_loader(&hw.gpiob, &mut kick, src, words, entry)
}

/// The CRC-32 (zlib form) `loader_image::check` runs over the image.
fn crc32(bytes: &[u8]) -> u32 {
    scope_core::crc::crc32(0, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_cmd::host_harness::Harness;
    use console::{Action, Console};
    use settings::loader_image::{Header, LEN, LINK_ADDR, MAX_LEN};
    use std::{format, string::String, vec::Vec};

    /// The staging buffer is the one process-global static (`pass::state::with_staging` reads and
    /// writes `STAGING`), shared by every harness; so parallel tests that stage would race on it.
    /// Each staging test holds this lock for its duration, which serialises them.
    fn exclusive_staging() -> std::sync::MutexGuard<'static, ()> {
        // static-lifetime: host-test lock that serialises the staging tests
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A whole valid loader image of `len` bytes (header + a body) with the CRC that fits it.
    fn image(len: usize) -> Vec<u8> {
        let header = Header {
            link_addr: LINK_ADDR,
            entry_offset: 0x41,
            image_length: len as u32,
            loader_version: 7,
        };
        let mut bytes: Vec<u8> = (0..len).map(|n| n as u8).collect();
        bytes[..LEN].copy_from_slice(&header.pack(0));
        let crc = crc32(&bytes);
        bytes[..LEN].copy_from_slice(&header.pack(crc));
        bytes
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

    /// Takes the image `bytes` into staging over `RAMLOADW` lines of up to 128 bytes, after a
    /// `RAMLOAD <len>`; asserts every line is taken. Returns nothing; the staging holds the image.
    fn stage(h: &mut Harness, bytes: &[u8]) {
        assert_eq!(run(h, RamLoadCmd::Begin { len: bytes.len() as u32 }), "RAMLOAD ok");
        for (i, chunk) in bytes.chunks(console::S1W_MAX).enumerate() {
            let off = (i * console::S1W_MAX) as u32;
            let r = write_line(h, off, chunk);
            assert_eq!(r, "RAMLOADW ok", "chunk {i}");
        }
    }

    /// One `RAMLOADW <off> <hex bytes>` line through the handler.
    fn write_line(h: &mut Harness, off: u32, bytes: &[u8]) -> String {
        let mut text = format!("RAMLOADW {off:x} ");
        for b in bytes {
            text.push_str(&format!("{b:02x}"));
        }
        let mut c = Console::new();
        for &b in text.as_bytes() {
            c.feed(b);
        }
        match c.feed(b'\n') {
            Action::RamLoad(cmd) => run(h, cmd),
            other => panic!("not a RAMLOADW: {:?}", core::mem::discriminant(&other)),
        }
    }

    #[test]
    fn fwhost_a_whole_image_stands_in_staging_and_check_accepts_it() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        let img = image(MAX_LEN); // 24576 bytes, line by line
        stage(&mut h, &img);
        // the staged bytes equal the image as sent, and loader_image::check accepts it
        let crate::State { acq, .. } = &mut h.s;
        let ok = with_staging(acq, |buf| {
            assert_eq!(&buf[..img.len()], &img[..], "staged bytes differ from the image");
            let mut copy = img.clone();
            loader_image::check(&mut copy, crc32).is_ok()
        });
        assert!(ok, "loader_image::check rejects a whole valid image");
    }

    #[test]
    fn fwhost_a_passing_start_hands_over_to_the_loader() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        h.s.power.battery_force = Some(3600);
        stage(&mut h, &image(256));
        // every check passes, so the start draws the note and hands over; the host double of the
        // handover panics (the harness way of a path that never returns on the target)
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&mut h, RamLoadCmd::Start)
        }));
        assert_eq!(r.unwrap_err().downcast_ref::<&str>(), Some(&"ram loader start"));
    }

    #[test]
    fn fwhost_each_start_check_has_its_refusal() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        h.s.power.battery_force = Some(3600);

        // incomplete: fewer bytes than declared
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 256 }), "RAMLOAD ok");
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO incomplete");

        // bad header (first word is not the magic)
        let mut bad = image(256);
        bad[0] ^= 0xFF;
        stage(&mut h, &bad);
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO no header");

        // wrong link address
        let wrong = {
            let header = Header {
                link_addr: 0x2000_0000,
                entry_offset: 0x41,
                image_length: 256,
                loader_version: 7,
            };
            let mut b: Vec<u8> = (0..256).map(|n| n as u8).collect();
            b[..LEN].copy_from_slice(&header.pack(0));
            let crc = crc32(&b);
            b[..LEN].copy_from_slice(&header.pack(crc));
            b
        };
        stage(&mut h, &wrong);
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO link address");

        // bad CRC (a body byte flipped after the CRC was computed)
        let mut crc_bad = image(256);
        crc_bad[200] ^= 1;
        stage(&mut h, &crc_bad);
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO crc");

        // low battery: the ADC is unreadable and no force (the %LOWBAT record, as S1E's refusal)
        h.s.power.battery_force = None;
        stage(&mut h, &image(256));
        assert_eq!(run(&mut h, RamLoadCmd::Start), "%LOWBAT 9 RAMLOADGO 0 0 0");

        // a running drive transfer
        h.s.power.battery_force = Some(3600);
        stage(&mut h, &image(256));
        h.s.usb.disk.host_set_busy(true);
        assert_eq!(run(&mut h, RamLoadCmd::Start), "ERR RAMLOADGO drive busy");
        h.s.usb.disk.host_set_busy(false);
    }

    #[test]
    fn fwhost_a_missing_or_doubled_write_line_is_refused() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 300 }), "RAMLOAD ok");
        assert_eq!(write_line(&mut h, 0, &[1; 128]), "RAMLOADW ok");
        // a doubled line (offset 0 again) and a missing line (offset jumps ahead): both refused,
        // the take is kept
        assert_eq!(write_line(&mut h, 0, &[2; 128]), "ERR RAMLOADW offset");
        assert_eq!(write_line(&mut h, 256, &[3; 44]), "ERR RAMLOADW offset");
        // a write before a begin is refused
        run(&mut h, RamLoadCmd::Cancel);
        assert_eq!(write_line(&mut h, 0, &[1; 4]), "ERR RAMLOADW not started");
    }

    /// Answers the harness FPGA so one record is granted (as `fwhost_a_granted_record_becomes_a_
    /// trace`): a take would read the FIFO and swap the trace spans.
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
    }

    /// True when the passes since the last `clear_log` read the record FIFO (a take ran).
    fn took_a_record(h: &mut Harness) -> bool {
        use fpgamap::regs;
        h.s.hw.fpga.ungated().0.ops().iter().any(|op| *op == ('r', regs::RECORD_FIFO.dma_source()))
    }

    #[test]
    fn fwhost_a_take_stops_the_acquisition_and_cancel_restarts_it() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        grant_a_record(&mut h);
        // the first line of a take stops the acquisition: no FIFO read while it is active
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 300 }), "RAMLOAD ok");
        h.s.hw.fpga.ungated().0.clear_log();
        h.passes(crate::console_cmd::host_harness::PASSES_PER_LINE);
        assert!(!took_a_record(&mut h), "a record was taken while the loader was active");
        // cancel gives the buffer back: the acquisition runs again
        run(&mut h, RamLoadCmd::Cancel);
        grant_a_record(&mut h);
        h.s.hw.fpga.ungated().0.clear_log();
        h.passes(crate::console_cmd::host_harness::PASSES_PER_LINE);
        assert!(took_a_record(&mut h), "no record after the take was cancelled");
    }

    #[test]
    fn fwhost_a_take_times_out_and_the_acquisition_runs_again() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        assert_eq!(run(&mut h, RamLoadCmd::Begin { len: 300 }), "RAMLOAD ok");
        assert!(h.s.acq.ram_loader.active());
        // no line for the time-out: the next passes drop the take
        h.passes(app::ram_loader::TIMEOUT_MS / crate::console_cmd::host_harness::PASS_MS + 2);
        assert!(!h.s.acq.ram_loader.active(), "the take did not time out");
        grant_a_record(&mut h);
        h.s.hw.fpga.ungated().0.clear_log();
        h.passes(crate::console_cmd::host_harness::PASSES_PER_LINE);
        assert!(took_a_record(&mut h), "no record after the time-out");
    }

    #[test]
    fn fwhost_a_guarded_command_does_nothing_while_a_take_runs() {
        let _staging = exclusive_staging();
        let mut h = Harness::boot(crate::console_cmd::host_harness::drive_with(&[]));
        // the take starts; the staging is held
        assert_eq!(h.line("RAMLOAD 300").trim(), "RAMLOAD ok");
        grant_a_record(&mut h);
        // a guarded command is refused and does nothing (S1CRC? is a rescue command the harness
        // routes; it never runs while a take is active)
        h.s.hw.fpga.ungated().0.clear_log();
        assert_eq!(h.line("S1CRC? 0 100").trim(), "ERR taking image");
        assert!(!took_a_record(&mut h), "a guarded command let a record through");
        assert!(h.s.acq.ram_loader.active(), "the guarded command dropped the take");
    }
}
