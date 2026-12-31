//! Host tests of the decode menu and the bus row (decode_view.rs). Rendered through `tests::image`
//! (the band sweep the firmware uses); the PNGs for a look go through `write_ppm` when
//! DECODE_PPM_DIR is set.
extern crate std;
use crate::cursor::{COL_MAX, COL_MIN};
use crate::decode_view::*;
use crate::draw::Area;
use crate::menu::{Event, Key};
use crate::menu_harness::Menu; // the menu + its choices (the fw: Menu + App::settings)
use crate::palette::look;
use crate::{Code, carbon};
use scope_core::decode::job::Idle;
use scope_core::decode::uart::{Entry, Fault};
use scope_core::decode::{self, menu::DecodeItem};

/// 1 sample per column from sample 0 (column = COL_MIN + sample).
const PX1: u32 = 256;
const ROW: Area = Area { x0: 0, x1: 319, y0: ROW_TOP, y1: ROW_BOTTOM };

fn entry(start: u32, end: u32, byte: u8, fault: Fault) -> Entry {
    Entry::uart(start, end, byte, fault)
}

/// Press keys with 1 s between them (no menu-time close, no confirm bounce).
fn press(m: &mut Menu, keys: &[Key]) -> Event {
    static T: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let mut ev = Event::Ignored;
    for k in keys {
        ev = m.key(*k, T.fetch_add(1000, core::sync::atomic::Ordering::Relaxed));
    }
    ev
}

/// Measure > Decode (key F4) with UART on, input CH1, 9600 8N1, `fmt` Format presses, menu closed
/// again.
fn decoded(fmt: u8) -> Menu {
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1, Key::F1]);
    // Format is the first slot of page 2 (F4 = Next)
    press(&mut m, &[Key::F4]);
    for _ in 0..fmt {
        press(&mut m, &[Key::F1]);
    }
    press(&mut m, &[Key::Return, Key::Return]);
    assert!(!m.is_open());
    m
}

fn render(m: &Menu, entries: &[Entry], per_px_q8: u32) -> std::boxed::Box<crate::Image> {
    render_idle(m, entries, None, per_px_q8)
}

fn render_idle(
    m: &Menu,
    entries: &[Entry],
    idle: Option<Idle>,
    per_px_q8: u32,
) -> std::boxed::Box<crate::Image> {
    let img = crate::tests::image(|b| {
        b.clear(Code::KEY);
        draw(b, &view(&m.menu, &m.user, entries, idle, per_px_q8, None));
    });
    if let Ok(dir) = std::env::var("DECODE_PPM_DIR") {
        let n = std::format!("{dir}/decode_{}_{}.ppm", m.decode().format as u8, entries.len());
        crate::tests::write_ppm(&img, &n);
    }
    img
}

fn count(img: &crate::Image, a: Area, c: Code) -> usize {
    (a.y0..=a.y1)
        .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
        .filter(|&(x, y)| img.get(x as usize, y as usize) == c)
        .count()
}

fn pixels(img: &crate::Image, a: Area) -> std::vec::Vec<u8> {
    (a.y0..=a.y1)
        .flat_map(|y| (a.x0..=a.x1).map(move |x| (x, y)))
        .map(|(x, y)| img.get(x as usize, y as usize).0)
        .collect()
}

#[test]
fn menu_path_has_the_clause_items() {
    let mut m = Menu::new();
    assert_eq!(decode::menu::DEFAULT, m.decode());
    // F4 on Measure = Decode; its four slots: Decode Off/UART/I2C/..., Input CH1/CH2, Setup >,
    // Format Hex/ASCII/Dec
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    // Off shows the Decode and Format items only; F1 turns UART on and the full menu follows
    assert_eq!(m.current().unwrap().0.pages[0][2], crate::menu::Item::Empty);
    assert_eq!(press(&mut m, &[Key::F1]), Event::Redraw);
    assert!(m.decode().on);
    let (def, _) = m.current().unwrap();
    assert_eq!(def.name, "Decode");
    let mut seen: std::vec::Vec<(&str, std::vec::Vec<&str>)> = std::vec::Vec::new();
    for item in def.pages[0].iter() {
        match item {
            crate::menu::Item::Field { title, options, .. } => {
                seen.push((*title, options.iter().collect()));
            }
            crate::menu::Item::Sub { title, .. } => seen.push((*title, std::vec![])),
            crate::menu::Item::Next => {}
            _ => panic!("{item:?}"),
        }
    }
    // page 2 (F4 = Next): Format, then the event list items
    match def.pages[1][0] {
        crate::menu::Item::Field { title, options, .. } => {
            seen.push((title, options.iter().collect()));
        }
        ref item => panic!("{item:?}"),
    }
    assert_eq!(
        seen,
        std::vec![
            (
                "Decode",
                std::vec![
                    "Off", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "1-Wire", "NEC", "Modbus",
                    "WS2812", "DALI"
                ]
            ),
            ("Input", std::vec!["CH1", "CH2"]),
            ("Setup", std::vec![]),
            ("Format", std::vec!["Hex", "ASCII", "Dec"])
        ]
    );
    // each Decode item changes only its own field, and Setup (key F3) opens Baud / Bits / Parity
    press(&mut m, &[Key::F2]);
    assert!(m.decode().input_ch2);
    press(&mut m, &[Key::F4, Key::F1, Key::F1, Key::F4]);
    assert_eq!(m.decode().format, decode::menu::Format::Dec);
    press(&mut m, &[Key::F3]);
    let (setup, _) = m.current().unwrap();
    assert_eq!(setup.name, "UART setup");
    // Baud list: 9600 -> 19200 -> ... -> 2000000 (16 entries) wraps to 1200 after 16 presses in all
    let mut bauds = std::vec![decode::menu::baud(m.decode())];
    for _ in 0..16 {
        press(&mut m, &[Key::F1]);
        bauds.push(decode::menu::baud(m.decode()));
    }
    assert_eq!(
        bauds,
        std::vec![
            9600, 19200, 38400, 57600, 115200, 230400, 250000, 460800, 500000, 921600, 1000000,
            1500000, 2000000, 1200, 2400, 4800, 9600
        ]
    );
    press(&mut m, &[Key::F2]);
    assert_eq!(DecodeItem::Bits.get(m.decode()), 1, "7 bits");
    press(&mut m, &[Key::F3]);
    assert_eq!(DecodeItem::Parity.get(m.decode()), 1, "Even");
    press(&mut m, &[Key::F3, Key::F3]);
    assert_eq!(DecodeItem::Parity.get(m.decode()), 0, "None again after Odd");
    // Return goes back up one level at a time; the other fields kept their values
    press(&mut m, &[Key::Return]);
    assert_eq!(m.current().unwrap().0.name, "Decode");
    assert!(m.decode().on && m.decode().input_ch2);
    assert_eq!(m.decode().format, decode::menu::Format::Dec);
}

