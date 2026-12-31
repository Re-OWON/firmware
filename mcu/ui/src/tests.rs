//! Host tests: cargo test -p ui --target x86_64-unknown-linux-gnu
extern crate std;
use super::*;
use crate::main_screen::TextBlocks;
use embedded_graphics::mono_font::{MonoTextStyle, ascii::FONT_7X14};
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;
use scope_core::channel::ChannelId;
use scope_core::instrument::StatusFacts;
use std::boxed::Box;
use std::vec::Vec;

fn frame() -> Box<Frame> {
    Box::new(Frame::new())
}

/// True when the two images differ in a pixel of the columns `x` and rows `y`.
pub(crate) fn differs_in(
    a: &Image,
    b: &Image,
    x: core::ops::Range<usize>,
    y: core::ops::Range<usize>,
) -> bool {
    y.into_iter().any(|y| x.clone().any(|x| a.get(x, y) != b.get(x, y)))
}

/// The whole screen as the firmware sweeps it: `draw` runs once per band, the bands land in an
/// `Image`.
pub(crate) fn image(mut draw: impl FnMut(&mut Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    let mut band = Box::new(Frame::new());
    img.render(&mut band, &mut draw);
    img
}

/// Binary PPM of `img` (key = dark grey) for the host renders; the caller converts it to PNG.
pub(crate) fn write_ppm(img: &Image, path: &str) {
    let mut out = std::format!("P6\n{WIDTH} {HEIGHT}\n255\n").into_bytes();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            out.extend_from_slice(&crate::code_rgb(img.get(x, y), [24, 24, 24]));
        }
    }
    std::fs::write(path, out).unwrap();
}

/// Overlay contract (interface v3 overlay, natural nibble order): each 0x01 word = 4 pixels, pixel
/// 4w + k = nibble k (row-major 320 x 240).
#[test]
fn upload_word_nibble_order_matches_the_fpga_contract() {
    let f = image(|b| {
        for p in 0..WIDTH * HEIGHT {
            b.set(p % WIDTH, p / WIDTH, Code::new((p * 7 + p / 13) as u8));
        }
    });
    let words: Vec<u16> = f.words().collect();
    assert_eq!(words.len(), FRAME_WORDS);
    assert_eq!(FRAME_WORDS, 19_200);
    for (w, word) in words.iter().enumerate() {
        for k in 0..4 {
            let p = 4 * w + k;
            let nibble = (word >> (4 * k)) & 0xF;
            assert_eq!(nibble as u8, f.get(p % WIDTH, p / WIDTH).value(), "word {w} pixel {k}");
        }
    }
}

#[test]
fn set_get_neighbours_and_clipping() {
    let mut f = frame();
    f.set(0, 0, Code::new(5));
    f.set(1, 0, Code::new(9));
    assert_eq!(f.as_bytes()[0], 0x95, "pixel 0 low nibble (natural order)");
    f.set(0, 0, Code::new(3));
    assert_eq!(f.get(1, 0), Code::new(9), "neighbour kept");
    f.set(WIDTH, 0, Code::WHITE);
    f.set(0, HEIGHT, Code::WHITE);
    assert_eq!(f.as_bytes()[1..].iter().filter(|&&b| b != 0).count(), 0, "out of range ignored");
    f.begin(BANDS - 1);
    f.set(WIDTH - 1, HEIGHT - 1, Code::WHITE);
    assert_eq!(f.as_bytes()[BAND_BYTES - 1], 0x10, "odd pixel high nibble");
}

#[test]
fn new_frame_is_all_key_and_clear_fills() {
    let mut f = frame();
    assert!(f.as_bytes().iter().all(|&b| b == 0));
    f.clear(carbon::CH1);
    assert!(f.as_bytes().iter().all(|&b| b == 0x55));
    assert_eq!(carbon::CH1.value(), 5);
}

#[test]
fn draw_target_rect_and_text_stay_in_bounds() {
    let f = image(|b| {
        Rectangle::new(Point::new(-5, -5), Size::new(20, 10))
            .into_styled(PrimitiveStyle::with_fill(Code::BLACK))
            .draw(b)
            .unwrap();
        let style = MonoTextStyle::new(&FONT_7X14, Code::WHITE);
        Text::new("CH1 1.00V", Point::new(310, 100), style).draw(b).unwrap();
    });
    assert_eq!(f.get(0, 0), Code::BLACK);
    assert_eq!(f.get(14, 4), Code::BLACK);
    assert_eq!(f.get(15, 4), Code::KEY);
    assert_eq!(f.get(0, 5), Code::KEY);
    let lit = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| f.get(x, y) == Code::WHITE);
    assert!(lit.clone().count() > 0);
    assert!(lit.into_iter().all(|(x, _)| x >= 310), "clipped at the right edge");
}

