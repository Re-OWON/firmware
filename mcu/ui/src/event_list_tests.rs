//! Host tests of the decode event list table (event_list.rs): rows, the inverted selection, red
//! faults, the states without a page, and the arrow keys of the open list (Menu::key). Rendered
//! through `tests::image`.
extern crate std;
use crate::draw::{Area, CELL_H};
use crate::event_list::{ListView, PANEL, ROW0_TOP, ROWS, draw};
use crate::menu::{Act, Event, Key};
use crate::menu_harness::Menu;
use crate::{Code, carbon, look};
use scope_core::decode::job::Page;
use scope_core::decode::table::Cursor;
use scope_core::decode::uart::{Entry, Fault};
use scope_core::decode::{self, menu::DecodeItem};

const RATE: u32 = 1_000_000;

/// 12 UART entries of one byte each, sample 100 apart; entry 2 has a framing fault, entry 10 a
/// parity fault.
fn entries() -> std::vec::Vec<Entry> {
    (0..12u32)
        .map(|i| {
            let fault = match i {
                2 => Fault::Framing,
                10 => Fault::Parity,
                _ => Fault::None,
            };
            Entry::uart(100 * i + 50, 100 * i + 90, 0x41 + i as u8, fault)
        })
        .collect()
}

fn view<'a>(page: Option<Page<'a>>, sel: u16) -> ListView<'a> {
    ListView {
        options: decode::menu::DecodeItem::Decode.put(decode::menu::DEFAULT, 1), // on, Hex
        cursor: Cursor { sel },
        page,
        idle: None,
        trig_sample: 500,
        rate_milli_sps: u64::from(RATE) * 1000,
    }
}

fn page(es: &[Entry], total: u16) -> Page<'_> {
    let faults = es.iter().filter(|e| e.fault != Fault::None).count() as u16;
    let next_fault = es.iter().position(|e| e.fault != Fault::None).map(|n| n as u16);
    let rate_milli_sps = u64::from(RATE) * 1000;
    Page { first: 0, entries: es, total, faults, next_fault, rate_milli_sps, offset: 0 }
}

fn render(v: &ListView<'_>) -> std::boxed::Box<crate::Image> {
    crate::tests::image(|b| {
        b.clear(Code::KEY);
        draw(b, v, crate::band_work::Direct);
    })
}

fn row(r: usize) -> Area {
    let y0 = ROW0_TOP + r as i32 * CELL_H;
    Area { x0: PANEL.x0 + 1, x1: PANEL.x1 - 1, y0, y1: y0 + CELL_H - 1 }
}

fn count(img: &crate::Image, a: Area, c: Code) -> usize {
    (a.y0..=a.y1)
        .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
        .filter(|&(x, y)| img.get(x as usize, y as usize) == c)
        .count()
}

/// The rows: the selected one is a white bar (dark text), the others sit on the panel colour with
/// white text, a fault entry is red; the first ROWS entries show, the title carries "1/12 Page
/// 1/2".
#[test]
fn rows_selection_and_faults() {
    let es = entries();
    let img = render(&view(Some(page(&es, 12)), 0));
    let edge = |r: usize| img.get((PANEL.x1 - 2) as usize, (row(r).y0 + 1) as usize);
    assert_eq!(edge(0), Code::WHITE, "selected row = white bar");
    for r in 1..ROWS {
        assert_eq!(edge(r), carbon::SURFACE, "row {r} on the panel colour");
    }
    assert!(count(&img, row(0), Code::BLACK) > 8, "dark text on the bar");
    assert!(count(&img, row(1), Code::WHITE) > 8, "white text, row 1");
    assert_eq!(count(&img, row(1), carbon::RED), 0, "row 1 has no fault");
    assert!(count(&img, row(2), carbon::RED) > 8, "framing fault in red");
    assert_eq!(count(&img, row(2), Code::WHITE), 0, "no white in the fault row");
    // row ROWS is not shown on this screen (entry 8 .. 11 are the next screen) a ninth row would
    // start where the panel ends: nothing is drawn below it
    let below = Area { y0: PANEL.y1 + 1, y1: PANEL.y1 + CELL_H, ..row(ROWS) };
    for c in [Code::WHITE, carbon::SURFACE, carbon::RED] {
        assert_eq!(count(&img, below, c), 0, "nothing below the panel: {c:?}");
    }
    assert_eq!(
        img.get((PANEL.x1 - 2) as usize, (PANEL.y1 + 1 + CELL_H) as usize),
        Code::KEY,
        "nothing below the panel"
    );
}

