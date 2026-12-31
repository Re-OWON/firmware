//! Host tests of the DMM screen (ui dmm_screen: keys, texts, drawing); the session logic is tested
//! in dmm session_tests.
extern crate std;
use crate::dmm_screen::page;
use crate::dmm_screen::*;
use crate::menu::Key;
use dmm::{Func, Input, Link, RangeGoal, Session, Target};

// Drawing tests of the page: pixels and the further states.
#[path = "fresh_look/dmm_page_tests.rs"]
mod fresh_page;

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
    d.set_link(Link::Running); // as after a first frame, with frames still 0
    d
}

#[test]
fn start_and_fail() {
    let mut d = Session::new();
    assert_eq!(d.enter(), dmm::mode_plan());
    assert_eq!(d.link(), Link::Starting);
    // keys wait for the chip
    assert_eq!(key(&mut d, Key::F1), DmmEvent::Ignored);
    d.start_timeout();
    assert_eq!((d.link(), d.note()), (Link::Failed, Some(dmm::Note::StartFailed)));
    assert_eq!(key(&mut d, Key::Auto), DmmEvent::Ignored);
    // a frame after the entry: Running, the chip takes keys
    let _ = d.enter();
    assert_eq!(d.frame(&DCV), None);
    assert_eq!(d.link(), Link::Running);
    assert!(matches!(key(&mut d, Key::Auto), DmmEvent::Run(_)));
    assert_eq!(d.leave(), dmm::leave_plan());
    assert_eq!(d.link(), Link::Off);
}

/// The recorded DC V frames of ranges 1 to 4 (a capture from the unit) send b4 = 0c, 14, 24, 44
/// (bit 2 always set, not decoded) = 4, 3, 2, 1 decimals; range 4 shows 1000.0 V at count 10000 and
/// OL one count above. The count ceiling of the chip is not measured, the overload limits stay.
#[test]
fn dcv_decimals_per_range_and_top_limit() {
    for (range, b4, text) in
        [(1, 0x0c, "0.9876"), (2, 0x14, "9.876"), (3, 0x24, "98.76"), (4, 0x44, "987.6")]
    {
        let mut d = running();
        let _ = d.frame(&pl(3, range, 9876, b4, 0x01, 0, 0));
        assert_eq!(value_text(&d.shown().unwrap()).as_str(), text, "range {range}");
    }
    let mut d = running();
    let _ = d.frame(&pl(3, 4, 10000, 0x44, 0x01, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap()).as_str(), "1000.0");
    let _ = d.frame(&pl(3, 4, 10001, 0x44, 0x01, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap()).as_str(), "OL");
}

#[test]
fn value_unit_range_text() {
    let mut d = running();
    assert_eq!(pl(3, 2, 1234, 0x10, 0x01, 0x20, 0), DCV);
    assert_eq!(d.frame(&DCV), None);
    let r = d.shown().unwrap();
    assert_eq!(value_text(&r).as_str(), "1.234");
    assert_eq!(unit_text(&r).as_str(), "V");
    assert_eq!(range_text(&r).as_str(), "Auto 20V");
    assert_eq!(func_name(Func::Dcv, r.input), "DC V");
    // negative mV, one decimal, manual
    let _ = d.frame(&pl(1, 1, 500, 0x03, 0x02, 0, 0));
    let r = d.shown().unwrap();
    assert_eq!((value_text(&r).as_str(), unit_text(&r).as_str()), ("-50.0", "mV"));
    assert!(range_text(&r).as_str().starts_with("Manual "));
    // overload
    let _ = d.frame(&pl(3, 4, 10001, 0, 1, 0, 0));
    assert_eq!(value_text(&d.shown().unwrap()).as_str(), "OL");
    // decimals kept: 0.050
    let _ = d.frame(&pl(3, 2, 50, 0x10, 0x01, 0x20, 0));
    assert_eq!(value_text(&d.shown().unwrap()).as_str(), "0.050");
}

#[test]
fn ohm_unit_is_the_omega_glyph() {
    let mut d = running();
    let mut ohm = 0;
    for code in 0..=15u8 {
        for unit_bits in [0u8, 1, 2, 4, 8, 0x10, 0x20, 0x40, 0x80] {
            let _ = d.frame(&pl(code, 6, 1, 0, unit_bits, 0, unit_bits));
            let Some(r) = d.shown() else { continue };
            let (unit, range) = (unit_text(&r), range_text(&r));
            assert!(!unit.as_str().contains("Ohm") && !range.as_str().contains("Ohm"));
            ohm += usize::from(unit.as_str().contains('Ω'));
        }
    }
    assert!(ohm > 0, "no ohm unit decoded");
}

