//! The scope main screen overlay to the stock geometry of ../docs/28-stock-screen-layout: top bar
//! (mode, run marker, timebase, trigger-position bar, trigger delay, status icons), bottom bar (CH1, CH2, sample
//! rate, trigger), the trace-area side strips with the level markers, and the trigger-time marker. The graticule,
//! grid and traces are FPGA layers under the colour key (cols 10..=311, rows 19..=220).
//!
//! Text goes through `draw::text`: FACE_S on the fresh look, the ASCII FONT_6X12 on the stock look (6X10 has
//! plus-shaped "." and ":"). Stock shows "us" for micro;
//! deg/Ohm glyphs come with the screens that need them. Values arrive preformatted.

use crate::draw::{Area, KEY_AREA};
use crate::{stock, Code, Frame};
use embedded_graphics::prelude::*;
use fpgamap::focus::Focus;

/// Where text and icons of our own design go (our glyphs differ from stock): the host compare vs a stock shot skips
/// these and requires ink inside each; every other pixel outside `KEY_AREA` must equal the stock colour.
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
pub use fpgamap::fe::Coupling;

#[derive(Clone, Copy, Debug)]
pub struct ChannelView<'a> {
    pub on: bool,
    /// The status box tag: "1" / "2", "M" = the Math trace owns lane 1 (the box then shows the math scale).
    pub tag: &'a str,
    /// Volts/div text, e.g. "1.00 V".
    pub scale: &'a str,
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
    /// The state pill colour of the fresh look: running and triggered, waiting, stopped.
    pub pill: Pill,
    /// Acquisition mode tag of the fresh HOR cell: "Sa" / "Pk" / "HR", with one trailing space while the low-pass is on (`acq_tag`, `acq_tag_lp`, Setup.mode in effect).
    pub acq_tag: &'a str,
    /// Acquisition ETS state (hold_ets.rs): Off = no tag; else the HOR cell shows "ETS" in place of `acq_tag`, dim
    /// while the bins fill, solid when locked, "ETS?" after a timeout (F5-ETS review D6).
    pub ets: fpgamap::hold::EtsState,
    /// Record length text of the fresh top strip, e.g. "8K".
    pub record_len: &'a str,
    pub running: bool,
    /// e.g. "1.0ms" (the stock look draws its "M:" prefix itself).
    pub timebase: &'a str,
    /// e.g. "0.000ps" (the stock look draws its "T:" prefix itself).
    pub trig_delay: &'a str,
    /// Trigger-position bar: displayed window [start, end] columns and the trigger column (centre of its marker).
    pub window: (i32, i32),
    pub trig_col_bar: i32,
    /// The top bar's power symbol (USB plug, battery bars, bolt, low-battery marks).
    pub power: PowerShown,
    pub ch: [ChannelView<'a>; 2],
    /// The knob focus: the selected channel box (`selected`); HOR (design.md 3.1.1): the `M:` and `T:` boxes, TRIG: the
    /// trigger box and the `T:` box are drawn as the selected box (light grey, black text).
    pub focus: Focus,
    /// e.g. "250KSa/s" or "250kSa/s" (`chrome3`, per look).
    pub sample_rate: &'a str,
    /// Trigger source 0 = CH1, 1 = CH2.
    pub trig_source: usize,
    /// e.g. "CH1:DC".
    pub trig_label: &'a str,
    pub rising: bool,
    /// e.g. "0.00pV".
    pub trig_level: &'a str,
    /// Trigger coupling (menu Trigger > Coupling; the fresh trigger cell's icon).
    pub trig_coupling: Coupling,
    /// Screen row of the trigger level (centre row of its right marker).
    pub trig_level_row: i32,
    /// Screen column of the trigger time (centre column of its top marker; 160 = T:0).
    pub trig_time_col: i32,
    /// Trigger position markers (time pentagon, top-bar record triangle) drawn; false in roll (roll review an
    /// untriggered roll record has no trigger position).
    pub trig_pos_shown: bool,
    /// A menu is open (the fresh look then draws its status cells above the menu tray, `menu_cells`, and
    /// leaves row 221 to the tray; the stock look ignores it). `live` sets false, `screen::draw` the menu's state.
    pub menu_open: bool,
}

impl MainView<'_> {
    /// The channel the vertical controls act on (light box; FFT = its CH2 source); None = neither.
    pub fn selected(&self) -> Option<usize> {
        match self.focus {
            Focus::Channel(c) => Some(c.min(1)),
            Focus::Fft => Some(1),
            Focus::Horizontal | Focus::Trigger | Focus::Cursor => None,
        }
    }
}

