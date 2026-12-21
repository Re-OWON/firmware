//! The stock-look chrome of the scope main screen (../docs/28-stock-screen-layout): top bar, bottom bar, side markers and
//! the trigger-time marker drawn from a `MainView` (state + texts in `main_screen`).

use crate::draw::{hline, outline, rect, text, text_width, vline, Area, KEY_AREA};
use crate::main_screen::{px, Coupling, MainView, PowerShown, MATH_TAG};
use crate::{stock, Code, Frame};
use fpgamap::focus::Focus;

/// The trigger-position bar's memory line: columns of the first and the last record sample (`main_screen` bar_col).
pub const MEMORY_LINE: (i32, i32) = (109, 211);
/// Every column the trigger level marker draws: the arrow, tip col 312.. right edge col 316 (host AC-coupling mask).
pub const LEVEL_MARKER_COLS: (i32, i32) = (312, 316);
/// The trigger-state text box (x0, x1, y0, y1): the `mode` text slot (`main_screen::TEXT_SLOTS`); live state the console
/// read-backs do not carry, so the host scope check masks it.
pub const STATE_PILL: (i32, i32, i32, i32) = (4, 35, 3, 16);
/// The USB + battery icons (x0, x1, y0, y1): the `status` text slot (`main_screen::TEXT_SLOTS`); live power state the console
/// read-backs do not carry, so the host GEN page check masks it.
pub const POWER_ICONS: (i32, i32, i32, i32) = (284, 319, 2, 17);
/// Text groups (`main_screen::TextBlocks`): the timebase / sample rate text is drawn in the top bar (true) or the bottom
/// bar (false).
pub const TIMEBASE_IN_TOP: bool = true;
pub const RATE_IN_TOP: bool = false;
/// The SI prefix table of every `live()` chrome text of this look (`main_screen::chrome3`: rate, V/div scale, trigger level,
/// Math scale): the stock table, "250KSa/s", "10.0KV^2" (upper-case K as in the stock shot).
pub const CHROME_PREFIX: [&str; 8] = crate::text::PREFIX_STOCK;
/// The zero of the `live()` chrome texts: the engine's zero as in the stock shot ("0.00pV", "T:0.000ps").
pub const CHROME_ZERO: crate::text::ZeroStyle = crate::text::ZeroStyle::Engine;
/// The stock look keeps its status bar under the soft-key bar: no status cells at the menu stage (`menu_cells`).
pub const MENU_CELLS: bool = false;

/// Nothing: the stock menu bar covers the status bar (look hook, see the fresh look).
pub fn menu_cells(_f: &mut Frame, _v: &MainView) {}

const CH_COLOUR: [Code; 2] = [stock::CH1, stock::CH2];

/// A bar box: 1-pixel black border, `fill` inside; `round` = corner pixels left as the background (all stock boxes
/// except the trigger-position bar).
fn bar_box(f: &mut Frame, x0: i32, x1: i32, y0: i32, y1: i32, fill: Code, round: bool) {
    let inset = round as i32;
    rect(f, Area { x0: x0 + 1, x1: x1 - 1, y0: y0 + 1, y1: y1 - 1 }, fill);
    hline(f, x0 + inset, x1 - inset, y0, Code::BLACK);
    hline(f, x0 + inset, x1 - inset, y1, Code::BLACK);
    vline(f, x0, y0 + 1, y1 - 1, Code::BLACK);
    vline(f, x1, y0 + 1, y1 - 1, Code::BLACK);
}

