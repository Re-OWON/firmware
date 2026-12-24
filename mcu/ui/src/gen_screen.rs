//! Generator screen; the Mode key switches the instrument to it (fw main.rs). Keys: F1 the shape
//! (Sine, Square, Ramp, Pulse, Arb), F2 the selected row's alternate (Frequency/Period,
//! Amplitude/High level, Offset/Low level, Width/Duty, Rise/Fall; Type: next built-in shape), F3/F4
//! the previous/next row, Left/Right the digit cursor, Up/Down the digit's value (long press = key
//! repeat, keyrep), Run/Stop the output on/off. Layout: a preview of two periods, the rows below
//! it, the selected row green with the edited digit underlined; the load is a row of every shape
//! (F2: Ohm / High Z, 1..10000 ohm). Levels are AT THE LOAD (gen.rs): amplitude >= 10 mVpp, every
//! level within +-peak, peak = half the record's largest open-circuit amplitude (default 5 Vpp).

use crate::Frame;
use crate::main_screen::PowerShown;
use crate::menu::Key;
use crate::text::{Text24, fixed, write_dec};
use core::fmt::Write;
use fpgamap::gen::{self, Gen};
pub use fpgamap::gen_settings::{AMPL_MIN_MV, DEFAULT_MAX_OC_MV, Field, GenSettings, Kind};
use fpgamap::gen_settings::{FIELDS, GenMod, ModMode, NOISE_MAX, type_name};
use fpgamap::num::div_round_u;

// The page drawing: a child module, so its symbols stay under `gen_screen::` (fw memory.x cold block);
// pub(crate) for the test files (row geometry).
#[path = "fresh_look/gen_page.rs"]
pub(crate) mod page;
use page::row_rows;
pub use page::{PREVIEW, draw_cached};

fn pow10(e: i32) -> i64 {
    10i64.pow(e.max(0) as u32)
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

/// The rows of the shape's menu (manual p26-28) + the load.
fn rows(kind: Kind) -> &'static [Row] {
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
    /// Generator noise level (Off, then the added amplitude in mVpp at the load; any mode, last row).
    Noise,
}

impl Row {
    /// A row of the modulation block (after Load): it has no `Field` (fpgamap's `Field` is the shape's).
    fn is_mod(self) -> bool {
        self as u8 >= Row::Mod as u8
    }
}

/// `GenUi::alt` bit of every modulation row (one mode shows at a time; bit 6 is `Row::Type`'s, which never has an
/// alternate field).
const MOD_ALT: u8 = 1 << Row::Type as u8;
/// The `GenUi::alt` bit of a row.
fn alt_mask(r: Row) -> u8 {
    if r.is_mod() { MOD_ALT } else { 1 << r as u8 }
}

/// A numeric modulation parameter (the F2 pairs of the modulation rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MField {
    Stop,
    Time,
    Depth,
    Rate,
    Dev,
    Cycles,
    Period,
}

impl MField {
    fn label(self) -> &'static str {
        match self {
            MField::Stop => "Stop",
            MField::Time => "Time",
            MField::Depth => "Depth",
            MField::Rate => "Rate",
            MField::Dev => "Deviation",
            MField::Cycles => "Cycles",
            MField::Period => "Period",
        }
    }
    /// The second field of its row's F2 pair.
    fn secondary(self) -> bool {
        matches!(self, MField::Time | MField::Rate | MField::Period)
    }
    /// The field of a modulation row (None: Mod, Spacing, a shape row).
    fn of(r: Row, alt: bool) -> Option<MField> {
        Some(match (r, alt) {
            (Row::Stop, false) => MField::Stop,
            (Row::Stop, true) => MField::Time,
            (Row::Depth, false) => MField::Depth,
            (Row::Deviation, false) => MField::Dev,
            (Row::Depth | Row::Deviation, true) => MField::Rate,
            (Row::Cycles, false) => MField::Cycles,
            (Row::Cycles, true) => MField::Period,
            _ => return None,
        })
    }
    /// The F2 partner's label (the soft key).
    fn other(r: Row, alt: bool) -> Option<&'static str> {
        MField::of(r, !alt).map(MField::label)
    }
    fn spec(self) -> Spec {
        let s = |base, min_e, max_e, unit, prefix| Spec {
            base,
            min_e,
            max_e,
            unit,
            prefix,
            fixed: false,
        };
        match self {
            // 1 Hz .. 30 MHz (the carrier clamps it further, `GenMod::dev_limit_hz`).
            MField::Stop | MField::Dev => s(0, 0, 7, "Hz", true),
            // 100 ms .. 100 s.
            MField::Time => s(0, 0, 5, "ms", false),
            // 0.0 .. 100.0 %.
            MField::Depth => s(-1, -1, 2, "%", false),
            // 0.1 .. 10.0 Hz.
            MField::Rate => s(-1, -1, 1, "Hz", false),
            MField::Cycles => s(0, 0, 4, "", false),
            // us .. 10 s digits (the stored us, at most `BURST_US_MAX`).
            MField::Period => s(-6, -6, 1, "s", true),
        }
    }
    fn get(self, m: &GenMod) -> i64 {
        match self {
            MField::Stop | MField::Dev => i64::from(m.f2_hz),
            MField::Time => i64::from(m.sweep_time_ms()),
            MField::Depth => i64::from(m.depth),
            MField::Rate => i64::from(m.rate_dhz()),
            MField::Cycles => i64::from(m.count),
            MField::Period => i64::from(m.burst_period_us()),
        }
    }
}

/// The modulation rows after Load of the current mode, then Noise (any mode, last row).
fn mod_rows(mode: ModMode) -> &'static [Row] {
    match mode {
        ModMode::Off => &[Row::Noise],
        ModMode::Sweep => &[Row::Stop, Row::Spacing, Row::Noise],
        ModMode::Am => &[Row::Depth, Row::Noise],
        ModMode::Fm => &[Row::Deviation, Row::Noise],
        ModMode::Burst => &[Row::Cycles, Row::Noise],
    }
}

