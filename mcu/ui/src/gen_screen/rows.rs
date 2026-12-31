//! The rows of the generator screen: which ones a shape and a modulation mode show, the field and
//! the digit layout behind each row, and the text of a value with its cursor digit.
use super::*;

/// The row label of a generator field (the Load row serves Ohm and HighZ).
pub(crate) fn field_label(field: Field) -> &'static str {
    match field {
        Field::Freq => "Frequency",
        Field::Period => "Period",
        Field::Ampl => "Amplitude",
        Field::High => "High level",
        Field::Offset => "Offset",
        Field::Low => "Low level",
        Field::Symmetry => "Symmetry",
        Field::Width => "Pulse width",
        Field::Duty => "Duty cycle",
        Field::Rise => "Rise time",
        Field::Fall => "Fall time",
        Field::Type => "Type",
        Field::Ohm | Field::HighZ => "Load",
    }
}

/// The F2 label: what F2 switches to (None: F2 does nothing on this row).
pub(crate) fn field_alternate(field: Field) -> Option<&'static str> {
    Some(match field {
        Field::Freq => "Period",
        Field::Period => "Frequency",
        Field::Ampl => "High",
        Field::High => "Amplitude",
        Field::Offset => "Low",
        Field::Low => "Offset",
        Field::Width => "Duty",
        Field::Duty => "Width",
        Field::Rise => "Fall",
        Field::Fall => "Rise",
        Field::Type => "Next",
        Field::Ohm => "High Z",
        Field::HighZ => "Ohm",
        Field::Symmetry => return None,
    })
}

/// The rows of the shape's menu (manual p26-28) + the load.
pub(super) fn rows(kind: Kind) -> &'static [Row] {
    use Row::*;
    match kind {
        Kind::Sine | Kind::Square => &[Freq, Ampl, Offset, Load],
        Kind::Ramp => &[Freq, Ampl, Offset, Symmetry, Load],
        Kind::Pulse => &[Freq, Ampl, Offset, Width, Edge, Load],
        Kind::Arb => &[Freq, Ampl, Offset, Type, Load],
        // DC: the level is the Offset; no frequency, amplitude or modulation rows (`list`)
        Kind::Dc => &[Offset, Load],
    }
}

/// One parameter row; F2 switches it between its two fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Freq,
    Ampl,
    Offset,
    Symmetry,
    Width,
    Edge,
    Type,
    Load,
    /// Modulation mode (after Load).
    Mod,
    /// Sweep stop frequency (F2: sweep time).
    Stop,
    /// Sweep spacing Lin / Log.
    Spacing,
    /// AM depth (F2: modulating rate).
    Depth,
    /// FM deviation (F2: modulating rate).
    Deviation,
    /// Burst cycles (F2: burst period, lowest step = Manual).
    Cycles,
    /// Generator noise level (Off, then the added amplitude in mVpp at the load; any mode, last
    /// row).
    Noise,
}

impl Row {
    /// A row of the modulation block (after Load): it has no `Field` (fpgamap's `Field` is the
    /// shape's).
    pub(super) fn is_mod(self) -> bool {
        self as u8 >= Row::Mod as u8
    }
}

/// `GenUi::alt` bit of every modulation row (one mode shows at a time; bit 6 is `Row::Type`'s,
/// which never has an alternate field).
pub(super) const MOD_ALT: u8 = 1 << Row::Type as u8;
/// The `GenUi::alt` bit of a row.
pub(super) fn alt_mask(r: Row) -> u8 {
    if r.is_mod() { MOD_ALT } else { 1 << r as u8 }
}