#[test]
fn fkeys_run_plans() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let cur = d.state();
    assert_eq!(
        key(&mut d, Key::F1),
        DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Acv, low: false }))
    );
    assert_eq!(
        key(&mut d, Key::F2),
        DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Dca, low: false }))
    );
    assert_eq!(
        key(&mut d, Key::F4),
        DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Ohm, low: false })),
        "F4 in voltage: Ohm"
    );
    // F3 in voltage: low input
    assert_eq!(dmm::fkey_target(3, cur), Some(Target { func: Func::Dcv, low: true }));
    assert_eq!(
        key(&mut d, Key::F3),
        DmmEvent::Run(dmm::plan_to(cur, Target { func: Func::Dcv, low: true }))
    );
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
    assert!(d.note().is_some());
    // ACV: REL refused
    assert_eq!(key(&mut d, Key::Trigger), DmmEvent::Redraw);
    assert!(d.note().is_some());
    let _ = key(&mut d, Key::Auto);
    assert_eq!(d.note(), None);
    // other scope-screen keys are not DMM keys
    assert_eq!(key(&mut d, Key::Up), DmmEvent::Ignored);
}

/// The scope-key note shows in every link state (Off, Starting, Failed), not only Running; the
/// other keys stay Ignored with the link down.
#[test]
fn scope_keys_are_refused_with_a_note_in_every_link_state() {
    let scope = [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor];
    let others = [
        Key::F1,
        Key::Auto,
        Key::Measure,
        Key::Trigger,
        Key::RunStop,
        Key::Save,
        Key::System,
        Key::Up,
    ];
    let mut off = Session::new();
    let mut starting = Session::new();
    let _ = starting.enter();
    let mut failed = Session::new();
    let _ = failed.enter();
    failed.start_timeout();
    for (name, d) in [("Off", &mut off), ("Starting", &mut starting), ("Failed", &mut failed)] {
        assert_ne!(d.link(), Link::Running, "{name}");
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
    n.show(0, crate::note::Message::ScopeKey(Key::Ch1));
    assert_eq!(n.text(), Some("Scope key - Mode to the scope"));
    for k in [Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        let mut m = crate::note::Note::new();
        m.show(0, crate::note::Message::ScopeKey(k));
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
    assert!(d.hold());
    let other = pl(3, 2, 999, 0x10, 0x01, 0x20, 0);
    let _ = d.frame(&other);
    assert_eq!(d.shown().unwrap().count, 1234);
    assert_eq!(d.last().unwrap().count, 999);
    // REL refused while held
    assert_eq!(key(&mut d, Key::Trigger), DmmEvent::Redraw);
    let _ = key(&mut d, Key::RunStop);
    assert!(!d.hold());
    assert_eq!(d.shown().unwrap().count, 999);
    // an F key clears the hold
    let _ = key(&mut d, Key::RunStop);
    let _ = key(&mut d, Key::F1);
    assert!(!d.hold());
}

/// F keys clear the local hold and send no byte 1: the chip hold is left alone on every F key.
#[test]
fn fkeys_clear_local_hold_without_chip_hold_byte() {
    for k in [Key::F1, Key::F2, Key::F3, Key::F4] {
        let mut d = running();
        let _ = d.frame(&DCV);
        let _ = key(&mut d, Key::RunStop);
        assert!(d.hold());
        match key(&mut d, k) {
            DmmEvent::Run(plan) => {
                assert!(
                    !plan.steps().contains(&dmm::ChipKey::Hold.step()),
                    "{k:?} sends no byte 1"
                );
            }
            other => assert_eq!(other, DmmEvent::Redraw),
        }
        assert!(!d.hold(), "{k:?} clears the local hold");
    }
}

/// A hold press with no reading is refused with a note (no plan, no state change); an OL reading is
/// a reading and holds; Run/Stop carries no chip plan (the hold is local).
#[test]
fn hold_refused_without_reading() {
    let mut d = running();
    // the start state: a frame, no reading (Reading::measuring)
    let _ = d.frame(&[0x30, 0, 0, 0, 0, 0x20, 0]);
    assert!(d.shown().is_none());
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(!d.hold());
    assert_eq!(d.note(), Some(dmm::Note::NoReadingToHold));
    // an OL reading holds
    let _ = d.frame(&pl(3, 4, 10001, 0, 1, 0, 0));
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(d.hold());
    // release
    assert_eq!(key(&mut d, Key::RunStop), DmmEvent::Redraw);
    assert!(!d.hold());
}

/// Every micro unit of the page is written with the micro sign: beside the value, in the range text
/// and in the top bar.
#[test]
fn the_page_writes_the_micro_sign() {
    let unit = |u| unit_text(&dmm::Reading { unit: u, ..dmm::decode(&DCV).unwrap() });
    assert_eq!(unit(dmm::Unit::MicroA).as_str(), "μA");
    assert_eq!(unit(dmm::Unit::MicroF).as_str(), "μF");
    assert_eq!(unit(dmm::Unit::MicroV).as_str(), "μV");
    let ranges = [3, 4, 5].map(|range| {
        let cap = dmm::decode(&pl(0xE, range, 1234, 0x10, 0, 0x40, 0)).unwrap();
        std::string::String::from(range_text(&cap).as_str())
    });
    assert_eq!(
        ranges.map(|t| t.replace("Manual", "Auto")),
        ["Auto 2μF", "Auto 20μF", "Auto 200μF"]
    );
    assert_eq!(func_name(Func::Dca, Some(Input::MicroA)), "DC μA");
    assert_eq!(func_name(Func::Aca, Some(Input::MicroA)), "AC μA");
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
    let _ = d.frame(&pl(9, 0, 12, 0, 0x01, 0x20, 0)); // the microampere input
    assert_eq!(func_name(d.state().unwrap().func, d.state().map(|s| s.input)), "DC μA");
    assert_eq!(soft_key_labels(&d)[2].1, "μA");
}

/// The continuity / diode overload frame (count ff ff) shows "OL", not 655.35 / 6.5535.
#[test]
fn cont_diode_ffff_shows_ol() {
    for p in [pl(0xB, 0, 0xFFFF, 0x20, 0, 0x20, 0x08), pl(0xB, 0, 0xFFFF, 0x08, 0, 0x20, 0x02)] {
        let r = dmm::decode(&p).unwrap();
        assert_eq!(value_text(&r).as_str(), "OL");
    }
}

/// The REL marker is part of the view. Held, a frame with the REL flag changes `rel_active` but not
/// `shown()`; the two views differ. One session viewed twice gives equal views.
#[test]
fn views_differ_by_rel_only() {
    let mut plain = running();
    let _ = plain.frame(&DCV);
    plain.set_hold(true);
    let mut rel = plain;
    let _ = plain.frame(&DCV);
    let _ = rel.frame(&[DCV[0], DCV[1], DCV[2], DCV[3], DCV[4], DCV[5], 0x40]);
    assert_eq!(plain.shown(), rel.shown(), "held: the same reading on show");
    assert!(!plain.rel_active() && rel.rel_active());
    assert!(view(&plain) != view(&rel));
    assert!(view(&plain) == view(&plain));
}

/// Return = Min/Max/Average on / off, Down = restart (own feature); the texts follow the reading's
/// decimals and unit.
#[test]
fn stats_keys_and_texts() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert!(stats_texts(&view(&d)).is_none());
    // Down while off: a note, nothing collected
    assert_eq!(key(&mut d, Key::Down), DmmEvent::Redraw);
    assert_eq!(d.note(), Some(dmm::Note::StatsOff));
    assert_eq!(key(&mut d, Key::Return), DmmEvent::Redraw);
    assert!(d.stats().on);
    let t = stats_texts(&view(&d)).unwrap();
    assert_eq!(t.each_ref().map(|t| t.as_str()), ["Min ----", "Max ----", "Avg ----"]);
    for c in [1000u16, 3000, 2000] {
        let _ = d.frame(&pl(3, 2, c, 0x10, 0x01, 0x20, 0));
    }
    let t = stats_texts(&view(&d)).unwrap();
    assert_eq!(t.each_ref().map(|t| t.as_str()), ["Min 1.000 V", "Max 3.000 V", "Avg 2.000 V"]);
    // reset restarts; the screen shows dashes until the next frame (the reading on show is the old
    // one)
    assert_eq!(key(&mut d, Key::Down), DmmEvent::Redraw);
    assert_eq!(d.note(), None);
    assert_eq!(d.stats().n, 0);
    assert!(d.stats().on);
    // off again
    let _ = key(&mut d, Key::Return);
    assert!(stats_texts(&view(&d)).is_none());
    // the link down: Ignored like every other key
    let mut off = Session::new();
    assert_eq!(key(&mut off, Key::Return), DmmEvent::Ignored);
    assert_eq!(key(&mut off, Key::Down), DmmEvent::Ignored);
}

/// A key without a function on the DMM screen (arrows) leaves the note and the SCPI range goal
/// alone.
#[test]
fn keys_without_a_dmm_function_keep_the_note_and_the_range_goal() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let goal = RangeGoal { index: 3, presses: 2, wait: 1 };
    d.set_range_goal(Some(goal));
    d.set_note(dmm::Note::RangeNotReached);
    for k in [Key::Up, Key::Left, Key::Right] {
        assert_eq!(key(&mut d, k), DmmEvent::Ignored, "{k:?}");
        assert_eq!(
            (d.range_goal(), d.note()),
            (Some(goal), Some(dmm::Note::RangeNotReached)),
            "{k:?}"
        );
    }
    // a DMM key still ends both
    let _ = key(&mut d, Key::Auto);
    assert_eq!((d.range_goal(), d.note()), (None, None));
}

