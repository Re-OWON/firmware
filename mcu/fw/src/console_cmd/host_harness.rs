//! FWHOST (review 2026-12-21-schedule-new-work-2 D3; FWHOST-MAINLOOP review schedule-new-work-3 D4): host test harness of
//! the fw. The fw's own boot (main.rs `boot`) and loop body (main.rs `main_pass`) run on the host: fpga-model `RegFile`
//! as the FPGA bus (`HostFpga`, main.rs `Fpga`), the SPI0 drive as a RAM image (mcu/testdata/reported.bin, spi_flash.rs
//! `host`), the DWT counter and the watchdog as host doubles (clock.rs `host`), the power key never pressed (gpio.rs), the
//! USB classes built on a USBD block with no host attached (usb.rs `HostUsbd`, never polled); the other drivers of `Hw`
//! are built without a register write (their `host` constructors) and their passes are not built in the host test
//! (main.rs `main_pass`, marked `host: no double`). The harness keeps no pass order of its own: a harness pass = one
//! `main_pass` at the next fw time step.
//! Console lines in, reply lines out (`Harness::line`): the line's bytes go into `UsbState::buffer` (the bytes
//! `pass_usb_poll` reads on the unit), `console_dispatch` runs them, the reply = the bytes the pass queued on the CDC queue
//! (`pass_usb_resume` sends them on the unit). A line of a domain whose handler reaches a driver without host double
//! panics before it runs (no silent skip). Routed: KEY, GEN / GEN OFF, GEN?, GENUI?, NOTE?, console `SCPI <message>`.
//! Test `fwhost_stdio` (ignored) = the harness as a stdin / stdout console for work/main/etsgen_unit.py `--host`.
use std::{boxed::Box, format, string::String, vec::Vec};
use core::mem::MaybeUninit;
use console::{Action, DeviceCmd, KeyCmd, ScpiCmd, ScreenCmd};
use fpga_model::{Answers, RegFile};
use crate::pass::state::{Buffers, Owners, Pending, UsbBufs};
use crate::{Hw, State, adc, clock, dma, dmm_link, gpio, keypad, ports, power, shadow, spi1_flash, spi_flash, uptime};

/// The SPI0 dump of the device's drive (as the fat / files / settings host tests).
pub(crate) const DUMP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/reported.bin");
/// fw time of one harness pass (the unit's loop runs a pass in a few ms; a reply comes after many).
pub(crate) const PASS_MS: u32 = 10;
/// Harness passes after each console line (the unit script's next line comes >= 100 ms later).
pub(crate) const PASSES_PER_LINE: u32 = 20;
/// Passes a console line may wait for its bytes to be read (a suspended CDC SCPI line holds the feed).
const FEED_PASSES_MAX: u32 = 1000;

/// The FPGA double of the harness (main.rs `Fpga` in the host test): fpga-model's register file (map rows checked).
pub(crate) struct HostFpga(pub(crate) RegFile<Answers>);

impl fpgamap::Bus for HostFpga {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.0.write_raw(reg, value)
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.0.read_raw(reg)
    }
}

impl HostFpga {
    /// fpga_bus.rs `FpgaBus::write_timing` (the EXMC timing registers): only console PROBE lines read it, and those are
    /// not routed in the harness (`Harness::routed`).
    pub(crate) fn write_timing(&self) -> (u32, u32) {
        unreachable!("harness: EXMC timing has no host double (PROBE lines are not routed)")
    }
}

fn leak<T>(v: T) -> &'static mut T {
    Box::leak(Box::new(v))
}

fn slot<T>() -> &'static mut MaybeUninit<T> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

/// The FPGA of the harness: a ready v3 image of this fw's map of kind product (fpgamap image.rs `Loaded::read`);
/// every other read answers 0 (fpga-model `()`: no record, no status bit).
pub(crate) fn fpga() -> crate::Fpga {
    use fpgamap::regs::{BUILD, FPGA_READY, IMAGE_ID, IMAGE_ID_V3, IMAGE_KIND, MAP_REV, MAP_REV_V3};
    crate::Fpga::new(HostFpga(RegFile::with(Answers::new(&[(FPGA_READY.addr(), 1), (IMAGE_ID.addr(), IMAGE_ID_V3), (MAP_REV.addr(), MAP_REV_V3), (BUILD.addr(), 0x1221), (IMAGE_KIND.addr(), fpgamap::regs::image_kind::PRODUCT)]))))
}

