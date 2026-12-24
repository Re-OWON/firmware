//! Automatic measurement readout: MEASURE -> F1, Measure ON/OFF, Source, Type + Add/Del; the chosen
//! types are listed at the lower left of the screen. One line per chosen type in measurement-type
//! order, "<label>:<value>" in the source channel colour on the panel colour, stacked up from
//! `bottom`. A label is the type's name in the Measure > Type list (`TYPE_NAMES`, one name per type
//! on list and readout).

use crate::cursor::eng;
use crate::draw::{KEY_AREA, slot_cell, slot_text, text_cell, text_width};
use crate::text::{Text24, write_dec};
use crate::{Frame, palette};
use core::fmt::Write as _;
use fpgamap::measure::{Kind, Value};
use fpgamap::user;

/// At most this many types are chosen (manual: up to 6 shown at the lower left).
pub const SHOWN_MAX: u32 = 6;
/// The measurement type names, fpgamap Kind::ALL order: the Measure > Type list entries (ui::menu::MEASURE_TYPES and
/// MEASURE_LIST read this table) and the readout labels.
/// List entry and readout label of a type are one name. Peak-to-peak is "Pk-pk" ("Pk" as the FFT
/// peak; "Pk-Pk:-999.9mV" is 1 px wider than the 77-column Stats cell, so no "Pk-Pk" spelling and no "Vpp" name; the
/// GEN "Vpp" is a unit); amplitude is "Ampl" as the GEN field ("Amp" is the DMM's current function). Every
/// "<name>:<widest value>" fits a Stats cell (`STAT_SLOT_W`) and every name the list's text room
/// (`names_fit_the_list_and_the_readout_slots`).
pub const TYPE_NAMES: [&str; Kind::COUNT] = [
    "Freq", "Period", "Ampl", "Min", "Max", "Pk-pk", "Mean", "RMS", "Rise", "Fall", "+PW", "-PW",
    "Gain", "Phase", "Delay", "Duty",
];
/// The readout label per measurement type (Kind::ALL order): the type's name.
pub const LABELS: [&str; Kind::COUNT] = TYPE_NAMES;
const LINE_H: i32 = crate::draw::CELL_H;
/// The pen column of every readout line (the panel starts at the key area left edge + 2, the text 1 px in).
pub(crate) const READOUT_X: i32 = KEY_AREA.x0 + 3;
/// Slot width of one readout line (On / All panels): the value ends here.
pub(crate) const LINE_SLOT_W: i32 = 6 * 14;
/// Slot width of one Stats cell (the cells start 80 px apart; 3 px pen gap, and a value ending in the S face's "V" ends
/// its pen on V's blank right bearing, so >= 4 blank ink columns separate two cells).
pub(crate) const STAT_SLOT_W: i32 = 77;
/// Room the Mask readout leaves for the counter right of it (15 characters of 6 px).
const COUNTER_SLOT_W: i32 = 6 * 15;

/// What the readout shows.
#[derive(Clone, Copy, Debug)]
pub struct MeasureView<'a> {
    /// Chosen types, bit k = Kind::ALL[k]; 0 = readout off.
    pub mask: u16,
    /// Source 0 = CH1, 1 = CH2, `fpgamap::measure::SOURCE_MATH` = Math (green, tagged "Math" at the right).
    pub ch: usize,
    /// The source's last values per type (None = '-': no edges / no complete interval / channel off); None = all '-'.
    pub values: Option<&'a [Option<Value>; Kind::COUNT]>,
    /// Probe factor of the source (`user::PROBE_FACTOR`, tagged `user::AMP` for a current probe = unit A): levels are
    /// measured at the BNC, shown at the probe tip.
    pub probe: u16,
}

impl MeasureView<'_> {
    pub const OFF: MeasureView<'static> = MeasureView { mask: 0, ch: 0, values: None, probe: 1 };
}

/// The readout ink of Source `ch`: CH1 yellow, CH2 light blue, Math green (the channel colours stay the channels').
fn source_colour(ch: usize) -> crate::Code {
    match ch {
        0 => palette::CH1,
        fpgamap::measure::SOURCE_MATH => palette::GREEN,
        _ => palette::CH2,
    }
}

/// The Math source's tag "Math" at the panel's right edge on the row `y` (the first readout line): the lines are
/// <= 14 characters (84 px) from the left edge and the Stats panel's third cell ends at column 238 of 301, so the right
/// 28 px are free in every panel.
fn draw_math_tag(f: &mut Frame, v: &MeasureView, y: i32) {
    if v.ch != fpgamap::measure::SOURCE_MATH {
        return;
    }
    text_cell(
        f,
        MATH_TAG,
        KEY_AREA.x1 - 2 - text_width(MATH_TAG),
        y,
        palette::GREEN,
        palette::PANEL,
    );
}

/// The Source tag of the Math stream in the readout panels.
pub const MATH_TAG: &str = "Math";

/// One value as text ("1.000kHz", "-"): levels at the probe tip.
fn put_value(t: &mut Text24, v: Option<Value>, probe: u16) {
    let (n, exp, unit) = match v {
        None => {
            let _ = t.write_str("-");
            return;
        }
        Some(Value::MilliHz(f)) => (f.min(i64::MAX as u64) as i64, -3, "Hz"),
        Some(Value::Ps(p)) => (p.min(i64::MAX as u64) as i64, -12, "s"),
        Some(Value::Uv(u)) => {
            (u.saturating_mul(i64::from(user::tag_factor(probe))), -6, user::tag_unit(probe))
        }
        Some(Value::MilliDb(m)) => {
            let _ = fixed(t, m, 2, "dB");
            return;
        }
        Some(Value::MilliDeg(m)) => {
            let _ = fixed(t, m, 1, "\u{b0}");
            return;
        }
        Some(Value::Permille(m)) => {
            let _ = fixed(t, m * 100, 1, "%");
            return;
        }
        Some(Value::SignedPs(p)) => (p, -12, "s"),
    };
    let _ = eng(t, n, exp, unit);
}

