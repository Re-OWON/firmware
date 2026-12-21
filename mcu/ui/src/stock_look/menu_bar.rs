//! The stock-look menu bar (look split; the code of `menu::draw` before the split, cut unchanged): four
//! soft-key boxes over rows `softkeys::MENU_Y0..=239`, no tab.

use super::*;
use crate::softkeys::{self, centred, BOX_BOTTOM, BOX_TOP, TITLE_BASELINE, VALUE_BASELINE};

/// First row of the open menu (the soft-key bar).
pub const TOP: i32 = softkeys::MENU_Y0;
/// Item text budget: `softkeys::BOX_CHARS` glyphs of the 6-px FONT_6X12.
pub const ITEM_TEXT_PX: i32 = softkeys::BOX_CHARS as i32 * 6;

/// No peek list and no F-key focus in the stock look (fresh only).
pub const PEEK_LIST: bool = false;
pub const F_KEY_FOCUS: bool = false;

/// The stock look has no peek list (`PEEK_LIST` false: `view` never builds one).
#[inline(always)]
pub(super) fn peek(_f: &mut Frame, _p: &PeekView) {}

/// The four boxes of the open menu (the stock look has no menu tab).
pub(super) fn draw(f: &mut Frame, slots: &[SlotView; 4], _tab: &TabView) {
    softkeys::clear(f);
    for (slot, item) in slots.iter().enumerate() {
        let slot = slot as i32;
        if matches!(item, SlotView::Empty) {
            continue;
        }
        softkeys::fill(f, slot);
        let middle = (TITLE_BASELINE + VALUE_BASELINE) / 2;
        match *item {
            SlotView::Empty => {}
            SlotView::Highlighted { title, value } => softkeys::two_line(f, slot, title, value, true),
            SlotView::Plain { title, value } => softkeys::two_line(f, slot, title, value, false),
            SlotView::Sub { title } => softkeys::two_line(f, slot, title, ">", false),
            SlotView::TitleOnly { title } => centred(f, title, slot, middle, Code::WHITE),
            SlotView::Radio { title, selected } => {
                if selected {
                    let (hx0, hx1) = box_cols(slot);
                    rect(f, Area { x0: hx0 + 2, x1: hx1 - 2, y0: BOX_TOP + 2, y1: BOX_BOTTOM - 1 }, stock::LIGHT_GREY);
                    centred(f, title, slot, middle, stock::BACKGROUND);
                } else {
                    centred(f, title, slot, middle, Code::WHITE);
                }
            }
            SlotView::Page { label } => centred(f, label, slot, middle, Code::WHITE),
            SlotView::HighlightedText { title, value } => softkeys::two_line(f, slot, title, value.as_str(), true),
            SlotView::Clock { title, value } => softkeys::two_line(f, slot, title, value.as_str(), false),
        }
    }
}

/// Type list popup (design.md 3.3.3; the code of `menu::draw::list_draw` before, moved unchanged): a 78-px column above the list's box, one 12-row entry per type up from row
/// `LIST_BOTTOM`, a 7 x 7 square per entry (filled = checked), the highlighted entry on the light-grey fill.
const LIST_BOTTOM: i32 = 182;
const LIST_ROW: i32 = 12;
const LIST_MAX: usize = 13;
// Hot while shown (fw memory.x, the cold list: "menu panel / list draw ... none cold"): runs from fast flash.
#[inline(never)]
pub(super) fn list(f: &mut Frame, l: &ListView) {
    let (x0, x1) = box_cols(i32::from(l.slot));
    // at most LIST_MAX entries (rows 27..182): past that the window around the highlight (as the fresh peek list)
    let n = MEASURE_LIST.len();
    let shown = n.min(LIST_MAX);
    let at = usize::from(l.at);
    let start = if n > LIST_MAX { at.saturating_sub(6).min(n - LIST_MAX) } else { 0 };
    let top = LIST_BOTTOM + 1 - LIST_ROW * shown as i32;
    for (k, name) in MEASURE_LIST.iter().enumerate().skip(start).take(shown) {
        let y0 = top + LIST_ROW * (k - start) as i32;
        let (fill, ink) = if k == at { (crate::look::SELECT_FILL, crate::look::SELECT_INK) } else { (stock::PANEL, Code::WHITE) };
        rect(f, Area { x0, x1, y0, y1: y0 + LIST_ROW - 1 }, fill);
        let (sx, sy) = (x0 + 4, y0 + 2);
        if k == MEASURE_TYPES.len() {
            // Clear all: no square
        } else if l.measures & (1 << k) != 0 {
            rect(f, Area { x0: sx, x1: sx + 6, y0: sy, y1: sy + 6 }, ink);
        } else {
            crate::draw::outline(f, Area { x0: sx, x1: sx + 6, y0: sy, y1: sy + 6 }, ink);
        }
        text(f, name, x0 + 16, y0 + 9, ink);
    }
}