/// main.rs `Hw` on the host doubles (main's driver bring-up has no host form: it is the register set-up).
fn host_hw(clock: clock::Clock) -> Hw {
    // SAFETY: host build: the PAC handles are zero-sized tokens; the `host` constructors write no register and the passes
    // that reach these blocks are not built in the host test (main.rs `main_pass`).
    let dp = unsafe { gd32f3::gd32f303::Peripherals::steal() };
    Hw {
        port_a: gpio::host_port_a(), power_key: power::PowerKey::new(), fpga: fpga(), dmm: dmm_link::DmmLink::new(dp.USART1),
        battery: Err(adc::AdcError::Conversion), uptime: uptime::Uptime::new(clock.now_cycles()), dma: dma::Dma::host(dp.DMA0),
        keys: keypad::Keypad::host(clock.now_cycles()), flash: Ok(spi_flash::host::flash(clock)), spi1: spi1_flash::Spi1Flash::host(dp.SPI1, clock),
        reset_flags: 0, rcu: ports::Rcu::new(dp.RCU), gpiob: ports::PortB::new(dp.GPIOB), gpioc: ports::PortC::new(dp.GPIOC),
        gpiod: ports::PortD::new(dp.GPIOD), gpioe: ports::PortE::new(dp.GPIOE), clock,
    }
}

/// state.rs `take_owners` per harness (that one hands the statics out once per process; here each harness leaks its own).
fn host_owners() -> (&'static mut Owners, Buffers) {
    // SAFETY: every field of `Owners` is a `MaybeUninit`, so the uninitialised struct is a valid value.
    let slots = unsafe { slot::<Owners>().assume_init_mut() };
    let bufs = Buffers {
        msc_block: leak([0u8; spi_flash::SECTOR_SIZE]),
        usb: UsbBufs { bus: slot(), transport: leak([0u8; 512]), tmc_state: slot(), cdc_tx: leak(console::TxQueue::new()) },
        frame: leak(ui::Frame::new()),
        frame_back: leak(ui::Frame::new()),
        shadow: shadow::Mem { arena: leak([[0i16; 2]; fpgamap::take::ARENA_POINTS]), bufs: slot() },
    };
    (slots, bufs)
}

