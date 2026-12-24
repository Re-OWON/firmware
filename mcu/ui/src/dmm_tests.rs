//! Host tests of the DMM screen (ui dmm_screen: keys, texts, drawing); the session logic is tested in dmm session_tests.
extern crate std;
use crate::dmm_screen::page;
use crate::dmm_screen::*;
use crate::menu::Key;
use dmm::{Func, Input, Link, Session, Target, Variant};

// Drawing tests of one look (file-gated): stock pixels / fresh pixels + the states the fresh mock lacks.
#[cfg(feature = "ui-stock")] #[path = "stock_look/dmm_draw_tests.rs"] mod stock_draw;
#[cfg(not(feature = "ui-stock"))] #[path = "fresh_look/dmm_page_tests.rs"] mod fresh_page;

/// Payload b1..b7 (dmm tests' layout): code/range nibbles, count big endian, b4..b7.
fn pl(code: u8, range: u8, count: u16, b4: u8, b5: u8, b6: u8, b7: u8) -> [u8; 7] {
    let c = count.to_be_bytes();
    [code << 4 | range, c[0], c[1], b4, b5, b6, b7]
}
/// DC V input, range 2, 1.234 V, auto.
const DCV: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0];

fn running() -> Session {
    let mut d = Session::new();
    let _ = d.enter();
    d.link = Link::Running; // as after a first frame, with frames still 0
    d
}

#[test]
fn start_and_fail() {
    let mut d = Session::new();
    assert_eq!(d.enter(), dmm::mode_plan());
    assert_eq!(d.link, Link::Starting);
    // keys wait for the chip
    assert_eq!(key(&mut d, Key::F1), DmmEvent::Ignored);
    d.start_timeout();
    assert_eq!((d.link, d.note), (Link::Failed, "DMM did not start"));
    assert_eq!(key(&mut d, Key::Auto), DmmEvent::Ignored);
    // a frame after the entry: Running, the chip takes keys
    let _ = d.enter();
    assert_eq!(d.frame(&DCV), None);
    assert_eq!(d.link, Link::Running);
    assert!(matches!(key(&mut d, Key::Auto), DmmEvent::Run(_)));
    assert_eq!(d.leave(), dmm::mode_plan());
    assert_eq!(d.link, Link::Off);
}

/// DMM-TOP-RANGE: the recorded DC V frames of ranges 1 to 4 (work/main/logs/dmm_frames_1224.log) send b4 = 0c, 14, 24, 44
/// (bit 2 always set, not decoded) = 4, 3, 2, 1 decimals; range 4 shows 1000.0 V at count 10000 and OL one count above.
/// The count ceiling of the chip is not measured, the overload limits stay.
#[test]
fn dcv_decimals_per_range_and_top_limit() {
    let v = Variant::default();
    for (range, b4, text) in [(1, 0x0c, "0.9876"), (2, 0x14, "9.876"), (3, 0x24, "98.76"), (4, 0x44, "987.6")] {
        let mut d = running();
        let _ = d.frame(&pl(3, range, 9876, b4, 0x01, 0, 0));
        assert_eq!(value_text(&d.shown().unwrap(), v).as_str(), text, "range {range}");
    }
    let mut d = running();
    let _ = d.frame(&pl(3, 4, 10000, 0x44, 0x01, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap(), v).as_str(), "1000.0");
    let _ = d.frame(&pl(3, 4, 10001, 0x44, 0x01, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap(), v).as_str(), "OL");
}