#[cfg(test)]
mod amp_tests {
    use super::*;

    /// Duty 250 / 1000 reads "25.0%" (percent, one decimal).
    #[test]
    fn duty_reads_in_percent() {
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Permille(250)), 10);
        assert_eq!(t.as_str(), "25.0%");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Permille(1000)), 10);
        assert_eq!(t.as_str(), "100.0%");
        assert_eq!(as_value(15, 750), Value::Permille(750));
    }

    #[test]
    fn current_probe_levels_read_in_amperes() {
        // 2.5 mV at the BNC of a 10 mV/A probe (factor 100): 250 mA; the tag carries the unit, not the scale
        let tag = user::PROBE_FACTOR[3] | user::AMP;
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Uv(2_500)), tag);
        assert_eq!(t.as_str(), "250.0mA");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Uv(2_500)), 10);
        assert_eq!(t.as_str(), "25.00mV");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::MilliHz(1000)), tag);
        assert_eq!(t.as_str(), "1.000Hz", "non-level values keep their unit");
    }
}

/// `milli` / 1000 with `decimals` (1 or 2) fraction digits, rounded half away from zero, e.g. "-6.02dB", "45.0\u{b0}".
fn fixed(t: &mut Text24, milli: i64, decimals: u32, unit: &str) -> core::fmt::Result {
    let div = 10i64.pow(3 - decimals);
    let q = (milli.unsigned_abs() as i64 + div / 2) / div;
    let one = 10i64.pow(decimals);
    let sign = if milli < 0 && q != 0 { "-" } else { "" };
    t.write_str(sign)?;
    write_dec(t, (q / one) as u64, 1)?;
    t.write_char('.')?;
    // the fraction: one or two digits by hand (a second write_dec would inline its digit loop again)
    if decimals == 2 {
        t.write_char((b'0' + (q % one / 10) as u8) as char)?;
    }
    t.write_char((b'0' + (q % 10) as u8) as char)?;
    t.write_str(unit)
}

/// One readout line, e.g. "Freq:1.000kHz", "Pk-pk:2.000V", "Rise:-".
pub fn line(k: usize, v: Option<Value>, probe: u16) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(LABELS[k.min(LABELS.len() - 1)]);
    let _ = t.write_char(':');
    put_value(&mut t, v, probe);
    t
}

/// The raw statistics number of type `k` (fpgamap::measure::raw) as its `Value`.
// Cold (Stats panel only): own section, see fw memory.x.
#[inline(never)]
fn as_value(k: usize, x: i64) -> Value {
    match k {
        0 => Value::MilliHz(x.max(0) as u64),
        1 | 8..=11 => Value::Ps(x.max(0) as u64),
        12 => Value::MilliDb(x),
        13 => Value::MilliDeg(x),
        14 => Value::SignedPs(x),
        15 => Value::Permille(x),
        _ => Value::Uv(x),
    }
}

/// A Stats-panel cell, e.g. "avg:1.000kHz" (`x` None = "-").
// Cold (Stats panel only).
#[inline(never)]
fn stat_text(label: &str, k: usize, x: Option<i64>, probe: u16) -> Text24 {
    let mut t = Text24::new();
    // Plain writes, no write!: core::fmt::write sits in slow flash.
    let _ = t.write_str(label);
    let _ = t.write_char(':');
    put_value(&mut t, x.map(|x| as_value(k, x)), probe);
    t
}

/// The chosen types' kinds, in order.
pub fn chosen(mask: u16) -> impl Iterator<Item = (usize, Kind)> {
    Kind::ALL.into_iter().enumerate().filter(move |(k, _)| mask & 1 << k != 0)
}

/// Screen rows any readout ending at `bottom` can touch (SHOWN_MAX lines): the dirty range of a value change.
pub const fn rows(bottom: i32) -> (i32, i32) {
    rows_lines(bottom, SHOWN_MAX as i32)
}

/// Screen rows of a panel of `lines` text lines ending at `bottom` (the Stats panel has two per type).
pub const fn rows_lines(bottom: i32, lines: i32) -> (i32, i32) {
    let top = bottom + 1 - lines * LINE_H;
    (if top < KEY_AREA.y0 + 1 { KEY_AREA.y0 + 1 } else { top }, bottom)
}

/// Draw the lines; the last one ends at row `bottom` (inclusive). Nothing for mask 0.
pub fn draw(f: &mut Frame, v: &MeasureView, bottom: i32) {
    let n = v.mask.count_ones().min(SHOWN_MAX) as i32; // the first SHOWN_MAX types: stays inside rows(bottom)
    if n == 0 {
        return;
    }
    let code = source_colour(v.ch);
    let top = (bottom + 1 - n * LINE_H).max(KEY_AREA.y0 + 1);
    draw_math_tag(f, v, top);
    let x = READOUT_X;
    for (i, (k, _)) in chosen(v.mask).take(SHOWN_MAX as usize).enumerate() {
        let y = top + LINE_H * i as i32;
        if !f.rows_hit(y, y + LINE_H - 1) {
            continue; // no formatting for a line outside this band
        }
        let t = line(k, v.values.and_then(|vs| vs[k]), v.probe);
        slot_cell(f, t.as_str(), x, x + LINE_SLOT_W, y, code, palette::PANEL);
    }
}

/// The Trend lane's labels (top right of the trace area, where the FFT label sits: the two never show together):
/// line 1 "Mx:<max>", line 2 "Mn:<min>" of the first chosen type `k`, in the lane-1 colour (CH2's). None = no statistics.
// Cold (Trend only): own section, see fw memory.x.
#[inline(never)]
pub fn trend_labels(
    k: usize,
    st: &fpgamap::measure::Stats,
    probe: u16,
) -> Option<(Text24, Text24)> {
    let s = st.kind(k);
    (s.count > 0)
        .then(|| (stat_text("Mx", k, Some(s.max), probe), stat_text("Mn", k, Some(s.min), probe)))
}