/// The state of the stock reference shot (an LCD read-back of the stock firmware, ../docs/28): Auto, M:1.0ms, CH1 + CH2
/// 1.00 V DC at +2 / -2 div, 250 kSa/s, CH1 DC rising edge at 0 V.
pub const STOCK_REFERENCE: MainView<'static> = MainView {
    mode: "Auto",
    pill: Pill::Wait,
    acq_tag: "Sa",
    ets: fpgamap::hold::EtsState::Off,
    record_len: "",
    running: true,
    timebase: "1.0ms",
    trig_delay: "0.000ps",
    window: (122, 198),
    trig_col_bar: 160,
    power: PowerShown { external: true, battery_bars: 4, low_battery_off: false, low_battery_warn: false },
    ch: [
        ChannelView { on: true, tag: "1", scale: "1.00 V", coupling: Coupling::Dc, zero_row: 69 },
        ChannelView { on: true, tag: "2", scale: "1.00 V", coupling: Coupling::Dc, zero_row: 169 },
    ],
    focus: Focus::Channel(0),
    sample_rate: "250KSa/s",
    trig_source: 0,
    trig_label: "CH1:DC",
    rising: true,
    trig_level: "0.00pV",
    trig_coupling: Coupling::Dc,
    trig_level_row: 69,
    trig_time_col: 160,
    trig_pos_shown: true,
    menu_open: false,
};

const TAG_DIGIT: [&str; 2] = ["1", "2"];
/// The CH2 box tag while the Math trace owns span lane 1.
pub const MATH_TAG: &str = "M";

pub(crate) fn px(f: &mut Frame, x: i32, y: i32, c: Code) {
    if x >= 0 && y >= 0 {
        f.set(x as usize, y as usize, c);
    }
}

// The chrome drawing (boxes, icons, markers, `draw`) is the look module `crate::main_chrome`.
pub use crate::main_chrome::{draw, menu_cells, LEVEL_MARKER_COLS, MENU_CELLS, POWER_ICONS, STATE_PILL};

/// First row of the REF info lines (top of the cell, Baseline::Top): inside the plot below the top bar (rows 0..=18)
/// and the frame row 19 + its 2-pixel ticks, as the cursor readout (cursor.rs ROW_MIN + 2).
pub const REF_INFO_ROW: i32 = KEY_AREA.y0 + 3;
/// Left column of the REF info lines (cursor readout column, cursor.rs COL_MIN + 2).
pub const REF_INFO_COL: i32 = KEY_AREA.x0 + 3;
/// Line pitch of the info lines (the 12-row text cell of `draw::text`, both looks).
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
    (0..fpgamap::refwave::SLOTS).filter(|&s| refs.info(s).is_some()).count() + refs.missing().is_some() as usize
}

/// The REF info line of shown slot `slot` (8.x-REF): "R<n> CH<s> <V/div at the probe tip> <time/div>", e.g.
/// stock "R1 CH1 1.00 V 500us", fresh "R1 CH1 1.00V 500μs" (the look's chrome V/div format `chrome3` and time/div
/// text `timebase_text`, as the bottom and top bars).
pub fn ref_info_line<W: core::fmt::Write>(w: &mut W, slot: usize, info: &fpgamap::refwave::Info) -> core::fmt::Result {
    let range = (info.range as usize).min(fpgamap::fe::VDIV_UV.len() - 1);
    let opt = (info.probe as usize).min(fpgamap::user::PROBE_FACTOR.len() - 1);
    let probe = i64::from(fpgamap::user::PROBE_FACTOR[opt]);
    use crate::text::write_dec;
    w.write_char('R')?;
    write_dec(w, slot as u64 + 1, 0)?;
    w.write_str(" CH")?;
    write_dec(w, info.source as u64 + 1, 0)?;
    w.write_char(' ')?;
    chrome3(w, fpgamap::fe::VDIV_UV[range] as i64 * probe, -6, amp_unit(opt >= fpgamap::user::PROBE_AMP_FIRST as usize))?;
    let tb = fpgamap::acq::TB_LABEL[(info.tb as usize).min(fpgamap::acq::TB_LABEL.len() - 1)];
    w.write_char(' ')?;
    timebase_text(w, tb)
}

