//! The scope main screen overlay: top bar (mode, run marker, timebase, trigger-position bar,
//! trigger delay, status icons), bottom bar (CH1, CH2, sample rate, trigger), the trace-area side
//! strips with the level markers, and the trigger-time marker. The graticule, grid and traces are
//! FPGA layers under the colour key (cols 10..=311, rows 19..=220).
//!
//! Text goes through `draw::text`: FACE_S; deg/Ohm glyphs come with the screens that need them.
//! Values arrive preformatted.

use crate::band_work::BandWork;
use crate::draw::{Area, KEY_AREA};
pub use crate::quantity::{Quantity, QuantityBuf};
use crate::quantity::{chrome_quantity, chrome3, look_eng4, timebase_quantity, timebase_text};
use crate::{Frame, carbon};
use embedded_graphics::prelude::*;
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;

/// Where text and icons of our own design go: slot name and area. The host image compare (mcu/host)
/// reads them.
pub const TEXT_SLOTS: [(&str, Area); 11] = [
    ("mode", Area { x0: 4, x1: 35, y0: 3, y1: 16 }),
    ("timebase", Area { x0: 53, x1: 101, y0: 3, y1: 16 }),
    ("trig_delay", Area { x0: 220, x1: 282, y0: 3, y1: 16 }),
    ("status", Area { x0: 284, x1: 319, y0: 2, y1: 17 }),
    ("ch1_tag", Area { x0: 6, x1: 13, y0: 226, y1: 235 }),
    ("ch1", Area { x0: 16, x1: 67, y0: 224, y1: 237 }),
    ("ch2_tag", Area { x0: 75, x1: 82, y0: 226, y1: 235 }),
    ("ch2", Area { x0: 85, x1: 136, y0: 224, y1: 237 }),
    ("sample_rate", Area { x0: 142, x1: 215, y0: 224, y1: 237 }),
    ("trigger", Area { x0: 220, x1: 314, y0: 224, y1: 237 }),
    ("trig_time", Area { x0: 156, x1: 164, y0: 20, y1: 30 }),
];

/// The channel coupling the box icon shows (the front-end setting itself; no second enum).
pub use scope_core::fe::Coupling;

#[derive(Clone, Copy, Debug)]
pub struct ChannelView<'a> {
    pub on: bool,
    /// The status box tag: "1" / "2".
    pub tag: &'a str,
    /// Volts/div, e.g. "1.00" + " V".
    pub scale: Quantity<'a>,
    pub coupling: Coupling,
    /// Screen row of the channel's zero level (centre row of its left marker).
    pub zero_row: i32,
}

/// The fresh look's state pill (r1_1 / r1_2): green = acquiring with trigger lock (Trig, Scan), orange = waiting
/// for a trigger (Auto untriggered, Ready), red = stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pill {
    Trig,
    Wait,
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub struct MainView<'a> {
    /// "Auto" / "Trig" / "Stop" ...
    pub mode: &'a str,
    /// The state pill colour: running and triggered, waiting, stopped.
    pub pill: Pill,
    /// Tag of the acquisition mode in effect in the HOR cell (`acq_tag`).
    pub acq_tag: &'a str,
    /// The acquisition low-pass is on: the HOR cell shows its icon under the tag.
    pub acq_lp: bool,
    /// Acquisition ETS state (hold_ets.rs): Off = no tag; else the HOR cell shows "ETS" in place of `acq_tag`, dim
    /// while the bins fill, solid when locked, "ETS?" after a timeout.
    pub ets: scope_core::hold::EtsState,
    /// Record length text of the fresh top strip, e.g. "8K".
    pub record_len: &'a str,
    pub running: bool,
    /// e.g. "1.0" + "ms".
    pub timebase: Quantity<'a>,
    /// e.g. "0.000ps".
    pub trig_delay: &'a str,
    /// Trigger-position bar: displayed window [start, end] columns and the trigger column (centre of its marker).
    pub window: (i32, i32),
    pub trig_col_bar: i32,
    /// The top bar's power symbol (USB plug, battery bars, bolt, low-battery marks).
    pub power: PowerShown,
    pub ch: [ChannelView<'a>; 2],
    /// The knob focus: the selected channel box (`selected`); HOR: the `M:` and `T:` boxes, TRIG: the
    /// trigger box and the `T:` box are drawn as the selected box (light grey, black text).
    pub focus: Focus,
    /// e.g. "250KSa/s" or "250kSa/s" (`chrome3`, per look).
    pub sample_rate: &'a str,
    /// Trigger source 0 = CH1, 1 = CH2.
    pub trig_source: ChannelId,
    /// e.g. "CH1:DC".
    pub trig_label: &'a str,
    pub rising: bool,
    /// e.g. "0.00" + "pV".
    pub trig_level: Quantity<'a>,
    /// Trigger coupling (menu Trigger > Coupling; the fresh trigger cell's icon).
    pub trig_coupling: Coupling,
    /// Screen row of the trigger level (centre row of its right marker).
    pub trig_level_row: i32,
    /// Screen column of the trigger time (centre column of its top marker; 160 = T:0).
    pub trig_time_col: i32,
    /// Trigger position markers (time pentagon, top-bar record triangle) drawn; false in roll (roll review an
    /// untriggered roll record has no trigger position).
    pub trig_pos_shown: bool,
    /// A menu is open (the status cells then draw above the menu tray, `menu_cells`, and
    /// leave row 221 to the tray). `live` sets false, `screen::draw` the menu's state.
    pub menu_open: bool,
}

impl MainView<'_> {
    /// The channel the vertical controls act on (light box; FFT = its CH2 source); None = neither.
    pub fn selected(&self) -> Option<usize> {
        match self.focus {
            Focus::Channel(c) => Some(c.index()),
            Focus::Fft => Some(1),
            Focus::Horizontal | Focus::Trigger | Focus::Cursor => None,
        }
    }
}