/// An F key without a target (F3 in Ohm, Cont, Diode and Cap) changes nothing: the hold, the shown
/// reading, the note and the SCPI range goal stay; an F key with a target still clears the hold and
/// the note.
#[test]
fn an_f_key_without_a_target_changes_nothing() {
    // Ohm, Cont, Diode (b7 bits as `dmm::decode`) and Cap
    for (code, b7) in [(0xB, 0), (0xB, 0x08), (0xB, 0x02), (0xE, 0)] {
        let mut d = running();
        let _ = d.frame(&pl(code, 2, 1234, 0, 0, 0, b7));
        let goal = RangeGoal { index: 3, presses: 2, wait: 1 };
        let _ = key(&mut d, Key::RunStop);
        assert!(d.hold(), "code {code:#x} b7 {b7:#x}: held");
        let _ = d.frame(&pl(code, 2, 999, 0, 0, 0, b7));
        d.set_range_goal(Some(goal));
        d.set_note(dmm::Note::RangeNotReached);
        let shown = d.shown().map(|r| r.count);
        assert_eq!(shown, Some(1234), "code {code:#x} b7 {b7:#x}: the held reading");
        assert_eq!(
            dmm::fkey_target(3, d.state()),
            None,
            "code {code:#x} b7 {b7:#x}: F3 has no target"
        );
        let _ = key(&mut d, Key::F3);
        assert!(d.hold(), "code {code:#x} b7 {b7:#x}: F3 keeps the hold");
        assert_eq!(d.shown().map(|r| r.count), shown, "code {code:#x} b7 {b7:#x}");
        assert_eq!(
            (d.range_goal(), d.note()),
            (Some(goal), Some(dmm::Note::RangeNotReached)),
            "code {code:#x} b7 {b7:#x}"
        );
        // F1 has a target: it clears the hold, the note and the goal
        assert!(matches!(key(&mut d, Key::F1), DmmEvent::Run(_)));
        assert!(!d.hold());
        assert_eq!((d.range_goal(), d.note()), (None, None));
    }
}