/// Rows of the Trend labels (the dirty range of a statistics change).
pub const TREND_ROWS: (i32, i32) = (TREND_TOP, TREND_TOP + 2 * LINE_H - 1);
const TREND_TOP: i32 = 33;

/// Draws the Trend labels of the first chosen type of `mask` (nothing for mask 0 or no statistics).
// Cold (Trend only).
#[inline(never)]
pub fn draw_trend_labels(f: &mut Frame, mask: u16, st: &fpgamap::measure::Stats, probe: u16) {
    if mask == 0 {
        return;
    }
    let Some((hi, lo)) = trend_labels(mask.trailing_zeros() as usize, st, probe) else { return };
    let right = KEY_AREA.x1 - 3;
    let w = text_width(hi.as_str()).max(text_width(lo.as_str()));
    crate::draw::rect(
        f,
        crate::draw::Area { x0: right - w - 1, x1: right + 1, y0: TREND_ROWS.0, y1: TREND_ROWS.1 },
        palette::PANEL,
    );
    slot_text(f, hi.as_str(), right - w, right, TREND_TOP + 9, palette::CH2);
    slot_text(f, lo.as_str(), right - w, right, TREND_TOP + LINE_H + 9, palette::CH2);
}

/// Columns (x0, x1 inclusive) the measure panel's cells reach for `Show` 1 On / 2 Stats / 3 All (cells `slot_cell` x..x + slot width - 1 from the panel's left edge
/// KEY_AREA.x0 + 3; On = one column, Stats = three cells at `STAT_COLS`, All = two columns `ALL_COL2` apart). The host scope check masks the panel values
/// (the SETUP? read-back does not carry them) over exactly these columns (the All second column 158..195 was outside the old fixed 10..157).
pub const fn panel_cols(show: u8) -> (i32, i32) {
    let x0 = KEY_AREA.x0;
    let right = match show {
        3 => ALL_COL2 + LINE_SLOT_W,
        2 => STAT_COLS[2] + STAT_SLOT_W,
        _ => LINE_SLOT_W,
    };
    (x0, x0 + 3 + right - 1)
}

/// Stats panel lines: two per chosen type (current + count, then avg / min / max).
pub const STATS_LINES: i32 = 2 * SHOWN_MAX as i32;
/// Column offsets (px from the panel's left edge) of the Stats panel's three cells and of the All panel's second column.
pub(crate) const STAT_COLS: [i32; 3] = [0, 80, 160];
pub(crate) const ALL_COL2: i32 = 100;

/// The Stats panel (Show = Stats): per chosen type of the Source, line 1 "<label>:<current> n:<count>", line 2
/// "avg:<mean> min:<min> max:<max>" over the finished runs since the last reset; ending at row `bottom`.
// Cold (Show = Stats only): own section, kept out of the fast-flash hot patterns (fw memory.x).
#[inline(never)]
pub fn draw_stats(f: &mut Frame, v: &MeasureView, st: &fpgamap::measure::Stats, bottom: i32) {
    let n = v.mask.count_ones().min(SHOWN_MAX) as i32;
    if n == 0 {
        return;
    }
    let code = source_colour(v.ch);
    let top = (bottom + 1 - 2 * n * LINE_H).max(KEY_AREA.y0 + 1);
    draw_math_tag(f, v, top);
    let x0 = READOUT_X;
    for (i, (k, _)) in chosen(v.mask).take(SHOWN_MAX as usize).enumerate() {
        let y = top + 2 * LINE_H * i as i32;
        // Each line has its own row guard (line 1 = 2 texts, line 2 = 3 texts): a band holding one line
        // does not format the other's texts
        let (hit1, hit2) =
            (f.rows_hit(y, y + LINE_H - 1), f.rows_hit(y + LINE_H, y + 2 * LINE_H - 1));
        if !hit1 && !hit2 {
            continue;
        }
        let s = st.kind(k);
        let mut put = |col: usize, row: i32, t: Text24| {
            let x = x0 + STAT_COLS[col];
            slot_cell(f, t.as_str(), x, x + STAT_SLOT_W, y + row * LINE_H, code, palette::PANEL);
        };
        if hit1 {
            put(0, 0, stat_text(LABELS[k.min(LABELS.len() - 1)], k, s.cur, v.probe));
            let mut c = Text24::new();
            let _ = c.write_str("n:").and_then(|()| write_dec(&mut c, u64::from(s.count), 1));
            put(1, 0, c);
        }
        if hit2 {
            put(0, 1, stat_text("avg", k, s.mean(), v.probe));
            put(1, 1, stat_text("min", k, (s.count > 0).then_some(s.min), v.probe));
            put(2, 1, stat_text("max", k, (s.count > 0).then_some(s.max), v.probe));
        }
    }
}

/// The All panel (Show = All): the 12 kinds of the Source, two columns of six, ending at row `bottom`; the values are
/// those of `v.values` (fetch mask 0xFFF).
// Cold (Show = All only): own section (fw memory.x).
#[inline(never)]
pub fn draw_all(f: &mut Frame, v: &MeasureView, bottom: i32) {
    let code = source_colour(v.ch);
    let top = (bottom + 1 - SHOWN_MAX as i32 * LINE_H).max(KEY_AREA.y0 + 1);
    draw_math_tag(f, v, top);
    for k in 0..12usize {
        let (x, y) = (READOUT_X + ALL_COL2 * (k / 6) as i32, top + LINE_H * (k % 6) as i32);
        if !f.rows_hit(y, y + LINE_H - 1) {
            continue;
        }
        let t = line(k, v.values.and_then(|vs| vs[k]), v.probe);
        slot_cell(f, t.as_str(), x, x + LINE_SLOT_W, y, code, palette::PANEL);
    }
}

/// Frequency counter (HDS300 manual HOR 'Counter On/Off'): the trigger source's frequency counter, one line at the top
/// right of the trace area (the cursor readout owns the top left, the measure readout the lower left), right-aligned,
/// "CH1 f:1.000kHz" in the source colour on the panel colour; '-' = no signal edges.
pub const COUNTER_ROWS: (i32, i32) = (KEY_AREA.y0 + 3, KEY_AREA.y0 + 3 + LINE_H - 1);