#[test]
fn palette_codes_map_to_default_registers() {
    assert_eq!(Code::palette(0).value(), 3);
    assert_eq!(Code::palette(12).value(), 15);
    assert_eq!(code_rgb(Code::KEY, [1, 2, 3]), [1, 2, 3]);
    assert_eq!(code_rgb(Code::WHITE, [0; 3]), [255; 3]);
    assert_eq!(code_rgb(Code::BLACK, [9; 3]), [0; 3]);
    assert_eq!(code_rgb(carbon::CH1, [0; 3]), [255, 230, 0]);
    assert_eq!(code_rgb(Code::new(15), [0; 3]), rgb565_to_888(0xB9F7));
    assert_eq!(rgb565_to_888(0xFFFF), [255; 3]);
}

#[test]
fn code_rgb565_is_the_single_colour_map() {
    assert_eq!(code_rgb565(Code::KEY), None);
    assert_eq!(code_rgb565(Code::WHITE), Some(0xFFFF));
    assert_eq!(code_rgb565(Code::BLACK), Some(0x0000));
    for n in 3..16u8 {
        assert_eq!(code_rgb565(Code::new(n)), Some(UI_PALETTE[(n - 3) as usize]));
        assert_eq!(code_rgb(Code::new(n), [7; 3]), rgb565_to_888(UI_PALETTE[(n - 3) as usize]));
    }
}

#[test]
fn out_of_range_reads_key_and_writes_clip() {
    let mut f = frame();
    f.clear(Code::WHITE);
    assert_eq!(f.get(WIDTH, 0).value(), 0);
    assert_eq!(f.get(0, HEIGHT).value(), 0);
    assert_eq!(f.get(usize::MAX, usize::MAX).value(), 0);
    f.set(WIDTH, 0, Code::BLACK);
    assert_eq!(f.get(0, 1).value(), 1, "x = WIDTH must not wrap into the next row");
}

#[test]
fn fill_solid_equals_pixel_by_pixel_fill() {
    // Pseudo-random rectangles (odd/even edges, clipped, empty) on a patterned frame: byte fill ==
    // draw_iter.
    let mut seed = 0x1234_5678u32;
    let mut next = |m: i32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as i32 % m
    };
    for _ in 0..500 {
        let (mut a, mut b) = (frame(), frame());
        let band = next(BANDS as i32) as usize;
        a.begin(band);
        b.begin(band);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                a.set(x, y, Code::new((x * 7 + y * 3) as u8));
                b.set(x, y, Code::new((x * 7 + y * 3) as u8));
            }
        }
        let r = Rectangle::new(
            Point::new(next(360) - 20, next(280) - 20),
            Size::new(next(340) as u32, next(260) as u32),
        );
        let c = Code::new(next(16) as u8);
        a.fill_solid(&r, c).unwrap();
        b.draw_iter(r.points().map(|p| Pixel(p, c))).unwrap();
        assert!(a.as_bytes() == b.as_bytes(), "rect {r:?} code {}", c.value());
    }
}