/// The field of a modulation row (None: Mod, Spacing, a shape row); `alt` = the second one of the
/// row's F2 pair.
pub(super) fn mod_field(r: Row, alt: bool) -> Option<ModField> {
    Some(match (r, alt) {
        (Row::Stop, false) => ModField::Stop,
        (Row::Stop, true) => ModField::Time,
        (Row::Depth, false) => ModField::Depth,
        (Row::Deviation, false) => ModField::Dev,
        (Row::Depth | Row::Deviation, true) => ModField::Rate,
        (Row::Cycles, false) => ModField::Cycles,
        (Row::Cycles, true) => ModField::Period,
        _ => return None,
    })
}
/// The second field of its row's F2 pair.
pub(super) fn secondary(m: ModField) -> bool {
    matches!(m, ModField::Time | ModField::Rate | ModField::Period)
}
pub(super) fn mod_spec(m: ModField) -> Spec {
    let s =
        |base, min_e, max_e, unit, prefix| Spec { base, min_e, max_e, unit, prefix, fixed: false };
    match m {
        // 1 Hz .. 30 MHz (the carrier clamps it further, `GenMod::dev_limit_hz`).
        ModField::Stop | ModField::Dev => s(0, 0, 7, "Hz", true),
        // 1 ms .. 100 s.
        ModField::Time => s(0, 0, 5, "ms", false),
        // 0.0 .. 100.0 %.
        ModField::Depth => s(-1, -1, 2, "%", false),
        // 0.1 Hz .. 20 kHz.
        ModField::Rate => s(-1, -1, 4, "Hz", false),
        ModField::Cycles => s(0, 0, 4, "", false),
        // us .. 10 s digits (the stored us, at most `BURST_US_MAX`).
        ModField::Period => s(-6, -6, 1, "s", true),
    }
}

/// The modulation rows after Load of the current mode, then Noise (any mode, last row).
pub(super) fn mod_rows(mode: ModMode) -> &'static [Row] {
    match mode {
        ModMode::Off => &[Row::Noise],
        ModMode::Sweep => &[Row::Stop, Row::Spacing, Row::Noise],
        ModMode::Am => &[Row::Depth, Row::Noise],
        ModMode::Fm => &[Row::Deviation, Row::Noise],
        ModMode::Burst => &[Row::Cycles, Row::Noise],
    }
}

/// Most rows of any menu: Pulse's 6 + Mod + the 2 of Sweep + Noise.
pub(super) const MAX_LIST: usize = MAX_ROWS + 4;

/// The rows of the screen: the shape's, then Mod and the mode's.
#[derive(Clone, Copy)]
pub(super) struct RowList {
    pub(super) r: [Row; MAX_LIST],
    pub(super) n: u8,
}

/// The first visible row of the `rows`-row window that keeps `sel` of `n` rows in view (moves only
/// when it must). `rows` = `MAX_ROWS`, or `page::MENU_ROWS` while a menu is open over the page
/// (`view_in`).
pub(super) fn window(scroll: u8, sel: u8, n: u8, rows: usize) -> u8 {
    let mut sc = scroll.min(n.saturating_sub(rows as u8));
    if sel < sc {
        sc = sel;
    } else if usize::from(sel) >= usize::from(sc) + rows {
        sc = sel - (rows as u8 - 1);
    }
    sc
}

/// Digit layout of a numeric field: the stored integer is in 10^`base` `unit`; the cursor moves
/// over the digits 10^`min_e` ..= 10^`max_e` (`unit` exponents); `prefix` = SI prefix (else the
/// plain unit, e.g. "%", "Ohm"); `fixed` = always shown from the 10^`max_e` digit (levels:
/// "0.000V"), else from the leading digit or the cursor's if above (leading zeros up to the cursor,
/// SI prefix of the leading digit). The cursor is free over all digits.
pub(super) struct Spec {
    pub(super) base: i32,
    pub(super) min_e: i32,
    pub(super) max_e: i32,
    pub(super) unit: &'static str,
    pub(super) prefix: bool,
    pub(super) fixed: bool,
}
pub(super) fn spec(f: Field) -> Option<Spec> {
    let s = |base, min_e, max_e, unit, prefix| {
        Some(Spec { base, min_e, max_e, unit, prefix, fixed: false })
    };
    match f {
        // 0.1 Hz .. 10 MHz digits (spec 0.1 Hz .. 30 MHz).
        Field::Freq => s(-6, -1, 7, "Hz", true),
        // 1 ns .. 10 s digits (10 s = 0.1 Hz).
        Field::Period => s(-9, -9, 1, "s", true),
        Field::Ampl => {
            Some(Spec { base: -3, min_e: -3, max_e: 0, unit: "Vpp", prefix: true, fixed: true })
        }
        Field::High | Field::Offset | Field::Low => {
            Some(Spec { base: -3, min_e: -3, max_e: 0, unit: "V", prefix: true, fixed: true })
        }
        // Permille = 0.1 % steps.
        Field::Symmetry | Field::Duty => s(-1, -1, 1, "%", false),
        Field::Width | Field::Rise | Field::Fall => s(-9, -9, 0, "s", true),
        Field::Ohm => s(0, 0, 4, page::LOAD_UNIT, false),
        Field::Type | Field::HighZ => None,
    }
}