/// Most rows of any menu: Pulse's 6 + Mod + the 2 of Sweep + Noise.
const MAX_LIST: usize = MAX_ROWS + 4;

/// The rows of the screen: the shape's, then Mod and the mode's.
#[derive(Clone, Copy)]
struct RowList {
    r: [Row; MAX_LIST],
    n: u8,
}

/// The first visible row of the `rows`-row window that keeps `sel` of `n` rows in view (moves only when it must).
/// `rows` = `MAX_ROWS`, or `page::MENU_ROWS` while a menu is open over the page (`view_in`).
fn window(scroll: u8, sel: u8, n: u8, rows: usize) -> u8 {
    let mut sc = scroll.min(n.saturating_sub(rows as u8));
    if sel < sc {
        sc = sel;
    } else if usize::from(sel) >= usize::from(sc) + rows {
        sc = sel - (rows as u8 - 1);
    }
    sc
}

/// Digit layout of a numeric field: the stored integer is in 10^`base` `unit`; the cursor moves over the digits
/// 10^`min_e` ..= 10^`max_e` (`unit` exponents); `prefix` = SI prefix (else the plain unit, e.g. "%", "Ohm");
/// `fixed` = always shown from the 10^`max_e` digit (levels: "0.000V"), else from the leading digit or the cursor's
/// if above (leading zeros up to the cursor, SI prefix of the leading digit). The cursor is free over all digits.
struct Spec {
    base: i32,
    min_e: i32,
    max_e: i32,
    unit: &'static str,
    prefix: bool,
    fixed: bool,
}
fn spec(f: Field) -> Option<Spec> {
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

/// The frequency limit a Freq / Period step ran into (`GenUi::freq_limit_refused`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreqLimit {
    /// The shape's top frequency (uHz).
    Max(u64),
    /// `gen::MIN_UHZ`.
    Min,
}

/// Which limit the last key's step ran into on the Offset / Freq / Period fields (one byte: `GenUi` is copied and
/// compared on every key and in the main loop, a bigger field cost ~4 KB of hot flash through inlining).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clip {
    None,
    Offset,
    FreqMax,
    FreqMin,
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenEvent {
    /// Not a generator key (the fw handles it: Mode, Shot, ...).
    Ignored,
    /// Only the screen changed (row, digit cursor, F2 view switch).
    Redraw,
    /// The output setting changed: re-apply while the output is on.
    Changed,
    /// Run/Stop: output on (true) / off.
    Output(bool),
}

/// The generator screen's own state: the selected row, the alternate-field bits, the digit cursors and the notes
/// of the last key. The settings (`GenSettings`, with the output on / off) are the app's (`App::gen`) and are passed to
/// every key and draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenUi {
    /// Why the output went off (fw: no gen cal, not the clean image), shown until the next key; "" = none.
    pub note: &'static str,
    /// An amplitude step the last key tried past the limit: the largest amplitude (mV) the load and offset allow
    /// (fw: the note line "Max 2.500 Vpp at 50 Ohm"); cleared by the next key.
    limit_refused: Option<i64>,
    /// An Offset / Freq / Period step the last key tried past its limit (fw: the note line, batch2); cleared by the
    /// next key. The values (largest offset, shape top) are read from the unchanged state.
    refused: Clip,
    /// Selected row index into `rows(kind)`.
    sel: u8,
    /// Bit per `Row`: the row shows its alternate field.
    alt: u8,
    /// Digit cursor per field (exponent of the `unit`).
    digit: [i8; FIELDS],
    /// First visible row of the 6-row window (`window`).
    scroll: u8,
    /// Digit cursor per modulation field: byte = mode - 1, low nibble = the row's first field, high = its F2 partner;
    /// a nibble is the exponent minus the field's lowest digit (`MField::spec`).
    mdig: [u8; 4],
    /// The Type value of a file selection whose load failed (`App` `Command::GenArbRevert`; 0 = none): the next Type
    /// key (F2 Next, Up / Down) steps from it, so a missing ARB<n>.CSV is stepped past, never a trap; any key ends it.
    /// Not drawn (not in `GenUiState`); one byte (it fills padding: `Drawn` holds a `GenUi`, screen_tests size guard).
    type_from: u8,
}

/// `GenUi::state`: the drawn part of the GEN page's own state (field meanings as in `GenUi`; `digit` indexed by `Field`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenUiState {
    pub sel: u8,
    pub alt: u8,
    pub scroll: u8,
    pub digit: [i8; FIELDS],
    pub mdig: [u8; 4],
    /// Why the output went off ("" = none): drawn in the output line.
    pub note: &'static str,
}

impl Default for GenUi {
    fn default() -> Self {
        GenUi::new()
    }
}

impl GenUi {
    pub const fn new() -> GenUi {
        let mut digit = [0i8; FIELDS];
        digit[Field::Freq as usize] = 3;
        digit[Field::Period as usize] = -3;
        digit[Field::Ampl as usize] = 0;
        digit[Field::High as usize] = -1;
        digit[Field::Offset as usize] = -1;
        digit[Field::Low as usize] = -1;
        digit[Field::Symmetry as usize] = 1;
        digit[Field::Duty as usize] = 1;
        digit[Field::Width as usize] = -4;
        digit[Field::Rise as usize] = -9;
        digit[Field::Fall as usize] = -9;
        digit[Field::Ohm as usize] = 1;
        GenUi {
            note: "",
            limit_refused: None,
            refused: Clip::None,
            sel: 0,
            alt: 0,
            digit,
            scroll: 0,
            // Sweep Stop 1 kHz / Time 100 ms digit; AM Depth 10 % / Rate 1 Hz; FM Dev 1 kHz / Rate 1 Hz; Burst
            // Cycles 1 / Period 1 ms.
            mdig: [0x23, 0x12, 0x13, 0x30],
            type_from: 0,
        }
    }

