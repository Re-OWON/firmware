//! Tests pinning the geometry and colours of the main-screen chrome (test code only, see `lib.rs`).

extern crate std;
use crate::face::{FACE_M, FACE_S};
use crate::tests::image;
use crate::*;
use scope_core::channel::ChannelId;
use scope_core::timebase::Tb;
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

/// Roll: no trigger position markers in roll (look geometry: probe time triangle tip (col, 24),
/// memory-bar tick tip row 6).
#[test]
fn roll_hides_the_trigger_markers() {
    use crate::main_screen::{MainView, REFERENCE_VIEW, draw};
    let on = image(|b| draw(b, &REFERENCE_VIEW));
    let off = image(|b| draw(b, &MainView { trig_pos_shown: false, ..REFERENCE_VIEW }));
    let (t, k) = (REFERENCE_VIEW.trig_time_col as usize, REFERENCE_VIEW.trig_col_bar as usize);
    assert_eq!(on.get(t, 24), carbon::ORANGE);
    assert_eq!(on.get(k, 6), carbon::ORANGE);
    assert_ne!(off.get(t, 24), carbon::ORANGE);
    assert_ne!(off.get(k, 6), carbon::ORANGE);
    // The edge icon's arrowhead sits on the vertical (TRIG cell: icon at (244, 226); rising rows
    // y+3 / y+4 / y+5 of widths 1 / 3 / 5, falling mirrored): col 245 = x+1 is inked on row y+5
    // rising, row y+4 falling
    let falling = image(|b| draw(b, &MainView { rising: false, ..REFERENCE_VIEW }));
    // The edge icon is in the trigger source colour (REFERENCE_VIEW: CH1), not ORANGE
    assert_eq!(
        (falling.get(245, 230), falling.get(245, 231)),
        (carbon::CH1, carbon::GROUND),
        "falling arrowhead"
    );
    assert_eq!(
        (on.get(245, 230), on.get(245, 231)),
        (carbon::GROUND, carbon::CH1),
        "rising arrowhead"
    );
    // The WAIT pill (REFERENCE_VIEW) is outlined: ORANGE border, cut corners, GROUND inside
    for (x, y) in [(2, 9), (41, 9), (20, 2)] {
        assert_eq!(on.get(x, y), carbon::ORANGE, "wait pill border ({x}, {y})");
    }
    for (x, y) in [(2, 2), (41, 16), (3, 3)] {
        assert_eq!(on.get(x, y), carbon::GROUND, "wait pill corner / inside ({x}, {y})");
    }
}

/// Focus in the fresh look: the focused status cell body is filled with its identity colour, the
/// others stay GROUND; HOR / TRIG focus also chip the delay (identity colour).
#[test]
fn focus_fills_exactly_its_cell() {
    use crate::fixture::focus_demo;
    use scope_core::focus::Focus;
    // one body pixel without text per cell (x0 + 76, row 238) and the delay chip (227, 3)
    let probe = |f: Focus| {
        let img = image(|b| focus_demo(b, f));
        ([1usize, 81, 161, 241].map(|x0| img.get(x0 + 76, 238)), img.get(227, 3))
    };
    let g = carbon::GROUND;
    assert_eq!(
        probe(Focus::Channel(scope_core::channel::ChannelId::Ch1)),
        ([carbon::CH1, g, g, g], g)
    );
    assert_eq!(
        probe(Focus::Channel(scope_core::channel::ChannelId::Ch2)),
        ([g, carbon::CH2, g, g], g)
    );
    assert_eq!(probe(Focus::Fft), ([g, carbon::CH2, g, g], g));
    assert_eq!(probe(Focus::Horizontal), ([g, g, carbon::GREY2, g], carbon::GREY2));
    assert_eq!(probe(Focus::Trigger), ([g, g, g, carbon::ORANGE], carbon::ORANGE));
    assert_eq!(probe(Focus::Cursor), ([g, g, g, g], g));
    // One focus colour per cell role, the focused cell body (cell 2 HOR, cell 3 TRIG) == its delay
    // chip
    for (f, cell) in [(Focus::Horizontal, 2), (Focus::Trigger, 3)] {
        let (bodies, chip) = probe(f);
        assert_eq!(bodies[cell], chip, "{f:?}: focused cell body == delay chip");
    }
    // The focused CH cell keeps its tag in the identity colour on a GROUND box (cols x0+2..=x0+10,
    // rows y0+4..=y0+16, x0 = 1, y0 = 221), the value stays black; the tag ink of "1" / "2" / "M"
    // is centred inside the box with one blank box column each side (cols x0+3..=x0+9)
    let img = image(|b| focus_demo(b, Focus::Channel(scope_core::channel::ChannelId::Ch1)));
    assert_eq!(img.get(1 + 2, 221 + 4), g, "tag box corner");
    let tag_ink = (1 + 2..=1 + 10)
        .flat_map(|x| (221 + 4..=221 + 16).map(move |y| (x, y)))
        .filter(|&(x, y)| img.get(x, y) == carbon::CH1)
        .count();
    assert!(tag_ink >= 1, "CH1 tag ink inside the box");
    // The focused TRIG cell (x0 = 241) keeps its edge icon in the source colour on the same GROUND
    // box
    let img = image(|b| focus_demo(b, Focus::Trigger));
    assert_eq!(img.get(241 + 2, 221 + 4), g, "TRIG edge icon box corner");
    let icon_ink = (241 + 2..=241 + 10)
        .flat_map(|x| (221 + 4..=221 + 16).map(move |y| (x, y)))
        .filter(|&(x, y)| img.get(x, y) == carbon::CH1)
        .count();
    assert!(icon_ink >= 1, "CH1 edge icon ink inside the box");
    for tag in ["1", "2"] {
        let pen = crate::main_chrome::tab_tag_pen(crate::face::FACE_S, tag, (2, 10));
        let (lo, hi) = crate::main_chrome::ink_cols(crate::face::FACE_S, tag);
        assert!(
            pen + lo >= 3 && pen + hi <= 9,
            "tag {tag:?} ink {}..={} within x0+3..=x0+9",
            pen + lo,
            pen + hi
        );
    }
}

/// A slot of the fresh chrome and the shapes of the texts put into it.
struct Slot {
    name: &'static str,
    face: &'static crate::face::PFont,
    /// Pen start and last column of the slot (columns relative to the cell for the status cells, as
    /// the chrome draws them).
    lo: i32,
    hi: i32,
    /// Drawn through `main_chrome::value_text` (M number + S unit; the whole S text when that split
    /// overflows).
    split: bool,
    shapes: BTreeMap<String, (i32, String)>,
}

impl Slot {
    fn new(
        name: &'static str,
        face: &'static crate::face::PFont,
        lo: i32,
        hi: i32,
        split: bool,
    ) -> Slot {
        Slot { name, face, lo, hi, split, shapes: BTreeMap::new() }
    }

