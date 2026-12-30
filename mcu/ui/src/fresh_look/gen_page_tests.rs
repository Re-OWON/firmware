//! Fresh-look GEN page drawing tests (default build only): the geometry (`gen_screen::page` consts)
//! and the further states, each named `invented_*` (output note, OUT OFF pill, scroll marks, the
//! "No table loaded" note), the 6-row window with the digit underline, band draw = full draw, and
//! the slot-fit list (printed; no slot overflows).
use super::*;
use crate::BandFrame;
use crate::carbon::{GREEN, GREY2, GROUND, RED, SURFACE, SURFACE_HI};
use crate::face::{self, FACE_M, FACE_S};
use crate::fixture::{FILE_3, generator_on};
use crate::gen_screen::page::{
    MARK_X, NOTE_END, OUT_PILL, ROW_COLS, TITLE_AT, TRAY_ALTERNATE_TITLE, TRAY_NEXT_ROW,
    TRAY_PREV_ROW, VALUE_X, row_rows, value_split,
};
use crate::main_screen::PowerShown;
use std::boxed::Box;

fn img(g: &Rig) -> Box<crate::Image> {
    crate::tests::image(|b| g.draw(b))
}

/// Pixels of colour `c` in x0..x1, y0..y1 (half-open).
fn count(f: &crate::Image, (x0, x1): (i32, i32), (y0, y1): (i32, i32), c: Code) -> usize {
    (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|&(x, y)| f.get(x as usize, y as usize) == c)
        .count()
}

fn pulse() -> Rig {
    let mut g = Rig::new();
    press(&mut g, Key::F1, 3);
    assert_eq!(g.kind, Kind::Pulse);
    g
}

#[test]
fn output_pill_on_and_title() {
    let mut g = Rig::new();
    g.on = true;
    let f = img(&g);
    assert!(
        count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), GREEN) > 400,
        "OUT ON pill x 46..101 rows 2..16"
    );
    assert!(count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), Code::BLACK) > 20, "pill text");
    assert!(count(&f, (TITLE_AT.0, 200), (3, 15), Code::WHITE) > 20, "Sine in the M face");
    assert_eq!(f.get(0, 100), GROUND);
}

#[test]
fn invented_output_off_pill() {
    let f = img(&Rig::new());
    assert!(
        count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), SURFACE) > 400,
        "OUT OFF: SURFACE pill"
    );
    assert!(count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), GREY2) > 20, "GREY2 text");
}

#[test]
fn invented_output_note() {
    let mut g = Rig::new();
    g.ui.set_note(crate::gen_screen::GenNote::OtherImage);
    let f = img(&g);
    assert!(count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), RED) > 400, "RED pill");
    assert!(count(&f, (OUT_PILL.0, OUT_PILL.1 + 1), (2, 17), Code::WHITE) > 20, "OUT OFF in WHITE");
    assert!(
        count(&f, (OUT_PILL.1 + 1, NOTE_END.0), (2, 13), RED) > 30,
        "note right-aligned to x {}, baseline {} (STRIP_BASE)",
        NOTE_END.0,
        NOTE_END.1
    );
}

/// The Mod row (row 4, y 172..188) with a modulation mode on: label "Mod" GREY2 in the S face at x
/// 16, the mode name WHITE in the M face at x 120, and the row's pixels differ from the Off row's.
#[test]
fn mod_row_shows_the_mode_when_modulation_is_on() {
    let off = Rig::new();
    let mut on = off;
    on.s.set_mod_mode(ModMode::Sweep);
    let (y0, y1) = row_rows(4);
    assert_eq!((y0, y1), (172, 188), "the band of row 4");
    assert_eq!(vw(&on).row(4), ("Mod", ModMode::Sweep.name()));
    assert_eq!(vw(&off).row(4), ("Mod", ModMode::Off.name()));
    let (f_on, f_off) = (img(&on), img(&off));
    assert!(count(&f_on, (16, 120), (y0, y1), GREY2) > 10, "label Mod in GREY2 left of x 120");
    assert!(
        count(&f_on, (VALUE_X, 300), (y0, y1 + 1), Code::WHITE) > 20,
        "mode name in WHITE from x 120"
    );
    let differs = (VALUE_X..300).any(|x| {
        (y0..=y1).any(|y| f_on.get(x as usize, y as usize) != f_off.get(x as usize, y as usize))
    });
    assert!(differs, "the mode name replaces Off in the value column");
    // the value split: a number row draws the number in M and prefix + unit in S at the M pen end,
    // a text value whole in M (the WHITE mask of x 120..300, rows y..=y + 14 equals a reference
    // drawn with `face::text`)
    let mask = |f: &crate::Image, y: i32| -> std::vec::Vec<bool> {
        (VALUE_X..300)
            .flat_map(|x| (y..=y + 14).map(move |y| (x, y)))
            .map(|(x, y)| f.get(x as usize, y as usize) == Code::WHITE)
            .collect()
    };
    for (i, whole, number, unit) in [
        (0, "1.0000kHz", "1.0000", "kHz"),
        (3, "50\u{3a9}", "50", "\u{3a9}"),
        (4, "Off", "Off", ""),
    ] {
        assert_eq!(vw(&off).row(i).1, whole, "row {i}");
        assert_eq!(value_split(whole), (number, unit), "row {i}");
        let (y, _) = row_rows(i);
        let want = crate::tests::image(|b| {
            let w = face::text(b, FACE_M, number, VALUE_X, y + 14, Code::WHITE);
            face::text(b, FACE_S, unit, VALUE_X + w, y + 14, Code::WHITE);
        });
        assert!(mask(&f_off, y) == mask(&want, y), "row {i} {whole:?}: number M + unit S");
    }
}