pub fn counter_line(ch: usize, milli_hz: Option<u64>) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(if ch & 1 == 0 { "CH1 f:" } else { "CH2 f:" });
    put_value(&mut t, milli_hz.map(Value::MilliHz), 1);
    t
}

// Cold (only with Counter on, one line): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn draw_counter(f: &mut Frame, ch: usize, milli_hz: Option<u64>) {
    let code = if ch & 1 == 0 { palette::CH1 } else { palette::CH2 };
    let t = counter_line(ch, milli_hz);
    text_cell(
        f,
        t.as_str(),
        KEY_AREA.x1 - 2 - text_width(t.as_str()),
        COUNTER_ROWS.0,
        code,
        palette::PANEL,
    );
}

/// The Hold = Mask readout "Mask <failed>/<tested>" on the counter's row (`COUNTER_ROWS`), right-aligned
/// ending 15 characters left of the right edge (the counter's lines are <= 14 characters), green while nothing failed,
/// red after.
pub fn mask_line(failed: u32, tested: u32) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str("Mask ");
    let _ = write_dec(&mut t, u64::from(failed), 0);
    let _ = t.write_str("/");
    let _ = write_dec(&mut t, u64::from(tested), 0);
    t
}

// Cold (only while Hold = Mask, one line): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn draw_mask(f: &mut Frame, failed: u32, tested: u32) {
    let code = if failed == 0 { palette::GREEN } else { palette::RED };
    let t = mask_line(failed, tested);
    let x = KEY_AREA.x1 - 2 - COUNTER_SLOT_W - text_width(t.as_str());
    text_cell(f, t.as_str(), x, COUNTER_ROWS.0, code, palette::PANEL);
}

/// "k/N" of the segment with 0-based index `sel` of `count` (the Segment item's value and the readout's head).
pub fn seg_of(sel: u8, count: u8) -> Text24 {
    let mut t = Text24::new();
    let _ = write_dec(&mut t, u64::from(sel) + 1, 0);
    let _ = t.write_str("/");
    let _ = write_dec(&mut t, u64::from(count), 0);
    t
}

/// A time of `ns` nanoseconds as us / ms / s with four significant digits at most (truncated): "0.000us" (ts[0]),
/// "12.50us", "1.234ms", "123.4ms", "5.000s", "8796s". Below 1 ms the unit is us, below 1 s ms, else s.
pub fn seg_time<W: core::fmt::Write>(w: &mut W, ns: u64) -> core::fmt::Result {
    use crate::text::{PREFIX_READOUT, SiStyle, si};
    use fpgamap::numfmt::Cut;
    let cut = Cut { digits: 4, round: false, full_int: 4, lo: -2, hi: 0 };
    si(
        w,
        ns.min(i64::MAX as u64) as i64,
        -9,
        "s",
        &SiStyle { cut, prefix: &PREFIX_READOUT, zero: crate::text::ZeroStyle::Engine },
    )
}

/// The segment state before the FPGA rows (fw `pass::screen::seg_sync`): the effective count of the shown
/// setup and the capacity (`SegShown::max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegPlan {
    /// Effective segment count of the shown setup (1 = segments inactive).
    pub count: u8,
    /// A started segmented record: the FPGA rows (SEG_COUNT, the shown segment's time) are read.
    pub started: bool,
    /// The capacity >= any effective count: the user Setup at the largest choice while HOR page 3 shows (the Segments
    /// item clamps and wraps at it), else the last one (at least `count`).
    pub max: u8,
}

/// The segment plan of `menu` for the shown setup (`running`, else `user`). None = nothing segmented and HOR
/// page 3 not shown (no work, no FPGA read).
pub fn seg_plan(
    menu: &crate::menu::Menu,
    user: &fpgamap::start::Setup,
    running: Option<fpgamap::start::Setup>,
) -> Option<SegPlan> {
    let page3 = menu
        .current()
        .is_some_and(|(m, page)| core::ptr::eq(m, &raw const crate::menu::HOR) && page == 2);
    let shown = running.unwrap_or(*user);
    let last = menu.segments();
    if shown.segments() == 0 && !page3 && last.count <= 1 {
        return None;
    }
    let count = if shown.segments() == 0 { 1 } else { shown.acq().segments().min(16) as u8 };
    let max = if page3 {
        fpgamap::start::Setup { seg_lp: fpgamap::user::SEG_CHOICE_MAX, ..*user }
            .acq()
            .segments()
            .min(16) as u8
    } else {
        last.max.max(count)
    };
    Some(SegPlan { count, started: running.is_some() && count > 1, max })
}

impl SegPlan {
    /// The shown segment state with the FPGA rows `(finished, k, ts_clocks)` (zeros unless `started`) of the idle STATUS
    /// read `held`.
    pub fn shown(
        self,
        held: bool,
        (finished, k, ts_clocks): (u8, u8, u64),
    ) -> crate::menu::SegShown {
        crate::menu::SegShown {
            count: self.count,
            max: self.max,
            held: self.started && held,
            finished,
            k,
            ts_clocks,
        }
    }
}

/// The segment readout: "Seg k/N" while the sequence fills (k = the segment being captured, 1-based), "k/N +t"
/// while held (t = ts[k], the time since segment 1's trigger). None while no segments are in use (N = 1).
pub fn seg_line(s: crate::menu::SegShown) -> Option<Text24> {
    if s.count <= 1 || (s.held && s.finished == 0) {
        return None;
    }
    let mut t = Text24::new();
    if s.held {
        t = seg_of(s.k, s.finished);
        let _ = t.write_str(" +");
        let _ = seg_time(&mut t, s.ts_clocks * crate::menu::SEG_CLOCK_NS);
    } else {
        let _ = t
            .write_str("Seg ")
            .and_then(|()| t.write_str(seg_of(s.finished.min(s.count - 1), s.count).as_str()));
    }
    Some(t)
}