pub(super) fn pow10(e: i32) -> i64 {
    scope_core::num::pow10(e.max(0) as u32) as i64
}
/// Exponent (in the unit) of the leading digit of `a` stored in 10^`base` units (`base` for 0).
fn lead_e(a: u64, base: i32) -> i32 {
    let mut e = base;
    let mut a = a / 10;
    while a > 0 {
        e += 1;
        a /= 10;
    }
    e
}

/// The Noise row's value: "Off", else the noise the level adds, peak-to-peak at the load
/// (`GenSettings::noise_uvpp`): 2 decimals below 10 mV, 1 below 100 mV, whole mV above.
pub(super) fn noise_text(q: &mut QuantityBuf, s: &GenSettings) {
    let k = s.noise();
    if k == 0 {
        q.text_value("Off");
        return;
    }
    let t = q.text();
    let uv = s.noise_uvpp(k);
    // 3 significant digits: the level rounded to 10 uV / 100 uV / 1 mV, `nd` decimals of the mV
    let (v, nd) = if uv < 10_000 {
        ((uv + 5) / 10, 2)
    } else if uv < 100_000 {
        ((uv + 50) / 100, 1)
    } else {
        ((uv + 500) / 1000, 0)
    };
    let _ = if nd > 0 { fixed(t, false, u64::from(v), nd) } else { write_dec(t, u64::from(v), 0) };
    q.end_number();
    let _ = q.text().write_str(" mVpp");
}

/// `v` (10^base units) with the digits from the leading one (or the cursor's) down to the 8th
/// significant one (never above the cursor or below `lo_e`); the zeros a cursor above the value
/// puts in front do not count. `lo_e` is the lowest cursor digit of this value: with digits below
/// it (a frequency set by its period or by a host, a pulse width set by its duty) the value shows
/// at least 4 significant ones, so the row is within 0.05 % of the output. Returns the cursor
/// digit's char index.
pub(super) fn format(buf: &mut QuantityBuf, v: i64, s: &Spec, cur: i32, lo_e: i32) -> usize {
    let t = buf.text();
    let a = v.unsigned_abs();
    let lead = lead_e(a, s.base);
    let mut top = lead.max(cur).max(if s.fixed { s.max_e } else { cur });
    // The prefix follows the value (not the cursor), so the digits stay put while the cursor moves.
    // (not below the lowest digit: 0.1 Hz is not "100mHz").
    let p = if s.prefix {
        (3 * (if s.fixed { top } else { lead }).div_euclid(3)).max(-3 * (-lo_e).div_euclid(3))
    } else {
        0
    };
    let mut lowest = cur.min((lead - 7).max(lo_e));
    if !a.is_multiple_of(pow10(lo_e - s.base) as u64) {
        lowest = lowest.min((lead - 3).max(s.base));
    }
    let q = div_round_u(a, pow10(lowest - s.base) as u64);
    // Rounding carried into a new leading digit.
    top = top.max(lead_e(q, lowest));
    let top = top.max(p);
    let sign = usize::from(v < 0);
    if v < 0 {
        let _ = t.write_char('-');
    }
    if lowest < p {
        // Integer part and fraction of `q` (10^lowest units), split at the prefix digit.
        let frac_n = (p - lowest) as u32;
        let _ = write_dec(t, q / scope_core::num::pow10(frac_n), (top - p + 1) as usize);
        let _ = t.write_char('.');
        let _ = write_dec(t, q % scope_core::num::pow10(frac_n), frac_n as usize);
    } else {
        // `q` padded to the leading digit, then zeros down to the prefix digit.
        let _ = write_dec(t, q, (top - lowest + 1) as usize);
        for _ in p..lowest {
            let _ = t.write_char('0');
        }
    }
    let prefix = match p {
        -9 => "n",
        -6 => crate::main_chrome::CHROME_PREFIX[2],
        -3 => "m",
        3 => "k",
        6 => "M",
        9 => "G",
        _ => "",
    };
    buf.end_number();
    let t = buf.text();
    let _ = t.write_str(prefix);
    let _ = t.write_str(s.unit);
    if cur >= p {
        sign + (top - cur) as usize
    } else {
        sign + (top - p + 1) as usize + 1 + (p - 1 - cur) as usize
    }
}