/// The REF info lines upper left in the plot (8.x-REF, manual 'Display On': address number and waveform
/// information upper left): one line per shown slot (R1 first), then the last Display On that found nothing
/// ("R<n>: No waveform saved"); REF colour (palette 12 = the FPGA REF_COLOUR) on the panel colour as the cursor
/// readout. `first_row` = the top row of the first line (`left_stack`: below the cursor readout box and the FFT range text).
// Cold (drawn only with a REF state): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
#[inline(never)]
pub fn ref_info(f: &mut Frame, refs: &crate::refs::RefShown, first_row: i32) {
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
        format(&mut t);
        crate::draw::text_cell(f, t.as_str(), at.x, at.y, stock::MAGENTA, stock::PANEL);
    };
    for slot in 0..fpgamap::refwave::SLOTS {
        if let Some(info) = refs.info(slot) {
            put(&mut |t| {
                let _ = ref_info_line(t, slot, &info);
            });
        }
    }
    if let Some((slot, why)) = refs.missing() {
        put(&mut |t| {
            // Plain writes, no write!: core::fmt::write sits in slow flash (hot_calls.py, statsband2).
            let _ = t.write_char('R');
            let _ = crate::text::write_dec(t, slot as u64 + 1, 1);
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

/// `STOCK_REFERENCE` with the five formatted texts (trigger delay, timebase, trigger level, sample rate, V/div scales)
/// written by the live formatters from the reference values (0 ps, "1.0ms", 0 uV, 250 kSa/s, 1 V): the look's own prefix
/// table and zero text (`main_chrome::CHROME_PREFIX`, `CHROME_ZERO`). In the stock look these equal the STOCK_REFERENCE literals.
pub fn reference_view(t: &mut LiveText) -> MainView<'_> {
    *t = LiveText::new();
    let _ = look_eng4(&mut t.delay, 0, -12, "s");
    let _ = timebase_text(&mut t.timebase, STOCK_REFERENCE.timebase);
    let _ = chrome3(&mut t.level, 0, -6, "V");
    let _ = chrome3(&mut t.rate, 250_000_000, -3, "Sa/s");
    for scale in &mut t.scale {
        let _ = chrome3(scale, 1_000_000, -6, "V");
    }
    let t: &LiveText = t;
    let [ch1, ch2] = STOCK_REFERENCE.ch;
    MainView {
        timebase: t.timebase.as_str(),
        trig_delay: t.delay.as_str(),
        trig_level: t.level.as_str(),
        sample_rate: t.rate.as_str(),
        ch: [ChannelView { scale: t.scale[0].as_str(), ..ch1 }, ChannelView { scale: t.scale[1].as_str(), ..ch2 }],
        ..STOCK_REFERENCE
    }
}

/// The HOR cell's acquisition-mode tag per mode (exhaustive: a new mode must get a label). With the acquisition
/// low-pass on (`lp`) the tag is the mode tag plus one trailing space ("Sa " / "Pk " / "HR "): the low-pass is encoded in
/// the length only, `acq_tag_lp` is the one test, and the cell draws the mode text raised with a low-pass icon under it
/// (`status_cell`), as the 14 px tag slot is beside the full-width timebase.
pub fn acq_tag(mode: fpgamap::start::AcqMode, lp: bool) -> &'static str {
    use fpgamap::start::AcqMode;
    match (mode, lp) {
        (AcqMode::Sample, false) => "Sa",
        (AcqMode::Peak, false) => "Pk",
        (AcqMode::HiRes, false) => "HR",
        (AcqMode::Sample, true) => "Sa ",
        (AcqMode::Peak, true) => "Pk ",
        (AcqMode::HiRes, true) => "HR ",
    }
}

/// True when an `acq_tag` carries the low-pass (the trailing space: the tag is longer than the 2-letter mode).
pub fn acq_tag_lp(tag: &str) -> bool {
    tag.len() > 2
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
    /// Battery voltage in mV; None = no reading (ADC error / none yet): no bars.
    pub battery_mv: Option<u32>,
    /// PB0 low = external (USB/charger) power: USB plug + charging bolt (the stock app draws the bolt from the same
    /// pin, docs/16-usb-scpi 'power diagnostics'; HYPOTHESIS: PB0 = charger STAT or nPG, so the bolt does not mean 'not full').
    pub external: bool,
    /// 8.x-LOWBAT: the low-battery power-off is pending (note before the power drops).
    pub low_battery_off: bool,
}

/// What the top bar's power symbol shows (the `MainView` power fields; the DMM / GEN pages carry it in their views).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerShown {
    /// External power from the PB0 pin: USB plug + charging bolt (HYPOTHESIS: see `PowerInput::external`).
    pub external: bool,
    /// Battery charge 0..=4 bars.
    pub battery_bars: u8,
    /// The battery body is filled red; has priority over `low_battery_warn`.
    pub low_battery_off: bool,
    /// A red '!' in the battery icon below `power_floor::MEASUREMENT_WARN_MV` (measurements may be affected).
    pub low_battery_warn: bool,
}

impl PowerShown {
    /// The symbol of the power state `p` (USB plug and bolt from the external-power pin, bars from the cell voltage).
    pub fn of(p: PowerInput) -> Self {
        PowerShown {
            external: p.external,
            battery_bars: p.battery_mv.map_or(0, battery_bars),
            low_battery_off: p.low_battery_off,
            low_battery_warn: crate::power_floor::measurement_warning(p.battery_mv, p.external),
        }
    }
}

/// Battery bars 0..=4 from the cell voltage (own thresholds, Li-ion under load: 3.50 / 3.70 / 3.85 / 4.00 V; 0 bars =
/// below 3.50 V, near the 3.4 V flash / save minimum). On external power the reading is the charger-held cell
/// (measured: ~4.3 V on USB; TODO(8.1-PSEL): check with a meter), so the bars show full while plugged in.
pub fn battery_bars(mv: u32) -> u8 {
    [3500, 3700, 3850, 4000].iter().filter(|&&t| mv >= t).count() as u8
}