/// A selected fault row: red text on the white bar; the screen moves in whole screens (entry 10 =
/// the second screen's row 2, entry 8 on top).
#[test]
fn selected_fault_and_the_second_screen() {
    let es = entries();
    let img = render(&view(Some(page(&es, 12)), 10));
    let edge = |r: usize| img.get((PANEL.x1 - 2) as usize, (row(r).y0 + 1) as usize);
    assert_eq!(edge(2), Code::WHITE, "entry 10 = row 2 of the screen from entry 8");
    assert_eq!(edge(0), carbon::SURFACE);
    assert!(count(&img, row(2), carbon::RED) > 8, "parity fault, red on the bar");
    // entries 8 .. 11 fill rows 0 .. 3, rows 4.. are empty panel
    assert!(count(&img, row(3), Code::WHITE) > 8);
    assert_eq!(count(&img, row(4), Code::WHITE), 0, "no 13th entry");
}

/// While the job re-decodes for another page: "Decoding..." (orange) and no row; no frames: the
/// grey line.
#[test]
fn decoding_and_empty_states() {
    let es = entries();
    let img = render(&view(None, 3));
    assert!(count(&img, row(0), carbon::ORANGE) > 8, "Decoding...");
    assert_eq!(
        img.get((PANEL.x1 - 2) as usize, (row(3).y0 + 1) as usize),
        carbon::SURFACE,
        "no selection bar"
    );
    let img = render(&view(Some(page(&es[..0], 0)), 0));
    assert!(count(&img, row(0), look::TEXT_DIM) > 8, "No frames decoded");
    assert_eq!(count(&img, row(0), Code::WHITE), 0, "no bar");
}

/// With the job refusing the rate (`Idle::Rate`) the page never comes and the rows read "Timebase
/// too slow" (orange, not the "Decoding..." text), through `event_list::view` as
/// `screen::list_view` builds it.
#[test]
fn slow_timebase_says_why() {
    let mut u = crate::menu::UserSettings::default();
    u.set_decode(decode::menu::DecodeItem::Decode.put(decode::menu::DEFAULT, 1));
    u.set_decode_list(true);
    let v = |idle| {
        crate::event_list::view(&u, true, Cursor { sel: 0 }, None, idle, 500).expect("table shown")
    };
    let (waiting, slow) = (render(&v(None)), render(&v(Some(decode::job::Idle::Rate))));
    assert!(count(&slow, row(0), carbon::ORANGE) > 8, "reason text");
    let r = row(0);
    let wide = |img: &crate::Image| {
        (0..320usize)
            .filter(|&x| (r.y0..=r.y1).any(|y| img.get(x, y as usize) == carbon::ORANGE))
            .count()
    };
    assert!(wide(&slow) > wide(&waiting), "Timebase too slow is wider than Decoding...");
}