/// The state of the reference view: Auto, M:1.0ms, CH1 + CH2 1.00 V DC at +2 / -2 div, 250 kSa/s,
/// CH1 DC rising edge at 0 V.
pub const REFERENCE_VIEW: MainView<'static> = MainView {
    mode: "Auto",
    pill: Pill::Wait,
    acq_tag: "Sa",
    acq_lp: false,
    ets: scope_core::hold::EtsState::Off,
    record_len: "",
    running: true,
    timebase: Quantity { number: "1.0", unit: "ms" },
    trig_delay: "0.000ps",
    window: (122, 198),
    trig_col_bar: 160,
    power: PowerShown {
        external: true,
        battery_bars: Some(4),
        low_battery_off: false,
        low_battery_warn: false,
    },
    ch: [
        ChannelView {
            on: true,
            tag: "1",
            scale: Quantity { number: "1.00", unit: " V" },
            coupling: Coupling::Dc,
            zero_row: 69,
        },
        ChannelView {
            on: true,
            tag: "2",
            scale: Quantity { number: "1.00", unit: " V" },
            coupling: Coupling::Dc,
            zero_row: 169,
        },
    ],
    focus: Focus::Channel(scope_core::channel::ChannelId::Ch1),
    sample_rate: "250KSa/s",
    trig_source: ChannelId::Ch1,
    trig_label: "CH1:DC",
    rising: true,
    trig_level: Quantity { number: "0.00", unit: "pV" },
    trig_coupling: Coupling::Dc,
    trig_level_row: 69,
    trig_time_col: 160,
    trig_pos_shown: true,
    menu_open: false,
};

const TAG_DIGIT: [&str; 2] = ["1", "2"];

// The chrome drawing (boxes, icons, markers, `draw`) is the look module `crate::main_chrome`.
pub use crate::main_chrome::{MENU_CELLS, STATE_PILL, draw, menu_cells};

/// First row of the REF info lines (top of the cell, Baseline::Top): inside the plot below the top bar (rows 0..=18)
/// and the frame row 19 + its 2-pixel ticks, as the cursor readout (cursor.rs ROW_MIN + 2).
pub const REF_INFO_ROW: i32 = KEY_AREA.y0 + 3;
/// Left column of the REF info lines (cursor readout column, cursor.rs COL_MIN + 2).
pub const REF_INFO_COL: i32 = KEY_AREA.x0 + 3;
/// Line pitch of the info lines (the 12-row text cell of `draw::text`).
pub const REF_INFO_PITCH: i32 = 12;
/// First row and height of the FFT range text's box (under the `M:` box of the top bar) when nothing is above it.
pub const RANGE_TOP: i32 = KEY_AREA.y0 + 1;
pub const RANGE_H: i32 = 13;

/// The texts at the top left of the plot stack top-down instead of overlapping: the
/// cursor readout box (`cursor::readout_rows`), the FFT range text (`fft` = FFT on), the REF info lines (`ref_lines`).
/// A text whose rows would hit one above it starts right below that one. Returns (first row of the range box, first row of
/// the first REF info line); with no cursors and no FFT the REF lines stay at REF_INFO_ROW. Rows only (no value formatted),
/// so the placement is the same in every band and does not follow the readout box dodging to the right.
pub fn left_stack(readout: Option<(i32, i32)>, fft: bool, ref_lines: usize) -> (i32, i32) {
    let hit = |a: (i32, i32), b: (i32, i32)| a.0 <= b.1 && b.0 <= a.1;
    let mut range_top = RANGE_TOP;
    if let Some(r) = readout.filter(|&r| hit((range_top, range_top + RANGE_H - 1), r)) {
        range_top = r.1 + 1;
    }
    let mut taken = [readout, fft.then_some((range_top, range_top + RANGE_H - 1))];
    taken.sort_unstable_by_key(|t| t.map(|r| r.0));
    let h = ref_lines as i32 * REF_INFO_PITCH;
    let mut ref_top = REF_INFO_ROW;
    for r in taken.into_iter().flatten() {
        if h > 0 && hit((ref_top, ref_top + h - 1), r) {
            ref_top = r.1 + 1;
        }
    }
    (range_top, ref_top)
}

/// Number of REF info lines `ref_info` draws: one per shown slot with info, plus the "missing" line.
pub fn ref_info_lines(refs: &crate::refs::RefShown) -> usize {
    (0..scope_core::refwave::SLOTS).filter(|&s| refs.info(s).is_some()).count()
        + usize::from(refs.missing().is_some())
}

/// The REF info line of shown slot `slot`: "R<n> CH<s> <V/div at the probe tip> <time/div>", e.g.
/// "R1 CH1 1.00V 500μs" (the chrome V/div format `chrome3` and the time/div text `timebase_text`,
/// as the bottom and top bars).
pub fn ref_info_line(
    w: &mut crate::text::Text24,
    slot: usize,
    info: &scope_core::refwave::Info,
) -> core::fmt::Result {
    let range = (info.range as usize).min(scope_core::fe::VDIV_UV.len() - 1);
    let probe = scope_core::user::Probe::of_option(info.probe);
    use crate::text::write_dec;
    use core::fmt::Write;
    w.write_char('R')?;
    write_dec(w, slot as u64 + 1, 0)?;
    w.write_str(" CH")?;
    write_dec(w, u64::from(info.source) + 1, 0)?;
    w.write_char(' ')?;
    chrome3(
        w,
        i64::from(scope_core::fe::VDIV_UV[range]) * i64::from(probe.factor()),
        -6,
        probe.unit().text(),
    )?;
    let tb = scope_core::acq::TB_LABEL[(info.tb as usize).min(scope_core::acq::TB_LABEL.len() - 1)];
    w.write_char(' ')?;
    timebase_text(w, tb)
}

/// The REF info lines upper left in the plot (8.x-REF, manual 'Display On': address number and waveform
/// information upper left): one line per shown slot (R1 first), then the last Display On that found nothing
/// ("R<n>: No waveform saved"); REF colour (palette 12 = the FPGA REF_COLOUR) on the panel colour as the cursor
/// readout. `first_row` = the top row of the first line (`left_stack`: below the cursor readout box and the FFT range text).
pub fn ref_info(f: &mut Frame, refs: &crate::refs::RefShown, first_row: i32) {
    ref_info_through(f, refs, first_row, crate::band_work::Direct);
}

