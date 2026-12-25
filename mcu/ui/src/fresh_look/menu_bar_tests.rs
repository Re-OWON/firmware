//! Menu bar tests: the open/close band pair (mock r2_24), the status cells over a cursor, the
//! Upgrade cell, the slot-fit assert (tray cell, peek column: 0 overflow lines; the tray title and
//! value lines keep an empty row between them) and the tab dot clearance.

extern crate std;
use crate::face::FACE_S;
use crate::menu::*;
use crate::menu_harness::Menu;
use crate::menu_tests::{bar, each_menu, open_upgrade_page, titles};
use crate::screen::{self, Overlay, Page};
use crate::tray::{TITLE_BASE, TITLE_ONLY_BASE, TOP, VALUE_BASE};
use crate::{Image, band_mask};
use std::boxed::Box;
use std::format;
use std::println;
use std::string::String;
use std::vec::Vec;

fn render(f: impl FnMut(&mut crate::Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut crate::Frame::new(), f);
    img
}

/// The bands (8 rows each) in which two whole frames differ.
fn changed_bands(a: &Image, b: &Image) -> crate::BandMask {
    let mut m = 0;
    for y in 0..crate::HEIGHT {
        if (0..crate::WIDTH).any(|x| a.get(x, y) != b.get(x, y)) {
            m |= band_mask(y as i32, y as i32);
        }
    }
    m
}

/// Mock r2_24 (tray B open / close = bands 23..29): opening the Trigger menu over the scope screen changes exactly the
/// bands of rows 184..239 (tab, moved status cells, tray), and `screen::dirty` marks a superset of them.
#[test]
fn tray_b_open_close_changes_bands_23_to_29() {
    let fx = crate::fixture::Fixture::default();
    let mut m = Menu::default();
    // focus on TRIG first (the key path sets it on open): the pair then differs by the menu alone (as the mock pair)
    m.key(Key::Trigger, 0);
    m.key(Key::Return, 10);
    assert!(
        !m.menu.is_open() && m.menu.focus(&m.user) == scope_core::focus::Focus::Trigger,
        "closed, TRIG focus kept"
    );
    let closed_drawn =
        screen::Drawn::of(&fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    let closed = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    m.key(Key::Trigger, 20);
    assert!(m.menu.is_open());
    let open_drawn =
        screen::Drawn::of(&fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    let open = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    let want = band_mask(184, 239);
    assert_eq!(want, 0x7F << 23, "bands 23..29");
    assert_eq!(changed_bands(&closed, &open), want, "open: changed bands");
    assert_eq!(changed_bands(&open, &closed), want, "close: changed bands");
    let d = screen::dirty(&closed_drawn, &open_drawn);
    assert_eq!(d & want, want, "dirty on open is a superset");
    let d = screen::dirty(&open_drawn, &closed_drawn);
    assert_eq!(d & want, want, "dirty on close is a superset");
    assert_eq!(screen::MENU_ROWS, (184, 239), "the menu rows start at the tab");
}

/// A voltage cursor on row 200 (inside the status cells' rows 196..214 of an open menu) leaves the cell pixels intact:
/// the cells are drawn at the menu stage, after the cursors.
#[test]
fn cursor_at_row_200_leaves_the_open_menu_cells_intact() {
    let mut fx = crate::fixture::Fixture::default();
    let mut m = Menu::default();
    m.key(Key::Trigger, 0);
    let plain = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    m.set(Setting::CursorType, 1); // Volt(CH1)
    fx.cursors.rows = [200, 205];
    let with = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    for y in 196..=214usize {
        for x in 0..crate::WIDTH {
            assert_eq!(with.get(x, y), plain.get(x, y), "cell pixel {x},{y}");
        }
    }
    // the cursor itself is drawn (above the tab rows)
    let mut m2 = Menu::default();
    m2.set(Setting::CursorType, 1);
    let closed = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m2.menu, &m2.user, Overlay::None), false);
    });
    let m3 = Menu::default(); // the same closed menu with the cursor type 0 (no cursor)
    let none = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m3.menu, &m3.user, Overlay::None), false);
    });
    assert!(
        (0..crate::WIDTH).any(|x| closed.get(x, 200) != none.get(x, 200)),
        "the cursor shows with the menu closed"
    );
}