/// Different times give different pixels in the Time column (the trigger at sample 500: entry 0 at
/// -450 us, entry 11 at +640 us); the Data column follows the Format (Hex "41" vs Dec "65").
#[test]
fn time_and_format_columns_change_the_pixels() {
    let es = entries();
    let a = render(&view(Some(page(&es, 12)), 0));
    let mut v = view(Some(page(&es, 12)), 0);
    v.options = DecodeItem::Format.put(v.options, 2);
    let b = render(&v);
    let differs = |x: &crate::Image, y: &crate::Image| {
        (PANEL.y0..=PANEL.y1).any(|yy| {
            (PANEL.x0..=PANEL.x1)
                .any(|xx| x.get(xx as usize, yy as usize) != y.get(xx as usize, yy as usize))
        })
    };
    assert!(differs(&a, &b), "Dec differs from Hex");
    // the Time column (X_TIME = PANEL.x0 + 40, 72 px): trigger sample and rate change only it
    let time = Area { x0: PANEL.x0 + 40, x1: PANEL.x0 + 40 + 71, ..PANEL };
    let rest = |x: &crate::Image, y: &crate::Image| {
        (PANEL.y0..=PANEL.y1).any(|yy| {
            (PANEL.x0..=PANEL.x1)
                .filter(|xx| !(time.x0..=time.x1).contains(xx))
                .any(|xx| x.get(xx as usize, yy as usize) != y.get(xx as usize, yy as usize))
        })
    };
    let mut early = view(Some(page(&es, 12)), 0);
    early.trig_sample = 0;
    let mut fast = view(Some(page(&es, 12)), 0);
    fast.rate_milli_sps *= 2;
    for (what, v) in [("trigger sample", early), ("rate", fast)] {
        let c = render(&v);
        let in_time = (time.y0..=time.y1).any(|yy| {
            (time.x0..=time.x1)
                .any(|xx| a.get(xx as usize, yy as usize) != c.get(xx as usize, yy as usize))
        });
        assert!(in_time, "{what} changes the Time column");
        assert!(!rest(&a, &c), "{what} changes nothing outside the Time column");
    }
}

fn press(m: &mut Menu, keys: &[Key]) -> Event {
    static T: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let mut ev = Event::Ignored;
    for k in keys {
        ev = m.key(*k, T.fetch_add(10_000, core::sync::atomic::Ordering::Relaxed));
    }
    ev
}

/// Decode page 2 List On: the arrows are table keys (Up / Down row, Left / Right page, Left+Right
/// jump), also with the menu closed; with List off they are not.
#[test]
fn arrows_move_the_table_with_list_on() {
    let mut m = Menu::new();
    // Measure, F4 (next page), F1 Decode: F1 UART on, page 2 (F4 = Next), F2 = List
    press(&mut m, &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4]);
    assert!(!m.user.decode_list());
    assert_ne!(press(&mut m, &[Key::Down]), Event::Do(Act::ListDown), "List off: not a table key");
    press(&mut m, &[Key::F2]);
    assert!(m.user.decode_list());
    assert_eq!(press(&mut m, &[Key::Down]), Event::Do(Act::ListDown));
    assert_eq!(press(&mut m, &[Key::Up]), Event::Do(Act::ListUp));
    assert_eq!(press(&mut m, &[Key::Left]), Event::Do(Act::ListPageUp));
    assert_eq!(press(&mut m, &[Key::Right]), Event::Do(Act::ListPageDown));
    assert_eq!(press(&mut m, &[Key::LeftRight]), Event::Do(Act::ListJump));
    // menu closed: still the table's
    press(&mut m, &[Key::Return, Key::Return]);
    assert!(!m.is_open());
    assert_eq!(press(&mut m, &[Key::Down]), Event::Do(Act::ListDown));
    // the cursor itself is the owner's (fw list_act): the menu keeps what it is given
    m.menu.set_inputs(m.menu.inputs().with_list_cursor(Cursor { sel: 300 }));
    assert_eq!(m.menu.list_cursor().sel, 300);
    assert_eq!(m.menu.list_cursor().page() as usize, 300 / scope_core::decode::list::MAX_ENTRIES);
}

/// Opens Decode page 2 with the decode on and List as `list` says.
fn decode_menu(list: bool) -> Menu {
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4]);
    if list {
        press(&mut m, &[Key::F2]);
    }
    assert!(m.is_open() && m.user.decode().on && m.user.decode_list() == list);
    m
}

/// Return with no menu open is the list's next-error key.
#[test]
fn return_with_no_menu_open_asks_for_the_next_error() {
    let mut m = decode_menu(true);
    m.menu.close();
    assert_eq!(press(&mut m, &[Key::Return]), Event::Do(Act::ListNextFault));
    assert!(!m.is_open());
}