/// A band keeps only its BAND_ROWS rows (writes outside dropped, reads outside = key), begin()
/// clears and moves it, rows_hit is the band overlap test.
#[test]
fn band_keeps_only_its_rows() {
    let mut f = frame();
    assert_eq!((f.band(), f.y0()), (0, 0));
    f.set(3, BAND_ROWS - 1, Code::WHITE);
    f.set(3, BAND_ROWS, Code::WHITE);
    assert_eq!(f.get(3, BAND_ROWS - 1), Code::WHITE);
    assert_eq!(f.get(3, BAND_ROWS), Code::KEY, "row below the band dropped");
    let r = BAND_ROWS as i32;
    assert!(
        f.rows_hit(0, 0)
            && f.rows_hit(-5, 0)
            && f.rows_hit(r - 1, 300)
            && !f.rows_hit(r, r + 4)
            && !f.rows_hit(-9, -1)
    );
    f.begin(2);
    assert_eq!((f.band(), f.y0()), (2, 2 * BAND_ROWS));
    assert!(f.as_bytes().iter().all(|&b| b == 0), "begin clears to key");
    f.set(3, BAND_ROWS - 1, Code::WHITE);
    assert!(f.as_bytes().iter().all(|&b| b == 0), "row of band 0 dropped in band 2");
    f.set(3, 2 * BAND_ROWS, Code::WHITE);
    assert_eq!(f.as_bytes()[1], 0x10, "band row 0 pixel 3 = byte 1 high nibble");
    assert!(
        !f.rows_hit(2 * r - 1, 2 * r - 1)
            && f.rows_hit(2 * r, 2 * r)
            && f.rows_hit(3 * r - 1, 3 * r - 1)
            && !f.rows_hit(3 * r, 3 * r)
    );
    assert_eq!(band_mask(0, HEIGHT as i32 - 1), ALL_BANDS);
    assert_eq!(band_mask(-10, 500), ALL_BANDS);
    assert_eq!((band_mask(0, r + 2), band_mask(r - 1, r), band_mask(r, r)), (0b11, 0b11, 0b10));
    assert_eq!(band_mask(0, 18), (1 << (18 / r + 1)) - 1, "power slot rows 0..18");
    assert_eq!(
        (band_mask(239, 239), band_mask(5, 4), band_mask(240, 300), band_mask(-5, -1)),
        (1 << (BANDS - 1), 0, 0, 0)
    );
    // sweep order: only the requested bands, ascending; bits above the screen ignored
    let walk = |m: BandMask| {
        core::iter::successors(next_band(m, 0), |&b| next_band(m, b + 1)).collect::<Vec<_>>()
    };
    assert_eq!(walk(0b1010_0001), [0, 5, 7]);
    assert_eq!(walk(band_mask(100, 100)), [100 / r as usize]);
    assert_eq!(walk(ALL_BANDS), (0..BANDS).collect::<Vec<_>>());
    assert_eq!(
        (walk(0), walk(!ALL_BANDS), next_band(ALL_BANDS, BANDS)),
        (Vec::<usize>::new(), Vec::<usize>::new(), None)
    );
    f.begin(BANDS + 7);
    assert_eq!(f.band(), BANDS - 1, "band index clamped");
    assert_eq!(BANDS * BAND_ROWS, HEIGHT);
}

/// The chrome number format: 3 significant digits truncated, no space, lower-case k, the look's
/// micro.
#[test]
fn chrome_values_are_cut_to_three_digits() {
    use crate::quantity::chrome3;
    use crate::text::Text24;
    let s = |v: i64, e: i32, u: &str| {
        let mut t = Text24::new();
        chrome3(&mut t, v, e, u).unwrap();
        std::string::String::from(t.as_str())
    };
    assert_eq!(s(1_000_000, -6, "V"), "1.00V");
    assert_eq!(s(100_000, -6, "V"), "100mV");
    assert_eq!(s(10_000_000, -6, "V"), "10.0V");
    assert_eq!(s(100_000_000, -6, "V"), "100V");
    assert_eq!(s(250_000_000, -3, "Sa/s"), "250kSa/s");
    assert_eq!(s(1_000_000_000_000, -3, "Sa/s"), "1.00GSa/s");
    assert_eq!(s(250, -3, "Sa/s"), "250mSa/s");
    assert_eq!(s(0, -6, "V"), "0.00V");
    assert_eq!(s(-1_234_567, -6, "V"), "-1.23V");
    assert_eq!(s(5_000, -6, "V"), "5.00mV");
}

/// A status-cell value from its number and its prefix + unit.
fn q<'a>(number: &'a str, unit: &'a str) -> crate::main_screen::Quantity<'a> {
    crate::main_screen::Quantity { number, unit }
}

