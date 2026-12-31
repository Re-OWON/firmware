//! Generator screen; the Mode key switches the instrument to it (fw main.rs). Keys: F1 the shape
//! (Sine, Square, Ramp, Pulse, Arb), F2 the selected row's alternate (Frequency/Period,
//! Amplitude/High level, Offset/Low level, Width/Duty, Rise/Fall; Type: next built-in shape), F3/F4
//! the previous/next row, Left/Right the digit cursor, Up/Down the digit's value (long press = key
//! repeat, keyrep), Run/Stop the output on/off. Layout: a preview of two periods, the rows below
//! it, the selected row green with the edited digit underlined; the load is a row of every shape
//! (F2: Ohm / High Z, 1..10000 ohm). Levels are AT THE LOAD (gen.rs): amplitude >= 10 mVpp, every
//! level within +-peak, peak = half the record's largest open-circuit amplitude (default 5 Vpp).

use crate::Frame;
use crate::band_work::{BandWork, Direct};
use crate::main_screen::PowerShown;
use crate::menu::Key;
use crate::quantity::QuantityBuf;
use crate::text::{Text24, fixed, write_dec};
use core::fmt::Write;
use scope_core::gen::Gen;
pub use scope_core::gen_settings::{AMPL_MIN_MV, DEFAULT_MAX_OC_MV, Field, GenSettings, Kind};
use scope_core::gen_settings::{FIELDS, ModField, ModMode, NOISE_MAX, TYPE_COUNT, type_name};
use scope_core::num::div_round_u;

mod preview;
mod rows;
mod view;

// The page drawing: a child module, so its symbols stay under `gen_screen::` (cold: mcu/README.md,
// flash placement); pub(crate) for the test files (row geometry).
#[path = "fresh_look/gen_page.rs"]
pub(crate) mod page;
use page::row_rows;
pub use page::{PREVIEW, draw_cached};
pub use preview::PreviewCache;
use preview::{curve, table_missing};
use rows::MAX_LIST;
pub use rows::Row;
use rows::{
    MOD_ALT, RowList, Spec, alt_mask, format, mod_field, mod_rows, mod_spec, noise_text, pow10,
    rows, secondary, spec, window,
};
pub(crate) use rows::{field_alternate, field_label};
use view::MAX_ROWS;
pub use view::{GenView, Output, view_in};
// host and test renderers only; the firmware draws `view_in` + `draw_cached`
#[cfg(any(test, feature = "test-support"))]
pub use view::view;

/// The frequency limit a Freq / Period step ran into (`GenUi::freq_limit_refused`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreqLimit {
    /// The shape's top frequency (uHz).
    Max(u64),
    /// `scope_core::gen::MIN_UHZ`.
    Min,
}

/// Which limit the last key's step ran into, or which other row's values the key cut (one byte:
/// `GenUi` is copied and compared on every key and in the main loop, a bigger field cost ~4 KB of
/// hot flash through inlining).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clip {
    None,
    Ampl,
    Offset,
    FreqMax,
    FreqMin,
    /// Any other field (High, Low, Symmetry, Width, Duty, Rise, Fall, the modulation rows) or an
    /// Amplitude Down: the step did not move at the field's limit.
    Edge,
    /// The key of another row cut the levels (High / Low, so Amplitude and Offset too).
    Levels,
    /// The key of another row or of the other edge cut the Rise or Fall of a pulse.
    Edges,
}

/// Why the generator did not do what the key asked: the output is off, or the edit is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenNote {
    None,
    /// No generator calibration record.
    NoCal,
    /// The FPGA image has no generator.
    OtherImage,
    /// A file load runs: the edit is refused.
    Busy,
    /// This model has no generator.
    NoGenerator,
}

impl GenNote {
    pub const ALL: [GenNote; 5] =
        [GenNote::None, GenNote::NoCal, GenNote::OtherImage, GenNote::Busy, GenNote::NoGenerator];