#[test]
fn invented_scroll_marks() {
    let mut g = pulse();
    let marks = |g: &Rig| {
        let f = img(g);
        let (a, b) = (row_rows(0), row_rows(5));
        (
            count(&f, (MARK_X, 310), (a.0, a.1 + 1), GREY2) > 0,
            count(&f, (MARK_X, 310), (b.0, b.1 + 1), GREY2) > 0,
        )
    };
    assert_eq!(vw(&g).more(), (false, true));
    assert_eq!(marks(&g), (false, true), "v at x 300 in the last row");
    press(&mut g, Key::F4, 7);
    assert_eq!(vw(&g).more(), (true, false));
    assert_eq!(marks(&g), (true, false), "^ at x 300 in the first row");
}

#[test]
fn invented_no_table_note() {
    let mut g = Rig::new();
    g.s = generator_on(Kind::Arb, 1_000_000_000, FILE_3);
    let none = scope_core::gen::TablePreview::new();
    let f = crate::tests::image(|b| draw_with(b, &view(&g.s, &g.ui), &none));
    assert!(
        count(&f, (PREVIEW.x0, PREVIEW.x1 + 1), (PREVIEW.y0, PREVIEW.y1 + 1), GREY2) > 30,
        "note on the midline"
    );
    assert_eq!(
        count(&f, (PREVIEW.x0, PREVIEW.x1 + 1), (PREVIEW.y0, PREVIEW.y1 + 1), GREEN),
        0,
        "no curve"
    );
}

/// No FPGA layer shows through the GEN page: every pixel is drawn (no colour key).
#[test]
fn page_is_opaque() {
    let mut g = Rig::new();
    for k in [Key::F1, Key::F1, Key::F1] {
        g.key(k);
    }
    let f = img(&g);
    assert_eq!(count(&f, (0, 320), (0, 240), Code::KEY), 0, "no FPGA layer shows through");
}

/// A Type ARB<n> preview draws the table of slot n (a rising ramp: the curve climbs left to right
/// in each of the two periods), and the note "No table loaded" while the table holds another slot
/// or none.
#[test]
fn file_preview_draws_the_loaded_table_or_a_note() {
    use scope_core::gen::{FULL, TABLE_LEN, TablePreview};
    let mut g = Rig::new();
    g.s = generator_on(Kind::Arb, 1_000_000_000, FILE_3);
    let v = view(&g.s, &g.ui);
    let curve = |img: &crate::Image, x: i32| {
        (PREVIEW.y0..=PREVIEW.y1)
            .filter(|&y| img.get(x as usize, y as usize) == GREEN)
            .collect::<std::vec::Vec<_>>()
    };
    let none = TablePreview::new();
    let img = crate::tests::image(|f| draw_with(f, &v, &none));
    assert!((PREVIEW.x0..=PREVIEW.x1).all(|x| curve(&img, x).is_empty()), "no table: no curve");
    let note_ink = |img: &crate::Image| {
        count(img, (PREVIEW.x0, PREVIEW.x1 + 1), (PREVIEW.y0, PREVIEW.y1 + 1), GREY2) > 0
    };
    assert!(note_ink(&img), "no table: the note");
    let mut t = TablePreview::new();
    for i in 0..TABLE_LEN {
        t.sample(i, (i as u32 * u32::from(FULL) / (TABLE_LEN as u32 - 1)) as u16);
    }
    t.done(2);
    let img = crate::tests::image(|f| draw_with(f, &v, &t));
    assert!(
        (PREVIEW.x0..=PREVIEW.x1).all(|x| curve(&img, x).is_empty()),
        "another slot's table: no curve"
    );
    t.done(3);
    let img = crate::tests::image(|f| draw_with(f, &v, &t));
    assert!(!note_ink(&img), "the table of slot 3: no note");
    let top = |x: i32| *curve(&img, x).first().unwrap();
    let (a, b) = (PREVIEW.x0, PREVIEW.x0 + 149);
    assert!(
        top(a) > top(PREVIEW.x0 + 75) && top(PREVIEW.x0 + 75) > top(b),
        "the ramp climbs over one period"
    );
    assert!(top(PREVIEW.x0 + 152) > top(PREVIEW.x0 + 225), "and again over the second");
    let curve_top =
        crate::gen_screen::page::CURVE_BOTTOM - crate::gen_screen::page::PREVIEW_H as i32;
    assert!(
        top(a) >= crate::gen_screen::page::CURVE_BOTTOM - 4 && top(b) <= curve_top + 6,
        "from the bottom to the top of the curve rows"
    );
    // a built-in shape ignores the table
    g.set_kind(Kind::Sine);
    let v = view(&g.s, &g.ui);
    let img = crate::tests::image(|f| draw_with(f, &v, &none));
    assert!(
        !note_ink(&img) && !curve(&img, PREVIEW.x0 + 10).is_empty(),
        "Sine draws the sine, no note"
    );
}