/// Idle, Armed, Error, the prompt and a note differ from each other inside tray cell 2 only (+ the
/// confirm panel of the prompt).
#[test]
fn upgrade_cell_shows_state() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let idle = bar(&m);
    m.menu.set_inputs(m.menu.inputs().with_upgrade(UpgradeState::Armed));
    let armed = bar(&m);
    m.menu.set_inputs(m.menu.inputs().with_upgrade(UpgradeState::Error));
    let error = bar(&m);
    m.key(Key::F3, 100);
    let again = bar(&m);
    m.key(Key::Return, 200);
    m.set_note(Act::Upgrade, "Low bat");
    let noted = bar(&m);
    m.menu.set_inputs(m.menu.inputs().with_upgrade(UpgradeState::Idle));
    assert_eq!(bar(&m).as_bytes(), noted.as_bytes(), "a note wins over the state");
    let (x0, x1) = crate::softkeys::box_cols(2);
    let in_cell2 = |x: usize, y: usize| {
        (x0 as usize..=x1 as usize).contains(&x) && y >= crate::tray::TOP as usize
    };
    let images = [
        ("idle", &idle),
        ("armed", &armed),
        ("error", &error),
        ("again", &again),
        ("note", &noted),
    ];
    for (i, (na, a)) in images.iter().enumerate() {
        for (nb, b) in &images[i + 1..] {
            let mut differ = false;
            for y in 0..crate::HEIGHT {
                for x in 0..crate::WIDTH {
                    if a.get(x, y) != b.get(x, y) {
                        let panel = (*na == "again" || *nb == "again")
                            && PANEL_AREA.contains(x as i32, y as i32);
                        assert!(
                            in_cell2(x, y) || panel,
                            "{na} vs {nb}: pixel {x},{y} outside cell 2"
                        );
                        differ = true;
                    }
                }
            }
            assert!(differ, "{na} and {nb} look the same");
        }
    }
}

/// The menu tab: the def name in upper case, CH1 yellow for the CH1 menu, WHITE for Trigger; one dot per page.
#[test]
fn tab_name_colour_and_dots() {
    let mut m = Menu::new();
    m.key(Key::Ch1, 0);
    let ch1 = bar(&m);
    let inks = |img: &Image| {
        (184..=195usize)
            .flat_map(|y| (11..60usize).map(move |x| (x, y)))
            .map(|(x, y)| img.get(x, y))
            .collect::<Vec<_>>()
    };
    assert!(inks(&ch1).contains(&crate::carbon::CH1), "CH1 tab text in CH1 colour");
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    let trig = bar(&m);
    assert!(
        !inks(&trig).contains(&crate::carbon::CH1) && inks(&trig).contains(&crate::Code::WHITE),
        "Trigger tab text WHITE"
    );
    // dots at x 15 + the measured "TRIGGER" width + 3 + 6p, rows 188..190; page 1 shown = WHITE, the next GREY1
    let w = FACE_S.width("TRIGGER");
    assert_eq!(
        trig.get(tab_dot_x(w, 0) as usize, 189),
        crate::Code::WHITE,
        "dot of the shown page"
    );
    assert_eq!(
        trig.get(tab_dot_x(w, 1) as usize, 189),
        crate::carbon::GREY1,
        "dot of the next page"
    );
    // the name's ink rows (WHITE over the name columns): exactly 186..=193 (baseline TAB_TEXT.1 = 194, cap 8 rows) in the
    // tab rows 184..=195, so two empty rows lie over and under it
    let name_rows: Vec<usize> = (184..=195usize)
        .filter(|&y| {
            (TAB_TEXT.0 as usize..(TAB_TEXT.0 + w) as usize)
                .any(|x| trig.get(x, y) == crate::Code::WHITE)
        })
        .collect();
    assert_eq!(name_rows, (186..=193).collect::<Vec<usize>>(), "TRIGGER ink rows");
}