/// Live markers (device shot: GND trace at the centre, static markers at +-2 div): markers follow
/// the position. The zero trigger level and zero T offset of `live()` print the look's zero
/// (no-prefix group "0.00V" / "0.000s"); a non-zero value is unchanged.
#[test]
fn live_zero_level_and_offset_follow_the_look() {
    use crate::main_screen::{Coupling, LiveChannel, LiveInput, LiveText, PowerInput, live};
    use crate::quantity::chrome3;
    let ch =
        LiveChannel { on: true, coupling: Coupling::Dc, vdiv_uv: 1_000_000, amp: false, pos_px: 0 };
    let inp = LiveInput {
        acq_mode: scope_core::setup::AcqMode::Sample,
        acq_lp: false,
        ets: scope_core::hold::EtsState::Off,
        running: true,
        status: crate::main_screen::Status::Auto,
        roll: false,
        tb_label: "500us",
        ch: [ch, ch],
        rate_milli_sps: 250_000_000,
        trig_source: ChannelId::Ch1,
        rising: true,
        trig_level_px: 0,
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
    };
    let mut t = LiveText::new();
    let (level, delay) = (q("0.00", "V"), "0.000s");
    let v = live(&inp, &mut t, TextBlocks::ALL);
    assert_eq!((v.trig_level, v.trig_delay), (level, delay));
    let mut t = LiveText::new();
    let nonzero = LiveInput { trig_level_px: 25, h_pos_ps: 1_000_000_000, ..inp };
    let v = live(&nonzero, &mut t, TextBlocks::ALL);
    let one_volt = q("1.00", "V");
    assert_eq!((v.trig_level, v.trig_delay), (one_volt, "1.000ms"));
    let mut s = crate::text::Text24::new();
    chrome3(&mut s, 0, -6, "V").unwrap();
    assert_eq!(s.as_str(), "0.00V");
}

/// The Math V^2 scale up to 1e20 uV^2 (both channels at 10 V/div x 1000 = 100 MV^2 per div; the
/// text clamped at i64::MAX = 9.2e18 uV^2 = "9.22MV^2"): the value below the old clamp and the top
/// value read as their true size.
#[test]
fn math_scale_text_uv2_up_to_1e20() {
    use crate::main_screen::math_scale_text;
    use crate::quantity::chrome3;
    use scope_core::{chan_math::Unit, measure::LevelUnit};
    let text = |u: Unit, level: LevelUnit| {
        let mut s = crate::text::Text24::new();
        math_scale_text(&mut s, u, level).unwrap();
        std::string::String::from(s.as_str())
    };
    let reference = |v: i64, exp: i32, unit: &str| {
        let mut s = crate::text::Text24::new();
        chrome3(&mut s, v, exp, unit).unwrap();
        std::string::String::from(s.as_str())
    };
    // below the old clamp (9.2e18): 9.0e18 uV^2 = 9.00 MV^2
    assert_eq!(
        text(Unit::Product(9_000_000_000_000_000), LevelUnit::SquareVolt),
        reference(9_000_000, 0, "V^2")
    );
    // the top value 1e20 uV^2 = 1e8 V^2 = 100 MV^2 (the clamp read 9.22MV^2), also as current
    assert_eq!(
        text(Unit::Product(100_000_000_000_000_000), LevelUnit::SquareVolt),
        reference(100_000_000, 0, "V^2")
    );
    assert_eq!(
        text(Unit::Product(100_000_000_000_000_000), LevelUnit::SquareAmpere),
        reference(100_000_000, 0, "A^2")
    );
    // literals, not the chrome3 path the code itself uses: a shared unit-factor error shows here
    assert_eq!(text(Unit::Product(9_000_000_000_000_000), LevelUnit::SquareVolt), "9.00MV^2");
    assert_eq!(text(Unit::Product(100_000_000_000_000_000), LevelUnit::SquareVolt), "100MV^2");
    assert_eq!(text(Unit::Product(100_000_000_000_000_000), LevelUnit::SquareAmpere), "100MA^2");
    // one step above the old clamp keeps counting: 9.3e18 = 9.30 MV^2
    assert_eq!(
        text(Unit::Product(9_300_000_000_000_000), LevelUnit::SquareVolt),
        reference(9_300_000, 0, "V^2")
    );
}