/// The live main-screen state that the app derives from its acquisition setup and menu (fw fills it).
#[derive(Clone, Copy, Debug)]
pub struct LiveInput {
    /// The Acquisition mode in effect (Setup.mode; the HOR cell's tag).
    pub acq_mode: fpgamap::start::AcqMode,
    /// The acquisition low-pass is on (Setup.lp != 0; the HOR cell's " LP" after the tag).
    pub acq_lp: bool,
    /// Acquisition ETS state (`MainView::ets`).
    pub ets: fpgamap::hold::EtsState,
    /// The acquisition is started and not held by RUN/STOP (run marker).
    pub running: bool,
    /// The started acquisition is held by RUN/STOP: mode label "Stop" (manual 'Stop: stop collecting waveform data').
    pub stopped: bool,
    /// Trigger sweep: true = Auto.
    pub auto_sweep: bool,
    /// Trigger sweep Single (armed: "Ready" until the record ends in "Stop").
    pub single: bool,
    /// FPGA status trigger wait state != 0 (docs/46 status [3:2], the stock 0x3C): real source edges within the auto timeout.
    pub triggered: bool,
    /// Roll (scan) mode (fpgamap Acq::roll): mode label "Scan" while running.
    pub roll: bool,
    /// Timebase label, e.g. "1.0ms" (fpgamap::acq::TB_LABEL).
    pub tb_label: &'static str,
    pub ch: [LiveChannel; 2],
    /// Sample rate per channel in mSa/s.
    pub rate_milli_sps: u64,
    /// 0 = CH1, 1 = CH2.
    pub trig_source: usize,
    pub rising: bool,
    /// Trigger level in pixels above its reference: DC = the source channel's GND marker, AC = the source's running mean.
    pub trig_level_px: i32,
    /// Trigger menu Coupling = AC (the trigger label shows the trigger coupling, not the channel's).
    pub trig_ac: bool,
    /// Source channel's running mean in pixels above the centre (FPGA TRIG_MEAN, 1 code = 1 px): the AC level reference
    /// (the FPGA threshold is mean + level).
    pub trig_mean_px: i32,
    /// What the arrows act on (the stored focus, design.md 3.1.1): CH1/CH2 = that channel's box, HOR = `M:` + `T:`,
    /// TRIG = trigger box + `T:`, FFT = the CH2 box (the FFT scale box), CURSOR = none of these (the cursor readout box
    /// is ui::cursor's).
    pub focus: fpgamap::focus::Focus,
    /// Horizontal position: trigger time right of the screen centre in ps (negative = left).
    pub h_pos_ps: i64,
    /// Timebase in ps per division.
    pub tb_ps: u64,
    /// Record and displayed window in samples: (record length, first window sample, window samples); the trigger sits
    /// at record length / 2 (fpgamap acq pre/post lengths).
    pub record: (u32, i32, u32),
    pub power: PowerInput,
    /// The Math trace's unit per division while it owns span lane 1 (the CH2 box shows "M" + this scale).
    pub math: Option<fpgamap::chan_math::Unit>,
}

/// Text storage of a live view (the view borrows it).
pub struct LiveText {
    timebase: crate::text::Text24,
    scale: [crate::text::Text24; 2],
    rate: crate::text::Text24,
    trig_label: crate::text::Text24,
    level: crate::text::Text24,
    delay: crate::text::Text24,
    record: crate::text::Text24,
}

impl LiveText {
    pub const fn new() -> LiveText {
        use crate::text::Text24;
        LiveText { timebase: Text24::new(), scale: [Text24::new(), Text24::new()], rate: Text24::new(), trig_label: Text24::new(), level: Text24::new(), delay: Text24::new(), record: Text24::new() }
    }
}

impl Default for LiveText {
    fn default() -> Self {
        LiveText::new()
    }
}

/// `v` x 10^`base_exp` `unit` with 3 significant digits (truncated) and an SI prefix, the stock chrome format:
/// "1.00 V" (space = no prefix), "100mV", "10.0 V", "250KSa/s" (upper-case K as in the stock shot); 0 -> "0.00p<unit>"
/// (stock "0.00pV" trigger level at 0).
#[cfg(test)]
pub fn eng3<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    eng(w, v, base_exp, unit, 3, &crate::text::PREFIX_STOCK, crate::text::ZeroStyle::Engine)
}

/// As `eng3` with 4 significant digits: the stock trigger delay "T:0.000ps" (HYPOTHESIS for non-zero values: same
/// prefix rule, no stock shot of one yet).
#[cfg(test)]
pub fn eng4<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    eng(w, v, base_exp, unit, 4, &crate::text::PREFIX_STOCK, crate::text::ZeroStyle::Engine)
}

/// `eng4` with the prefix table and the zero text of the look (`main_chrome::CHROME_PREFIX`, `CHROME_ZERO`): the live
/// trigger delay (stock "0.000ps", fresh "0.000s" / "500.0μs").
pub(crate) fn look_eng4<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    chrome(w, v, base_exp, unit, 4)
}

/// Truncated to `digits`, the prefix table `prefix`, 0 -> `zero` ("0.00p<unit>" for `ZeroStyle::Engine`); seconds end at the
/// no-prefix group (no "Ks"/"Ms": stock s/div strings end at "1000s", acq.rs), digits past `digits` as zeros ("1970 s").
#[cfg(test)]
fn eng<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str, digits: u32, prefix: &'static [&'static str; 8], zero: crate::text::ZeroStyle) -> core::fmt::Result {
    use crate::text::{si, SiStyle};
    use fpgamap::numfmt::Cut;
    let hi = if unit == "s" { 0 } else { 3 };
    let cut = Cut { digits: digits as u8, round: false, full_int: 0, lo: -4, hi };
    si(w, v, base_exp, unit, &SiStyle { cut, prefix, zero })
}

