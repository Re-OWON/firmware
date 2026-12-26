//! The layout rects, rows and columns the unit checker scripts compare the screen against,
//! read from the ui consts themselves: `uirender --rects` prints `entries` as JSON, the scripts
//! read that and keep no copy of a rect, row or column. Rects are `[x0, x1, y0, y1]` inclusive;
//! other entries are plain number lists named in the doc line. Host only (feature `test-support`);
//! the fresh-look entries exist in the fresh build.
use crate::cursor::{COL_MAX, COL_MIN, ROW_MAX, ROW_MIN};
use crate::draw::{CELL_BASE, CELL_H, KEY_AREA};
use crate::softkeys::{BAR, MENU_Y0, box_cols};

/// The USB plug + battery icons of the top bar: live power state no read-back carries; the host
/// GEN page check masks it.
pub const POWER_ICONS: crate::draw::Area = crate::draw::Area { x0: 287, x1: 315, y0: 4, y1: 15 };
/// Every column the trigger level marker draws: pointer col 311 + the tab (host AC-coupling mask).
pub const LEVEL_MARKER_COLS: (i32, i32) = (311, crate::main_chrome::LEVEL_TAB.1);

fn rect(a: crate::draw::Area) -> [i32; 4] {
    [a.x0, a.x1, a.y0, a.y1]
}

/// Calls `emit(name, numbers)` for every exported entry (names are `module.item`, the numbers are
/// listed per entry).
pub fn entries(emit: &mut dyn FnMut(&str, &[i32])) {
    // trace area and cursor range (d37_rows ROW_MIN .. COL_MAX)
    emit("draw.KEY_AREA", &rect(KEY_AREA));
    emit("cursor.range", &[COL_MIN, COL_MAX, ROW_MIN, ROW_MAX]);
    // the cursor lines run down to the row above the menu bar
    emit("cursor.line_rows", &[ROW_MIN, MENU_Y0 - 1]);
    // the REF info lines: first row of the first line, line pitch, left pen column (ref_unit
    // info_lines)
    emit(
        "main_screen.REF_INFO",
        &[
            crate::main_screen::REF_INFO_ROW,
            crate::main_screen::REF_INFO_PITCH,
            crate::main_screen::REF_INFO_COL,
        ],
    );
    // the cursor readout box: first row of the stack, line height, cell baseline (uic_unit)
    emit("cursor.readout", &[crate::cursor::READOUT_TOP, CELL_H, CELL_BASE]);
    // measure readout: pen column of every line (measure_view)
    emit("measure_view.READOUT_X", &[crate::measure_view::READOUT_X]);
    // the menu bar: first row, whole bar, the four soft-key boxes' columns
    emit("softkeys.MENU_Y0", &[MENU_Y0]);
    emit("softkeys.BAR", &rect(BAR));
    for slot in 0..4 {
        let (x0, x1) = box_cols(slot);
        emit(
            [
                "softkeys.box_cols0",
                "softkeys.box_cols1",
                "softkeys.box_cols2",
                "softkeys.box_cols3",
            ][slot as usize],
            &[x0, x1],
        );
    }
    // the bar of each look: first row the open menu owns, first row of the cells showing the menu
    // values (d37_rows GEOM)
    emit("geom.menu_rows", &[MENU_Y0, MENU_Y0]);
    // the About panel text: pen x, key line baseline (uic_unit ABOUT_AT)
    emit("menu.panel_text", &[crate::menu::PANEL_TEXT_X, crate::menu::PANEL_KEY_Y]);
    // the note band rows y0, y1 and its text baseline / padding (uic_unit NOTE_BAND, NOTE_BASE,
    // NOTE_PAD)
    emit("note.band_rows", &[crate::note::BAND.y0, crate::note::BAND.y1]);
    emit("note.base_pad", &[crate::note::BASELINE, crate::note::PAD]);
    // the FFT label's Pk lines (line 2 + the CH2 line 3 of the both-spectra block): first row (line
    // 2 top, one 12-row line below ROW_TOP) .. last row of Block::FftBoth (uic_unit FFT live mask,
    // the fft button's flip rows below it)
    emit("fft_label.PK_ROWS", &[crate::fft_label::PK_ROWS.0, crate::fft_label::PK_ROWS.1]);
    fresh(emit);
}