/// `ref_info` with its texts formatted through `work`.
// Use: drawn only with a REF state.
#[inline(never)]
pub(crate) fn ref_info_through(
    f: &mut Frame,
    refs: &crate::refs::RefShown,
    first_row: i32,
    work: impl BandWork,
) {
    use core::fmt::Write;
    let mut line = 0;
    // A line's text is formatted only when the band holds one of its rows
    let mut put = |format: &mut dyn FnMut(&mut crate::text::Text24)| {
        let at = Point::new(REF_INFO_COL, first_row + REF_INFO_PITCH * line);
        line += 1;
        if !f.rows_hit(at.y, at.y + REF_INFO_PITCH - 1) {
            return;
        }
        let mut t = crate::text::Text24::new();
        work.format(|| format(&mut t));
        crate::draw::text_cell(f, t.as_str(), at.x, at.y, carbon::MAGENTA, carbon::SURFACE);
    };
    for slot in 0..scope_core::refwave::SLOTS {
        if let Some(info) = refs.info(slot) {
            put(&mut |t| {
                let _ = ref_info_line(t, slot, &info);
            });
        }
    }
    if let Some((slot, why)) = refs.missing() {
        put(&mut |t| {
            // Plain writes, no write!: core::fmt::write sits in slow flash.
            let _ = t.write_char('R');
            let _ = crate::text::write_dec(t, u64::from(slot) + 1, 1);
            let _ = t.write_str(": ");
            let _ = t.write_str(why.text());
        });
    }
}

/// `SCREEN` entry: the reference state in the look's own texts.
pub fn reference(f: &mut Frame) {
    let mut text = LiveText::new();
    draw(f, &reference_view(&mut text));
}

/// `REFERENCE_VIEW` with the five formatted texts (trigger delay, timebase, trigger level, sample rate, V/div scales)
/// written by the live formatters from the reference values (0 ps, "1.0ms", 0 uV, 250 kSa/s, 1 V): the look's own prefix
/// table and zero text (`main_chrome::CHROME_PREFIX`, `CHROME_ZERO`).
pub fn reference_view(t: &mut LiveText) -> MainView<'_> {
    *t = LiveText::new();
    let _ = look_eng4(&mut t.delay, 0, -12, "s");
    let _ = timebase_quantity(&mut t.timebase, "1.0ms");
    let _ = chrome_quantity(&mut t.level, 0, -6, "V", 3);
    let _ = chrome3(&mut t.rate, 250_000_000, -3, "Sa/s");
    for scale in &mut t.scale {
        let _ = chrome_quantity(scale, 1_000_000, -6, "V", 3);
    }
    let t: &LiveText = t;
    let [ch1, ch2] = REFERENCE_VIEW.ch;
    MainView {
        timebase: t.timebase.view(),
        trig_delay: t.delay.as_str(),
        trig_level: t.level.view(),
        sample_rate: t.rate.as_str(),
        ch: [
            ChannelView { scale: t.scale[0].view(), ..ch1 },
            ChannelView { scale: t.scale[1].view(), ..ch2 },
        ],
        ..REFERENCE_VIEW
    }
}

/// The HOR cell's tag of an acquisition mode.
pub fn acq_tag(mode: scope_core::setup::AcqMode) -> &'static str {
    use scope_core::setup::AcqMode;
    match mode {
        AcqMode::Sample => "Sa",
        AcqMode::Peak => "Pk",
        AcqMode::HiRes => "HR",
    }
}

/// One channel of the live main screen, in plain numbers.
#[derive(Clone, Copy, Debug)]
pub struct LiveChannel {
    pub on: bool,
    pub coupling: Coupling,
    /// Volts/div at the probe tip in uV (BNC V/div x the menu probe factor).
    pub vdiv_uv: u64,
    /// Current probe (menu PROBE in mV/A): the scale and the trigger level read in A.
    pub amp: bool,
    /// GND level in pixels above the trace-area centre (25 per division).
    pub pos_px: i32,
}

/// Power state for the status slot (fw: adc::Reading, refreshed every POWER_POLL_MS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerInput {
    /// Battery charge 0..=4 bars (`battery_bars_poll`: hysteresis, a failed reading keeps them for
    /// `BAR_HOLD_POLLS`
    /// polls); None = no reading (ADC error / none yet): dimmed.
    pub battery_bars: Option<u8>,
    /// PB0 low = external (USB/charger) power: USB plug + charging bolt.
    /// HYPOTHESIS: PB0 = charger STAT or nPG, so the bolt does not mean 'not full';
    /// PB0 read on a full battery proves it.
    pub external: bool,
    /// 8.x-LOWBAT: the low-battery power-off is pending (note before the power drops).
    pub low_battery_off: bool,
}

/// What the top bar's power symbol shows (the `MainView` power fields; the DMM / GEN pages carry it in their views).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerShown {
    /// External power from the PB0 pin: USB plug + charging bolt (assumption: see `PowerInput::external`).
    pub external: bool,
    /// Battery charge 0..=4 bars; None = no reading of the cell (the symbol is dimmed).
    pub battery_bars: Option<u8>,
    /// The battery body is filled red; has priority over `low_battery_warn`.
    pub low_battery_off: bool,
    /// A red '!' in the battery icon at 0 bars: below the lowest bar level `BAR_MV[0]` (3500 mV),
    /// and from 0 bars up to
    /// `BAR_MV[0] + BAR_ADD_MV` (3550 mV, the first bar's hysteresis; measurements may be affected).
    pub low_battery_warn: bool,
}

impl PowerShown {
    /// The symbol of the power state `p` (USB plug and bolt from the external-power pin, bars from the cell voltage).
    pub fn of(p: PowerInput) -> Self {
        PowerShown {
            external: p.external,
            battery_bars: p.battery_bars,
            low_battery_off: p.low_battery_off,
            low_battery_warn: !p.external && p.battery_bars == Some(0),
        }
    }
}