/// The REL refusal says what `dmm::rel_plan` refuses (AC and a held display), nothing it allows.
#[test]
fn rel_refusal_text_names_ac_and_hold() {
    let t = note_text(Some(dmm::Note::RelRefused));
    assert!(t.contains("AC") && t.contains("held"), "{t}");
    assert!(!t.contains("DC") && !t.contains("resistance"), "{t}");
}

/// With the display held, the statistics of another quantity (SCPI CONFigure) carry the unit of
/// that quantity, not the unit of the held reading.
#[test]
fn stats_of_a_new_quantity_while_held_use_its_unit() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = key(&mut d, Key::Return);
    let _ = key(&mut d, Key::RunStop);
    let _ = d.frame(&pl(1, 1, 500, 0x03, 0x02, 0, 0));
    assert_eq!(d.shown().unwrap().count, 1234, "the display is held");
    let t = stats_texts(&view(&d)).unwrap();
    assert!(
        t[0].as_str().ends_with(" mV") && t[2].as_str().starts_with("Avg "),
        "{:?}",
        t[0].as_str()
    );
}

/// Every text that a log's Start, Stop or end leaves in the menu item's box stands in the box, not
/// over the next one.
#[test]
fn a_log_note_fits_the_item_box() {
    use crate::note::FileResult::{Busy, Exists, LogFull, LogStopped, Saved};
    use dmm::Note::{DecodeOff, File, Logging, NoDecode, NoLogHere, Rolls, Stopped, Stopping};
    let refusals = [DecodeOff, NoDecode, Rolls, Stopped, NoLogHere, File(Busy)];
    let states = [Logging, Stopping];
    let ends = [Saved, Exists, LogFull, LogStopped].map(File);
    for note in refusals.into_iter().chain(states).chain(ends) {
        let text = note_text(Some(note));
        let width = crate::draw::text_width(text);
        assert!(width <= crate::menu::ITEM_TEXT_PX, "{text}: {width} px");
    }
}