    /// A file selection failed (no file, bad file): `failed` = the Type value it selected (a file slot, never 0); the
    /// App calls `type_from_end` when the Type changed since (the failed slot is not next to the shown one).
    pub fn type_failed(&mut self, failed: u8) {
        self.type_from = failed;
    }
    pub fn type_from_end(&mut self) {
        self.type_from = 0;
    }

    /// The Type value a Type key steps from: the failed file selection (Arb kind), else the current one.
    fn type_base(&self, s: &GenSettings) -> u8 {
        if self.type_from != 0 && s.kind == Kind::Arb { self.type_from } else { s.arb() }
    }

    /// The Type value a Type key (`sign` +1 next / Up, -1 Down) selects: one on from `type_base`, but a step that lands
    /// on the shown value (the failed slot lies on the other side) goes on from the shown value instead (ARB2 failed:
    /// Down = built-in 15, not ARB1 again).
    fn type_target(&self, s: &GenSettings, sign: i64) -> i64 {
        let t = i64::from(self.type_base(s)) + sign;
        if t == i64::from(s.arb()) { t + sign } else { t }
    }

    /// What the GEN page draws from this state (console `GENUI?` reply, uirender --gen `GENUI=`): the
    /// selection, the alternate-field bits, the window, the digit cursors and the output note. The limit notes of
    /// the last key (`limit_refused`, `refused`) are not in it: the fw shows them on the note line (`NOTE?`), not on this page.
    pub fn state(&self) -> GenUiState {
        GenUiState {
            sel: self.sel,
            alt: self.alt,
            scroll: self.scroll,
            digit: self.digit,
            mdig: self.mdig,
            note: self.note,
        }
    }

    /// The state `st` (a host render of a read-back `GENUI?` reply); the limit notes of the last key are cleared.
    pub fn set_state(&mut self, st: &GenUiState) {
        *self = GenUi {
            note: st.note,
            sel: st.sel,
            alt: st.alt,
            digit: st.digit,
            scroll: st.scroll,
            mdig: st.mdig,
            ..GenUi::new()
        };
    }

    /// The row cursor stays in the menu of the settings' shape (after `GenSettings::set_kind` / a remote shape change).
    pub fn clamp_sel(&mut self, s: &GenSettings) {
        let n = self.list(s).n;
        self.sel = self.sel.min(n - 1);
        self.scroll = window(self.scroll, self.sel, n, MAX_ROWS);
    }

    /// The screen's rows: the shape's menu + the load, then Mod and the mode's rows.
    fn list(&self, s: &GenSettings) -> RowList {
        let mut l = RowList { r: [Row::Freq; MAX_LIST], n: 0 };
        let extra = mod_rows(s.modulation.mode);
        let dc = s.kind == Kind::Dc;
        for &r in rows(s.kind)
            .iter()
            .chain(if dc { &[][..] } else { &[Row::Mod][..] })
            .chain(if dc { &[][..] } else { extra })
        {
            l.r[usize::from(l.n)] = r;
            l.n += 1;
        }
        l
    }

    /// Select a shape: the row cursor stays in the new menu, the frequency follows its limit.
    pub fn set_kind(&mut self, s: &mut GenSettings, k: Kind) {
        s.set_kind(k);
        self.clamp_sel(s);
    }

    /// The screen takes a setting made elsewhere (console `GEN`): the settings take the shape, frequency, levels and load
    /// and the output on (`Some`) / off (`None`: the settings stay). Clamped to the screen's limits like a key (the limits
    /// of the loaded calibration, `set_max_oc_mv`); `s.gen()` is what then goes to the generator (one source of truth).
    // Cold (console only): placed by fw/memory.x in the slow region, kept out of the fast-flash hot patterns (fw/memory.x).
    #[inline(never)]
    pub fn take(&mut self, s: &mut GenSettings, g: Option<&Gen>) {
        self.note = "";
        self.type_from = 0;
        self.limit_refused = None;
        self.refused = Clip::None;
        let Some(g) = g else {
            s.on = false;
            return;
        };
        s.take(g);
        self.clamp_sel(s);
        s.on = true;
    }

    pub fn row(&self, s: &GenSettings) -> Row {
        let l = self.list(s);
        l.r[usize::from(self.sel).min(usize::from(l.n) - 1)]
    }
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    pub fn field_of(&self, s: &GenSettings, r: Row) -> Field {
        let alt = self.alt & alt_mask(r) != 0;
        match (r, alt) {
            (Row::Freq, false) => Field::Freq,
            (Row::Freq, true) => Field::Period,
            (Row::Ampl, false) => Field::Ampl,
            (Row::Ampl, true) => Field::High,
            (Row::Offset, false) => Field::Offset,
            (Row::Offset, true) => Field::Low,
            (Row::Symmetry, _) => Field::Symmetry,
            (Row::Width, false) => Field::Width,
            (Row::Width, true) => Field::Duty,
            (Row::Edge, false) => Field::Rise,
            (Row::Edge, true) => Field::Fall,
            (Row::Type, _) => Field::Type,
            (Row::Load, _) if s.high_z() => Field::HighZ,
            (Row::Load, _) => Field::Ohm,
            // No `Field` (see `MField`): the key / view paths branch on `Row::is_mod` first.
            (
                Row::Mod
                | Row::Stop
                | Row::Spacing
                | Row::Depth
                | Row::Deviation
                | Row::Cycles
                | Row::Noise,
                _,
            ) => Field::Type,
        }
    }
    pub fn field(&self, s: &GenSettings) -> Field {
        self.field_of(s, self.row(s))
    }

