//! Console domain handler: screen: test screens, screenshots, read-back compares, band dumps, bus write test, note / focus / REF queries (cold: memory.x slow block by module pattern).
use crate::clock::Clock;
use crate::console_cmd::Answer;
use crate::pass::screen::screenshot_flash;
use crate::pass::screen::{
    BandHw, FrameState, Glass, draw_screen, finish_sweep, held_refresh, screen_view,
    shot_hold_scope, sweep_finish, task_percent,
};
use crate::pass::state::{
    AcqState, CDC_STORE, FileState, PowerState, ScsiT, Store, Time, UiState, UsbBusT, UsbState,
};
use crate::pass::timers::brightness;
use crate::pass::usb_io::pass_drive_step;
use crate::{Hw, acquire, clock, display, shot_io};
use console::reply::screen as reply;
use console::{Action, Line, ScreenCmd, lit, reply_lit};
use fpgamap::glass::readback::READY_TIMEOUT_US;
use usb_device::prelude::UsbDevice;
use usbd_serial::SerialPort;

// The two arms with the largest locals run in their own frames (the 1 KB frame limit of the
// stack-frame budget check), so console_screen's frame holds only the shared state.
/// Console lines of the screen: test screens, screenshots and read-back compares, band dumps, bus
/// write test, note / focus / REF queries.
#[inline(never)]
pub(super) fn console_screen(
    answer: Answer<'_>,
    cmd: ScreenCmd,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    files: &mut FileState,
    power: &PowerState,
) {
    let Answer { out, pending } = answer;
    // SHOT? / PIX? / SCREENSHOT on an image that is not this app's: refused at once (its rows 0x60-0x65 never get ready).
    if let Some(refusal) = console::image_refusal(&cmd, &ui.image) {
        return out.say(refusal);
    }
    // SHOT? / PIX? / XW read 0x60-0x65 as a `Shot` reader of the read-out arbiter: a
    // running flash screenshot save (it owns 0x60-0x65 over many passes and holds the upload) or any other holder the
    // table lets refuse `Shot` (a CSV save) answers the busy reply; a run holds the claim until this handler returns.
    let _readback = match console::readback_claim(&cmd, crate::readout::get()) {
        Ok(claim) => claim,
        Err(busy) => return out.say(busy),
    };
    match cmd {
        ScreenCmd::Screen(n) => {
            // the test screen stays until the next live redraw request; drawn + uploaded at once.
            let name = ui::screens::ALL[n].0;
            ui.redraw.show_test_screen(n as u8);
            finish_running_sweep(hw, acq, ui, power, files);
            let (words, us) = (ui::FRAME_WORDS, ui.sweep.last_us);
            out.say(reply::screen(n, name, words, us));
        }
        ScreenCmd::Shot(pace_us) => {
            shot_compare(Answer { out, pending }, pace_us, hw, acq, ui, usb, power, files);
        }
        // The screen as console lines (fpgamap::glass::frame_dump), no read-back, no
        // flash write, no FPGA register beyond the band sweep finished first; one handler invocation.
        // Screenshot(target usb|flash): the FPGA read-back of the glass -> the console
        // (one handler pass, no flash write) | the BMP file (the Save > File > Image path). One arm
        // with FRAME? (same inputs; the main loop's fast-flash code stays small).
        a @ (ScreenCmd::Frame | ScreenCmd::Screenshot(_)) => {
            // FRAME? / SCREENSHOT hold the pass; SCREENSHOT FLASH's request pass draws a full sweep
            let mut kick = Time::new(hw.clock, &hw.uptime).kick();
            pending.loop_exempt = true; // console::holds_pass (a literal here: 48 B less fast flash)
            let target = if let ScreenCmd::Screenshot(t) = a { Some(t) } else { None };
            let state = FrameState {
                view: screen_view!(ui, acq, power, files),
                progress: task_percent(acq.app.selfcal(), files, &usb.disk),
                shadow: &acq.shadow,
            };
            let link = held_usb!(usb, hw);
            let glass = Glass {
                sweep: &mut ui.sweep,
                frame: ui.frame,
                redraw: &mut ui.redraw,
                held_drawn: &mut ui.held_drawn,
                fpga: &mut hw.fpga,
                dma: &mut hw.dma,
                clock: hw.clock,
                ac: &mut acq.acquire,
            };
            match target {
                None => frame_command(out, glass, &state, link, usb.cdc_tx, &mut kick),
                Some(t) => {
                    let flash = (t == console::ShotTarget::Flash).then_some(&mut files.shot);
                    screenshot(out, flash, glass, &state, link, usb.cdc_tx, &mut kick);
                }
            }
        }
        ScreenCmd::PushFault => {
            ui.sweep.push_fault = true;
            ui.redraw.request();
            out.say(reply_lit(lit!(b"XE armed: the next band push reads a reserved address")));
        }
        ScreenCmd::BusWriteTest(t) => {
            super::bus_test::bus_write_test_cmd(out, &t, hw, acq, ui, power, files);
        }
        ScreenCmd::Pixels(start) => pixels_query(out, hw, start),
        ScreenCmd::NoteQuery => note_query(out, crate::pass::notes::shown_note(ui, acq)),
        ScreenCmd::FocusQuery => focus_query(out, &ui.menu, acq.app.settings()),
        ScreenCmd::GenUiQuery => out.say(console::reply::keys::gen_ui(&acq.app.gen_ui().state())),
        ScreenCmd::RefQuery => {
            // 8.x-REF shown mask + the stored slots (reads NREF.BIN: a file access, LOOP? exempt)
            pending.loop_exempt = true;
            let mut kick = hw.time().kick();
            let q = files.ref_io.query(&mut hw.store().drive(&mut kick, &mut usb.disk));
            super::file_reply(out, super::FileReply::Ref(&q));
        }
        ScreenCmd::CalibQuery => {
            pending.loop_exempt = true; // a file access, as REF?
            let mut kick = hw.time().kick();
            let cal = acquire::calibration();
            let q = files.calib.query(&mut hw.store().drive(&mut kick, &mut usb.disk), cal);
            out.say(reply::calib(q));
        }
    }
}