/// With the Decode menu open Return goes back level by level until it is closed, and the selection
/// stays.
#[test]
fn return_with_the_decode_menu_open_closes_it() {
    let mut m = decode_menu(true);
    m.menu.set_inputs(m.menu.inputs().with_list_cursor(Cursor { sel: 7 }));
    for open in [true, false] {
        assert_eq!(press(&mut m, &[Key::Return]), Event::Redraw);
        assert_eq!((m.is_open(), m.menu.list_cursor().sel), (open, 7));
    }
}

/// Without the list Return is no list key: ignored with no menu open (List off, decode off, an
/// overlay screen), and it closes a menu.
#[test]
fn return_outside_the_event_list_is_no_list_key() {
    let mut m = decode_menu(false);
    m.menu.close();
    assert_eq!(press(&mut m, &[Key::Return]), Event::Ignored, "List off");
    let mut m = decode_menu(true);
    m.menu.close();
    assert_eq!(m.overlay_key(Key::Return, 1_000_000, true), Event::Ignored, "GEN screen");
    m.user.set_decode(DecodeItem::Decode.put(m.user.decode(), 0));
    assert_eq!(press(&mut m, &[Key::Return]), Event::Ignored, "decode off");
    assert_eq!(press(&mut m, &[Key::Trigger, Key::Return]), Event::Redraw, "a menu closes");
    assert!(!m.is_open());
}

/// The title counts the errors of the record: grey at 0, else red. The largest count stands clear
/// of the title and of the longest position text. With DECODE_PPM_DIR set the pictures go there.
#[test]
fn title_shows_the_error_count() {
    let title = Area { y0: PANEL.y0 + 2, y1: PANEL.y0 + 1 + CELL_H, ..row(0) };
    let columns = |img: &crate::Image, c: Code| {
        let mut x = (title.x0..=title.x1)
            .filter(|&x| (title.y0..=title.y1).any(|y| img.get(x as usize, y as usize) == c));
        x.next().map(|first| (first, x.next_back().unwrap_or(first)))
    };
    let mut clean = entries();
    clean.iter_mut().for_each(|e| e.fault = Fault::None);
    let mut faulty = clean.clone();
    for (n, fault) in [(2, Fault::Framing), (5, Fault::Parity), (10, Fault::Framing)] {
        faulty[n].fault = fault;
    }
    let shots = [
        ("list_no_error", page(&clean, 12), 0),
        ("list_3_errors", page(&faulty, 12), 2),
        (
            "list_longest_title",
            Page { first: 16_383 - 11, faults: u16::MAX, ..page(&faulty, u16::MAX) },
            16_383,
        ),
    ];
    let imgs = shots.map(|(name, p, sel)| {
        let img = render(&view(Some(p), sel));
        if let Ok(dir) = std::env::var("DECODE_PPM_DIR") {
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        }
        img
    });
    assert_eq!(columns(&imgs[0], carbon::RED), None, "no error: no red");
    for img in &imgs {
        assert_eq!(count(img, PANEL, carbon::SURFACE_HI), 0, "no text in the dark panel tone");
    }
    for img in &imgs[1..] {
        let label = columns(img, Code::WHITE).expect("the title");
        let errors = columns(img, carbon::RED).expect("the error count");
        let position = columns(img, look::TEXT_DIM).expect("the position");
        assert!(label.1 + 4 < errors.0 && errors.1 + 4 < position.0, "{label:?} {errors:?}");
        assert!(position.1 < PANEL.x1, "{position:?}");
    }
}