/// The live input of a running Auto sweep: CH1 DC 10 V/div, CH2 AC 500 mV/div at +50 px, a rising
/// edge on CH1, 500 us/div at 250 MSa/s, a 4000-sample record with 3000 on screen, two battery
/// bars.
fn live_input() -> crate::main_screen::LiveInput {
    use crate::main_screen::{Coupling, LiveChannel, LiveInput};
    let ch = LiveChannel {
        on: true,
        coupling: Coupling::Dc,
        vdiv_uv: 10_000_000,
        amp: false,
        pos_px: 0,
    };
    LiveInput {
        acq_mode: scope_core::setup::AcqMode::Sample,
        acq_lp: false,
        ets: scope_core::hold::EtsState::Off,
        running: true,
        status: crate::main_screen::Status::Auto,
        roll: false,
        tb_label: "500us",
        ch: [ch, LiveChannel { coupling: Coupling::Ac, vdiv_uv: 500_000, pos_px: 50, ..ch }],
        rate_milli_sps: 250_000_000,
        trig_source: ChannelId::Ch1,
        rising: true,
        trig_level_px: 25,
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
        power: crate::main_screen::PowerInput {
            battery_bars: Some(2),
            external: false,
            low_battery_off: false,
        },
    }
}

/// Record sample x of the 4000-sample record on the look's memory line (main_chrome::MEMORY_LINE,
/// rounded).
fn bar(x: i32) -> i32 {
    let (c0, c1) = crate::main_chrome::MEMORY_LINE;
    c0 + ((c1 - c0) * x + 2000) / 4000
}

/// `inp` as a Normal sweep triggered on CH2 with AC coupling, CH2 in focus; CH1's zero marker is
/// off-screen.
fn ch2_normal_input(mut inp: crate::main_screen::LiveInput) -> crate::main_screen::LiveInput {
    use crate::main_screen::Status;
    inp.trig_source = ChannelId::Ch2;
    inp.status = Status::Ready; // Normal sweep, no edges
    inp.trig_ac = true;
    inp.trig_mean_px = 10; // AC: the level marker counts from CH2's running mean, not its position
    inp.focus = scope_core::focus::Focus::Channel(scope_core::channel::ChannelId::Ch2);
    inp.ch[0].pos_px = 500; // off-screen: clamped inside the trace area
    inp
}

/// The values of the live view at the centred window: the record bar, the zero rows, the scales,
/// the timebase, the trigger and the power state.
#[test]
fn live_view_reads_the_setup_values() {
    use crate::main_screen::{LiveText, live};
    let inp = live_input();
    let mut t = LiveText::new();
    let v = live(&inp, &mut t, TextBlocks::ALL);
    // Reference bar + delay at the centred window (REFERENCE_VIEW: 4K, 3000 samples on screen).
    // The zero T offset prints the no-prefix group (CHROME_ZERO); unit rule: no gap, micro = U+03BC
    let zero_delay = "0.000s";
    let (ten_volt, tb_500us) = (q("10.0", "V"), q("500", "μs"));
    assert_eq!(
        (v.window, v.trig_col_bar, v.trig_time_col, v.trig_delay),
        ((bar(499), bar(3499)), bar(2000), crate::cursor::TRIG_COL, zero_delay)
    );
    assert_eq!((v.ch[0].zero_row, v.ch[1].zero_row), (119, 69));
    assert_eq!((v.ch[0].scale, v.ch[1].scale), (ten_volt, q("500", "mV")));
    assert_eq!((v.timebase, v.mode), (tb_500us, "Auto"));
    assert_eq!((v.trig_label, v.trig_level, v.trig_level_row), ("CH1:DC", ten_volt, 94));
    // status slot from the power state (3.80 V = 2 bars, no external power = no plug, no bolt).
    assert_eq!((v.power.battery_bars, v.power.external), (Some(2), false));
}

/// The status label of the live view for every run state, and the roll labels.
#[test]
fn live_view_status_label_follows_the_run_state() {
    use crate::main_screen::{LiveText, Status, live};
    let inp = live_input();
    let mut t = LiveText::new();
    // the status labels
    for (auto, single, trig, stopped, label) in [
        (true, false, false, false, "Auto"),
        (true, false, true, false, "Trig"),
        (false, false, false, false, "Ready"),
        (false, false, true, false, "Trig"),
        (false, true, true, false, "Ready"),
        (false, true, true, true, "Stop"),
        (true, false, true, true, "Stop"),
    ] {
        let mut i = inp;
        i.status = Status::of(StatusFacts {
            stopped,
            single,
            auto_sweep: auto,
            triggered: trig,
            roll: false,
        });
        assert_eq!(
            live(&i, &mut t, TextBlocks::ALL).mode,
            label,
            "auto {auto} single {single} trig {trig} stopped {stopped}"
        );
    }
    // roll: running -> "Scan" (also when edges trigger), RUN/STOP stopped -> "Stop"
    for (trig, stopped, label) in
        [(false, false, "Scan"), (true, false, "Scan"), (false, true, "Stop")]
    {
        let mut i = inp;
        let facts = StatusFacts {
            stopped,
            auto_sweep: true,
            triggered: trig,
            roll: true,
            ..Default::default()
        };
        (i.roll, i.status) = (true, Status::of(facts));
        assert_eq!(
            live(&i, &mut t, TextBlocks::ALL).mode,
            label,
            "roll trig {trig} stopped {stopped}"
        );
    }
}