/// `v` x 10^`base_exp` `unit` truncated to `digits` with the look's prefix table and zero text (`main_chrome::CHROME_PREFIX`,
/// `CHROME_ZERO`); the kilo group is allowed, except for seconds (hi 0, as in `eng`).
fn chrome<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str, digits: u8) -> core::fmt::Result {
    use crate::text::{si, SiStyle};
    use fpgamap::numfmt::Cut;
    let cut = Cut { digits, round: false, full_int: 0, lo: -4, hi: if unit == "s" { 0 } else { 3 } };
    si(w, v, base_exp, unit, &SiStyle { cut, prefix: &crate::main_chrome::CHROME_PREFIX, zero: crate::main_chrome::CHROME_ZERO })
}

/// The time/div label of the look: `label` (`fpgamap::acq::TB_LABEL`, "500us") with its micro "u" written as the look's
/// micro (`main_chrome::CHROME_PREFIX`; stock "500us", fresh "500μs"). Plain writes, no write! (hot_calls.py).
pub(crate) fn timebase_text<W: core::fmt::Write>(w: &mut W, label: &str) -> core::fmt::Result {
    let micro = crate::main_chrome::CHROME_PREFIX[2];
    let mut start = 0;
    for (i, b) in label.bytes().enumerate() {
        if b == b'u' {
            w.write_str(&label[start..i])?;
            w.write_str(micro)?;
            start = i + 1;
        }
    }
    w.write_str(&label[start..])
}

/// A live() chrome text (rate, V/div scale, trigger level, Math scale): as `eng3` but the prefix table is the look's
/// `main_chrome::CHROME_PREFIX` ("250KSa/s" or "250kSa/s"). 3 digits truncated, kilo group allowed (not for seconds,
/// see `chrome`). A zero value prints as the look's `CHROME_ZERO`.
pub fn chrome3<W: core::fmt::Write>(w: &mut W, v: i64, base_exp: i32, unit: &str) -> core::fmt::Result {
    chrome(w, v, base_exp, unit, 3)
}

/// The Math scale text ("10.0kV^2"): V for Add / Sub, V^2 for Mul, through `chrome3`.
/// The SI prefix scales the whole squared unit (instrument convention): "10.0kV^2" = 10 k(V^2) = 1e4 V^2, not (kV)^2.
pub fn math_scale_text<W: core::fmt::Write>(w: &mut W, u: fpgamap::chan_math::Unit) -> core::fmt::Result {
    math_scale_text_in(w, u, false)
}

/// The chrome unit letter of a channel: A for a current probe, else V.
fn amp_unit(amp: bool) -> &'static str {
    if amp { "A" } else { "V" }
}

/// `math_scale_text` of two current-probe channels (`amp`): A / A^2 (the operands' unit).
pub fn math_scale_text_in<W: core::fmt::Write>(w: &mut W, u: fpgamap::chan_math::Unit, amp: bool) -> core::fmt::Result {
    let (v, exp, unit) = match u {
        fpgamap::chan_math::Unit::Uv(v) => (v as i64, -6, amp_unit(amp)),
        fpgamap::chan_math::Unit::Uv2(v) => (v.min(i64::MAX as u64) as i64, -12, if amp { "A^2" } else { "V^2" }),
    };
    chrome3(w, v, exp, unit)
}

/// Record length text: a multiple of 1024 in binary K ("64K" = 65536 samples, the Length menu and :ACQuire:DEPMem names),
/// else whole thousands truncated ("8K" = 8000 samples), below 1000 the count (DEPTH-LABEL: 65536 showed "65K").
fn record_len<W: core::fmt::Write>(w: &mut W, len: u32) -> core::fmt::Result {
    // Plain writes, no write!: core::fmt::write sits in slow flash and this runs in screen::draw (hot_calls.py).
    if len >= 1024 && len % 1024 == 0 {
        crate::text::write_dec(w, (len / 1024) as u64, 1)?;
        w.write_char('K')
    } else if len >= 1000 {
        crate::text::write_dec(w, (len / 1000) as u64, 1)?;
        w.write_char('K')
    } else {
        crate::text::write_dec(w, len as u64, 1)
    }
}

/// Column of record sample `x` on the trigger-position bar's memory line (`main_chrome::MEMORY_LINE` = the whole
/// record; stock 109..=211).
fn bar_col(x: i64, len: u32) -> i32 {
    let (c0, c1) = crate::main_chrome::MEMORY_LINE;
    let len = len.max(1) as i64;
    (c0 as i64 + ((c1 - c0) as i64 * x.clamp(0, len) + len / 2) / len) as i32
}

/// Screen row of a GND/level marker `px` pixels above the trace-area centre, kept inside the trace area by `half`
/// marker rows (the look's `main_chrome::ZERO_MARKER_HALF` / `LEVEL_MARKER_HALF`, the whole marker stays
/// in rows ROW_MIN..=ROW_MAX at either clamp end) (HYPOTHESIS: stock clamps an off-screen marker at the edge; no stock
/// shot of one yet).
fn marker_row(px: i32, half: i32) -> i32 {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    ((ROW_MIN + ROW_MAX) / 2 - px).clamp(ROW_MIN + half, ROW_MAX - half)
}