#[test]
fn decode_off_draws_nothing_and_on_draws_the_label_for_the_chosen_setup() {
    let m = Menu::new();
    assert_eq!(
        count(&render(&m, &[entry(100, 130, 0x41, Fault::None)], PX1), ROW, Code::KEY),
        320 * 14,
        "Off: nothing"
    );
    let m = decoded(0);
    assert!(m.decode().on);
    let img = render(&m, &[], PX1);
    // the label "UART 9600 8N1" = 13 chars x 6 px at the row's left end, nothing elsewhere in the
    // row
    assert_eq!(decode_menu_label(&m), "UART 9600 8N1");
    let label = Area { x0: COL_MIN, x1: COL_MIN + 13 * 6, y0: ROW_TOP, y1: ROW_BOTTOM };
    assert!(count(&img, label, Code::WHITE) > 50);
    assert_eq!(count(&img, Area { x0: label.x1 + 1, ..ROW }, Code::WHITE), 0);
    assert_eq!(count(&img, Area { x1: COL_MIN - 1, ..ROW }, Code::WHITE), 0);
    for y in [ROW_TOP - 1, ROW_BOTTOM + 1] {
        assert_eq!(count(&img, Area { y0: y, y1: y, ..ROW }, Code::KEY), 320, "row {y} untouched");
    }
    // another setup = another label text (7E1 at 115200: two chars longer, more ink)
    let mut m2 = decoded(0);
    press(
        &mut m2,
        &[
            Key::Measure,
            Key::F4,
            Key::F1,
            Key::F3,
            Key::F1,
            Key::F1,
            Key::F1,
            Key::F1,
            Key::F2,
            Key::F3,
            Key::Return,
            Key::Return,
            Key::Return,
        ],
    );
    assert_eq!(
        (
            decode::menu::baud(m2.decode()),
            DecodeItem::Bits.get(m2.decode()),
            DecodeItem::Parity.get(m2.decode())
        ),
        (115200, 1, 1)
    );
    assert_eq!(decode_menu_label(&m2), "UART 115200 7E1");
    let img2 = render(&m2, &[], PX1);
    assert!(
        count(&img2, Area { x1: COL_MIN + 15 * 6, ..label }, Code::WHITE)
            > count(&img, label, Code::WHITE)
    );
}

/// One box per byte over its span (outline MAGENTA, errors RED), the byte's text inside per format;
/// one render per format.
#[test]
fn render_per_format_boxes_text_and_errors() {
    let es = [
        entry(100, 130, 0x41, Fault::None),
        entry(140, 170, 0x0A, Fault::None),
        entry(180, 210, 0x42, Fault::Framing),
        entry(220, 250, 0x43, Fault::Parity),
    ];
    let inside = |e: &Entry| Area {
        x0: COL_MIN + e.start as i32 + 3,
        x1: COL_MIN + e.end() as i32 - 3,
        y0: ROW_TOP + 2,
        y1: ROW_BOTTOM - 2,
    };
    let mut texts = std::vec::Vec::new();
    for fmt in 0..3u8 {
        let m = decoded(fmt);
        assert_eq!(DecodeItem::Format.get(m.decode()), fmt);
        let img = render(&m, &es, PX1);
        for (e, good) in es.iter().zip([true, true, false, false]) {
            let (x0, x1) = (COL_MIN + e.start as i32, COL_MIN + e.end() as i32);
            let want = if good { carbon::MAGENTA } else { carbon::RED };
            let at = |x: i32, dy: i32| img.get(x as usize, (ROW_TOP + dy) as usize);
            assert_eq!(at((x0 + x1) / 2, 0), want, "fmt {fmt}: top line of the box at {x0}");
            assert_eq!(at((x0 + x1) / 2, 13), want, "bottom line");
            assert_eq!(at(x0, 6), want, "left side");
            assert_eq!(at(x1, 6), want, "right side");
            assert_eq!(at(x0, 0), Code::KEY, "chamfered corner");
            assert_eq!(at(x0 + 1, 1), want, "chamfer step");
            assert_eq!(at(x1 + 3, 6), Code::KEY, "gap between boxes untouched");
        }
        // text: white inside the good boxes, red inside the error boxes, no white in an error box
        assert!(count(&img, inside(&es[0]), Code::WHITE) > 8, "fmt {fmt}: text of 0x41");
        // 0x0A = "." in Ascii (fmt 1): one pixel in FACE_S; Hex "0A" / Dec "10" are two glyphs
        let ink = count(&img, inside(&es[1]), Code::WHITE);
        if fmt == 1 {
            assert_eq!(ink, 1, "fmt {fmt}: the dot of 0x0A");
        } else {
            assert!(ink > 8, "fmt {fmt}: text of 0x0A");
        }
        assert!(
            count(&img, inside(&es[2]), carbon::RED) > 8
                && count(&img, inside(&es[3]), carbon::RED) > 8,
            "fmt {fmt}: red text"
        );
        assert_eq!(
            count(&img, inside(&es[2]), Code::WHITE) + count(&img, inside(&es[3]), Code::WHITE),
            0,
            "fmt {fmt}: error box has no white"
        );
        texts.push((pixels(&img, inside(&es[0])), pixels(&img, inside(&es[1]))));
    }
    // Hex "41" / ASCII "A" / Dec "65" and Hex "0A" / ASCII "." / Dec "10": three different pictures
    // each
    for k in 0..2 {
        let p = |i: usize| if k == 0 { &texts[i].0 } else { &texts[i].1 };
        assert!(p(0) != p(1) && p(1) != p(2) && p(0) != p(2), "byte {k}: one picture per format");
    }
    // ASCII "A" is one glyph (fewer ink pixels than the two-digit Hex / Dec)
    let ink = |i: usize| texts[i].0.iter().filter(|&&c| c == Code::WHITE.0).count();
    assert!(ink(1) < ink(0) && ink(1) < ink(2), "ASCII A = one glyph, Hex / Dec = two");
}

