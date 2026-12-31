//! The scope main screen overlay: top bar (mode, run marker, timebase, trigger-position bar,
//! trigger delay, status icons), bottom bar (CH1, CH2, sample rate, trigger), the trace-area side
//! strips with the level markers, and the trigger-time marker. The graticule, grid and traces are
//! FPGA layers under the colour key (cols 10..=311, rows 19..=220).
//!
//! Text goes through `draw::text`: FACE_S; deg/Ohm glyphs come with the screens that need them.
//! Values arrive preformatted.

use crate::Frame;
use crate::band_work::BandWork;
use crate::draw::Area;
pub use crate::quantity::{Quantity, QuantityBuf};
use crate::quantity::{chrome_quantity, chrome3, look_eng4, timebase_quantity};
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;

mod power;
mod ref_info;
#[cfg(test)]
mod tests;

pub use power::{BAR_HOLD_POLLS, PowerInput, PowerShown, battery_bars_next, battery_bars_poll};
pub(crate) use ref_info::ref_info_through;
pub use ref_info::{
    LeftTexts, REF_INFO_PITCH, TEXT_GAP, left_texts, ref_info, ref_info_line, ref_info_lines,
};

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
/// Acquisition state as the status bar shows it (model type, scope_core::instrument).
pub use scope_core::instrument::Status;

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

/// The state pill: green = acquiring with trigger lock (Trig, Scan), orange = waiting for a trigger
/// (Auto untriggered, Ready), red = stopped.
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
    /// Acquisition ETS state (`scope_core::hold`): Off = no tag; else the HOR cell shows "ETS" in
    /// place of `acq_tag`, dim while the bins fill, solid when locked, "ETS?" after a timeout.
    pub ets: scope_core::hold::EtsState,
    /// Record length text of the fresh top strip, e.g. "8K".
    pub record_len: &'a str,
    pub running: bool,
    /// e.g. "1.0" + "ms".
    pub timebase: Quantity<'a>,
    /// e.g. "0.000ps".
    pub trig_delay: &'a str,
    /// Trigger-position bar: displayed window [start, end] columns and the trigger column (centre
    /// of its marker).
    pub window: (i32, i32),
    pub trig_col_bar: i32,
    /// The top bar's power symbol (USB plug, battery bars, bolt, low-battery marks).
    pub power: PowerShown,
    pub ch: [ChannelView<'a>; 2],
    /// What the plot shows: which markers have a meaning on it.
    pub plot: Plot,
    /// The knob focus: the selected channel box (`selected`); HOR: the `M:` and `T:` boxes, TRIG:
    /// the trigger box and the `T:` box are drawn as the selected box (light grey, black text).
    pub focus: Focus,
    /// e.g. "250kSa/s" (`chrome3`).
    pub sample_rate: &'a str,
    /// Trigger source channel.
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
    /// `Plot::Xy`: the columns of CH1 = 0 and of the trigger level of source CH1.
    pub zero_col: i32,
    pub trig_level_col: i32,
    /// Screen column of the trigger time (centre column of its top marker; 160 = T:0).
    pub trig_time_col: i32,
    /// Trigger position markers (time pentagon, top-bar record triangle) drawn; false in roll (an
    /// untriggered roll record has no trigger position).
    pub trig_pos_shown: bool,
    /// A menu is open (the status cells then draw above the menu tray, `menu_cells`, and leave row
    /// 221 to the tray). `live` sets false, `screen::draw` the menu's state.
    pub menu_open: bool,
}

/// What the plot shows. The zero markers and the trigger's level and time belong to time traces: in
/// a spectrum a row is a level and a column a frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plot {
    /// The time traces of the channels.
    Traces,
    /// The same and the Math trace: its zero marker "M" stands at the screen centre.
    TracesMath,
    /// The spectra of both channels.
    Spectra,
    /// One spectrum beside the time trace of CH1.
    SpectrumCh1,
    /// The X-Y figure: CH1 to the right, CH2 up. The markers of CH1 stand at the top edge, those of
    /// CH2 at their rows; no time.
    Xy,
}