/// Battery-bar thresholds in mV (Li-ion under load): a bar is shown from its threshold, 0 bars =
/// below the first,
/// near the 3.4 V flash / save minimum. On external power the reading is the charger-held cell
/// (measured: ~4.3 V on
/// USB; TODO(8.1-PSEL): check with a meter), so the bars show full while plugged in.
const BAR_MV: [u32; 4] = [3500, 3700, 3850, 4000];
/// A bar that is not shown yet is added only this far above its threshold (hysteresis: a reading at
/// the edge does not flicker).
const BAR_ADD_MV: u32 = 50;
/// A failed reading keeps the last bars for this many polls (6 s at `POWER_POLL_MS`), then the
/// symbol is dimmed.
pub const BAR_HOLD_POLLS: u8 = 3;

/// Battery bars 0..=4 from the cell voltage `mv` and the bars shown before (`prev`): a shown bar
/// stays down to its
/// threshold (3.50 / 3.70 / 3.85 / 4.00 V), a new bar is added at threshold + 50 mV; no `prev`: the
/// plain thresholds.
pub fn battery_bars_next(prev: Option<u8>, mv: u32) -> u8 {
    let shown = prev.map(usize::from);
    let plain = BAR_MV
        .iter()
        .enumerate()
        .filter(|&(i, &t)| mv >= t + shown.map_or(0, |p| if i < p { 0 } else { BAR_ADD_MV }));
    plain.count() as u8
}

/// One battery poll: the bars to show from the reading `mv` (None = it failed) and the bars shown
/// now (`prev`).
/// `misses` counts the failed readings in a row.
pub fn battery_bars_poll(prev: Option<u8>, misses: &mut u8, mv: Option<u32>) -> Option<u8> {
    let Some(mv) = mv else {
        *misses = misses.saturating_add(1);
        return if *misses <= BAR_HOLD_POLLS { prev } else { None };
    };
    *misses = 0;
    Some(battery_bars_next(prev, mv))
}

/// The record and its displayed window in samples; the trigger sits at half the record
/// (`fpgamap::acq` pre / post lengths).
#[derive(Clone, Copy, Debug)]
pub struct RecordWindow {
    /// The record length.
    pub samples: u32,
    /// The first shown sample.
    pub first: i32,
    /// The number of shown samples.
    pub shown: u32,
}

/// The live main-screen state that the app derives from its acquisition setup and menu (fw fills it).
#[derive(Clone, Copy, Debug)]
pub struct LiveInput {
    /// The Acquisition mode in effect (Setup.mode; the HOR cell's tag).
    pub acq_mode: scope_core::setup::AcqMode,
    /// The acquisition low-pass is on (Setup.lp != 0; the HOR cell's " LP" after the tag).
    pub acq_lp: bool,
    /// Acquisition ETS state (`MainView::ets`).
    pub ets: scope_core::hold::EtsState,
    /// The acquisition is started and not held by RUN/STOP (run marker).
    pub running: bool,
    /// The top-bar state (mode label and pill): `Status::of` of the sweep, the trigger and RUN/STOP.
    pub status: Status,
    /// Roll (scan) mode (fpgamap Acq::roll): the trigger position marker is not shown.
    pub roll: bool,
    /// Timebase label, e.g. "1.0ms" (scope_core::acq::TB_LABEL).
    pub tb_label: &'static str,
    pub ch: [LiveChannel; 2],
    /// Sample rate per channel in mSa/s.
    pub rate_milli_sps: u64,
    /// 0 = CH1, 1 = CH2.
    pub trig_source: ChannelId,
    pub rising: bool,
    /// Trigger level in pixels above its reference: DC = the source channel's GND marker, AC = the source's running mean.
    pub trig_level_px: i32,
    /// Trigger menu Coupling = AC (the trigger label shows the trigger coupling, not the channel's).
    pub trig_ac: bool,
    /// Source channel's running mean in pixels above the centre (FPGA TRIG_MEAN, 1 code = 1 px): the AC level reference
    /// (the FPGA threshold is mean + level).
    pub trig_mean_px: i32,
    /// What the arrows act on (the stored focus): CH1/CH2 = that channel's box, HOR = `M:` + `T:`,
    /// TRIG = trigger box + `T:`, FFT = the CH2 box (the FFT scale box), CURSOR = none of these (the cursor readout box
    /// is ui::cursor's).
    pub focus: scope_core::focus::Focus,
    /// Horizontal position: trigger time right of the screen centre in ps (negative = left).
    pub h_pos_ps: i64,
    /// Timebase in ps per division.
    pub tb_ps: u64,
    pub record: RecordWindow,
    pub power: PowerInput,
}

/// Text storage of a live view (the view borrows it).
pub struct LiveText {
    timebase: QuantityBuf,
    scale: [QuantityBuf; 2],
    rate: crate::text::Text24,
    trig_label: crate::text::Text24,
    level: QuantityBuf,
    delay: crate::text::Text24,
    record: crate::text::Text24,
}

impl LiveText {
    pub const fn new() -> LiveText {
        use crate::text::Text24;
        LiveText {
            timebase: QuantityBuf::new(),
            scale: [QuantityBuf::new(), QuantityBuf::new()],
            rate: Text24::new(),
            trig_label: Text24::new(),
            level: QuantityBuf::new(),
            delay: Text24::new(),
            record: Text24::new(),
        }
    }
}

impl Default for LiveText {
    fn default() -> Self {
        LiveText::new()
    }
}

/// The chrome unit letter of a channel: A for a current probe, else V.
fn amp_unit(amp: bool) -> &'static str {
    if amp { "A" } else { "V" }
}