    /// `number` and `unit` as the formatter made them; a slot without the split holds the joined
    /// text.
    fn put(&mut self, number: &str, unit: &str) {
        let text = std::format!("{number}{unit}");
        // A glyphless character or a touching pair panics
        let w = if self.split {
            crate::face_clean::assert_text(FACE_M, number);
            if !unit.is_empty() {
                crate::face_clean::assert_text(FACE_S, unit);
            }
            let split = FACE_M.width(number) + FACE_S.width(unit);
            // wider than the slot: the whole text in S (`main_chrome::value_text`)
            if split > self.hi - self.lo + 1 { FACE_S.width(&text) } else { split }
        } else {
            crate::face_clean::assert_text(self.face, &text);
            self.face.width(&text)
        };
        let shape: String =
            text.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
        let e = self.shapes.entry(shape).or_insert((-1, String::new()));
        if w > e.0 {
            *e = (w, text);
        }
    }
}

/// The five slots of the fresh chrome in the order the fill functions use: scale, level, rate,
/// delay, timebase.
fn fresh_chrome_slots() -> [Slot; 5] {
    let (level_lo, level_hi) = crate::main_chrome::LEVEL_SLOT;
    let (scale_lo, hor_lo) = (crate::main_chrome::SCALE_X, crate::main_chrome::HOR_VALUE_X);
    [
        // the channel V/div scale ends before the coupling icon (x0+64)
        Slot::new(
            "scale x0+14..x0+63",
            FACE_M,
            scale_lo,
            scale_lo + crate::main_chrome::SCALE_ROOM - 1,
            true,
        ),
        Slot::new("level x0+12..x0+61", FACE_M, level_lo, level_hi, true),
        Slot::new("rate 46..97", FACE_S, 46, 97, false),
        Slot::new("delay 235..282", FACE_S, 235, 282, false),
        // the timebase ends at x0+60, clear of the "Sa" tag at x0+62
        Slot::new(
            "timebase x0+14..x0+60",
            FACE_M,
            hor_lo,
            hor_lo + crate::main_chrome::HOR_VALUE_ROOM - 1,
            true,
        ),
    ]
}

/// The number and unit of the chrome quantity of `v` x 10^`exp` `unit` (3 digits).
fn quantity3(v: i64, exp: i32, unit: &str) -> (String, String) {
    let mut q = crate::main_screen::QuantityBuf::new();
    let _ = crate::quantity::chrome_quantity(&mut q, v, exp, unit, 3);
    let q = q.view();
    (String::from(q.number), String::from(q.unit))
}

/// The scale slot (the probe-tip V/div, 1X and 10X) and the level slot (-250..=250 px of 25 per
/// division x V/div x probe, negative with its minus sign).
fn fill_scale_and_level(slots: &mut [Slot; 5]) {
    let vdivs: Vec<u64> = scope_core::fe::VDIV_UV.iter().map(|&v| u64::from(v)).collect();
    // scale: the probe-tip V/div (1X, 10X)
    for &v in &vdivs {
        for p in [1u64, 10] {
            let (number, unit) = quantity3((v * p) as i64, -6, "V");
            slots[0].put(&number, &unit);
        }
    }
    // trigger level: -250..=250 px (10 divisions each way: any on-screen level from any on-screen
    // position) of 25 per division x V/div x probe, negative with its minus sign
    for &v in &vdivs {
        for p in [1i64, 10] {
            for px in -250i64..=250 {
                let (number, unit) = quantity3(px * (v as i64) * p / 25, -6, "V");
                slots[1].put(&number, &unit);
            }
        }
    }
}

/// The sample rate slot: every used rate divider (the interleave index at twice the clock rate).
#[expect(
    clippy::manual_checked_ops,
    reason = "the test mirrors the production branch on a zero divisor to compute the expected \
              value; checked_div would restate the code under test with the same operation"
)]
fn fill_rate(slots: &mut [Slot; 5]) {
    use crate::quantity::chrome3;
    use crate::text::Text24;
    for i in 0..scope_core::acq::RATE_DIV.len() {
        let div = u64::from(scope_core::acq::RATE_DIV[i]);
        if div != 0 {
            let per_clk = if i as u8 == scope_core::acq::RATE_INTERLEAVE { 2 } else { 1 };
            let mut t = Text24::new();
            let _ = chrome3(&mut t, (125_000_000_000 * per_clk / div) as i64, -3, "Sa/s");
            slots[2].put(t.as_str(), "");
        }
    }
}

/// The trigger delay slot: the live formatter (`look_eng4`) over +-m x 10^e ps, m = 1..=9999, e =
/// 0..=14 (up to 1e18 ps).
fn fill_delay(slots: &mut [Slot; 5]) {
    use crate::quantity::look_eng4;
    use crate::text::Text24;
    for e in 0..=14u32 {
        for m in 1i64..=9999 {
            for sign in [1i64, -1] {
                let mut t = Text24::new();
                let _ = look_eng4(&mut t, sign * m * 10i64.pow(e), -12, "s");
                slots[3].put(t.as_str(), "");
            }
        }
    }
}

/// The timebase slot: every timebase label as `live` writes it, and its end at x0+60 at the latest.
fn fill_timebase(slots: &mut [Slot; 5]) {
    for label in Tb::ALL.map(Tb::label) {
        // the label as `live` writes it (`timebase_text`: the look's micro)
        let mut q = crate::main_screen::QuantityBuf::new();
        let _ = crate::quantity::timebase_quantity(&mut q, label);
        let crate::main_screen::Quantity { number, unit } = q.view();
        let l = std::format!("{number}{unit}");
        slots[4].put(number, unit);
        // The label starts at x0+14 and ends at x0+60 at the latest (the "Sa" tag sits at x0+62);
        // measured as drawn (M number + S unit)
        let end = crate::main_chrome::HOR_VALUE_X + FACE_M.width(number) + FACE_S.width(unit);
        assert!(end <= 60 + 1, "timebase label {l:?} ends at x0+{} > x0+60", end - 1);
    }
}

/// Prints the fit of every slot and every overflow, one per line; returns the number of overflows.
fn print_slot_fit(slots: &[Slot; 5]) -> u32 {
    let mut n = 0u32;
    for s in slots {
        let room = s.hi - s.lo + 1;
        let widest = s.shapes.values().map(|v| v.0).max().unwrap_or(0);
        std::println!(
            "SLOT-FIT {} room {} widest {} shapes {}",
            s.name,
            room,
            widest,
            s.shapes.len()
        );
        for (shape, (w, text)) in &s.shapes {
            if *w > room {
                n += 1;
                std::println!(
                    "SLOT-FIT overflow {} text {:?} shape {} width {} room {} over {}",
                    s.name,
                    text,
                    shape,
                    w,
                    room,
                    w - room
                );
            }
        }
    }
    n
}