/// The trigger source and coupling of the live view (CH2, AC / DC) and the RUN/STOP state.
#[test]
fn live_view_trigger_follows_the_source_and_the_run_state() {
    use crate::main_screen::{LiveText, Status, live};
    let mut inp = ch2_normal_input(live_input());
    let mut t = LiveText::new();
    let v = live(&inp, &mut t, TextBlocks::ALL);
    assert_eq!(v.ch[0].zero_row, crate::cursor::ROW_MIN + crate::main_chrome::ZERO_MARKER_HALF);
    assert_eq!(
        (v.trig_label, v.trig_level, v.trig_level_row, v.mode),
        ("CH2:AC", q("500", "mV"), 119 - 35, "Ready")
    ); // Normal, no edges
    assert_eq!(v.selected(), Some(1));
    let _ = image(|b| crate::main_screen::draw(b, &v));
    inp.trig_ac = false;
    assert_eq!(
        live(&inp, &mut t, TextBlocks::ALL).trig_label,
        "CH2:DC",
        "trigger coupling, not CH2's AC"
    );
    // RUN/STOP: held = "Stop" label (over Auto/Trig) and the stopped marker.
    inp.running = false;
    inp.status = Status::Stop;
    let v = live(&inp, &mut t, TextBlocks::ALL);
    assert_eq!((v.mode, v.running), ("Stop", false));
}

/// The trigger delay, its marker column and the window of the live view follow the horizontal
/// position.
#[test]
fn live_view_trigger_time_follows_the_h_position() {
    use crate::main_screen::{LiveText, Status, live};
    let mut inp = ch2_normal_input(live_input());
    inp.trig_ac = false;
    let mut t = LiveText::new();
    inp.running = true;
    inp.status = Status::Ready;
    // horizontal position: trigger 40 us right = window 20 samples earlier (500 kSa/s).
    inp.h_pos_ps = 40_000_000;
    inp.record =
        crate::main_screen::RecordWindow { samples: 4000, first: 479, shown: 3000, trig: 2000 };
    let v = live(&inp, &mut t, TextBlocks::ALL);
    assert_eq!(
        (v.trig_delay, v.trig_time_col, v.trig_col_bar, v.window),
        ("40.00μs", crate::cursor::TRIG_COL + 2, bar(2000), (bar(479), bar(3479)))
    );
    inp.h_pos_ps = -2_500_000_000_000; // far left: marker kept on screen
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).trig_time_col, crate::cursor::COL_MIN + 4);
    // roll: no trigger position markers in roll (time pentagon tip (col, 30), top-bar triangle row
    // 9)
    inp.h_pos_ps = 0;
    let v = live(&inp, &mut t, TextBlocks::ALL);
    // marker pixels: the look's chrome_tests (roll_hides_the_trigger_markers)
    assert!(v.trig_pos_shown);
    inp.roll = true;
    let v = live(&inp, &mut t, TextBlocks::ALL);
    assert!(!v.trig_pos_shown);
    inp.roll = false;
    inp.h_pos_ps = -2_500_000_000_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).trig_delay, "-2.500s");
}

#[test]
fn look_eng4_digits() {
    let e = |ps: i64| {
        let mut s = crate::text::Text24::new();
        crate::quantity::look_eng4(&mut s, ps, -12, "s").unwrap();
        std::string::String::from(s.as_str())
    };
    assert_eq!(e(1_234_567), "1.234μs");
    assert_eq!(e(-999_999), "-999.9ns");
    // slow timebases: whole seconds, never "1.972ks"
    for (ps, text) in [
        (1_972_000_000_000_000i64, "1972s"),
        (-19_725_000_000_000_000, "-19720s"),
        (999_900_000_000_000, "999.9s"),
    ] {
        assert_eq!(e(ps), text);
    }
}