/// The table needs a held record (manual v3-additions "Only STOP"): Decode List On with a done
/// page, the scope screen in RUN draws no table (the panel rows equal those of List Off: the bus
/// row only), held (the STOP marker) draws it; the redraw key follows (screen::Drawn::decode): RUN
/// <-> STOP dirties every band of the panel. The cursor is the menu's and stays unchanged (the next
/// held record shows the same selection).
#[test]
fn table_only_over_a_held_record() {
    use crate::screen::{self, Decoded, Overlay, Screen};
    let mut on = Menu::new();
    press(
        &mut on,
        &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2, Key::Return, Key::Return],
    );
    assert!(on.user.decode_list() && !on.is_open());
    on.menu.set_inputs(on.menu.inputs().with_list_cursor(Cursor { sel: 3 }));
    let mut off = Menu::new();
    press(&mut off, &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::Return, Key::Return]);
    assert!(!off.user.decode_list() && off.user.decode().on && !off.is_open());
    let es = entries();
    let fx = crate::fixture::Fixture::default();
    let decode = Decoded { page: Some(page(&es, 12)), ..Decoded::NONE };
    let v_on =
        Screen { decode, ..fx.screen(screen::Page::Scope, &on.menu, &on.user, Overlay::None) };
    let v_off =
        Screen { decode, ..fx.screen(screen::Page::Scope, &off.menu, &off.user, Overlay::None) };
    let shot = |v: &Screen<'_>, held: bool| crate::tests::image(|b| screen::draw(b, v, held));
    let panel_px = |img: &crate::Image| {
        (PANEL.y0..=PANEL.y1)
            .flat_map(|y| (0..crate::WIDTH).map(move |x| (x, y as usize)))
            .map(|(x, y)| img.get(x, y))
            .collect::<std::vec::Vec<_>>()
    };
    let inner = Area { x0: PANEL.x0 + 1, x1: PANEL.x1 - 1, y0: PANEL.y0 + 1, y1: ROW0_TOP - 2 };
    // RUN: the panel rows as with List Off, no panel fill
    let (run_on, run_off) = (shot(&v_on, false), shot(&v_off, false));
    assert!(panel_px(&run_on) == panel_px(&run_off), "RUN draws no event list table");
    // held: the opaque panel with the title over the plot
    let (held_on, held_off) = (shot(&v_on, true), shot(&v_off, true));
    assert!(panel_px(&held_on) != panel_px(&held_off), "held draws the table");
    assert!(
        count(&held_on, inner, carbon::SURFACE) > count(&run_on, inner, carbon::SURFACE) + 1000,
        "the panel fill is drawn when held"
    );
    // not running (no acquisition setup): no held record, no table
    let idle = Screen { running: false, ..v_on.clone() };
    assert!(
        panel_px(&shot(&idle, true)) == panel_px(&shot(&Screen { running: false, ..v_off }, true))
    );
    // the redraw: RUN <-> STOP repaints the panel bands with List On (the table appears / goes)
    let panel = crate::band_mask(PANEL.y0, PANEL.y1);
    let (run, held) = (screen::Drawn::of(&v_on, false), screen::Drawn::of(&v_on, true));
    assert_eq!(screen::dirty(&run, &held) & panel, panel, "RUN -> STOP: the table drawn");
    assert_eq!(screen::dirty(&held, &run) & panel, panel, "STOP -> RUN: the table taken away");
    // the cursor the menu holds (sel 3) is the white bar of the held table, row 0 is not
    let edge = |r: usize| held_on.get((PANEL.x1 - 2) as usize, (row(r).y0 + 1) as usize);
    assert_eq!(
        (edge(3), edge(0)),
        (Code::WHITE, carbon::SURFACE),
        "the selection bar sits on row 3"
    );
}