#[test]
fn value_unit_range_text() {
    let mut d = running();
    assert_eq!(pl(3, 2, 1234, 0x10, 0x01, 0x20, 0), DCV);
    assert_eq!(d.frame(&DCV), None);
    let r = d.shown().unwrap();
    let v = Variant::default();
    assert_eq!(value_text(&r, v).as_str(), "1.234");
    assert_eq!(unit_text(&r).as_str(), "V");
    assert_eq!(range_text(&r, v).as_str(), "Auto 20V");
    assert_eq!(func_name(Func::Dcv, r.input), "DC V");
    // negative mV, one decimal, manual
    let _ = d.frame(&pl(1, 1, 500, 0x03, 0x02, 0, 0));
    let r = d.shown().unwrap();
    assert_eq!((value_text(&r, v).as_str(), unit_text(&r).as_str()), ("-50.0", "mV"));
    assert!(range_text(&r, v).as_str().starts_with("Manual "));
    // overload
    let _ = d.frame(&pl(3, 4, 10001, 0, 1, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap(), v).as_str(), "OL");
    // decimals kept: 0.050
    let _ = d.frame(&pl(3, 2, 50, 0x10, 0x01, 0x20, 0));
    assert_eq!(value_text(&d.shown().unwrap(), v).as_str(), "0.050");
}

#[test]
fn ohm_text_per_look() {
    let mut d = running();
    let mut ohm = 0;
    for code in 0..=15u8 {
        for unit_bits in [0u8, 1, 2, 4, 8, 0x10, 0x20, 0x40, 0x80] {
            let _ = d.frame(&pl(code, 6, 1, 0, unit_bits, 0, unit_bits));
            let Some(r) = d.shown() else { continue };
            let (unit, range) = (unit_text(&r), range_text(&r, Variant::default()));
            if cfg!(feature = "ui-stock") {
                assert!(unit.as_str().is_ascii());
                assert!(range.as_str().is_ascii());
                ohm += usize::from(unit.as_str().contains("Ohm"));
            } else {
                assert!(!unit.as_str().contains("Ohm") && !range.as_str().contains("Ohm"));
                ohm += usize::from(unit.as_str().contains('Ω'));
            }
        }
    }
    assert!(ohm > 0, "no ohm unit decoded");
}

#[test]
fn fkeys_run_plans() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let cur = d.state();
    assert_eq!(key(&mut d, Key::F1), DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Acv, low: false })));
    assert_eq!(key(&mut d, Key::F2), DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Dca, low: false })));
    assert_eq!(key(&mut d, Key::F4), DmmEvent::Run(dmm::plan_to(cur, dmm::fkey_target(4, cur).unwrap())));
    // F3 in voltage: low input
    assert_eq!(dmm::fkey_target(3, cur), Some(Target { func: Func::Dcv, low: true }));
    assert_eq!(key(&mut d, Key::F3), DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Dcv, low: true })));
}

#[test]
fn range_auto_rel_keys() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert_eq!(key(&mut d, Key::Measure), DmmEvent::Run(dmm::range_plan(d.state()).unwrap()));
    assert_eq!(key(&mut d, Key::Auto), DmmEvent::Run(dmm::auto_plan()));
    assert_eq!(key(&mut d, Key::Trigger), DmmEvent::Run(dmm::rel_plan(d.state(), false).unwrap()));
    // mV input: RANGE refused with a note; the next key clears it
    let _ = d.frame(&pl(1, 1, 500, 0x03, 0x02, 0, 0));
    assert_eq!(d.state().unwrap().input, Input::MilliV);
    assert_eq!(key(&mut d, Key::Measure), DmmEvent::Redraw);
    assert!(!d.note.is_empty());
    // ACV: REL refused
    assert_eq!(key(&mut d, Key::Trigger), DmmEvent::Redraw);
    assert!(!d.note.is_empty());
    let _ = key(&mut d, Key::Auto);
    assert_eq!(d.note, "");
    // other scope-screen keys are not DMM keys
    assert_eq!(key(&mut d, Key::Up), DmmEvent::Ignored);
}

/// The scope-key note shows in every link state (Off, Starting, Failed), not only Running; the other keys
/// stay Ignored with the link down.
#[test]
fn scope_keys_are_refused_with_a_note_in_every_link_state() {
    let scope = [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor];
    let others = [Key::F1, Key::Auto, Key::Measure, Key::Trigger, Key::RunStop, Key::Save, Key::System, Key::Up];
    let mut off = Session::new();
    let mut starting = Session::new();
    let _ = starting.enter();
    let mut failed = Session::new();
    let _ = failed.enter();
    failed.start_timeout();
    for (name, d) in [("Off", &mut off), ("Starting", &mut starting), ("Failed", &mut failed)] {
        assert_ne!(d.link, Link::Running, "{name}");
        for k in scope {
            assert_eq!(key(d, k), DmmEvent::Redraw, "{name} {k:?}");
        }
        for k in others {
            assert_eq!(key(d, k), DmmEvent::Ignored, "{name} {k:?}");
        }
    }
}

