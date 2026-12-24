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

mod preview;
mod rows;
mod view;

// The page drawing: a child module, so its symbols stay under `gen_screen::` (fw memory.x cold block);
// pub(crate) for the test files (row geometry).
#[path = "fresh_look/gen_page.rs"]
pub(crate) mod page;
use page::row_rows;
pub use page::{PREVIEW, draw_cached};
pub use preview::PreviewCache;
#[cfg(test)]
pub(crate) use preview::sample_count;
use preview::{curve, table_missing};
use rows::MAX_LIST;
pub use rows::Row;
use rows::{
    MField, MOD_ALT, RowList, Spec, alt_mask, format, mod_rows, noise_text, pow10, rows, spec,
    window,
};
use view::MAX_ROWS;
pub use view::{GenView, Output, view, view_in};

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
            None if f == Field::Type => {
                s.set(f, self.type_target(s, sign));
            }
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
    /// = High Z). Offset, Freq and Period: `offset_limit_refused`, `freq_limit_refused`.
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

/// The whole generator screen (opaque: no FPGA trace layer shows through); no file table loaded.
pub fn draw(f: &mut Frame, v: &GenView) {
    draw_with(f, v, &gen::TablePreview::new());
}

/// `draw` with the file table `table`: a Type ARB<n> preview draws the table when it holds slot n,
/// else the note "No table loaded". No preview cache: `curve` fills its own (`draw_cached` with an empty cache).
pub fn draw_with(f: &mut Frame, v: &GenView, table: &gen::TablePreview) {
    draw_cached(f, v, table, &PreviewCache::EMPTY);
}

#[cfg(test)]
impl GenUi {
    pub(crate) fn sel_for_test(&mut self, i: u8) {
        self.sel = i;
    }
}