/// For every menu name (SAVE included) at least one empty column lies between the last ink column
/// of the upper-case name (pen x `TAB_TEXT.0`) and dot 0, and the dots of up to 5 pages stay inside the tab box.
#[test]
fn tab_dot_clear_of_name_ink() {
    let s = FACE_S;
    let mut names = 0;
    each_menu(&mut |def| {
        let up = def.name.to_ascii_uppercase();
        let mut last_ink = i32::MIN;
        for (i, c) in up.char_indices() {
            let pen = TAB_TEXT.0 + s.width(&up[..i]);
            s.glyph_ink(c, |dx, _| last_ink = last_ink.max(pen + dx));
        }
        let dot0 = tab_dot_x(s.width(&up), 0);
        assert!(
            dot0 - last_ink > 1,
            "tab {}: name ink ends column {last_ink}, dot 0 at {dot0}: no empty column",
            def.name
        );
        for pages in 1..=5 {
            let (last_dot_end, box_end) =
                (tab_dot_x(s.width(&up), pages - 1) + 2, tab_box_x1(s.width(&up), pages));
            assert!(
                last_dot_end < box_end,
                "tab {}: {pages} pages: last dot ends {last_dot_end}, box ends {box_end}",
                def.name
            );
            if pages >= 4 {
                // the room right of the last dot equals the room left of the name: the box is symmetric about the content
                assert_eq!(
                    box_end - last_dot_end,
                    TAB_TEXT.0 - TAB_X0,
                    "tab {}: {pages} pages: right margin",
                    def.name
                );
            }
        }
        names += 1;
    });
    assert!(names >= 10, "menus visited: {names}");
}

/// Slot fit: every item string in a tray cell (S face vs `ITEM_TEXT_PX`) and the peek
/// column of each Choice (top row vs row 19, entry width vs 72 px) fit: 0 overflow lines. The tab is `tab_dot_clear_of_name_ink`.
#[test]
fn slot_fit_list_has_no_overflow() {
    let s = FACE_S;
    // The lowest ink row of any two-line tray title and the highest ink row of any tray value (from the baselines)
    let (mut title_bottom, mut value_top) = (i32::MIN, i32::MAX);
    let ink_rows = |text: &str, bottom: &mut i32, top: &mut i32| {
        for c in text.chars() {
            s.glyph_ink(c, |_, y| (*bottom, *top) = ((*bottom).max(y), (*top).min(y)));
        }
    };
    let mut lines: Vec<String> = Vec::new();
    each_menu(&mut |def| {
        for page in def.pages {
            for item in page {
                // the tray cell: the first string is the title, the others are values (current option, label, state)
                for (i, t) in titles(item).into_iter().enumerate() {
                    let (mut b, mut u) = (i32::MIN, i32::MAX);
                    ink_rows(t, &mut b, &mut u);
                    if i == 0 {
                        // a Radio / Sub cell is title-only (value-less): its title is not on the title line (TITLE_ONLY_BASE)
                        if !matches!(item, Item::Radio { .. } | Item::Sub { .. }) {
                            title_bottom = title_bottom.max(TITLE_BASE.saturating_add(b));
                        }
                        // every title that can stand alone (Radio, Sub, Action with label "", Checklist) at TITLE_ONLY_BASE:
                        // ink inside the box rows TOP+2..=TOP+22 and, with the chevron cells, clear of the chevron (x1-8)
                        let alone = match item {
                            Item::Radio { .. } | Item::Sub { .. } | Item::Checklist { .. } => true,
                            Item::Action { label, .. } => label.is_empty(),
                            _ => false,
                        };
                        if alone {
                            if TITLE_ONLY_BASE + b > TOP + 22 || TITLE_ONLY_BASE + u < TOP + 2 {
                                lines.push(format!(
                                    "SLOT-FIT title-only {}: '{t}' ink rows {}..={}",
                                    def.name,
                                    TITLE_ONLY_BASE + u,
                                    TITLE_ONLY_BASE + b
                                ));
                            }
                            if matches!(item, Item::Sub { .. } | Item::Checklist { .. }) {
                                // cell 0 (box_cols), centred as `face::text_c`; the chevron sits at x1-8
                                let (x0, x1) = crate::softkeys::box_cols(0);
                                let (start, mut last) =
                                    (x0 + (x1 - x0 + 1 - s.width(t)) / 2, i32::MIN);
                                for (at, c) in t.char_indices() {
                                    let pen = start + s.width(&t[..at]);
                                    s.glyph_ink(c, |dx, _| last = last.max(pen + dx));
                                }
                                if last > x1 - 10 {
                                    lines.push(format!(
                                        "SLOT-FIT title-only {}: '{t}' last ink column {last} > {}",
                                        def.name,
                                        x1 - 10
                                    ));
                                }
                            }
                        }
                    } else {
                        value_top = value_top.min(VALUE_BASE.saturating_add(u));
                    }
                    let w = s.width(t);
                    if w > ITEM_TEXT_PX {
                        lines.push(format!(
                            "SLOT-FIT tray {}: '{t}' {w} px > {ITEM_TEXT_PX} px",
                            def.name
                        ));
                    }
                }
                // A Field with a list (two or more options) peeks as a Choice does
                let peeked = match item {
                    Item::Choice { title, setting, options } => {
                        Some((*title, Some(*setting), *options))
                    }
                    Item::Field { title, options, .. } if options.len() >= 2 => {
                        Some((*title, None, *options))
                    }
                    _ => None,
                };
                if let Some((title, setting, options)) = peeked {
                    let file_names = setting == Some(Setting::FileNumber);
                    let entries: Vec<&str> = if file_names {
                        FILE_NAMES.iter().flatten().copied().collect()
                    } else {
                        options.to_vec()
                    };
                    let n = if file_names { FILE_NAMES[0].len() } else { entries.len() };
                    // The product's window rule (`peek_window`), the column top at the worst current entry
                    let top = (0..n).map(|c| peek_window(n, c).2).min().unwrap_or(184);
                    if top < 19 {
                        lines.push(format!(
                            "SLOT-FIT peek {} > {title}: {n} entries, top row {top} < 19",
                            def.name
                        ));
                    }
                    for e in entries {
                        let w = 5 + s.width(e);
                        if w > 72 {
                            lines.push(format!(
                                "SLOT-FIT peek {} > {title}: '{e}' {w} px > 72 px",
                                def.name
                            ));
                        }
                    }
                }
            }
        }
    });
    lines.sort();
    lines.dedup();
    assert!(lines.is_empty(), "slot-fit overflows: {lines:#?}");
    // the Page cell: title "Page", value "p/n"
    let (mut b, mut u) = (i32::MIN, i32::MAX);
    ink_rows("Page", &mut b, &mut u);
    title_bottom = title_bottom.max(TITLE_BASE + b);
    (b, u) = (i32::MIN, i32::MAX);
    ink_rows("0123456789/", &mut b, &mut u);
    value_top = value_top.min(VALUE_BASE + u);
    assert!(
        value_top - title_bottom > 1,
        "tray: title ink ends row {title_bottom}, value ink starts row {value_top}: no empty row"
    );
    println!(
        "TRAY-GAP title bottom row {title_bottom}, value top row {value_top}, empty rows {}",
        value_top - title_bottom - 1
    );
}

