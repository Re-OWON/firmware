//! The fresh look of the DMM page (pixel reference `uirender --fresh-check`): page label pill +
//! power symbol on top, function name (M face), range (S face, right-aligned), the value in the XL
//! face right-aligned to the unit (M face), the HOLD chip, a LINE rule over the tray
//! (`crate::tray`). States the mock lacks (invented here, listed in the A2 hand-back): REL chip
//! left of HOLD, the session note under the rule, OL in RED, and the page without a reading: "----"
//! in the value place in GREY2 and a short user text on the function name's pen (`NO_READING`..). a
//! frame that measures nothing names no function, so the session offers the latest measuring
//! frame's function while the chip stays on its input (`dmm::Session::last_function`): its name and
//! unit are drawn at the places of a reading (the unit in GREY2 with the dashes), and the state
//! text moves right-aligned to `RANGE_END`. The HOLD chip belongs to a shown value; a hold without
//! one is named in the text. The mock's option bar (rows 160..167) is a flagged option and not
//! drawn.

use super::{DmmView, func_name, note_text, range_text, unit_text, value_text};
use crate::carbon::{CH1, GREY2, GROUND, LINE, RED};
use crate::draw::{Area, hline, rect};
use crate::face::{self, FACE_M, FACE_S, FACE_XL};
use crate::main_chrome::{TOP_STRIP_END, pill, power_icons};
use crate::tray::{self, Item};
use crate::{Code, Frame};
use dmm::{Meter, Note};

/// The ohm sign of the unit, the range text and the R/C box value (the fresh-look faces carry the Ω
/// glyph).
pub const OHM: &str = "\u{3a9}";
/// The input cell of the microampere jack: the micro of `main_chrome::CHROME_PREFIX`.
pub const MICRO_A: &str = "\u{3bc}A";
/// The meter's user texts on the function name's pen (user words, no developer strings).
pub const NO_READING: &str = "No reading";
pub const HOLD_NO_READING: &str = "Hold - no reading";
pub const METER_STARTING: &str = "Starting ...";
pub const METER_OFF: &str = "Meter off";
/// The failed meter start: the session's own fault note, drawn in RED at the state place (as GEN's
/// fault text beside its pill).
pub const METER_FAILED: &str = "DMM did not start";
/// The value place without a reading (XL face, the value's right end).
pub const NO_VALUE: &str = "----";

/// Function name / meter state text: pen x, baseline (M face; the state texts S face on the same
/// pen).
pub const FUNC_AT: (i32, i32) = (48, 14);
/// The smallest left edge the range / state text is drawn at: the state text without a last
/// function starts on the name's pen (`no_reading`); every right-aligned text (range, state beside
/// a name) starts further right. The host DMM check's range / state rect begins here.
pub const STATE_LEFT: i32 = FUNC_AT.0;
const STATE_BASE: i32 = crate::main_chrome::STRIP_BASE;
/// Range text: right end (pen + width), baseline (S face).
pub const RANGE_END: (i32, i32) = (284, crate::main_chrome::STRIP_BASE);
/// The value (XL face) ends at `VALUE_END`, the unit (M face) starts at `UNIT_X`, both on
/// `VALUE_BASE`.
pub const VALUE_END: i32 = 247;
pub const UNIT_X: i32 = 254;
pub const VALUE_BASE: i32 = 128;
/// The reading's rows (y0, y1): the XL digits reach `VALUE_BASE - 46` (the face cap) and the unit /
/// value ink ends by row 134. The host DMM check skips these rows (the reading follows the live
/// meter between the `DMM?` read-back and the screenshot); a row range from 84 missed the digit
/// tops (29 px).
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub const READING_ROWS: (i32, i32) = (VALUE_BASE - 46, 134);
/// The reading's columns (x0, x1): the value box's left edge to the column before the unit.
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub const READING_COLS: (i32, i32) = (8, UNIT_X - 1);
/// HOLD chip and (invented) REL chip: x0, x1; rows CHIP_ROWS; text baseline CHIP_BASE.
pub const HOLD_COLS: (i32, i32) = (272, 311);
pub const REL_COLS: (i32, i32) = (228, 267);
pub const CHIP_ROWS: (i32, i32) = (34, 48);
pub const CHIP_BASE: i32 = 45;
/// The rule over the tray area: row, x0..=x1.
pub const RULE: (i32, i32, i32) = (150, 10, 309);
/// Min / Max / Average line under the rule (invented, own feature): pen x of the three columns,
/// baseline (S face).
pub const STATS_AT: ([i32; 3], i32) = ([14, 112, 210], 166);
/// The notes line (invented; REL, range, hold and log notes): pen x, baseline (S face, RED).
pub const NOTE_AT: (i32, i32) = (20, 182);
/// The notes line's rows (y0, y1): the S face cap above `NOTE_AT.1` to its deepest descender below.
/// The host DMM check decodes the note text from the screenshot over these rows (the session note
/// is also read back: `NOTE?` answers the note the DMM page draws).
#[cfg(any(test, feature = "test-support"))] // host checker rects only (rects.rs), not firmware
pub const NOTE_ROWS: (i32, i32) = (NOTE_AT.1 - 8, NOTE_AT.1 + 1);

