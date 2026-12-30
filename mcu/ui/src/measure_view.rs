//! Automatic measurement readout: MEASURE -> F1, Measure ON/OFF, Source, Type + Add/Del; the chosen
//! types are listed at the lower left of the screen. One line per chosen type in measurement-type
//! order, "<label>:<value>" in the source channel colour on the panel colour, stacked up from
//! `bottom`. A label is the type's name in the Measure > Type list (`TYPE_NAMES`, one name per type
//! on list and readout).

use crate::band_work::BandWork;
use crate::draw::{KEY_AREA, slot_cell, text_cell, text_width};
use crate::quantity::{LabelBuf, chrome_raised, chrome3};
use crate::text::eng;
use crate::text::{Text24, write_dec};
use crate::{Frame, carbon};
use core::fmt::Write as _;
use scope_core::channel::ChannelId;
use scope_core::measure::{Kind, LevelUnit, Source, Value};
use scope_core::num::pow10;
use scope_core::user::Probe;

mod bode_label;

pub use scope_core::measure::{TYPE_NAMES, chosen};
/// At most this many types are chosen (manual: up to 6 shown at the lower left): the model's limit,
/// one definition (`scope_core::user::SHOWN_MAX`).
pub use scope_core::user::SHOWN_MAX;
/// The readout label per measurement type (Kind::ALL order): the type's name.
pub const LABELS: [&str; Kind::COUNT] = TYPE_NAMES;
const LINE_H: i32 = crate::draw::CELL_H;
/// The pen column of the readout at the lower left (the panel starts at the key area left edge + 2,
/// the text 1 px in).
pub(crate) const READOUT_X: i32 = KEY_AREA.x0 + 3;
/// Slot width of one readout line (On / All panels): the value ends here.
pub(crate) const LINE_SLOT_W: i32 = 6 * 14;
/// Slot width of one Stats cell (the cells start 80 px apart; 3 px pen gap, and a value ending in
/// the S face's "V" ends its pen on V's blank right bearing, so >= 4 blank ink columns separate two
/// cells).
pub(crate) const STAT_SLOT_W: i32 = 77;

/// Where the readout stands above its last row, and how its lines (Show = On / All) are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Columns of up to six lines at the left edge.
    LowerLeft,
    /// Columns of up to four lines, right of the letters of the voltage lines: they stay below the
    /// peak table with the range text, also above an open menu.
    BesideLetters,
}

impl Place {
    /// The FFT view (`fft`) has texts at both sides above the readout.
    pub const fn of(fft: bool) -> Place {
        if fft { Place::BesideLetters } else { Place::LowerLeft }
    }

    /// The pen column of the first column.
    const fn x(self) -> i32 {
        match self {
            Place::LowerLeft => READOUT_X,
            Place::BesideLetters => READOUT_X + 10,
        }
    }

    /// Lines of one full column.
    pub(crate) const fn column_lines(self) -> i32 {
        match self {
            Place::LowerLeft => SHOWN_MAX as i32,
            Place::BesideLetters => 4,
        }
    }

    /// Distance of two columns.
    const fn column_pitch(self) -> i32 {
        match self {
            Place::LowerLeft => 100,
            Place::BesideLetters => LINE_SLOT_W + 3,
        }
    }

    /// Columns that hold every type in full columns.
    const fn columns(self) -> i32 {
        scope_core::user::SINGLE_KINDS as i32 / self.column_lines()
    }

    /// Text lines of the readout of `types` chosen types with `show`: 0 = nothing drawn (Show Off /
    /// no type), Stats two per type, On / All one per type up to a full column.
    pub(crate) fn lines(self, show: u8, types: u32) -> i32 {
        match show {
            0 => 0,
            2 => 2 * types.min(SHOWN_MAX) as i32,
            _ => (types as i32).min(self.column_lines()),
        }
    }
}

/// What the readout shows.
#[derive(Clone, Copy, Debug)]
pub struct MeasureView<'a> {
    /// Chosen types, bit k = Kind::ALL[k]; 0 = readout off.
    pub mask: u32,
    /// Math is green, tagged "Math" at the right.
    pub ch: Source,
    /// The source's last values per type (None = '-': no edges / no complete interval / channel
    /// off); None = all '-'.
    pub values: Option<&'a [Option<Value>; Kind::COUNT]>,
    /// The unit of the source's levels (a channel's are measured at the BNC, shown at the probe
    /// tip).
    pub unit: LevelUnit,
    pub place: Place,
    /// Text lines (`main_screen::left_texts`): On / All those of a column, Stats two per type; 0 =
    /// nothing drawn.
    pub lines: i32,
}

impl MeasureView<'_> {
    pub const OFF: MeasureView<'static> = MeasureView {
        mask: 0,
        ch: Source::CH1,
        values: None,
        unit: LevelUnit::Probe(Probe::X1),
        place: Place::LowerLeft,
        lines: 0,
    };
}

/// The readout ink of Source `source`: CH1 yellow, CH2 light blue, Math green (the channel colours
/// stay the channels').
fn source_colour(source: Source) -> crate::Code {
    match source {
        Source::Channel(ChannelId::Ch1) => carbon::CH1,
        Source::Math => carbon::GREEN,
        Source::Channel(ChannelId::Ch2) => carbon::CH2,
    }
}

