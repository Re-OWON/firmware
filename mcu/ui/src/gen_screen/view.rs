//! What the generator screen shows (`GenView`): built from the settings and the screen state, read
//! by the page drawing.
use super::*;

/// Rows shown at once (the window over the shape's menu + the modulation rows, `GenUi::scroll`);
/// the shape menus have at most this many.
pub(super) const MAX_ROWS: usize = 6;

/// One parameter row as drawn: label, value text, the digit-cursor position in it (selected row
/// only).
#[derive(Clone, Copy)]
pub(super) struct RowView {
    pub(super) label: &'static str,
    pub(super) value: Text24,
    /// Bytes of `value` that are the number (`QuantityBuf`); the rest is prefix + unit.
    pub(super) number_len: u8,
    /// Char index of the digit cursor in `value` (< 24).
    pub(super) cursor: Option<u8>,
}

/// What the generator screen shows: built by `view` from the settings + the screen state, read by
/// `draw`.
#[derive(Clone, Copy)]
pub struct GenView {
    /// Shape name (+ the arb waveform's) in the top bar.
    pub(super) title: Text24,
    /// Output state (top bar): on, off, or off with the note why it went off.
    pub(super) out: Output,
    /// Preview shape and frequency.
    pub(super) shape: scope_core::gen::Shape,
    pub(super) f_uhz: u64,
    /// The visible window of the rows (`window`), `n_rows` of them, `sel` relative to its top.
    pub(super) rows: [RowView; MAX_ROWS],
    pub(super) n_rows: u8,
    pub(super) sel: u8,
    /// Rows above / below the window (the scroll marks).
    pub(super) more_above: bool,
    pub(super) more_below: bool,
    /// Soft key 1 label (the shape name) and 2 (the selected field's alternate, if any).
    pub(super) wave: &'static str,
    pub(super) alternate: Option<&'static str>,
    /// The top bar's power symbol .
    pub(super) power: PowerShown,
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
#[cfg(any(test, feature = "test-support"))] // host and test renderers only
pub fn view(s: &GenSettings, g: &GenUi) -> GenView {
    view_rows(s, g, MAX_ROWS, |_| true)
}

/// `view` for the band of `f` (screen::draw_gen): a row whose text rows (`row_rows`) miss the band
/// is left unformatted (empty; `draw_with` skips it in this band), so a band formats only the rows
/// it draws. `menu_open` (`Menu::is_open`) shows only the `page::MENU_ROWS` rows that end above the
/// open menu (the fresh tab chip over rows 184..195 would clip the next ones); the window
/// re-follows the selected row for this frame only (`GenUi::scroll` is not written), so the closed
/// frame comes back unchanged.
pub fn view_in(s: &GenSettings, g: &GenUi, f: &Frame, menu_open: bool) -> GenView {
    let rows = if menu_open { page::MENU_ROWS } else { MAX_ROWS };
    view_rows(s, g, rows, |i| {
        let (y0, y1) = row_rows(i);
        f.rows_hit(y0, y1)
    })
}

/// `view` of a window of at most `rows` rows (<= `MAX_ROWS`), formatting only the visible rows `i`
/// with `wanted(i)`.
fn view_rows(s: &GenSettings, g: &GenUi, rows: usize, wanted: impl Fn(usize) -> bool) -> GenView {
    let mut title = Text24::new();
    let _ = title.write_str(s.kind.name());
    if s.kind == Kind::Arb {
        let _ = write!(title, " {}", type_name(s.arb()));
    }
    let out = match (s.on, g.note()) {
        (true, _) => Output::On,
        (false, "") => Output::Off,
        (false, note) => Output::Note(note),
    };
    let l = g.list(s);
    let sel = usize::from(g.st.sel).min(usize::from(l.n) - 1);
    let first = usize::from(window(g.st.scroll, sel as u8, l.n, rows));
    let shown = (usize::from(l.n) - first).min(rows);
    let mut rows_v =
        [RowView { label: "", value: Text24::new(), number_len: 0, cursor: None }; MAX_ROWS];
    for (i, &r) in l.r[first..first + shown].iter().enumerate() {
        if !wanted(i) {
            continue;
        }
        let cur = first + i == sel;
        let (label, value, idx) = if let Some(field) = g.field_of(s, r) {
            let (value, idx) = g.value_text(s, field);
            (field_label(field), value, idx)
        } else {
            let m = mod_field(r, g.st.alt & MOD_ALT != 0);
            let (value, idx) = g.mod_value(s, r);
            (
                m.map_or(
                    match r {
                        Row::Mod => "Mod",
                        Row::Noise => "Noise",
                        _ => "Spacing",
                    },
                    ModField::label,
                ),
                value,
                idx,
            )
        };
        rows_v[i] = RowView {
            label,
            value: value.text_copy(),
            number_len: value.number_len(),
            cursor: if cur { idx.map(|k| k as u8) } else { None },
        };
    }
    let sel_row = l.r[sel];
    let alternate = if sel_row.is_mod() {
        mod_field(sel_row, g.st.alt & MOD_ALT == 0).map(ModField::label)
    } else {
        g.field(s).and_then(field_alternate)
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
