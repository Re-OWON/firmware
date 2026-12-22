//! Display overlay over the FPGA bus (behaviour taken from the stock firmware, its boot emulated):
//! - frame upload (interface v3, docs/46 0x01/0x03): per band, overlay_ptr (0x03) = the band's first word, then the
//!   band's halfword writes to register 0x01 in order (one `strh` per word, no extra delay: the EXMC write time paces it);
//! - palette = stock 0x0802FD38: registers 0xC0..0xCD = `crate::glass::UI_PALETTE` (stock / Carbon by feature ui-stock; the stock boot writes it right after its
//!   first frame upload);
//! - backlight = register 0xAD, PWM duty 0..1000 (0 = off; stock writes it every main-loop pass, docs/16-usb-scpi 'Backlight').
//! The overlay data / palette / backlight rows are base rows of every interface v3 image (docs/46 §1, fpga compose).

//! Generic over `crate::Bus`: the firmware passes its EXMC `FpgaBus`, host tests a register mock
//! (mcu/ui/tests/display_mock.rs: upload sink, palette registers, read-back FIFO with the stale-ready window).
use crate::glass::{BandFrame, BANDS, BAND_ROWS, BAND_WORDS, UI_PALETTE};
use crate::regs::{BACKLIGHT, OVERLAY_DATA, OVERLAY_PTR, PALETTE};
use crate::Bus;

pub const BACKLIGHT_MAX: u16 = 1000;

pub fn write_palette(bus: &mut impl Bus) {
    for (&row, &rgb565) in PALETTE.iter().zip(UI_PALETTE.iter()) {
        bus.set(row, rgb565);
    }
}

/// Before the words of band `band` (CPU writes; the DMA push sends the words after it): overlay_ptr = the band's first
/// word, so any band uploads alone (dirty band).
pub fn begin_band(bus: &mut impl Bus, band: usize) {
    bus.set_ptr(OVERLAY_PTR, (band * BAND_WORDS) as u16);
}

/// The register address of the overlay data port (a DMA push target, the overlay words of `upload_band`).
pub const OVERLAY_DATA_ADDR: u8 = OVERLAY_DATA.addr();

/// Upload one band (band renderer): overlay_ptr (0x03) = band x BAND_WORDS, then the band's words (compose.py `ovl_addr`
/// + 1 per word), so bands upload in any order or alone; other register traffic between bands does not move the address.
/// Returns the words written (BAND_WORDS).
pub fn upload_band(bus: &mut impl Bus, frame: &impl BandFrame) -> usize {
    begin_band(bus, frame.band());
    let mut n = 0;
    for word in frame.words() {
        bus.push(OVERLAY_DATA, word);
        n += 1;
    }
    n
}

/// A whole sweep at once (SCREEN, SHOT?, save hold, host tests): every band drawn by `draw` and uploaded.
/// Returns the words written (FRAME_WORDS).
pub fn upload_all<F: BandFrame>(bus: &mut impl Bus, frame: &mut F, draw: &mut dyn FnMut(&mut F)) -> usize {
    let mut n = 0;
    for b in 0..BANDS {
        frame.begin(b);
        draw(frame);
        n += upload_band(bus, frame);
    }
    n
}

/// Duty is clamped to 0..=1000.
pub fn set_backlight(bus: &mut impl Bus, duty: u16) -> u16 {
    let duty = duty.min(BACKLIGHT_MAX);
    bus.set(BACKLIGHT, duty);
    duty
}

/// Progress bar word (compose register 0x7D, fpga compose.py `bar_show` / `bar_percent`): bit 0 = shown,
/// bits 7:1 = percent (the FPGA fills at most 100); 0 = hidden. The bar is drawn on the LCD only, not in the
/// screenshot read-back.
pub fn progress_word(percent: Option<u8>) -> u16 {
    percent.map_or(0, |p| u16::from(p.min(100)) << 1 | 1)
}

/// Show the progress bar at `percent` (0..=100), or hide it (None).
pub fn progress(bus: &mut impl Bus, percent: Option<u8>) {
    bus.set(crate::regs::PROGRESS, progress_word(percent));
}

/// `done` of `total` in percent, 0..=100 (rounded down; total 0 = 100).
pub fn percent_of(done: u32, total: u32) -> u8 {
    if total == 0 {
        return 100;
    }
    (u64::from(done.min(total)) * 100 / u64::from(total)) as u8
}