/// Pixels a tag (text and gap) takes at the panel's right edge: the Math tag, the widest, and "+N"
/// (`text_width(MATH_TAG)` is below it).
const MATH_TAG_PX: i32 = 28;
// every panel (the widest: Stats at the lower left, All beside the letters) ends left of the tag
const _: () = {
    let last = KEY_AREA.x1 - 2 - MATH_TAG_PX;
    assert!(panel_cols(2, Place::LowerLeft).1 <= last);
    assert!(panel_cols(3, Place::BesideLetters).1 <= last);
};

/// The top row of the panel ending at `bottom` (clipped to the key area). Draws the tags at the
/// panel's right edge: "Math" on the first line when that is the source, "+N" on the last line when
/// N of the chosen types have no place among the `room` types the panel holds.
fn panel_top(f: &mut Frame, v: &MeasureView, bottom: i32, room: usize) -> i32 {
    let top = (bottom + 1 - v.lines * LINE_H).max(KEY_AREA.y0 + 1);
    let mut tag = |text: &str, y| {
        let x = KEY_AREA.x1 - 2 - text_width(text);
        text_cell(f, text, x, y, source_colour(v.ch), carbon::SURFACE);
    };
    if v.ch == Source::Math {
        tag(MATH_TAG, top);
    }
    let left_out = v.mask.count_ones().saturating_sub(room as u32);
    if left_out > 0 {
        let mut t = Text24::new();
        let _ = t.write_char('+');
        let _ = write_dec(&mut t, u64::from(left_out), 1);
        tag(t.as_str(), bottom + 1 - LINE_H);
    }
    top
}

/// The Source tag of the Math stream in the readout panels.
pub const MATH_TAG: &str = "Math";

/// One value as text ("1.000kHz", "-"): levels at the probe tip, those of AxB with 3 digits
/// ("2.00W": "V^2" leaves no room for a fourth in a Stats cell). A level of the other form than
/// `unit` (stored before the Math choice changed) reads "-".
pub(crate) fn put_value(t: &mut Text24, v: Option<Value>, unit: LevelUnit) {
    let (n, exp, unit) = match v {
        Some(Value::MilliHz(f)) => (f.min(i64::MAX as u64) as i64, -3, "Hz"),
        Some(Value::Ps(p)) => (p.min(i64::MAX as u64) as i64, -12, "s"),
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
        Some(Value::PowerFactor(m)) => {
            let _ = fixed(t, m, 2, "");
            return;
        }
        Some(Value::NanoVa(n)) => {
            let _ = chrome3(t, n, -9, "VA");
            return;
        }
        Some(Value::SignedPs(p)) => (p, -12, "s"),
        Some(Value::Uv(u)) if let LevelUnit::Probe(p) = unit => {
            (u.saturating_mul(i64::from(p.factor())), -6, unit.text())
        }
        Some(Value::Product(n)) if !matches!(unit, LevelUnit::Probe(_)) => {
            let _ = chrome3(t, n, -9, unit.text());
            return;
        }
        None | Some(Value::Uv(_) | Value::Product(_)) => {
            let _ = t.write_str("-");
            return;
        }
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
        put_value(&mut t, Some(Value::Permille(250)), LevelUnit::Probe(Probe::X10));
        assert_eq!(t.as_str(), "25.0%");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Permille(1000)), LevelUnit::Probe(Probe::X10));
        assert_eq!(t.as_str(), "100.0%");
        assert_eq!(as_value(15, 750, LevelUnit::Probe(Probe::X1)), Value::Permille(750));
    }

    /// Apparent power reads in VA, the power factor as a plain ratio with two decimals.
    #[test]
    fn power_kinds_read_in_va_and_as_a_ratio() {
        let text = |kind: Kind, raw| {
            let mut t = Text24::new();
            put_value(&mut t, Some(as_value(kind.index(), raw, LevelUnit::Watt)), LevelUnit::Watt);
            t
        };
        assert_eq!(text(Kind::Apparent, 2_000_000_000).as_str(), "2.00VA");
        assert_eq!(text(Kind::Apparent, 1_500_000).as_str(), "1.50mVA");
        assert_eq!(text(Kind::PowerFactor, 984).as_str(), "0.98");
        assert_eq!(text(Kind::PowerFactor, -1000).as_str(), "-1.00");
        assert_eq!(text(Kind::PowerFactor, -4).as_str(), "0.00");
    }

    /// Every level kind of AxB reads in the unit of the two probes and fits its Stats cell at the
    /// widest value; a value of the other form reads '-'.
    #[test]
    fn product_levels_read_in_their_unit_and_fit() {
        let volt = LevelUnit::Probe(Probe::X1);
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Product(2_000_000_000)), LevelUnit::Watt);
        assert_eq!(t.as_str(), "2.00W");
        for (v, unit) in [(Value::Product(1), volt), (Value::Uv(1), LevelUnit::Watt)] {
            let mut t = Text24::new();
            put_value(&mut t, Some(v), unit);
            assert_eq!(t.as_str(), "-", "{v:?} in {unit:?}");
        }
        for unit in [LevelUnit::Watt, LevelUnit::SquareVolt, LevelUnit::SquareAmpere] {
            for kind in Kind::ALL.into_iter().filter(|k| k.is_level()) {
                let signed = matches!(kind, Kind::Min | Kind::Max | Kind::Mean);
                for label in [LABELS[kind.index()], "avg", "min", "max", "Mx", "Mn"] {
                    // 8.88, 88.8 and 888 of every prefix from u to M, and 8.88 G
                    for x in (1..17).map(|e| 888 * 10i64.pow(e)) {
                        let x = if signed { -x } else { x };
                        let t = stat_text(label, kind.index(), Some(x), unit);
                        assert!(t.as_str().ends_with(unit.text()), "{}", t.as_str());
                        let w = text_width(t.as_str());
                        assert!(w <= STAT_SLOT_W, "{}: {w} px", t.as_str());
                    }
                }
            }
        }
        // only a text that does not fit gets shorter
        for (kind, nano, text) in [
            (Kind::PkPk, 88_800_000, "Pk-pk:88mV^2"),
            (Kind::PkPk, 888_000_000, "Pk-pk:888mV^2"),
            (Kind::PkPk, 8_880_000_000, "Pk-pk:8.88V^2"),
            (Kind::Mean, 888_000_000, "Mean:888mV^2"),
            (Kind::Mean, -888_000_000, "Mean:-0.88V^2"),
            (Kind::Mean, -888_000, "Mean:-0.8mV^2"),
            (Kind::Mean, 0, "Mean:0.00V^2"),
        ] {
            let k = kind.index();
            let t = stat_text(LABELS[k], k, Some(nano), LevelUnit::SquareVolt);
            assert_eq!(t.as_str(), text);
        }
    }

    #[test]
    fn current_probe_levels_read_in_amperes() {
        // 2.5 mV at the BNC of a 10 mV/A probe (factor 100): 250 mA
        let amps = Probe::of_option(3);
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Uv(2_500)), LevelUnit::Probe(amps));
        assert_eq!(t.as_str(), "250.0mA");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::Uv(2_500)), LevelUnit::Probe(Probe::X10));
        assert_eq!(t.as_str(), "25.00mV");
        let mut t = Text24::new();
        put_value(&mut t, Some(Value::MilliHz(1000)), LevelUnit::Probe(amps));
        assert_eq!(t.as_str(), "1.000Hz", "non-level values keep their unit");
    }
}

