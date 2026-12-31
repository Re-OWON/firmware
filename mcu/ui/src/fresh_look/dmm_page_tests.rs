//! Fresh-look DMM page drawing tests (default build only): the geometry (`dmm_screen::page` consts)
//! and the further states, each named `invented_*` (REL chip, meter state texts, note line, OL in
//! RED).
use super::*;
use crate::BandFrame;
use crate::Code;
use crate::carbon::{CH1, GREEN, GREY2, GROUND, RED};
use crate::dmm_screen::page::{
    FUNC_AT, HOLD_NO_READING, METER_FAILED, METER_OFF, METER_STARTING, NO_READING, RANGE_END,
};
use crate::dmm_screen::page::{NOTE_AT, NOTE_ROWS, READING_ROWS, VALUE_BASE};
use crate::face::{FACE_S, FACE_XL};
use crate::main_screen::PowerShown;
use dmm::Meter;
use std::boxed::Box;

fn img(d: &Session) -> Box<crate::Image> {
    crate::tests::image(|b| draw(b, &view(d)))
}

/// Pixels of colour `c` in x0..x1, y0..y1 (half-open).
fn count(f: &crate::Image, (x0, x1): (usize, usize), (y0, y1): (usize, usize), c: Code) -> usize {
    (x0..x1).flat_map(|x| (y0..y1).map(move |y| (x, y))).filter(|&(x, y)| f.get(x, y) == c).count()
}

/// The XL value rows (cap 46 above the baseline 128).
const VALUE_ROWS: (usize, usize) = (82, 128);

#[test]
fn fresh_value_in_xl_and_hold_chip() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.set_hold(true);
    let f = img(&d);
    assert!(count(&f, (60, 248), VALUE_ROWS, Code::WHITE) > 300, "XL value pixels");
    assert_eq!(f.get(280, 36), RED, "HOLD chip");
    assert_eq!(f.get(0, 100), GROUND);
}

#[test]
fn invented_meter_state_texts() {
    let mut d = Session::new();
    let off = img(&d);
    let _ = d.enter();
    let starting = img(&d);
    let mut s = running();
    let _ = s.frame(&[0x30, 0, 0, 0, 0, 0x20, 0]);
    let streaming = img(&s);
    for f in [&off, &starting, &streaming] {
        // the state text sits on the function name's pen, S face GREY2, rows 3..=12; the value
        // place holds the GREY2 dashes
        assert!(count(f, (48, 200), (2, 13), GREY2) > 20);
        assert!(count(f, (60, 248), VALUE_ROWS, GREY2) > 50, "dashes in the value place");
        assert_eq!(count(f, (0, 320), VALUE_ROWS, Code::WHITE), 0);
        assert_eq!(count(f, (254, 312), (100, 130), Code::WHITE), 0, "no unit");
    }
}

/// A chip that stops sending: the page of a chip that did not start, no value left on it.
#[test]
fn a_silent_chip_takes_the_value_off_the_page() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.chip_silent();
    let f = img(&d);
    assert!(count(&f, (48, 200), (2, 13), RED) > 20, "the fault text");
    assert_eq!(count(&f, (0, 320), VALUE_ROWS, Code::WHITE), 0, "no value");
}

/// A started meter whose frames measure nothing (the start state frame 30 00 00 00 00 20 00).
fn no_reading_session() -> Session {
    let mut s = running();
    let _ = s.frame(&[0x30, 0, 0, 0, 0, 0x20, 0]);
    s
}

#[test]
fn fresh_no_reading_dashes_and_text() {
    let s = no_reading_session();
    assert_eq!(s.meter(), Meter::Streaming);
    let f = img(&s);
    assert!(count(&f, (60, 248), VALUE_ROWS, GREY2) > 50, "----");
    assert_eq!(count(&f, (270, 312), (34, 49), RED), 0, "no HOLD chip");
    // "No reading" is narrower than "Hold - no reading": its right part is empty
    assert!(count(&f, (48, 200), (2, 13), GREY2) > 20);
    assert_eq!(count(&f, (130, 284), (2, 13), GREY2), 0, "short text");
}

