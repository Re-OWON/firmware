//! Protocol decode bus row of the main screen: one row of 14 pixel rows (`ROW_TOP..=ROW_BOTTOM`)
//! across the trace area with the protocol label at its left end and, per decoded entry, a
//! chamfered box over its time span with the entry text inside; a faulty entry is red. The row is
//! not drawn while a menu is open. Entry start / end are sample indices of the shown window; the
//! caller passes the window samples per plot column (x 256). Details: `README.md` of this crate.
use crate::cursor::{COL_MAX, COL_MIN};
use crate::draw::{Area, hline, rect, text, text_width};
use crate::menu::Menu;
use crate::palette::look;
use crate::text::{CutText, Text24};
use crate::{Code, Frame, carbon};
use scope_core::decode::job::Idle;
use scope_core::decode::uart::{Entry, Fault};
use scope_core::decode::{self, menu::DecodeOptions};

/// The bus row (14 rows).
pub const ROW_TOP: i32 = 179;
pub const ROW_BOTTOM: i32 = 192;
/// Text baseline inside a box (`draw::text`: its glyph rows lie at baseline - 8 ..= baseline + 2).
const BASELINE: i32 = ROW_TOP + 10;
/// Fewest pixels a box is drawn with (a narrower span is widened: a single byte must stay visible).
const MIN_W: i32 = 3;

/// Window sample `s` -> plot column `COL_MIN + s * 256 / per_px_q8`, at most `COL_MAX + 1` (the
/// column right of the window: a start there is off the plot).
fn col(s: u32, per_px_q8: u32) -> i32 {
    let c = i64::from(COL_MIN) + i64::from(s) * 256 / i64::from(per_px_q8.max(1));
    c.min(i64::from(COL_MAX) + 1) as i32
}

/// What the bus row shows: `options` is `None` with decode Off or a menu open (nothing drawn).
#[derive(Clone, Copy)]
pub struct DecodeView<'a> {
    options: Option<DecodeOptions>,
    entries: &'a [Entry],
    idle: Option<Idle>,
    /// Window samples per plot column, x 256 (> 0).
    per_px_q8: u32,
    /// The decoded part of the window, first sample and end; None = all.
    part: Option<(u32, u32)>,
}

/// The bus row's view of the menu's decode options: nothing with decode Off or a menu open.
/// `idle` = why the decode lists nothing (`DecodeJob::idle`).
pub fn view<'a>(
    m: &Menu,
    u: &crate::menu::UserSettings,
    entries: &'a [Entry],
    idle: Option<Idle>,
    per_px_q8: u32,
    part: Option<(u32, u32)>,
) -> DecodeView<'a> {
    let o = u.decode();
    DecodeView { options: (o.on && !m.is_open()).then_some(o), entries, idle, per_px_q8, part }
}

/// The reason text for a decode that lists nothing, drawn after the label and in the event list
/// (`event_list::draw`). `LoopHold` (the scope is not
/// shown) is a normal state: no text; Off hides the row anyway (RUN has a key).
pub fn idle_text(idle: Option<Idle>) -> Option<&'static str> {
    match idle? {
        Idle::Peak => Some("Sample mode only"),
        Idle::InputOff => Some("Input channel off"),
        Idle::NoSetup => Some("No acquisition"),
        Idle::Rate => Some("Timebase too slow"),
        Idle::Flat => Some("No signal"),
        Idle::NoFrames => Some("No frames"),
        Idle::Off | Idle::LoopHold => None,
    }
}

// Use: a decode is on.
#[inline(never)]
pub fn draw(f: &mut Frame, v: &DecodeView) {
    let Some(o) = v.options else { return };
    if !f.rows_hit(ROW_TOP, ROW_BOTTOM) {
        return;
    }
    let reason = idle_text(v.idle);
    if let Some(part) = v.part.filter(|_| reason.is_none()) {
        brackets(f, part, v.per_px_q8);
    }
    draw_row(f, o, v.entries, reason, v.per_px_q8);
}

/// The right edge column of the label panel (protocol label + the idle reason) of the options `o`:
/// where the entry boxes start to show (the host render masks right of it, `uirender --scope`: the
/// held record's entries are not in the `SETUP?` reply).
pub fn panel_end(o: DecodeOptions, idle: Option<Idle>) -> i32 {
    label_end(label_text(o).as_str(), idle_text(idle))
}

/// The protocol label of the options `o`.
fn label_text(o: DecodeOptions) -> Text24 {
    let mut label = Text24::new();
    decode::text::label(&mut label, o).ignore_cut();
    label
}

/// The gap between the protocol label and the idle reason.
const REASON_GAP: &str = "  ";