#[test]
fn preview_curve_in_the_box() {
    let f = img(&Rig::new());
    assert_eq!(f.get(PREVIEW.x0 as usize, PREVIEW.y0 as usize), SURFACE);
    let rows: std::vec::Vec<i32> = (PREVIEW.y0..=PREVIEW.y1)
        .filter(|&y| count(&f, (PREVIEW.x0, PREVIEW.x1 + 1), (y, y + 1), GREEN) > 0)
        .collect();
    let (top, bottom) = (*rows.first().unwrap(), *rows.last().unwrap());
    assert!(
        (30..=31).contains(&top) && bottom == 91,
        "sine rows 30..=90 (+1 below): {top}..={bottom}"
    );
}

/// Six rows (Pulse: 6 shape rows + Mod), each selected in turn: the SURFACE_HI row with the GREEN
/// bar, and the digit underline (rows y + 15..y + 16) under the char at the cursor index k, for
/// every k the Left key reaches.
#[test]
fn six_rows_with_the_underline_at_cursor_k() {
    let mut g = pulse();
    assert_eq!(vw(&g).n_rows(), 6);
    for i in 0..6 {
        let v = vw(&g);
        assert_eq!(v.sel(), i);
        let (y, _) = row_rows(i);
        let f = img(&g);
        assert_eq!(
            (f.get(ROW_COLS.1 as usize, y as usize), f.get(11, y as usize)),
            (SURFACE_HI, GREEN),
            "row {i}"
        );
        let field = g.field();
        let mut seen = std::vec::Vec::new();
        for _ in 0..12 {
            let (t, k) = g.value_text(field);
            let Some(k) = k else { break };
            if seen.contains(&k) {
                break;
            }
            seen.push(k);
            let s = t.as_str();
            let x = VALUE_X + FACE_M.width(&s[..k]);
            let w = FACE_M.width(&s[k..k + 1]);
            let f = img(&g);
            let ul = |x: i32| {
                f.get(x as usize, (y + 15) as usize) == Code::WHITE
                    && f.get(x as usize, (y + 16) as usize) == Code::WHITE
            };
            assert!(ul(x) && ul(x + w - 1), "row {i} {s:?} k {k}: underline x {x}..{}", x + w - 1);
            assert!(!ul(x - 1) && !ul(x + w), "row {i} {s:?} k {k}: one glyph wide");
            g.key(Key::Left);
        }
        assert!(!seen.is_empty(), "row {i} has a cursor");
        g.key(Key::F4);
    }
}

#[test]
fn power_symbol_from_the_view() {
    let g = Rig::new();
    let p = PowerShown { external: true, battery_bars: Some(3), ..PowerShown::default() };
    let f = crate::tests::image(|b| draw(b, &view(&g.s, &g.ui).with_power(p)));
    assert_eq!(f.get(290, 4), Code::WHITE, "USB plug");
    assert_eq!(f.get(298, 7), GREEN, "first bar");
    assert_eq!(img(&g).get(290, 4), GROUND, "no power state: no plug");
}

