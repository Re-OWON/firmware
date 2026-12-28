//! The decode event list table (Measure > Decode page 2 List On): the held record's decoded entries
//! as rows over the plot, one opaque panel above the bus row.
//!
//! Panel (`PANEL`, columns COL_MIN + 2 .. COL_MAX - 2, rows 24 .. 157): a title line "Event list"
//! with the selection and page on its right ("12/873 Page 2/110"), a column header "# Time Type
//! Data Error", then `ROWS` entry rows of one text cell each (draw::CELL_H). The rows shown are the
//! `ROWS`-row screen of the selection (decode::table::Cursor::top); `ROWS` divides
//! decode::list::MAX_ENTRIES, so a screen never straddles two job pages. The selected row is
//! inverted (light fill, dark text); an entry with a fault is drawn red. While the job re-decodes
//! for another page (decode::job::DecodeJob::page is None) the rows read "Decoding...", or
//! "Timebase too slow" when the job refused the rate (`Idle::Rate`: under the least rate of the
//! protocol).
//!
//! Columns: "#" the entry number from 1, Time from the trigger (text::eng, ps base), Type
//! (`Kind::name`), Data (decode::text::entry_text in the menu's Format, cut to its column), Error
//! (`Fault::name`).
use crate::band_work::BandWork;
use crate::cursor::{COL_MAX, COL_MIN};
use crate::draw::{Area, CELL_H, hline, outline, rect, text, text_width};
use crate::text::{CutText, Text24, Text32};
use crate::{Code, Frame, carbon};
use core::fmt::Write;
use scope_core::decode::job::Page;
use scope_core::decode::list::{Fault, MAX_ENTRIES};
use scope_core::decode::table::Cursor;
use scope_core::decode::{self, menu::DecodeOptions};

/// Entry rows per screen (divides MAX_ENTRIES: one screen = one job page's slice).
pub const ROWS: usize = 8;
const _: () = assert!(MAX_ENTRIES.is_multiple_of(ROWS));

/// The table panel (outline included).
pub const PANEL: Area =
    Area { x0: COL_MIN + 2, x1: COL_MAX - 2, y0: 24, y1: 24 + 2 + (2 + ROWS as i32) * CELL_H + 2 };
/// Top row of the title cell, the header cell and the first entry row.
const TITLE_TOP: i32 = PANEL.y0 + 2;
const HEAD_TOP: i32 = TITLE_TOP + CELL_H;
pub(crate) const ROW0_TOP: i32 = HEAD_TOP + CELL_H + 1;
/// Baseline below a cell's top row (draw::text: FONT_6X12 glyph top = baseline - 9).
const BASE: i32 = 9;
/// Column starts: #, Time, Type, Data, Error.
const X_NUM: i32 = PANEL.x0 + 4;
/// The error count of the title line: right of "Event list".
const X_FAULTS: i32 = X_NUM + 66;
const X_TIME: i32 = X_NUM + 36;
const X_TYPE: i32 = X_TIME + 72;
const X_DATA: i32 = X_TYPE + 36;
const X_ERR: i32 = PANEL.x1 - 62;

/// What the table shows: None = no table (List off, decode off, RUN, a menu over the DMM / GEN
/// page).
#[derive(Clone, Copy)]
pub struct ListView<'a> {
    pub options: DecodeOptions,
    pub cursor: Cursor,
    /// The job's page (None = decoding: another page asked, or the record not read yet).
    pub page: Option<Page<'a>>,
    /// The decode refused the timebase (decode::job::Idle::Rate): no page will come, the rows say
    /// why.
    pub slow: bool,
    /// The record sample of the trigger (acq::AcqDerived::trig_sample) and the rate (mSa/s): the
    /// Time column.
    pub trig_sample: i32,
    pub rate_milli_sps: u64,
}

/// The title's right side, "12/873  Page 2/110": the selected entry of the total, and the screen
/// of `ROWS` entries it
/// lies on of all screens (0 entries: "0/0  Page 1/1"; the entries past `decode::table::PAGES` job
/// pages are counted, not listed).
pub(crate) fn position_text(sel: u16, total: u16) -> Text32 {
    let listed = total.min(decode::table::PAGES * MAX_ENTRIES as u16);
    let mut t = Text32::new();
    let sel = if total == 0 { 0 } else { u64::from(sel) + 1 };
    crate::text::write_dec(&mut t, sel, 0).ignore_cut();
    t.write_char('/').ignore_cut();
    crate::text::write_dec(&mut t, u64::from(total), 0).ignore_cut();
    t.write_str("  Page ").ignore_cut();
    crate::text::write_dec(&mut t, sel.saturating_sub(1) / ROWS as u64 + 1, 0).ignore_cut();
    t.write_char('/').ignore_cut();
    crate::text::write_dec(&mut t, u64::from(listed.div_ceil(ROWS as u16).max(1)), 0).ignore_cut();
    t
}