#[test]
fn narrow_box_is_a_bar_without_text_and_the_window_clips() {
    let m = decoded(0);
    // a 1-sample span is widened to 3 columns, a solid bar, no text
    let img = render(&m, &[entry(150, 150, 0x41, Fault::None)], PX1);
    let bar = Area { x0: COL_MIN + 150, x1: COL_MIN + 152, y0: ROW_TOP, y1: ROW_BOTTOM };
    assert_eq!(count(&img, bar, carbon::MAGENTA), 3 * 14);
    assert_eq!(count(&img, Area { x0: COL_MIN + 140, x1: COL_MIN + 170, ..ROW }, Code::WHITE), 0);
    // 2 window samples per column (entry samples count from the window's first, scope-core
    // decode::job)
    let es = [entry(0, 300, 2, Fault::None), entry(8000, 8100, 3, Fault::None)];
    let img = render(&m, &es, 512);
    // the first starts at the window's first sample = the first plot column (behind the label
    // panel), ends at COL_MIN + 150
    assert_eq!(img.get(COL_MIN as usize + 100, ROW_TOP as usize), carbon::MAGENTA, "crossing box");
    assert_eq!(
        img.get(COL_MIN as usize + 150, ROW_TOP as usize + 6),
        carbon::MAGENTA,
        "its right side"
    );
    // after the window: no box (all magenta of the row lies within the first box)
    assert_eq!(count(&img, Area { x0: COL_MIN + 152, x1: 319, ..ROW }, carbon::MAGENTA), 0);
    assert_eq!(count(&img, Area { x0: 0, x1: COL_MIN - 1, ..ROW }, carbon::MAGENTA), 0);
    let img = render(&m, &[entry(280, 400, 4, Fault::None)], PX1);
    assert_eq!(
        img.get(COL_MAX as usize, ROW_TOP as usize),
        carbon::MAGENTA,
        "clipped at the last plot column"
    );
    assert_eq!(count(&img, Area { x0: COL_MAX + 1, x1: 319, ..ROW }, carbon::MAGENTA), 0);
}

/// The name of a 1-Wire ROM command needs a wider box than its byte: a narrow box shows the byte.
#[test]
fn a_box_too_narrow_for_the_name_of_a_rom_command_shows_its_byte() {
    use scope_core::decode::list::Kind;
    let m = decoded(0);
    let row = |e: Entry| pixels(&render(&m, &[e], PX1), ROW);
    let command = |end| Entry::new(Kind::RomCommand, 150, end, 0x33, Fault::None);
    let byte = |end| Entry::uart(150, end, 0x33, Fault::None);
    assert_eq!(row(command(174)), row(byte(174)));
    assert_ne!(row(command(210)), row(byte(210)));
}

/// A frame that goes on past the right edge is open there: outline rows up to the last plot column,
/// no side line and no chamfer; a frame that ends on that column is closed.
#[test]
fn a_box_past_the_window_has_an_open_right_end() {
    let m = decoded(0);
    let last = (COL_MAX - COL_MIN) as u32;
    let edge = |end| {
        let img = render(&m, &[entry(200, end, 4, Fault::None)], PX1);
        [0, 1, 6, 12, 13].map(|row| img.get(COL_MAX as usize, ROW_TOP as usize + row))
    };
    let (line, inside) = (carbon::MAGENTA, carbon::GROUND);
    assert_eq!(edge(last + 1), [line, inside, inside, inside, line], "open");
    assert_eq!(edge(last), [Code::KEY, Code::KEY, line, Code::KEY, Code::KEY], "closed");
}

/// The bus row is not drawn while any menu is open, and is back when the menu closes.
#[test]
fn not_drawn_while_a_menu_is_open() {
    let es = [entry(100, 140, 0x41, Fault::None)];
    let m = decoded(0);
    assert!(count(&render(&m, &es, PX1), ROW, carbon::MAGENTA) > 20);
    for k in [Key::Measure, Key::Trigger, Key::Hor, Key::Ch1, Key::Save] {
        let mut open = decoded(0);
        press(&mut open, &[k]);
        assert!(open.is_open(), "{k:?}");
        assert_eq!(
            count(&render(&open, &es, PX1), ROW, Code::KEY),
            320 * 14,
            "{k:?}: bus row absent with the menu open"
        );
        press(&mut open, &[Key::Return, Key::Return]);
        assert!(!open.is_open());
        assert!(
            count(&render(&open, &es, PX1), ROW, carbon::MAGENTA) > 20,
            "{k:?}: back after Return"
        );
    }
    // inside Decode itself (the menu where the user turns it on) the row is absent as well
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1, Key::F1]);
    assert_eq!(count(&render(&m, &es, PX1), ROW, Code::KEY), 320 * 14);
}

