//! Tests pinning the stock look's geometry and colours (test rule: file-gated to feature `ui-stock`, lib.rs).
//! Moved unchanged from main_screen.rs (focus_highlight_tests), tests.rs (screen_crc_golden) and screen_tests.rs (the
//! corpus band-hash golden).

extern crate std;
use crate::*;
use crate::tests::{frame_crc, image};
use std::vec::Vec;

/// Every test screen keeps its exact pixels (a drawing change must update the golden on purpose,
/// after the host PNG / stock compare). Golden = CRC-32 of the 38,400 frame bytes.
#[test]
fn screen_crc_golden() {
    const GOLDEN: [(&str, u32); 7] = [
        ("key", 0x2062FA5F),
        ("palette", 0x37040492),
        ("skeleton", 0x4C9C534E),
        ("main", 0xBD999934),
        ("menu", 0xA77BB0A3), // CH1 page 1 F4 = Next ("1/3": LPF cutoff on page 3), was 0xE01DF337
        ("cursor_t", 0x712616EB), // 2026-12-17: time lines named "A"/"B" (labels, readouts), was 0xC3F419F4
        ("cursor_v", 0x0DB90E27), //, was 0x4746CDC7
    ];
    assert_eq!(screens::ALL.len(), GOLDEN.len());
    let mut got = Vec::new();
    for ((name, draw), (gname, _)) in screens::ALL.iter().zip(GOLDEN.iter()) {
        assert_eq!(name, gname);
        let f = image(|b| draw(b));
        // goldens taken in the earlier k ^ 1 nibble order: CRC of the nibble-swapped bytes = same pixels in natural order
        let v1: Vec<u8> = f.as_bytes().iter().map(|b| b.rotate_left(4)).collect();
        got.push((*name, frame_crc(&v1)));
    }
    assert_eq!(frame_crc(b"123456789"), 0xCBF4_3926, "crc32 check value");
    assert_eq!(got, GOLDEN.to_vec(), "screen CRCs changed");
}