impl Plot {
    /// The level of channel `c` is a row: its zero marker shows while the channel is on.
    pub fn has_level_rows(self, c: usize) -> bool {
        self.is_time() || (self == Plot::SpectrumCh1 && c == 0) || (self == Plot::Xy && c == 1)
    }

    /// The trigger's time marker shows, and its level marker at a row.
    pub fn is_time(self) -> bool {
        matches!(self, Plot::Traces | Plot::TracesMath)
    }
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
    plot: Plot::Traces,
    focus: Focus::Channel(scope_core::channel::ChannelId::Ch1),
    sample_rate: "250KSa/s",
    trig_source: ChannelId::Ch1,
    trig_label: "CH1:DC",
    rising: true,
    trig_level: Quantity { number: "0.00", unit: "pV" },
    trig_coupling: Coupling::Dc,
    trig_level_row: 69,
    zero_col: 161,
    trig_level_col: 161,
    trig_time_col: 160,
    trig_pos_shown: true,
    menu_open: false,
};

const TAG_DIGIT: [&str; 2] = ["1", "2"];

// The chrome drawing (boxes, icons, markers, `draw`) is the look module `crate::main_chrome`.
pub use crate::main_chrome::{MENU_CELLS, STATE_PILL, draw, menu_cells};

/// `SCREEN` entry: the reference state in the look's own texts.
pub fn reference(f: &mut Frame) {
    let mut text = LiveText::new();
    draw(f, &reference_view(&mut text));
}

/// `REFERENCE_VIEW` with the five formatted texts (trigger delay, timebase, trigger level, sample
/// rate, V/div scales) written by the live formatters from the reference values (0 ps, "1.0ms", 0
/// uV, 250 kSa/s, 1 V): the look's own prefix table and zero text (`main_chrome::CHROME_PREFIX`,
/// `CHROME_ZERO`).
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

/// The record, its displayed window and its trigger in samples.
#[derive(Clone, Copy, Debug)]
pub struct RecordWindow {
    /// The record length.
    pub samples: u32,
    /// The first shown sample.
    pub first: i32,
    /// The number of shown samples.
    pub shown: u32,
    /// The trigger sample (`AcqDerived::trig_sample`): off the middle with a split
    /// (`scope_core::acq::Acq::split`).
    pub trig: i32,
}

/// The live main-screen state that the app derives from its acquisition setup and menu (fw fills
/// it).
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
    /// The top-bar state (mode label and pill): `Status::of` of the sweep, the trigger and
    /// RUN/STOP.
    pub status: Status,
    /// Roll (scan) mode (fpgamap Acq::roll): the trigger position marker is not shown.
    pub roll: bool,
    /// Timebase label, e.g. "1.0ms" (`scope_core::timebase::Tb::label`).
    pub tb_label: &'static str,
    pub ch: [LiveChannel; 2],
    /// Sample rate per channel in mSa/s.
    pub rate_milli_sps: u64,
    /// Trigger source channel.
    pub trig_source: ChannelId,
    pub rising: bool,
    /// Trigger level in pixels above its reference: DC = the source channel's GND marker, AC = the
    /// source's running mean.
    pub trig_level_px: i32,
    /// Trigger menu Coupling = AC (the trigger label shows the trigger coupling, not the
    /// channel's).
    pub trig_ac: bool,
    /// Source channel's running mean in pixels above the centre (FPGA TRIG_MEAN, 1 code = 1 px):
    /// the AC level reference (the FPGA threshold is mean + level).
    pub trig_mean_px: i32,
    /// What the arrows act on (the stored focus): CH1/CH2 = that channel's box, HOR = `M:` + `T:`,
    /// TRIG = trigger box + `T:`, FFT = the CH2 box (the FFT scale box), CURSOR = none of these
    /// (the cursor readout box is ui::cursor's).
    pub focus: scope_core::focus::Focus,
    /// Horizontal position: trigger time right of the screen centre in ps (negative = left).
    pub h_pos_ps: i64,
    /// Timebase in ps per division.
    pub tb_ps: u64,
    pub record: RecordWindow,
    pub power: PowerInput,
}