/// PIX?: 16 pixels of the glass read back from `start`.
fn pixels_query(out: &mut Line, hw: &mut Hw, start: u32) {
    let clock = hw.clock;
    let wait_us = |us: u32| clock.wait_us(us);
    let mut words = [0u16; 16];
    let ready = display::read_pixels(&mut hw.fpga, start, &mut words, wait_us, READY_TIMEOUT_US);
    out.say(reply::pix(start, &words, ready));
}

/// SHOT?: finish the running sweep, then the read-back compare of the glass.
#[inline(never)]
fn shot_compare(
    answer: Answer<'_>,
    pace_us: u32,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    usb: &mut UsbState,
    power: &PowerState,
    files: &mut FileState,
) {
    let Answer { out, pending } = answer;
    // the compare holds the pass for a whole read-back: LOOP? exempt
    pending.loop_exempt |= console::holds_pass(&Action::Screen(ScreenCmd::Shot(pace_us)));
    // A key in the same pass (or the same CDC packet) requested a redraw, or a sweep is half
    // done: finish it first, so the compare never sees the old LCD content.
    finish_running_sweep(hw, acq, ui, power, files);
    let mut link = held_usb!(usb, hw);
    let (view, held) = (screen_view!(ui, acq, power, files), ui.held_drawn);
    let mut draw = |f: &mut ui::Frame| draw_screen(f, &view, held);
    let r = display::capture_compare(
        &mut hw.fpga,
        ui.frame,
        &mut draw,
        |us| hw.clock.wait_us(us),
        READY_TIMEOUT_US,
        pace_us,
        &mut || link.serve(),
        None,
    );
    out.say(console::reply::screen::shot(&r));
}