/// A failed save on the DMM screen reads as it does on the scope screen ("Drive full - not saved"),
/// not as the bare word ("Full"): the text is the one `note.rs` owns.
#[test]
fn dmm_file_note_reads_as_the_scope_note() {
    use crate::note::{FileResult, Message, Note};
    for r in [FileResult::Full, FileResult::Busy, FileResult::WriteError] {
        let mut n = Note::new();
        assert!(n.show(0, Message::File(r, "")));
        assert_eq!(note_text(Some(dmm::Note::File(r))), n.text().unwrap(), "{r:?}");
        assert_ne!(note_text(Some(dmm::Note::File(r))), r.word(), "{r:?}");
    }
    // the results without a longer text keep their word
    assert_eq!(note_text(Some(dmm::Note::File(FileResult::NoDrive))), "No drive");
}

/// The texts a view of `d` gives, as one string.
fn stats_line(d: &Session) -> std::string::String {
    let t = stats_texts(&view(d)).unwrap();
    t.each_ref().map(|t| t.as_str()).join(" | ")
}

/// Case A: 4.700 kOhm measured, the leads lifted, the chip ranges up and sends OL on a MOhm range:
/// the values stay 4.700 kOhm (not 4.700 MOhm).
#[test]
fn stats_keep_their_unit_when_an_ol_frame_ranges_up() {
    let kohm = pl(0xB, 2, 4700, 0x10, 0x01, 0x20, 0);
    let unit = unit_text(&dmm::decode(&kohm).unwrap());
    let mut d = running();
    let _ = d.frame(&kohm);
    let _ = key(&mut d, Key::Return);
    let _ = d.frame(&kohm);
    let _ = d.frame(&pl(0xB, 5, 0xFFFF, 0x00, 0x01, 0x20, 0));
    let u = unit.as_str();
    let want = std::format!("Min 4.700 {u} | Max 4.700 {u} | Avg 4.700 {u}");
    assert_eq!(stats_line(&d), want);
}

/// Case B: statistics on in DC V (5.000 V), the function changes to Ohm / Continuity / Diode with
/// open leads (every frame OL): the statistics restart, "Min ----", no 5.000 MOhm.
#[test]
fn stats_restart_when_the_new_function_only_sends_ol() {
    for ol in [
        pl(0xB, 5, 0xFFFF, 0x00, 0x01, 0x20, 0),
        pl(0xB, 0, 0xFFFF, 0x20, 0, 0x20, 0x08),
        pl(0xB, 0, 0xFFFF, 0x08, 0, 0x20, 0x02),
    ] {
        let mut d = running();
        let _ = d.frame(&DCV);
        let _ = key(&mut d, Key::Return);
        let _ = d.frame(&DCV);
        let _ = d.frame(&ol);
        assert_eq!(stats_line(&d), "Min ---- | Max ---- | Avg ----", "{ol:02x?}");
    }
}

/// Case C: a frame that measures nothing on another input (no function named): the old values stay
/// with the unit and the decimals they were measured in, never a bare number.
#[test]
fn stats_keep_their_unit_while_no_function_is_named() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = key(&mut d, Key::Return);
    let _ = d.frame(&pl(3, 2, 5000, 0x10, 0x01, 0x20, 0));
    let _ = d.frame(&[0xC0, 0, 0, 0, 0, 0x20, 0]); // code C: no function, no input
    assert!(d.last_function().is_none());
    assert_eq!(stats_line(&d), "Min 5.000 V | Max 5.000 V | Avg 5.000 V");
}

/// The statistics texts of a session after `frames`, statistics switched on first (Return).
fn stats_lines(frames: &[[u8; 7]]) -> [std::string::String; 3] {
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = key(&mut d, Key::Return);
    for f in frames {
        let _ = d.frame(f);
    }
    stats_texts(&view(&d)).unwrap().each_ref().map(|t| t.as_str().into())
}