    /// The shown text; "" = no note.
    pub const fn text(self) -> &'static str {
        match self {
            GenNote::None => "",
            GenNote::NoCal => "No gen cal",
            GenNote::OtherImage => "Not clean image",
            GenNote::Busy => "Busy",
            GenNote::NoGenerator => "No generator",
        }
    }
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

/// The GEN page's own state, the part the page draws (for the host render, uirender --gen
/// `GENUI=`; `digit` is indexed by `Field`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenUiState {
    /// Selected row index into `rows(kind)`.
    pub sel: u8,
    /// Bit per `Row` (all modulation rows share `rows::MOD_ALT`): the row shows its alternate
    /// field.
    pub alt: u8,
    /// First visible row of the 6-row window (`window`).
    pub scroll: u8,
    /// Digit cursor per field (exponent of the `unit`).
    pub digit: [i8; FIELDS],
    /// Digit cursor per modulation field: byte = mode - 1, low nibble = the row's first field, high
    /// = its F2 partner; a nibble is the exponent minus the field's lowest digit (`mod_spec`).
    pub mdig: [u8; 4],
    /// Shown until the next key.
    pub note: GenNote,
}

/// The generator screen's own state: the drawn part (`GenUiState`) and the notes of the last key.
/// The settings (`GenSettings`, with the output on / off) are the app's (`App::gen`) and are passed
/// to every key and draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenUi {
    st: GenUiState,
    /// The limit the last key's step ran into or the other row it cut (fw: the note line); cleared
    /// by the next key.
    /// The values (largest amplitude, largest offset, shape top) are read from the unchanged state.
    refused: Clip,
    /// The Type value of a file selection whose load failed (`App` `Command::GenArbRevert`; 0 =
    /// none): the next Type key (F2 Next, Up / Down) steps from it, so a missing ARB<n>.CSV is
    /// stepped past, never a trap; any key ends it. Not drawn (not in `GenUiState`); one byte (it
    /// fills padding: `Drawn` holds a `GenUi`, screen_tests size guard).
    type_from: u8,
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
            st: GenUiState {
                sel: 0,
                alt: 0,
                scroll: 0,
                digit,
                // Sweep Stop 1 kHz / Time 100 ms digit; AM Depth 10 % / Rate 1 Hz; FM Dev 1 kHz /
                // Rate 1 Hz; Burst Cycles 1 / Period 1 ms.
                mdig: [0x23, 0x12, 0x13, 0x30],
                note: GenNote::None,
            },
            refused: Clip::None,
            type_from: 0,
        }
    }

    /// The note of a refused key or a failed write, shown until the next key.
    pub fn set_note(&mut self, note: GenNote) {
        self.st.note = note;
    }
    /// The note's text ("" = none); code that decides reads `state().note`.
    pub fn note(&self) -> &'static str {
        self.st.note.text()
    }

    /// A file selection failed (no file, bad file): `failed` = the Type value it selected (a file
    /// slot, never 0); the App calls `type_from_end` when the Type changed since (the failed slot
    /// is not next to the shown one).
    pub fn type_failed(&mut self, failed: u8) {
        self.type_from = failed;
    }
    pub fn type_from_end(&mut self) {
        self.type_from = 0;
    }

    /// The Type value a Type key steps from: the failed file selection (Arb kind), else the current
    /// one.
    fn type_base(&self, s: &GenSettings) -> u8 {
        if self.type_from != 0 && s.kind == Kind::Arb { self.type_from } else { s.arb() }
    }

    /// The Type value a Type key (`sign` +1 next / Up, -1 Down) selects: one on from `type_base`,
    /// but a step that lands on the shown value (the failed slot lies on the other side) goes on
    /// from the shown value instead (ARB2 failed: Down = built-in 15, not ARB1 again). A step up
    /// from an SCPI-only frame (past the list's end) wraps to the first entry.
    fn type_target(&self, s: &GenSettings, sign: i64) -> i64 {
        let wrap = |t: i64| if t >= TYPE_COUNT as i64 { 0 } else { t };
        let t = wrap(i64::from(self.type_base(s)) + sign);
        if t == i64::from(s.arb()) { wrap(t + sign) } else { t }
    }

    /// What the GEN page draws from this state (uirender --gen `GENUI=`):
    /// the selection, the alternate-field bits, the window, the digit cursors and the output note.
    /// The limit notes of the last key (`refused`) are not in it: the fw shows them on the note
    /// line (`NOTE?`), not on this page.
    pub fn state(&self) -> GenUiState {
        self.st
    }

    /// The state `st` (a host render of a read-back state); the limit notes of the last
    /// key are cleared.
    pub fn set_state(&mut self, st: &GenUiState) {
        *self = GenUi { st: *st, ..GenUi::new() };
    }

    /// The row cursor stays in the menu of the settings' shape (after `GenSettings::set_kind` / a
    /// remote shape change).
    pub fn clamp_sel(&mut self, s: &GenSettings) {
        let n = self.list(s).n;
        self.st.sel = self.st.sel.min(n - 1);
        self.st.scroll = window(self.st.scroll, self.st.sel, n, MAX_ROWS);
    }

    /// The screen's rows: the shape's menu + the load, then Mod and the mode's rows.
    fn list(&self, s: &GenSettings) -> RowList {
        let mut l = RowList { r: [Row::Freq; MAX_LIST], n: 0 };
        let extra = mod_rows(s.modulation().mode());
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

    pub fn row(&self, s: &GenSettings) -> Row {
        let l = self.list(s);
        l.r[usize::from(self.st.sel).min(usize::from(l.n) - 1)]
    }
    pub fn field_of(&self, s: &GenSettings, r: Row) -> Option<Field> {
        // DC has no Low level (its amplitude is a pseudo value): its Offset row never shows the
        // alternate, whatever F2 chose in a shape that has one (`alt` survives F1).
        let alt = self.st.alt & alt_mask(r) != 0 && !(s.kind == Kind::Dc && r == Row::Offset);
        match (r, alt) {
            (Row::Freq, false) => Some(Field::Freq),
            (Row::Freq, true) => Some(Field::Period),
            (Row::Ampl, false) => Some(Field::Ampl),
            (Row::Ampl, true) => Some(Field::High),
            (Row::Offset, false) => Some(Field::Offset),
            (Row::Offset, true) => Some(Field::Low),
            (Row::Symmetry, _) => Some(Field::Symmetry),
            (Row::Width, false) => Some(Field::Width),
            (Row::Width, true) => Some(Field::Duty),
            (Row::Edge, false) => Some(Field::Rise),
            (Row::Edge, true) => Some(Field::Fall),
            (Row::Type, _) => Some(Field::Type),
            (Row::Load, _) if s.high_z() => Some(Field::HighZ),
            (Row::Load, _) => Some(Field::Ohm),
            // No `Field` (see `ModField`).
            (
                Row::Mod
                | Row::Stop
                | Row::Spacing
                | Row::Depth
                | Row::Deviation
                | Row::Cycles
                | Row::Noise,
                _,
            ) => None,
        }
    }
    /// The label F2 offers on the selected row: what the key switches to. None: F2 does nothing
    /// there, and the key is ignored (`key`). A modulation row names the other field of its pair;
    /// DC's Offset has no alternate (`field_of`).
    pub(crate) fn f2_label(&self, s: &GenSettings) -> Option<&'static str> {
        let row = self.row(s);
        if row.is_mod() {
            return mod_field(row, self.st.alt & MOD_ALT == 0).map(ModField::label);
        }
        match self.field_of(s, row) {
            Some(Field::Offset) if s.kind == Kind::Dc => None,
            f => f.and_then(field_alternate),
        }
    }

    pub fn field(&self, s: &GenSettings) -> Option<Field> {
        self.field_of(s, self.row(s))
    }

    /// Lowest cursor digit of a field: the width's resolution is one permille of the period
    /// (Shape::Pulse duty).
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
        Some(i32::from(self.st.digit[f as usize]).clamp(lo, hi))
    }

    /// Up/Down: the cursor digit +-1 with carry (Type: next/previous shape). (the setting changed,
    /// the limit cut the step short or refused it).
    fn step(&self, s: &mut GenSettings, field: Option<Field>, up: bool) -> (bool, bool) {
        let Some(f) = field else { return (false, false) };
        let before = *s;
        let sign = if up { 1 } else { -1 };
        let mut clipped = false;
        match spec(f) {
            Some(sp) => {
                let e = self.cursor(s, f).unwrap_or(sp.min_e);
                let want = s.get(f) + sign * pow10(e - sp.base);
                let duty0 = s.get(Field::Duty);
                s.set(f, want);
                if f == Field::Width {
                    // The width is stored as whole permille of the period: a rounded step is no
                    // limit; only a duty outside 1..=999 permille is. A step that rounds back to
                    // the old duty moves it by one permille in the key's direction.
                    let period = s.get(Field::Period).max(1);
                    let raw = div_round_u(want.clamp(0, period) as u64 * 1000, period as u64);
                    clipped = want > period || !(1..=999).contains(&raw);
                    if s.get(Field::Duty) == duty0 {
                        s.set(Field::Duty, duty0 + sign);
                        clipped |= s.get(Field::Duty) == duty0;
                    }
                } else {
                    clipped = s.get(f) != want;
                }
            }
            None if f == Field::Type => {
                s.set(f, self.type_target(s, sign));
            }
            None => {}
        }
        (*s != before, clipped)
    }

    /// A step the limit cut short: the Offset / Freq / Period notes (the amplitude one is set by
    /// `key`).
    #[inline(never)]
    fn note_clipped(&mut self, field: Option<Field>, up: bool) {
        match field {
            Some(Field::Offset) => self.refused = Clip::Offset,
            Some(f @ (Field::Freq | Field::Period)) => {
                // Period runs the other way: Up = longer = lower frequency.
                let to_max = up == (f == Field::Freq);
                self.refused = if to_max { Clip::FreqMax } else { Clip::FreqMin };
            }
            _ => {}
        }
    }

    /// Up on the Amplitude field refused by the limit by the last key: (largest amplitude in mV,
    /// the load in Ohm; None = High Z). Offset, Freq and Period: `offset_limit_refused`,
    /// `freq_limit_refused`.
    pub fn limit_refused(&self, s: &GenSettings) -> Option<(u32, Option<u16>)> {
        (self.refused == Clip::Ampl).then(|| (s.ampl_max(), s.load_ohm()))
    }

    /// Up / Down on the Offset field cut short or refused by the level limit by the last key: the
    /// largest offset magnitude (mV) the amplitude leaves (peak - amplitude / 2).
    pub fn offset_limit_refused(&self, s: &GenSettings) -> Option<u32> {
        (self.refused == Clip::Offset).then(|| s.offset_room())
    }

    /// Up / Down on a field other than Amplitude Up, Offset, Frequency and Period (High, Low, the
    /// smallest Amplitude, Duty, the modulation rows ...) that did not move, or that the last key
    /// cut short at the field's limit.
    pub fn edge_refused(&self) -> bool {
        self.refused == Clip::Edge
    }

    /// Up / Down on the Frequency or Period field cut short or refused at the shape's top frequency
    /// (`FreqLimit::Max(uHz)`) or at the lowest frequency (`Min`) by the last key, or F1 to a shape
    /// whose top frequency cut the one set (`Max`). On Period the direction is reversed (Up =
    /// longer = lower frequency).
    pub fn freq_limit_refused(&self, s: &GenSettings) -> Option<FreqLimit> {
        match self.refused {
            Clip::FreqMax => Some(FreqLimit::Max(s.shape().max_uhz())),
            Clip::FreqMin => Some(FreqLimit::Min),
            _ => None,
        }
    }

    /// The note a GEN step the limit cut short raises: amplitude past the load limit, offset past
    /// the level limit, frequency / period past the shape's top or the lowest frequency, a step
    /// that did not move; or a key that cut the values of another row. At most one applies.
    pub fn limit_message<'a>(&self, s: &'a GenSettings) -> Option<crate::note::Message<'a>> {
        use crate::note::Message;
        Some(if let Some((max_mv, ohm)) = self.limit_refused(s) {
            Message::GenLimit { max_mv, ohm }
        } else if let Some(max_mv) = self.offset_limit_refused(s) {
            Message::GenOffsetLimit { max_mv }
        } else if let Some(limit) = self.freq_limit_refused(s) {
            match limit {
                FreqLimit::Max(max_uhz) => Message::GenFreqMax { max_uhz, shape: s.kind.name() },
                FreqLimit::Min => Message::GenFreqMin,
            }
        } else {
            match self.refused {
                Clip::Edge => Message::GenEdge,
                Clip::Levels => Message::GenLevelsChanged,
                Clip::Edges => Message::GenEdgesChanged,
                _ => return None,
            }
        })
    }

    /// The key of `field` (None = a modulation row) cut values that stand in another row: they are
    /// not on the screen where the user looks, so this note goes before the limit of the key's own
    /// row, and the levels before the edges. High, Low, Amplitude and Offset are forms of one
    /// value: their own keys raise none. Only a pulse shows its edges.
    fn note_other_rows(&mut self, before: &GenSettings, s: &GenSettings, field: Option<Field>) {
        let moved = |f: Field| s.get(f) != before.get(f);
        let level_row =
            matches!(field, Some(Field::Ampl | Field::High | Field::Offset | Field::Low));
        if !level_row && (moved(Field::High) || moved(Field::Low)) {
            self.refused = Clip::Levels;
        } else if s.kind == Kind::Pulse
            && [Field::Rise, Field::Fall].into_iter().any(|f| field != Some(f) && moved(f))
        {
            self.refused = Clip::Edges;
        }
    }

    pub fn key(&mut self, s: &mut GenSettings, key: Key) -> GenEvent {
        self.st.note = GenNote::None;
        self.refused = Clip::None;
        // The row list is built once for the key; a Type step may change it, so the window uses a
        // new one.
        let l = self.list(s);
        self.st.sel = self.st.sel.min(l.n - 1);
        let row = l.r[usize::from(self.st.sel)];
        let (before, field) = (*s, self.field_of(s, row));
        let ev = if key == Key::F2 && self.f2_label(s).is_none() {
            GenEvent::Ignored
        } else if row.is_mod()
            && matches!(key, Key::F2 | Key::Up | Key::Down | Key::Left | Key::Right)
        {
            self.mod_key(s, key, row)
        } else {
            let ev = self.shape_key(s, key, l.n, row);
            self.st.scroll = window(self.st.scroll, self.st.sel, self.list(s).n, MAX_ROWS);
            ev
        };
        // F1 has its own note, and DC takes the amplitude away on purpose
        if ev == GenEvent::Changed && key != Key::F1 {
            self.note_other_rows(&before, s, field);
        }
        self.type_from = 0; // a failed file selection steers only the next key
        ev
    }

    /// F2 / Up / Down / Left / Right on a modulation row.
    fn mod_key(&mut self, s: &mut GenSettings, key: Key, r: Row) -> GenEvent {
        let alt = self.st.alt & MOD_ALT != 0;
        let up = key == Key::Up;
        let Some(m) = mod_field(r, alt) else {
            return match (r, key) {
                // Mod: the mode; Spacing: Lin / Log.
                (Row::Mod, Key::Up | Key::Down) => {
                    let i =
                        ModMode::ALL.iter().position(|&m| m == s.modulation().mode()).unwrap_or(0);
                    let n = ModMode::ALL.len();
                    s.set_mod_mode(ModMode::ALL[if up { (i + 1) % n } else { (i + n - 1) % n }]);
                    // The new mode's rows start on their first field; the cursor stays inside the
                    // shorter list.
                    self.st.alt &= !MOD_ALT;
                    self.clamp_sel(s);
                    GenEvent::Changed
                }
                (Row::Spacing, Key::Up | Key::Down) => {
                    s.set_mod_log(!s.modulation().log());
                    GenEvent::Changed
                }
                // Noise: the level 0 (Off) ..= 7, wrapping like Mod.
                (Row::Noise, Key::Up | Key::Down) => {
                    let n = i32::from(NOISE_MAX) + 1;
                    let k = i32::from(s.noise());
                    s.set_noise((k + if up { 1 } else { n - 1 }) % n);
                    GenEvent::Changed
                }
                _ => GenEvent::Ignored,
            };
        };
        let sp = mod_spec(m);
        match key {
            Key::F2 => {
                // Row::Stop / Depth / Deviation / Cycles: the F2 pair.
                self.st.alt ^= MOD_ALT;
                GenEvent::Redraw
            }
            Key::Left | Key::Right => {
                let e = self.mcursor(s, m) + if key == Key::Left { 1 } else { -1 };
                self.set_mcursor(s, m, e);
                GenEvent::Redraw
            }
            _ => {
                let step = (if up { 1 } else { -1 }) * pow10(self.mcursor(s, m) - sp.base);
                let (was, was_manual) = (s.modulation().get(m), s.modulation().manual());
                if s.step_mod(m, step) {
                    // cut short at the row's limit: the same note as a shape row (`step`); the
                    // burst period's switch to / from manual moves no value by the step: no cut
                    if s.modulation().manual() == was_manual && s.modulation().get(m) != was + step
                    {
                        self.refused = Clip::Edge;
                    }
                    GenEvent::Changed
                } else {
                    self.refused = Clip::Edge; // at the limit of the row
                    GenEvent::Redraw
                }
            }
        }
    }

    /// The cursor digit (exponent of the unit) of a modulation field.
    fn mcursor(&self, s: &GenSettings, m: ModField) -> i32 {
        let sp = mod_spec(m);
        let (b, sh) = Self::mslot(s, m);
        (sp.min_e + i32::from((self.st.mdig[b] >> sh) & 15)).clamp(sp.min_e, sp.max_e)
    }
    fn set_mcursor(&mut self, s: &GenSettings, m: ModField, e: i32) {
        let sp = mod_spec(m);
        let (b, sh) = Self::mslot(s, m);
        let n = (e.clamp(sp.min_e, sp.max_e) - sp.min_e) as u8;
        self.st.mdig[b] = self.st.mdig[b] & !(15 << sh) | n << sh;
    }
    /// Byte and shift of a modulation field's cursor nibble (`mdig`).
    fn mslot(s: &GenSettings, m: ModField) -> (usize, u32) {
        (
            (s.modulation().mode() as usize).saturating_sub(1).min(3),
            if secondary(m) { 4 } else { 0 },
        )
    }

    /// Value text of a modulation row and the char index of its cursor digit.
    fn mod_value(&self, s: &GenSettings, r: Row) -> (QuantityBuf, Option<usize>) {
        let mut t = QuantityBuf::new();
        let md = s.modulation();
        match (r, mod_field(r, self.st.alt & MOD_ALT != 0)) {
            (Row::Mod, _) => {
                t.text_value(md.mode().name());
            }
            (Row::Noise, _) => noise_text(&mut t, s),
            (Row::Spacing, _) => {
                t.text_value(if md.log() { "Log" } else { "Lin" });
            }
            (_, Some(ModField::Period)) if md.manual() => {
                t.text_value("Manual");
            }
            (_, Some(m)) => {
                let sp = mod_spec(m);
                let idx = format(&mut t, md.get(m), &sp, self.mcursor(s, m), sp.min_e);
                return (t, Some(idx));
            }
            _ => {}
        }
        (t, None)
    }

    /// The other keys (F1, F3, F4, Run/Stop, a shape row's F2 / Up / Down / Left / Right).
    fn shape_key(&mut self, s: &mut GenSettings, key: Key, rows: u8, row: Row) -> GenEvent {
        let field = self.field_of(s, row);
        match key {
            Key::F1 => {
                let i = Kind::ALL.iter().position(|&k| k == s.kind).unwrap_or(0);
                let f_uhz = s.f_uhz();
                self.set_kind(s, Kind::ALL[(i + 1) % Kind::ALL.len()]);
                // a serial frame Type sets its own rate: that one is no cut
                let max_uhz = s.shape().max_uhz();
                if f_uhz > max_uhz && s.f_uhz() == max_uhz {
                    self.refused = Clip::FreqMax;
                }
                GenEvent::Changed
            }
            Key::F2 => match field {
                None | Some(Field::Symmetry) => GenEvent::Ignored,
                Some(Field::Type) => {
                    s.set(Field::Type, self.type_target(s, 1));
                    GenEvent::Changed
                }
                Some(Field::Ohm | Field::HighZ) => {
                    s.set_high_z(!s.high_z());
                    GenEvent::Changed
                }
                _ => {
                    self.st.alt ^= alt_mask(row);
                    GenEvent::Redraw
                }
            },
            Key::F3 => {
                self.st.sel = (self.st.sel + rows - 1) % rows;
                GenEvent::Redraw
            }
            Key::F4 => {
                self.st.sel = (self.st.sel + 1) % rows;
                GenEvent::Redraw
            }
            Key::Up | Key::Down => {
                let (changed, clipped) = self.step(s, field, key == Key::Up);
                if clipped && key == Key::Up && field == Some(Field::Ampl) {
                    self.refused = Clip::Ampl;
                }
                if clipped {
                    self.note_clipped(field, key == Key::Up);
                    if self.refused == Clip::None {
                        self.refused = Clip::Edge;
                    }
                }
                if changed { GenEvent::Changed } else { GenEvent::Redraw }
            }
            Key::Left | Key::Right => {
                let Some(f) = field else { return GenEvent::Ignored };
                let Some(sp) = spec(f) else { return GenEvent::Ignored };
                let (lo, hi) = self.cursor_range(s, f, &sp);
                let e = self.cursor(s, f).unwrap_or(lo) + if key == Key::Left { 1 } else { -1 };
                self.st.digit[f as usize] = e.clamp(lo, hi) as i8;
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
    pub fn value_text(&self, s: &GenSettings, f: Field) -> (QuantityBuf, Option<usize>) {
        let mut t = QuantityBuf::new();
        match f {
            Field::Type => {
                t.text_value(type_name(s.arb()));
                (t, None)
            }
            Field::HighZ => {
                t.text_value("High Z");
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

/// The whole generator screen (opaque: no FPGA trace layer shows through); no file table loaded.
#[cfg(any(test, feature = "test-support"))] // host and test renderers only
pub fn draw(f: &mut Frame, v: &GenView) {
    draw_with(f, v, &scope_core::gen::TablePreview::new());
}

/// `draw` with the file table `table`: a Type ARB<n> preview draws the table when it holds slot n,
/// else the note "No table loaded". No preview cache: `curve` fills its own (`draw_cached` with an
/// empty cache).
#[cfg(any(test, feature = "test-support"))] // host and test renderers only
pub fn draw_with(f: &mut Frame, v: &GenView, table: &scope_core::gen::TablePreview) {
    draw_cached(f, v, table, &PreviewCache::EMPTY, Direct);
}

#[cfg(test)]
impl GenUi {
    pub(crate) fn sel_for_test(&mut self, i: u8) {
        self.st.sel = i;
    }
}