/// The Math scale text ("10.0kV^2"): V for Add / Sub, V^2 for Mul, A / A^2 with two current-probe channels (`amp`), through `chrome3`.
/// The SI prefix scales the whole squared unit (instrument convention): "10.0kV^2" = 10 k(V^2) = 1e4 V^2, not (kV)^2.
pub fn math_scale_text(
    w: &mut crate::text::Text24,
    u: scope_core::chan_math::Unit,
    amp: bool,
) -> core::fmt::Result {
    let (v, exp, unit) = match u {
        scope_core::chan_math::Unit::Uv(v) => (v as i64, -6, amp_unit(amp)),
        scope_core::chan_math::Unit::Uv2(v) => {
            // up to 1e20 uV^2 (10 V/div x 1000 on both channels): past i64 the value counts in mV^2 (3 digits shown, the cut digits are below them)
            let unit = if amp { "A^2" } else { "V^2" };
            match i64::try_from(v) {
                Ok(v) => (v, -12, unit),
                Err(_) => ((v / 1000).min(i64::MAX as u128) as i64, -9, unit),
            }
        }
    };
    chrome3(w, v, exp, unit)
}

/// Record length text: a multiple of 1024 in binary K ("64K" = 65536 samples, the Length menu and :ACQuire:DEPMem names),
/// else whole thousands truncated ("8K" = 8000 samples), below 1000 the count (65536 showed "65K").
/// The 8192 samples of `Depth::S8K` (console `SHADOW DEPTH`) are written in full: "8K" is the
/// 8000 of the menu. Also DEPMEM of the SCPI header (app::scpi_tree).
pub fn record_len<W: core::fmt::Write>(w: &mut W, len: u32) -> core::fmt::Result {
    // Plain writes, no write!: core::fmt::write sits in slow flash and this runs in screen::draw.
    if len == scope_core::acq::Depth::S8K.samples() {
        crate::text::write_dec(w, u64::from(len), 1)
    } else if len >= 1024 && len % 1024 == 0 {
        crate::text::write_dec(w, u64::from(len / 1024), 1)?;
        w.write_char('K')
    } else if len >= 1000 {
        crate::text::write_dec(w, u64::from(len / 1000), 1)?;
        w.write_char('K')
    } else {
        crate::text::write_dec(w, u64::from(len), 1)
    }
}

/// Column of record sample `x` on the trigger-position bar's memory line
/// (`main_chrome::MEMORY_LINE` = the whole record).
fn bar_col(x: i64, len: u32) -> i32 {
    let (c0, c1) = crate::main_chrome::MEMORY_LINE;
    let len = i64::from(len.max(1));
    (i64::from(c0) + (i64::from(c1 - c0) * x.clamp(0, len) + len / 2) / len) as i32
}

/// Screen row of a GND/level marker `px` pixels above the trace-area centre, kept inside the trace
/// area by `half` marker rows (`main_chrome::ZERO_MARKER_HALF` / `LEVEL_MARKER_HALF`; the whole
/// marker stays in rows ROW_MIN..=ROW_MAX at either clamp end).
fn marker_row(px: i32, half: i32) -> i32 {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    ((ROW_MIN + ROW_MAX) / 2 - px).clamp(ROW_MIN + half, ROW_MAX - half)
}

/// The bands of the level marker (tab and text, rows `half` around its row) for a marker `px`
/// pixels above the trace-area centre: what a moved marker dirties.
pub(crate) fn level_marker_bands(px: i32) -> crate::BandMask {
    let half = crate::main_chrome::LEVEL_MARKER_HALF;
    let row = marker_row(px, half);
    crate::band_mask(row - half, row + half)
}

/// Screen column of the trigger time, not clamped: `cursor::TRIG_COL` = T:0, `PX_PER_DIV` columns per division, rounded half
/// away from zero (saturating at the i64 range). The time cursors count from it (`cursor::Scale::trig_col`).
/// No 128-bit arithmetic: round(|h| * px / tb) = q * px + (r * px + tb / 2) / tb
/// with h = q * tb + r, the second term by `PX_PER_DIV` additions of r (each below tb) so nothing overflows u64.
pub fn trig_col(h_pos_ps: i64, tb_ps: u64) -> i64 {
    let px = crate::cursor::PX_PER_DIV as u64;
    let tb = tb_ps.max(1);
    let h = h_pos_ps.unsigned_abs();
    let (whole, r) = (h / tb, h % tb);
    let (mut rem, mut rounded) = (tb / 2, 0u64);
    for _ in 0..px {
        let (sum, carry) = rem.overflowing_add(r);
        if carry || sum >= tb {
            rem = sum.wrapping_sub(tb);
            rounded += 1;
        } else {
            rem = sum;
        }
    }
    let h_px = whole.saturating_mul(px).saturating_add(rounded).min(i64::MAX as u64) as i64;
    i64::from(crate::cursor::TRIG_COL).saturating_add(if h_pos_ps < 0 { -h_px } else { h_px })
}

/// Column of the trigger-time marker: `trig_col` kept on screen (clamped like `marker_row`).
pub fn trig_time_col(h_pos_ps: i64, tb_ps: u64) -> i32 {
    trig_col(h_pos_ps, tb_ps)
        .clamp(i64::from(crate::cursor::COL_MIN + 4), i64::from(crate::cursor::COL_MAX - 4))
        as i32
}

/// Rows the top bar texts (M: box, trigger delay) can reach, and the bottom bar texts (scales, rate, trigger label and
/// level): the bar boxes of `top_bar` / `bottom_bar`.
pub const TOP_BAR_TEXT_ROWS: (i32, i32) = (2, 17);
pub const BOTTOM_BAR_TEXT_ROWS: (i32, i32) = (223, 238);

/// Which text groups of the main screen `live` formats (the timebase and the sample rate change group with the look:
/// `main_chrome::TIMEBASE_IN_TOP` / `RATE_IN_TOP`). A band that reaches no row of a group needs none of its texts
/// (of the statsband2 review: 30 bands per sweep each formatted all of them); the others stay empty strings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TextBlocks {
    pub top_bar: bool,
    pub bottom_bar: bool,
}

impl TextBlocks {
    pub const ALL: TextBlocks = TextBlocks { top_bar: true, bottom_bar: true };