/// The bus row of a 64K record of which the samples `PART` are decoded, 218 per column.
fn render_part(idle: Option<Idle>) -> std::boxed::Box<crate::Image> {
    const PART: (u32, u32) = (30_720, 37_888);
    let m = decoded(0);
    crate::tests::image(|b| {
        b.clear(Code::KEY);
        draw(b, &view(&m.menu, &m.user, &[], idle, 218 * 256, Some(PART)));
    })
}

/// A user takes the empty row beside the decoded part for a bus without frames, if the row does not
/// show where the part begins and ends.
#[test]
fn brackets_enclose_the_decoded_part() {
    let img = render_part(None);
    let ink = |y: i32| -> std::vec::Vec<i32> {
        let end = label_right();
        (end..=319).filter(|&x| img.get(x as usize, y as usize) != Code::KEY).collect()
    };
    // 30720 / 218 = 140, 37888 / 218 = 173: the part has the columns 140 to 172, beside them two
    // are empty and three are the bracket
    let (a, b) = (COL_MIN + 135, COL_MIN + 177);
    for y in [ROW_TOP, ROW_BOTTOM] {
        assert_eq!(ink(y), [a, a + 1, a + 2, b - 2, b - 1, b], "row {y}");
    }
    assert_eq!(ink(185), [a, b], "nothing between the brackets");
    assert_eq!(img.get(a as usize, 185), look::DECODED_PART);
}

/// The reason text lies over the place of the brackets: with both the user reads neither.
#[test]
fn a_reason_text_leaves_no_brackets() {
    let img = render_part(Some(Idle::Rate));
    assert_eq!(count(&img, ROW, look::DECODED_PART), 0);
}

/// The first column right of the label panel of `decoded(0)`.
fn label_right() -> i32 {
    panel_end(decoded(0).decode(), None) + 1
}

/// With decode on and the job idle for PEAK / input off / no setup the row shows a reason text
/// (ORANGE) after the label; hold (`LoopHold`) and a job with a key (RUN too) show none; a menu
/// open hides it.
#[test]
fn idle_reason_text_after_the_label() {
    let m = decoded(0);
    let after = Area { x0: COL_MIN + 15 * 6, ..ROW };
    assert_eq!(count(&render(&m, &[], PX1), ROW, carbon::ORANGE), 0, "no verdict: no text");
    let peak = render_idle(&m, &[], Some(Idle::Peak), PX1);
    assert!(count(&peak, after, carbon::ORANGE) > 40, "PEAK: reason text drawn");
    assert_eq!(
        count(&peak, Area { x1: COL_MIN + 13 * 6, ..ROW }, carbon::ORANGE),
        0,
        "the label is not overdrawn"
    );
    assert_eq!(idle_text(Some(Idle::Peak)), Some("Sample mode only"));
    assert_eq!(idle_text(Some(Idle::Rate)), Some("Timebase too slow"));
    assert!(
        count(&render_idle(&m, &[], Some(Idle::Rate), PX1), after, carbon::ORANGE) > 40,
        "Rate: reason text drawn"
    );
    // each reason is its own text
    let (a, b, c, d) = (
        idle_text(Some(Idle::Peak)),
        idle_text(Some(Idle::InputOff)),
        idle_text(Some(Idle::NoSetup)),
        idle_text(Some(Idle::Rate)),
    );
    assert!(
        [a, b, c, d].iter().all(|t| t.is_some())
            && a != b
            && b != c
            && a != c
            && a != d
            && b != d
            && c != d
    );
    for w in [Idle::InputOff, Idle::NoSetup] {
        assert!(count(&render_idle(&m, &[], Some(w), PX1), after, carbon::ORANGE) > 40, "{w:?}");
    }
    // the text fits the row: right end inside the trace area
    for t in [a, b, c, d] {
        assert!(COL_MIN + 1 + 6 * (13 + 2 + t.unwrap().len() as i32) <= COL_MAX, "{t:?}");
    }
    for w in [Idle::LoopHold, Idle::Off] {
        assert_eq!(
            count(&render_idle(&m, &[], Some(w), PX1), ROW, carbon::ORANGE),
            0,
            "{w:?}: no text"
        );
    }
    // a menu open hides the row, the reason with it
    let mut open = decoded(0);
    press(&mut open, &[Key::Measure]);
    assert!(open.is_open());
    assert_eq!(count(&render_idle(&open, &[], Some(Idle::Peak), PX1), ROW, Code::KEY), 320 * 14);
}

/// Measure > Decode with protocol `p` chosen on the Decode item (F1 presses: UART = 1 ... LIN = 5),
/// menu left open.
fn menu_for(p: usize) -> Menu {
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    for _ in 0..p {
        press(&mut m, &[Key::F1]);
    }
    m
}

fn closed(mut m: Menu) -> Menu {
    press(&mut m, &[Key::Return, Key::Return]);
    assert!(!m.is_open());
    m
}