#[test]
fn fresh_no_reading_with_hold_names_the_hold_without_chip() {
    let mut s = no_reading_session();
    s.set_hold(true);
    let f = img(&s);
    assert_eq!(s.meter(), Meter::Streaming);
    assert_eq!(count(&f, (270, 312), (34, 49), RED), 0, "no HOLD chip without a value");
    assert!(count(&f, (60, 248), VALUE_ROWS, GREY2) > 50, "----");
    assert!(
        count(&f, (100, 200), (2, 13), GREY2) > 10,
        "'Hold - no reading' is wider than 'No reading'"
    );
}

#[test]
fn fresh_reading_with_hold_keeps_chip_and_value() {
    let mut s = running();
    let _ = s.frame(&DCV);
    let _ = key(&mut s, Key::RunStop);
    assert!(s.hold());
    let f = img(&s);
    assert_eq!(f.get(280, 36), RED, "HOLD chip");
    assert!(count(&f, (60, 248), VALUE_ROWS, Code::WHITE) > 300, "XL value");
    assert_eq!(count(&f, (60, 248), VALUE_ROWS, GREY2), 0, "no dashes");
}

#[test]
fn invented_rel_chip() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert_ne!(img(&d).get(230, 40), CH1);
    assert!(matches!(key(&mut d, Key::Trigger), DmmEvent::Run(_)));
    let _ = d.frame(&DCV);
    assert_ne!(
        img(&d).get(230, 40),
        CH1,
        "a Trigger press alone draws no chip: the frame flag decides"
    );
    let _ = d.frame(&pl(3, 2, 0, 0x10, 0x01, 0x20, 0x40));
    let f = img(&d);
    assert_eq!(f.get(230, 40), CH1, "REL chip x 228..267 rows 34..48");
    assert!(count(&f, (228, 268), (34, 49), Code::BLACK) > 10, "REL text");
}

#[test]
fn invented_note_line() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert_eq!(count(&img(&d), (20, 310), (170, 186), RED), 0);
    d.set_note(dmm::Note::RelRefused);
    assert!(count(&img(&d), (20, 310), (170, 186), RED) > 30, "note line at x 20, baseline 182");
}

#[test]
fn invented_overload_value_in_red() {
    let mut d = running();
    let _ = d.frame(&pl(0xB, 0, 0xFFFF, 0x20, 0, 0x20, 0x08));
    let f = img(&d);
    assert!(count(&f, (60, 248), VALUE_ROWS, RED) > 100, "OL in RED");
    assert_eq!(count(&f, (60, 248), VALUE_ROWS, Code::WHITE), 0);
}

#[test]
fn power_symbol_from_the_view() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let p = PowerShown { external: true, battery_bars: Some(3), ..PowerShown::default() };
    let f = crate::tests::image(|b| draw(b, &view(&d).with_power(p)));
    assert_eq!(f.get(290, 4), Code::WHITE, "USB plug");
    assert_eq!(f.get(298, 7), GREEN, "first bar");
    assert_eq!(f.get(310, 7), GROUND, "no fourth bar");
    assert_eq!(img(&d).get(290, 4), GROUND, "no power state: no plug");
}

/// Every band drawn into a band buffer full of junk equals the screen image (the page is opaque and
/// band-exact).
#[test]
fn band_draw_equals_full_draw() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.set_hold(true);
    d.set_note(dmm::Note::NoRangeSteps);
    let v = view(&d).with_power(PowerShown {
        external: true,
        battery_bars: Some(2),
        ..PowerShown::default()
    });
    let full = crate::tests::image(|b| draw(b, &v));
    for b in 0..crate::BANDS {
        let mut f = Box::new(crate::Frame::new());
        f.begin(b);
        for y in f.y0()..f.y0() + crate::BAND_ROWS {
            for x in 0..crate::WIDTH {
                f.set(x, y, Code::new(((x * 7 + y * 3) % 16) as u8));
            }
        }
        draw(&mut f, &v);
        for y in f.y0()..f.y0() + crate::BAND_ROWS {
            for x in 0..crate::WIDTH {
                assert_eq!(f.get(x, y), full.get(x, y), "band {b} pixel ({x}, {y})");
            }
        }
    }
}

