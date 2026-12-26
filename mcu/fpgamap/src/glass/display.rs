//! Display overlay over the FPGA bus:
//! - frame upload (interface v3): per band, overlay_ptr (reg 0x03) = the band's first word, then
//!   the band's halfword writes to register 0x01 in order (one `strh` per word, no extra delay:
//!   the EXMC write time paces it);
//! - palette: registers 0xC0..0xCD = `crate::glass::UI_PALETTE` (Carbon);
//! - backlight = register 0xAD, PWM duty 0..1000 (0 = off).
//!
//! The overlay data / palette / backlight rows are base rows of every interface v3 image.

//! Generic over `crate::Bus`: the firmware passes its EXMC `FpgaBus`, host tests a register mock
//! (mcu/ui/tests/display_mock.rs: upload sink, palette registers, read-back FIFO).
use crate::Bus;
use crate::glass::{BAND_WORDS, BANDS, BandFrame, UI_PALETTE};
use crate::regs::{BACKLIGHT, OVERLAY_DATA, OVERLAY_PTR, PALETTE};

pub const BACKLIGHT_MAX: u16 = 1000;

pub fn write_palette(bus: &mut impl Bus) {
    for (&row, &rgb565) in PALETTE.iter().zip(UI_PALETTE.iter()) {
        bus.set(row, rgb565);
    }
}

/// Before the words of band `band` (CPU writes; the DMA push sends the words after it): overlay_ptr
/// = the band's first word, so any band uploads alone (dirty band).
pub fn begin_band(bus: &mut impl Bus, band: usize) {
    bus.set_ptr(OVERLAY_PTR, (band * BAND_WORDS) as u16);
}

/// The register address of the overlay data port (a DMA push target, the overlay words of
/// `upload_band`).
pub const OVERLAY_DATA_ADDR: u8 = OVERLAY_DATA.addr();

/// Upload one band (band renderer): overlay_ptr (0x03) = band x BAND_WORDS, then the band's words
/// (compose `ovl_addr` + 1 per word), so bands upload in any order or alone; other register traffic
/// between bands does not move the address. Returns the words written (BAND_WORDS).
pub fn upload_band(bus: &mut impl Bus, frame: &impl BandFrame) -> usize {
    begin_band(bus, frame.band());
    let mut n = 0;
    for word in frame.words() {
        bus.push(OVERLAY_DATA, word);
        n += 1;
    }
    n
}

/// A whole sweep at once (host tests only; the firmware uploads band by band): every band drawn by
/// `draw` and uploaded.
/// Returns the words written (FRAME_WORDS).
pub fn upload_all<F: BandFrame>(
    bus: &mut impl Bus,
    frame: &mut F,
    draw: &mut dyn FnMut(&mut F),
) -> usize {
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

/// Progress bar word (compose register 0x7D, fpga compose `bar_show` / `bar_percent`): bit 0 =
/// shown, bits 7:1 = percent (the FPGA fills at most 100); 0 = hidden. The bar is drawn on the LCD
/// only, not in the screenshot read-back.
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

/// The bar of the running long task (Self-cal, screenshot / CSV file save). The main loop calls
/// `set` every pass with the task's percent (None = no task running), so every end of a task (done,
/// refused, cancelled, error) hides the bar on the next pass; the register is written only on a
/// change (the first call always writes).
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