/// Slot fit: the widest text of every formatted slot of the fresh chrome against its slot, measured
/// with the fresh-look face advances (`PFont::width`) over the full format range, as the chrome
/// draws it (the scale, level, timebase and Math scale: `main_chrome::value_text`, two tiers: M
/// number + S unit, whole S text; the unit is smaller than the number). Every overflow is printed
/// one per line (`cargo test -- --nocapture`), then the count is asserted
/// 0. One line per slot and text shape (digits shown as #): the widest instance of that shape.
#[test]
fn slot_fit_records_overflows() {
    let mut slots = fresh_chrome_slots();
    fill_scale_and_level(&mut slots);
    fill_rate(&mut slots);
    fill_delay(&mut slots);
    fill_timebase(&mut slots);
    let n = print_slot_fit(&slots);
    std::println!("SLOT-FIT overflows {n}");
    assert_eq!(n, 0, "SLOT-FIT overflows (see the SLOT-FIT overflow lines with --nocapture)");
}

/// The live input of the marker tests: CH1 and CH2 on at `pos`, trigger on `src` at `level` px, 10
/// V/div.
fn marker_input(pos: [i32; 2], src: usize, level: i32) -> crate::main_screen::LiveInput {
    use crate::main_screen::{Coupling, LiveChannel, LiveInput, PowerInput};
    let ch = |pos_px| LiveChannel {
        on: true,
        coupling: Coupling::Dc,
        vdiv_uv: 10_000_000,
        amp: false,
        pos_px,
    };
    LiveInput {
        acq_mode: scope_core::setup::AcqMode::Sample,
        acq_lp: false,
        ets: scope_core::hold::EtsState::Off,
        running: true,
        status: crate::main_screen::Status::Auto,
        roll: false,
        tb_label: "500us",
        ch: [ch(pos[0]), ch(pos[1])],
        rate_milli_sps: 250_000_000,
        trig_source: ChannelId::of(src == 1),
        rising: true,
        trig_level_px: level,
        trig_ac: false,
        trig_mean_px: 0,
        focus: scope_core::focus::Focus::Channel(scope_core::channel::ChannelId::Ch1),
        h_pos_ps: 0,
        tb_ps: 500_000_000,
        record: crate::main_screen::RecordWindow {
            samples: 4000,
            first: 499,
            shown: 3000,
            trig: 2000,
        },
        power: PowerInput { battery_bars: Some(2), external: false, low_battery_off: false },
    }
}

