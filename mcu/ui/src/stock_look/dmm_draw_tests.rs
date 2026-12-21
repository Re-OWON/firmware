//! DMM page drawing tests that pin the stock look's geometry and colours (`ui-stock` only, test rule; the
//! fresh look's are fresh_look/dmm_page_tests.rs). Moved unchanged from dmm_tests.rs.
use super::*;
use crate::stock;

#[test]
fn draw_every_state() {
    let mut d = Session::new();
    let _ = crate::tests::image(|b| draw(b, &view(&d)));
    let _ = d.enter();
    let _ = crate::tests::image(|b| draw(b, &view(&d)));
    d.start_timeout();
    let _ = crate::tests::image(|b| draw(b, &view(&d)));
    let _ = d.frame(&DCV);
    d.hold = true;
    let f = crate::tests::image(|b| draw(b, &view(&d)));
    // the big value: pixels of the scaled font left of the unit column, between the bars
    let lit = (60..250).flat_map(|x| (60..125).map(move |y| (x, y))).filter(|&(x, y)| f.get(x, y) != stock::BACKGROUND).count();
    assert!(lit > 300, "big value pixels {}", lit);
    let _ = d.frame(&pl(3, 4, 10001, 0, 1, 0, 0));
    let _ = crate::tests::image(|b| draw(b, &view(&d)));
}

/// 8.5-DMM Fable the REL marker follows the frame flag (b7 bit 6) only; a Trigger press alone draws none.
#[test]
fn rel_marker_from_frame_flag() {
    let mut d = running();
    d.frame(&DCV);
    // REL marker: text at x 40, baseline 150
    let rel_px = |d: &Session| {
        let f = crate::tests::image(|b| draw(b, &view(d)));
        (40..70).flat_map(|x| (138..152).map(move |y| (x, y))).filter(|&(x, y)| f.get(x, y) != stock::BACKGROUND).count()
    };
    assert_eq!(rel_px(&d), 0);
    assert!(matches!(key(&mut d, Key::Trigger), DmmEvent::Run(_)));
    d.frame(&DCV);
    assert_eq!(rel_px(&d), 0, "no REL flag in the frame: no marker");
    d.frame(&pl(3, 2, 0, 0x10, 0x01, 0x20, 0x40));
    assert!(rel_px(&d) > 20, "REL marker drawn");
}

/// 8.5-DMM Fable the start-state frame 30 00 00 00 00 20 00 draws the streaming text and no value.
#[test]
fn streaming_frame_draws_text_not_value() {
    let mut d = running();
    let _ = d.frame(&[0x30, 0, 0, 0, 0, 0x20, 0]);
    let streaming = crate::tests::image(|b| draw(b, &view(&d)));
    let _ = d.frame(&[0x31, 0x00, 0x12, 0x0c, 0x01, 0x20, 0x00]);
    let measuring = crate::tests::image(|b| draw(b, &view(&d)));
    // the big value area (right half, rows 60..120) is empty while streaming and drawn while measuring
    let ink = |f: &crate::Image| (160..310).flat_map(|x| (60..120).map(move |y| (x, y))).filter(|&(x, y)| f.get(x, y) != stock::BACKGROUND).count();
    assert_eq!(ink(&streaming), 0);
    assert!(ink(&measuring) > 50);
}