#[test]
fn per_protocol_menus_input_and_setup_items() {
    use crate::menu::Item;
    use scope_core::decode::menu::Protocol;
    let titles = |m: &Menu, i: usize| match m.current().unwrap().0.pages[0][i] {
        Item::Field { title, options, .. } => (title, options.iter().collect()),
        Item::Sub { title, .. } | Item::Action { title, .. } => (title, std::vec![]),
        Item::Empty => ("", std::vec![]),
        other => panic!("{other:?}"),
    };
    // the Decode item walks Off -> UART -> I2C -> SPI -> CAN -> LIN -> Off, the protocol field
    // follows
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    for (n, p) in Protocol::TRIGGER.into_iter().enumerate() {
        press(&mut m, &[Key::F1]);
        assert_eq!((m.decode().on, m.decode().protocol), (true, p), "press {}", n + 1);
        assert_eq!(m.current().unwrap().0.name, "Decode");
    }
    for p in &Protocol::ALL[Protocol::TRIGGER.len()..] {
        press(&mut m, &[Key::F1]);
        assert_eq!(m.decode().protocol, *p);
    }
    press(&mut m, &[Key::F1]);
    assert!(!m.decode().on);
    // Inputs: one lane = CH1 / CH2; I2C / SPI = lane order (swap bit)
    assert_eq!(titles(&menu_for(1), 1), ("Input", std::vec!["CH1", "CH2"]));
    let mut m = menu_for(2);
    assert_eq!(titles(&m, 1), ("Inputs", std::vec!["SCL1 SDA2", "SCL2 SDA1"]));
    press(&mut m, &[Key::F2]);
    assert!(m.decode().lanes_swapped && !m.decode().input_ch2);
    press(&mut m, &[Key::F2]);
    assert!(!m.decode().lanes_swapped);
    assert_eq!(titles(&menu_for(3), 1), ("Inputs", std::vec!["CLK1 DATA2", "CLK2 DATA1"]));
    assert_eq!(titles(&menu_for(4), 1).1, ["CH1", "CH2"]);
    assert_eq!(titles(&menu_for(5), 1).1, ["CH1", "CH2"]);
    // Setup per protocol
    let setup = |p: usize| {
        let mut m = menu_for(p);
        press(&mut m, &[Key::F3]);
        let name = m.current().unwrap().0.name;
        (name, (0..4).map(|i| titles(&m, i)).collect::<std::vec::Vec<_>>())
    };
    assert_eq!(setup(1).0, "UART setup");
    // I2C, DMX, 1-Wire, NEC and DALI have nothing to set up: an empty Setup slot, F3 does nothing
    for p in [2, 6, 7, 8, 11] {
        let mut m = menu_for(p);
        assert_eq!(titles(&m, 2), ("", std::vec![]), "protocol {p}: no Setup item");
        press(&mut m, &[Key::F3]);
        assert_eq!(m.current().unwrap().0.name, "Decode", "protocol {p}: F3 stays in the menu");
    }
    let spi = setup(3);
    assert_eq!(spi.0, "SPI setup");
    assert_eq!(spi.1[0], ("Clock edge", std::vec!["Rising", "Falling"]));
    assert_eq!(spi.1[1], ("Bit order", std::vec!["MSB", "LSB"]));
    let can = setup(4);
    assert_eq!((can.0, can.1[0].0), ("CAN setup", "Bit rate"));
    assert_eq!(can.1[0].1, ["10k", "20k", "50k", "100k", "125k", "250k", "500k", "1M"]);
    let lin = setup(5);
    assert_eq!((lin.0, lin.1[0].0, lin.1[0].1.len()), ("LIN setup", "Baud", 8));
    // the Setup items edit their own bits: SPI edge / order, CAN rate (default code 3 = 100k ->
    // 125k after one press)
    let mut m = menu_for(3);
    press(&mut m, &[Key::F3, Key::F1, Key::F2]);
    assert_eq!(
        (m.decode().spi_edge, m.decode().spi_order),
        (decode::menu::SpiEdge::Falling, decode::menu::SpiOrder::LsbFirst)
    );
    let mut m = menu_for(4);
    press(&mut m, &[Key::F3, Key::F1]);
    assert_eq!(decode::menu::can_bit_rate(m.decode()), 125_000);
    // the menu reopened after closing opens the protocol in use, and Return from Setup lands in it
    let mut m = closed(menu_for(4));
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(titles(&m, 1).0, "Input");
    press(&mut m, &[Key::F3, Key::Return]);
    assert_eq!(m.current().unwrap().0.name, "Decode");
    assert_eq!(m.decode().protocol, Protocol::Can);
    let mut m = closed(menu_for(2));
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(titles(&m, 1).0, "Inputs");
}

/// Setup of WS2812 holds the LED type alone; F1 there changes it, and the bus row names RGBW.
#[test]
fn ws2812_setup_chooses_the_led_type() {
    use crate::menu::Item;
    use scope_core::decode::menu::LedType;
    let mut m = menu_for(10);
    press(&mut m, &[Key::F3]);
    let page = m.current().unwrap().0;
    assert_eq!((page.name, page.pages.len()), ("WS2812 setup", 1));
    let Item::Field { title, options, .. } = page.pages[0][0] else { panic!("no LED item") };
    assert_eq!((title, options), ("LED", scope_core::words!(&["RGB", "RGBW"])));
    assert_eq!(page.pages[0][1..], [Item::Empty; 3]);
    assert_eq!((m.decode().led, decode_menu_label(&m).as_str()), (LedType::Rgb, "WS2812"));
    press(&mut m, &[Key::F1]);
    assert_eq!((m.decode().led, decode_menu_label(&m).as_str()), (LedType::Rgbw, "WS2812 RGBW"));
    press(&mut m, &[Key::F1]);
    assert_eq!(m.decode().led, LedType::Rgb);
}