/// The running band sweep ends (the screen view + draw closure live only in this frame; XW keeps its test result in its own).
#[inline(never)]
pub(super) fn finish_running_sweep(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    power: &PowerState,
    files: &mut FileState,
) {
    let bl = brightness(acq.app.settings(), ui.lamp);
    held_refresh(ui, acq, &mut hw.fpga);
    let (view, held) = (screen_view!(ui, acq, power, files), ui.held_drawn);
    let mut draw = |f: &mut ui::Frame| draw_screen(f, &view, held);
    sweep_finish(
        &mut ui.sweep,
        &mut ui.redraw,
        ui.frame,
        &mut draw,
        BandHw { fpga: &mut hw.fpga, dma: &mut hw.dma, clock: hw.clock },
        bl,
    );
}

/// FRAME? stall limits: one wait for the host to take bytes, and all waits of one dump summed.
pub(crate) const FRAME_STALL_MS: u32 = 500;
pub(crate) const FRAME_STALL_TOTAL_MS: u32 = 3000;

/// CDC writer of one FRAME? dump: `send` polls the USB device and offers bytes to the CDC port (returns how many it
/// took); a write gives up when the host took nothing for FRAME_STALL_MS or the dump's waits sum to FRAME_STALL_TOTAL_MS.
pub(crate) struct FramePump<'a> {
    pub(crate) send: &'a mut dyn FnMut(&[u8]) -> usize,
    pub(crate) kick: &'a mut dyn FnMut(),
    pub(crate) clock: Clock,
    pub(crate) stalled: u32,
}

impl FramePump<'_> {
    #[inline(never)]
    pub(crate) fn put(&mut self, mut bytes: &[u8]) -> bool {
        let per_ms = clock::CYCLES_PER_MS;
        let mut since: Option<u32> = None;
        while !bytes.is_empty() {
            let n = (self.send)(bytes).min(bytes.len());
            let now = self.clock.now_cycles();
            let waited = since.map_or(0, |t| now.wrapping_sub(t));
            if n > 0 {
                bytes = &bytes[n..];
                self.stalled = self.stalled.saturating_add(waited);
                since = None;
                continue;
            }
            since.get_or_insert(now);
            (self.kick)();
            if waited >= FRAME_STALL_MS * per_ms
                || self.stalled.saturating_add(waited) >= FRAME_STALL_TOTAL_MS * per_ms
            {
                return false;
            }
        }
        true
    }
}

/// FRAME?: the queued console replies first, then per band: draw it (`draw` = draw_screen of this
/// pass's state, the sweep finished by the caller) and send its 8 `F` rows; then the 12 `S` lines
/// of `spans` and the 6 `S 3` lines of `lane2` (the last trace frame written to the span port,
/// shadow::Shadow::shown_spans via FrameState::shadow) and the end line (`end` = progress percent,
/// shown REF mask, S lines complete = Shadow::shown_all_valid; its rows and sum are set here). Nothing else of the main loop runs
/// in between. A stall ends it with Err(row) (row = the F row in flight, 0 = while the queued
/// replies drain, 240 = during the S / end lines): the caller replies `FRAME abort <row>`
/// (frame_reply).
// Cold (console only): own section, out of the fast-flash main loop.
#[inline(never)]
pub(crate) fn frame_dump(
    frame: &mut ui::Frame,
    draw: &mut dyn FnMut(&mut ui::Frame),
    spans: &[[fpgamap::spans::Span; fpgamap::spans::SPAN_COLS]; 2],
    lane2: &[fpgamap::spans::Span; fpgamap::spans::SPAN_COLS],
    end: fpgamap::glass::frame_dump::End,
    cdc_tx: &mut crate::cdc_tx::TxQueue,
    send: &mut dyn FnMut(&[u8]) -> usize,
    clock: Clock,
    kick: &mut dyn FnMut(),
) -> Result<(), usize> {
    use fpgamap::glass::frame_dump as fd;
    let mut pump = FramePump { send, kick, clock, stalled: 0 };
    if !drain_queued(&mut pump, cdc_tx) {
        return Err(0);
    }
    let mut sum = 0u32;
    // one line buffer for the F, S and end lines (the frame stays below the 1 KB stack-guard limit)
    let mut line = [0u8; fd::ROW_MAX];
    for band in 0..ui::BANDS {
        (pump.kick)();
        frame.begin(band);
        draw(frame);
        for y in frame.y0()..frame.y0() + ui::BAND_ROWS {
            let n = fd::row(&|x| frame.get(x, y).value(), y, &mut line);
            sum = sum.wrapping_add(fd::line_sum(&line[..n]));
            if !pump.put(&line[..n]) {
                return Err(y);
            }
        }
    }
    // `S 0` / `S 1` = the two span lanes, `S 3` = span lane 2 (Shadow::shown_lane2)
    for (lane, spans) in [&spans[0], &spans[1], lane2].into_iter().enumerate() {
        for part in 0..fd::SPAN_LINES {
            let Some(s) = line.first_chunk_mut::<{ fd::SPAN_MAX }>() else {
                return Err(ui::HEIGHT);
            };
            let n = fd::lane_line(spans, lane, part, s);
            sum = sum.wrapping_add(fd::line_sum(&line[..n]));
            if !pump.put(&line[..n]) {
                return Err(ui::HEIGHT);
            }
        }
    }
    let Some(e) = line.first_chunk_mut::<{ fd::END_MAX }>() else { return Err(ui::HEIGHT) };
    let n = fd::end_line(&fd::End { rows: ui::HEIGHT as u32, sum, ..end }, e);
    if !pump.put(&line[..n]) {
        return Err(ui::HEIGHT);
    }
    Ok(())
}