/// CH1/2, HOR and Cursor on the DMM screen are refused with the scope-key note (the fw shows it on
/// the note line); Save and System stay as they were (Ignored here, overlays are).
#[test]
fn scope_keys_are_refused_with_a_note() {
    let mut d = running();
    let _ = d.frame(&DCV);
    for k in [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        assert_eq!(key(&mut d, k), DmmEvent::Redraw, "{k:?}");
        assert!(crate::note::scope_key_refused(k), "{k:?}");
    }
    for k in [Key::Save, Key::System, Key::Up] {
        assert_eq!(key(&mut d, k), DmmEvent::Ignored, "{k:?}");
        assert!(!crate::note::scope_key_refused(k), "{k:?}");
    }
    let mut n = crate::note::Note::new();
    n.scope_key(0, Key::Ch1);
    assert_eq!(n.text(), Some("Scope key - Mode to the scope"));
    for k in [Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        let mut m = crate::note::Note::new();
        m.scope_key(0, k);
        assert_eq!(m.text(), n.text(), "{k:?}: one refusal text for every scope key (UIC-D6)");
    }
    assert_eq!(n.tone(), crate::note::Tone::Hint);
    assert!(n.text().unwrap().len() <= crate::note::MAX_CHARS);
    // the DMM setting does not move
    let before = d.state();
    let _ = key(&mut d, Key::Hor);
    assert_eq!(d.state(), before);
}

#[test]
fn hold_freezes_shown_reading() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(d.hold);
    let other = pl(3, 2, 999, 0x10, 0x01, 0x20, 0);
    let _ = d.frame(&other);
    assert_eq!(d.shown().unwrap().count, 1234);
    assert_eq!(d.last.unwrap().count, 999);
    // REL refused while held
    assert_eq!(key(&mut d, Key::Trigger), DmmEvent::Redraw);
    let _ = key(&mut d, Key::RunStop);
    assert!(!d.hold);
    assert_eq!(d.shown().unwrap().count, 999);
    // an F key clears the hold
    let _ = key(&mut d, Key::RunStop);
    let _ = key(&mut d, Key::F1);
    assert!(!d.hold);
}

/// Stock F keys clear the local hold and send no byte 1 (the stock DMM reference 'Stock UX', function 0x08035458:
/// only SELECT and pattern calls); the chip hold is left alone, ours does the same on every F key.
#[test]
fn fkeys_clear_local_hold_without_chip_hold_byte() {
    for k in [Key::F1, Key::F2, Key::F3, Key::F4] {
        let mut d = running();
        let _ = d.frame(&DCV);
        let _ = key(&mut d, Key::RunStop);
        assert!(d.hold);
        match key(&mut d, k) {
            DmmEvent::Run(plan) => {
                assert!(!plan.steps().contains(&dmm::Step::Key(dmm::ChipKey::Hold)), "{k:?} sends no byte 1");
            }
            other => assert_eq!(other, DmmEvent::Redraw),
        }
        assert!(!d.hold, "{k:?} clears the local hold");
    }
}

/// A hold press with no reading is refused with a note (no plan, no state change); an OL reading
/// is a reading and holds; Run/Stop carries no chip plan (the hold is local).
#[test]
fn hold_refused_without_reading() {
    let mut d = running();
    let _ = d.frame(&[0x30, 0, 0, 0, 0, 0x20, 0]); // the start state: a frame, no reading (Reading::measuring)
    assert!(d.shown().is_none());
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(!d.hold);
    assert_eq!(d.note, "No reading to hold");
    // an OL reading holds
    let _ = d.frame(&pl(3, 4, 10001, 0, 1, 0, 0));
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(d.hold);
    // release
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(!d.hold);
}