/// The box of `a` without its border: where the entry text is.
fn entry_inside(a: &Entry) -> Area {
    Area {
        x0: COL_MIN + a.start as i32 + 3,
        x1: COL_MIN + a.end() as i32 - 3,
        y0: ROW_TOP + 2,
        y1: ROW_BOTTOM - 2,
    }
}

/// The column in the middle of the box of `a`.
fn entry_mid(a: &Entry) -> usize {
    (COL_MIN + (a.start + a.end()) as i32 / 2) as usize
}

/// Bus-row label width per protocol: the ink right of the label prefix is 0 for the whole text and
/// not for a shorter prefix.
fn bus_row_label_widths() {
    let (uart, i2c, spi, can, lin) = (
        closed(menu_for(1)),
        closed(menu_for(2)),
        closed(menu_for(3)),
        closed(menu_for(4)),
        closed(menu_for(5)),
    );
    // ink right of the label prefix `p` (the label starts at COL_MIN + 1)
    let w = crate::draw::text_width;
    let right = |m: &Menu, p: &str| {
        count(&render(m, &[], PX1), Area { x0: COL_MIN + w(p) + 1, ..ROW }, Code::WHITE)
    };
    let ink = |m: &Menu, p: &str| {
        count(&render(m, &[], PX1), Area { x1: COL_MIN + w(p), ..ROW }, Code::WHITE)
    };
    assert!(ink(&i2c, "I2C") > 15 && right(&i2c, "I2C") == 0, "I2C: 3 chars");
    assert!(
        ink(&spi, "SPI Rise MSB") > 50
            && right(&spi, "SPI Rise MSB") == 0
            && right(&spi, "SPI Rise MS") > 0,
        "SPI Rise MSB: 12 chars"
    );
    assert!(
        ink(&can, "CAN 100k") > 30 && right(&can, "CAN 100k") == 0 && right(&can, "CAN 100") > 0,
        "CAN 100k: 8 chars"
    );
    assert!(
        ink(&lin, "LIN 9600") > 30 && right(&lin, "LIN 9600") == 0 && right(&lin, "LIN 960") > 0,
        "LIN 9600: 8 chars"
    );
    assert!(
        right(&uart, "UART 9600 8N1") == 0 && right(&uart, "UART 9600 8N") > 0,
        "UART 9600 8N1: 13 chars"
    );
}

/// I2C boxes: address and data text, NAK red, one-sample START / STOP bars.
fn i2c_boxes_texts_and_bars() {
    let i2c = closed(menu_for(2));
    use scope_core::decode::list::Kind;
    // I2C: START, address 0x50 W, data (NAK = red), STOP; wide boxes carry text, the 1-sample S / P
    // are bars
    let es = [
        Entry::new(Kind::Start, 100, 100, 0, Fault::None),
        Entry::new(Kind::Address, 110, 160, 0xA0, Fault::None),
        Entry::new(Kind::Data, 170, 220, 0xA5, Fault::Nak),
        Entry::new(Kind::Stop, 230, 230, 0, Fault::None),
    ];
    let img = render(&i2c, &es, PX1);
    assert_eq!(img.get(entry_mid(&es[1]), ROW_TOP as usize), carbon::MAGENTA, "address box");
    assert_eq!(img.get(entry_mid(&es[2]), ROW_TOP as usize), carbon::RED, "NAK box is red");
    assert!(count(&img, entry_inside(&es[1]), Code::WHITE) > 15, "address text");
    assert!(
        count(&img, entry_inside(&es[2]), carbon::RED) > 15
            && count(&img, entry_inside(&es[2]), Code::WHITE) == 0,
        "red data text"
    );
    assert_eq!(
        count(&img, Area { x0: COL_MIN + 100, x1: COL_MIN + 102, ..ROW }, carbon::MAGENTA),
        3 * 14,
        "START bar"
    );
    assert_eq!(
        count(&img, Area { x0: COL_MIN + 230, x1: COL_MIN + 232, ..ROW }, carbon::MAGENTA),
        3 * 14,
        "STOP bar"
    );
    // the same value as an address shows another text than as a data byte (50W vs A0)
    let addr = render(&i2c, &es[1..2], PX1);
    let data = render(&i2c, &[Entry::new(Kind::Data, 110, 160, 0xA0, Fault::None)], PX1);
    assert!(pixels(&addr, entry_inside(&es[1])) != pixels(&data, entry_inside(&es[1])));
}

/// CAN frame parts: ID and control magenta, CRC and stuff faults red.
fn can_frame_part_colours() {
    let can = closed(menu_for(4));
    use scope_core::decode::list::Kind;
    // CAN frame parts (CRC and stuff faults = red), right of the label panel ("CAN 100k" to COL_MIN
    // + 49)
    let can_es = [
        Entry::new(Kind::Id, 60, 110, 0x100, Fault::None),
        Entry::new(Kind::Control, 120, 170, 4, Fault::None),
        Entry::new(Kind::Check, 180, 230, 0x1A5F, Fault::Crc),
        Entry::new(Kind::Error, 240, 270, 0, Fault::Stuff),
    ];
    let img = render(&can, &can_es, PX1);
    for (en, want) in
        can_es.iter().zip([carbon::MAGENTA, carbon::MAGENTA, carbon::RED, carbon::RED])
    {
        assert_eq!(img.get(entry_mid(en), ROW_TOP as usize), want, "{:?}", en.kind);
    }
    assert!(count(&img, entry_inside(&can_es[0]), Code::WHITE) > 15, "ID text");
    assert!(count(&img, entry_inside(&can_es[2]), carbon::RED) > 20, "CRC text red");
}