    /// Lowest cursor digit of a field: the width's resolution is one permille of the period (Shape::Pulse duty).
    fn min_e(&self, s: &GenSettings, f: Field, sp: &Spec) -> i32 {
        if f != Field::Width {
            return sp.min_e;
        }
        let res = s.period_ns().div_ceil(1000);
        let mut e = sp.min_e;
        while pow10(e - sp.base) < res as i64 && e < sp.max_e {
            e += 1;
        }
        e
    }
    /// Digit range of the cursor: free over all digits of the field, the leading zeros up to the
    /// cursor digit are shown.
    fn cursor_range(&self, s: &GenSettings, f: Field, sp: &Spec) -> (i32, i32) {
        let lo = self.min_e(s, f, sp);
        (lo, sp.max_e.max(lo))
    }
    /// The cursor digit of the field (exponent of the unit).
    pub fn cursor(&self, s: &GenSettings, f: Field) -> Option<i32> {
        let sp = spec(f)?;
        let (lo, hi) = self.cursor_range(s, f, &sp);
        Some(i32::from(self.digit[f as usize]).clamp(lo, hi))
    }

    /// Up/Down: the cursor digit +-1 with carry (Type: next/previous shape). (the setting changed, the limit cut
    /// the step short or refused it).
    fn step(&self, s: &mut GenSettings, up: bool) -> (bool, bool) {
        let f = self.field(s);
        let before = *s;
        let sign = if up { 1 } else { -1 };
        let mut clipped = false;
        match spec(f) {
            Some(sp) => {
                let e = self.cursor(s, f).unwrap_or(sp.min_e);
                let want = s.get(f) + sign * pow10(e - sp.base);
                s.set(f, want);
                clipped = s.get(f) != want;
            }
            None if f == Field::Type => s.set(f, self.type_target(s, sign)),
            None => {}
        }
        (*s != before, clipped)
    }

    /// A step the limit cut short: the Offset / Freq / Period notes (the amplitude one is set by `key`).
    #[inline(never)]
    fn note_clipped(&mut self, s: &GenSettings, up: bool) {
        match self.field(s) {
            Field::Offset => self.refused = Clip::Offset,
            f @ (Field::Freq | Field::Period) => {
                // Period runs the other way: Up = longer = lower frequency.
                let to_max = up == (f == Field::Freq);
                self.refused = if to_max { Clip::FreqMax } else { Clip::FreqMin };
            }
            _ => {}
        }
    }

    /// Up on the Amplitude field refused by the limit by the last key: (largest amplitude in mV, the load in Ohm; None
    /// = High Z). The other fields' limits have no note text yet.
    pub fn limit_refused(&self, s: &GenSettings) -> Option<(i64, Option<u16>)> {
        self.limit_refused.map(|mv| (mv, s.load_ohm()))
    }

    /// Up / Down on the Offset field cut short or refused by the level limit by the last key: the largest offset
    /// magnitude (mV) the amplitude leaves (peak - amplitude / 2).
    pub fn offset_limit_refused(&self, s: &GenSettings) -> Option<i64> {
        (self.refused == Clip::Offset).then(|| s.offset_room())
    }

    /// Up / Down on the Frequency or Period field cut short or refused at the shape's top frequency
    /// (`FreqLimit::Max(uHz)`) or at the lowest frequency (`Min`) by the last key. On Period the direction is
    /// reversed (Up = longer = lower frequency).
    pub fn freq_limit_refused(&self, s: &GenSettings) -> Option<FreqLimit> {
        match self.refused {
            Clip::FreqMax => Some(FreqLimit::Max(s.shape().max_uhz())),
            Clip::FreqMin => Some(FreqLimit::Min),
            _ => None,
        }
    }

    pub fn key(&mut self, s: &mut GenSettings, key: Key) -> GenEvent {
        self.note = "";
        self.limit_refused = None;
        self.refused = Clip::None;
        let rows = self.list(s).n;
        self.sel = self.sel.min(rows - 1);
        let ev = if self.row(s).is_mod()
            && matches!(key, Key::F2 | Key::Up | Key::Down | Key::Left | Key::Right)
        {
            self.mod_key(s, key)
        } else {
            let ev = self.shape_key(s, key, rows);
            self.scroll = window(self.scroll, self.sel, self.list(s).n, MAX_ROWS);
            ev
        };
        self.type_from = 0; // a failed file selection steers only the next key
        ev
    }