/// Marker clamp: through `main_screen::live` + `draw`, every channel position and the trigger level
/// at both clamp ends (top and bottom, either trigger source): no zero or level marker pixel in the
/// marker columns (0..=9, 311..=319) outside the plot rows 19..=220, and the marker reaches the
/// clamp end (its tab on the first / last trace row). Marker pixels = the pixels that differ from
/// the same view with every marker at the screen centre.
#[test]
fn markers_stay_in_the_plot_at_both_clamp_ends() {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    use crate::draw::KEY_AREA;
    use crate::main_screen::{LiveText, MainView, TextBlocks, draw, live};
    const FAR: i32 = 10_000;
    let mut t = LiveText::new();
    let mut checked = 0;
    for pos0 in [-FAR, FAR] {
        for pos1 in [-FAR, FAR] {
            for src in 0..2usize {
                for level in [-2 * FAR, 2 * FAR] {
                    let v = live(&marker_input([pos0, pos1], src, level), &mut t, TextBlocks::ALL);
                    let mut centred = MainView { trig_level_row: 120, ..v };
                    for ch in &mut centred.ch {
                        ch.zero_row = 120;
                    }
                    let (img, reference) = (image(|b| draw(b, &v)), image(|b| draw(b, &centred)));
                    for x in (0..=9).chain(311..=319) {
                        for y in (0..KEY_AREA.y0).chain(KEY_AREA.y1 + 1..240) {
                            assert_eq!(
                                img.get(x as usize, y as usize),
                                reference.get(x as usize, y as usize),
                                "marker pixel ({x}, {y}) outside the plot: pos {pos0} {pos1} src {src} level {level}"
                            );
                        }
                    }
                    // each marker's tab reaches its clamp end: CH zero tab col 0, level tab col 319
                    let end = |p: i32| if p > 0 { ROW_MIN } else { ROW_MAX };
                    // (both at the same end: the tabs stack, CH1 above CH2, so the outer tab
                    // reaches the end and the other sits one tab pitch inside it)
                    let pitch = 2 * crate::main_chrome::ZERO_MARKER_HALF + 1;
                    let (row0, row1) = match (pos0 == pos1, pos0 > 0) {
                        (false, _) => (end(pos0), end(pos1)),
                        (true, true) => (ROW_MIN, ROW_MIN + pitch),
                        (true, false) => (ROW_MAX - pitch, ROW_MAX),
                    };
                    assert_eq!(img.get(0, row0 as usize), carbon::CH1, "CH1 tab at its clamp end");
                    assert_eq!(img.get(0, row1 as usize), carbon::CH2, "CH2 tab at its clamp end");
                    assert_eq!(
                        img.get(319, end(level) as usize),
                        carbon::ORANGE,
                        "level tab at its clamp end"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 16);
}

/// Every CH tag ("1", "2") inks only cols 1..=7 of its zero marker (tag ink = the pixels that
/// differ from the same marker with a blank tag).
#[test]
fn zero_marker_tag_ink_inside_the_tab() {
    use crate::main_screen::{LiveText, TextBlocks, draw, live};
    let mut t = LiveText::new();
    let v = live(&marker_input([0, 0], 0, 25), &mut t, TextBlocks::ALL);
    // both zero rows are equal, so the tabs are stacked: CH2's tab centre is the zero row + 6
    // (ZERO_TAB_PITCH 11, gap 0)
    let tab_row = v.ch[1].zero_row + 6;
    for tag in ["1", "2"] {
        let mut tagged = v;
        tagged.ch[1].tag = tag;
        let mut blank = v;
        blank.ch[1].tag = " ";
        let (img, reference) = (image(|b| draw(b, &tagged)), image(|b| draw(b, &blank)));
        let (mut ink, mut lo, mut hi) = (0, usize::MAX, 0);
        for y in (tab_row - 8) as usize..=(tab_row + 8) as usize {
            for x in 0..20usize {
                if img.get(x, y) != reference.get(x, y) {
                    assert!(
                        (1..=7).contains(&x),
                        "tag {tag:?} ink at col {x} outside the cols 1..=7"
                    );
                    (ink, lo, hi) = (ink + 1, lo.min(x), hi.max(x));
                }
            }
        }
        assert!(ink > 0, "tag {tag:?} draws ink");
    }
    // The level marker's "T" (7 columns, H1 S) inks cols 312..=318 of the tab 312..=319, so col 319
    // is blank-of-T inside the tab and col 311 is the pointer (ORANGE rows level-4..=level+4, the
    // cut corners rows level-5 and level+5 only: the frame line pixel is not orange); both sides of
    // the T are ORANGE on the T's top-bar row.
    let img = image(|b| draw(b, &v));
    let level = v.trig_level_row;
    let orange = |x: i32, y: i32| img.get(x as usize, y as usize) == carbon::ORANGE;
    let ink_rows: std::vec::Vec<i32> =
        (level - 5..=level + 5).filter(|&y| (312..=318).any(|x| !orange(x, y))).collect();
    let (top, bottom) = (*ink_rows.first().expect("level tag ink"), *ink_rows.last().unwrap());
    for y in level - 5..=level + 5 {
        assert!(orange(319, y), "tab col 319 row {y} not orange (blank column right of the T)");
        assert_eq!(orange(311, y), (level - 4..=level + 4).contains(&y), "pointer col 311 row {y}");
        for x in (310..=311).filter(|&x| !(x == 311 && (level - 4..=level + 4).contains(&y))) {
            assert!(!orange(x, y), "col {x} row {y} orange outside the pointer");
        }
        assert!(orange(312, y) || ink_rows.contains(&y), "tab col 312 row {y}");
    }
    let ink_cols: std::vec::Vec<i32> = (310..=319)
        .filter(|&x| {
            (level - 5..=level + 5)
                .any(|y| !orange(x, y) && orange(319, y) && (312..=318).contains(&x))
        })
        .collect();
    assert_eq!(
        (*ink_cols.first().unwrap(), *ink_cols.last().unwrap()),
        (312, 318),
        "T ink cols {ink_cols:?}"
    );
    assert!(
        orange(311, top) && orange(319, top),
        "T top-bar row {top}: both sides of the T orange"
    );
    assert!(
        (level - 4..=level + 4).contains(&top) && (level - 4..=level + 4).contains(&bottom),
        "T rows {top}..={bottom} inside the pointer rows"
    );
    // The host AC-coupling mask uses LEVEL_MARKER_COLS; every marker column lies inside it, and its
    // ends are drawn.
    let (c0, c1) = crate::rects::LEVEL_MARKER_COLS;
    let cols: std::vec::Vec<i32> =
        (300..=319).filter(|&x| (level - 5..=level + 5).any(|y| orange(x, y))).collect();
    assert_eq!(
        (cols[0], *cols.last().unwrap()),
        (c0, c1),
        "level marker cols {cols:?} vs LEVEL_MARKER_COLS"
    );
}

/// The fresh chrome unit rule (replaces live_chrome_uses_the_looks_kilo_glyph and the fresh arm of
/// the zero texts): number + prefix + unit with no gap and micro = U+03BC, through `live()` for the
/// chrome texts (scale, level, rate, delay, timebase).
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this \
              place; an alias used once only adds an indirection"
)]
fn fresh_chrome_texts_follow_the_unit_rule() {
    use crate::main_screen::{LiveText, TextBlocks, live};
    let mut inp = marker_input([0, 0], 0, 25);
    inp.ch[0].vdiv_uv = 1_000_000;
    let mut t = LiveText::new();
    let texts = |inp: &crate::main_screen::LiveInput, t: &mut LiveText| {
        let v = live(inp, t, TextBlocks::ALL);
        let joined = |q: crate::main_screen::Quantity| std::format!("{}{}", q.number, q.unit);
        [
            joined(v.ch[0].scale),
            joined(v.trig_level),
            v.sample_rate.into(),
            v.trig_delay.into(),
            joined(v.timebase),
        ]
    };
    // (V/div uV, level px, rate mSa/s, delay ps) -> [scale, level, rate, delay, timebase]
    let table: [((u64, i32, u64, i64), [&str; 5]); 5] = [
        ((1_000_000, 25, 250_000_000, 0), ["1.00V", "1.00V", "250kSa/s", "0.000s", "500μs"]),
        (
            (1_000_000, 10, 250_000_000, 500_000_000),
            ["1.00V", "400mV", "250kSa/s", "500.0μs", "500μs"],
        ),
        (
            (1_000_000, 0, 1_250_000_000, -1_000_000_000),
            ["1.00V", "0.00V", "1.25MSa/s", "-1.000ms", "500μs"],
        ),
        (
            (10_000_000, -25, 250_000, 2_500_000_000_000),
            ["10.0V", "-10.0V", "250Sa/s", "2.500s", "500μs"],
        ),
        ((500_000, 5, 250_000_000, 40_000_000), ["500mV", "100mV", "250kSa/s", "40.00μs", "500μs"]),
    ];
    for ((vdiv, level, rate, delay), want) in table {
        inp.ch[0].vdiv_uv = vdiv;
        (inp.trig_level_px, inp.rate_milli_sps, inp.h_pos_ps) = (level, rate, delay);
        assert_eq!(
            texts(&inp, &mut t),
            want.map(std::string::String::from),
            "vdiv {vdiv} level {level} rate {rate} delay {delay}"
        );
    }
}

/// The Math scale (lower-case kilo): Mul of two 100 V/div lanes (10X probes) is 1e16 uV^2 = 10
/// kV^2; two current probes read A^2.
#[test]
fn math_scale_text_reads_square_units() {
    use scope_core::{chan_math::Unit, measure::LevelUnit};
    const SCALE: Unit = Unit::Product(10_000_000_000_000);
    let mut m = crate::text::Text24::new();
    crate::main_screen::math_scale_text(&mut m, SCALE, LevelUnit::SquareVolt).unwrap();
    assert_eq!(m.as_str(), "10.0kV^2");
    let mut m = crate::text::Text24::new();
    crate::main_screen::math_scale_text(&mut m, SCALE, LevelUnit::SquareAmpere).unwrap();
    assert_eq!(m.as_str(), "10.0kA^2");
}

/// The bottom status cells draw the number in the M face and the prefix + unit in the S face on the
/// same baseline, directly after the number ("1.00" + "V", "500" + "μs", "400" + "mV"); the unit
/// columns drawn in the bottom cells are the S face (the unit next to the number is smaller).
#[test]
fn bottom_cell_units_are_drawn_in_the_s_face() {
    use crate::main_screen::{LiveText, TextBlocks, draw, live};
    use scope_core::focus::Focus;
    let mut inp = marker_input([0, 0], 0, 25);
    let mut t = LiveText::new();
    // Split of the three bottom-cell texts, and the unit columns drawn in the bottom cells are the
    // S face
    use crate::face::{self, FACE_M, FACE_S};
    use crate::main_chrome::{HOR_VALUE_ROOM, HOR_VALUE_X, LEVEL_SLOT, SCALE_ROOM, SCALE_X};
    use crate::main_screen::Quantity;
    let level_room = LEVEL_SLOT.1 - LEVEL_SLOT.0 + 1;
    inp.ch[0].vdiv_uv = 1_000_000;
    (inp.trig_level_px, inp.rate_milli_sps, inp.h_pos_ps) = (10, 250_000_000, 0);
    inp.focus = Focus::Cursor; // no focused cell: the values are drawn in white on GROUND
    let v = live(&inp, &mut t, TextBlocks::ALL);
    // the formatter hands number and unit apart
    let (scale, timebase, level) = (v.ch[0].scale, v.timebase, v.trig_level);
    let (q_scale, q_tb, q_level) = (("1.00", "V"), ("500", "μs"), ("400", "mV"));
    fn pair<'a>(q: Quantity<'a>) -> (&'a str, &'a str) {
        (q.number, q.unit)
    }
    assert_eq!((pair(scale), pair(timebase), pair(level)), (q_scale, q_tb, q_level));
    let view = image(|b| draw(b, &v));
    let base = |y0: i32| y0 + 15; // m_base of the cells at row 221
    // (cell x0, slot start, text, room): CH1 scale, HOR timebase, TRIG level
    for (x0, lo, q, room) in [
        (1, SCALE_X, q_scale, SCALE_ROOM),
        (161, HOR_VALUE_X, q_tb, HOR_VALUE_ROOM),
        (241, LEVEL_SLOT.0, q_level, level_room),
    ] {
        let (number, unit) = q;
        let text = std::format!("{number}{unit}");
        assert!(FACE_M.width(number) + FACE_S.width(unit) <= room, "{text:?} is drawn split");
        let pen = x0 + lo + FACE_M.width(number);
        let reference = image(|f| {
            face::text(f, FACE_S, unit, pen, base(221), Code::WHITE);
        });
        let as_m = image(|f| {
            face::text(f, FACE_M, unit, pen, base(221), Code::WHITE);
        });
        let (mut ink, mut m_differs) = (0, false);
        for x in pen..pen + FACE_S.width(unit) {
            for y in 221..240 {
                let white = |i: &crate::Image| i.get(x as usize, y as usize) == Code::WHITE;
                assert_eq!(
                    white(&view),
                    white(&reference),
                    "{text:?} unit pixel ({x}, {y}) is not the S face"
                );
                ink += usize::from(white(&reference));
                m_differs |= white(&as_m) != white(&reference);
            }
        }
        assert!(
            ink > 0 && m_differs,
            "{text:?} unit ink {ink}: S reference must carry ink and differ from the M face"
        );
    }
}

/// "Auto" in the TRIG pill (GREEN fill, cols 2..=41): the blank pill columns left and right of the
/// ink are equal (8 / 8 with the H1 S face).
#[test]
fn auto_ink_is_centred_in_the_trig_pill() {
    use crate::main_screen::{MainView, Pill, draw};
    let img = image(|b| {
        draw(b, &MainView { pill: Pill::Trig, mode: "Auto", ..crate::main_screen::REFERENCE_VIEW });
    });
    let ink: std::vec::Vec<i32> = (2..=41)
        .filter(|&x| (3..=15).any(|y| img.get(x as usize, y as usize) != carbon::GREEN))
        .collect();
    let (first, last) = (*ink.first().expect("pill ink"), *ink.last().unwrap());
    assert_eq!((first - 2, 41 - last), (8, 8), "Auto ink cols {first}..={last} in the 2..=41 pill");
}

/// The host scope mask uses STATE_PILL: every pixel that differs between the Trig / Wait / Stop
/// pills lies inside it, and the differing pixels reach all four of its edges.
#[test]
fn state_pill_rect_covers_every_pill_state() {
    use crate::main_screen::{MainView, Pill, draw};
    let crate::draw::Area { x0, x1, y0, y1 } = crate::main_chrome::STATE_PILL;
    let draw_state = |pill, mode| {
        image(|b| draw(b, &MainView { pill, mode, ..crate::main_screen::REFERENCE_VIEW }))
    };
    let imgs = [
        draw_state(Pill::Trig, "Trig"),
        draw_state(Pill::Wait, "Auto"),
        draw_state(Pill::Stop, "Stop"),
    ];
    let (mut lo_x, mut hi_x, mut lo_y, mut hi_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for y in 0..240usize {
        for x in 0..320usize {
            if imgs.iter().any(|i| i.get(x, y) != imgs[0].get(x, y)) {
                let (xi, yi) = (x as i32, y as i32);
                assert!(
                    (x0..=x1).contains(&xi) && (y0..=y1).contains(&yi),
                    "pill state pixel ({x},{y}) outside STATE_PILL"
                );
                (lo_x, hi_x, lo_y, hi_y) = (lo_x.min(xi), hi_x.max(xi), lo_y.min(yi), hi_y.max(yi));
            }
        }
    }
    assert_eq!((lo_x, hi_x, lo_y, hi_y), (x0, x1, y0, y1), "pill state pixels span vs STATE_PILL");
}

/// (a unit run found the USB plug on external power outside the mask: 107 px host mismatch): the
/// host GEN mask uses POWER_ICONS; every pixel that differs between power states (USB, battery
/// bars, charging, low-battery warn) lies inside it.
#[test]
fn power_icons_rect_covers_every_power_state() {
    use crate::main_screen::{MainView, PowerShown, draw};
    let crate::draw::Area { x0, x1, y0, y1 } = crate::rects::POWER_ICONS;
    let base = crate::main_screen::REFERENCE_VIEW;
    let at = |external, bars, low_battery_warn, low_battery_off| {
        image(|b| {
            draw(
                b,
                &MainView {
                    power: PowerShown {
                        external,
                        battery_bars: bars,
                        low_battery_warn,
                        low_battery_off,
                    },
                    ..base
                },
            );
        })
    };
    // the red body (power-off note) and the dimmed body (unknown level) are power states too
    let imgs = [
        at(false, Some(0), false, false),
        at(true, Some(4), false, false),
        at(true, Some(2), false, false),
        at(false, Some(1), true, false),
        at(false, Some(0), true, true),
        at(false, None, false, false),
        at(true, None, false, false),
    ];
    let mut n = 0;
    let (mut lo_x, mut hi_x, mut lo_y, mut hi_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for y in 0..240usize {
        for x in 0..320usize {
            if imgs.iter().any(|i| i.get(x, y) != imgs[0].get(x, y)) {
                n += 1;
                assert!(
                    (x0..=x1).contains(&(x as i32)) && (y0..=y1).contains(&(y as i32)),
                    "power state pixel ({x},{y}) outside POWER_ICONS"
                );
                (lo_x, hi_x, lo_y, hi_y) = (
                    lo_x.min(x as i32),
                    hi_x.max(x as i32),
                    lo_y.min(y as i32),
                    hi_y.max(y as i32),
                );
            }
        }
    }
    assert!(n > 0, "the power states must differ somewhere");
    assert_eq!(
        (lo_x, hi_x, lo_y, hi_y),
        (x0, x1, y0, y1),
        "the power states reach every edge of POWER_ICONS"
    );
}

/// Every level text shape of the format range (as `slot_fit_records_overflows` enumerates them) is
/// drawn by `value_text` in the M number + S unit split (never the whole-S fallback, so the face
/// does not flip as the level knob turns) with at least 3 blank columns between the text's pen end
/// and the coupling icon; the widest split text fills the slot exactly (49 columns) and the icon
/// keeps the 7 px right cell margin of the channel cells.
#[test]
fn trig_level_text_keeps_gap_to_coupling_icon() {
    use crate::main_chrome::{LEVEL_SLOT, TRIG_ICON_X};
    use crate::quantity::{QuantityBuf, chrome_quantity};
    use std::vec::Vec;

    let (lo, hi) = LEVEL_SLOT;
    let room = hi - lo + 1;
    let icon_width = 7; // `coupling_icon`: 7 columns
    let cell_width = 78; // `cell_x`: x0..=x0+77
    assert_eq!(
        cell_width - (TRIG_ICON_X + icon_width),
        7,
        "right margin like the channel cells (icon at x0+64)"
    );
    let vdivs: Vec<u64> = scope_core::fe::VDIV_UV.iter().map(|&v| u64::from(v)).collect();
    let (mut min_gap, mut widest_split, mut whole_s_texts) = (i32::MAX, 0, 0);
    for &v in &vdivs {
        for p in [1i64, 10] {
            for px in -250i64..=250 {
                let mut q = QuantityBuf::new();
                let _ = chrome_quantity(&mut q, px * (v as i64) * p / 25, -6, "V", 3);
                let (number, unit) = (q.view().number, q.view().unit);
                let text = std::format!("{number}{unit}");
                let width = FACE_M.width(number) + FACE_S.width(unit);
                let gap = TRIG_ICON_X - (lo + width);
                assert!(text.ends_with('V'), "level {text:?}: every level text ends in the unit V");
                // the pen gap counts from the end of V's blank right bearing: pen gap 2 = 3 blank
                // ink columns
                assert!(
                    gap >= 2,
                    "level {text:?}: pen gap {gap} px (< 3 blank ink columns) to the coupling icon (M {number:?} + S {unit:?}, width {width})"
                );
                min_gap = min_gap.min(gap);
                if width > room {
                    whole_s_texts += 1;
                }
                widest_split = widest_split.max(width);
            }
        }
    }
    std::println!(
        "TRIG-LEVEL min gap {min_gap} widest split {widest_split} (room {room}) whole-S texts {whole_s_texts}"
    );
    assert_eq!(whole_s_texts, 0, "every level text is drawn in the M number + S unit split");
    assert_eq!(
        min_gap, 2,
        "pen gap 2 = 3 blank ink columns between the level text's V and the coupling icon"
    );
    assert_eq!(
        (widest_split, room),
        (50, 50),
        "widest split text \"-20.0mV\" fills the slot (last pen column = V's blank bearing)"
    );
}

/// The main view with both channels on, CH1's zero row `a`, CH2's `b`; `on` = which
/// channels are shown.
fn zero_pair_view(a: i32, b: i32, on: [bool; 2]) -> crate::main_screen::MainView<'static> {
    use crate::main_screen::{LiveText, TextBlocks, live};
    let t = std::boxed::Box::leak(std::boxed::Box::new(LiveText::new()));
    let mut v = live(&marker_input([0, 0], 0, 25), t, TextBlocks::ALL);
    v.ch[0].zero_row = a;
    v.ch[1].zero_row = b;
    v.ch[0].on = on[0];
    v.ch[1].on = on[1];
    v
}

/// Pixels of the left marker strip (cols 0..=9, trace-area rows) where `v` drawn with channel k's
/// tag differs from the same view with that tag blank: the tag's ink.
fn zero_tag_ink(v: crate::main_screen::MainView<'static>, k: usize) -> usize {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    let mut blank = v;
    blank.ch[k].tag = " ";
    let (img, reference) = (
        image(|f| crate::main_screen::draw(f, &v)),
        image(|f| crate::main_screen::draw(f, &blank)),
    );
    let mut ink = 0;
    for x in 0..=9usize {
        for y in ROW_MIN as usize..=ROW_MAX as usize {
            ink += usize::from(img.get(x, y) != reference.get(x, y));
        }
    }
    ink
}

/// Two zero rows 0, 5 and 10 apart (the tabs would overlap), and both clamped to the top or
/// bottom of the trace area: both tabs show in full (11 rows of their colour in cols 0..=7), both
/// tags ink exactly as when drawn alone, each pointer (col 9) sits on its own zero row (equal
/// rows: CH1's tip, CH2's pointer just below it), the bevel col 8 holds the channel colour on
/// rows tab-4..=tab+4, and every marker pixel stays in cols 0..=9. With the Math marker at the
/// screen centre all three tabs show in full, in the order of their zero rows.
#[test]
fn near_zero_markers_stack_both_tabs() {
    use crate::cursor::{ROW_MAX, ROW_MIN};
    use crate::main_chrome::ZERO_MARKER_HALF;
    use crate::main_screen::draw;
    let (top, bottom) = (ROW_MIN + ZERO_MARKER_HALF, ROW_MAX - ZERO_MARKER_HALF);
    let cases = [
        (100, 100),
        (100, 105),
        (100, 110),
        (105, 100),
        (top, top),
        (bottom, bottom),
        (top, top + 3),
    ];
    let ident = [carbon::CH1, carbon::CH2];
    for (a, b) in cases {
        let v = zero_pair_view(a, b, [true, true]);
        let img = image(|f| draw(f, &v));
        let none = image(|f| draw(f, &zero_pair_view(a, b, [false, false])));
        for x in 0..crate::WIDTH {
            for y in ROW_MIN as usize..=ROW_MAX as usize {
                if img.get(x, y) != none.get(x, y) {
                    assert!(x <= 9, "rows {a},{b}: marker pixel at col {x} row {y} in the plot");
                }
            }
        }
        for k in 0..2 {
            let tab_rows = (ROW_MIN..=ROW_MAX)
                .filter(|&y| (0..=7usize).any(|x| img.get(x, y as usize) == ident[k]));
            let first = tab_rows.clone().next().expect("tab rows");
            assert_eq!(tab_rows.count(), 11, "rows {a},{b}: ch{k} tab rows shown");
            // The bevel col 8 holds the own colour on rows tab-4..=tab+4 and not on tab-5 and
            // tab+5
            for y in first..first + 11 {
                let bevel = (first + 1..=first + 9).contains(&y);
                assert_eq!(
                    img.get(8, y as usize) == ident[k],
                    bevel,
                    "rows {a},{b}: ch{k} bevel col 8 row {y}"
                );
            }
            let mut on = [false, false];
            on[k] = true;
            let alone = zero_tag_ink(zero_pair_view(a, b, on), k);
            assert!(alone > 0);
            assert_eq!(zero_tag_ink(v, k), alone, "rows {a},{b}: ch{k} tag ink");
        }
        let tip = |row: i32| img.get(9, row as usize);
        if a == b {
            assert_eq!(tip(a), carbon::CH1, "equal rows {a}: CH1 tip");
            assert_eq!(
                img.get(9, a as usize + 1),
                carbon::CH2,
                "equal rows {a}: CH2 pointer below the tip"
            );
        } else {
            assert_eq!(tip(a), carbon::CH1, "rows {a},{b}: CH1 tip");
            assert_eq!(tip(b), carbon::CH2, "rows {a},{b}: CH2 tip");
        }
    }
    let centre = crate::cursor::ROW_CENTRE;
    for (a, b) in [(0, 0), (-8, 6), (-4, -14), (3, 20), (95, 95), (-95, 12)] {
        let mut v = zero_pair_view(centre + a, centre + b, [true, true]);
        v.plot = crate::main_screen::Plot::TracesMath;
        let img = image(|f| draw(f, &v));
        let mut marks = [(a, carbon::CH1), (b, carbon::CH2), (0, crate::fft_label::MATH_INK)];
        marks.sort_by_key(|m| m.0);
        let mut above = ROW_MIN as usize - 1;
        for (_, colour) in marks {
            let tab = |&y: &usize| (0..=7usize).any(|x| img.get(x, y) == colour);
            let rows: std::vec::Vec<usize> = (above + 1..=ROW_MAX as usize).filter(tab).collect();
            assert_eq!(rows.len(), 11, "rows {a},{b} of the centre: {colour:?} tab rows shown");
            above = rows[10];
        }
    }
}

/// Zero rows 11 or more apart keep today's pixels: CH1's marker drawn alone, CH2's drawn over it.
#[test]
fn distant_zero_markers_unchanged() {
    use crate::main_screen::draw;
    for (a, b) in [(100, 111), (111, 100), (100, 112), (60, 160)] {
        let both = image(|f| draw(f, &zero_pair_view(a, b, [true, true])));
        let one = image(|f| draw(f, &zero_pair_view(a, b, [true, false])));
        let two = image(|f| draw(f, &zero_pair_view(a, b, [false, true])));
        let none = image(|f| draw(f, &zero_pair_view(a, b, [false, false])));
        for x in 0..=9usize {
            for y in 0..crate::HEIGHT {
                let today =
                    if two.get(x, y) != none.get(x, y) { two.get(x, y) } else { one.get(x, y) };
                assert_eq!(both.get(x, y), today, "rows {a},{b}: col {x} row {y}");
            }
        }
    }
}

/// The HOR cell shows the Acquisition mode in effect ("Sa" / "Pk" / "HR", `acq_tag`): per mode a
/// label is drawn, inside the slot x0+62..=x0+75 of the HOR cell (x0 = 161, y0 = 221), ink rows
/// y0+6..=y0+13 and clear of the timebase value; the three differ; in the focused cell the ink is
/// black.
#[test]
fn hor_cell_shows_the_acquisition_mode() {
    use crate::main_screen::{MainView, REFERENCE_VIEW, acq_tag, draw};
    use scope_core::setup::AcqMode;
    let modes = [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes];
    assert_eq!(modes.map(acq_tag), ["Sa", "Pk", "HR"]);
    let (x0, y0) = (161usize, 221usize);
    let (lo, hi) = (x0 + 62, x0 + 75);
    for focused in [false, true] {
        let base = if focused {
            MainView { focus: scope_core::focus::Focus::Horizontal, ..REFERENCE_VIEW }
        } else {
            REFERENCE_VIEW
        };
        let blank = image(|b| draw(b, &MainView { acq_tag: "", ..base }));
        let mut seen: std::vec::Vec<std::vec::Vec<(usize, usize)>> = std::vec::Vec::new();
        for m in modes {
            let img = image(|b| draw(b, &MainView { acq_tag: acq_tag(m), ..base }));
            let mut ink = std::vec::Vec::new();
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    if img.get(x, y) != blank.get(x, y) {
                        ink.push((x, y));
                        assert!(
                            (lo..=hi).contains(&x) && (y0 + 6..=y0 + 13).contains(&y),
                            "{m:?} focused={focused}: ink at ({x}, {y}) outside the tag slot"
                        );
                        if focused {
                            assert_eq!(
                                img.get(x, y),
                                Code::BLACK,
                                "{m:?}: black ink in the focused cell"
                            );
                        }
                    }
                }
            }
            assert!(!ink.is_empty(), "{m:?} focused={focused}: no tag drawn");
            seen.push(ink);
        }
        assert!(
            seen[0] != seen[1] && seen[0] != seen[2] && seen[1] != seen[2],
            "the labels draw the same pixels"
        );
    }
}