/// The list cursor is not part of `Menu::drawn_change`: the table's redraw key
/// (screen::decode_len_key) holds the selection, so a cursor move dirties the panel bands with the
/// table shown, and no band with List Off or in RUN.
#[test]
fn list_cursor_move_redraws_only_a_shown_table() {
    use crate::screen::{self, Decoded, Overlay, Screen};
    let mut on = Menu::new();
    press(
        &mut on,
        &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2, Key::Return, Key::Return],
    );
    let mut other = Menu::new();
    press(
        &mut other,
        &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2, Key::Return, Key::Return],
    );
    other.menu.set_inputs(other.menu.inputs().with_list_cursor(Cursor { sel: 3 }));
    let moved = &other.menu;
    assert_eq!(moved.drawn_change(&on.menu), crate::menu::MenuChange::Same);
    let es = entries();
    let fx = crate::fixture::Fixture::default();
    let decode = Decoded { page: Some(page(&es, 12)), ..Decoded::NONE };
    let v0 = Screen { decode, ..fx.screen(screen::Page::Scope, &on.menu, &on.user, Overlay::None) };
    let v1 = Screen { menu: moved, ..v0.clone() };
    let panel = crate::band_mask(PANEL.y0, PANEL.y1);
    let (held0, held1) = (screen::Drawn::of(&v0, true), screen::Drawn::of(&v1, true));
    assert_eq!(screen::dirty(&held0, &held1) & panel, panel, "STOP: the selection row moves");
    let (run0, run1) = (screen::Drawn::of(&v0, false), screen::Drawn::of(&v1, false));
    assert_eq!(screen::dirty(&run0, &run1), 0, "RUN: no table, nothing to redraw");
}

/// The title counts screens of `ROWS` entries, not job pages of 64: eight screens in a row do not
/// share a page number. The longest title leaves the "Event list" label alone.
#[test]
fn title_pages_count_screens_of_rows_entries() {
    use crate::event_list::position_text;
    let t = |sel, total| std::string::String::from(position_text(sel, total).as_str());
    assert_eq!(t(0, 0), "0/0  Page 1/1");
    assert_eq!(t(0, 12), "1/12  Page 1/2");
    assert_eq!(t(7, 12), "8/12  Page 1/2");
    assert_eq!(t(8, 12), "9/12  Page 2/2");
    assert_eq!(t(100, 873), "101/873  Page 13/110");
    // entries past the reachable job pages are counted, not listed
    let longest = t(16383, u16::MAX);
    assert_eq!(longest, "16384/65535  Page 2048/2048");
    let label_end = PANEL.x0 + 4 + crate::draw::text_width("Event list");
    assert!(
        PANEL.x1 - 3 - crate::draw::text_width(&longest) > label_end + 6,
        "title overlaps the label"
    );
}

/// The cursor on entry 499 of a 500-entry record, then a finished list of 50 entries (the job's
/// page 7 of the new record: first 448, no entries, total 50): the cursor comes back to the last
/// entry (49) and its screen draws rows; a list of 0 entries puts it on 0; a cursor inside the list
/// stays.
#[test]
fn cursor_past_a_smaller_list_returns_to_its_last_entry() {
    let es: std::vec::Vec<Entry> =
        (0..50u32).map(|i| Entry::uart(100 * i + 50, 100 * i + 90, 0x41, Fault::None)).collect();
    let past_end = Page { first: 448, ..page(&es[..0], 50) };
    let cursor = Cursor { sel: 499 };
    let shown = |c: Cursor, p: Page<'_>| render(&view(Some(p), c.sel));
    let before = shown(cursor, past_end);
    assert_eq!(count(&before, row(0), Code::WHITE), 0, "the old cursor draws no row");
    let back = cursor.within(past_end.total);
    assert_eq!(back, Cursor { sel: 49 });
    let after = shown(back, page(&es, 50));
    assert!(count(&after, row(0), Code::WHITE) > 8, "entry 48 of the screen from 48");
    assert_eq!(
        after.get((PANEL.x1 - 2) as usize, (row(1).y0 + 1) as usize),
        Code::WHITE,
        "selection bar on entry 49"
    );
    assert_eq!(Cursor { sel: 499 }.within(0), Cursor { sel: 0 });
    assert_eq!(Cursor { sel: 30 }.within(50), Cursor { sel: 30 });
    assert_eq!(Cursor { sel: 50 }.within(50), Cursor { sel: 49 });
    assert_eq!(Cursor { sel: u16::MAX }.within(u16::MAX), Cursor { sel: 256 * 64 - 1 });
}