fn fresh(emit: &mut dyn FnMut(&str, &[i32])) {
    use crate::WIDTH;
    use crate::dmm_screen::page as dmm;
    use crate::main_chrome::{STRIP_BASE, STRIP_ROWS};
    use crate::menu::bar as bar_look;
    let (b, tray) = (crate::menu::BAR_TOP, crate::tray::TOP);
    emit("geom.fresh", &[b, tray]);
    // power icons: USB plug + battery bars (the live pixels of every fresh page's top bar)
    let p = POWER_ICONS;
    emit("main_chrome.POWER_ICONS", &[p.x0, p.x1, p.y0, p.y1]);
    // DMM page: the reading follows the live meter between the DMM? read-back and the screenshot
    // (value digits to the unit's left neighbour column, rows READING_ROWS; the 8 is the value
    // box's left edge), the range / state text on the top strip (RANGE_END right end, STATE_LEFT =
    // the left edge of the state text on the name's pen, rows the strip's cap above STRIP_BASE ..
    // its descender)
    emit(
        "dmm_page.reading",
        &[dmm::READING_COLS.0, dmm::READING_COLS.1, dmm::READING_ROWS.0, dmm::READING_ROWS.1],
    );
    emit("dmm_page.range_state", &[dmm::STATE_LEFT, dmm::RANGE_END.0, STRIP_ROWS.0, STRIP_ROWS.1]);
    emit(
        "dmm_page.hold_chip",
        &[dmm::HOLD_COLS.0, dmm::HOLD_COLS.1, dmm::CHIP_ROWS.0, dmm::CHIP_ROWS.1],
    );
    emit("dmm_page.note_rect", &[0, WIDTH as i32 - 1, dmm::NOTE_ROWS.0, dmm::NOTE_ROWS.1]);
    emit("dmm_page.state_at", &[dmm::FUNC_AT.0, STRIP_BASE]);
    // the value's right end (pen of face::text_r, the XL value box's last column), the REL chip's
    // columns x0, x1 (HOLD_COLS' left neighbour), the chips' label baseline (S face), the value's
    // baseline (the fake DMM page and font_h1_unit's value box read these)
    emit("dmm_page.VALUE_END", &[dmm::VALUE_END]);
    emit("dmm_page.VALUE_BASE", &[dmm::VALUE_BASE]);
    emit("dmm_page.REL_COLS", &[dmm::REL_COLS.0, dmm::REL_COLS.1]);
    emit("dmm_page.CHIP_BASE", &[dmm::CHIP_BASE]);
    // GEN page rows: first row top, row pitch, value column (uic_unit GEN_ROW_Y0, GEN_ROW_PITCH,
    // GEN_VALUE_X)
    emit(
        "gen_page.rows",
        &[
            crate::gen_screen::page::ROW_Y0,
            crate::gen_screen::page::ROW_PITCH,
            crate::gen_screen::page::VALUE_X,
        ],
    );
    // the tray: top row, title / value / title-only baselines
    emit(
        "tray.rows",
        &[tray, crate::tray::TITLE_BASE, crate::tray::VALUE_BASE, crate::tray::TITLE_ONLY_BASE],
    );
    // the Type list over soft key F3 (13 entries): columns x0, x1, top row (peek_window), bottom
    // row, entry height, text x offset, baseline offset, first entry row
    let (x0, x1) = box_cols(2);
    let top = bar_look::peek_window(13, 0).2;
    emit(
        "menu_bar.list",
        &[
            x0,
            x1,
            top,
            bar_look::PEEK_BOTTOM,
            bar_look::PEEK_ROW,
            bar_look::LIST_TEXT_X,
            bar_look::PEEK_BASELINE,
            top + bar_look::PEEK_PAD,
        ],
    );
}