/// The segment readout's row: the line below the counter's (`COUNTER_ROWS`).
pub const SEG_ROWS: (i32, i32) = (COUNTER_ROWS.0 + LINE_H, COUNTER_ROWS.1 + LINE_H);

// Cold (only with segments on, one line): own section like `draw_mask`.
#[inline(never)]
pub fn draw_seg(f: &mut Frame, s: crate::menu::SegShown) {
    let Some(t) = seg_line(s) else { return };
    text_cell(
        f,
        t.as_str(),
        KEY_AREA.x1 - 2 - text_width(t.as_str()),
        SEG_ROWS.0,
        palette::GREEN,
        palette::PANEL,
    );
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn mask_line_text_and_place() {
        assert_eq!(mask_line(3, 120).as_str(), "Mask 3/120");
        assert_eq!(mask_line(0, 0).as_str(), "Mask 0/0");
        let f = crate::tests::image(|b| draw_mask(b, 0, 7));
        let (r0, r1) = COUNTER_ROWS;
        let ink = |x: usize, y: usize| f.get(x, y) == palette::GREEN;
        assert!(
            (r0..=r1).any(|y| (150..KEY_AREA.x1 as usize).any(|x| ink(x, y as usize))),
            "top right, green"
        );
        let g = crate::tests::image(|b| draw_mask(b, 1, 7));
        assert!(
            (r0..=r1)
                .any(|y| (150..KEY_AREA.x1 as usize).any(|x| g.get(x, y as usize) == palette::RED)),
            "red after a fail"
        );
    }

    /// (count, held, finished, k, ts)
    fn shown(count: u8, held: bool, finished: u8, k: u8, ts_clocks: u64) -> crate::menu::SegShown {
        crate::menu::SegShown { count, max: 16, held, finished, k, ts_clocks }
    }

    #[test]
    fn seg_time_units_and_digits() {
        let t = |ns: u64| {
            let mut w = Text24::new();
            seg_time(&mut w, ns).unwrap();
            std::string::String::from(w.as_str())
        };
        let us = |digits: &str| std::format!("{digits}{}s", "μ");
        assert_eq!(t(0), us("0.000"));
        assert_eq!(t(8), us("0.008"));
        assert_eq!(t(1_234), us("1.234"));
        assert_eq!(t(12_500), us("12.50"));
        assert_eq!(t(999_999), us("999.9"));
        assert_eq!(t(1_000_000), "1.000ms");
        assert_eq!(t(123_456_789), "123.4ms");
        assert_eq!(t(1_000_000_000), "1.000s");
        assert_eq!(t(8_796_000_000_000), "8796s");
    }

    #[test]
    fn seg_line_filling_and_held() {
        assert!(seg_line(shown(1, false, 0, 0, 0)).is_none());
        assert_eq!(seg_line(shown(8, false, 0, 0, 0)).unwrap().as_str(), "Seg 1/8");
        assert_eq!(seg_line(shown(8, false, 7, 0, 0)).unwrap().as_str(), "Seg 8/8");
        assert_eq!(
            seg_line(shown(8, true, 8, 0, 0)).unwrap().as_str(),
            &std::format!("1/8 +0.000{}s", "μ")
        );
        // ts clocks of 8 ns: 125_000 clocks = 1 ms
        assert_eq!(seg_line(shown(16, true, 16, 15, 125_000)).unwrap().as_str(), "16/16 +1.000ms");
        // stopped mid-sequence: N = the finished segments
        assert_eq!(
            seg_line(shown(8, true, 3, 2, 8)).unwrap().as_str(),
            &std::format!("3/3 +0.064{}s", "μ")
        );
        assert!(seg_line(shown(8, true, 0, 0, 0)).is_none());
        assert_eq!(seg_of(2, 4).as_str(), "3/4");
    }

    #[test]
    fn seg_readout_places_below_the_counter_line() {
        let f = crate::tests::image(|b| draw_seg(b, shown(4, false, 1, 0, 0)));
        let (r0, r1) = SEG_ROWS;
        assert!(
            (r0..=r1).any(
                |y| (250..KEY_AREA.x1 as usize).any(|x| f.get(x, y as usize) == palette::GREEN)
            )
        );
        assert!(SEG_ROWS.0 > COUNTER_ROWS.1);
        let off = crate::tests::image(|b| draw_seg(b, shown(1, false, 0, 0, 0)));
        assert!(
            (0..crate::HEIGHT)
                .all(|y| (0..crate::WIDTH).all(|x| off.get(x, y) == crate::Code::KEY))
        );
    }

    #[test]
    fn counter_line_and_place() {
        assert_eq!(counter_line(0, Some(1_000_000)).as_str(), "CH1 f:1.000kHz");
        assert_eq!(counter_line(1, Some(10_000_000_000)).as_str(), "CH2 f:10.00MHz");
        assert_eq!(counter_line(1, None).as_str(), "CH2 f:-");
        let f = crate::tests::image(|b| draw_counter(b, 1, Some(123_456_789)));
        let (r0, r1) = COUNTER_ROWS;
        let ink = |x: usize, y: usize| f.get(x, y) == palette::CH2;
        assert!(
            (r0..=r1).any(|y| (250..KEY_AREA.x1 as usize).any(|x| ink(x, y as usize))),
            "top right, CH2 colour"
        );
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                let inside = (r0..=r1).contains(&(y as i32))
                    && x as i32 > KEY_AREA.x1 - 2 - 6 * 24
                    && (x as i32) < KEY_AREA.x1 - 1;
                assert!(
                    inside || f.get(x, y) == crate::Code::KEY,
                    "pixel {x},{y} outside the counter line"
                );
            }
        }
        // the longest line ("CH1 f:999.9MHz") stays right of a 16-char cursor readout line (top left)
        let widest =
            KEY_AREA.x1 - 2 - 6 * counter_line(0, Some(999_900_000_000)).as_str().len() as i32;
        assert!(widest > crate::cursor::COL_MIN + 2 + 6 * 16, "{widest}");
    }

    #[test]
    fn lines_use_the_manual_abbreviations_and_the_probe() {
        let want = ["Freq:1.000kHz", "Period:1.000ms", "Pk-pk:2.000V", "Mean:-50.00mV", "Rise:-"];
        assert_eq!(line(0, Some(Value::MilliHz(1_000_000)), 10).as_str(), want[0]);
        assert_eq!(line(1, Some(Value::Ps(1_000_000_000)), 10).as_str(), want[1]);
        assert_eq!(
            line(5, Some(Value::Uv(200_000)), 10).as_str(),
            want[2],
            "BNC 200 mV x 10X probe"
        );
        assert_eq!(line(6, Some(Value::Uv(-50_000)), 1).as_str(), want[3]);
        assert_eq!(line(8, None, 1).as_str(), want[4]);
        let all: [Kind; Kind::COUNT] = Kind::ALL;
        assert_eq!(crate::menu::MEASURE_TYPES.len(), Kind::COUNT);
        assert_eq!(all.len(), LABELS.len());
        assert_eq!(LABELS.len(), crate::menu::MEASURE_TYPES.len());
    }

    /// The Measure > Type list (MEASURE_TYPES, and MEASURE_LIST built from it) reads `TYPE_NAMES`; fresh, the readout label of a type is its list name.
    #[test]
    fn list_name_is_the_readout_name() {
        assert_eq!(crate::menu::MEASURE_TYPES, &TYPE_NAMES[..]);
        for (k, name) in TYPE_NAMES.iter().enumerate() {
            let label = line(k, None, 1);
            assert_eq!(label.as_str().strip_suffix(":-"), Some(*name), "type {k}");
        }
    }

    /// Every list entry fits the list's text room (x0 + 16..= x1 - 1 of the popup column) and every readout
    /// "<label>:<widest value>" fits a Stats cell (`STAT_SLOT_W`, narrower than `LINE_SLOT_W`).
    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn names_fit_the_list_and_the_readout_slots() {
        let (x0, x1) = crate::softkeys::box_cols(0);
        let room = (x1 - 1) - (x0 + 16) + 1;
        assert_eq!(room, 61);
        // the popup's entries: the types (menu::defs MEASURE_LIST is built from TYPE_NAMES), then "Clear all"
        for name in TYPE_NAMES.into_iter().chain(["Clear all"]) {
            assert!(text_width(name) <= room, "{name}: {} > {room}", text_width(name));
        }
        assert!(STAT_SLOT_W < LINE_SLOT_W);
        for (k, kind) in Kind::ALL.into_iter().enumerate() {
            // the widest value of the kind's unit: 4 digits, a two-letter unit, levels negative
            let widest = match as_value(k, 1) {
                Value::MilliHz(_) => Value::MilliHz(999_900_000_000),
                Value::Ps(_) => Value::Ps(999_900_000_000),
                Value::Uv(_) => Value::Uv(-999_900),
                Value::MilliDb(_) => Value::MilliDb(-99_990),
                Value::MilliDeg(_) => Value::MilliDeg(-180_000),
                Value::Permille(_) => Value::Permille(1000),
                Value::SignedPs(_) => Value::SignedPs(-999_900_000_000),
            };
            let t = line(k, Some(widest), 1);
            let value = t.as_str().split_once(':').unwrap().1;
            assert!(
                [
                    "999.9MHz",
                    "999.9ms",
                    "-999.9mV",
                    "-99.99dB",
                    "-180.0\u{b0}",
                    "-999.9ms",
                    "100.0%"
                ]
                .contains(&value),
                "{kind:?}: {value}"
            );
            assert!(
                text_width(t.as_str()) <= STAT_SLOT_W,
                "{kind:?} {}: {} > {STAT_SLOT_W}",
                t.as_str(),
                text_width(t.as_str())
            );
        }
    }

    /// `draw_stats` as before statsband (the one per-type pair guard, 5 texts formatted per touched band).
    fn draw_stats_pair_guard(
        f: &mut Frame,
        v: &MeasureView,
        st: &fpgamap::measure::Stats,
        bottom: i32,
    ) {
        let n = v.mask.count_ones().min(SHOWN_MAX) as i32;
        if n == 0 {
            return;
        }
        let code = source_colour(v.ch);
        let top = (bottom + 1 - 2 * n * LINE_H).max(KEY_AREA.y0 + 1);
        draw_math_tag(f, v, top);
        let x0 = KEY_AREA.x0 + 3;
        for (i, (k, _)) in chosen(v.mask).take(SHOWN_MAX as usize).enumerate() {
            let y = top + 2 * LINE_H * i as i32;
            if !f.rows_hit(y, y + 2 * LINE_H - 1) {
                continue;
            }
            let s = st.kind(k);
            let mut put = |col: usize, row: i32, t: Text24| {
                let x = x0 + STAT_COLS[col];
                slot_cell(
                    f,
                    t.as_str(),
                    x,
                    x + STAT_SLOT_W,
                    y + row * LINE_H,
                    code,
                    palette::PANEL,
                );
            };
            put(0, 0, stat_text(LABELS[k.min(LABELS.len() - 1)], k, s.cur, v.probe));
            let mut c = Text24::new();
            let _ = c.write_str("n:").and_then(|()| write_dec(&mut c, u64::from(s.count), 1));
            put(1, 0, c);
            put(0, 1, stat_text("avg", k, s.mean(), v.probe));
            put(1, 1, stat_text("min", k, (s.count > 0).then_some(s.min), v.probe));
            put(2, 1, stat_text("max", k, (s.count > 0).then_some(s.max), v.probe));
        }
    }

    /// Statsband the per-line guards change no band image (1 and 6 types, all 30 bands, Math tag, with and
    /// without finished runs).
    #[test]
    fn stats_per_line_guard_renders_the_pair_guard_bands_unchanged() {
        let mut st = fpgamap::measure::Stats::new();
        let mut vals = [None; Kind::COUNT];
        for i in 0..5i64 {
            for (k, slot) in vals.iter_mut().enumerate() {
                *slot = Some(Value::Uv(100_000 * (i + 1) * (k as i64 + 1)));
            }
            st.push(&vals);
        }
        st.latch_shown();
        let empty = fpgamap::measure::Stats::new();
        let mut cases = 0;
        for (mask, name) in
            [(1u16 << 0, "1 type"), (0b11_1111, "6 types"), (1 << 3 | 1 << 8, "2 types")]
        {
            for ch in [0, 1, fpgamap::measure::SOURCE_MATH] {
                for bottom in [208, 200, 218] {
                    for s in [&st, &empty] {
                        let v = MeasureView { mask, ch, values: Some(&vals), probe: 10 };
                        let old = crate::tests::image(|b| draw_stats_pair_guard(b, &v, s, bottom));
                        let new = crate::tests::image(|b| draw_stats(b, &v, s, bottom));
                        assert!(
                            old.as_bytes() == new.as_bytes(),
                            "{name} ch {ch} bottom {bottom}: band images differ"
                        );
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 3 * 3 * 3 * 2);
    }

    #[test]
    fn stats_and_all_panels_draw_inside_their_rows() {
        let mut st = fpgamap::measure::Stats::new();
        let mut a = [None; Kind::COUNT];
        a[0] = Some(Value::MilliHz(1_000_000));
        st.push(&a);
        let view = MeasureView { mask: 0b11_1111, ch: 0, values: Some(&a), probe: 1 };
        let f = crate::tests::image(|b| draw_stats(b, &view, &st, 208));
        let (r0, r1) = rows_lines(208, STATS_LINES);
        assert_eq!(r1 - r0 + 1, STATS_LINES * LINE_H, "six types x two lines");
        let ink = |f: &crate::Image, y: i32| (0..320).any(|x| f.get(x, y as usize) == palette::CH1);
        assert!(
            (r0..r0 + LINE_H).any(|y| ink(&f, y)) && (r1 - LINE_H..=r1).any(|y| ink(&f, y)),
            "first and last line drawn"
        );
        for y in 0..crate::HEIGHT as i32 {
            if y < r0 || y > r1 {
                assert!(
                    (0..320).all(|x| f.get(x, y as usize) == crate::Code::KEY),
                    "row {y} outside rows_lines()"
                );
            }
        }
        let g = crate::tests::image(|b| draw_all(b, &MeasureView { mask: 0xFFF, ..view }, 208));
        let (a0, a1) = rows(208);
        for y in 0..crate::HEIGHT as i32 {
            if y < a0 || y > a1 {
                assert!(
                    (0..320).all(|x| g.get(x, y as usize) == crate::Code::KEY),
                    "row {y} outside rows()"
                );
            }
        }
        assert!(
            (a0..a0 + LINE_H).any(|y| ink(&g, y)) && (a1 - LINE_H..=a1).any(|y| ink(&g, y)),
            "six rows in two columns"
        );
        assert!(
            (KEY_AREA.x0 + 3 + ALL_COL2..KEY_AREA.x0 + 3 + 2 * ALL_COL2)
                .any(|x| (a0..=a1).any(|y| g.get(x as usize, y as usize) == palette::CH1)),
            "second column"
        );
        assert_eq!(stat_text("avg", 0, Some(1_000_000), 1).as_str(), "avg:1.000kHz");
        assert_eq!(stat_text("min", 6, None, 1).as_str(), "min:-");
        assert_eq!(
            stat_text("max", 5, Some(200_000), 10).as_str(),
            "max:2.000V",
            "probe factor at display"
        );
    }

    /// The host mask columns `panel_cols` hold every pixel each Show panel draws; the slot fill reaches the last column.
    #[test]
    fn panel_cols_cover_every_show_panel() {
        let mut st = fpgamap::measure::Stats::new();
        let mut a = [None; Kind::COUNT];
        a[0] = Some(Value::MilliHz(1_000_000));
        st.push(&a);
        let view = MeasureView { mask: 0b11_1111, ch: 0, values: Some(&a), probe: 1 };
        let all = MeasureView { mask: 0xFFF, ..view };
        let panels = [
            (1u8, crate::tests::image(|b| draw(b, &view, 208))),
            (2, crate::tests::image(|b| draw_stats(b, &view, &st, 208))),
            (3, crate::tests::image(|b| draw_all(b, &all, 208))),
        ];
        for (show, g) in panels {
            let (c0, c1) = panel_cols(show);
            let mut cols = (0..crate::WIDTH as i32)
                .filter(|&x| (0..crate::HEIGHT).any(|y| g.get(x as usize, y) != crate::Code::KEY));
            let first = cols.next();
            let last = cols.next_back();
            assert_eq!(
                first,
                Some(c0 + 3),
                "Show {show}: first drawn column vs panel_cols {c0}..={c1}"
            );
            // `slot_cell` fills the whole slot, so the ink ends exactly on the last column;
            // `panel_cols` is the slot bound the host mask must cover.
            assert_eq!(last, Some(c1), "Show {show}: last drawn column vs panel_cols {c0}..={c1}");
        }
    }

    /// The Math source reads green with a "Math" tag at the right of the first line, in all three panels; the
    /// channels' panels carry no tag and keep the channel colour.
    #[test]
    fn math_source_is_green_with_a_math_tag() {
        let math = fpgamap::measure::SOURCE_MATH;
        let st = fpgamap::measure::Stats::new();
        let tag_x = KEY_AREA.x1 - 2 - 6 * MATH_TAG.len() as i32;
        let tag_ink = |f: &crate::Image, y0: i32| {
            (tag_x..KEY_AREA.x1)
                .any(|x| (y0..y0 + LINE_H).any(|y| f.get(x as usize, y as usize) == palette::GREEN))
        };
        let left_ink = |f: &crate::Image, colour| {
            (KEY_AREA.x0 + 3..KEY_AREA.x0 + 40)
                .any(|x| (19..220).any(|y| f.get(x as usize, y as usize) == colour))
        };
        for (name, draw_panel) in [
            (
                "lines",
                (|f: &mut Frame, v: &MeasureView| draw(f, v, 208)) as fn(&mut Frame, &MeasureView),
            ),
            ("all", |f: &mut Frame, v: &MeasureView| draw_all(f, v, 208)),
        ] {
            let v = MeasureView { mask: 1 << 0 | 1 << 5, ch: math, values: None, probe: 1 };
            let f = crate::tests::image(|b| draw_panel(b, &v));
            let first_row =
                if name == "lines" { 209 - 2 * LINE_H } else { 209 - SHOWN_MAX as i32 * LINE_H };
            assert!(tag_ink(&f, first_row), "{name}: Math tag on the first line");
            assert!(
                left_ink(&f, palette::GREEN)
                    && !left_ink(&f, palette::CH1)
                    && !left_ink(&f, palette::CH2),
                "{name}: green lines"
            );
            let c = MeasureView { ch: 0, ..v };
            let g = crate::tests::image(|b| draw_panel(b, &c));
            assert!(
                !tag_ink(&g, first_row)
                    && left_ink(&g, palette::CH1)
                    && !left_ink(&g, palette::GREEN),
                "{name}: CH1 untagged"
            );
        }
        let v = MeasureView { mask: 1 << 0, ch: math, values: None, probe: 1 };
        let f = crate::tests::image(|b| draw_stats(b, &v, &st, 208));
        assert!(tag_ink(&f, 209 - 2 * LINE_H), "stats: Math tag on the first line");
    }

    #[test]
    fn draws_one_line_per_chosen_type_above_bottom() {
        let v = MeasureView { mask: 1 << 0 | 1 << 5, ch: 1, values: None, probe: 1 };
        let f = crate::tests::image(|b| draw(b, &v, 208));
        let ink = |y0: i32, y1: i32| {
            (y0..=y1).any(|y| {
                (KEY_AREA.x0 + 3..KEY_AREA.x0 + 40)
                    .any(|x| f.get(x as usize, y as usize) == palette::CH2)
            })
        };
        assert!(ink(185, 196) && ink(197, 208), "two lines in CH2 colour ending at row 208");
        assert!(!ink(170, 184) && !ink(209, 219), "nothing outside");
        let all = MeasureView { mask: 0xFFF, ch: 1, values: None, probe: 1 };
        let full = crate::tests::image(|b| draw(b, &all, 208));
        let (r0, r1) = rows(208);
        assert!(r1 - r0 + 1 >= SHOWN_MAX as i32 * LINE_H);
        for y in 0..crate::HEIGHT as i32 {
            if y < r0 || y > r1 {
                assert!(
                    (0..320).all(|x| full.get(x, y as usize) == crate::Code::KEY),
                    "row {y} outside rows()"
                );
            }
        }
        let g = crate::tests::image(|b| draw(b, &MeasureView::OFF, 208));
        assert!(
            !(0..240).any(|y| (0..320).any(|x| g.get(x, y) == palette::CH1)),
            "mask 0 draws nothing"
        );
    }

    /// The Trend labels show the first chosen type's statistics max / min (levels at the probe tip), none
    /// before a value; drawn in the lane-1 colour at the top right.
    #[test]
    fn trend_labels_show_stats_max_and_min() {
        let mut st = fpgamap::measure::Stats::new();
        assert!(trend_labels(5, &st, 1).is_none());
        let mut all = [None; Kind::COUNT];
        for uv in [200_000, 1_000_000, -300_000] {
            all[5] = Some(Value::Uv(uv));
            st.push(&all);
        }
        let (hi, lo) = trend_labels(5, &st, 10).unwrap();
        assert_eq!((hi.as_str(), lo.as_str()), ("Mx:10.00V", "Mn:-3.000V"));
        let f = crate::tests::image(|b| draw_trend_labels(b, 1 << 5 | 1 << 7, &st, 10));
        assert!(
            (TREND_ROWS.0..=TREND_ROWS.1)
                .any(|y| (200..KEY_AREA.x1).any(|x| f.get(x as usize, y as usize) == palette::CH2))
        );
        let g = crate::tests::image(|b| draw_trend_labels(b, 0, &st, 10));
        assert!(
            !(0..240).any(|y| (0..320).any(|x| g.get(x, y) == palette::CH2)),
            "mask 0 draws nothing"
        );
    }

    /// Skipping the formatting of lines outside a band leaves every one of the 30 band images as before.
    /// The FNV-1a hashes of the three panels' whole images were taken from the unguarded drawing (tree).
    #[test]
    fn band_images_are_unchanged_by_the_row_guard() {
        let fnv = |img: &crate::Image| {
            img.as_bytes().iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3)
            })
        };
        let mut vals = [Some(Value::Uv(1_234_567)); Kind::COUNT];
        vals[3] = None;
        let mut st = fpgamap::measure::Stats::new();
        for i in 0..4 {
            vals[0] = Some(Value::Uv(100_000 * i));
            st.push(&vals);
        }
        let mask = 1 << 0 | 1 << 3 | 1 << 5;
        let v = MeasureView { mask, ch: 1, values: Some(&vals), probe: 10 };
        let h = [
            fnv(&crate::tests::image(|b| draw(b, &v, 200))),
            fnv(&crate::tests::image(|b| draw_stats(b, &v, &st, 200))),
            fnv(&crate::tests::image(|b| draw_all(b, &v, 200))),
        ];
        assert_eq!(h, GOLD);
    }
    /// FACE_S slots: taken from the guarded drawing. Retaken at (readout labels = the type names) and at
    /// (FACE_S "V" advance 8: V-ending values right-aligned 1 px further left; Stats cell 77) and at (face H1: new S glyph shapes and advances).
    const GOLD: [u64; 3] = [0x07d54201603ea18f, 0xa783bcf23e6ae97f, 0x1d73cb1501f6aab5];
}