/// With the acquisition low-pass on (`MainView::acq_lp`) the HOR tag draws the mode text raised
/// (ink rows y0+4..=y0+11, row y0+12 blank in the slot x0+62..=x0+75, y0 = 221) and the low-pass
/// icon under it, exactly: hline x0+62..=x0+68 at y0+13, px (x0+69, y0+14), px (x0+70, y0+15),
/// hline x0+71..=x0+75 at y0+16; black in the focused cell; no ink elsewhere in the slot columns;
/// the plain tag is unchanged.
#[test]
fn hor_cell_shows_the_low_pass() {
    use crate::main_screen::{MainView, REFERENCE_VIEW, acq_tag, draw};
    use scope_core::setup::AcqMode;
    let (x0, y0) = (161usize, 221usize);
    let modes = [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes];
    assert!(modes.iter().all(|&m| acq_tag(m).trim_end() == acq_tag(m)), "the tag is the mode only");
    let mut icon: std::vec::Vec<(usize, usize)> =
        (x0 + 62..=x0 + 68).map(|x| (x, y0 + 13)).collect();
    icon.extend([(x0 + 69, y0 + 14), (x0 + 70, y0 + 15)]);
    icon.extend((x0 + 71..=x0 + 75).map(|x| (x, y0 + 16)));
    for focused in [false, true] {
        let base = if focused {
            MainView { focus: scope_core::focus::Focus::Horizontal, ..REFERENCE_VIEW }
        } else {
            REFERENCE_VIEW
        };
        let blank = image(|b| draw(b, &MainView { acq_tag: "", ..base }));
        for m in modes {
            let plain = image(|b| draw(b, &MainView { acq_tag: acq_tag(m), ..base }));
            let img = image(|b| draw(b, &MainView { acq_tag: acq_tag(m), acq_lp: true, ..base }));
            let (mut ink, mut text_rows) = (std::vec::Vec::new(), std::vec::Vec::new());
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    if img.get(x, y) != blank.get(x, y) {
                        assert!(
                            (x0 + 62..=x0 + 75).contains(&x),
                            "{m:?} focused={focused}: ink at ({x}, {y}) outside the tag columns"
                        );
                        if focused {
                            assert_eq!(
                                img.get(x, y),
                                Code::BLACK,
                                "{m:?}: black ink in the focused cell"
                            );
                        }
                        if (y0 + 13..=y0 + 16).contains(&y) {
                            ink.push((x, y));
                        } else {
                            assert!(
                                (y0 + 4..=y0 + 11).contains(&y),
                                "{m:?} focused={focused}: ink at ({x}, {y}) outside the tag rows y0+4..=y0+11"
                            );
                            text_rows.push(y);
                        }
                    }
                }
            }
            assert_eq!(ink, icon, "{m:?} focused={focused}: the icon pixels");
            assert!(!text_rows.is_empty(), "{m:?} focused={focused}: no tag text");
            assert_eq!(
                (text_rows.iter().min(), text_rows.iter().max()),
                (Some(&(y0 + 4)), Some(&(y0 + 11))),
                "{m:?} focused={focused}: tag text rows"
            );
            assert!(
                (x0 + 62..=x0 + 75).all(|x| img.get(x, y0 + 12) == blank.get(x, y0 + 12)),
                "{m:?} focused={focused}: row y0+12 not blank"
            );
            assert!(
                img.get(x0 + 62, y0 + 13) != plain.get(x0 + 62, y0 + 13),
                "{m:?} focused={focused}: differs from the plain tag"
            );
        }
    }
}