    /// The groups with a text row in the band `f` holds.
    pub fn in_band(f: &Frame) -> TextBlocks {
        TextBlocks {
            top_bar: f.rows_hit(TOP_BAR_TEXT_ROWS.0, TOP_BAR_TEXT_ROWS.1),
            bottom_bar: f.rows_hit(BOTTOM_BAR_TEXT_ROWS.0, BOTTOM_BAR_TEXT_ROWS.1),
        }
    }
}

/// `live_through` with every text formatted as it is.
pub fn live<'a>(inp: &LiveInput, t: &'a mut LiveText, blocks: TextBlocks) -> MainView<'a> {
    live_through(inp, t, blocks, crate::band_work::Direct)
}

/// The live main view of `inp`, texts formatted into `t`; every field is set here.
pub(crate) fn live_through<'a>(
    inp: &LiveInput,
    t: &'a mut LiveText,
    blocks: TextBlocks,
    work: impl BandWork,
) -> MainView<'a> {
    use core::fmt::Write;
    *t = LiveText::new();
    let src = inp.trig_source.index();
    // the timebase and the sample rate sit in the top or the bottom group depending on the look (main_chrome consts)
    let in_group = |top: bool| if top { blocks.top_bar } else { blocks.bottom_bar };
    if in_group(crate::main_chrome::TIMEBASE_IN_TOP) {
        let _ = work.format(|| timebase_quantity(&mut t.timebase, inp.tb_label));
    }
    if in_group(crate::main_chrome::RATE_IN_TOP) {
        let _ = work.format(|| chrome3(&mut t.rate, inp.rate_milli_sps as i64, -3, "Sa/s"));
    }
    if blocks.top_bar {
        let _ = work.format(|| look_eng4(&mut t.delay, inp.h_pos_ps, -12, "s"));
        let _ = work.format(|| record_len(&mut t.record, inp.record.samples));
    }
    if blocks.bottom_bar {
        for c in 0..2 {
            let _ = work.format(|| {
                chrome_quantity(
                    &mut t.scale[c],
                    inp.ch[c].vdiv_uv as i64,
                    -6,
                    amp_unit(inp.ch[c].amp),
                    3,
                )
            });
        }
        let coupling = if inp.trig_ac { "AC" } else { "DC" };
        let _ = t
            .trig_label
            .write_str("CH")
            .and_then(|()| t.trig_label.write_char(['1', '2'][src]))
            .and_then(|()| t.trig_label.write_char(':'))
            .and_then(|()| t.trig_label.write_str(coupling));
        let level_uv = i64::from(inp.trig_level_px) * inp.ch[src].vdiv_uv as i64
            / i64::from(crate::cursor::PX_PER_DIV);
        let _ = work
            .format(|| chrome_quantity(&mut t.level, level_uv, -6, amp_unit(inp.ch[src].amp), 3));
    }
    let trig_time_col = trig_time_col(inp.h_pos_ps, inp.tb_ps);
    let RecordWindow { samples: len, first, shown: span } = inp.record;
    let t: &'a LiveText = t;
    let channel = |c: usize, scale: Quantity<'a>| ChannelView {
        on: inp.ch[c].on,
        tag: TAG_DIGIT[c.min(1)],
        scale,
        coupling: inp.ch[c].coupling,
        zero_row: marker_row(inp.ch[c].pos_px, crate::main_chrome::ZERO_MARKER_HALF),
    };
    let status = inp.status;
    MainView {
        // Auto -> trigger wait != 0 ? Trig : Auto; Normal -> trigger wait != 0 ? Trig : Ready;
        // Single (armed) -> Ready; stopped -> Stop.
        mode: match status {
            Status::Stop => "Stop",
            Status::Ready => "Ready",
            Status::Trig => "Trig",
            Status::Scan => "Scan",
            Status::Auto => "Auto",
        },
        pill: match status {
            Status::Trig | Status::Scan => Pill::Trig,
            Status::Auto | Status::Ready => Pill::Wait,
            Status::Stop => Pill::Stop,
        },
        acq_tag: acq_tag(inp.acq_mode),
        acq_lp: inp.acq_lp,
        ets: inp.ets,
        record_len: t.record.as_str(),
        running: inp.running,
        timebase: t.timebase.view(),
        ch: [channel(0, t.scale[0].view()), channel(1, t.scale[1].view())],
        sample_rate: t.rate.as_str(),
        trig_source: inp.trig_source,
        trig_label: t.trig_label.as_str(),
        rising: inp.rising,
        trig_level: t.level.view(),
        trig_coupling: if inp.trig_ac { Coupling::Ac } else { Coupling::Dc },
        trig_level_row: marker_row(
            if inp.trig_ac { inp.trig_mean_px } else { inp.ch[src].pos_px } + inp.trig_level_px,
            crate::main_chrome::LEVEL_MARKER_HALF,
        ),
        focus: inp.focus,
        trig_delay: t.delay.as_str(),
        trig_time_col,
        window: (bar_col(i64::from(first), len), bar_col(i64::from(first) + i64::from(span), len)),
        trig_col_bar: bar_col(i64::from(len) / 2, len),
        trig_pos_shown: !inp.roll,
        menu_open: false,
        power: PowerShown::of(inp.power),
    }
}

/// The '!' in the battery icon below the 3.5 V level (`BAR_MV[0]`), and its priority
/// below the power-off note.
#[cfg(test)]
mod low_battery_warn_tests {
    extern crate std;
    use super::*;
    use crate::tests::image;
    use crate::{HEIGHT, WIDTH};
    use std::vec::Vec;

    /// Battery body interior: inside the white outline and the bars' margin (cols 297..=312, rows 6..=13).
    const BODY: Area = Area { x0: 297, x1: 312, y0: 6, y1: 13 };