/// Every band (the fw's `view_in` + `draw_cached`) drawn into a band buffer full of junk equals the
/// full draw.
#[test]
fn band_draw_equals_full_draw() {
    let mut g = pulse();
    g.ui.set_note(crate::gen_screen::GenNote::OtherImage);
    g.select(Row::Mod);
    let p = PowerShown { external: true, battery_bars: Some(2), ..PowerShown::default() };
    let mut cache = PreviewCache::EMPTY;
    cache.update(&g.s);
    let table = scope_core::gen::TablePreview::new();
    let full = crate::tests::image(|b| draw(b, &view(&g.s, &g.ui).with_power(p)));
    for b in 0..crate::BANDS {
        let mut f = Box::new(crate::Frame::new());
        f.begin(b);
        for y in f.y0()..f.y0() + crate::BAND_ROWS {
            for x in 0..crate::WIDTH {
                f.set(x, y, Code::new(((x * 7 + y * 3) % 16) as u8));
            }
        }
        let v = view_in(&g.s, &g.ui, &f, false).with_power(p);
        draw_cached(&mut f, &v, &table, &cache, crate::band_work::Direct);
        for y in f.y0()..f.y0() + crate::BAND_ROWS {
            for x in 0..crate::WIDTH {
                assert_eq!(f.get(x, y), full.get(x, y), "band {b} pixel ({x}, {y})");
            }
        }
    }
}