    /// F2 / Up / Down / Left / Right on a modulation row.
    fn mod_key(&mut self, s: &mut GenSettings, key: Key) -> GenEvent {
        let r = self.row(s);
        let alt = self.alt & MOD_ALT != 0;
        let up = key == Key::Up;
        let Some(m) = MField::of(r, alt) else {
            return match (r, key) {
                // Mod: the mode; Spacing: Lin / Log.
                (Row::Mod, Key::Up | Key::Down) => {
                    let i = ModMode::ALL.iter().position(|&m| m == s.modulation.mode).unwrap_or(0);
                    let n = ModMode::ALL.len();
                    s.set_mod_mode(ModMode::ALL[if up { (i + 1) % n } else { (i + n - 1) % n }]);
                    // The new mode's rows start on their first field; the cursor stays inside the shorter list.
                    self.alt &= !MOD_ALT;
                    self.clamp_sel(s);
                    GenEvent::Changed
                }
                (Row::Spacing, Key::Up | Key::Down) => {
                    s.modulation.set_log(!s.modulation.log());
                    GenEvent::Changed
                }
                // Noise: the level 0 (Off) ..= 7, wrapping like Mod.
                (Row::Noise, Key::Up | Key::Down) => {
                    let n = i64::from(NOISE_MAX) + 1;
                    let k = i64::from(s.noise());
                    s.set_noise((k + if up { 1 } else { n - 1 }) % n);
                    GenEvent::Changed
                }
                _ => GenEvent::Ignored,
            };
        };
        let sp = m.spec();
        match key {
            Key::F2 => {
                // Row::Stop / Depth / Deviation / Cycles: the F2 pair.
                self.alt ^= MOD_ALT;
                GenEvent::Redraw
            }
            Key::Left | Key::Right => {
                let e = self.mcursor(s, m) + if key == Key::Left { 1 } else { -1 };
                self.set_mcursor(s, m, e);
                GenEvent::Redraw
            }
            _ => {
                let before = s.modulation;
                let step = (if up { 1 } else { -1 }) * pow10(self.mcursor(s, m) - sp.base);
                let f = s.f_uhz();
                let lim = GenMod::dev_limit_hz(f, s.shape().max_uhz());
                let md = &mut s.modulation;
                match m {
                    MField::Dev => {
                        md.set_f2_hz((m.get(md) + step).min(i64::from(lim)));
                    }
                    MField::Stop => md.set_f2_hz(m.get(md) + step),
                    MField::Time => md.set_sweep_time_ms(m.get(md) + step),
                    MField::Depth => md.set_depth(m.get(md) + step),
                    MField::Rate => md.set_rate_dhz(m.get(md) + step),
                    MField::Cycles => {
                        // More cycles lengthen the shortest period (the count setter reclamps it).
                        md.set_count(m.get(md) + step, f);
                    }
                    MField::Period => {
                        if md.manual() {
                            // Up leaves Manual (at the kept period, at least the shortest); Down stays.
                            if up {
                                md.set_manual(false);
                                md.set_burst_period_us(i64::from(md.burst_period_us()), f);
                            }
                        } else if m.get(md) + step < i64::from(md.burst_min_us(f)) {
                            // Below the shortest period: Manual.
                            md.set_manual(true);
                        } else {
                            md.set_burst_period_us(m.get(md) + step, f);
                        }
                    }
                }
                if s.modulation != before {
                    s.reclamp_levels(); // a new sweep stop / FM deviation moves the amplitude limit
                    GenEvent::Changed
                } else {
                    GenEvent::Redraw
                }
            }
        }
    }

    /// The cursor digit (exponent of the unit) of a modulation field.
    fn mcursor(&self, s: &GenSettings, m: MField) -> i32 {
        let sp = m.spec();
        let (b, sh) = Self::mslot(s, m);
        (sp.min_e + i32::from((self.mdig[b] >> sh) & 15)).clamp(sp.min_e, sp.max_e)
    }
    fn set_mcursor(&mut self, s: &GenSettings, m: MField, e: i32) {
        let sp = m.spec();
        let (b, sh) = Self::mslot(s, m);
        let n = (e.clamp(sp.min_e, sp.max_e) - sp.min_e) as u8;
        self.mdig[b] = self.mdig[b] & !(15 << sh) | n << sh;
    }
    /// Byte and shift of a modulation field's cursor nibble (`mdig`).
    fn mslot(s: &GenSettings, m: MField) -> (usize, u32) {
        ((s.modulation.mode as usize).saturating_sub(1).min(3), if m.secondary() { 4 } else { 0 })
    }

    /// Value text of a modulation row and the char index of its cursor digit.
    fn mod_value(&self, s: &GenSettings, r: Row) -> (Text24, Option<usize>) {
        let mut t = Text24::new();
        let md = &s.modulation;
        match (r, MField::of(r, self.alt & MOD_ALT != 0)) {
            (Row::Mod, _) => {
                let _ = t.write_str(md.mode.name());
            }
            (Row::Noise, _) => noise_text(&mut t, s),
            (Row::Spacing, _) => {
                let _ = t.write_str(if md.log() { "Log" } else { "Lin" });
            }
            (_, Some(MField::Period)) if md.manual() => {
                let _ = t.write_str("Manual");
            }
            (_, Some(m)) => {
                let sp = m.spec();
                let idx = format(&mut t, m.get(md), &sp, self.mcursor(s, m), sp.min_e);
                return (t, Some(idx));
            }
            _ => {}
        }
        (t, None)
    }

    /// The other keys (F1, F3, F4, Run/Stop, a shape row's F2 / Up / Down / Left / Right).
    fn shape_key(&mut self, s: &mut GenSettings, key: Key, rows: u8) -> GenEvent {
        match key {
            Key::F1 => {
                let i = Kind::ALL.iter().position(|&k| k == s.kind).unwrap_or(0);
                self.set_kind(s, Kind::ALL[(i + 1) % Kind::ALL.len()]);
                GenEvent::Changed
            }
            Key::F2 => match self.field(s) {
                Field::Type => {
                    s.set(Field::Type, self.type_target(s, 1));
                    GenEvent::Changed
                }
                Field::Ohm | Field::HighZ => {
                    s.set_high_z(!s.high_z());
                    GenEvent::Changed
                }
                Field::Symmetry => GenEvent::Ignored,
                _ => {
                    self.alt ^= alt_mask(self.row(s));
                    GenEvent::Redraw
                }
            },
            Key::F3 => {
                self.sel = (self.sel + rows - 1) % rows;
                GenEvent::Redraw
            }
            Key::F4 => {
                self.sel = (self.sel + 1) % rows;
                GenEvent::Redraw
            }
            Key::Up | Key::Down => {
                let (changed, clipped) = self.step(s, key == Key::Up);
                if clipped && key == Key::Up && self.field(s) == Field::Ampl {
                    self.limit_refused = Some(s.ampl_max());
                }
                if clipped {
                    self.note_clipped(s, key == Key::Up);
                }
                if changed { GenEvent::Changed } else { GenEvent::Redraw }
            }
            Key::Left | Key::Right => {
                let f = self.field(s);
                let Some(sp) = spec(f) else { return GenEvent::Ignored };
                let (lo, hi) = self.cursor_range(s, f, &sp);
                let e = self.cursor(s, f).unwrap_or(lo) + if key == Key::Left { 1 } else { -1 };
                self.digit[f as usize] = e.clamp(lo, hi) as i8;
                GenEvent::Redraw
            }
            Key::RunStop => {
                s.on = !s.on;
                GenEvent::Output(s.on)
            }
            // scope keys: the fw shows the note line text
            k if crate::note::scope_key_refused(k) => GenEvent::Redraw,
            _ => GenEvent::Ignored,
        }
    }