/// Top bar rows 0..=18 (../docs/28 'Top bar').
fn top_bar(f: &mut Frame, v: &MainView) {
    bar_box(f, 3, 36, 2, 17, stock::PANEL, true);
    text(f, v.mode, 8, 12, stock::GREEN);
    if v.running {
        // run marker: green triangle pointing right, rows 4..=14, tip col 45 on row 9
        for y in 4..=14 {
            hline(f, 40, 45 - (y - 9i32).abs(), y, stock::GREEN);
        }
    } else {
        // HYPOTHESIS (no stock shot of a stopped scope yet): red square in the run marker place
        rect(f, Area { x0: 40, x1: 47, y0: 5, y1: 12 }, stock::RED);
    }
    // selected box style as the channel box (bottom_bar): light grey fill, black text
    let (m_fill, m_ink) = if v.focus == Focus::Horizontal { (stock::LIGHT_GREY, Code::BLACK) } else { (stock::PANEL, Code::WHITE) };
    bar_box(f, 52, 102, 2, 17, m_fill, true);
    text(f, "M:", 57, 12, m_ink);
    text(f, v.timebase, 57 + text_width("M:"), 12, m_ink);
    // trigger-position bar: square box 105..=215, memory line row 10, window brackets, trigger marker
    bar_box(f, 105, 215, 2, 17, stock::PANEL, false);
    hline(f, 109, 211, 10, stock::LIGHT_GREY);
    let (w0, w1) = v.window;
    vline(f, w0, 3, 16, stock::LIGHT_GREY);
    hline(f, w0, w0 + 2, 3, stock::LIGHT_GREY);
    hline(f, w0, w0 + 2, 16, stock::LIGHT_GREY);
    vline(f, w1, 3, 16, stock::LIGHT_GREY);
    hline(f, w1 - 2, w1, 3, stock::LIGHT_GREY);
    hline(f, w1 - 2, w1, 16, stock::LIGHT_GREY);
    for (i, y) in (6..=9).enumerate().filter(|_| v.trig_pos_shown) {
        let half = 3 - i as i32;
        hline(f, v.trig_col_bar - half, v.trig_col_bar + half, y, stock::LIGHT_GREY);
    }
    let (t_fill, t_ink) = if matches!(v.focus, Focus::Horizontal | Focus::Trigger) { (stock::LIGHT_GREY, Code::BLACK) } else { (stock::PANEL, stock::ORANGE) };
    bar_box(f, 219, 283, 2, 17, t_fill, true);
    text(f, "T:", 222, 12, t_ink);
    text(f, v.trig_delay, 222 + text_width("T:"), 12, t_ink);
    status_icons(f, &v.power);
}

/// USB plug + battery, our own drawing inside the stock status slot (cols 284..=319).
fn status_icons(f: &mut Frame, v: &PowerShown) {
    if v.external {
        // USB trident: stem col 290 rows 4..=15, arms rows 7..=10
        vline(f, 290, 4, 15, Code::WHITE);
        hline(f, 289, 291, 5, Code::WHITE);
        vline(f, 287, 7, 9, Code::WHITE);
        vline(f, 293, 7, 8, Code::WHITE);
        hline(f, 287, 293, 10, Code::WHITE);
        hline(f, 289, 291, 15, Code::WHITE);
    }
    // battery body cols 296..=313 rows 5..=14, nub cols 314..=315 rows 7..=12
    outline(f, Area { x0: 296, x1: 313, y0: 5, y1: 14 }, Code::WHITE);
    rect(f, Area { x0: 314, x1: 315, y0: 7, y1: 12 }, Code::WHITE);
    let bars = v.battery_bars.min(4) as i32;
    let colour = if bars <= 1 { stock::RED } else { stock::GREEN };
    for b in 0..bars {
        let x = 298 + 4 * b;
        rect(f, Area { x0: x, x1: x + 2, y0: 7, y1: 12 }, colour);
    }
    if v.low_battery_off {
        // 8.x-LOWBAT note: the whole body red until the power drops (has priority over the measurement warning)
        rect(f, Area { x0: 297, x1: 312, y0: 6, y1: 13 }, stock::RED);
    } else if v.low_battery_warn {
        draw_warning_mark(f);
    }
    if v.external {
        // lightning bolt in white over the bars
        for (i, y) in (6..=13).enumerate() {
            let x = 306 - i as i32 / 2;
            hline(f, x, x + 1, y, Code::WHITE);
        }
    }
}

/// A red '!' (2 px wide, rows 7..=12 like the bars) centred in the battery body. It only shows below the
/// lowest bar level, where the body holds no bars (host test `warning_mark_never_overlaps_a_bar`).
fn draw_warning_mark(f: &mut Frame) {
    rect(f, Area { x0: 304, x1: 305, y0: 7, y1: 10 }, stock::RED); // stroke
    rect(f, Area { x0: 304, x1: 305, y0: 12, y1: 12 }, stock::RED); // dot
}

/// Bottom bar rows 221..=239 (../docs/28 'Bottom bar').
fn bottom_bar(f: &mut Frame, v: &MainView) {
    for (i, ch) in v.ch.iter().enumerate() {
        let x0 = 3 + 69 * i as i32;
        let selected = v.selected() == Some(i);
        let fill = if selected { stock::LIGHT_GREY } else { stock::PANEL };
        let ink = if !ch.on { stock::GREY } else { CH_COLOUR[i] };
        bar_box(f, x0, x0 + 65, 223, 238, fill, true);
        // channel tag: rounded square cols x0+2..=x0+11, rows 225..=236, digit in the panel colour (both tags)
        rect(f, Area { x0: x0 + 2, x1: x0 + 11, y0: 226, y1: 235 }, ink);
        hline(f, x0 + 3, x0 + 10, 225, ink);
        hline(f, x0 + 3, x0 + 10, 236, ink);
        text(f, ch.tag, x0 + 4, 234, stock::PANEL);
        let text_ink = if selected { Code::BLACK } else { ink };
        text(f, ch.scale, x0 + 13, 234, text_ink);
        if ch.tag != MATH_TAG {
            coupling_icon(f, x0 + 53, 229, ch.coupling, text_ink); // the math trace has no coupling
        }
    }
    bar_box(f, 141, 216, 223, 238, stock::PANEL, true);
    let w = text_width(v.sample_rate);
    text(f, v.sample_rate, 179 - w / 2, 233, Code::WHITE);
    let (t_fill, src) = if v.focus == Focus::Trigger {
        (stock::LIGHT_GREY, Code::BLACK)
    } else {
        (stock::PANEL, CH_COLOUR[v.trig_source.min(1)])
    };
    bar_box(f, 219, 315, 223, 238, t_fill, true);
    text(f, v.trig_label, 222, 233, src);
    edge_icon(f, 261, 226, v.rising, src);
    text(f, v.trig_level, 313 - text_width(v.trig_level), 233, src);
}