/// The bar of the running long task (Self-cal, screenshot / CSV file save). The main loop calls `set` every pass
/// with the task's percent (None = no task running), so every end of a task (done, refused, cancelled, error)
/// hides the bar on the next pass; the register is written only on a change (the first call always writes).
pub struct ProgressBar {
    written: Option<u16>,
}

impl Default for ProgressBar {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgressBar {
    pub const fn new() -> Self {
        ProgressBar { written: None }
    }

    /// `set` would write the register (a change, or the first call).
    pub fn due(&self, percent: Option<u8>) -> bool {
        self.written != Some(progress_word(percent))
    }

    pub fn set(&mut self, bus: &mut impl Bus, percent: Option<u8>) {
        if self.due(percent) {
            progress(bus, percent);
            self.written = Some(progress_word(percent));
        }
    }
}

// Screen capture = stock 0x080410A0 (../docs/10, stock regs 0xA0..0xA5 = our shot_* rows): 0xA5 = 1, ~100 ms, then 40 blocks of 1,920 pixels:
// pixel address -> 0xA1 (low 16) + 0xA2 (high 16) (stock 32-bit writer 0x08015626), 0xA0 = 1, poll 0xA4 != 0, read
// 1,920 RGB565 words from 0xA3 (row-major); finally 0xA5 = 0. Stock polls 0xA4 without a timeout; here it is bounded.
// The read loop (with the stale-ready handshake) is crate::glass::readback, shared by all screenshot targets and SHOT? / PIX?.
use crate::glass::readback::{ReadBack, Window, WINDOWS, WINDOW_PIXELS};

/// Composite read back vs the overlay: every non-key pixel must read its code's colour.
pub struct ShotCompare {
    pub matched: u32,
    pub mismatched: u32,
    pub key: u32,
    pub ready_timeouts: u32,
    /// Mismatches whose read colour equals the expected colour of the previous / next pixel in read order
    /// (a duplicated / skipped 0x63 word shows up here).
    pub shift_prev: u32,
    pub shift_next: u32,
    /// x, y, read colour, expected colour of the first mismatch.
    pub first: Option<(u16, u16, u16, u16)>,
    /// Windows whose 0x64 ready 0 was seen / missed (ReadBack::zero_seen / zero_missed; missed = a stuck or stale
    /// 0x64, the window may hold the previous window's pixels): SHOT? `ready0 <seen>/<missed>`.
    pub ready0_seen: u16,
    pub ready0_missed: u16,
}


/// Expected colour of pixel p in read order (row-major); None = key, outside the frame or outside the band in `frame`
/// (the shift diagnostics do not look across a band edge).
fn expected_at(frame: &impl BandFrame, p: usize) -> Option<u16> {
    if p >= crate::glass::WIDTH * crate::glass::HEIGHT {
        return None;
    }
    crate::glass::code_rgb565(frame.code(p % crate::glass::WIDTH, p / crate::glass::WIDTH))
}

/// Longest `pace_us` accepted: 76,800 x 10 us + 40 LCD frames ~ 1.5 s, inside the 2 s HEARTBEAT stall limit and far
/// inside the ~19 s watchdog.
pub const MAX_PACE_US: u32 = 10;

/// `wait_us(us)` busy-waits; `ready_timeout_us` bounds each 0x64 poll (the first timeout aborts the capture);
/// `pace_us` (<= MAX_PACE_US) waits between two 0x63 reads; `kick` feeds the watchdog once per block.
/// The expected overlay comes from `draw` band by band (no full frame in RAM); the caller uploaded the same
/// state first (`upload_all`). `trace` (span shadow check) gets every key pixel (x, y, read colour).
// Cold (SCREEN / trace compare test commands): own section, kept out of the fast-flash hot patterns (fw/memory.x).
// FLASH-DUP: a thin generic shim; the body (`shared`, nested so its symbol keeps the capture_compare prefix of the
// memory.x cold pattern) takes `wait_us` and `kick` as trait objects: one instance per (frame, bus) pair instead of one
// per caller closure (3 in the fw).
pub fn capture_compare<F: BandFrame>(
    bus: &mut impl Bus,
    frame: &mut F,
    draw: &mut dyn FnMut(&mut F),
    wait_us: impl Fn(u32),
    ready_timeout_us: u32,
    pace_us: u32,
    kick: &mut impl FnMut(),
    trace: Option<&mut crate::glass::trace_compare::TraceCompare>,
) -> ShotCompare {
    #[inline(never)] // FS2-D1: stays its own cold symbol (memory.x cold block) at opt-level z
    #[cfg_attr(target_os = "none", optimize(size))] // FS2-FWS: cold, fw crate at "s" (the hot path keeps s)
    #[allow(clippy::too_many_arguments)]
    fn shared<F: BandFrame, B: Bus>(
        bus: &mut B,
        frame: &mut F,
        draw: &mut dyn FnMut(&mut F),
        wait_us: &dyn Fn(u32),
        ready_timeout_us: u32,
        pace_us: u32,
        kick: &mut dyn FnMut(),
        mut trace: Option<&mut crate::glass::trace_compare::TraceCompare>,
    ) -> ShotCompare {
        let pace_us = pace_us.min(MAX_PACE_US);
        let mut r = ShotCompare { matched: 0, mismatched: 0, key: 0, ready_timeouts: 0, shift_prev: 0, shift_next: 0, first: None, ready0_seen: 0, ready0_missed: 0 };
        ReadBack::enable(bus);
        wait_us(crate::glass::readback::SETTLE_MS * 1000);
        let mut rb = ReadBack::new();
        // Band held in `frame` (None = not drawn yet: the caller's frame may hold any band or stale content). The shift
        // probes p - 1 / p + 1 read the key across a band boundary (counted as no shift there).
        let mut drawn: Option<usize> = None;
        for window in 0..WINDOWS {
            kick();
            let address = window * WINDOW_PIXELS;
            let compare = |i: usize, got: u16| {
                if pace_us != 0 {
                    wait_us(pace_us);
                }
                let p = address + i;
                let (x, y) = (p % crate::glass::WIDTH, p / crate::glass::WIDTH);
                let band = y / BAND_ROWS;
                if drawn != Some(band) {
                    frame.begin(band);
                    draw(frame);
                    drawn = Some(band);
                }
                match expected_at(frame, p) {
                    None => {
                        r.key += 1;
                        if let Some(t) = trace.as_deref_mut() {
                            t.pixel(x, y, got);
                        }
                    }
                    Some(exp) if exp == got => r.matched += 1,
                    Some(exp) => {
                        r.mismatched += 1;
                        if p > 0 && expected_at(frame, p - 1) == Some(got) {
                            r.shift_prev += 1;
                        }
                        if expected_at(frame, p + 1) == Some(got) {
                            r.shift_next += 1;
                        }
                        r.first.get_or_insert((x as u16, y as u16, got, exp));
                    }
                }
                true
            };
            if rb.window(bus, address, &wait_us, ready_timeout_us, compare) == Window::Timeout {
                // Nothing captured: an empty FIFO reads garbage, so stop here.
                r.ready_timeouts += 1;
                break;
            }
        }
        ReadBack::disable(bus);
        r.ready0_seen = rb.zero_seen;
        r.ready0_missed = rb.zero_missed;
        r
    }
    shared(bus, frame, draw, &wait_us, ready_timeout_us, pace_us, kick, trace)
}

/// 16 raw read-back words from pixel `start` (row-major): the capture window starts at `start` (pixel granular,
/// ../docs/14 'Window'); the rest of the 1920-word window is drained.
/// Returns false when 0x64 stayed 0 for `ready_timeout_us`.
pub fn read_pixels(bus: &mut impl Bus, start: u32, out: &mut [u16; 16], wait_us: impl Fn(u32), ready_timeout_us: u32) -> bool {
    ReadBack::enable(bus);
    wait_us(crate::glass::readback::SETTLE_MS * 1000);
    // The rest of the window is drained as the stock loop does (the next request starts from an empty read side).
    let keep = |i: usize, word: u16| {
        if let Some(o) = out.get_mut(i) {
            *o = word;
        }
        true
    };
    let ready = ReadBack::new().window(bus, start as usize, &wait_us, ready_timeout_us, keep) == Window::Read;
    ReadBack::disable(bus);
    ready
}