/// Band hashes of the corpus recorded on the code before (HEAD 532d9a4be: every text formatted in every band).
const GOLDEN: [(&str, [u64; BANDS]); 8] = [
    ("plain", [
        16720129775971959585, 14009144532777713409, 6482413259580057286, 15870390061943707293, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
    ("held", [
        9046997698435889069, 6450951642693418764, 6482413259580057286, 15870390061943707293, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
    ("volt cursors focused", [
        16720129775971959585, 14009144532777713409, 4488975654710083126, 12750196764216538063, 8736635295697256297, 5691126848827081459,
        17559817510492553633, 17329193131131031458, 14078363186880129805, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 16052198942552188978, 3114948841695003856, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
    // Time lines and readouts named "A"/"B" (were "a"/"b"): bands 2..=5
    ("time cursors", [
        16720129775971959585, 14009144532777713409, 16928757721557454280, 3720721863377821202, 10172380626046829420, 3682337060037415090,
        5886756150421244378, 3767206053640075606, 13898912619358706600, 3583868111307088005, 3583868111307088005, 3583868111307088005,
        3583868111307088005, 3583868111307088005, 5356425224439227579, 12986677910876725733, 3583868111307088005, 3583868111307088005,
        3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005,
        3583868111307088005, 3583868111307088005, 3583868111307088005, 13911067674758791893, 18136599818181401713, 1536793422336494290,
    ]),
    ("fft", [
        16720129775971959585, 14009144532777713409, 14995024725740334630, 10543028040086493202, 2531665099957048370, 4621979975625520821,
        8022463871302929947, 4127298505801313929, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
    // Time lines and readouts named "A"/"B": bands 2..=5
    ("fft + time cursors + refs", [
        16720129775971959585, 14009144532777713409, 16928757721557454280, 3720721863377821202, 17553011223207524491, 14701278130350038042,
        4958841894162239088, 6533635035636005382, 16600172715848387368, 11698804142979064132, 13530953683234744408, 10253163628369337200,
        16386412339634291410, 3769828117384772346, 5356425224439227579, 12986677910876725733, 3583868111307088005, 3583868111307088005,
        3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005, 3583868111307088005,
        3583868111307088005, 3583868111307088005, 3583868111307088005, 13911067674758791893, 18136599818181401713, 1536793422336494290,
    ]),
    ("volt cursors + refs", [
        16720129775971959585, 14009144532777713409, 2455231534495085638, 12183484787115216420, 5292967022335535895, 12670914503628357752,
        5849811274517981229, 3090280070934819603, 2348206570416606578, 8796525504271174682, 3418596688470878541, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 16052198942552188978, 3114948841695003856, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
    ("refs missing only", [
        16720129775971959585, 14009144532777713409, 15633046488889308190, 8776521502111537923, 11477011902513189125, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 8516020674704973855, 1970790832218059953, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581, 2516479697574268581,
        2516479697574268581, 2516479697574268581, 2516479697574268581, 18345398428944212869, 18136599818181401713, 1536793422336494290,
    ]),
];

/// All 30 band images of every corpus screen equal the ones drawn before the row guards.
#[test]
fn row_guards_keep_all_band_images_of_the_corpus() {
    let now = crate::screen_tests::corpus_hashes();
    assert_eq!(now.len(), GOLDEN.len());
    for ((name, hashes), (gname, golden)) in now.iter().zip(GOLDEN.iter()) {
        assert_eq!(name, gname);
        for b in 0..BANDS {
            assert_eq!(hashes[b], golden[b], "{name}: band {b} differs from the pre-guard image");
        }
    }
}

/// Focus highlight (design.md 3.1.1 "How the user sees it"): exactly one focus = its readout boxes light grey.
mod focus_highlight {
    use crate::main_screen::*;
    use crate::{stock, Code};
    use crate::tests::image;
    use fpgamap::focus::Focus;

    /// One interior pixel (no text) per box: CH1, CH2, `M:`, `T:`, trigger box.
    const PROBES: [(usize, usize); 5] = [(4, 224), (73, 224), (53, 3), (220, 3), (220, 224)];
    const NAMES: [&str; 5] = ["CH1 box", "CH2 box", "M: box", "T: box", "trigger box"];

    fn lit(focus: Focus) -> [bool; 5] {
        let img = image(|b| focus_demo(b, focus));
        PROBES.map(|(x, y)| {
            let c = img.get(x, y);
            assert!(c == stock::LIGHT_GREY || c == stock::PANEL, "probe ({x},{y}) is a box interior: {c:?}");
            c == stock::LIGHT_GREY
        })
    }

    fn assert_lit(focus: Focus, want: [bool; 5]) {
        let got = lit(focus);
        for i in 0..5 {
            assert_eq!(got[i], want[i], "{focus:?}: {} highlighted = {}", NAMES[i], got[i]);
        }
    }

    #[test]
    fn focus_ch1_highlights_only_the_ch1_box() {
        assert_lit(Focus::Channel(0), [true, false, false, false, false]);
    }

    #[test]
    fn focus_ch2_highlights_only_the_ch2_box() {
        assert_lit(Focus::Channel(1), [false, true, false, false, false]);
    }

    #[test]
    fn focus_hor_highlights_the_m_and_t_boxes() {
        assert_lit(Focus::Horizontal, [false, false, true, true, false]);
    }

    #[test]
    fn focus_trig_highlights_the_trigger_and_t_boxes() {
        assert_lit(Focus::Trigger, [false, false, false, true, true]);
    }

    #[test]
    fn focus_cursor_highlights_none_of_the_three_readouts() {
        // the cursor readout box is ui::cursor's; the channel box must not stay lit
        assert_lit(Focus::Cursor, [false; 5]);
    }

    #[test]
    fn focus_fft_highlights_the_ch2_box() {
        assert_lit(Focus::Fft, [false, true, false, false, false]);
    }

    #[test]
    fn highlighted_text_is_black_on_light_grey() {
        // M: text pixels in HOR focus are black (selected style), white when not focused
        let ink = |focus| {
            let img = image(|b| focus_demo(b, focus));
            let mut c = [0usize; 16];
            for y in 3..17 {
                for x in 55..100 {
                    c[img.get(x, y).value() as usize] += 1;
                }
            }
            c
        };
        let (hor, ch1) = (ink(Focus::Horizontal), ink(Focus::Channel(0)));
        assert!(hor[Code::BLACK.value() as usize] > 0 && hor[Code::WHITE.value() as usize] == 0, "HOR: M: text black");
        assert!(ch1[Code::WHITE.value() as usize] > 0, "CH1: M: text white");
    }
}

/// Roll review no trigger position markers in roll (look geometry: probe time pentagon tip (col, 30), top-bar triangle row 9).
#[test]
fn roll_hides_the_trigger_markers() {
    use crate::main_screen::{draw, MainView, STOCK_REFERENCE};
    let on = image(|b| draw(b, &STOCK_REFERENCE));
    let off = image(|b| draw(b, &MainView { trig_pos_shown: false, ..STOCK_REFERENCE }));
    let (t, k) = (STOCK_REFERENCE.trig_time_col as usize, STOCK_REFERENCE.trig_col_bar as usize);
    assert_eq!(on.get(t, 30), stock::ORANGE);
    assert_eq!(on.get(k, 9), stock::LIGHT_GREY);
    assert_ne!(off.get(t, 30), stock::ORANGE);
    assert_ne!(off.get(k, 9), stock::LIGHT_GREY);
}

/// `live()` prints the sample rate and the Math scale with this look's kilo glyph ("K"); the no-prefix group keeps its space.
#[test]
fn live_chrome_uses_the_looks_kilo_glyph() {
    use crate::main_screen::{live, Coupling, LiveChannel, LiveInput, LiveText, PowerInput, TextBlocks};
    let ch = LiveChannel { on: true, coupling: Coupling::Dc, vdiv_uv: 10_000_000, amp: false, pos_px: 0 };
    let mut inp = LiveInput {
        acq_mode: fpgamap::start::AcqMode::Sample,
        acq_lp: false,
        ets: fpgamap::hold::EtsState::Off,
        running: true,
        stopped: false,
        auto_sweep: true,
        single: false,
        triggered: false,
        roll: false,
        tb_label: "500us",
        ch: [ch, ch],
        rate_milli_sps: 250_000_000,
        trig_source: 0,
        rising: true,
        trig_level_px: 25,
        trig_ac: false,
        trig_mean_px: 0,
        focus: fpgamap::focus::Focus::Channel(0),
        h_pos_ps: 0,
        tb_ps: 500_000_000,
        record: (4000, 499, 3000),
        power: PowerInput { battery_mv: Some(3800), external: false, low_battery_off: false },
        math: None,
    };
    let mut t = LiveText::new();
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "250KSa/s");
    inp.rate_milli_sps = 1_250_000_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "1.25MSa/s");
    inp.rate_milli_sps = 250_000;
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).sample_rate, "250 Sa/s");
    // Math Mul of two 100 V/div lanes (10X probes): 1e16 uV^2 = 10 kV^2, in the CH2 chrome box and in `math_scale_text`.
    inp.math = Some(fpgamap::chan_math::Unit::Uv2(10_000_000_000_000_000));
    assert_eq!(live(&inp, &mut t, TextBlocks::ALL).ch[1].scale, "10.0KV^2");
    let mut m = crate::text::Text24::new();
    crate::main_screen::math_scale_text(&mut m, fpgamap::chan_math::Unit::Uv2(10_000_000_000_000_000)).unwrap();
    assert_eq!(m.as_str(), "10.0KV^2");
}