/// The table's view: shown with decode and List on over a held record (`held` = screen::draw's
/// run-and-held state, the STOP marker: Run/Stop pressed or a finished Single). In RUN there is no
/// table, the bus row shows the live decode (the job's list key is a held key only:
/// decode::job::Key::listing_part); the cursor is kept for the next held record.
#[inline(never)]
pub fn view<'a>(
    u: &crate::menu::UserSettings,
    held: bool,
    cursor: Cursor,
    page: Option<Page<'a>>,
    slow: bool,
    trig_sample: i32,
) -> Option<ListView<'a>> {
    let o = u.decode();
    (held && o.on && u.decode_list()).then(|| ListView {
        options: o,
        cursor,
        page,
        slow,
        trig_sample,
        rate_milli_sps: page.map_or(1, |p| p.rate_milli_sps),
    })
}

/// The redraw key of a shown table (screen::Drawn): the selection, whether the page is done, its
/// total and first entry.
#[inline(never)]
pub fn drawn_key(v: &Option<ListView<'_>>) -> Option<(u16, Option<(u16, u16)>)> {
    v.as_ref().map(|v| (v.cursor.sel, v.page.map(|p| (p.total, p.first))))
}

// cold (a list is shown): mcu/README.md, flash placement
#[inline(never)]
pub fn draw(f: &mut Frame, v: &ListView<'_>, work: impl BandWork) {
    if !f.rows_hit(PANEL.y0, PANEL.y1) {
        return;
    }
    rect(f, PANEL, carbon::SURFACE);
    outline(f, PANEL, carbon::LINE);
    text(f, "Event list", X_NUM, TITLE_TOP + BASE, Code::WHITE);
    if let Some(p) = v.page {
        let mut t = Text24::new();
        t.write_str("Err ").ignore_cut();
        work.format(|| crate::text::write_dec(&mut t, u64::from(p.faults), 0)).ignore_cut();
        let ink = if p.faults == 0 { carbon::SURFACE_HI } else { carbon::RED };
        text(f, t.as_str(), X_FAULTS, TITLE_TOP + BASE, ink);
        let t = work.format(|| position_text(v.cursor.sel, p.total));
        text(
            f,
            t.as_str(),
            PANEL.x1 - 3 - text_width(t.as_str()),
            TITLE_TOP + BASE,
            carbon::SURFACE_HI,
        );
    }
    for (x, h) in
        [(X_NUM, "#"), (X_TIME, "Time"), (X_TYPE, "Type"), (X_DATA, "Data"), (X_ERR, "Error")]
    {
        text(f, h, x, HEAD_TOP + BASE, carbon::SURFACE_HI);
    }
    hline(f, PANEL.x0 + 1, PANEL.x1 - 1, ROW0_TOP - 1, carbon::LINE);
    let Some(p) = v.page else {
        text(
            f,
            if v.slow { "Timebase too slow" } else { "Decoding..." },
            X_NUM,
            ROW0_TOP + BASE,
            carbon::ORANGE,
        );
        return;
    };
    if p.total == 0 {
        text(f, "No frames decoded", X_NUM, ROW0_TOP + BASE, carbon::SURFACE_HI);
        return;
    }
    let top = v.cursor.top(ROWS);
    let fmt = v.options.format;
    for r in 0..ROWS as u16 {
        let n = top + r;
        let Some(e) = (Cursor { sel: n }).entry(p.first, p.entries) else { break };
        let y = ROW0_TOP + i32::from(r) * CELL_H;
        if !f.rows_hit(y, y + CELL_H - 1) {
            continue;
        }
        let selected = n == v.cursor.sel;
        let faulty = e.fault != Fault::None;
        if selected {
            rect(
                f,
                Area { x0: PANEL.x0 + 1, x1: PANEL.x1 - 1, y0: y, y1: y + CELL_H - 1 },
                Code::WHITE,
            );
        }
        let ink = match (faulty, selected) {
            (true, _) => carbon::RED,
            (false, true) => Code::BLACK,
            (false, false) => Code::WHITE,
        };
        let mut t = Text24::new();
        work.format(|| crate::text::write_dec(&mut t, u64::from(n) + 1, 0)).ignore_cut();
        text(f, t.as_str(), X_NUM, y + BASE, ink);
        let mut t = Text24::new();
        let ps = decode::table::time_ps(p.offset + e.start, v.trig_sample, v.rate_milli_sps);
        work.format(|| crate::text::eng(&mut t, ps, -12, "s")).ignore_cut();
        text(f, t.as_str(), X_TIME, y + BASE, ink);
        text(f, e.kind.name(), X_TYPE, y + BASE, ink);
        let mut t = Text24::new();
        work.format(|| decode::text::entry_text(&mut t, e, fmt)).ignore_cut();
        text(f, fit(t.as_str(), X_ERR - 4 - X_DATA), X_DATA, y + BASE, ink);
        text(f, e.fault.name(), X_ERR, y + BASE, ink);
    }
}

/// The longest prefix of `s` (char boundaries) at most `w` pixels wide.
fn fit(s: &str, w: i32) -> &str {
    let mut end = s.len();
    while end > 0 && text_width(&s[..end]) > w {
        end -= 1;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
    }
    &s[..end]
}