/// USB for a console command that holds the pass (FRAME?, SCREENSHOT, SHOT?, the SHADOW? compare:
/// up to seconds, repeated as fast as a script asks): the device with its classes, and the drive.
/// Without `serve` a port reset stays unanswered and a drive READ stands still until the pass ends.
pub(crate) struct HeldUsb<'a> {
    pub(crate) device: &'a mut UsbDevice<'static, UsbBusT>,
    pub(crate) toggles: &'a mut usbd::ToggleReset<'static, crate::usb::UsbHw>,
    pub(crate) usbtmc: &'a mut crate::tmc::TmcClass<'static, UsbBusT>,
    pub(crate) serial: &'a mut SerialPort<'static, UsbBusT, [u8; CDC_STORE], [u8; CDC_STORE]>,
    pub(crate) scsi: &'a mut ScsiT,
    pub(crate) disk: &'a mut crate::msc::Disk<'static>,
    pub(crate) store: Store<'a>,
    pub(crate) time: Time<'a>,
}

/// `HeldUsb` of one command, cut from `UsbState` and `Hw` (`$usb.cdc_tx`, `$hw.fpga`, `$hw.dma` stay free).
macro_rules! held_usb {
    ($usb:expr, $hw:expr) => {
        $crate::console_cmd::screen::HeldUsb {
            device: &mut $usb.device,
            toggles: &mut $usb.toggles,
            usbtmc: &mut $usb.usbtmc,
            serial: &mut $usb.serial,
            scsi: &mut $usb.scsi,
            disk: &mut $usb.disk,
            store: $crate::pass::state::Store::new(&$hw.flash, &$hw.port_a),
            time: $crate::pass::state::Time::new($hw.clock, &$hw.uptime),
        }
    };
}
pub(super) use held_usb;

impl HeldUsb<'_> {
    /// Watchdog kick, one poll of all classes, one step of the drive command.
    #[inline(never)]
    pub(crate) fn serve(&mut self) {
        let mut kick = self.time.kick();
        kick();
        self.device.poll(&mut [
            &mut *self.toggles,
            &mut *self.usbtmc,
            &mut *self.serial,
            &mut *self.scsi,
        ]);
        pass_drive_step(
            self.scsi,
            self.disk,
            self.device.state(),
            self.store.flash,
            self.store.port_a,
            &mut kick,
        );
    }

    fn send(&mut self, bytes: &[u8]) -> usize {
        // serve, then offer `bytes` to the CDC port (returns how many it took)
        self.serve();
        self.serial.write(bytes).unwrap_or(0)
    }
}