/// The live view carries the acquisition mode and the low-pass apart from each other.
#[test]
fn live_view_takes_mode_and_low_pass() {
    use crate::main_screen::{LiveInput, LiveText, TextBlocks, live};
    use scope_core::setup::AcqMode;
    let mut t = LiveText::new();
    for (acq_mode, tag) in [(AcqMode::Sample, "Sa"), (AcqMode::Peak, "Pk"), (AcqMode::HiRes, "HR")]
    {
        for acq_lp in [false, true] {
            let inp = LiveInput { acq_mode, acq_lp, ..marker_input([0; 2], 0, 0) };
            let v = live(&inp, &mut t, TextBlocks::ALL);
            assert_eq!((v.acq_tag, v.acq_lp), (tag, acq_lp));
        }
    }
}

/// With Acquisition ETS the HOR cell shows "ETS" in place of the mode tag (also with the low-pass
/// on: no LP icon), right-aligned in the cell (ink x0+50..=x0+76, rows y0+6..=y0+13), dim GREY2
/// (the mode tag's grey) while the bins fill, WHITE when locked (same pixels), "ETS?" in ORANGE
/// after a timeout (more pixels); the timebase of an ETS setting ("5ns" .. "50ns") is drawn as
/// without ETS; Off = the mode tag.
#[test]
fn hor_cell_shows_the_ets_state() {
    use super::main_chrome::ets_tag;
    use crate::main_screen::{MainView, Quantity, REFERENCE_VIEW, draw};
    use scope_core::hold::EtsState;
    let (x0, y0) = (161usize, 221usize);
    for tb in ["5ns", "10ns", "20ns", "50ns", "1.0ms"] {
        let (number, unit) = tb.split_at(tb.find(|c: char| c.is_ascii_alphabetic()).unwrap());
        let base = MainView { timebase: Quantity { number, unit }, ..REFERENCE_VIEW };
        let blank = image(|b| draw(b, &MainView { acq_tag: "", ..base }));
        let (off, plain) = (
            image(|b| draw(b, &MainView { ets: EtsState::Off, ..base })),
            image(|b| draw(b, &base)),
        );
        assert!(
            (0..HEIGHT).all(|y| (0..WIDTH).all(|x| off.get(x, y) == plain.get(x, y))),
            "{tb}: Off = the mode tag"
        );
        let mut sets = std::vec::Vec::new();
        for st in [EtsState::Fill, EtsState::Lock, EtsState::Timeout] {
            let (_, c) = ets_tag(st, false).unwrap();
            for acq_lp in [false, true] {
                let img = image(|b| draw(b, &MainView { ets: st, acq_lp, ..base }));
                let mut ink = std::vec::Vec::new();
                for y in 0..HEIGHT {
                    for x in 0..WIDTH {
                        if img.get(x, y) != blank.get(x, y) {
                            assert!(
                                (x0 + 50..=x0 + 76).contains(&x) && (y0 + 6..=y0 + 13).contains(&y),
                                "{tb} {st:?}: ink at ({x}, {y})"
                            );
                            assert_eq!(img.get(x, y), c, "{tb} {st:?}: ink colour at ({x}, {y})");
                            ink.push((x, y));
                        }
                    }
                }
                assert!(!ink.is_empty(), "{tb} {st:?}: no tag");
                sets.push(ink);
            }
            assert_eq!(
                sets[sets.len() - 1],
                sets[sets.len() - 2],
                "{tb} {st:?}: the low-pass does not change the ETS tag"
            );
        }
        assert_eq!(sets[0], sets[2], "{tb}: fill and lock = the same text");
        assert!(sets[4].len() > sets[0].len(), "{tb}: the timeout tag carries the '?'");
    }
    let colours =
        [EtsState::Fill, EtsState::Lock, EtsState::Timeout].map(|s| ets_tag(s, false).unwrap().1);
    assert_eq!(colours[0], crate::carbon::GREY2, "filling = the dim grey of the mode tag");
    assert_eq!(
        colours,
        [crate::carbon::GREY2, Code::WHITE, crate::carbon::ORANGE],
        "dim / white / orange"
    );
    assert_eq!(
        (ets_tag(EtsState::Fill, false).unwrap().0, ets_tag(EtsState::Timeout, false).unwrap().0),
        ("ETS", "ETS?")
    );
}