/// One GEN slot of the slot-fit record: the face the slot is drawn in, its room, and per text shape
/// (digits as #) the widest instance with the context it came from (the chrome form of
/// `chrome_tests::slot_fit_records_overflows`).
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
    fn new(list: &[(&'static str, &'static crate::face::PFont, i32)]) -> FitSlots {
        FitSlots {
            s: list
                .iter()
                .map(|&(name, face, room)| FitSlot { name, face, room, shapes: Default::default() })
                .collect(),
            n: 0,
        }
    }
    fn put(&mut self, k: usize, text: &str, ctx: &dyn Fn() -> std::string::String) {
        let w = self.s[k].face.width(text);
        self.put_w(k, text, w, ctx);
    }
    /// `text` of measured width `w` (a slot shared by two faces measures itself).
    fn put_w(&mut self, k: usize, text: &str, w: i32, ctx: &dyn Fn() -> std::string::String) {
        // A glyphless character or a touching pair panics (a width over the room is only recorded)
        crate::face_clean::assert_text(self.s[k].face, text);
        self.record(k, text, w, ctx);
    }
    /// A row value: the number in the M face and the prefix + unit in the S face (`value_split`),
    /// each part asserted in its own face, the width the sum of both.
    fn put_value(&mut self, k: usize, text: &str, ctx: &dyn Fn() -> std::string::String) {
        let (number, unit) = value_split(text);
        crate::face_clean::assert_text(FACE_M, number);
        crate::face_clean::assert_text(FACE_S, unit);
        self.record(k, text, FACE_M.width(number) + FACE_S.width(unit), ctx);
    }
    fn record(&mut self, k: usize, text: &str, w: i32, ctx: &dyn Fn() -> std::string::String) {
        self.n += 1;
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
    /// The chrome form: one line per slot, then one line per overflowing shape, then the count.
    fn report(&self, tag: &str, t0: std::time::Instant) -> usize {
        let mut n = 0;
        for s in &self.s {
            let widest = s.shapes.values().map(|v| v.0).max().unwrap_or(0);
            std::println!(
                "SLOT-FIT {tag} {} room {} widest {} shapes {}",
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
        std::println!(
            "SLOT-FIT {tag} instances {} elapsed {} ms",
            self.n,
            t0.elapsed().as_millis()
        );
        n
    }
}

/// Repdigits 1..=9 of every digit count 1..=`digits` (the values of a field from its lowest digit
/// to its highest), `neg` also negated, plus 0 and the two far values the setters clamp to the
/// field's limits.
fn fit_values(digits: u32, neg: bool) -> std::vec::Vec<i64> {
    let mut v = std::vec![0i64, 1 << 50, -(1 << 50)];
    for d in 1..=digits {
        for k in 1..=9i64 {
            let r = k * (10i64.pow(d) - 1) / 9;
            v.push(r);
            if neg {
                v.push(-r);
            }
        }
    }
    v
}

/// Selection `sel`, alternate bits `alt` (0xFF = every row on its F2 field), window at the top.
fn fit_at(g: &mut Rig, sel: u8, alt: u8) {
    let mut st = g.ui.state();
    (st.sel, st.alt, st.scroll) = (sel, alt, 0);
    g.ui.set_state(&st);
}

/// The visible row `sel` points at: (label, value).
fn fit_cell(g: &Rig) -> (std::string::String, std::string::String) {
    let v = vw(g);
    let (l, t) = v.row(v.sel());
    (l.into(), t.into())
}

/// The rows of the list: the first index whose row repeats the one before (`row` clamps).
fn fit_rows(g: &Rig) -> u8 {
    let mut h = *g;
    let mut prev = None;
    for i in 0..16u8 {
        h.sel_for_test(i);
        let r = h.ui.row(&h.s);
        if prev == Some(r) {
            return i;
        }
        prev = Some(r);
    }
    16
}

/// The page's view of the numeric modulation fields (`ModField`): the rows, and the digits of
/// `gen_screen::rows::mod_spec`.
struct FitM;

impl FitM {
    /// `mod_field`.
    fn of(r: Row, alt: bool) -> Option<ModField> {
        Some(match (r, alt) {
            (Row::Stop, false) => ModField::Stop,
            (Row::Stop, true) => ModField::Time,
            (Row::Depth, false) => ModField::Depth,
            (Row::Deviation, false) => ModField::Dev,
            (Row::Depth | Row::Deviation, true) => ModField::Rate,
            (Row::Cycles, false) => ModField::Cycles,
            (Row::Cycles, true) => ModField::Period,
            _ => return None,
        })
    }
    /// (nibble count of the cursor = max_e - min_e, digits of the stored value, F2 partner) per
    /// `mod_spec`.
    fn range(m: ModField) -> (u8, u32, bool) {
        match m {
            ModField::Stop | ModField::Dev => (7, 9, false),
            ModField::Time | ModField::Rate => (5, 7, true),
            ModField::Depth => (3, 4, false),
            ModField::Cycles => (4, 6, false),
            ModField::Period => (7, 11, true),
        }
    }
    /// The setter of a key step (Dev capped by the carrier).
    fn set(m: ModField, s: &mut scope_core::gen_settings::GenSettings, v: i64) {
        let lim = scope_core::gen_settings::GenMod::dev_limit_hz(s.f_uhz(), s.shape().max_uhz());
        s.set_mod(m, if m == ModField::Dev { v.min(i64::from(lim)) } else { v });
    }
}

/// The limit of a record without flatness: the amplitude limit `oc` (mV) at every frequency, the
/// top band's noise scale that of the sample record (369 uV per code) as far as the gain word holds
/// it.
fn flat_limit(oc: u32) -> scope_core::gen::FlatLimit {
    let top = scope_core::gen::Band {
        word: 0,
        lo_mv: 501,
        lo_gain: 0,
        hi_mv: oc as u16,
        hi_gain: (4000 * oc / 369).min(0xFFFF) as u16,
    };
    scope_core::gen::GenCal {
        bands: [top; 5],
        n_bands: 2,
        flat_mode: 1,
        flat: [0; 7],
        line: [0; 4],
    }
    .flat_limit()
}

/// The Noise row's value of every level, both loads, the low and the top amplitude band.
fn put_noise_values(sl: &mut FitSlots, g: &Rig, kind: &str, oc: u32) {
    const BIG: i64 = 1 << 50;
    for (hz, ampl) in [(false, 10), (true, 10), (false, BIG), (true, BIG)] {
        for level in 0..=7 {
            let mut h = *g;
            h.s.set_high_z(hz);
            h.s.set(Field::Ampl, ampl);
            h.s.set_noise(level);
            let (_, val) = fit_cell(&h);
            sl.put_value(1, &val, &|| {
                std::format!("{kind} Noise {level} hz {hz} ampl {ampl} oc {oc}")
            });
        }
    }
}

/// A rig of shape `k` with the modulation mode `mode`, a flat limit for `oc` and nothing else set.
fn fit_base(k: Kind, mode: ModMode, oc: u32) -> Rig {
    let mut g = Rig::new();
    g.ui.set_kind(&mut g.s, k);
    g.s.set_limit(flat_limit(oc));
    g.s.set_mod_mode(mode);
    g
}

/// The prep per field: Period max before Width / Rise / Fall; High Z + offset 0 before Ampl; Low at
/// its floor for High, High at its ceiling for Low; the amplitude at its floor for Offset.
fn prep_field(g: &mut Rig, f: Field) {
    const BIG: i64 = 1 << 50;
    match f {
        Field::Ampl => {
            g.s.set_high_z(true);
            g.s.set(Field::Offset, 0);
        }
        Field::High => {
            g.s.set_high_z(true);
            g.s.set(Field::Low, -BIG);
        }
        Field::Low => {
            g.s.set_high_z(true);
            g.s.set(Field::High, BIG);
        }
        Field::Offset => {
            g.s.set_high_z(true);
            g.s.set(Field::Ampl, 10);
        }
        Field::Width | Field::Rise | Field::Fall => {
            g.s.set(Field::Period, BIG);
        }
        Field::Ohm => g.s.set_high_z(false),
        _ => {}
    }
}

#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one \
              case does not silently change the other"
)]
/// The stored digits and the sign per shape field (`gen_screen::spec`: base, max_e).
fn field_digits(f: Field) -> Option<(u32, bool)> {
    match f {
        Field::Freq => Some((15, false)),
        Field::Period => Some((11, false)),
        Field::Ampl | Field::High | Field::Low | Field::Offset => Some((6, true)),
        Field::Symmetry | Field::Duty => Some((4, false)),
        Field::Width | Field::Rise | Field::Fall => Some((11, false)),
        Field::Ohm => Some((6, false)),
        Field::Type | Field::HighZ => None,
    }
}