    fn live_through(text: &mut LiveText, power: PowerInput) -> MainView<'_> {
        let ch = LiveChannel {
            on: true,
            coupling: Coupling::Dc,
            vdiv_uv: 1_000_000,
            amp: false,
            pos_px: 0,
        };
        let inp = LiveInput {
            acq_mode: scope_core::setup::AcqMode::Sample,
            acq_lp: false,
            ets: scope_core::hold::EtsState::Off,
            running: true,
            status: Status::Auto,
            roll: false,
            tb_label: "1.0ms",
            ch: [ch, ch],
            rate_milli_sps: 250_000_000,
            trig_source: ChannelId::Ch1,
            rising: true,
            trig_level_px: 0,
            trig_ac: false,
            trig_mean_px: 0,
            focus: scope_core::focus::Focus::Channel(scope_core::channel::ChannelId::Ch1),
            h_pos_ps: 0,
            tb_ps: 1_000_000_000,
            record: crate::main_screen::RecordWindow { samples: 4000, first: 499, shown: 3000 },
            power,
        };
        live(&inp, text, TextBlocks::ALL)
    }

    /// The shown power state of a cell voltage (first reading: the plain thresholds).
    fn on_battery(mv: Option<u32>) -> PowerInput {
        let bars = mv.map(|mv| battery_bars_next(None, mv));
        PowerInput { battery_bars: bars, external: false, low_battery_off: false }
    }

    /// Pixels of the battery body interior that are red.
    fn red_in_body(v: &MainView) -> Vec<(i32, i32)> {
        let img = image(|b| draw(b, v));
        let mut red = Vec::new();
        for y in BODY.y0..=BODY.y1 {
            for x in BODY.x0..=BODY.x1 {
                if img.get(x as usize, y as usize) == carbon::RED {
                    red.push((x, y));
                }
            }
        }
        red
    }

    /// Every pixel that differs between two renders of the main screen.
    fn differing_pixels(a: &MainView, b: &MainView) -> Vec<(usize, usize)> {
        let (ia, ib) = (image(|f| draw(f, a)), image(|f| draw(f, b)));
        let mut diff = Vec::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if ia.get(x, y) != ib.get(x, y) {
                    diff.push((x, y));
                }
            }
        }
        diff
    }

    #[test]
    fn warning_shows_below_the_level_on_battery_only() {
        let mut text = LiveText::new();
        for (power, warn) in [
            (on_battery(Some(BAR_MV[0] - 1)), true),
            (on_battery(Some(3499)), true),
            (on_battery(Some(3500)), false),
            (on_battery(Some(3800)), false),
            (PowerInput { external: true, ..on_battery(Some(3499)) }, false),
            (on_battery(None), false),
        ] {
            let v = live_through(&mut text, power);
            assert_eq!(v.power.low_battery_warn, warn, "{power:?}");
            // the rendered body carries the red '!' exactly when the warning shows (the single red bar of the 3.50 V
            // reading sits left of the mark's columns)
            let red_mark: Vec<(i32, i32)> =
                red_in_body(&v).into_iter().filter(|&(x, _)| x >= 304).collect();
            assert_eq!(
                !red_mark.is_empty(),
                warn,
                "{power:?}: red pixels right of the first bar {red_mark:?}"
            );
        }
    }

    /// Without a reading the symbol is not the one of an empty battery, also on external power,
    /// where
    /// no warning mark tells them apart.
    #[test]
    fn no_battery_reading_is_not_shown_as_an_empty_battery() {
        for external in [false, true] {
            let symbol = |battery_mv| {
                let mut text = LiveText::new();
                let power = PowerInput { external, ..on_battery(battery_mv) };
                let v = live_through(&mut text, power);
                crate::tests::image(|f| draw(f, &v))
            };
            let (none, empty) = (symbol(None), symbol(Some(3400)));
            let body = (296, 9); // left side of the battery body
            assert_ne!(none.get(body.0, body.1), empty.get(body.0, body.1), "external {external}");
        }
    }

    #[test]
    fn warning_mark_is_a_red_exclamation_inside_the_body() {
        let mut text = LiveText::new();
        let v = live_through(&mut text, on_battery(Some(3499)));
        assert_eq!(v.power.battery_bars, Some(0));
        let quiet = MainView { power: PowerShown { low_battery_warn: false, ..v.power }, ..v };
        // a 2 px wide stroke (rows 7..=10), a gap row 11 and a dot (row 12)
        let mark: Vec<(usize, usize)> =
            [7, 8, 9, 10, 12].iter().flat_map(|&y| [(304, y), (305, y)]).collect();
        assert_eq!(differing_pixels(&v, &quiet), mark);
        assert_eq!(
            red_in_body(&v),
            mark.iter().map(|&(x, y)| (x as i32, y as i32)).collect::<Vec<_>>()
        );
        let img = image(|f| draw(f, &v));
        assert_ne!(img.get(304, 11), carbon::RED);
    }

    #[test]
    fn low_battery_off_keeps_priority_and_stays_filled_red() {
        let mut text = LiveText::new();
        let off_power = PowerInput { low_battery_off: true, ..on_battery(Some(3300)) };
        let off = live_through(&mut text, off_power);
        assert!(
            off.power.low_battery_off && off.power.low_battery_warn,
            "both apply at 3300 mV on battery"
        );
        let whole_body: Vec<(i32, i32)> =
            (BODY.y0..=BODY.y1).flat_map(|y| (BODY.x0..=BODY.x1).map(move |x| (x, y))).collect();
        assert_eq!(red_in_body(&off), whole_body, "the power-off note fills the whole body red");
        // with the warning off, the render is the same: the note wins, the '!' adds nothing
        let note_only =
            MainView { power: PowerShown { low_battery_warn: false, ..off.power }, ..off };
        assert_eq!(differing_pixels(&off, &note_only), Vec::<(usize, usize)>::new());
        // the warning alone (no note) is a different, smaller picture
        let warn_only =
            MainView { power: PowerShown { low_battery_off: false, ..off.power }, ..off };
        assert_ne!(red_in_body(&warn_only), whole_body);
    }

    #[test]
    fn warning_mark_never_overlaps_a_bar() {
        // the '!' only shows where no bar is drawn (0 bars), and the fw top-bar redraw key (bars,
        // external, note)
        // changes exactly when the warning does; below the first threshold no bar is shown,
        // whatever was shown before
        let mut seen = [false; 5];
        for mv in 0..=5000 {
            for prev in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                let bars = battery_bars_next(prev, mv);
                if mv < BAR_MV[0] {
                    assert_eq!(bars, 0, "{mv} mV, shown {prev:?}");
                }
                assert_eq!(
                    PowerShown::of(PowerInput { battery_bars: Some(bars), ..on_battery(None) })
                        .low_battery_warn,
                    bars == 0
                );
                seen[usize::from(bars)] = true;
            }
        }
        // Pixels: every bar count the sweep reaches is drawn; the '!' (the red 2 px stroke and
        // dot) is in the picture of 0 bars only, never in one with a bar.
        assert_eq!(seen, [true; 5], "the sweep reaches every bar count");
        let mark: Vec<(i32, i32)> =
            [7, 8, 9, 10, 12].iter().flat_map(|&y| [(304, y), (305, y)]).collect();
        for bars in 0..=4u8 {
            let mut text = LiveText::new();
            let power = PowerInput { battery_bars: Some(bars), ..on_battery(None) };
            let v = live_through(&mut text, power);
            assert_eq!(v.power.low_battery_warn, bars == 0);
            let red = red_in_body(&v);
            let on_mark: Vec<_> = red.iter().filter(|p| mark.contains(p)).copied().collect();
            if bars == 0 {
                assert_eq!(red, mark, "0 bars: the mark and nothing else is red");
            } else {
                // a bar may be red (the first one), but none of its pixels is a mark pixel and the
                // mark is not drawn
                assert!(on_mark.is_empty(), "{bars} bars: red on the mark's pixels {on_mark:?}");
                let forced =
                    MainView { power: PowerShown { low_battery_warn: true, ..v.power }, ..v };
                let covered = differing_pixels(&v, &forced);
                assert!(
                    !covered.is_empty(),
                    "{bars} bars: a forced mark would paint over the bars"
                );
            }
        }
        // the hysteresis: from 0 bars a bar comes at BAR_MV[0] + BAR_ADD_MV, so the mark stays up
        // to there
        assert_eq!(battery_bars_next(Some(0), BAR_MV[0] + BAR_ADD_MV - 1), 0);
        assert_eq!(battery_bars_next(Some(0), BAR_MV[0] + BAR_ADD_MV), 1);
        assert_eq!(
            battery_bars_next(Some(1), BAR_MV[0]),
            1,
            "a shown bar stays down to its threshold"
        );
    }
}