fn drain_queued(pump: &mut FramePump<'_>, cdc_tx: &mut crate::cdc_tx::TxQueue) -> bool {
    // the queued console replies go out first; false = the host stalled
    let queued = cdc_tx.pending().len();
    let ok = pump.put(cdc_tx.pending());
    cdc_tx.consumed(queued);
    ok
}

/// Console FRAME?: finish a running / requested band sweep (as SHOT?), dump the screen drawn from this pass's
/// state (frame_dump into the overlay band, UiState::frame), request a redraw; the reply = None or the abort line. Out of main's
/// code: the arm with its closures inline was ~0.6 KB of the fast-flash main loop.
#[inline(never)]
pub(crate) fn frame_command(
    out: &mut Line,
    mut glass: Glass<'_, impl fpgamap::Bus>,
    s: &FrameState<'_>,
    mut usb: HeldUsb<'_>,
    cdc_tx: &mut crate::cdc_tx::TxQueue,
    kick: &mut dyn FnMut(),
) {
    finish_sweep(&mut glass, s);
    let Glass { frame, redraw, held_drawn, clock, .. } = glass;
    let held = *held_drawn;
    let mut draw = |f: &mut ui::Frame| draw_screen(f, &s.view, held);
    let end = fpgamap::glass::frame_dump::End {
        rows: 0, // filled by frame_dump
        sum: 0,  // filled by frame_dump
        progress: s.progress,
        refs: s.view.screen.refs.mask(),
        lanes_valid: s.shadow.shown_all_valid(),
    };
    let mut send = |bytes: &[u8]| usb.send(bytes);
    let r = frame_dump(
        frame,
        &mut draw,
        s.shadow.shown_spans(),
        s.shadow.shown_lane2(),
        end,
        cdc_tx,
        &mut send,
        clock,
        kick,
    );
    redraw.request();
    frame_reply(out, r);
}

impl fpgamap::glass::shot_stream::Port for FramePump<'_> {
    fn send(&mut self, bytes: &[u8]) -> bool {
        self.put(bytes)
    }

    fn kick(&mut self) {
        (self.kick)();
    }
}

/// Screenshot(target usb|flash) (target = usb or flash: the framebuffer to the target): the FPGA
/// read-back of the glass (fpgamap::glass::readback) -> the console (screenshot_usb) | the BMP file (screenshot_flash)
/// (`flash` = the saver of the flash target, None = usb). Both targets refused while a flash save runs (console::screenshot_busy: it owns 0x60-0x65 and holds the upload).
#[inline(never)]
pub(crate) fn screenshot(
    out: &mut Line,
    flash: Option<&mut shot_io::ShotIo>,
    mut glass: Glass<'_, impl fpgamap::Bus>,
    s: &FrameState<'_>,
    usb: HeldUsb<'_>,
    cdc_tx: &mut crate::cdc_tx::TxQueue,
    kick: &mut dyn FnMut(),
) {
    let target =
        if flash.is_some() { console::ShotTarget::Flash } else { console::ShotTarget::Usb };
    if let Some(busy) = console::screenshot_busy(
        &Action::Screen(ScreenCmd::Screenshot(target)),
        crate::readout::shot_held(),
        crate::readout::get().refusing(fpgamap::readout::Holder::Shot).is_some(),
    ) {
        return out.say(busy);
    }
    match flash {
        None => screenshot_usb(out, glass, s, usb, cdc_tx, kick),
        Some(shot) => match screenshot_flash(&mut glass, s, shot) {
            Some(number) => out.say(reply::screenshot_flash(u32::from(number))),
            None => out.say(console::screenshot_refused()),
        },
    }
}