/// `milli` / 1000 with `decimals` (1 or 2) fraction digits, rounded half away from zero, e.g.
/// "-6.02dB", "45.0\u{b0}".
fn fixed(t: &mut Text24, milli: i64, decimals: u32, unit: &str) -> core::fmt::Result {
    let div = pow10(3 - decimals);
    let q = (milli.unsigned_abs() + div / 2) / div;
    crate::text::fixed(t, milli < 0 && q != 0, q, decimals)?;
    t.write_str(unit)
}

/// One readout line, e.g. "Freq:1.000kHz", "Pk-pk:2.000V", "Rise:-".
pub fn line(k: usize, v: Option<Value>, unit: LevelUnit) -> LabelBuf {
    labelled(LABELS[k.min(LABELS.len() - 1)], v, unit)
}

/// `label` + ':' and the value, apart.
fn labelled(label: &str, v: Option<Value>, unit: LevelUnit) -> LabelBuf {
    let mut t = LabelBuf::new();
    // Plain writes, no write!: core::fmt::write sits in slow flash.
    let _ = t.label_colon(label);
    put_value(t.value(), v, unit);
    t
}

/// The raw statistics number of type `k` (scope_core::measure::raw) as its `Value`. Every `Kind` is
/// named: a kind added to `Kind::ALL` stops the build here (no volts by default).
// Use: Stats panel only.
#[inline(never)]
fn as_value(k: usize, x: i64, unit: LevelUnit) -> Value {
    let Some(kind) = Kind::ALL.get(k) else {
        return Value::Uv(x);
    };
    match kind {
        Kind::Freq => Value::MilliHz(x.max(0) as u64),
        Kind::Period | Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth => {
            Value::Ps(x.max(0) as u64)
        }
        Kind::Gain => Value::MilliDb(x),
        Kind::Phase => Value::MilliDeg(x),
        Kind::Delay => Value::SignedPs(x),
        Kind::Duty => Value::Permille(x),
        Kind::Apparent => Value::NanoVa(x),
        Kind::PowerFactor => Value::PowerFactor(x),
        Kind::Amp | Kind::Min | Kind::Max | Kind::PkPk | Kind::Mean | Kind::Rms => match unit {
            LevelUnit::Probe(_) => Value::Uv(x),
            _ => Value::Product(x),
        },
    }
}

/// A Stats-panel cell, e.g. "avg:1.000kHz" (`x` None = "-"). A level of AxB that is wider than the
/// cell loses digits until it fits ("Pk-pk:88mV^2", "Mean:-0.88V^2").
// Use: Stats panel only.
fn stat_text(label: &str, k: usize, x: Option<i64>, unit: LevelUnit) -> LabelBuf {
    let v = x.map(|x| as_value(k, x, unit));
    let mut t = labelled(label, v, unit);
    if let Some(Value::Product(n)) = v {
        for digits in [3, 2] {
            if text_width(t.as_str()) <= STAT_SLOT_W {
                break;
            }
            t = LabelBuf::new();
            let _ = t.label_colon(label);
            let _ = chrome_raised(t.value(), n, -9, unit.text(), digits);
        }
    }
    t
}