fn chip(f: &mut Frame, (x0, x1): (i32, i32), c: Code, s: &str, ink: Code) {
    rect(f, Area { x0, x1, y0: CHIP_ROWS.0, y1: CHIP_ROWS.1 }, c);
    face::text_c(f, FACE_S, s, x0, x1, CHIP_BASE, ink);
}

pub fn draw(f: &mut Frame, d: &DmmView) {
    f.clear(GROUND);
    if f.rows_hit(0, TOP_STRIP_END) {
        pill(f, 2, 41, Code::WHITE, "DMM", Code::BLACK);
        power_icons(f, &d.power);
    }
    let shows_value = matches!(d.meter, Meter::Measuring(_));
    match d.meter {
        Meter::Measuring(r) => {
            if let Some(func) = r.func {
                face::text(f, FACE_M, func_name(func, r.input), FUNC_AT.0, FUNC_AT.1, Code::WHITE);
            }
            face::text_r(f, FACE_S, range_text(&r).as_str(), RANGE_END.0, RANGE_END.1, GREY2);
            let ink = if r.overload() { RED } else { Code::WHITE };
            face::text_r(f, FACE_XL, value_text(&r).as_str(), VALUE_END, VALUE_BASE, ink);
            face::text(f, FACE_M, unit_text(&r).as_str(), UNIT_X, VALUE_BASE, Code::WHITE);
        }
        Meter::Streaming => no_reading(
            f,
            if d.hold { HOLD_NO_READING } else { NO_READING },
            GREY2,
            d.last_function.as_ref(),
        ),
        Meter::Starting => no_reading(f, METER_STARTING, GREY2, None),
        Meter::Failed => no_reading(f, METER_FAILED, RED, None),
        Meter::Off => no_reading(f, METER_OFF, GREY2, None),
    }
    if d.rel {
        chip(f, REL_COLS, CH1, "REL", Code::BLACK);
    }
    // The chip marks the value on show; without one the state text names the hold.
    if d.hold && shows_value {
        chip(f, HOLD_COLS, RED, "HOLD", Code::WHITE);
    }
    hline(f, RULE.1, RULE.2, RULE.0, LINE);
    if let Some(t) = super::stats_texts(d) {
        for (x, t) in STATS_AT.0.iter().zip(t.iter()) {
            face::text(f, FACE_S, t.as_str(), *x, STATS_AT.1, Code::WHITE);
        }
    }
    // A failed start already shows its fault text at the state place: the session's note of it is
    // not drawn twice.
    let fault_shown = matches!((d.meter, d.note), (Meter::Failed, Some(Note::StartFailed)));
    let note = note_text(d.note);
    if !note.is_empty() && !fault_shown {
        face::text(f, FACE_S, note, NOTE_AT.0, NOTE_AT.1, RED);
    }
    tray::ground(f);
    for (k, &(title, value, selected)) in d.boxes.iter().enumerate() {
        tray::cell(f, k as i32, &Item { title, value, selected, chevron: false });
    }
}

/// The page without a value: the user text `s` in `ink` and the dashes in the value place. With the
/// function `last` of the latest measuring frame its name and unit are drawn as for a reading and
/// the text moves right-aligned to `RANGE_END`.
///
/// HYPOTHESIS: the S face GREY2 text takes the range text's place; the unit GREY2 like the dashes.
pub(crate) fn no_reading(f: &mut Frame, s: &str, ink: Code, last: Option<&dmm::Reading>) {
    match last.and_then(|r| Some((r, r.func?))) {
        Some((r, func)) => {
            face::text(f, FACE_M, func_name(func, r.input), FUNC_AT.0, FUNC_AT.1, Code::WHITE);
            face::text_r(f, FACE_S, s, RANGE_END.0, RANGE_END.1, ink);
            face::text(f, FACE_M, unit_text(r).as_str(), UNIT_X, VALUE_BASE, GREY2);
        }
        None => {
            face::text(f, FACE_S, s, STATE_LEFT, STATE_BASE, ink);
        }
    }
    face::text_r(f, FACE_XL, NO_VALUE, VALUE_END, VALUE_BASE, GREY2);
}