/// One DMM slot of the slot-fit record (the chrome form of
/// `chrome_tests::slot_fit_records_overflows`): the face, the room and per text shape (digits as #)
/// the widest instance with the frame it came from.
struct FitSlot {
    name: &'static str,
    face: &'static crate::face::PFont,
    room: i32,
    shapes: std::collections::BTreeMap<
        std::string::String,
        (i32, std::string::String, std::string::String),
    >,
}

struct FitSlots {
    s: std::vec::Vec<FitSlot>,
    n: u64,
}

impl FitSlots {
    fn put(&mut self, k: usize, text: &str, ctx: &dyn Fn() -> std::string::String) {
        self.n += 1;
        // A glyphless character or a touching pair panics (a width over the room is only recorded)
        crate::face_clean::assert_text(self.s[k].face, text);
        let w = self.s[k].face.width(text);
        let shape: std::string::String =
            text.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
        let e = self.s[k].shapes.entry(shape).or_insert((
            -1,
            std::string::String::new(),
            std::string::String::new(),
        ));
        if w > e.0 {
            *e = (w, text.into(), ctx());
        }
    }
}

/// The values of `bits` combined (every subset of the set bits of `mask`).
fn bit_subsets(mask: u8) -> std::vec::Vec<u8> {
    (0..=255u8).filter(|s| s & !mask == 0).collect()
}

/// The decode loop produced texts: a layout drift decoding nothing leaves these slots empty.
fn slots_filled(sl: &FitSlots, slots: std::ops::Range<usize>) {
    for k in slots {
        assert!(!sl.s[k].shapes.is_empty(), "slot {k} ({}) got no text", sl.s[k].name);
    }
}

/// Slot 0: the function name of every function x input pair.
fn fill_function_names(sl: &mut FitSlots) {
    use dmm::{Func, Input};
    let funcs =
        [Func::Dcv, Func::Acv, Func::Dca, Func::Aca, Func::Ohm, Func::Cont, Func::Diode, Func::Cap];
    let inputs = [
        None,
        Some(Input::MilliV),
        Some(Input::V),
        Some(Input::A),
        Some(Input::MilliA),
        Some(Input::MicroA),
    ];
    for f in funcs {
        for i in inputs {
            sl.put(0, func_name(f, i), &|| std::format!("{f:?} {i:?}"));
        }
    }
}

/// Slots 1 and 2: the meter state texts and the note line texts.
fn fill_state_and_note_texts(sl: &mut FitSlots) {
    // State texts of the meter (dmm_page `meter_text`), as the old list had them.
    for s in [NO_READING, HOLD_NO_READING, METER_STARTING, METER_OFF, METER_FAILED] {
        sl.put(1, s, &|| "meter state".into());
    }
    // The note line: the screen's own, the session's (Range not reached: dmm session.rs; DMM did
    // not start: `Note::StartFailed`), the log notes (fw keys.rs `log_act` + the log writer's end
    // notes, files log.rs `LogPass::End` / logger.rs `Log full`), the scope-key notes (note.rs).
    let notes = [
        ("No range steps on this input", "screen"),
        (crate::dmm_screen::note_text(Some(dmm::Note::RelRefused)), "screen"),
        ("Range not reached", "session"),
        (crate::dmm_screen::note_text(Some(dmm::Note::StartFailed)), "session"),
        ("Logging", "log"),
        ("Stopping", "log"),
        ("No log here", "log"),
        ("Saved", "log"),
        (crate::dmm_screen::note_text(Some(dmm::Note::File(crate::note::FileResult::Full))), "log"),
        ("Exists", "log"),
        ("No drive", "log"),
        ("Drive not usable", "log"),
        (crate::dmm_screen::note_text(Some(dmm::Note::File(crate::note::FileResult::Busy))), "log"),
        (
            crate::dmm_screen::note_text(Some(dmm::Note::File(
                crate::note::FileResult::WriteError,
            ))),
            "log",
        ),
        ("Log stopped", "log"),
        ("Log full", "log"),
        ("Bad name", "log"),
        ("Scope key - Mode to the scope", "scope key"),
    ];
    for (n, kind) in notes {
        sl.put(2, n, &|| std::format!("{kind} note"));
    }
}