/// Screen rows any readout ending at `bottom` can touch (SHOWN_MAX lines): the dirty range of a
/// value change.
pub const fn rows(bottom: i32) -> (i32, i32) {
    rows_lines(bottom, SHOWN_MAX as i32)
}

/// Screen rows of a panel of `lines` text lines ending at `bottom` (the Stats panel has two per
/// type).
pub const fn rows_lines(bottom: i32, lines: i32) -> (i32, i32) {
    let top = bottom + 1 - lines * LINE_H;
    (if top < KEY_AREA.y0 + 1 { KEY_AREA.y0 + 1 } else { top }, bottom)
}

/// Draw one line per type (Show = On / All) in the columns of `v.place`, as many types as they hold
/// with `v.lines` lines; a full column ends at row `bottom` (inclusive).
pub fn draw(f: &mut Frame, v: &MeasureView, bottom: i32, work: impl BandWork) {
    if v.lines <= 0 {
        return;
    }
    let code = source_colour(v.ch);
    let room = (v.lines * v.place.columns()) as usize;
    let top = panel_top(f, v, bottom, room);
    for (i, (k, _)) in chosen(v.mask).enumerate() {
        if i >= room {
            break;
        }
        let (column, row) = (i as i32 / v.lines, i as i32 % v.lines);
        let (x, y) = (v.place.x() + v.place.column_pitch() * column, top + LINE_H * row);
        if !f.rows_hit(y, y + LINE_H - 1) {
            continue; // no formatting for a line outside this band
        }
        let t = work.format(|| line(k, v.values.and_then(|vs| vs[k]), v.unit));
        slot_cell(f, t.parts(), x, x + LINE_SLOT_W, y, code, carbon::SURFACE);
    }
}

/// The Trend lane's labels (top right of the trace area, where the FFT label sits: the two never
/// show together): line 1 "Mx:<max>", line 2 "Mn:<min>" of the first chosen type `k`, in the lane-1
/// colour (CH2's). None = no statistics.
// Use: Trend only.
#[inline(never)]
pub fn trend_labels(
    k: usize,
    st: &scope_core::measure::Stats,
    unit: LevelUnit,
) -> Option<(LabelBuf, LabelBuf)> {
    let s = st.kind(k);
    let (min, max) = (s.min()?, s.max()?);
    Some((stat_text("Mx", k, Some(max), unit), stat_text("Mn", k, Some(min), unit)))
}

/// Rows of the Trend labels (the dirty range of a statistics change).
pub const TREND_ROWS: (i32, i32) = (TREND_TOP, TREND_TOP + 2 * LINE_H - 1);
const TREND_TOP: i32 = 33;

/// Draws the Trend labels of the first chosen type of `mask` (nothing for mask 0 or no statistics).
// Use: Trend only.
#[inline(never)]
pub fn draw_trend_labels(
    f: &mut Frame,
    mask: u32,
    st: &scope_core::measure::Stats,
    unit: LevelUnit,
    work: impl BandWork,
) {
    if mask == 0 || !f.rows_hit(TREND_ROWS.0, TREND_ROWS.1) {
        return;
    }
    let labels = work.format(|| trend_labels(mask.trailing_zeros() as usize, st, unit));
    let Some((hi, lo)) = labels else { return };
    crate::draw::label_block(
        f,
        KEY_AREA.x1 - 3,
        TREND_ROWS,
        TREND_TOP + crate::draw::CELL_BASE,
        (&[hi.parts().0, lo.parts().0], &[hi.parts().1, lo.parts().1]),
        carbon::CH2,
    );
}

/// Draws the label of the Bode plot on the first row of the Trend labels, in the plot's colour:
/// "Bode 23/50" (points done / points), after the end "Bode 100Hz-100kHz".
#[inline(never)]
pub fn draw_bode_label(f: &mut Frame, label: scope_core::bode::Label, work: impl BandWork) {
    let rows = (TREND_TOP, TREND_TOP + LINE_H - 1);
    if !f.rows_hit(rows.0, rows.1) {
        return;
    }
    let t = work.format(|| bode_label::bode_label_text(label));
    crate::draw::label_block(
        f,
        KEY_AREA.x1 - 3,
        rows,
        TREND_TOP + crate::draw::CELL_BASE,
        (&["Bode "], &[t.as_str()]),
        carbon::ORANGE,
    );
}

/// Columns (x0, x1 inclusive) the measure panel's cells at `place` reach for `Show` = `show` (1 On,
/// 2 Stats, 3 All); a cell is `slot_cell` x..x + slot width - 1. Stats has three cells at
/// `STAT_COLS`, On and All the columns of the place (On fills them all with few lines). The host
/// scope check masks the panel values (the SETUP? read-back does not carry them) over
/// these columns.
pub const fn panel_cols(show: u8, place: Place) -> (i32, i32) {
    let right = match show {
        2 => STAT_COLS[2] + STAT_SLOT_W,
        _ => (place.columns() - 1) * place.column_pitch() + LINE_SLOT_W,
    };
    (KEY_AREA.x0, place.x() + right - 1)
}

/// Stats panel lines: two per chosen type (current + count, then avg / min / max).
pub const STATS_LINES: i32 = 2 * SHOWN_MAX as i32;
/// Column offsets (px from the panel's left edge) of the Stats panel's three cells.
pub(crate) const STAT_COLS: [i32; 3] = [0, 80, 160];