    /// Value text of a field and the char index of its cursor digit.
    pub fn value_text(&self, s: &GenSettings, f: Field) -> (Text24, Option<usize>) {
        let mut t = Text24::new();
        match f {
            Field::Type => {
                let _ = t.write_str(type_name(s.arb()));
                (t, None)
            }
            Field::HighZ => {
                let _ = t.write_str("High Z");
                (t, None)
            }
            _ => match (spec(f), self.cursor(s, f)) {
                (Some(sp), Some(cur)) => {
                    let lo = self.min_e(s, f, &sp);
                    let idx = format(&mut t, s.get(f), &sp, cur, lo);
                    (t, Some(idx))
                }
                _ => (t, None),
            },
        }
    }
}

/// The Noise row's value: "Off", else the noise the level adds, peak-to-peak at the load (`GenSettings::noise_uvpp`):
/// 2 decimals below 10 mV, 1 below 100 mV, whole mV above.
fn noise_text(t: &mut Text24, s: &GenSettings) {
    let k = s.noise();
    if k == 0 {
        let _ = t.write_str("Off");
        return;
    }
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
    let _ = t.write_str(" mVpp");
}

/// `v` (10^base units) with the digits from the leading one (or the cursor's) down to at most 8 significant ones
/// (never above the cursor or below `lo_e`); returns the cursor digit's char index.
fn format(t: &mut Text24, v: i64, s: &Spec, cur: i32, lo_e: i32) -> usize {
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
    let lowest = cur.min((top - 7).max(lo_e));
    let q = div_round_u(a, pow10(lowest - s.base) as u64);
    // Rounding carried into a new leading digit.
    top = top.max(lead_e(q, lowest));
    let top = top.max(p);
    let digit = |e: i32| if e < lowest { 0 } else { (q / pow10(e - lowest) as u64) % 10 };
    let sign = usize::from(v < 0);
    if v < 0 {
        let _ = t.write_char('-');
    }
    for e in (p..=top).rev() {
        let _ = write!(t, "{}", digit(e));
    }
    if lowest < p {
        let _ = t.write_char('.');
        for e in (lowest..p).rev() {
            let _ = write!(t, "{}", digit(e));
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
    let _ = t.write_str(prefix);
    let _ = t.write_str(s.unit);
    if cur >= p {
        sign + (top - cur) as usize
    } else {
        sign + (top - p + 1) as usize + 1 + (p - 1 - cur) as usize
    }
}

/// Rows shown at once (the window over the shape's menu + the modulation rows, `GenUi::scroll`); the shape menus
/// have at most this many.
const MAX_ROWS: usize = 6;

/// One parameter row as drawn: label, value text, the digit-cursor position in it (selected row only).
#[derive(Clone, Copy)]
struct RowView {
    label: &'static str,
    value: Text24,
    cursor: Option<usize>,
}

/// What the generator screen shows: built by `view` from the settings + the screen state, read by `draw`.
#[derive(Clone, Copy)]
pub struct GenView {
    /// Shape name (+ the arb waveform's) in the top bar.
    title: Text24,
    /// Output state (top bar): on, off, or off with the note why it went off.
    out: Output,
    /// Preview shape and frequency.
    shape: gen::Shape,
    f_uhz: u64,
    /// The visible window of the rows (`window`), `n_rows` of them, `sel` relative to its top.
    rows: [RowView; MAX_ROWS],
    n_rows: u8,
    sel: u8,
    /// Rows above / below the window (the scroll marks).
    more_above: bool,
    more_below: bool,
    /// Soft key 1 label (the shape name) and 2 (the selected field's alternate, if any).
    wave: &'static str,
    alternate: Option<&'static str>,
    /// The top bar's power symbol .
    power: PowerShown,
}

/// The output state the GEN page shows (each look its own text and colours).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    On,
    Off,
    /// Off, with the note why it went off (`GenUi::note`).
    Note(&'static str),
}

impl GenView {
    /// The top bar title: the shape name, for an Arb + " " + the Type (built-in name or ARB<n>).
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// The view with the power symbol `p` (screen::draw_gen: `Screen::power`).
    pub fn with_power(self, p: PowerShown) -> Self {
        GenView { power: p, ..self }
    }
}

/// The generator screen's view of the settings `s` and the screen state `g` (every row formatted).
pub fn view(s: &GenSettings, g: &GenUi) -> GenView {
    view_rows(s, g, MAX_ROWS, |_| true)
}

/// `view` for the band of `f` (screen::draw_gen): a row whose text rows (`row_rows`) miss the band is
/// left unformatted (empty; `draw_with` skips it in this band), so a band formats only the rows it draws.
/// `menu_open` (`Menu::is_open`) shows only the `page::MENU_ROWS` rows that end above the open menu
/// (the fresh tab chip over rows 184..195 would clip the next ones); the window re-follows the selected row for this
/// frame only (`GenUi::scroll` is not written), so the closed frame comes back unchanged.
pub fn view_in(s: &GenSettings, g: &GenUi, f: &Frame, menu_open: bool) -> GenView {
    let rows = if menu_open { page::MENU_ROWS } else { MAX_ROWS };
    view_rows(s, g, rows, |i| {
        let (y0, y1) = row_rows(i);
        f.rows_hit(y0, y1)
    })
}

/// `view` of a window of at most `rows` rows (<= `MAX_ROWS`), formatting only the visible rows `i` with `wanted(i)`.
fn view_rows(s: &GenSettings, g: &GenUi, rows: usize, wanted: impl Fn(usize) -> bool) -> GenView {
    let mut title = Text24::new();
    let _ = title.write_str(s.kind.name());
    if s.kind == Kind::Arb {
        let _ = write!(title, " {}", type_name(s.arb()));
    }
    let out = match (s.on, g.note) {
        (true, _) => Output::On,
        (false, "") => Output::Off,
        (false, note) => Output::Note(note),
    };
    let l = g.list(s);
    let sel = usize::from(g.sel).min(usize::from(l.n) - 1);
    let first = usize::from(window(g.scroll, sel as u8, l.n, rows));
    let shown = (usize::from(l.n) - first).min(rows);
    let mut rows_v = [RowView { label: "", value: Text24::new(), cursor: None }; MAX_ROWS];
    for (i, &r) in l.r[first..first + shown].iter().enumerate() {
        if !wanted(i) {
            continue;
        }
        let cur = first + i == sel;
        let (label, value, idx) = if r.is_mod() {
            let m = MField::of(r, g.alt & MOD_ALT != 0);
            let (value, idx) = g.mod_value(s, r);
            (
                m.map_or(
                    match r {
                        Row::Mod => "Mod",
                        Row::Noise => "Noise",
                        _ => "Spacing",
                    },
                    MField::label,
                ),
                value,
                idx,
            )
        } else {
            let field = g.field_of(s, r);
            let (value, idx) = g.value_text(s, field);
            (field.label(), value, idx)
        };
        rows_v[i] = RowView { label, value, cursor: if cur { idx } else { None } };
    }
    let sel_row = l.r[sel];
    let alternate = if sel_row.is_mod() {
        MField::other(sel_row, g.alt & MOD_ALT != 0)
    } else {
        g.field(s).alternate()
    };
    GenView {
        title,
        out,
        shape: s.shape(),
        f_uhz: s.f_uhz(),
        rows: rows_v,
        n_rows: shown as u8,
        sel: (sel - first) as u8,
        more_above: first > 0,
        more_below: first + shown < usize::from(l.n),
        wave: s.kind.name(),
        alternate,
        power: PowerShown::default(),
    }
}

/// The whole generator screen (opaque: no FPGA trace layer shows through); no file table loaded.
pub fn draw(f: &mut Frame, v: &GenView) {
    draw_with(f, v, &gen::TablePreview::new());
}

/// `draw` with the file table `table`: a Type ARB<n> preview draws the table when it holds slot n,
/// else the note "No table loaded". No preview cache: `curve` fills its own (`draw_cached` with an empty cache).
pub fn draw_with(f: &mut Frame, v: &GenView, table: &gen::TablePreview) {
    draw_cached(f, v, table, &PreviewCache::EMPTY);
}

/// A Type ARB<n> preview whose file table is not loaded (`table` holds another slot or none): the page draws its note.
fn table_missing(shape: gen::Shape, table: &gen::TablePreview) -> bool {
    matches!(shape, gen::Shape::File(n) if table.slot() != n)
}

/// The preview curve, two periods over the `PREVIEW` columns: `put(f, px, lo, hi)` draws column `px` from row `lo` to
/// row `hi` (the rows between the last column's sample and this one's; the first column lo = hi). A sample's row offset
/// (sample x PREVIEW_H / full) counts up from the page's `CURVE_BOTTOM`. The caller checks the band and the note.
fn curve(
    f: &mut Frame,
    shape: gen::Shape,
    f_uhz: u64,
    table: &gen::TablePreview,
    cache: &PreviewCache,
    mut put: impl FnMut(&mut Frame, i32, i32, i32),
) {
    let a = PREVIEW;
    let h = page::PREVIEW_H;
    let w = (a.x1 - a.x0 + 1) as usize;
    let file = matches!(shape, gen::Shape::File(_));
    // The cached period of this setting; else (no or another setting cached: `draw`, a band draw
    // before `update`) this draw fills its own, so a curve is sampled only by `PreviewCache::fill`
    let mut own = PreviewCache::EMPTY;
    let vals = if file {
        None
    } else {
        Some(cache.get(shape, f_uhz).unwrap_or_else(|| own.fill(shape, f_uhz)))
    };
    let mut last: Option<i32> = None;
    for x in 0..w {
        // the row offset of the column's sample above the bottom row (s x h / full)
        let off = match vals {
            // column x of the second period = column x - PREVIEW_COLS (`PreviewCache::fill`; it holds the offset itself)
            Some(c) => i64::from(c[x % gen::PREVIEW_COLS]),
            None => {
                // two periods over the area; a file table keeps PREVIEW_COLS columns of one period (w = 2 x PREVIEW_COLS,
                // `col` wraps the second period)
                #[cfg(test)]
                sample_count::bump();
                i64::from(table.col(x)) * h / 255
            }
        };
        let y = page::CURVE_BOTTOM - off as i32;
        let px = a.x0 + x as i32;
        let l = last.unwrap_or(y);
        put(f, px, l.min(y), l.max(y));
        last = Some(y);
    }
}

// the preview's two periods are PREVIEW_COLS columns each (`PreviewCache` holds one period)
const _: () = assert!((PREVIEW.x1 - PREVIEW.x0 + 1) as usize == 2 * gen::PREVIEW_COLS);

/// One period of the GEN preview curve (`gen::PREVIEW_COLS` table samples, column c = sample
/// c x TABLE_LEN / PREVIEW_COLS = the sample `preview` takes for columns c and c + PREVIEW_COLS) of the setting `key`.
/// Held as the drawn row offset (sample x PREVIEW_H / FULL, < 256), one byte per column, not the
/// 12-bit sample: the y `preview` draws from it is the same, the fw static (UiState) 150 B smaller.
/// The fw keeps one (UiState::gen_preview) and calls `update` each pass before the band draw: it samples only when the
/// shown setting plays another table (`gen::same_table`), so the bands of an unchanged setting take no sample.
#[derive(Clone, Copy)]
pub struct PreviewCache {
    /// The setting the values are of (shape + frequency; the other fields do not change the table); None = empty.
    key: Option<Gen>,
    vals: [u8; gen::PREVIEW_COLS],
}

/// The preview's curve height in rows (the page's `PREVIEW_H`); the row offset of a sample fits a u8.
const PREVIEW_H: i64 = page::PREVIEW_H;
const _: () = assert!(PREVIEW_H >= 0 && PREVIEW_H <= u8::MAX as i64);

/// The row offset (above the curve's bottom row) of the table sample `s`, as `preview` draws a sampled column
/// (`gen::Sampler::at` gives 0..=FULL, so the offset is <= PREVIEW_H and fits).
fn row_off(s: u16) -> u8 {
    u8::try_from(i64::from(s) * PREVIEW_H / i64::from(gen::FULL)).unwrap_or(u8::MAX)
}

impl PreviewCache {
    pub const EMPTY: PreviewCache = PreviewCache { key: None, vals: [0; gen::PREVIEW_COLS] };

    /// Hold the curve of the setting `s` shows: refilled (PREVIEW_COLS `Sampler::at`) only when the cached setting plays
    /// another table; a file ARB is drawn from its loaded table (`TablePreview`) and takes none.
    pub fn update(&mut self, s: &GenSettings) {
        self.fill(s.shape(), s.f_uhz());
    }

    /// The period of (shape, f_uhz), sampled unless held (a file ARB: none, not read).
    fn fill(&mut self, shape: gen::Shape, f_uhz: u64) -> &[u8; gen::PREVIEW_COLS] {
        if matches!(shape, gen::Shape::File(_)) || self.get(shape, f_uhz).is_some() {
            return &self.vals;
        }
        let sampler = gen::Sampler::new(shape, f_uhz);
        for (c, v) in self.vals.iter_mut().enumerate() {
            #[cfg(test)]
            sample_count::bump_at();
            *v = row_off(sampler.at(c * gen::TABLE_LEN / gen::PREVIEW_COLS));
        }
        self.key = Some(Gen { shape, f_uhz, ..Gen::default() });
        &self.vals
    }

    /// The cached period when it is the table of (shape, f_uhz).
    fn get(&self, shape: gen::Shape, f_uhz: u64) -> Option<&[u8; gen::PREVIEW_COLS]> {
        let want = Gen { shape, f_uhz, ..Gen::default() };
        self.key.filter(|k| gen::same_table(k, &want)).map(|_| &self.vals)
    }
}

impl Default for PreviewCache {
    fn default() -> Self {
        PreviewCache::EMPTY
    }
}

/// The preview samples taken on this thread (one per file-table column drawn, one per `gen::Sampler::at` of
/// `PreviewCache::fill`); `take_at` = the `gen::Sampler::at` calls alone.
#[cfg(test)]
pub(crate) mod sample_count {
    extern crate std;
    std::thread_local!(static N: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
    pub(crate) fn bump() {
        N.with(|n| n.set(n.get() + 1));
    }
    /// The count since the last `take`.
    pub(crate) fn take() -> u32 {
        N.with(|n| n.replace(0))
    }
    std::thread_local!(static AT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
    /// A `gen::Sampler::at` (`take` counts it too).
    pub(crate) fn bump_at() {
        bump();
        AT.with(|n| n.set(n.get() + 1));
    }
    /// The `gen::Sampler::at` count since the last `take_at`.
    pub(crate) fn take_at() -> u32 {
        AT.with(|n| n.replace(0))
    }
}

#[cfg(test)]
impl GenView {
    pub(crate) fn n_rows(&self) -> usize {
        usize::from(self.n_rows)
    }
    pub(crate) fn sel(&self) -> usize {
        usize::from(self.sel)
    }
    /// Label and value text of the visible row `i`.
    pub(crate) fn row(&self, i: usize) -> (&str, &str) {
        (self.rows[i].label, self.rows[i].value.as_str())
    }
    pub(crate) fn more(&self) -> (bool, bool) {
        (self.more_above, self.more_below)
    }
    pub(crate) fn alternate(&self) -> Option<&'static str> {
        self.alternate
    }
}

#[cfg(test)]
impl GenUi {
    pub(crate) fn sel_for_test(&mut self, i: u8) {
        self.sel = i;
    }
}

#[cfg(test)]
mod preview_tests {
    extern crate std;
    use super::*;

    /// Pixel column x of a file table's preview shows table column x (x mod `PREVIEW_COLS`): the curve is not one column late.
    #[test]
    fn file_preview_pixel_column_reads_its_own_table_column() {
        let mut t = gen::TablePreview::new();
        for i in 0..gen::TABLE_LEN {
            // the column the sample belongs to, scrambled so a neighbouring column reads another height
            let c = i * gen::PREVIEW_COLS / gen::TABLE_LEN;
            t.sample(i, ((c * 7 % 256) as u16) << 6);
        }
        t.done(1);
        let mut spans = std::vec::Vec::new();
        crate::tests::image(|f| {
            spans.clear();
            curve(
                f,
                gen::Shape::File(1),
                1_000_000_000,
                &t,
                &PreviewCache::EMPTY,
                |_, px, lo, hi| spans.push((px, lo, hi)),
            );
        });
        assert_eq!(spans.len(), 2 * gen::PREVIEW_COLS);
        for &(px, lo, hi) in &spans {
            let x = (px - PREVIEW.x0) as usize;
            let y = page::CURVE_BOTTOM - (i64::from(t.col(x)) * page::PREVIEW_H / 255) as i32;
            assert!(lo <= y && y <= hi, "pixel column {x} does not reach table column {x}");
        }
    }
}