impl LiveInput {
    /// The trigger level in pixels above the trace-area centre (right of it in an X-Y figure).
    fn trig_level_above_centre(&self) -> i32 {
        let zero =
            if self.trig_ac { self.trig_mean_px } else { self.ch[self.trig_source.index()].pos_px };
        zero + self.trig_level_px
    }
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

/// The Math scale text ("10.0kV^2") of one division `u` in the unit `level`, through `chrome3`.
/// The SI prefix scales the whole squared unit (instrument convention): "10.0kV^2" = 10 k(V^2) =
/// 1e4 V^2, not (kV)^2.
pub fn math_scale_text(
    w: &mut crate::text::Text24,
    u: scope_core::chan_math::Unit,
    level: scope_core::measure::LevelUnit,
) -> core::fmt::Result {
    use scope_core::chan_math::Unit;
    let (v, exp) = match u {
        Unit::Uv(v) => (v, -6),
        Unit::Product(v) => (v, -9),
    };
    chrome3(w, v as i64, exp, level.text())
}

/// Record length text: a multiple of 1024 in binary K ("64K" = 65536 samples, the Length menu and
/// :ACQuire:DEPMem names), else whole thousands truncated ("8K" = 8000 samples), below 1000 the
/// count. The 8192 samples of `Depth::S8K` (console `SHADOW DEPTH`) are written in full: "8K" is
/// the 8000 of the menu. Also DEPMEM of the SCPI header (app::scpi_tree).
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

/// Screen column of the trigger time, not clamped: `cursor::TRIG_COL` = T:0, `PX_PER_DIV` columns
/// per division, rounded half away from zero (saturating at the i64 range). The time cursors count
/// from it (`cursor::Scale::trig_col`). No 128-bit arithmetic: round(|h| * px / tb) = q * px + (r *
/// px + tb / 2) / tb with h = q * tb + r, the second term by `PX_PER_DIV` additions of r (each
/// below tb) so nothing overflows u64.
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

/// Rows the top bar texts (M: box, trigger delay) can reach, and the bottom bar texts (scales,
/// rate, trigger label and level): the bar boxes of `top_bar` / `bottom_bar`.
pub const TOP_BAR_TEXT_ROWS: (i32, i32) = (2, 17);
pub const BOTTOM_BAR_TEXT_ROWS: (i32, i32) = (223, 238);

/// Which text groups of the main screen `live` formats (the timebase and the sample rate change
/// group with the look: `main_chrome::TIMEBASE_IN_TOP` / `RATE_IN_TOP`). A band that reaches no row
/// of a group needs none of its texts (formatting them for each of the 30 bands of a sweep would
/// cost more than the sweep); the others stay empty strings.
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
    // the timebase and the sample rate sit in the top or the bottom group depending on the look
    // (main_chrome consts)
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
    let level_px = inp.trig_level_above_centre();
    let RecordWindow { samples: len, first, shown: span, trig } = inp.record;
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
        plot: Plot::Traces,
        sample_rate: t.rate.as_str(),
        trig_source: inp.trig_source,
        trig_label: t.trig_label.as_str(),
        rising: inp.rising,
        trig_level: t.level.view(),
        trig_coupling: if inp.trig_ac { Coupling::Ac } else { Coupling::Dc },
        trig_level_row: marker_row(level_px, crate::main_chrome::LEVEL_MARKER_HALF),
        zero_col: crate::cursor::xy_col(inp.ch[0].pos_px),
        trig_level_col: crate::cursor::xy_col(level_px),
        focus: inp.focus,
        trig_delay: t.delay.as_str(),
        trig_time_col,
        window: (bar_col(i64::from(first), len), bar_col(i64::from(first) + i64::from(span), len)),
        trig_col_bar: bar_col(i64::from(trig), len),
        trig_pos_shown: !inp.roll,
        menu_open: false,
        power: PowerShown::of(inp.power),
    }
}