/// 1.000 MOhm, then 100.0 Ohm (same function, input and family: no restart). The maximum is 1 MOhm,
/// never the cut `214748.4`; the unit of the latest reading holds where the value fits.
#[test]
fn stats_ohm_range_4_then_range_0_shows_the_maximum_in_the_larger_unit() {
    let lines = stats_lines(&[
        pl(0xB, 4, 1000, 0x10, 0x01, 0x20, 0), // 1.000 MOhm
        pl(0xB, 0, 1000, 0x00, 0x01, 0x20, 0), // 100.0 Ohm
    ]);
    assert_eq!(lines, ["Min 100.0 Ω", "Max 1.000 MΩ", "Avg 500.05 kΩ"]);
}

/// 150.0 Ohm, then 4.700 MOhm: the minimum in MOhm would be 0.000, which reads as a short.
#[test]
fn stats_minimum_too_small_for_the_latest_unit_is_not_shown_as_zero() {
    let lines = stats_lines(&[
        pl(0xB, 0, 1500, 0x00, 0x01, 0x20, 0), // 150.0 Ohm
        pl(0xB, 5, 4700, 0x10, 0x01, 0x20, 0), // 4.700 MOhm
    ]);
    assert_eq!(lines, ["Min 150.0 Ω", "Max 4.700 MΩ", "Avg 2.350 MΩ"]);
    // shorted leads, the last digit jumps: the mean is no reading of its own
    let volts = |count| pl(0x3, 1, count, 0x0C, 0x01, 0x20, 0);
    let lines = stats_lines(&[volts(0), volts(0), volts(1)]);
    assert_eq!(lines, ["Min 0.0000 V", "Max 0.0001 V", "Avg 0.0000 V"]);
}

/// The average alone cut: three readings of 1 MOhm and one of 100 Ohm average to 750.025 kOhm.
#[test]
fn stats_average_above_the_i32_range_of_the_latest_unit_is_not_cut() {
    let m = pl(0xB, 4, 1000, 0x10, 0x01, 0x20, 0);
    let lines = stats_lines(&[m, m, m, pl(0xB, 0, 1000, 0x00, 0x01, 0x20, 0)]);
    assert_eq!(lines[2], "Avg 750.03 kΩ");
}

/// A capacitance pair: 500.0 uF, then 1.000 nF (the chip ranges down in capacitance too).
#[test]
fn stats_capacitance_uf_against_nf_is_not_cut() {
    let lines = stats_lines(&[
        pl(0xE, 5, 5000, 0x00, 0x01, 0x60, 0), // 500.0 uF
        pl(0xE, 2, 1000, 0x10, 0x01, 0xA0, 0), // 1.000 nF
    ]);
    assert_eq!(lines, ["Min 1.000 nF", "Max 500.00 μF", "Avg 250.00 μF"]);
}

/// A negative extreme: -1000.0 V, then 10.0 mV on the same DC V input.
#[test]
fn stats_negative_extreme_is_not_cut() {
    let lines = stats_lines(&[
        pl(3, 4, 10000, 0x01, 0x01, 0x20, 0), // -1000.0 V
        pl(3, 1, 100, 0x02, 0x01, 0x20, 0),   // 10.0 mV
    ]);
    assert_eq!(lines, ["Min -1000.0 V", "Max 10.0 mV", "Avg -500.00 V"]);
}

/// the widest statistics text (label, sign, 5 digits of one kind, decimals, widest unit) fits the
/// buffer and its column on the screen, every unit and every decimal count.
#[test]
fn stats_texts_fit_their_column() {
    use dmm::Unit::*;
    use dmm::stats::{MAX_COUNT, Stat, StatValue};
    let [x0, x1, x2] = page::STATS_AT.0;
    let room = [x1 - x0, x2 - x1, 320 - x2];
    let units =
        [Ohm, KOhm, MOhm, MicroA, MilliA, A, PicoF, NanoF, MicroF, MilliF, MicroV, MilliV, V];
    let mut widest = 0;
    for unit in units {
        for exp in 1..=4 {
            for digit in 0..=9u32 {
                let count = (digit * 11111).min(MAX_COUNT);
                let v = StatValue { count, negative: true, exp, unit };
                for (label, room) in ["Min ", "Max ", "Avg "].into_iter().zip(room) {
                    let t = dmm::text::stat_text(label, &Stat::Value(v));
                    let w = crate::face::FACE_S.width(t.as_str());
                    assert!(w <= room, "{:?} is {w} px in {room}", t.as_str());
                    widest = widest.max(w);
                }
            }
        }
    }
    assert!(widest > 60, "the measure works: {widest}");
}