/// Coupling symbol, 7 x 3 px from (x, y): DC = line over dashes, AC = wave, GND = ground bars.
fn coupling_icon(f: &mut Frame, x: i32, y: i32, c: Coupling, ink: Code) {
    match c {
        Coupling::Dc => {
            hline(f, x, x + 6, y, ink);
            for i in 0..4 {
                px(f, x + 2 * i, y + 2, ink);
            }
        }
        Coupling::Ac => {
            for i in 0..7 {
                px(f, x + i, y + [1, 0, 0, 1, 2, 2, 1][i as usize], ink);
            }
        }
        Coupling::Gnd => {
            hline(f, x, x + 6, y, ink);
            hline(f, x + 2, x + 4, y + 2, ink);
        }
    }
}

/// Edge symbol 7 x 10 px from (x, y): rising = low left, high right with an up arrow; falling mirrored.
fn edge_icon(f: &mut Frame, x: i32, y: i32, rising: bool, ink: Code) {
    let (low, high) = if rising { (x, x + 6) } else { (x + 6, x) };
    vline(f, x + 3, y, y + 9, ink);
    hline(f, low.min(x + 3), low.max(x + 3), y + 9, ink);
    hline(f, high.min(x + 3), high.max(x + 3), y, ink);
    let tip = if rising { y + 3 } else { y + 6 };
    let dir = if rising { 1 } else { -1 };
    hline(f, x + 2, x + 4, tip + dir, ink);
}

/// Rows of a channel zero marker above and below its centre row (`main_screen` marker_row keeps the whole marker inside
/// the trace area with it): the stock arrow, rows zero-3..=zero+3.
pub const ZERO_MARKER_HALF: i32 = 3;
/// Rows of the trigger level marker above and below its centre row: the stock arrow, rows level-4..=level+4.
pub const LEVEL_MARKER_HALF: i32 = 4;

/// Side strips of the trace area: channel zero markers (left) and trigger level marker (right).
fn markers(f: &mut Frame, v: &MainView) {
    for (i, ch) in v.ch.iter().enumerate() {
        if ch.on {
            // arrow pointing right, cols 2..=9, rows zero-3..=zero+3 (widths 5,6,7,8,7,6,5)
            for d in -ZERO_MARKER_HALF..=ZERO_MARKER_HALF {
                hline(f, 2, 9 - d.abs(), ch.zero_row + d, CH_COLOUR[i]);
            }
        }
    }
    // trigger level: arrow pointing left, tip col 312, rows level-4..=level+4, right edge col 316 (`LEVEL_MARKER_COLS`)
    let src = CH_COLOUR[v.trig_source.min(1)];
    for d in -LEVEL_MARKER_HALF..=LEVEL_MARKER_HALF {
        hline(f, 312 + d.abs(), 316, v.trig_level_row + d, src);
    }
    // trigger time: orange pentagon outline with a T, rows 20..=30, centre column trig_time_col (key inside); none in roll
    if !v.trig_pos_shown {
        return;
    }
    let c = v.trig_time_col;
    hline(f, c - 3, c + 3, 20, stock::ORANGE);
    vline(f, c - 4, 21, 26, stock::ORANGE);
    vline(f, c + 4, 21, 26, stock::ORANGE);
    for k in 1..=3 {
        px(f, c - 4 + k, 26 + k, stock::ORANGE);
        px(f, c + 4 - k, 26 + k, stock::ORANGE);
    }
    px(f, c, 30, stock::ORANGE);
    hline(f, c - 2, c + 2, 22, stock::ORANGE);
    vline(f, c, 23, 26, stock::ORANGE);
}

/// Draw the whole main screen overlay for `v`.
pub fn draw(f: &mut Frame, v: &MainView) {
    f.clear(stock::BACKGROUND);
    rect(f, KEY_AREA, Code::KEY);
    top_bar(f, v);
    bottom_bar(f, v);
    markers(f, v);
}