/// Slots 3..9: the frames decoded per code, bit subsets, range and count (value, unit, range,
/// name).
fn fill_decoded_readings(sl: &mut FitSlots) {
    // Readings: per code the bits it reads. (b4 sign / mV, b5, b6, b7 masks; exp is the b4 bits 3 /
    // 4 / 5 alone.)
    let counts: [(u16, usize); 4] = [(0, 3), (1999, 4), (65534, 5), (0xFFFF, 6)];
    let exps = [0u8, 0x08, 0x10, 0x20];
    for code in 0..16u8 {
        let (m4, m5, m6, m7): (u8, u8, u8, u8) = match code {
            1 | 3 => (0x03, 0x03, 0x20, 0),
            5 | 7 | 9 => (0x01, 0x03, 0x20, 0),
            0xB => (0x03, 0, 0x60, 0x1F),
            0xE => (0x01, 0, 0xC0, 0x80),
            _ => (0x01, 0, 0x20, 0),
        };
        for b4 in bit_subsets(m4) {
            for e in exps {
                for b5 in bit_subsets(m5) {
                    for b6 in bit_subsets(m6) {
                        for b7 in bit_subsets(m7) {
                            for range in 0..16u8 {
                                for (count, k) in counts {
                                    let frame = [
                                        code << 4 | range,
                                        (count >> 8) as u8,
                                        count as u8,
                                        b4 | e,
                                        b5,
                                        b6,
                                        b7,
                                    ];
                                    let Some(r) = dmm::decode(&frame) else { continue };
                                    let ctx = || std::format!("frame {frame:02x?}");
                                    sl.put(k, value_text(&r).as_str(), &ctx);
                                    sl.put(7, unit_text(&r).as_str(), &ctx);
                                    sl.put(8, range_text(&r).as_str(), &ctx);
                                    if let Some(func) = r.func {
                                        sl.put(0, func_name(func, r.input), &ctx);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Slot 9: the soft key labels of the tray, first with no state, then per chip state.
fn fill_tray_labels(sl: &mut FitSlots) {
    // The tray over the chip states: no state yet, then every function x input the frames report (a
    // session fed one frame).
    let d = Session::new();
    for (_, l, _) in soft_key_labels(&d) {
        sl.put(9, l, &|| "no state".into());
    }
    for (code, b5, b7) in [
        (1u8, 1u8, 0u8),
        (1, 2, 0),
        (3, 1, 0),
        (3, 2, 0),
        (5, 1, 0),
        (5, 2, 0),
        (7, 1, 0),
        (7, 2, 0),
        (9, 1, 0),
        (9, 2, 0),
        (0xB, 0, 0),
        (0xB, 0, 0x08),
        (0xB, 0, 0x02),
        (0xE, 0, 0),
    ] {
        let mut d = running();
        let _ = d.frame(&pl(code, 2, 1234, 0x10, b5, 0x20, b7));
        for (_, l, _) in soft_key_labels(&d) {
            sl.put(9, l, &|| std::format!("code {code:x} b5 {b5:x} b7 {b7:x}"));
        }
    }
}

/// Prints every slot with its widest text and every overflow; gives the number of overflows.
fn print_slot_fit(sl: &FitSlots) -> usize {
    let mut n = 0;
    for s in &sl.s {
        let widest = s.shapes.values().map(|v| v.0).max().unwrap_or(0);
        std::println!(
            "SLOT-FIT {} room {} widest {} shapes {}",
            s.name,
            s.room,
            widest,
            s.shapes.len()
        );
        for (shape, (w, text, ctx)) in &s.shapes {
            if *w > s.room {
                n += 1;
                std::println!(
                    "SLOT-FIT overflow {} text {:?} shape {} width {} room {} over {} at {}",
                    s.name,
                    text,
                    shape,
                    w,
                    s.room,
                    w - s.room,
                    ctx
                );
            }
        }
    }
    std::println!("SLOT-FIT overflows {n}");
    n
}

/// Asserts 0 overflows (the printed list stays for `--nocapture`): the widest text of each DMM slot
/// against its room (function name x 48..167, left half of the top bar beside the range; range text
/// right-aligned to 284 from x 168; state texts x 48..284; value (XL) x 10..247; unit x 254..311;
/// the note x 20..309; tray values 78). The readings are decoded frames (`dmm::decode`, no
/// session): for each frame code the bits that code reads (decode: b4 sign, exp, the mV bit; b5
/// AC/DC; b6 auto and the F / uV bits; b7 the Ohm / Cont / Diode / unit bits, the cap mF bit), the
/// range nibble 0..=15, the counts 0, 1999, 65534 and 0xFFFF (the value slot per count), exp 1..4,
/// both signs. Run with `--nocapture`.
#[test]
fn slot_fit_list() {
    use crate::face::{FACE_M, FACE_S, FACE_XL};
    let t0 = std::time::Instant::now();
    let slot = |name, face, room| FitSlot { name, face, room, shapes: Default::default() };
    let mut sl = FitSlots {
        s: std::vec![
            slot("dmm function x48..167", FACE_M, 120),
            slot("dmm state x48..284", FACE_S, 237),
            slot("dmm note x20..309", FACE_S, 290),
            slot("dmm value count 0", FACE_XL, 238),
            slot("dmm value count 1999", FACE_XL, 238),
            slot("dmm value count 65534", FACE_XL, 238),
            slot("dmm value count 0xFFFF", FACE_XL, 238),
            slot("dmm unit x254..311", FACE_M, 58),
            slot("dmm range x168..284", FACE_S, 117),
            slot("dmm tray cell", FACE_S, 78),
        ],
        n: 0,
    };
    fill_function_names(&mut sl);
    fill_state_and_note_texts(&mut sl);
    fill_decoded_readings(&mut sl);
    fill_tray_labels(&mut sl);
    slots_filled(&sl, 3..9);
    let n = print_slot_fit(&sl);
    std::println!("SLOT-FIT dmm instances {} elapsed {} ms", sl.n, t0.elapsed().as_millis());
    assert_eq!(n, 0, "every DMM slot text fits its room");
}

///. The start state frame `30 00..` (V input, no AC/DC bit) measures nothing.
const ZERO_V: [u8; 7] = [0x30, 0, 0, 0, 0, 0x20, 0];

/// First and last column in x0..x1 with a pixel of colour `c` in rows y0..y1.
fn ink_cols(
    f: &crate::Image,
    (x0, x1): (usize, usize),
    (y0, y1): (usize, usize),
    c: Code,
) -> Option<(usize, usize)> {
    let cols: std::vec::Vec<usize> =
        (x0..x1).filter(|&x| count(f, (x, x + 1), (y0, y1), c) > 0).collect();
    Some((*cols.first()?, *cols.last()?))
}

#[test]
fn invented_last_function_named_on_a_page_without_reading() {
    // an Ohm reading, then the V-input start frame: another input, nothing is named (the plain
    // page)
    let mut d = running();
    let _ = d.frame(&pl(0xB, 0, 1234, 0x20, 0, 0x30, 0));
    let _ = d.frame(&ZERO_V);
    assert_eq!((d.shown(), d.state(), d.last_function()), (None, None, None));
    let f = img(&d);
    assert_eq!(count(&f, (0, 320), VALUE_ROWS, Code::WHITE), 0);
    assert_eq!(count(&f, (44, 285), (2, 17), Code::WHITE), 0, "no function name");
    assert_eq!(count(&f, (254, 312), (100, 130), GREY2), 0, "no unit");
    assert_eq!(count(&f, (130, 284), (2, 13), GREY2), 0, "text on the name's pen, short");
    // a DC V reading, then the V-input start frame: "DC V" + "V", the text moves right
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = d.frame(&ZERO_V);
    assert_eq!(d.state(), None);
    assert_eq!(d.meter(), Meter::Streaming);
    let f = img(&d);
    let name = ink_cols(&f, (44, 285), (2, 17), Code::WHITE).expect("function name");
    assert!(name.0 >= 48 && name.1 < 90, "DC V on the name's pen: {name:?}");
    let text = ink_cols(&f, (44, 285), (2, 13), GREY2).expect("state text");
    assert!(
        text.1 <= 284 && text.1 > 270 && text.0 > name.1 + 4,
        "No reading right-aligned to RANGE_END: {text:?}"
    );
    assert!(count(&f, (254, 312), (100, 130), GREY2) > 20, "unit V with the dashes");
    assert!(count(&f, (60, 248), VALUE_ROWS, GREY2) > 50, "----");
    assert_eq!(count(&f, (0, 320), VALUE_ROWS, Code::WHITE), 0);
}

#[test]
fn invented_last_function_state_text_never_meets_the_widest_name() {
    use crate::face::{FACE_M, FACE_S};
    let name_end = FUNC_AT.0 + FACE_M.width("Capacitance");
    let text_start = RANGE_END.0 - FACE_S.width(HOLD_NO_READING);
    assert!(
        name_end + 4 < text_start,
        "Capacitance ends {name_end}, 'Hold - no reading' starts {text_start}"
    );
    // drawn: DC mV (the widest name a non-measuring frame can carry) with the longest text
    let mut d = running();
    let _ = d.frame(&pl(1, 2, 1234, 0x10, 0x01, 0x20, 0));
    let _ = d.frame(&[0x10, 0, 0, 0, 0, 0x20, 0]);
    d.set_hold(true);
    let f = img(&d);
    let name = ink_cols(&f, (44, 285), (2, 17), Code::WHITE).expect("name");
    let text = ink_cols(&f, (44, 285), (2, 13), GREY2).expect("text");
    assert!(name.1 < text.0, "ink boxes apart: {name:?} {text:?}");
}

#[test]
fn last_function_other_pages_unchanged() {
    // Starting / Off: no function, text on the name's pen
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = d.leave();
    let off = img(&d);
    assert_eq!(count(&off, (44, 285), (2, 17), Code::WHITE), 0, "Off page names no function");
    let _ = d.enter();
    let starting = img(&d);
    assert_eq!(
        count(&starting, (44, 285), (2, 17), Code::WHITE),
        0,
        "Starting page names no function"
    );
    assert_eq!(count(&starting, (254, 312), (100, 130), GREY2), 0);
}

/// The host check's reading rows `READING_ROWS` hold every XL glyph's ink and start at the face cap
/// row (no looser, no tighter).
#[test]
fn value_rows_cover_every_xl_glyph() {
    let xl = FACE_XL;
    assert_eq!(READING_ROWS.0, VALUE_BASE - i32::from(xl.cap));
    let mut top = i32::MAX;
    for ch in xl.chars() {
        xl.glyph_ink(ch, |_, dy| {
            let y = VALUE_BASE + dy;
            assert!(
                (READING_ROWS.0..=READING_ROWS.1).contains(&y),
                "XL glyph {ch:?} ink row {y} outside READING_ROWS"
            );
            top = top.min(y);
        });
    }
    assert_eq!(top, READING_ROWS.0, "no XL glyph reaches the first row of READING_ROWS");
}

/// The note line's rows `NOTE_ROWS` hold every S glyph's ink (the host decodes the note over them)
/// and a drawn note leaves no red outside them.
#[test]
fn note_rows_cover_the_note_line() {
    let s = FACE_S;
    assert_eq!(NOTE_ROWS.0, NOTE_AT.1 - i32::from(s.cap));
    let (mut top, mut bottom) = (i32::MAX, i32::MIN);
    for ch in s.chars() {
        s.glyph_ink(ch, |_, dy| {
            top = top.min(NOTE_AT.1 + dy);
            bottom = bottom.max(NOTE_AT.1 + dy);
        });
    }
    assert_eq!(
        (top.max(NOTE_ROWS.0), bottom.min(NOTE_ROWS.1)),
        (top, bottom),
        "S ink rows {top}..={bottom} vs NOTE_ROWS {NOTE_ROWS:?}"
    );
    assert_eq!(bottom, NOTE_ROWS.1, "NOTE_ROWS ends at the deepest S descender");
    // a drawn note: red ink inside the rows, none in the reading rows above or the strip below
    let mut d = running();
    let _ = d.frame(&DCV);
    d.set_note(dmm::Note::RelRefused);
    let f = img(&d);
    let (inside, all) = (
        count(&f, (0, 320), (NOTE_ROWS.0 as usize, NOTE_ROWS.1 as usize + 1), RED),
        count(&f, (0, 320), (NOTE_ROWS.0 as usize - 40, NOTE_ROWS.1 as usize + 41), RED),
    );
    assert!(inside > 30, "the note is drawn: {inside} red pixels");
    assert_eq!(all, inside, "no red 40 rows above or below NOTE_ROWS");
}

/// Ink box (x0, x1, y0, y1) of every pixel not GROUND on the top strip rows 0..40 after
/// `no_reading(s, ink, last)` (the dashes sit in the value rows, below).
fn state_ink(s: &str, ink: Code, last: Option<&dmm::Reading>) -> (i32, i32, i32, i32) {
    let f = crate::tests::image(|b| {
        b.clear(GROUND);
        crate::dmm_screen::page::no_reading(b, s, ink, last);
    });
    let px: std::vec::Vec<(i32, i32)> = (0..crate::WIDTH)
        .flat_map(|x| (0..40).map(move |y| (x, y)))
        .filter(|&(x, y)| f.get(x, y) == ink)
        .map(|(x, y)| (x as i32, y as i32))
        .collect();
    let (xs, ys) = (px.iter().map(|p| p.0), px.iter().map(|p| p.1));
    (
        xs.clone().min().expect("ink"),
        xs.max().unwrap(),
        ys.clone().min().unwrap(),
        ys.max().unwrap(),
    )
}

/// Every state text the page can show without a last function (on the name's pen, `STATE_LEFT`) and
/// with one (right-aligned to `RANGE_END`) lies inside the range / state rect the host DMM check
/// masks (rects.rs `dmm_page.range_state`; master: left edge 100, "Hold - no reading" starts at
/// 48).
#[test]
fn state_texts_lie_inside_the_range_state_rect() {
    // the latest measuring frame's function: the widest name a non-measuring frame carries (DC mV,
    // as the test above) and a plain DC V
    let mut d = running();
    let _ = d.frame(&pl(1, 2, 1234, 0x10, 0x01, 0x20, 0));
    let mv = d.last_function().expect("last function");
    let mut d = running();
    let _ = d.frame(&DCV);
    let v = d.last_function().expect("last function");
    for (s, ink) in [
        (NO_READING, GREY2),
        (HOLD_NO_READING, GREY2),
        (METER_STARTING, GREY2),
        (METER_OFF, GREY2),
        (METER_FAILED, RED),
    ] {
        for l in [None, Some(&mv), Some(&v)] {
            let (x0, x1, y0, y1) = state_ink(s, ink, l);
            let r = range_state_rect();
            assert!(
                r.0 <= x0 && x1 <= r.1 && r.2 <= y0 && y1 <= r.3,
                "{s:?} last={} ink x {x0}..={x1} y {y0}..={y1} vs rect {r:?}",
                l.is_some()
            );
        }
    }
}

/// The rect the host check gets (`uirender --rects`).
fn range_state_rect() -> (i32, i32, i32, i32) {
    let mut r = None;
    crate::rects::entries(&mut |n, v| {
        if n == "dmm_page.range_state" {
            r = Some((v[0], v[1], v[2], v[3]));
        }
    });
    r.expect("dmm_page.range_state exported")
}

/// Own feature (Min/Max/Avg): the line under the rule appears only with the statistics on, in the
/// three columns.
#[test]
fn invented_stats_line_under_the_rule() {
    use crate::dmm_screen::page::STATS_AT;
    let mut d = running();
    let _ = d.frame(&DCV);
    let rows = (STATS_AT.1 as usize - 8, STATS_AT.1 as usize + 2);
    let off = img(&d);
    assert_eq!(count(&off, (0, 320), rows, Code::WHITE), 0);
    let _ = key(&mut d, Key::Return);
    let _ = d.frame(&DCV);
    let on = img(&d);
    for x in STATS_AT.0 {
        let x = x as usize;
        assert!(count(&on, (x, x + 90), rows, Code::WHITE) > 20, "column at {x}");
    }
}