/// Slots 0..4 of every shape row, modulation off: label, value at every cursor digit, title and
/// tray, with F2 alt on and off; the Type row names and the Noise row values.
fn put_shape_rows(sl: &mut FitSlots) {
    use scope_core::gen_settings::TYPE_COUNT;
    // 1. Shape rows, modulation off, every shape, alt on / off, max_oc 5000 and (mV rows
    //    only) 10000.
    for k in Kind::ALL {
        for oc in [5000u32, 10000] {
            for alt in [0u8, 0xFF] {
                let g0 = fit_base(k, ModMode::Off, oc);
                let mut at0 = g0;
                fit_at(&mut at0, 0, alt);
                for sel in 0..fit_rows(&at0) {
                    let mut g = g0;
                    fit_at(&mut g, sel, alt);
                    let row = g.ui.row(&g.s);
                    // A modulation row has no `Field`: walked like the Type row.
                    let f = g.ui.field_of(&g.s, row).unwrap_or(Field::Type);
                    let mv = matches!(f, Field::Ampl | Field::High | Field::Low | Field::Offset);
                    if row == Row::Noise {
                        put_noise_values(sl, &g, k.name(), oc);
                    }
                    if oc != 5000 && !mv {
                        continue;
                    }
                    let ctx = |extra: &str| {
                        std::format!("{} {:?} alt {} oc {} {}", k.name(), row, alt != 0, oc, extra)
                    };
                    let (label, _) = fit_cell(&g);
                    sl.put(0, &label, &|| ctx("label"));
                    let v = vw(&g);
                    sl.put(2, v.title(), &|| ctx("title"));
                    if let Some(a) = v.alternate() {
                        sl.put(3, a, &|| ctx("tray"));
                    }
                    let Some((digits, neg)) = field_digits(f) else {
                        // Type: every name (row value and the title "Arb <type>"); the Load row's
                        // High Z is listed below.
                        if f == Field::Type {
                            for t in 0..TYPE_COUNT as i64 {
                                let mut h = g;
                                h.s.set(Field::Type, t);
                                let (_, val) = fit_cell(&h);
                                sl.put_value(1, &val, &|| ctx(&std::format!("Type {t}")));
                                sl.put(2, vw(&h).title(), &|| ctx(&std::format!("Type {t} title")));
                            }
                        }
                        continue;
                    };
                    let mut seen = std::vec::Vec::new();
                    for v in fit_values(digits, neg) {
                        let mut h = g;
                        prep_field(&mut h, f);
                        h.s.set(f, v);
                        let got = h.s.get(f);
                        if seen.contains(&got) {
                            continue;
                        }
                        seen.push(got);
                        // The cursor digits the field takes (the clamp of `GenUi::cursor`).
                        let mut cur: std::vec::Vec<i32> = std::vec::Vec::new();
                        for e in -10..=10i8 {
                            let mut st = h.ui.state();
                            st.digit[f as usize] = e;
                            h.ui.set_state(&st);
                            let c = h.cursor(f).unwrap_or(0);
                            if cur.last() != Some(&c) {
                                cur.push(c);
                                let (_, val) = fit_cell(&h);
                                sl.put_value(1, &val, &|| {
                                    ctx(&std::format!("{f:?} v {got} cursor 1e{c}"))
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The fixed tray texts, the Load row's High Z, the output notes and the title + note texts against
/// the shared top-bar span.
fn put_tray_load_and_notes(sl: &mut FitSlots) {
    use crate::face::{FACE_M, FACE_S};
    use scope_core::gen_settings::{TYPE_COUNT, type_name};
    // The gap between the title and the right-aligned note: one FACE_S space.
    let gap = FACE_S.width(" ");
    // The fixed tray texts: the F2 title and the one-line F3 / F4 actions.
    for t in [TRAY_ALTERNATE_TITLE, TRAY_PREV_ROW, TRAY_NEXT_ROW] {
        sl.put(3, t, &|| std::format!("tray {t}"));
    }
    // 2. The Load row's High Z, the Ohm row at both ends is above; the output notes.
    {
        let mut g = fit_base(Kind::Sine, ModMode::Off, 5000);
        g.s.set_high_z(true);
        fit_at(&mut g, 3, 0);
        let (l, val) = fit_cell(&g);
        sl.put(0, &l, &|| "High Z load label".into());
        sl.put_value(1, &val, &|| "High Z".into());
    }
    // the texts of `GenNote::ALL` themselves
    let notes: std::vec::Vec<_> = (crate::gen_screen::GenNote::ALL.iter())
        .map(|n| (n.text(), "real"))
        .filter(|t| !t.0.is_empty())
        .collect();
    for &(n, kind) in &notes {
        sl.put(4, n, &|| std::format!("{kind} note"));
    }
    // The title (longest per shape: every Arb type, the others) + each note + the gap against the
    // shared span.
    let mut titles: std::vec::Vec<std::string::String> =
        Kind::ALL.iter().map(|k| k.name().into()).collect();
    for t in 0..TYPE_COUNT as u8 {
        titles.push(std::format!("{} {}", Kind::Arb.name(), type_name(t)));
    }
    for t in &titles {
        for &(n, kind) in &notes {
            let w = FACE_M.width(t) + FACE_S.width(n) + gap;
            sl.put_w(5, &std::format!("{t} | {n}"), w, &|| std::format!("{kind} note"));
        }
    }
}

/// The modulation rows: every mode with Sine and the lowest-limit shape (the Dev cap, the burst
/// minimum period move with it).
fn put_modulation_rows(sl: &mut FitSlots) {
    // 3. Modulation rows: every mode with Sine and the lowest-limit shape (the Dev cap, the burst
    //    minimum period move with it).
    let low = Kind::ALL
        .iter()
        .copied()
        .min_by_key(|&k| fit_base(k, ModMode::Off, 5000).s.shape().max_uhz())
        .unwrap();
    std::println!(
        "SLOT-FIT gen modulation low-limit shape {} top {} uHz",
        low.name(),
        fit_base(low, ModMode::Off, 5000).s.shape().max_uhz()
    );
    for k in [Kind::Sine, low] {
        for mode in ModMode::ALL {
            for alt in [0u8, 0xFF] {
                let g0 = fit_base(k, mode, 5000);
                let mut at0 = g0;
                fit_at(&mut at0, 0, alt);
                for sel in 0..fit_rows(&at0) {
                    let mut g = g0;
                    fit_at(&mut g, sel, alt);
                    let row = g.ui.row(&g.s);
                    let ctx = |extra: &str| {
                        std::format!(
                            "{} {} {:?} alt {} {}",
                            k.name(),
                            mode.name(),
                            row,
                            alt != 0,
                            extra
                        )
                    };
                    let (label, val) = fit_cell(&g);
                    sl.put(0, &label, &|| ctx("label"));
                    let v = vw(&g);
                    sl.put(2, v.title(), &|| ctx("title"));
                    if let Some(a) = v.alternate() {
                        sl.put(3, a, &|| ctx("tray"));
                    }
                    let Some(m) = FitM::of(row, alt != 0) else {
                        // Mod (the mode name) and Spacing (Lin / Log).
                        sl.put_value(1, &val, &|| ctx("text"));
                        if row == Row::Spacing {
                            let mut h = g;
                            h.s.set_mod_log(true);
                            sl.put_value(1, &fit_cell(&h).1, &|| ctx("Log"));
                        }
                        continue;
                    };
                    let (nibs, digits, _) = FitM::range(m);
                    let mut seen = std::vec::Vec::new();
                    for v in fit_values(digits, false) {
                        let mut h = g;
                        if m == ModField::Dev {
                            // The carrier at the middle of its range keeps the largest deviation.
                            let top = h.s.shape().max_uhz() as i64;
                            h.s.set(Field::Freq, top / 2);
                        }
                        FitM::set(m, &mut h.s, v);
                        let got = h.s.modulation().get(m);
                        if seen.contains(&got) {
                            continue;
                        }
                        seen.push(got);
                        for n in 0..=nibs {
                            let mut st = h.ui.state();
                            let b = (mode as usize).saturating_sub(1).min(3);
                            let sh = if FitM::range(m).2 { 4 } else { 0 };
                            st.mdig[b] = st.mdig[b] & !(15 << sh) | n << sh;
                            h.ui.set_state(&st);
                            sl.put_value(1, &fit_cell(&h).1, &|| {
                                ctx(&std::format!("{m:?} v {got} nibble {n}"))
                            });
                        }
                    }
                    // Burst Period "Manual".
                    if m == ModField::Period {
                        let mut h = g;
                        h.s.set_mod_manual(true);
                        sl.put_value(1, &fit_cell(&h).1, &|| ctx("Manual"));
                    }
                }
            }
        }
    }
}

/// Asserts 0 overflows (the printed list stays for `--nocapture`): the widest text each GEN slot
/// can show, against its room (label x 16..119, value x 120..299 before the scroll marks, title x
/// 108..286 before the power icons, tray cell 78, note x 102..284; the title and the note share the
/// top-bar span x 108..284). Every row of every shape (modulation off) and of every modulation mode
/// (Sine and the lowest-limit shape) with F2 alt on / off shows every value (repdigits 1..9 of each
/// digit count, both signs, the limits) at every cursor digit; plus the non-numeric texts. Run with
/// `--nocapture` to read the list.
#[test]
fn slot_fit_list() {
    use crate::face::{FACE_M, FACE_S};
    let t0 = std::time::Instant::now();
    let mut sl = FitSlots::new(&[
        ("gen label x16..119", FACE_S, 104),
        ("gen value x120..299", FACE_M, 180),
        ("gen title x108..286", FACE_M, 179),
        ("gen tray cell", FACE_S, 78),
        ("gen note x102..284", FACE_S, 182),
        ("gen title+note x108..284", FACE_M, 177),
    ]);
    put_shape_rows(&mut sl);
    put_tray_load_and_notes(&mut sl);
    put_modulation_rows(&mut sl);
    assert_eq!(
        sl.report("gen", t0),
        0,
        "every GEN slot text fits its room (title + real notes in x 108..284)"
    );
}

/// While a menu is open over the GEN page no row is drawn under the tab chip (rows 184..195, x 11
/// ..= `tab_box_x1`) or in the status rows below it (196..214): the window shows `MENU_ROWS` rows,
/// keeps the selected one (set before the menu opens: the overlay swallows the row keys), puts the
/// "v" mark on its last row, and the closed frame comes back unchanged. Every shape, Mod off and
/// the Sweep rows (the longest list).
#[test]
fn open_menu_draws_no_gen_row_under_the_tab() {
    use crate::fixture::Fixture;
    use crate::screen::{self, Overlay, Page};
    use scope_core::gen_settings::ModMode;
    let from = row_rows(page::MENU_ROWS).0;
    assert_eq!(page::MENU_ROWS, 4, "fresh look: rows 0..3 end at row 171, row 4 would reach 188");
    for kind in Kind::ALL {
        for mode in [ModMode::Off, ModMode::Sweep] {
            for last in [true, false] {
                let mut g = Rig::new();
                g.s.set_kind(kind);
                g.s.set_mod_mode(mode);
                if last {
                    press(&mut g, Key::F3, 1); // previous row from the first wraps to the last
                }
                let ctx = std::format!("{kind:?} {mode:?} last row {last}");
                let (fx, mut m) = (
                    Fixture { gen: g.s, gen_ui: g.ui, ..Fixture::default() },
                    crate::menu_harness::Menu::default(),
                );
                let shot = |m: &crate::menu_harness::Menu| {
                    crate::tests::image(|b| {
                        screen::draw(
                            b,
                            &fx.screen(Page::Gen, &m.menu, &m.user, Overlay::None),
                            false,
                        );
                    })
                };
                let closed = shot(&m);
                assert_eq!(
                    m.overlay_key(crate::menu::Key::System, 0, true),
                    crate::menu::Event::Redraw,
                    "{ctx}"
                );
                assert!(m.is_open(), "{ctx}");
                let open = shot(&m);
                assert!(closed.as_bytes() != open.as_bytes(), "{ctx}: the menu changes the frame");
                // the chip box: from x 11 along its top row (SURFACE fill, contiguous) to its right
                // edge
                let tab_end = (11..crate::WIDTH as i32)
                    .take_while(|&x| open.get(x as usize, 184) != GROUND)
                    .last()
                    .expect("tab chip");
                assert!((40..120).contains(&tab_end), "{ctx}: chip box right edge {tab_end}");
                for y in from..=214 {
                    for x in 0..crate::WIDTH as i32 {
                        let under_chip = (184..=195).contains(&y) && (11..=tab_end).contains(&x);
                        if !under_chip {
                            assert_eq!(
                                open.get(x as usize, y as usize),
                                GROUND,
                                "{ctx}: ({x}, {y}) is not GROUND"
                            );
                        }
                    }
                }
                // DC has two rows (Offset, Load): its last row is row 1, and no row hides below the
                // window
                let sel = row_rows(if last {
                    if kind == Kind::Dc { 1 } else { page::MENU_ROWS - 1 }
                } else {
                    0
                });
                assert!(
                    count(&open, (ROW_COLS.0, ROW_COLS.1 + 1), (sel.0, sel.1 + 1), SURFACE_HI)
                        > 1000,
                    "{ctx}: the selected row is drawn"
                );
                let mark = row_rows(page::MENU_ROWS - 1);
                assert_eq!(
                    count(&open, (MARK_X, 310), (mark.0, mark.1 + 1), GREY2) > 0,
                    !last && kind != Kind::Dc,
                    "{ctx}: v on the last visible row"
                );
                m.menu.close();
                let back = shot(&m);
                assert!(
                    closed.as_bytes() == back.as_bytes(),
                    "{ctx}: the closed frame is restored"
                );
            }
        }
    }
}