/// The Input box names the input only where F3 acts (voltage / current).
#[test]
fn input_box_only_in_volt_and_current() {
    let mut d = running();
    let _ = d.frame(&[0xB0, 0, 0, 0, 0, 0x30, 0]); // Ohm open leads
    assert_eq!(soft_key_labels(&d)[2].1, "-");
    assert_eq!(soft_key_labels(&d)[3], ("R/C", page::OHM, true));
    let _ = d.frame(&DCV);
    assert_eq!(soft_key_labels(&d)[2].1, "V");
    let _ = d.frame(&pl(7, 0, 12, 0, 0x01, 0x20, 0)); // DC mA input
    assert_eq!(soft_key_labels(&d)[2].1, "mA");
    let _ = d.frame(&pl(9, 0, 12, 0, 0x01, 0x20, 0)); // DC uA input: the top bar says "DC uA"
    assert_eq!(func_name(d.state().unwrap().func, d.state().map(|s| s.input)), "DC uA");
    assert_eq!(soft_key_labels(&d)[2].1, "uA");
}

/// The continuity / diode overload frame (count ff ff) shows "OL", not 655.35 / 6.5535.
#[test]
fn cont_diode_ffff_shows_ol() {
    let v = Variant::default();
    for p in [pl(0xB, 0, 0xFFFF, 0x20, 0, 0x20, 0x08), pl(0xB, 0, 0xFFFF, 0x08, 0, 0x20, 0x02)] {
        let r = dmm::decode(&p).unwrap();
        assert_eq!(value_text(&r, v).as_str(), "OL");
    }
}

/// The REL marker is part of the view. Held, a frame with the REL flag changes `rel_active` but not
/// `shown()`; the two views differ. One session viewed twice gives equal views.
#[test]
fn views_differ_by_rel_only() {
    let mut plain = running();
    let _ = plain.frame(&DCV);
    plain.hold = true;
    let mut rel = plain.clone();
    let _ = plain.frame(&DCV);
    let _ = rel.frame(&[DCV[0], DCV[1], DCV[2], DCV[3], DCV[4], DCV[5], 0x40]);
    assert_eq!(plain.shown(), rel.shown(), "held: the same reading on show");
    assert!(!plain.rel_active() && rel.rel_active());
    assert!(view(&plain) != view(&rel));
    assert!(view(&plain) == view(&plain));
}

/// Return = Min/Max/Average on / off, Down = restart (own feature); the texts follow the reading's decimals and unit.
#[test]
fn stats_keys_and_texts() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert!(stats_texts(&view(&d)).is_none());
    // Down while off: a note, nothing collected
    assert_eq!(key(&mut d, Key::Down), DmmEvent::Redraw);
    assert_eq!(d.note, "Min/Max/Avg is off (Return)");
    assert_eq!(key(&mut d, Key::Return), DmmEvent::Redraw);
    assert!(d.stats.on);
    let t = stats_texts(&view(&d)).unwrap();
    assert_eq!(t.each_ref().map(|t| t.as_str()), ["Min ----", "Max ----", "Avg ----"]);
    for c in [1000u16, 3000, 2000] {
        let _ = d.frame(&pl(3, 2, c, 0x10, 0x01, 0x20, 0));
    }
    let t = stats_texts(&view(&d)).unwrap();
    assert_eq!(t.each_ref().map(|t| t.as_str()), ["Min 1.000 V", "Max 3.000 V", "Avg 2.000 V"]);
    // reset restarts; the screen shows dashes until the next frame (the reading on show is the old one)
    assert_eq!(key(&mut d, Key::Down), DmmEvent::Redraw);
    assert_eq!(d.note, "");
    assert_eq!(d.stats.n, 0);
    assert!(d.stats.on);
    // off again
    let _ = key(&mut d, Key::Return);
    assert!(stats_texts(&view(&d)).is_none());
    // the link down: Ignored like every other key
    let mut off = Session::new();
    assert_eq!(key(&mut off, Key::Return), DmmEvent::Ignored);
    assert_eq!(key(&mut off, Key::Down), DmmEvent::Ignored);
}