/// The fw redraws only the top bar (rows 0..KEY_AREA.y0) on a power change; every power state
/// differs there only.
#[test]
fn power_slot_changes_stay_in_the_top_bar() {
    use crate::draw::KEY_AREA;
    use crate::main_screen::{REFERENCE_VIEW, draw};
    let base = image(|b| draw(b, &REFERENCE_VIEW));
    for (bars, external) in [(0, false), (2, true), (3, true), (4, false)] {
        let v = crate::main_screen::MainView {
            power: crate::main_screen::PowerShown {
                battery_bars: Some(bars),
                external,
                ..REFERENCE_VIEW.power
            },
            ..REFERENCE_VIEW
        };
        let other = image(|b| draw(b, &v));
        let rows: Vec<usize> = (0..HEIGHT)
            .filter(|&y| (0..WIDTH).any(|x| base.get(x, y) != other.get(x, y)))
            .collect();
        assert!(!rows.is_empty() || (bars, external) == (4, true), "{bars} {external} not drawn");
        assert!(rows.iter().all(|&y| (y as i32) < KEY_AREA.y0), "{bars} {external}: rows {rows:?}");
    }
}

#[test]
fn battery_bars_follow_the_cell_voltage() {
    use crate::main_screen::battery_bars_next;
    let got: Vec<u8> = [3000, 3499, 3500, 3699, 3700, 3849, 3850, 3999, 4000, 4320]
        .iter()
        .map(|&mv| battery_bars_next(None, mv))
        .collect();
    assert_eq!(got, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4]);
}

/// Readings at a threshold do not toggle a bar: a bar is added 50 mV above its threshold and
/// removed below it.
#[test]
fn battery_bars_do_not_flicker_at_a_threshold() {
    use crate::main_screen::battery_bars_next;
    // 3690 / 3710 mV around the 3.70 V threshold: one bar count (the old plain thresholds gave 1,
    // 2, 1, 2)
    let mut prev = None;
    let mut got = [0u8; 4];
    for (g, mv) in got.iter_mut().zip([3690, 3710, 3690, 3710]) {
        *g = battery_bars_next(prev, mv);
        prev = Some(*g);
    }
    assert_eq!(got, [1, 1, 1, 1]);
    // up: the bar is added at threshold + 50 mV, down: removed below the threshold
    for (t, bars) in [(3500u32, 0u8), (3700, 1), (3850, 2), (4000, 3)] {
        assert_eq!(battery_bars_next(Some(bars), t + 49), bars, "{t}: not yet added");
        assert_eq!(battery_bars_next(Some(bars), t + 50), bars + 1, "{t}: added");
        assert_eq!(battery_bars_next(Some(bars + 1), t), bars + 1, "{t}: kept at the threshold");
        assert_eq!(battery_bars_next(Some(bars + 1), t - 1), bars, "{t}: removed below it");
    }
    // a jump over several levels follows the reading
    assert_eq!(battery_bars_next(Some(0), 4300), 4);
    assert_eq!(battery_bars_next(Some(4), 3000), 0);
}

/// A failed reading keeps the bars for `BAR_HOLD_POLLS` polls, then the symbol is dimmed (None).
#[test]
fn a_failed_battery_reading_keeps_the_bars_for_three_polls() {
    use crate::main_screen::{BAR_HOLD_POLLS, battery_bars_poll};
    assert_eq!(BAR_HOLD_POLLS, 3, "three polls");
    let (mut misses, mut shown) = (0u8, None);
    shown = battery_bars_poll(shown, &mut misses, Some(3800));
    assert_eq!(shown, Some(2));
    for poll in 1..=BAR_HOLD_POLLS {
        shown = battery_bars_poll(shown, &mut misses, None);
        assert_eq!(shown, Some(2), "failed poll {poll}");
    }
    shown = battery_bars_poll(shown, &mut misses, None);
    assert_eq!(shown, None, "the {}th failed poll in a row", BAR_HOLD_POLLS + 1);
    // a reading in between restarts the count; after a gap the plain thresholds apply again
    shown = battery_bars_poll(shown, &mut misses, Some(3710));
    assert_eq!((shown, misses), (Some(2), 0));
    shown = battery_bars_poll(shown, &mut misses, None);
    shown = battery_bars_poll(shown, &mut misses, Some(3710));
    assert_eq!((shown, misses), (Some(2), 0));
    // none yet: stays dimmed
    assert_eq!(battery_bars_poll(None, &mut 0, None), None);
}