/// Screenshot(target usb) (console SCREENSHOT): finish a running / requested band sweep (the screen frozen:
/// nothing else of the main loop runs until the end), the queued console replies first, then the FPGA read-back of
/// the glass straight to the CDC port (fpgamap::glass::shot_stream::capture: window by window, no frame buffer, 0x65 = 0 on every
/// exit, stalls as FRAME?: FRAME_STALL_MS / FRAME_STALL_TOTAL_MS); no flash write. A running recorder is stopped
/// for the read-back (acquire::shot_hold, as the flash target) and resumed on every exit (one acquire::shot_release).
/// Reply = None or the abort line.
#[inline(never)]
pub(crate) fn screenshot_usb(
    out: &mut Line,
    mut glass: Glass<'_, impl fpgamap::Bus>,
    s: &FrameState<'_>,
    mut usb: HeldUsb<'_>,
    cdc_tx: &mut crate::cdc_tx::TxQueue,
    kick: &mut dyn FnMut(),
) {
    finish_sweep(&mut glass, s);
    let Glass { fpga, clock, ac, .. } = glass;
    shot_hold_scope(ac, fpga, s.view.mode, s.view.setup()); // one record over the whole read-back (a running XY / Y-T trace: no mosaic)
    // Every capture end (queued replies not drained = host, ready, stale, success) leaves this block: no return
    // inside, so the one shot_release below always runs.
    let r = {
        let mut send = |bytes: &[u8]| usb.send(bytes);
        let mut pump = FramePump { send: &mut send, kick, clock, stalled: 0 };
        if drain_queued(&mut pump, cdc_tx) {
            fpgamap::glass::shot_stream::capture(&mut *fpga, &|us| clock.wait_us(us), &mut pump)
        } else {
            Err((0, fpgamap::glass::shot_stream::Abort::Host))
        }
    };
    ac.engine.shot_release(fpga);
    screenshot_reply(out, r);
}

/// The SCREENSHOT abort reply, on its own line after a cut row (separate: the reply line stays off the capture's
/// stack frame).
#[inline(never)]
pub(crate) fn screenshot_reply(
    out: &mut Line,
    r: Result<(), (usize, fpgamap::glass::shot_stream::Abort)>,
) {
    let Err((row, why)) = r else { return };
    let mut b = [0u8; fpgamap::glass::frame_dump::END_MAX];
    let n = fpgamap::glass::shot_stream::abort_line(row, why, &mut b);
    out.say(console::reply::screen::abort_tail(&b[..n]));
}

/// The FRAME? abort reply (`row` from frame_dump), on its own line after a cut row (separate: the reply line stays
/// off frame_dump's stack frame, which is live under every band draw).
#[inline(never)]
pub(crate) fn frame_reply(out: &mut Line, r: Result<(), usize>) {
    let Err(row) = r else { return };
    let mut b = [0u8; fpgamap::glass::frame_dump::END_MAX];
    let n = fpgamap::glass::frame_dump::abort_line(row, &mut b);
    out.say(console::reply::screen::abort_tail(&b[..n]));
}

/// Console `NOTE?`: `NOTE <tag or -> <text or ->` of the note the page now up draws (read-only; `notes::shown_note`: the
/// shared note line, or the DMM session / GEN output note of that page; a page note has no tag, so `-`).
#[inline(never)]
pub(crate) fn note_query(out: &mut Line, note: Option<crate::pass::notes::ShownNote<'_>>) {
    match note {
        Some(n) => out.say(console::reply::keys::note(n.tag, Some(n.text))),
        None => out.say(console::reply::keys::note("", None)),
    }
}

/// Console `FOCUS?`: `FOCUS CH1|CH2|HOR|TRIG|CURSOR|FFT` (read-only).
#[inline(never)]
pub(crate) fn focus_query(
    out: &mut Line,
    menu: &ui::menu::Menu,
    settings: &ui::menu::UserSettings,
) {
    use fpgamap::focus::Focus;
    let name = match menu.focus(settings) {
        Focus::Channel(0) => "CH1",
        Focus::Channel(_) => "CH2",
        Focus::Horizontal => "HOR",
        Focus::Trigger => "TRIG",
        Focus::Cursor => "CURSOR",
        Focus::Fft => "FFT",
    };
    out.say(console::reply::keys::focus(name));
}