/// Acquisition state as the status bar shows it (model type, scope_core::instrument).
pub use scope_core::instrument::Status;

/// Statsband2 `trig_time_col` and the live texts equal the 128-bit versions before the review (the `eng` strings: numfmt_tests goldens).
#[cfg(test)]
mod eng_tests {
    use super::*;
    extern crate std;

    /// The old marker column computation, i128 (as `live` had it inline).
    fn old_trig_time_col(h_pos_ps: i64, tb_ps: u64) -> i32 {
        let tb = i128::from(tb_ps.max(1));
        let h = i128::from(h_pos_ps) * i128::from(crate::cursor::PX_PER_DIV);
        let h_px = if h >= 0 { (h + tb / 2) / tb } else { -((-h + tb / 2) / tb) };
        (crate::cursor::TRIG_COL + h_px.clamp(-1000, 1000) as i32)
            .clamp(crate::cursor::COL_MIN + 4, crate::cursor::COL_MAX - 4)
    }

    #[test]
    fn trig_time_col_equals_the_i128_version() {
        let tbs = [
            0u64,
            1,
            2,
            3,
            7,
            1000,
            2_000_000,
            500_000_000,
            1_000_000_000_000_000,
            u64::MAX / 25,
            u64::MAX / 2,
            u64::MAX,
        ];
        let mut hs = crate::cursor::tests::edge_values();
        hs.extend([123_456_789, -123_456_789, 12_500_000, -12_500_000, 1_000_000_000_000]);
        for &tb in &tbs {
            for &h in &hs {
                assert_eq!(trig_time_col(h, tb), old_trig_time_col(h, tb), "h {h} tb {tb}");
            }
            // half-pixel rounding ties either side: h = k * tb / 50 +- 1
            for k in -60i64..=60 {
                let h = (i128::from(k) * i128::from(tb.max(1)) / 50) as i64;
                for dh in [-1, 0, 1] {
                    assert_eq!(
                        trig_time_col(h.saturating_add(dh), tb),
                        old_trig_time_col(h.saturating_add(dh), tb),
                        "h {h}+{dh} tb {tb}"
                    );
                }
            }
        }
    }
}

/// The reference shot's formatted texts follow the look.
#[cfg(test)]
mod reference_view_tests {
    use super::*;

    #[test]
    fn reference_texts_follow_the_look() {
        let mut text = LiveText::new();
        let v = reference_view(&mut text);
        let texts = (v.trig_delay, v.sample_rate);
        let quantities =
            [v.trig_level, v.ch[0].scale, v.ch[1].scale, v.timebase].map(|q| (q.number, q.unit));
        let mut tb = crate::text::Text24::new();
        timebase_text(&mut tb, "500us").unwrap();
        // No gap, micro = U+03BC (the reference timebase "1.0ms" holds no micro)
        assert_eq!(texts, ("0.000s", "250kSa/s"));
        assert_eq!(quantities, [("0.00", "V"), ("1.00", "V"), ("1.00", "V"), ("1.0", "ms")]);
        assert_eq!(tb.as_str(), "500μs");
    }
}

#[cfg(test)]
mod record_len_tests {
    extern crate std;
    fn t(len: u32) -> std::string::String {
        let mut s = std::string::String::new();
        super::record_len(&mut s, len).unwrap();
        s
    }

    #[test]
    fn binary_depths_match_the_length_menu() {
        // Depth label: the screen once showed "65k" next to 250MSa/s at 64K
        assert_eq!(t(4096), "4K");
        // the 8192 of the console depth is not the menu's "8K" (8000)
        assert_eq!(t(8192), "8192");
        assert_eq!(t(32768), "32K");
        assert_eq!(t(65536), "64K");
        assert_eq!(t(8000), "8K");
        assert_eq!(t(600), "600");
    }
}