/// The texts the first list row and the bus row can hold.
const SAYS: [&str; 8] = [
    "Decoding...",
    "No frames decoded",
    "No frames",
    "No signal",
    "Sample mode only",
    "Input channel off",
    "Timebase too slow",
    "No acquisition",
];

/// The text of `SAYS` that stands in `a` in the colours `ink` ("" = no pixel of them).
fn said(img: &crate::Image, a: Area, ink: &[Code]) -> &'static str {
    let shape = |img: &crate::Image, ink: &[Code]| {
        let on = |x: i32, y: i32| ink.contains(&img.get(x as usize, y as usize));
        let mut cells: std::vec::Vec<(i32, i32)> = (a.x0..=a.x1)
            .flat_map(|x| (a.y0..=a.y1).map(move |y| (x, y)))
            .filter(|&(x, y)| on(x, y))
            .collect();
        let (x0, y0) = cells.iter().fold((999, 999), |m, c| (m.0.min(c.0), m.1.min(c.1)));
        cells.iter_mut().for_each(|c| *c = (c.0 - x0, c.1 - y0));
        cells
    };
    let shown = shape(img, ink);
    if shown.is_empty() {
        return "";
    }
    let alone = |t: &str| {
        let img = crate::tests::image(|b| {
            b.clear(Code::KEY);
            crate::draw::text(b, t, a.x0 + 2, a.y0 + 9, carbon::ORANGE);
        });
        shape(&img, &[carbon::ORANGE])
    };
    SAYS.into_iter().find(|t| alone(t) == shown).expect("a text of SAYS")
}

/// What the first list row and the bus row say on the drawn screen of the job `j`. `file`: the name
/// of its picture in the directory `DECODE_PPM_DIR`.
fn screen_says(
    j: &decode::job::DecodeJob,
    options: decode::menu::DecodeOptions,
    list: bool,
    shown: scope_core::setup::Setup,
    held: bool,
    file: Option<&str>,
) -> (&'static str, &'static str) {
    use crate::screen::{Decoded, Overlay, Page, Screen};
    let mut user = crate::menu::UserSettings::default();
    user.set_decode(options);
    user.set_decode_list(list);
    let menu = crate::menu::Menu::new();
    let fx = crate::fixture::Fixture { shown, ..Default::default() };
    let (entries, per_px_q8, part) = j.entries();
    let (stamp, idle, page) = (j.stamp(), j.idle(), j.page());
    let decode = Decoded { entries, per_px_q8, part, stamp, idle, page };
    let v = Screen { decode, ..fx.screen(Page::Scope, &menu, &user, Overlay::None) };
    let img = crate::tests::image(|b| crate::screen::draw(b, &v, held));
    if let (Some(file), Ok(dir)) = (file, std::env::var("DECODE_PPM_DIR")) {
        crate::tests::write_ppm(&img, &std::format!("{dir}/{file}.ppm"));
    }
    let bus_row = Area {
        x0: crate::cursor::COL_MIN,
        x1: crate::cursor::COL_MAX,
        y0: crate::decode_view::ROW_TOP,
        y1: crate::decode_view::ROW_BOTTOM,
    };
    let list = list && held;
    let list = if list { said(&img, row(0), &[carbon::ORANGE, look::TEXT_DIM]) } else { "" };
    (list, said(&img, bus_row, &[carbon::ORANGE]))
}