/// LIN break, sync, id and checksum boxes: the checksum fault is red.
fn lin_frame_part_colours() {
    let lin = closed(menu_for(5));
    use scope_core::decode::list::Kind;
    // LIN break / sync / id / checksum (fault = red)
    let lin_es = [
        Entry::new(Kind::Break, 60, 110, 0, Fault::None),
        Entry::new(Kind::Sync, 120, 170, 0x55, Fault::None),
        Entry::new(Kind::Id, 180, 230, 0x3C, Fault::None),
        Entry::new(Kind::Check, 240, 290, 0x12, Fault::Checksum),
    ];
    let img = render(&lin, &lin_es, PX1);
    assert!(count(&img, entry_inside(&lin_es[0]), Code::WHITE) > 20, "BRK text");
    assert!(
        count(&img, entry_inside(&lin_es[3]), carbon::RED) > 8
            && img.get(entry_mid(&lin_es[3]), ROW_TOP as usize) == carbon::RED
    );
}

/// SPI words: a partial word is red.
fn spi_word_colours() {
    let spi = closed(menu_for(3));
    use scope_core::decode::list::Kind;
    // SPI words (a partial word = red)
    let spi_es = [
        Entry::new(Kind::Data, 100, 160, 0xA5, Fault::None),
        Entry::new(Kind::Data, 170, 230, 0x3C, Fault::Partial),
    ];
    let img = render(&spi, &spi_es, PX1);
    assert!(
        count(&img, entry_inside(&spi_es[0]), Code::WHITE) > 8
            && count(&img, entry_inside(&spi_es[1]), carbon::RED) > 8
    );
}

/// Bus-row label and entry texts per protocol (ink counts: the label's width, boxes' colours),
/// faults red.
#[test]
fn render_per_protocol_label_and_entries() {
    bus_row_label_widths();
    i2c_boxes_texts_and_bars();
    can_frame_part_colours();
    lin_frame_part_colours();
    spi_word_colours();
}

/// A box starting anywhere from the row's left edge to past the label (cols COL_MIN..60 and beyond,
/// the first at the window's first sample) leaves the label pixels as drawn without any box: the
/// label is drawn last on its own panel. Right of the panel the box is drawn (cut square at the
/// panel edge, its text centred in the visible part).
#[test]
fn label_stays_readable_over_a_box_at_the_left_edge() {
    for (m, chars) in [(decoded(0), 13usize), (closed(menu_for(4)), 8)] {
        let label = decode_menu_label(&m);
        assert_eq!(label.len(), chars, "{label}");
        // the panel: COL_MIN ..= one column right of the text (text from COL_MIN + 1, its width =
        // `draw::text_width`, the S face advances)
        let panel = Area { x0: COL_MIN, x1: COL_MIN + 1 + crate::draw::text_width(&label), ..ROW };
        let alone = render(&m, &[], PX1);
        let want = pixels(&alone, panel);
        assert!(count(&alone, panel, Code::WHITE) > 25, "{label}: label ink");
        // a box at each start column COL_MIN..=70 (window sample = column - COL_MIN), 60 wide
        for c in COL_MIN..=70i32 {
            let s = (c - COL_MIN) as u32;
            for fault in [Fault::None, Fault::Parity] {
                let img = render(&m, &[entry(s, s + 60, 0x41, fault)], PX1);
                assert_eq!(
                    pixels(&img, panel),
                    want,
                    "{label}: box from col {c} ({fault:?}) changed the label panel"
                );
                // a box starting under the panel and ending right of it shows there: its top line 3
                // columns past the panel edge (the chamfer of a box starting at the edge's column
                // takes 2)
                let ink = if fault == Fault::None { carbon::MAGENTA } else { carbon::RED };
                if c <= panel.x1 + 1 && c + 60 >= panel.x1 + 5 {
                    assert_eq!(
                        img.get(panel.x1 as usize + 3, ROW_TOP as usize),
                        ink,
                        "{label}: box from col {c} visible right of the panel"
                    );
                }
            }
        }
        // a wide box under the label: its text drawn whole right of the panel
        let img = render(&m, &[entry(0, 200, 0x41, Fault::None)], PX1);
        assert_eq!(pixels(&img, panel), want);
        let right =
            Area { x0: panel.x1 + 1, x1: COL_MIN + 200, y0: ROW_TOP + 2, y1: ROW_BOTTOM - 2 };
        assert!(count(&img, right, Code::WHITE) > 8, "{label}: entry text right of the panel");
    }
}

fn decode_menu_label(m: &Menu) -> std::string::String {
    let mut t = crate::text::Text24::new();
    let _ = decode::text::label(&mut t, m.decode());
    std::string::String::from(t.as_str())
}