///  More than 13 entries show 13, the current one 6 below the window top where the ends allow
/// (Trigger Holdoff, 29 entries: current 0, 6, 7, 28 = first shown 0, 0, 1, 16), the column top at row 26.
#[test]
fn peek_window_of_13() {
    let mut holdoff = 0;
    each_menu(&mut |def| {
        for item in def.pages.iter().flatten() {
            if let Item::Choice { title: "Holdoff", options, .. } = item {
                holdoff = options.len();
            }
        }
    });
    assert_eq!(holdoff, 29, "Trigger Holdoff entries");
    for (cur, start) in [(0, 0), (6, 0), (7, 1), (28, 16)] {
        assert_eq!(peek_window(holdoff, cur), (start, 13, 26), "current {cur}");
    }
    assert_eq!(peek_window(3, 2), (0, 3, 146), "3 entries: all, top 146 (rows 148..183 + pad)");
}

/// Mock r2_23 (peek list = band_mask(148, 183)): the CH1 menu after `Ch1` against `Ch1, F2, F2, F2` (Coupling back at
/// DC, the peek up) differs in exactly those bands; `screen::dirty` marks a superset; the expiry frame is the first.
#[test]
fn peek_list_changes_bands_148_to_183() {
    let fx = crate::fixture::Fixture::default();
    let mut m = Menu::default();
    m.key(Key::Ch1, 0);
    let a_drawn =
        screen::Drawn::of(&fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    let a = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    for t in [10, 20, 30] {
        m.key(Key::F2, t);
    }
    assert_eq!(m.peek_slot(), Some(1));
    let b_drawn =
        screen::Drawn::of(&fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    let b = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    let want = band_mask(148, 183);
    assert_eq!(changed_bands(&a, &b), want, "peek: changed bands");
    let d = screen::dirty(&a_drawn, &b_drawn);
    assert_eq!(d & want, want, "dirty on open is a superset");
    m.tick(30 + crate::menu::PEEK_MS);
    assert_eq!(m.peek_slot(), None);
    let c_drawn =
        screen::Drawn::of(&fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    let c = render(|f| {
        screen::draw(f, &fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None), false);
    });
    assert_eq!(changed_bands(&a, &c), 0, "expired = the frame before");
    let d = screen::dirty(&b_drawn, &c_drawn);
    assert_eq!(d & want, want, "dirty on expiry is a superset");
}