/// A drive image with `files` written into its root (fat crate calls, as files tests/arb.rs `put`).
pub(crate) fn drive_with(files: &[(&str, &[u8])]) -> Vec<u8> {
    struct Mem(Vec<u8>);
    impl fat::Disk for Mem {
        type Error = ();
        fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
            let a = addr as usize;
            buf.copy_from_slice(self.0.get(a..a + buf.len()).ok_or(())?);
            Ok(())
        }
        fn write_sector(&mut self, addr: u32, data: &fat::Sector) -> Result<(), ()> {
            self.0[addr as usize..addr as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
    }
    let mut d = Mem(std::fs::read(DUMP).expect("mcu/testdata/reported.bin"));
    for (name, bytes) in files {
        let v = fat::Volume::mount(&mut d).unwrap();
        let mut s = [0u8; fat::SECTOR];
        let e = v.create_len(&mut d, &mut s, "", name, bytes.len().max(1) as u32).unwrap();
        for (c, chunk) in bytes.chunks(fat::SECTOR).enumerate() {
            let mut b = [0u8; fat::SECTOR];
            b[..chunk.len()].copy_from_slice(chunk);
            v.write_cluster(&mut d, name, &e, c as u32, &b).unwrap();
        }
    }
    d.0
}

/// The fw state of one harness (main.rs `State` on leaked host `Hw` and `Pending`) and the fw time.
pub(crate) struct Harness {
    pub(crate) s: State<'static>,
    /// the routing check's own line editor (`routed`): parses each line once more, never runs it
    check: console::Console,
    pub(crate) ms: u32,
}

impl Harness {
    /// main.rs `boot` on the drive `image` (one harness per test thread: the flash and the clock doubles are per thread).
    pub(crate) fn boot(image: Vec<u8>) -> Harness {
        spi_flash::host::load(image);
        clock::host::set_ms(0);
        let hw = leak(host_hw(clock::host::clock()));
        let (slots, bufs) = host_owners();
        let s = crate::boot(hw, slots, bufs, leak(Pending::default()));
        let mut h = Harness { s, check: console::Console::new(), ms: 0 };
        h.passes(PASSES_PER_LINE);
        h
    }

    /// One main.rs `main_pass` at the next fw time step (the DWT double set to it; `pass_power` reads it).
    fn pass(&mut self) {
        self.ms += PASS_MS;
        clock::host::set_ms(self.ms);
        crate::main_pass(&mut self.s);
    }

    /// `n` harness passes without a console line.
    pub(crate) fn passes(&mut self, n: u32) {
        for _ in 0..n {
            self.pass();
        }
    }

    /// One console line (as typed on the CDC console, no line end) -> its reply (the CDC bytes queued in the passes that
    /// read it); then `PASSES_PER_LINE` - 1 passes.
    pub(crate) fn line(&mut self, text: &str) -> String {
        self.routed(text);
        let bytes: Vec<u8> = text.bytes().chain(*b"\n").collect();
        let mut waited = 0;
        for chunk in bytes.chunks(self.s.usb.buffer.len()) {
            let usb = &mut *self.s.usb;
            usb.buffer[..chunk.len()].copy_from_slice(chunk);
            (usb.cdc_pos, usb.cdc_len) = (0, chunk.len());
            self.pass();
            while self.s.usb.cdc_pos < self.s.usb.cdc_len {
                waited += 1;
                assert!(waited < FEED_PASSES_MAX, "harness: line {text:?} not read in {FEED_PASSES_MAX} passes");
                self.pass();
            }
        }
        let reply = {
            let p = self.s.usb.cdc_tx.pending();
            let (s, n) = (String::from_utf8_lossy(p).into_owned(), p.len());
            self.s.usb.cdc_tx.consumed(n);
            s
        };
        self.passes(PASSES_PER_LINE - 1);
        reply
    }

    /// Panics unless `text` is a line whose `console_dispatch` handler needs no driver beyond the harness's (console_cmd
    /// keys.rs `console_keys` KeyCmd::Key, device.rs `console_device` Gen / GenQuery, screen.rs `console_screen`
    /// NoteQuery / GenUiQuery, scpi.rs `console_scpi` Line; a line the editor answers itself).
    fn routed(&mut self, text: &str) {
        let mut action = Action::None;
        for &b in text.as_bytes().iter().chain(b"\n") {
            action = self.check.feed(b, &|_: &mut console::Line| {});
        }
        match action {
            Action::None | Action::Reply(_) | Action::Keys(KeyCmd::Key(_)) | Action::Device(DeviceCmd::Gen(_) | DeviceCmd::GenQuery)
            | Action::Screen(ScreenCmd::NoteQuery | ScreenCmd::GenUiQuery) | Action::Scpi(ScpiCmd::Line) => {}
            _ => panic!("harness: line {text:?} is not routed (KEY, GEN, GEN?, GENUI?, NOTE?, SCPI)"),
        }
    }
}

/// The ARB<n>.CSV of the V5304 unit drive: a file in slot 1 only (work/mem_dump/etsgen_unit_1221_132408: Type stuck at
/// FILE1). Content = the staircase test file of the files crate's ARB tests.
const ARB1: &[u8] = include_bytes!("../../../testdata/arb_staircase.csv");

/// The typekey walk of work/main/etsgen_unit.py `row_typekey` (V5304 replies.txt 73-142): GEN SIN on, KEY MODE x2 to the
/// GEN screen, F1 until an Arb-kind shape, F4 / F3 until GENUI? sel 3 (Type row), F2 until ARB0, then 27 F2 presses with
/// GEN? after each. Returns the 27 shapes.
pub(crate) fn typekey_walk(h: &mut Harness) -> Vec<String> {
    fn shape(h: &mut Harness) -> String {
        // GEN? = record `%GEN <kind> <n> <on> ..` (console reply/device.rs gen_query, hex fields): kind 4 = built-in ARB<n>,
        // 5 = FILE<n>, 6 = BITS<n>; the other kinds are named by kind only (the walk tests Arb-kind shapes)
        let r = h.line("GEN?");
        let mut f = r.strip_prefix("%GEN ").unwrap_or_else(|| panic!("GEN? reply {r:?}")).split_whitespace();
        let mut hex = || f.next().and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or_else(|| panic!("GEN? reply {r:?}"));
        let (kind, n) = (hex(), hex());
        match kind {
            4 => format!("ARB{n}"),
            5 => format!("FILE{n}"),
            6 => format!("BITS{n}"),
            k => format!("KIND{k}"),
        }
    }
    let on = h.line("GEN SIN 100 2000 0");
    assert!(on.starts_with("GEN on"), "{on}");
    h.line("KEY MODE");
    h.line("KEY MODE");
    let arb = |s: &str| s.starts_with("ARB") || s.starts_with("FILE") || s.starts_with("BITS");
    for _ in 0..8 {
        if arb(&shape(h)) {
            break;
        }
        h.line("KEY F1");
    }
    assert!(arb(&shape(h)), "F1 did not reach an Arb-kind shape");
    for _ in 0..12 {
        let r = h.line("GENUI?");
        let sel: i32 = r.split_whitespace().nth(2).and_then(|v| v.parse().ok()).unwrap_or_else(|| panic!("GENUI? {r:?}"));
        if sel == 3 {
            break;
        }
        h.line(if sel < 3 { "KEY F4" } else { "KEY F3" });
    }
    for _ in 0..40 {
        if shape(h) == "ARB0" {
            break;
        }
        h.line("KEY F2");
    }
    assert_eq!(shape(h), "ARB0", "F2 did not reach ARB0");
    (0..27).map(|_| {
        h.line("KEY F2");
        shape(h)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D3 keep rule: with only ARB1.CSV on the drive, 27 F2 presses from ARB0 read every Type once (ARB1..15, FILE1,
    /// the missing file slots stepped past, BITS...) and never stay on FILE1 (V5304 on the parent of b0f8682c1).
    #[test]
    fn fwhost_typekey_walk_reads_every_type_once() {
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        let walk = typekey_walk(&mut h);
        std::println!("typekey walk: {walk:?}");
        // GEN? reads the playing shape: a missing file slot reverts it to FILE1 ("No file"), so FILE1 reads once for the
        // present slot plus once per missing slot (FILE2..FILE8) on the fixed fw; every other Type reads exactly once and
        // the walk wraps to ARB0 through BITS0 / BITS1 / BITS3. V5304 (stuck): FILE1 to the end, no BITS, no wrap.
        let mut steps: Vec<&str> = walk.iter().map(|s| s.as_str()).collect();
        steps.dedup();
        let want: Vec<String> = (1..=15).map(|n| format!("ARB{n}")).chain(["FILE1", "BITS0", "BITS1", "BITS3", "ARB0"].map(String::from)).collect();
        assert_eq!(steps, want, "Type walk (consecutive repeats folded): {walk:?}");
        assert_eq!(walk.iter().filter(|s| *s == "FILE1").count(), 8, "FILE1 = slot 1 + the 7 missing slots: {walk:?}");
    }

    /// After a reload to an image of another map (the old image ID, an older major map revision) the main loop writes only
    /// the rows of the image message, whatever ran before it: the acquisition, a sleep-current test, the generator with an
    /// ARB file load, then the generator keys and lines. The control (the same steps, reloaded to the matching image) writes
    /// other rows. The passes without host double (drawing, trace upload, DMM link) are not in it (fpgamap tests.rs has them).
    #[test]
    fn fwhost_reload_to_another_map_writes_only_the_message_rows() {
        use fpgamap::regs::{IMAGE_ID, IMAGE_ID_V3, MAP_REV, MAP_REV_V3};
        let foreign_writes = |id: u16, rev: u16| {
            let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
            h.line("GEN SIN 100 2000 0");
            assert!(h.s.ui.sleeptest.start(h.ms, 1));
            h.s.files.arb.render_start(&mut h.s.hw.fpga);
            let rows = &mut h.s.hw.fpga.ungated().0.rows;
            rows.answer(IMAGE_ID.addr(), id);
            rows.answer(MAP_REV.addr(), rev);
            h.s.hw.fpga.ungated().0.clear_log();
            let s = &mut h.s;
            crate::console_cmd::flash::after_reload(&mut s.hw.fpga, &mut s.hw.dmm, s.acq, s.ui, s.files, fpgamap::image::Reloaded::Loaded, h.ms);
            h.passes(300); // past the delay of the sleep test
            for l in ["KEY MODE", "KEY MODE", "KEY F1", "KEY F2", "KEY F4", "GEN SIN 200 1000 0", "GEN OFF"] {
                h.line(l);
            }
            let mut w: Vec<u8> = h.s.hw.fpga.ungated().0.writes().iter().map(|w| w.0).collect();
            w.sort_unstable();
            w.dedup();
            w.retain(|&r| !fpgamap::image::written_on_any_image(r));
            w
        };
        assert_eq!(foreign_writes(0x53C3, 12), [], "old image ID");
        assert_eq!(foreign_writes(IMAGE_ID_V3, MAP_REV_V3 - 0x100), [], "old major");
        let own = foreign_writes(IMAGE_ID_V3, MAP_REV_V3);
        for r in [fpgamap::regs::addr::SLEEP, fpgamap::regs::addr::DMM_AUX, fpgamap::regs::addr::REF_SHOW, fpgamap::regs::addr::GEN_ON] {
            assert!(own.contains(&r), "matching image: row {r:02X} written, {own:02X?}");
        }
    }

    /// Presses `text` (a key line) and runs single passes until `done` holds (at most `max`): the state in the middle of a
    /// job that the 20 passes of `line` would run to its end. True = `done` was reached.
    fn line_until(h: &mut Harness, text: &str, max: u32, done: impl Fn(&Harness) -> bool) -> bool {
        h.routed(text);
        let bytes: Vec<u8> = text.bytes().chain(*b"\n").collect();
        let usb = &mut *h.s.usb;
        usb.buffer[..bytes.len()].copy_from_slice(&bytes);
        (usb.cdc_pos, usb.cdc_len) = (0, bytes.len());
        for _ in 0..max {
            h.pass();
            if done(h) {
                break;
            }
        }
        let n = h.s.usb.cdc_tx.pending().len(); // the replies of the key line are not wanted
        h.s.usb.cdc_tx.consumed(n);
        done(h)
    }

    /// The generator on a file selection: a running ARB file load. F2 steps the Type on from ARB0 until the load of
    /// ARB1.CSV is running.
    fn start_file_load(h: &mut Harness) {
        typekey_walk(h);
        for _ in 0..20 {
            if line_until(h, "KEY F2", 30, |h| h.s.files.arb.loading()) {
                return;
            }
            h.passes(PASSES_PER_LINE); // the next press starts from a settled state
        }
        panic!("no file load started");
    }

    /// RELOAD during an arbitrary-wave file load (`after_reload`, matching image): the load ends like a failed one, the
    /// selection goes back and the note "Bad file" shows. No file load running (control): no note, nothing changes.
    #[test]
    fn fwhost_reload_ends_a_running_file_load() {
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        start_file_load(&mut h);
        let ms = h.ms;
        let s = &mut h.s;
        crate::console_cmd::flash::after_reload(&mut s.hw.fpga, &mut s.hw.dmm, s.acq, s.ui, s.files, fpgamap::image::Reloaded::Loaded, ms);
        assert!(!h.s.files.arb.loading(), "the load is still running after the reload");
        // "Bad file" is not a note-line result (`Note::file_result`): it shows in the Save item box, as a failed load's does
        let box_note = |h: &Harness| h.s.ui.menu.note(ui::menu::Act::SaveFile);
        assert_eq!(box_note(&h), Some("Bad file"), "note after the reload");
        // the load does not come back: later passes leave the note and the shape alone
        let shape = h.line("GEN?");
        h.passes(100);
        assert!(!h.s.files.arb.loading() && h.line("GEN?") == shape, "load or shape changed after the reload");

        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        h.line("GEN SIN 100 2000 0");
        let ms = h.ms;
        let s = &mut h.s;
        crate::console_cmd::flash::after_reload(&mut s.hw.fpga, &mut s.hw.dmm, s.acq, s.ui, s.files, fpgamap::image::Reloaded::Loaded, ms);
        assert_eq!(h.s.ui.menu.note(ui::menu::Act::SaveFile), None, "no load was running: no note");
    }

    /// RELOAD (`after_reload`, matching image) with a built-in shape: `before` brings the generator into the state to test,
    /// then the reload and 400 passes, then the same `GEN` line again. Returns (`GEN?` before, `GEN?` after the reload,
    /// table words written after the reload, the last GEN_ON value written after it, a table job still running,
    /// table words written by the later `GEN` line).
    fn reload_with_shape(before: impl Fn(&mut Harness)) -> (String, String, usize, Option<u16>, bool, usize) {
        use fpgamap::regs::addr::{GEN_DATA, GEN_ON};
        let mut h = Harness::boot(drive_with(&[]));
        before(&mut h);
        let was = h.line("GEN?");
        h.s.hw.fpga.ungated().0.clear_log();
        let ms = h.ms;
        let s = &mut h.s;
        crate::console_cmd::flash::after_reload(&mut s.hw.fpga, &mut s.hw.dmm, s.acq, s.ui, s.files, fpgamap::image::Reloaded::Loaded, ms);
        h.passes(400);
        let log = &h.s.hw.fpga.ungated().0;
        let on = log.writes().iter().rev().find(|w| w.0 == GEN_ON).map(|w| w.1);
        let data = log.writes_to(GEN_DATA);
        let active = h.s.files.arb.active();
        let now = h.line("GEN?");
        h.s.hw.fpga.ungated().0.clear_log();
        h.line("GEN SIN 100 2000 0");
        h.passes(400);
        (was, now, data, on, active, h.s.hw.fpga.ungated().0.writes_to(GEN_DATA))
    }

    /// RELOAD during the render of a built-in table: a fresh configuration has the generator off (`Start::ImageLoaded`), so
    /// the render ends with no table word written after the reload; Type, frequency and amplitude stay, only the output
    /// state reads off; the next `GEN` line renders the table again from its first word.
    #[test]
    fn fwhost_reload_during_a_table_render_ends_it_output_off() {
        let (was, now, data, on, active, again) = reload_with_shape(|h| {
            assert!(line_until(h, "GEN SIN 100 2000 0", 30, |h| h.s.files.arb.rendering()), "the render did not start");
        });
        std::println!("during render: was {was:?} now {now:?} data {data} on {on:?} active {active} again {again}");
        assert!(data == 0 && on == Some(0) && !active && again >= 1024, "{data} {on:?} {active} {again}");
        assert!(was != now && was.replacen(" 0 1 ", " 0 0 ", 1) == now, "only the output state differs: {was:?} / {now:?}");
    }

    /// RELOAD after the table was written and the output is on: the output is off, no table word is written (the
    /// table of the FPGA is gone with the image and is not needed while off); the next `GEN` line writes it whole.
    #[test]
    fn fwhost_reload_after_a_finished_render_leaves_the_output_off() {
        let (was, now, data, on, active, again) = reload_with_shape(|h| {
            h.line("GEN SIN 100 2000 0");
            h.passes(400);
            assert!(!h.s.files.arb.active(), "the render did not finish");
        });
        std::println!("after render: was {was:?} now {now:?} data {data} on {on:?} active {active} again {again}");
        assert!(data == 0 && on == Some(0) && !active && again >= 1024, "{data} {on:?} {active} {again}");
        assert!(was != now && was.replacen(" 0 1 ", " 0 0 ", 1) == now, "only the output state differs: {was:?} / {now:?}");
    }

    /// RELOAD with the generator off: nothing is written to the table, the output stays off.
    #[test]
    fn fwhost_reload_with_the_generator_off_writes_no_table() {
        let (was, now, data, on, active, _) = reload_with_shape(|h| {
            h.line("GEN SIN 100 2000 0");
            h.line("GEN OFF");
        });
        std::println!("generator off: was {was:?} now {now:?} data {data} on {on:?} active {active}");
        assert!(data == 0 && on != Some(1) && !active && was == now, "{data} {on:?} {active}");
    }

    /// RELOAD with the DMM open (`after_reload`): the chip lost its power, so the start plan runs again and the first
    /// measuring frame restores the function the user had set. DMM closed: no plan. Foreign image: no plan.
    #[test]
    fn fwhost_reload_restarts_an_open_dmm() {
        use fpgamap::regs::{IMAGE_ID, MAP_REV};
        let mv = [0x10 | 1, 0x00, 0x05, 0x03, 0x02, 0, 0]; // mV input, manual (dmm session tests)
        let run = |open: bool, id: Option<u16>| {
            let mut h = Harness::boot(drive_with(&[]));
            if open {
                h.s.hw.dmm.host_open();
                let _ = h.s.ui.dmm_ui.enter();
                let _ = h.s.ui.dmm_ui.frame(&mv);
            }
            if let Some(id) = id {
                let rows = &mut h.s.hw.fpga.ungated().0.rows;
                rows.answer(IMAGE_ID.addr(), id);
                rows.answer(MAP_REV.addr(), 12);
            }
            let ms = h.ms;
            let s = &mut h.s;
            crate::console_cmd::flash::after_reload(&mut s.hw.fpga, &mut s.hw.dmm, s.acq, s.ui, s.files, fpgamap::image::Reloaded::Loaded, ms);
            (h.s.hw.dmm.running_plan(), h.s.ui.dmm_ui.link)
        };
        let (plan, link) = run(true, None);
        assert_eq!((plan, link), (dmm::mode_plan(), dmm::Link::Starting), "open DMM: the start plan again");
        let (plan, link) = run(false, None);
        assert_eq!((plan, link), (dmm::Plan::new(), dmm::Link::Off), "DMM closed: no plan");
        let (plan, _) = run(true, Some(0x53C3));
        assert_eq!(plan, dmm::Plan::new(), "image of another map: no plan");
    }

    /// FWHOST-D4: the harness as a console on stdin / stdout for work/main/etsgen_unit.py `--host` (its transport; the
    /// script's own judge code reads the replies). Drive = the typekey drive (ARB1.CSV only). Protocol: `FWHOST ready ..`
    /// once after boot; per stdin line one `FWHOST> <reply>` line (line ends inside a reply -> ` | `); `@passes <n>` =
    /// n harness passes without a line (the script's sleeps). An unrouted line panics: the script sees the end of stdout.
    #[test]
    #[ignore = "stdin-driven: run by work/main/etsgen_unit.py --host"]
    fn fwhost_stdio() {
        use std::io::BufRead;
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        std::println!("FWHOST ready pass_ms {PASS_MS} passes_per_line {PASSES_PER_LINE}");
        for line in std::io::stdin().lock().lines() {
            let line = line.expect("stdin");
            let reply = match line.strip_prefix("@passes ") {
                Some(n) => {
                    h.passes(n.trim().parse().expect("@passes <n>"));
                    String::from("ok")
                }
                None => h.line(&line),
            };
            std::println!("FWHOST> {}", reply.trim_end().replace("\r\n", " | ").replace('\n', " | "));
        }
    }
}

/// The critical section of the host test binary (cortex-m's single-core impl exists on the target only): one process-wide
/// re-entrant lock. Restore state = the type cortex-m's feature selected (its Default = the "outermost" value).
struct HostCs;
critical_section::set_impl!(HostCs);
// static: static-lifetime: the MutexGuard<'static> kept in CS_GUARD borrows this lock
static CS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
std::thread_local!(static CS_DEPTH: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
std::thread_local!(static CS_GUARD: core::cell::RefCell<Option<std::sync::MutexGuard<'static, ()>>> = const { core::cell::RefCell::new(None) });
// SAFETY: acquire / release pair per thread; the outermost acquire holds the process lock until its release.
unsafe impl critical_section::Impl for HostCs {
    unsafe fn acquire() -> critical_section::RawRestoreState {
        if CS_DEPTH.with(|d| d.replace(d.get() + 1)) == 0 {
            let g = CS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            CS_GUARD.with(|s| *s.borrow_mut() = Some(g));
        }
        Default::default()
    }
    unsafe fn release(_: critical_section::RawRestoreState) {
        if CS_DEPTH.with(|d| { d.set(d.get() - 1); d.get() }) == 0 {
            CS_GUARD.with(|s| *s.borrow_mut() = None);
        }
    }
}