/// Column of the trigger-time marker: 160 = T:0, `PX_PER_DIV` columns per division, rounded half away from zero, kept
/// on screen (HYPOTHESIS as marker_row). No 128-bit arithmetic: round(|h| * px / tb) = q * px + (r * px + tb / 2) / tb
/// with h = q * tb + r, the second term by `PX_PER_DIV` additions of r (each below tb) so nothing overflows u64.
pub fn trig_time_col(h_pos_ps: i64, tb_ps: u64) -> i32 {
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
    let h_px = whole.saturating_mul(px).saturating_add(rounded).min(1000) as i32;
    (160 + if h_pos_ps < 0 { -h_px } else { h_px }).clamp(crate::cursor::COL_MIN + 4, crate::cursor::COL_MAX - 4)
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

/// The live main view of `inp`, texts formatted into `t`; every field is set here.
pub fn live<'a>(inp: &LiveInput, t: &'a mut LiveText, blocks: TextBlocks) -> MainView<'a> {
    use core::fmt::Write;
    *t = LiveText::new();
    let src = inp.trig_source.min(1);
    // the timebase and the sample rate sit in the top or the bottom group depending on the look (main_chrome consts)
    let in_group = |top: bool| if top { blocks.top_bar } else { blocks.bottom_bar };
    if in_group(crate::main_chrome::TIMEBASE_IN_TOP) {
        let _ = timebase_text(&mut t.timebase, inp.tb_label);
    }
    if in_group(crate::main_chrome::RATE_IN_TOP) {
        let _ = chrome3(&mut t.rate, inp.rate_milli_sps as i64, -3, "Sa/s");
    }
    if blocks.top_bar {
        let _ = look_eng4(&mut t.delay, inp.h_pos_ps, -12, "s");
        let _ = record_len(&mut t.record, inp.record.0);
    }
    if blocks.bottom_bar {
        for c in 0..2 {
            let _ = chrome3(&mut t.scale[c], inp.ch[c].vdiv_uv as i64, -6, amp_unit(inp.ch[c].amp));
        }
        if let Some(u) = inp.math {
            t.scale[1] = crate::text::Text24::new();
            let _ = math_scale_text_in(&mut t.scale[1], u, inp.ch[0].amp && inp.ch[1].amp);
        }
        let coupling = if inp.trig_ac { "AC" } else { "DC" };
        let _ = t.trig_label.write_str("CH").and_then(|_| t.trig_label.write_char(['1', '2'][src])).and_then(|_| t.trig_label.write_char(':')).and_then(|_| t.trig_label.write_str(coupling));
        let level_uv = inp.trig_level_px as i64 * inp.ch[src].vdiv_uv as i64 / crate::cursor::PX_PER_DIV as i64;
        let _ = chrome3(&mut t.level, level_uv, -6, amp_unit(inp.ch[src].amp));
    }
    let trig_time_col = trig_time_col(inp.h_pos_ps, inp.tb_ps);
    let (len, first, span) = inp.record;
    let t: &'a LiveText = t;
    let channel = |c: usize, scale: &'a str| ChannelView {
        on: inp.ch[c].on,
        tag: if c == 1 && inp.math.is_some() { MATH_TAG } else { TAG_DIGIT[c.min(1)] },
        scale,
        coupling: inp.ch[c].coupling,
        zero_row: marker_row(inp.ch[c].pos_px, crate::main_chrome::ZERO_MARKER_HALF),
    };
    let status = Status::of(inp.stopped, inp.single, inp.auto_sweep, inp.triggered, inp.roll);
    MainView {
        // stock app 0x080217b0 / 0x08046f10 (labels 0x0804709c..): Auto -> 0x3C != 0 ? Trig : Auto;
        // Normal -> 0x3C != 0 ? Trig : Ready; Single (armed) -> Ready; stopped -> Stop (HDS300 manual).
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
        acq_tag: acq_tag(inp.acq_mode, inp.acq_lp),
        ets: inp.ets,
        record_len: t.record.as_str(),
        running: inp.running,
        timebase: t.timebase.as_str(),
        ch: [channel(0, t.scale[0].as_str()), channel(1, t.scale[1].as_str())],
        sample_rate: t.rate.as_str(),
        trig_source: src,
        trig_label: t.trig_label.as_str(),
        rising: inp.rising,
        trig_level: t.level.as_str(),
        trig_coupling: if inp.trig_ac { Coupling::Ac } else { Coupling::Dc },
        trig_level_row: marker_row(if inp.trig_ac { inp.trig_mean_px } else { inp.ch[src].pos_px } + inp.trig_level_px, crate::main_chrome::LEVEL_MARKER_HALF),
        focus: inp.focus,
        trig_delay: t.delay.as_str(),
        trig_time_col,
        window: (bar_col(first as i64, len), bar_col(first as i64 + span as i64, len)),
        trig_col_bar: bar_col(len as i64 / 2, len),
        trig_pos_shown: !inp.roll,
        menu_open: false,
        power: PowerShown::of(inp.power),
    }
}

/// (RULES): the '!' in the battery icon below the stock 3.5 V level, and its priority below the
/// power-off note.
#[cfg(test)]
mod low_battery_warn_tests {
    extern crate std;
    use super::*;
    use crate::power_floor::MEASUREMENT_WARN_MV;
    use crate::tests::image;
    use crate::{HEIGHT, WIDTH};
    use std::vec::Vec;