/// The Stats panel (Show = Stats): per chosen type of the Source, line 1 "<label>:<current>
/// n:<count>", line 2 "avg:<mean> min:<min> max:<max>" over the finished runs since the last reset;
/// ending at row `bottom`.
// Use: Show = Stats only.
#[inline(never)]
pub fn draw_stats(
    f: &mut Frame,
    v: &MeasureView,
    st: &scope_core::measure::Stats,
    bottom: i32,
    work: impl BandWork,
) {
    if v.lines <= 0 {
        return;
    }
    let code = source_colour(v.ch);
    let room = v.lines as usize / 2;
    let top = panel_top(f, v, bottom, room);
    let x0 = v.place.x();
    for (i, (k, _)) in chosen(v.mask).take(room).enumerate() {
        let y = top + 2 * LINE_H * i as i32;
        // Each line has its own row guard (line 1 = 2 texts, line 2 = 3 texts): a band holding one
        // line does not format the other's texts
        let (hit1, hit2) =
            (f.rows_hit(y, y + LINE_H - 1), f.rows_hit(y + LINE_H, y + 2 * LINE_H - 1));
        if !hit1 && !hit2 {
            continue;
        }
        let s = st.kind(k);
        let mut put = |col: usize, row: i32, t: LabelBuf| {
            let x = x0 + STAT_COLS[col];
            slot_cell(f, t.parts(), x, x + STAT_SLOT_W, y + row * LINE_H, code, carbon::SURFACE);
        };
        if hit1 {
            put(
                0,
                0,
                work.format(|| stat_text(LABELS[k.min(LABELS.len() - 1)], k, s.cur(), v.unit)),
            );
            let mut c = LabelBuf::new();
            let _ = c.label("n:").and_then(|()| write_dec(c.value(), u64::from(s.count), 1));
            put(1, 0, c);
        }
        if hit2 {
            put(0, 1, work.format(|| stat_text("avg", k, s.mean(), v.unit)));
            put(1, 1, work.format(|| stat_text("min", k, s.min(), v.unit)));
            put(2, 1, work.format(|| stat_text("max", k, s.max(), v.unit)));
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn math_tag_fits_its_reserved_pixels() {
        assert!(text_width(MATH_TAG) < MATH_TAG_PX);
    }

    #[test]
    fn lines_use_the_manual_abbreviations_and_the_probe() {
        let want = ["Freq:1.000kHz", "Period:1.000ms", "Pk-pk:2.000V", "Mean:-50.00mV", "Rise:-"];
        assert_eq!(
            line(0, Some(Value::MilliHz(1_000_000)), LevelUnit::Probe(Probe::X10)).as_str(),
            want[0]
        );
        assert_eq!(
            line(1, Some(Value::Ps(1_000_000_000)), LevelUnit::Probe(Probe::X10)).as_str(),
            want[1]
        );
        assert_eq!(
            line(5, Some(Value::Uv(200_000)), LevelUnit::Probe(Probe::X10)).as_str(),
            want[2],
            "BNC 200 mV x 10X probe"
        );
        assert_eq!(
            line(6, Some(Value::Uv(-50_000)), LevelUnit::Probe(Probe::X1)).as_str(),
            want[3]
        );
        assert_eq!(line(8, None, LevelUnit::Probe(Probe::X1)).as_str(), want[4]);
        let all: [Kind; Kind::COUNT] = Kind::ALL;
        assert_eq!(crate::menu::MEASURE_TYPES.len(), Kind::COUNT);
        assert_eq!(all.len(), LABELS.len());
        assert_eq!(LABELS.len(), crate::menu::MEASURE_TYPES.len());
    }

    /// The Measure > Type list (MEASURE_TYPES, and MEASURE_LIST built from it) reads `TYPE_NAMES`;
    /// fresh, the readout label of a type is its list name.
    #[test]
    fn list_name_is_the_readout_name() {
        assert_eq!(crate::menu::MEASURE_TYPES, &TYPE_NAMES[..]);
        for (k, name) in TYPE_NAMES.iter().enumerate() {
            let label = line(k, None, LevelUnit::Probe(Probe::X1));
            assert_eq!(label.as_str().strip_suffix(":-"), Some(*name), "type {k}");
        }
    }

    /// Every list entry fits the list's text room (x0 + 16..= x1 - 1 of the popup column) and every
    /// readout "<label>:<widest value>" fits a Stats cell (`STAT_SLOT_W`, narrower than
    /// `LINE_SLOT_W`).
    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn names_fit_the_list_and_the_readout_slots() {
        let (x0, x1) = crate::softkeys::box_cols(0);
        let room = (x1 - 1) - (x0 + 16) + 1;
        assert_eq!(room, 61);
        // the popup's entries: the types (menu::defs MEASURE_LIST is built from TYPE_NAMES), then
        // "Clear all"
        for name in TYPE_NAMES.into_iter().chain(["Clear all"]) {
            assert!(text_width(name) <= room, "{name}: {} > {room}", text_width(name));
        }
        assert!(STAT_SLOT_W < LINE_SLOT_W);
        for (k, kind) in Kind::ALL.into_iter().enumerate() {
            // the widest value of the kind's unit: 4 digits, a two-letter unit, levels negative
            let widest = match as_value(k, 1, LevelUnit::Probe(Probe::X1)) {
                Value::MilliHz(_) => Value::MilliHz(999_900_000_000),
                Value::Ps(_) => Value::Ps(999_900_000_000),
                Value::Uv(_) => Value::Uv(-999_900),
                Value::MilliDb(_) => Value::MilliDb(-99_990),
                Value::MilliDeg(_) => Value::MilliDeg(-180_000),
                Value::Permille(_) => Value::Permille(1000),
                Value::NanoVa(_) => Value::NanoVa(999_000_000_000_000_000),
                Value::PowerFactor(_) => Value::PowerFactor(-1000),
                Value::SignedPs(_) => Value::SignedPs(-999_900_000_000),
                Value::Product(_) => unreachable!("the unit is a probe's"),
            };
            let t = line(k, Some(widest), LevelUnit::Probe(Probe::X1));
            let value = t.as_str().split_once(':').unwrap().1;
            assert!(
                [
                    "999.9MHz",
                    "999.9ms",
                    "-999.9mV",
                    "-99.99dB",
                    "-180.0\u{b0}",
                    "-999.9ms",
                    "999MVA",
                    "-1.00",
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

    /// `draw_stats` with the one per-type pair guard: at most 5 texts are formatted per touched
    /// band.
    fn draw_stats_pair_guard(
        f: &mut Frame,
        v: &MeasureView,
        st: &scope_core::measure::Stats,
        bottom: i32,
    ) {
        let n = v.mask.count_ones().min(SHOWN_MAX) as i32;
        if n == 0 {
            return;
        }
        let code = source_colour(v.ch);
        let top = panel_top(f, v, bottom, v.lines as usize / 2);
        let x0 = KEY_AREA.x0 + 3;
        for (i, (k, _)) in chosen(v.mask).take(SHOWN_MAX as usize).enumerate() {
            let y = top + 2 * LINE_H * i as i32;
            if !f.rows_hit(y, y + 2 * LINE_H - 1) {
                continue;
            }
            let s = st.kind(k);
            let mut put = |col: usize, row: i32, t: LabelBuf| {
                let x = x0 + STAT_COLS[col];
                slot_cell(
                    f,
                    t.parts(),
                    x,
                    x + STAT_SLOT_W,
                    y + row * LINE_H,
                    code,
                    carbon::SURFACE,
                );
            };
            put(0, 0, stat_text(LABELS[k.min(LABELS.len() - 1)], k, s.cur(), v.unit));
            let mut c = LabelBuf::new();
            let _ = c.label("n:").and_then(|()| write_dec(c.value(), u64::from(s.count), 1));
            put(1, 0, c);
            put(0, 1, stat_text("avg", k, s.mean(), v.unit));
            put(1, 1, stat_text("min", k, s.min(), v.unit));
            put(2, 1, stat_text("max", k, s.max(), v.unit));
        }
    }

    /// The per-line guards of the Stats panel change no band image (1 and 6 types, all 30 bands,
    /// Math tag, with and without finished runs).
    #[test]
    fn stats_per_line_guard_renders_the_pair_guard_bands_unchanged() {
        let mut st = scope_core::measure::Stats::new();
        let mut vals = [None; Kind::COUNT];
        for i in 0..5i64 {
            for (k, slot) in vals.iter_mut().enumerate() {
                *slot = Some(Value::Uv(100_000 * (i + 1) * (k as i64 + 1)));
            }
            st.push(&vals, None);
        }
        st.latch_shown();
        let empty = scope_core::measure::Stats::new();
        let mut cases = 0;
        for (mask, name) in
            [(1u32 << 0, "1 type"), (0b11_1111, "6 types"), (1 << 3 | 1 << 8, "2 types")]
        {
            for ch in [Source::CH1, Source::CH2, Source::Math] {
                for bottom in [208, 200, 218] {
                    for s in [&st, &empty] {
                        let v = MeasureView {
                            mask,
                            ch,
                            values: Some(&vals),
                            unit: LevelUnit::Probe(Probe::X10),
                            place: Place::LowerLeft,
                            lines: 2 * mask.count_ones() as i32,
                        };
                        let old = crate::tests::image(|b| draw_stats_pair_guard(b, &v, s, bottom));
                        let new = crate::tests::image(|b| {
                            draw_stats(b, &v, s, bottom, crate::band_work::Direct);
                        });
                        assert!(
                            old.as_bytes() == new.as_bytes(),
                            "{name} ch {ch:?} bottom {bottom}: band images differ"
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
        let mut st = scope_core::measure::Stats::new();
        let mut a = [None; Kind::COUNT];
        a[0] = Some(Value::MilliHz(1_000_000));
        st.push(&a, None);
        let view = MeasureView {
            mask: 0b11_1111,
            ch: Source::CH1,
            values: Some(&a),
            unit: LevelUnit::Probe(Probe::X1),
            place: Place::LowerLeft,
            lines: STATS_LINES,
        };
        let f = crate::tests::image(|b| draw_stats(b, &view, &st, 208, crate::band_work::Direct));
        let (r0, r1) = rows_lines(208, STATS_LINES);
        assert_eq!(r1 - r0 + 1, STATS_LINES * LINE_H, "six types x two lines");
        let ink = |f: &crate::Image, y: i32| (0..320).any(|x| f.get(x, y as usize) == carbon::CH1);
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
        let g = crate::tests::image(|b| {
            draw(b, &MeasureView { mask: 0xFFF, lines: 6, ..view }, 208, crate::band_work::Direct);
        });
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
            (KEY_AREA.x0 + 103..KEY_AREA.x0 + 203)
                .any(|x| (a0..=a1).any(|y| g.get(x as usize, y as usize) == carbon::CH1)),
            "second column"
        );
        assert_eq!(
            stat_text("avg", 0, Some(1_000_000), LevelUnit::Probe(Probe::X1)).as_str(),
            "avg:1.000kHz"
        );
        assert_eq!(stat_text("min", 6, None, LevelUnit::Probe(Probe::X1)).as_str(), "min:-");
        assert_eq!(
            stat_text("max", 5, Some(200_000), LevelUnit::Probe(Probe::X10)).as_str(),
            "max:2.000V",
            "probe factor at display"
        );
    }

    /// The host mask columns `panel_cols` hold every pixel each Show panel draws; the slot fill
    /// reaches the last column.
    #[test]
    fn panel_cols_cover_every_show_panel() {
        let mut st = scope_core::measure::Stats::new();
        let mut a = [None; Kind::COUNT];
        a[0] = Some(Value::MilliHz(1_000_000));
        st.push(&a, None);
        for place in [Place::LowerLeft, Place::BesideLetters] {
            let view = MeasureView {
                mask: 0b11_1111,
                ch: Source::CH1,
                values: Some(&a),
                unit: LevelUnit::Probe(Probe::X1),
                place,
                lines: place.column_lines(),
            };
            let all = MeasureView { mask: 0xFFF, ..view };
            let on = MeasureView { lines: SHOWN_MAX as i32 / place.columns(), ..view };
            let stats = MeasureView { lines: STATS_LINES, ..view };
            let panels = [
                (1u8, crate::tests::image(|b| draw(b, &on, 208, crate::band_work::Direct))),
                (
                    2,
                    crate::tests::image(|b| {
                        draw_stats(b, &stats, &st, 208, crate::band_work::Direct);
                    }),
                ),
                (3, crate::tests::image(|b| draw(b, &all, 208, crate::band_work::Direct))),
            ];
            for (show, g) in panels {
                let (c0, c1) = panel_cols(show, place);
                let mut cols = (0..crate::WIDTH as i32).filter(|&x| {
                    (0..crate::HEIGHT).any(|y| g.get(x as usize, y) != crate::Code::KEY)
                });
                let first = cols.next();
                let last = cols.next_back();
                assert_eq!(
                    first,
                    Some(place.x()),
                    "{place:?} Show {show}: first drawn column vs panel_cols {c0}..={c1}"
                );
                // `slot_cell` fills the whole slot, so the ink ends exactly on the last column;
                // `panel_cols` is the slot bound the host mask must cover.
                assert_eq!(
                    last,
                    Some(c1),
                    "{place:?} Show {show}: last drawn column vs panel_cols {c0}..={c1}"
                );
            }
        }
    }

    /// The Math source reads green with a "Math" tag at the right of the first line, in all three
    /// panels; the channels' panels carry no tag and keep the channel colour.
    #[test]
    fn math_source_is_green_with_a_math_tag() {
        let math = Source::Math;
        let st = scope_core::measure::Stats::new();
        let tag_x = KEY_AREA.x1 - 2 - 6 * MATH_TAG.len() as i32;
        let tag_ink = |f: &crate::Image, y0: i32| {
            (tag_x..KEY_AREA.x1)
                .any(|x| (y0..y0 + LINE_H).any(|y| f.get(x as usize, y as usize) == carbon::GREEN))
        };
        let left_ink = |f: &crate::Image, colour| {
            (KEY_AREA.x0 + 3..KEY_AREA.x0 + 40)
                .any(|x| (19..220).any(|y| f.get(x as usize, y as usize) == colour))
        };
        for (name, mask, lines) in [("lines", 1 << 0 | 1 << 5, 2), ("all", 0xFFF, 6)] {
            let v = MeasureView {
                mask,
                ch: math,
                values: None,
                unit: LevelUnit::Probe(Probe::X1),
                place: Place::LowerLeft,
                lines,
            };
            let draw_panel =
                |f: &mut Frame, v: &MeasureView| draw(f, v, 208, crate::band_work::Direct);
            let f = crate::tests::image(|b| draw_panel(b, &v));
            let first_row = 209 - lines * LINE_H;
            assert!(tag_ink(&f, first_row), "{name}: Math tag on the first line");
            assert!(
                left_ink(&f, carbon::GREEN)
                    && !left_ink(&f, carbon::CH1)
                    && !left_ink(&f, carbon::CH2),
                "{name}: green lines"
            );
            let c = MeasureView { ch: Source::CH1, ..v };
            let g = crate::tests::image(|b| draw_panel(b, &c));
            assert!(
                !tag_ink(&g, first_row)
                    && left_ink(&g, carbon::CH1)
                    && !left_ink(&g, carbon::GREEN),
                "{name}: CH1 untagged"
            );
        }
        let v = MeasureView {
            mask: 1 << 0,
            ch: math,
            values: None,
            unit: LevelUnit::Probe(Probe::X1),
            place: Place::LowerLeft,
            lines: 2,
        };
        let f = crate::tests::image(|b| draw_stats(b, &v, &st, 208, crate::band_work::Direct));
        assert!(tag_ink(&f, 209 - 2 * LINE_H), "stats: Math tag on the first line");
    }

    #[test]
    fn draws_one_line_per_chosen_type_above_bottom() {
        let v = MeasureView {
            mask: 1 << 0 | 1 << 5,
            ch: Source::CH2,
            values: None,
            unit: LevelUnit::Probe(Probe::X1),
            place: Place::LowerLeft,
            lines: 2,
        };
        let f = crate::tests::image(|b| draw(b, &v, 208, crate::band_work::Direct));
        let ink = |y0: i32, y1: i32| {
            (y0..=y1).any(|y| {
                (KEY_AREA.x0 + 3..KEY_AREA.x0 + 40)
                    .any(|x| f.get(x as usize, y as usize) == carbon::CH2)
            })
        };
        assert!(ink(185, 196) && ink(197, 208), "two lines in CH2 colour ending at row 208");
        assert!(!ink(170, 184) && !ink(209, 219), "nothing outside");
        let all = MeasureView {
            mask: 0xFFF,
            ch: Source::CH2,
            values: None,
            unit: LevelUnit::Probe(Probe::X1),
            place: Place::LowerLeft,
            lines: 6,
        };
        let full = crate::tests::image(|b| draw(b, &all, 208, crate::band_work::Direct));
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
        let g = crate::tests::image(|b| draw(b, &MeasureView::OFF, 208, crate::band_work::Direct));
        assert!(
            !(0..240).any(|y| (0..320).any(|x| g.get(x, y) == carbon::CH1)),
            "mask 0 draws nothing"
        );
    }

    /// The Trend labels show the first chosen type's statistics max / min (levels at the probe
    /// tip), none before a value; drawn in the lane-1 colour at the top right.
    #[test]
    fn trend_labels_show_stats_max_and_min() {
        let mut st = scope_core::measure::Stats::new();
        assert!(trend_labels(5, &st, LevelUnit::Probe(Probe::X1)).is_none());
        let mut all = [None; Kind::COUNT];
        for uv in [200_000, 1_000_000, -300_000] {
            all[5] = Some(Value::Uv(uv));
            st.push(&all, None);
        }
        let (hi, lo) = trend_labels(5, &st, LevelUnit::Probe(Probe::X10)).unwrap();
        assert_eq!((hi.as_str(), lo.as_str()), ("Mx:10.00V", "Mn:-3.000V"));
        let f = crate::tests::image(|b| {
            draw_trend_labels(
                b,
                1 << 5 | 1 << 7,
                &st,
                LevelUnit::Probe(Probe::X10),
                crate::band_work::Direct,
            );
        });
        assert!(
            (TREND_ROWS.0..=TREND_ROWS.1)
                .any(|y| (200..KEY_AREA.x1).any(|x| f.get(x as usize, y as usize) == carbon::CH2))
        );
        let g = crate::tests::image(|b| {
            draw_trend_labels(b, 0, &st, LevelUnit::Probe(Probe::X10), crate::band_work::Direct);
        });
        assert!(
            !(0..240).any(|y| (0..320).any(|x| g.get(x, y) == carbon::CH2)),
            "mask 0 draws nothing"
        );
    }

    /// Skipping the formatting of lines outside a band leaves every one of the 30 band images
    /// unchanged. The FNV1a hashes of the three panels' whole images come from the unguarded
    /// drawing.
    #[test]
    fn band_images_are_unchanged_by_the_row_guard() {
        let fnv = |img: &crate::Image| {
            img.as_bytes().iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3)
            })
        };
        let mut vals = [Some(Value::Uv(1_234_567)); Kind::COUNT];
        vals[3] = None;
        let mut st = scope_core::measure::Stats::new();
        for i in 0..4 {
            vals[0] = Some(Value::Uv(100_000 * i));
            st.push(&vals, None);
        }
        let mask = 1 << 0 | 1 << 3 | 1 << 5;
        let v = MeasureView {
            mask,
            ch: Source::CH2,
            values: Some(&vals),
            unit: LevelUnit::Probe(Probe::X10),
            place: Place::LowerLeft,
            lines: 3,
        };
        let all = MeasureView { mask: 0xFFF, lines: 6, ..v };
        let stats = MeasureView { lines: 6, ..v };
        let h = [
            fnv(&crate::tests::image(|b| draw(b, &v, 200, crate::band_work::Direct))),
            fnv(&crate::tests::image(|b| {
                draw_stats(b, &stats, &st, 200, crate::band_work::Direct)
            })),
            fnv(&crate::tests::image(|b| draw(b, &all, 200, crate::band_work::Direct))),
        ];
        assert_eq!(h, GOLD);
    }
    /// FACE_S slots: taken from the guarded drawing. Retaken at (readout labels = the type names)
    /// and at (FACE_S "V" advance 8: V-ending values right-aligned 1 px further left; Stats
    /// cell 77) and at (face H1: new S glyph shapes and advances).
    const GOLD: [u64; 3] = [0x07d54201603ea18f, 0xa783bcf23e6ae97f, 0x1d73cb1501f6aab5];
}