fn label_end(label: &str, reason: Option<&str>) -> i32 {
    let w = text_width(label) + reason.map_or(0, |r| text_width(REASON_GAP) + text_width(r));
    (COL_MIN + 1 + w).min(COL_MAX)
}

/// The decoded part of the window lies between them, two empty columns away: a box that fills it to
/// its end does not touch them (but at the ends of the row). Boxes and label cover them.
fn brackets(f: &mut Frame, (first, end): (u32, u32), per_px_q8: u32) {
    let a = (col(first, per_px_q8) - 5).max(COL_MIN);
    let b = (col(end, per_px_q8) + 4).min(COL_MAX);
    for (side, x0, x1) in [(a, a, a + 2), (b, b - 2, b)] {
        rect(f, Area { x0: side, x1: side, y0: ROW_TOP, y1: ROW_BOTTOM }, look::DECODED_PART);
        hline(f, x0, x1, ROW_TOP, look::DECODED_PART);
        hline(f, x0, x1, ROW_BOTTOM, look::DECODED_PART);
    }
}

fn draw_row(
    f: &mut Frame,
    o: DecodeOptions,
    entries: &[Entry],
    reason: Option<&str>,
    per_px_q8: u32,
) {
    let label = label_text(o);
    let panel_end = label_end(label.as_str(), reason);
    let fmt = o.format;
    for e in entries {
        let (x0, x1) = (col(e.start, per_px_q8), col(e.end(), per_px_q8));
        if x0 > COL_MAX {
            continue;
        }
        let right = if x1 > COL_MAX { RightEnd::Open } else { RightEnd::Closed };
        let x1 = x1.max(x0 + MIN_W - 1).min(COL_MAX);
        let colour = if e.fault == Fault::None { carbon::MAGENTA } else { carbon::RED };
        bus_box(f, (x0, x1), right, colour);
        // the visible part right of the label panel; inner width between the chamfers (2 px each
        // end) and the side lines; a part too narrow for one glyph shows no text, nothing is
        // formatted
        let v0 = x0.max(panel_end + 1);
        if x1 - v0 + 1 < text_width("0") + 6 {
            continue;
        }
        let mut t = Text24::new();
        decode::text::entry_text(&mut t, e, fmt).ignore_cut();
        let room = x1 - v0 + 1 - 6;
        if text_width(t.as_str()) > room {
            t = Text24::new();
            decode::text::entry_short(&mut t, e, fmt).ignore_cut();
        }
        let w = text_width(t.as_str());
        if w <= room {
            text(
                f,
                t.as_str(),
                v0 + (x1 - v0 + 1 - w) / 2,
                BASELINE,
                if e.fault == Fault::None { Code::WHITE } else { carbon::RED },
            );
        }
    }
    // the label on its own panel, over any box under it
    rect(f, Area { x0: COL_MIN, x1: panel_end, y0: ROW_TOP, y1: ROW_BOTTOM }, carbon::GROUND);
    text(f, label.as_str(), COL_MIN + 1, BASELINE, Code::WHITE);
    if let Some(r) = reason {
        // two spaces after the label
        text(
            f,
            r,
            COL_MIN + 1 + text_width(label.as_str()) + text_width(REASON_GAP),
            BASELINE,
            carbon::ORANGE,
        );
    }
}

/// The right end of an entry's box.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RightEnd {
    Closed,
    /// The entry goes on past the last plot column: no side line, the outline runs to the edge.
    Open,
}

/// One box x0..=x1 over rows ROW_TOP..=ROW_BOTTOM: filled with the band background, outline `c`,
/// closed ends chamfered by 2 pixels (rows 0 / 13 start 2 columns in, rows 1 / 12 one column in); a
/// box under 5 columns is a solid bar.
fn bus_box(f: &mut Frame, (x0, x1): (i32, i32), right: RightEnd, c: Code) {
    if x1 - x0 < 4 {
        rect(f, Area { x0, x1, y0: ROW_TOP, y1: ROW_BOTTOM }, c);
        return;
    }
    for y in ROW_TOP..=ROW_BOTTOM {
        let k = (y - ROW_TOP).min(ROW_BOTTOM - y);
        let inset = 2 - k.min(2);
        let x1 = if right == RightEnd::Open { x1 } else { x1 - inset };
        if k == 0 {
            hline(f, x0 + inset, x1, y, c);
        } else {
            hline(f, x0 + inset + 1, x1, y, carbon::GROUND);
            hline(f, x0 + inset, x0 + inset, y, c);
            if right == RightEnd::Closed {
                hline(f, x1, x1, y, c);
            }
        }
    }
}