    /// Battery body interior: inside the white outline and the bars' margin (cols 297..=312, rows 6..=13).
    const BODY: Area = Area { x0: 297, x1: 312, y0: 6, y1: 13 };

    fn live_view(text: &mut LiveText, power: PowerInput) -> MainView<'_> {
        let ch = LiveChannel { on: true, coupling: Coupling::Dc, vdiv_uv: 1_000_000, amp: false, pos_px: 0 };
        let inp = LiveInput {
            acq_mode: fpgamap::start::AcqMode::Sample,
            acq_lp: false,
            ets: fpgamap::hold::EtsState::Off,
            running: true,
            stopped: false,
            auto_sweep: true,
            single: false,
            triggered: false,
            roll: false,
            tb_label: "1.0ms",
            ch: [ch, ch],
            rate_milli_sps: 250_000_000,
            trig_source: 0,
            rising: true,
            trig_level_px: 0,
            trig_ac: false,
            trig_mean_px: 0,
            focus: fpgamap::focus::Focus::Channel(0),
            h_pos_ps: 0,
            tb_ps: 1_000_000_000,
            record: (4000, 499, 3000),
            power,
            math: None,
        };
        live(&inp, text, TextBlocks::ALL)
    }

    fn on_battery(mv: Option<u32>) -> PowerInput {
        PowerInput { battery_mv: mv, external: false, low_battery_off: false }
    }

    /// Pixels of the battery body interior that are red.
    fn red_in_body(v: &MainView) -> Vec<(i32, i32)> {
        let img = image(|b| draw(b, v));
        let mut red = Vec::new();
        for y in BODY.y0..=BODY.y1 {
            for x in BODY.x0..=BODY.x1 {
                if img.get(x as usize, y as usize) == stock::RED {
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
            (on_battery(Some(MEASUREMENT_WARN_MV - 1)), true),
            (on_battery(Some(3499)), true),
            (on_battery(Some(3500)), false),
            (on_battery(Some(3800)), false),
            (PowerInput { external: true, ..on_battery(Some(3499)) }, false),
            (on_battery(None), false),
        ] {
            let v = live_view(&mut text, power);
            assert_eq!(v.power.low_battery_warn, warn, "{power:?}");
            // the rendered body carries the red '!' exactly when the warning shows (the single red bar of the 3.50 V
            // reading sits left of the mark's columns)
            let red_mark: Vec<(i32, i32)> = red_in_body(&v).into_iter().filter(|&(x, _)| x >= 304).collect();
            assert_eq!(!red_mark.is_empty(), warn, "{power:?}: red pixels right of the first bar {red_mark:?}");
        }
    }

    #[test]
    fn warning_mark_is_a_red_exclamation_inside_the_body() {
        let mut text = LiveText::new();
        let v = live_view(&mut text, on_battery(Some(3499)));
        assert_eq!(v.power.battery_bars, 0);
        let quiet = MainView { power: PowerShown { low_battery_warn: false, ..v.power }, ..v };
        // a 2 px wide stroke (rows 7..=10), a gap row 11 and a dot (row 12)
        let mark: Vec<(usize, usize)> = [7, 8, 9, 10, 12].iter().flat_map(|&y| [(304, y), (305, y)]).collect();
        assert_eq!(differing_pixels(&v, &quiet), mark);
        assert_eq!(red_in_body(&v), mark.iter().map(|&(x, y)| (x as i32, y as i32)).collect::<Vec<_>>());
        let img = image(|f| draw(f, &v));
        assert_ne!(img.get(304, 11), stock::RED);
    }

    #[test]
    fn low_battery_off_keeps_priority_and_stays_filled_red() {
        let mut text = LiveText::new();
        let off_power = PowerInput { low_battery_off: true, ..on_battery(Some(3300)) };
        let off = live_view(&mut text, off_power);
        assert!(off.power.low_battery_off && off.power.low_battery_warn, "both apply at 3300 mV on battery");
        let whole_body: Vec<(i32, i32)> =
            (BODY.y0..=BODY.y1).flat_map(|y| (BODY.x0..=BODY.x1).map(move |x| (x, y))).collect();
        assert_eq!(red_in_body(&off), whole_body, "the power-off note fills the whole body red");
        // with the warning off, the render is the same: the note wins, the '!' adds nothing
        let note_only = MainView { power: PowerShown { low_battery_warn: false, ..off.power }, ..off };
        assert_eq!(differing_pixels(&off, &note_only), Vec::<(usize, usize)>::new());
        // the warning alone (no note) is a different, smaller picture
        let warn_only = MainView { power: PowerShown { low_battery_off: false, ..off.power }, ..off };
        assert_ne!(red_in_body(&warn_only), whole_body);
    }

    #[test]
    fn warning_mark_never_overlaps_a_bar() {
        // the '!' only shows where no bar is drawn, and the fw top-bar redraw key (bars, external, note) changes
        // exactly when the warning does
        for mv in 0..=5000 {
            assert_eq!(mv < MEASUREMENT_WARN_MV, battery_bars(mv) == 0, "{mv} mV");
        }
    }
}

/// Every focus value with its file name stem (`uirender --focus`).
pub const FOCUS_ALL: [(&str, fpgamap::focus::Focus); 6] = [
    ("focus_ch1", fpgamap::focus::Focus::Channel(0)),
    ("focus_ch2", fpgamap::focus::Focus::Channel(1)),
    ("focus_hor", fpgamap::focus::Focus::Horizontal),
    ("focus_trig", fpgamap::focus::Focus::Trigger),
    ("focus_cursor", fpgamap::focus::Focus::Cursor),
    ("focus_fft", fpgamap::focus::Focus::Fft),
];

/// The main screen with the arrow focus `focus` (design.md 3.1.1): CH2 at +2 div, trigger level +1 div, 500 us/div;
/// the demo scene of `uirender --focus`.
pub fn focus_demo(f: &mut Frame, focus: fpgamap::focus::Focus) {
    let ch = LiveChannel { on: true, coupling: Coupling::Dc, vdiv_uv: 1_000_000, amp: false, pos_px: 0 };
    let inp = LiveInput {
        acq_mode: fpgamap::start::AcqMode::Sample,
        acq_lp: false,
        ets: fpgamap::hold::EtsState::Off,
        running: true,
        stopped: false,
        auto_sweep: true,
        single: false,
        triggered: false,
        roll: false,
        tb_label: "500us",
        ch: [ch, LiveChannel { coupling: Coupling::Ac, vdiv_uv: 500_000, pos_px: 50, ..ch }],
        rate_milli_sps: 250_000_000,
        trig_source: 0,
        rising: true,
        trig_level_px: 25,
        trig_ac: false,
        trig_mean_px: 0,
        focus,
        h_pos_ps: 0,
        tb_ps: 500_000_000,
        record: (4000, 499, 3000),
        power: PowerInput { battery_mv: Some(3800), external: false, low_battery_off: false },
        math: None,
    };
    let mut t = LiveText::new();
    draw(f, &live(&inp, &mut t, TextBlocks::ALL));
}


/// Acquisition state as the status bar shows it (model type, scope_core::instrument).
pub use fpgamap::instrument::Status;

/// Statsband2 `trig_time_col` and the live texts equal the 128-bit versions before the review (the `eng` strings: numfmt_tests goldens).
#[cfg(test)]
mod eng_tests {
    use super::*;
    extern crate std;

    /// The old marker column computation, i128 (as `live` had it inline).
    fn old_trig_time_col(h_pos_ps: i64, tb_ps: u64) -> i32 {
        let tb = tb_ps.max(1) as i128;
        let h = h_pos_ps as i128 * crate::cursor::PX_PER_DIV as i128;
        let h_px = if h >= 0 { (h + tb / 2) / tb } else { -((-h + tb / 2) / tb) };
        (160 + h_px.clamp(-1000, 1000) as i32).clamp(crate::cursor::COL_MIN + 4, crate::cursor::COL_MAX - 4)
    }

    #[test]
    fn trig_time_col_equals_the_i128_version() {
        let tbs = [0u64, 1, 2, 3, 7, 1000, 2_000_000, 500_000_000, 1_000_000_000_000_000, u64::MAX / 25, u64::MAX / 2, u64::MAX];
        let mut hs = crate::cursor::tests::edge_values();
        hs.extend([123_456_789, -123_456_789, 12_500_000, -12_500_000, 1_000_000_000_000]);
        for &tb in &tbs {
            for &h in &hs {
                assert_eq!(trig_time_col(h, tb), old_trig_time_col(h, tb), "h {h} tb {tb}");
            }
            // half-pixel rounding ties either side: h = k * tb / 50 +- 1
            for k in -60i64..=60 {
                let h = (k as i128 * tb.max(1) as i128 / 50) as i64;
                for dh in [-1, 0, 1] {
                    assert_eq!(trig_time_col(h.saturating_add(dh), tb), old_trig_time_col(h.saturating_add(dh), tb), "h {h}+{dh} tb {tb}");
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
        let texts = [v.trig_delay, v.trig_level, v.sample_rate, v.ch[0].scale, v.ch[1].scale, v.timebase];
        let mut tb = crate::text::Text24::new();
        timebase_text(&mut tb, "500us").unwrap();
        if cfg!(feature = "ui-stock") {
            let s = &STOCK_REFERENCE;
            assert_eq!(texts, [s.trig_delay, s.trig_level, s.sample_rate, s.ch[0].scale, s.ch[1].scale, s.timebase]);
            assert_eq!(tb.as_str(), "500us");
        } else {
            // No gap, micro = U+03BC (the reference timebase "1.0ms" holds no micro)
            assert_eq!(texts, ["0.000s", "0.00V", "250kSa/s", "1.00V", "1.00V", "1.0ms"]);
            assert_eq!(tb.as_str(), "500μs");
        }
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
        // DEPTH-LABEL (user 12-21: the screen showed "65k" next to 250MSa/s at 64K)
        assert_eq!(t(4096), "4K");
        assert_eq!(t(8192), "8K");
        assert_eq!(t(32768), "32K");
        assert_eq!(t(65536), "64K");
        assert_eq!(t(8000), "8K");
        assert_eq!(t(600), "600");
    }
}