/// Five DALI frames (levels of 20 samples per half bit) through the decoder: the bus row draws the
/// boxes of the good ones and the red one of a 12-bit frame, the event list a row for each entry.
#[test]
fn dali_frames_show_in_the_row_and_in_the_list() {
    use crate::event_list::{self, ListView};
    use scope_core::decode::{dali::Dali, level::Range, list::EntryList, table::Cursor};
    const RATE: u32 = 48_000;
    let mut pops = std::vec![50u16; 140];
    for (bits, len) in [(0x07A0u32, 16), (0xFE, 8), (0xFE80, 16), (0xABC, 12), (0xC1FE30, 24)] {
        for k in (0..=len).rev() {
            let one = (bits | 1 << len) >> k & 1 == 1;
            for level in [!one, one] {
                let code: i16 = if level { 50 } else { -50 };
                pops.extend([code as u16; 20]);
            }
        }
        pops.extend([50u16; 140]);
    }
    let mut range = Range::new();
    range.add_pops(&pops);
    let mut dec = Dali::new(RATE, range.threshold().unwrap()).unwrap();
    let mut list = EntryList::new();
    dec.feed_pops(&mut list, &pops);
    dec.finish(&mut list);
    let entries = list.entries();
    assert_eq!(entries.len(), 2 + 1 + 2 + 1 + 3);

    let m = closed(menu_for(11));
    let row = render(&m, entries, 11 * 256);
    let error = &entries[5];
    let x = |sample: u32| COL_MIN + (sample / 11) as i32;
    let red = |img: &crate::Image, a: Area| count(img, a, carbon::RED);
    let red_box = Area { x0: x(error.start), x1: x(error.end()), y0: ROW_TOP, y1: ROW_BOTTOM };
    assert!(red(&row, red_box) > 0);
    assert_eq!(red(&row, red_box), red(&row, ROW));

    let rate_milli_sps = u64::from(RATE) * 1000;
    let page = decode::job::Page {
        first: 0,
        entries,
        total: 9,
        faults: 1,
        next_fault: Some(5),
        rate_milli_sps,
        offset: 0,
    };
    let v = ListView {
        options: m.decode(),
        cursor: Cursor { sel: 0 },
        page: Some(page),
        idle: None,
        trig_sample: 140,
        rate_milli_sps,
    };
    let table = crate::tests::image(|b| {
        b.clear(Code::KEY);
        event_list::draw(b, &v, crate::band_work::Direct);
    });
    let line = |r: i32| Area {
        x0: 0,
        x1: 319,
        y0: event_list::ROW0_TOP + r * crate::draw::CELL_H,
        y1: event_list::ROW0_TOP + (r + 1) * crate::draw::CELL_H - 1,
    };
    assert!(red(&table, line(5)) > 0);
    assert_eq!((0..9).filter(|&r| red(&table, line(r)) > 0).count(), 1);
    if let Ok(dir) = std::env::var("DECODE_PPM_DIR") {
        crate::tests::write_ppm(&table, &std::format!("{dir}/dali_list.ppm"));
    }
}

/// Two RGBW LEDs at 12.5 MS/s, 15 samples per bit, with the options the menu keys give: each one's
/// colour stands whole, to its last digit, in its box of the bus row and in its row of the event
/// list.
#[test]
fn rgbw_leds_show_whole_in_the_row_and_in_the_list() {
    use crate::event_list::{self, ListView};
    use scope_core::decode::{level::Range, list::EntryList, table::Cursor, ws2812::Ws2812};
    const RATE: u32 = 12_500_000;
    const SAMPLES_PER_PX: u32 = 8;
    let mut m = menu_for(10);
    press(&mut m, &[Key::F3, Key::F1, Key::Return]);
    let m = closed(m);
    let decoded = |wire: [u32; 2]| {
        let mut pops = std::vec![-50i16 as u16; 750];
        for bit in wire.iter().flat_map(|w| (0..32).rev().map(move |k| w >> k & 1 == 1)) {
            let high = if bit { 8 } else { 4 };
            pops.extend((0..15).map(|i| (if i < high { 50i16 } else { -50 }) as u16));
        }
        pops.extend([-50i16 as u16; 750]);
        let mut range = Range::new();
        range.add_pops(&pops);
        let dec = Ws2812::new(RATE, range.threshold().unwrap()).unwrap();
        let (mut dec, mut list) = (dec.with_led(m.decode().led), EntryList::new());
        dec.feed_pops(&mut list, &pops);
        dec.finish(&mut list);
        list
    };
    let table = |entries: &[Entry]| {
        let rate_milli_sps = u64::from(RATE) * 1000;
        let total = entries.len() as u16;
        let page = decode::job::Page {
            first: 0,
            entries,
            total,
            faults: 0,
            next_fault: None,
            rate_milli_sps,
            offset: 0,
        };
        let v = ListView {
            options: m.decode(),
            cursor: Cursor { sel: 0 },
            page: Some(page),
            idle: None,
            trig_sample: 750,
            rate_milli_sps,
        };
        crate::tests::image(|b| {
            b.clear(Code::KEY);
            event_list::draw(b, &v, crate::band_work::Direct);
        })
    };
    let line = |r: i32| Area {
        x0: 0,
        x1: 319,
        y0: event_list::ROW0_TOP + r * crate::draw::CELL_H,
        y1: event_list::ROW0_TOP + (r + 1) * crate::draw::CELL_H - 1,
    };
    // the colours 0x12345678 and 0xFF800AC3 as G, R, B, W; then each with another last digit
    let list = decoded([0x3412_5678, 0x80FF_0AC3]);
    let other = decoded([0x3412_5679, 0x80FF_0AC2]);
    let (list, other) = (list.entries(), other.entries());
    assert_eq!(
        list.iter().map(|e| e.value).collect::<std::vec::Vec<_>>(),
        [0x1234_5678, 0xFF80_0AC3]
    );
    let row = |e: &[Entry]| render(&m, e, SAMPLES_PER_PX * 256);
    let (row, row_other) = (row(list), row(other));
    let (tab, tab_other) = (table(list), table(other));
    for (i, e) in list.iter().enumerate() {
        let x = |sample: u32| COL_MIN + (sample / SAMPLES_PER_PX) as i32;
        let inside =
            Area { x0: x(e.start) + 3, x1: x(e.end()) - 3, y0: ROW_TOP + 2, y1: ROW_BOTTOM - 2 };
        assert!(pixels(&row, inside) != pixels(&row_other, inside), "LED {i}: box");
        let line = line(i as i32);
        assert!(pixels(&tab, line) != pixels(&tab_other, line), "LED {i}: list row");
    }
    if let Ok(dir) = std::env::var("DECODE_PPM_DIR") {
        crate::tests::write_ppm(&row, &std::format!("{dir}/rgbw_row.ppm"));
        crate::tests::write_ppm(&tab, &std::format!("{dir}/rgbw_list.ppm"));
    }
}