/// A decode that lists nothing says why, in the event list and on the bus row: an owner must not
/// wait for a decode that has ended, nor take an unconnected probe for a wrong baud rate. In RUN
/// the reason stands still over the records, and a pause between two bursts shows none.
#[test]
fn a_decode_without_frames_says_why() {
    use scope_core::decode::job::{DecodeJob, want};
    use scope_core::record_view::RecordView;
    use scope_core::setup::{AcqMode, Setup};
    use std::vec::Vec;

    let setup = Setup { tb: scope_core::timebase::Tb::Us200, ..Setup::default() };
    let rate = setup.acq().derive().rate_milli_sps() / 1000;
    let samples = u64::from(setup.depth.samples());
    let flat: Vec<u16> = std::vec![10; samples as usize];
    // DMX512 slots (start bit, 8 data bits, 2 stop bits of 4 us) with no break before them
    let slots: Vec<u16> = (0..samples)
        .map(|i| match i * 250_000 / rate % 11 {
            0 | 2 | 5 | 6 => -50i16 as u16,
            _ => 50,
        })
        .collect();
    let mut frame = slots.clone();
    frame[1000..1000 + (rate / 5000) as usize].fill(-50i16 as u16); // a break of 200 us
    let on = |protocol: u8| DecodeItem::Decode.put(decode::menu::DEFAULT, protocol);
    let (uart, dmx) = (on(1), on(6));
    assert_eq!(dmx.protocol, decode::menu::Protocol::Dmx);

    let peak = Setup { mode: AcqMode::Peak, ..setup };
    let mut off = setup;
    (off.ch[0].on, off.ch[1].on) = (false, true);
    let decoding = "Decoding...";
    // (case, options, setup, record, (list, row) while a read is awaited, (list, row) at the end)
    let cases = [
        ("flat", uart, setup, &flat, (decoding, ""), ("No signal", "No signal")),
        ("dmx_no_break", dmx, setup, &slots, (decoding, ""), ("No frames decoded", "No frames")),
        ("dmx_frame", dmx, setup, &frame, (decoding, ""), ("", "")),
        ("peak", uart, peak, &flat, ("Sample mode only", "Sample mode only"), {
            ("Sample mode only", "Sample mode only")
        }),
        ("input_off", uart, off, &flat, ("Input channel off", "Input channel off"), {
            ("Input channel off", "Input channel off")
        }),
    ];
    let mut wrong = Vec::new();
    let mut expect = |case: &str, is: (&'static str, &'static str), want: (&str, &str)| {
        if is != want {
            wrong.push(std::format!("{case}: list, row {is:?}, not {want:?}"));
        }
    };
    for (case, options, setup, rec, awaited, end) in cases {
        for list in [true, false] {
            let mut j = DecodeJob::new();
            let key = want(options, false, Some(&setup), &RecordView::STOPPED, |_| true);
            j.note_idle(key.err(), 0);
            let key = key.ok().map(|k| if list { k.listing(setup.depth) } else { k });
            let only = |(l, r)| if list { (l, r) } else { ("", r) };
            while let Some(t) = j.run_take(key, 0, false) {
                expect(case, screen_says(&j, options, list, setup, true, None), only(awaited));
                j.run_begin(t, 0);
                expect(case, screen_says(&j, options, list, setup, true, None), only(awaited));
                j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                j.run_end(0, 0);
            }
            let file = std::format!("{case}_{}", if list { "list" } else { "row" });
            expect(case, screen_says(&j, options, list, setup, true, Some(&file)), only(end));
        }
    }

    // RUN: (record, the row while it is awaited and read, the row after it)
    let live = [
        (&flat, "", "No signal"),
        (&flat, "No signal", "No signal"),
        (&slots, "No signal", ""),
        (&slots, "", ""),
        (&flat, "", ""),
        (&flat, "", ""),
    ];
    let mut j = DecodeJob::new();
    for (n, (rec, before, after)) in live.into_iter().enumerate() {
        let view = RecordView { gen: n as u32, ..RecordView::STOPPED };
        let key = want(dmx, false, Some(&setup), &view, |_| false).expect("a live key");
        let t = j.run_take(Some(key), 1000 * n as u32, false).expect("a read");
        let case = std::format!("RUN, record {n}");
        expect(&case, screen_says(&j, dmx, true, setup, false, None), ("", before));
        j.run_begin(t, 0);
        expect(&case, screen_says(&j, dmx, true, setup, false, None), ("", before));
        j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
        j.run_end(0, 0);
        expect(&case, screen_says(&j, dmx, true, setup, false, None), ("", after));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