/// Turning the timebase focuses the HOR cell: its ETS tag still shows whether the bins fill, are
/// locked or timed out.
#[test]
fn focused_hor_cell_tells_the_ets_states_apart() {
    use crate::main_screen::{MainView, REFERENCE_VIEW, draw};
    use scope_core::hold::EtsState;
    let states = [EtsState::Fill, EtsState::Lock, EtsState::Timeout].map(|ets| {
        image(|b| {
            draw(
                b,
                &MainView { ets, focus: scope_core::focus::Focus::Horizontal, ..REFERENCE_VIEW },
            );
        })
    });
    let differs = |a: &crate::Image, b: &crate::Image| {
        (0..HEIGHT).any(|y| (0..WIDTH).any(|x| a.get(x, y) != b.get(x, y)))
    };
    assert!(differs(&states[0], &states[1]), "filling and locked look alike");
    assert!(differs(&states[1], &states[2]), "locked and timed out look alike");
}

/// `live()` prints the sample rate and the Math scale with the look's kilo glyph ("k"); the
/// no-prefix group has no space.
#[test]
fn live_chrome_uses_the_looks_kilo_glyph() {
    use crate::main_screen::{LiveText, TextBlocks, live};
    use scope_core::{chan_math::Unit, measure::LevelUnit};
    let mut inp = marker_input([0, 0], 0, 25);
    let mut t = LiveText::new();
    inp.rate_milli_sps = 250_000_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "250kSa/s");
    inp.rate_milli_sps = 1_250_000_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "1.25MSa/s");
    inp.rate_milli_sps = 250_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "250Sa/s");
    // Math Mul of two 100 V/div lanes (10X probes): 1e16 uV^2 = 10 kV^2; two current probes read
    // A^2.
    const SCALE: Unit = Unit::Product(10_000_000_000_000);
    let mut m = crate::text::Text24::new();
    crate::main_screen::math_scale_text(&mut m, SCALE, LevelUnit::SquareVolt).unwrap();
    assert_eq!(m.as_str(), "10.0kV^2");
    let mut m = crate::text::Text24::new();
    crate::main_screen::math_scale_text(&mut m, SCALE, LevelUnit::SquareAmpere).unwrap();
    assert_eq!(m.as_str(), "10.0kA^2");
}
