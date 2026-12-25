use super::*;
use crate::gen_render::genmod_of_reply;
use crate::raw_record;
use crate::scratch::Scratch;
use crate::setup_reply_tests::{setup_of_reply, setup3_of_reply};
use scope_core::fft::{Peak, RunPeak};
use scope_core::hold::MaskCounts;
use std::fs;
use ui::{HEIGHT, WIDTH};

/// The picture of the text `reply`; 1 = refused.
fn scope_render(
    prefix: &str,
    reply: &str,
    focus: Option<Focus>,
    sets: &[(ui::menu::Setting, u8)],
) -> i32 {
    scope_state(&[reply])
        .map_or(1, |s| super::scope_render(prefix, s, focus, sets).map_or(1, |()| 0))
}

/// The fw's `GEN MOD?` reply (console reply::device::gen_mod) read back reproduces the settings it
/// printed in every
/// mode (the drawn ones: mode + the active mode's values, burst manual / period), and the page
/// drawn with it differs from the
/// one without (modulation on the unit, power-up modulation in the host render = the gap).
/// The `SET <name> <n>` operands of `--scope` reach the menu settings: the Trigger menu page 3 of
/// the unit's power-up readback (Mode Edge: Cond and Time hidden)
/// draws different pixels with `SET TriggerType 1` (Pulse: Cond + Time shown) and again with
/// another `SET TriggerTime`; an unknown name or a bad value is refused.
#[test]
fn scope_set_operands_reach_the_trigger_menu() {
    let reply = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth \
        K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 \
                 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 \
                 SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui 1 0 0 0 \
                 0 0 mres - pk - ln1 - ln2 - cf 0 - \
                 SETUP3 mp 5 2 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -";
    let dir = Scratch::new("scope_set");
    let render = |name: &str, sets: &[&str]| {
        let prefix = dir.join(name);
        let sets: Vec<(ui::menu::Setting, u8)> =
            sets.iter().map(|o| set_of_operand(o).unwrap()).collect();
        assert_eq!(scope_render(prefix.to_str().unwrap(), reply, None, &sets), 0);
        std::fs::read(dir.join(format!("{name}.565"))).unwrap()
    };
    let edge = render("edge", &[]);
    let pulse = render("pulse", &["SET TriggerType 1"]);
    let pulse_t = render("pulse_t", &["SET TriggerType 1", "SET TriggerTime 5"]);
    assert_ne!(edge, pulse, "Pulse shows Cond and Time");
    assert_ne!(pulse, pulse_t, "another Time option");
    assert!(
        set_of_operand("SET Nope 1").is_err()
            && set_of_operand("SET TriggerTime x").is_err()
            && set_of_operand("SET TriggerTime 1 2").is_err()
    );
}

/// A `--scope` reply whose `SETUP2?` ui flags are all 0 needs no SETUP3 (the fw prints it only
/// while a held state is up); a reply with a flag up and
/// no SETUP3 is `SCOPE error`, exit 1 (no held-default render of a flag without its data); the same
/// flag with the SETUP3 reply renders.
#[test]
fn scope_setup3_is_required_only_while_a_ui_flag_is_up() {
    let head = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth \
        K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 \
                dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 \
                SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui";
    let tail = "mres - pk - ln1 - ln2 - cf 0 -";
    let s3 = "SETUP3 mp 5 2 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -";
    let dir = Scratch::new("scope_setup3");
    let prefix = dir.join("s3");
    let run = |reply: &str| scope_render(prefix.to_str().unwrap(), reply, None, &[]);
    assert_eq!(run(&format!("{head} 0 0 0 0 0 0 {tail}")), 0, "all ui flags 0: no SETUP3 needed");
    assert_eq!(
        run(&format!("{head} 1 0 0 0 0 0 {tail}")),
        1,
        "a ui flag up without SETUP3: SCOPE error"
    );
    assert_eq!(run(&format!("{head} 0 0 0 0 0 1 {tail}")), 1, "the note flag alone too");
    assert_eq!(
        run(&format!("{head} 1 0 0 0 0 0 {tail} {s3}")),
        0,
        "the flag with its SETUP3 renders"
    );
}

/// The `ui` tail of the `SETUP2?` reply (console reply/keys.rs test setup2_text_and_worst_case)
/// names every held state; absent or
/// all 0 = none; a value out of range or a short field list is refused.
#[test]
fn setup2_ui_tail_names_the_held_state() {
    let t = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 SETUP2 \
        fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 mres - pk - ln1 - ln2 - cf \
        0 -";
    assert!(setup_of_reply(t).unwrap().held.is_empty());
    assert!(setup_of_reply(&format!("{t} ui 0 0 0 0 0 0")).unwrap().held.is_empty());
    assert_eq!(
        setup_of_reply(&format!("{t} ui 1 0 1 2 0 1")).unwrap().held,
        Held { menu: true, seg: true, image: true, note: true, ..Held::default() }
    );
    assert_eq!(
        setup_of_reply(&format!("{t} ui 0 1 0 1 1 0")).unwrap().held,
        Held { list: true, about: true, selfcal: true, ..Held::default() }
    );
    for bad in ["ui 2 0 0 0 0 0", "ui 0 0 0 3 0 0", "ui 0 0 0 0 0", "ui 0 0 0 0 0 x"] {
        assert!(setup_of_reply(&format!("{t} {bad}")).is_err(), "{bad}");
    }
}

/// The `mres` / `pk` / `ln1` `ln2` / `cf` fields of the `SETUP2?` reply (console reply/keys.rs test
/// setup2_text_and_worst_case) reach the
/// state; a reply without one of them, a short or a non-numeric field is refused.
#[test]
fn setup2_value_fields_round_trip() {
    let t = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 SETUP2 \
        fft off r1 - r2 - r3 - r4 - miss - mask 1 inv 0 0 hold 0 rfr 0 ui 0 0 0 0 0 0";
    assert!(setup_of_reply(t).is_err());
    let full = format!("{t} mres 3 40 pk 1234 -57 1 ln1 10 -3 ln2 - cf 1 1000500");
    let s = setup_of_reply(&full).unwrap();
    assert_eq!(
        (s.mask_counts, s.fft_peak, s.fft_lanes, s.counter),
        (
            Some(MaskCounts { failed: 3, tested: 40 }),
            Some(RunPeak { peak: Peak { bin: 1234, code: -57 }, of_view: true }),
            [Some(Peak { bin: 10, code: -3 }), None],
            (1, Some(1_000_500))
        )
    );
    for gone in [" mres 3 40", " pk 1234 -57 1", " ln1 10 -3", " ln2 -", " cf 1 1000500"] {
        assert!(setup_of_reply(&full.replace(gone, "")).is_err(), "{gone}");
    }
    let n = setup_of_reply(&format!("{t} mres - pk - ln1 - ln2 - cf 0 -")).unwrap();
    assert_eq!(
        (n.mask_counts, n.fft_peak, n.fft_lanes, n.counter),
        (None, None, [None; 2], (0, None))
    );
    for bad in ["mres 3", "pk 1 x 1", "pk 1 2", "ln1 5", "cf 1 x", "cf 1"] {
        assert!(
            setup_of_reply(&format!("{t} mres - pk - ln1 - ln2 - cf 0 - {bad}")).is_err(),
            "{bad}"
        );
    }
}

/// The `SETUP?` text of console `reply::keys` test `setup_text_and_worst_case` (Debug of the enums,
/// here unquoted as the fw prints them) parses
/// back into every field the scope page draws; a reply cut before a key, and a bad value in the
/// first or the second copy of a key, are refused (`kw` = the required `SETUP2?` keyword fields).
#[test]
fn setup_reply_round_trip() {
    use scope_core::{
        acq::{Depth, Slope, Sweep},
        fe::Coupling,
        setup::{AcqMode, Setup},
    };
    use ui::menu::Setting;
    let t = "SETUP tb 15 running true sweep Auto trig 1 lv -33 ch1 on r9 p-12 ch2 off r0 p0 depth \
        K8 hpos -2500000 slope Falling xy 0 mode Peak tac 1 math 2 cpl1 Ac cpl2 Gnd probe1 10 \
        probe2 1 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0";
    let kw = " SETUP2 mres - pk - ln1 - ln2 - cf 0 -";
    let ScopeState { setup: s, running, user: u, .. } =
        setup_of_reply(&format!("{t}{kw}")).unwrap();
    assert!(running);
    assert_eq!(
        (s.tb, s.sweep, s.trig_source, s.trig_level_px, s.depth, s.h_pos_ps, s.slope, s.xy, s.mode),
        (
            15,
            Sweep::Auto,
            scope_core::channel::ChannelId::Ch1,
            -33,
            Depth::K8,
            -2_500_000,
            Slope::Falling,
            false,
            AcqMode::Peak
        )
    );
    assert_eq!(
        (s.ch[0].on, s.ch[0].range, s.ch[0].pos, s.ch[0].coupling),
        (true, 9, -12, Coupling::Ac)
    );
    assert_eq!((s.ch[1].on, s.ch[1].coupling), (false, Coupling::Gnd));
    assert_eq!(
        (u.get(Setting::TriggerCoupling), u.math(), u.probe(0).factor(), u.probe(1).factor()),
        (1, 2, 10, 1)
    );
    let plain = setup_of_reply(
        "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 \
        on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 SETUP2 mres - pk - ln1 - ln2 - cf 0 -",
    )
    .unwrap()
    .setup;
    assert_eq!(
        (plain.depth, plain.h_pos_ps, plain.slope, plain.ch[0].coupling),
        (Setup::default().depth, 0, Slope::Rising, Coupling::Dc)
    );
    // The overlay fields (console reply/keys.rs test setup_text_and_worst_case)
    let t2 = format!(
        "{t} dec 291 why peak show 2 meas 2053 msrc 2 cnt 1 cur 3 2 60 150 100 220 trend 1 seg \
            3{kw}"
    );
    let o = setup_of_reply(&t2).unwrap();
    let u = &o.user;
    assert_eq!(
        (
            u.decode().pack(),
            o.idle,
            u.show(),
            u.measures(),
            u.measure_source(),
            u.get(Setting::Counter),
            u.trend(),
            u.seg_choice()
        ),
        (
            291,
            Some(scope_core::decode::job::Idle::Peak),
            2,
            2053,
            scope_core::measure::Source::Math,
            1,
            true,
            3
        )
    );
    assert_eq!(
        (u.get(Setting::CursorType), u.get(Setting::CursorActive), o.cursors.rows, o.cursors.cols),
        (3, 2, [60, 150], [100, 220])
    );
    assert!(setup_of_reply(&t2.replace("why peak", "why xx")).is_err());
    assert!(setup_of_reply(&t2.replace("cur 3 2 60 150 100 220", "cur 3 2 60")).is_err());
    for (from, to) in [("why off", "why xx"), ("cur 0 0 69 169 110 210", "cur 0 0 69")] {
        assert!(setup_of_reply(&t2.replace(from, to)).is_err(), "{from} as {to}");
    }
    let cut = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0";
    assert!(setup_of_reply(&format!("{cut}{kw}")).is_err());
    assert!(setup_of_reply(&format!("{t}{kw}").replace("depth K8", "depth K9")).is_err());
    let bad = setup_of_reply(&format!("{t}{kw}").replace("cpl1 Ac", "cpl1 Xx"));
    assert!(bad.is_err(), "an unknown coupling name is refused");
}

/// The `SETUP3?` reply (console reply/keys.rs test setup3_text_and_worst_case) is parsed into the
/// held states' detail, the note text unquoted.
#[test]
fn setup3_reply_is_parsed() {
    let t = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 SETUP2 \
        fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui 1 0 1 1 1 1 mres - pk - \
        ln1 - ln2 - cf 0 - SETUP3 mp 4 1 2 0 255 0 on 65000 up 1 sg 8 16 1 5 2 123456 ab 12345 \
        product 4660 1 2 65000 im 0 1 85 3 4660 4 nt 1 \"Saved \\\"x\\\"\" ar - bx -";
    let d = setup3_of_reply(&t[t.find("SETUP3").unwrap()..]).unwrap();
    assert_eq!(
        (d.path, d.on_ms, d.upgrade),
        ([4, 1, 2, 0, 255, 0], 65_000, ui::menu::UpgradeState::Armed)
    );
    assert_eq!(
        (d.seg.count, d.seg.max, d.seg.held, d.seg.finished, d.seg.k, d.seg.ts_clocks),
        (8, 16, true, 5, 2, 123_456)
    );
    assert_eq!(d.about, Some(("12345".into(), "product".into(), 0x1234, Some((1, 2)), 65_000)));
    assert_eq!(
        d.image.map(|n| (n.missing, n.ready, n.id, n.map_rev, n.expect, n.kind)),
        Some((false, 1, 0x55, 3, fpgamap::image::ImageId { id: 0x1234, map_rev: 4 }, None))
    );
    let k = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im 0 1 21444 \
        256 21444 256 4 nt - ar - bx -",
    )
    .unwrap();
    assert_eq!(
        k.image.map(|n| (n.id, n.map_rev, n.expect, n.kind)),
        Some((21444, 256, fpgamap::image::ImageId { id: 21444, map_rev: 256 }, Some(4)))
    );
    let unread = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im 1 0 0 \
        0 21444 256 - nt - ar - bx -",
    )
    .unwrap();
    assert_eq!(unread.image.map(|n| (n.missing, n.kind)), Some((true, None)));
    assert_eq!(d.note, Some((true, "Saved \"x\"".to_string())));
    let r = setup_of_reply(t).unwrap();
    assert_eq!(
        r.held,
        Held { menu: true, seg: true, about: true, selfcal: true, note: true, ..Held::default() }
    );
    assert!(r.ui3.is_some());
    let n = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
    )
    .unwrap();
    assert!(n.about.is_none() && n.image.is_none() && n.note.is_none());
    assert!(setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 bogus 1 nt -").is_err());
    let v2 = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab 1 f 2 - 5 im - nt - ar - bx -",
    )
    .unwrap();
    assert_eq!(v2.about, Some(("1".into(), "f".into(), 2, None, 5)));
}

/// The `ar` / `bx` fields of the `SETUP3?` reply (console reply/keys.rs test
/// setup3_text_and_worst_case) arm the replayed menu and set its box note;
/// a reply without either is refused; an unarmable slot stays in `held` as `confirm`.
#[test]
fn setup3_confirm_and_box_note() {
    let d = setup3_of_reply(
        "SETUP3 mp 4 1 2 0 255 0 on 65000 up 1 sg 8 16 1 5 2 123456 ab 12345 \
        product 4660 1 2 65000 im 0 1 85 3 4660 4 nt 1 \"Saved ?x?\" ar 2 bx 11 \
        \"Run?ning\"",
    )
    .unwrap();
    assert_eq!(d.note, Some((true, "Saved ?x?".to_string())));
    assert_eq!(
        (d.armed, d.item_note),
        (Some(2), Some((ui::menu::Act::SelfCal, "Run?ning".to_string())))
    );
    let n = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
    )
    .unwrap();
    assert!(n.note.is_none() && n.armed.is_none() && n.item_note.is_none());
    let o = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"a b\" ar - bx -",
    )
    .unwrap();
    assert!(
        o.armed.is_none() && o.item_note.is_none() && o.note == Some((false, "a b".to_string()))
    );
    let e = setup3_of_reply(
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 1 \
        \"say \\\"x\\\"\" ar 1 bx - ",
    )
    .unwrap();
    assert_eq!((e.note, e.armed), (Some((true, "say \"x\"".to_string())), Some(1)));
    for older in ["nt 0 \"a b\"", "nt - ar -", "nt - bx -"] {
        assert!(
            setup3_of_reply(&format!(
                "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - {older}"
            ))
            .is_err(),
            "{older}"
        );
    }
    assert!(
        setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar 1 bx 99 \"x\""
        )
        .is_err()
    );
    assert!(
        setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar x bx -"
        )
        .is_err()
    );
    assert!(
        setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar 1 bx 11 \"open"
        )
        .is_err()
    );
}

/// Nt and bx are one quoted text with `"` and `\` escaped by a backslash (console reply/keys.rs
/// `quoted`), read from the raw reply:
/// double spaces, a space at either end, a field-like word (` nt `, ` ar 1 `) and the escapes come
/// back as written; an old reply (`?` for the escapes) parses as before.
#[test]
fn setup3_quoted_text_both_fields() {
    let head = "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - ";
    let tx = |t: &str| setup3_of_reply(&format!("{head}{t}")).unwrap();
    let d = tx("nt 1 \"a  b  \" ar 2 bx 11 \"  x   y\"");
    assert_eq!(
        (d.note, d.armed, d.item_note),
        (
            Some((true, "a  b  ".to_string())),
            Some(2),
            Some((ui::menu::Act::SelfCal, "  x   y".to_string()))
        )
    );
    let d = tx("nt 0 \"q\\\"uote \\\\ nt 1 \" ar 1 bx 11 \"b\\\\x\\\"  \\\\\"");
    assert_eq!(d.note, Some((false, "q\"uote \\ nt 1 ".to_string())));
    assert_eq!(d.armed, Some(1));
    assert_eq!(d.item_note, Some((ui::menu::Act::SelfCal, "b\\x\"  \\".to_string())));
    // the fw writer's worst case (note cut at 44 written characters, box note at 32): 22 and 16
    // escaped quotes
    let w = format!("nt 1 \"{}\" ar 255 bx 11 \"{}\"", "\\\"".repeat(22), "\\\"".repeat(16));
    let d = tx(&w);
    assert_eq!((d.note.unwrap().1, d.item_note.unwrap().1), ("\"".repeat(22), "\"".repeat(16)));
    assert_eq!(
        tx("nt 1 \"Saved ?x?\" ar 2 bx 11 \"Run?ning\"").note,
        Some((true, "Saved ?x?".to_string()))
    );
}

/// The `--scope` run on `operands` with the output prefix `name` in a scratch dir: (its exit code,
/// the .565 picture bytes).
fn scope_picture(name: &str, operands: &[&str]) -> (i32, Vec<u8>) {
    let dir = Scratch::new(&format!("scope_records_{name}"));
    let prefix = dir.join(name).to_str().unwrap().to_string();
    let a: Vec<String> =
        std::iter::once(prefix.clone()).chain(operands.iter().map(|s| s.to_string())).collect();
    let rc = scope_run(&a).map_or(1, |()| 0);
    (rc, fs::read(format!("{prefix}.565")).unwrap_or_default())
}

/// The raw records pinned in the console crate's tests (`CASES` of raw_record.rs) and the text form
/// of the same values give the same
/// scope picture; a mixed operand list (record and text) too; a cut record or a word out of range
/// is `SCOPE error` (1), no panic.
#[test]
fn scope_records_and_their_text_draw_the_same_picture() {
    use raw_record::CASES;
    let rec = |tag: &str, k: usize| {
        CASES.iter().filter(|(r, _)| r.starts_with(&format!("%{tag} "))).nth(k).copied().unwrap()
    };
    // (SETUP, SETUP2, SETUP3) sets: the first of each with its ui flags up and the SETUP3 detail,
    // the zero SETUP2 beside the worst SETUP
    for (n, sets) in [
        [("SETUP", 0), ("SETUP2", 0), ("SETUP3", 0)],
        [("SETUP", 0), ("SETUP2", 1), ("SETUP3", 1)],
        [("SETUP", 1), ("SETUP2", 1), ("SETUP3", 1)],
    ]
    .iter()
    .enumerate()
    {
        let pairs: Vec<(&str, &str)> = sets.iter().map(|&(t, k)| rec(t, k)).collect();
        let records: Vec<&str> = pairs.iter().map(|p| p.0).collect();
        let texts: Vec<&str> = pairs.iter().map(|p| p.1).collect();
        let (rc_t, pic_t) = scope_picture(&format!("t{n}"), &texts);
        let (rc_r, pic_r) = scope_picture(&format!("r{n}"), &records);
        // one text operand holding all replies = the way the unit scripts call it
        let joined = texts.join(" ");
        let (rc_j, pic_j) = scope_picture(&format!("j{n}"), &[joined.as_str()]);
        let mixed = [records[0], texts[1], records[2]];
        let (rc_m, pic_m) = scope_picture(&format!("m{n}"), &mixed);
        assert_eq!(rc_t, rc_r, "set {n}: exit code");
        assert_eq!((rc_t, &pic_t), (rc_j, &pic_j), "set {n}: text in one operand");
        assert_eq!((rc_t, &pic_t), (rc_m, &pic_m), "set {n}: record and text mixed");
        assert_eq!(pic_t, pic_r, "set {n}: records draw the picture of the text");
        // sets 0 and 1 are readable states (a picture); set 2 has the worst-case SETUP words the
        // parser refuses, in both forms alike
        assert_eq!(rc_t, i32::from(n == 2), "set {n}");
        assert_eq!(pic_t.len(), if n == 2 { 0 } else { WIDTH * HEIGHT * 2 }, "set {n}: a picture");
    }
    // the state itself: the same fields from the record and from its text
    for (r, t) in CASES.iter().filter(|(r, _)| r.starts_with("%SETUP ")) {
        // (the worst-case SETUP has probe words the parser refuses: both forms must refuse alike)
        let zero2 = rec("SETUP2", 1).1;
        let (a, b) = (
            setup_of_reply(&format!("{} {zero2}", raw_record::text_of_record(r).unwrap())),
            setup_of_reply(&format!("{t} {zero2}")),
        );
        assert_eq!(a.is_ok(), b.is_ok(), "{r}");
        if let (Ok(a), Ok(b)) = (a, b) {
            assert_eq!(
                format!("{:?}", (&a.setup, a.running, a.idle, &a.held)),
                format!("{:?}", (&b.setup, b.running, b.idle, &b.held)),
                "{r}"
            );
        }
    }
    // the SETUP2 and SETUP3 records through the state's fields: the held list, the counter and the
    // FFT peak
    let (r2, t2) = rec("SETUP2", 0);
    let (r3, t3) = rec("SETUP3", 0);
    let (s1, _) = rec("SETUP", 0);
    let from_rec = setup_of_reply(&format!(
        "{} {} {}",
        raw_record::text_of_record(s1).unwrap(),
        raw_record::text_of_record(r2).unwrap(),
        raw_record::text_of_record(r3).unwrap()
    ))
    .unwrap();
    let from_text = setup_of_reply(&format!("{} {t2} {t3}", rec("SETUP", 0).1)).unwrap();
    assert_eq!(from_rec.held, from_text.held);
    assert_eq!(
        (from_rec.counter, from_rec.fft_peak, from_rec.fft_lanes, from_rec.mask_counts),
        (from_text.counter, from_text.fft_peak, from_text.fft_lanes, from_text.mask_counts)
    );
    assert_eq!(from_rec.ui3.is_some(), from_text.ui3.is_some());
}

#[test]
fn scope_cut_and_out_of_range_records_are_errors_not_panics() {
    let (setup, _) = raw_record::CASES[0];
    let (setup2, _) = raw_record::CASES[3];
    let cut = format!("{}~", &setup[..setup.len() - 2]);
    for (name, ops) in [
        ("cut", vec![cut.as_str(), setup2]),
        ("short", vec![&setup[..setup.len() - 2], setup2]),
        (
            "sweep 3",
            vec![
                "%SETUP peak f 1 3 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 \
                    3 2 3c 96 64 dc 1 3",
                setup2,
            ],
        ),
        ("tag", vec!["%NOPE 1 2"]),
    ] {
        let (rc, pic) = scope_picture(&format!("e-{}", name.replace(' ', "_")), &ops);
        assert_eq!(rc, 1, "{name}");
        assert!(pic.is_empty(), "{name}: no picture");
    }
    // GENMOD: a record, a cut one and an out of range one
    assert!(genmod_of_reply("%GENMOD 1 2710 3e8 1").is_ok());
    assert_eq!(
        genmod_of_reply("%GENMOD 1 2710 3e8 1"),
        genmod_of_reply("GEN MOD SWEEP stop 10000 time 1000 LOG")
    );
    for bad in ["%GENMOD 1 2710 3e8~", "%GENMOD 1 2710", "%GENMOD 7", "%GENMOD 1 2710 3e8 1 5"] {
        assert!(genmod_of_reply(bad).unwrap_err().contains("GENMOD reply"), "{bad}");
    }
}

/// A decode row whose job is idle for the rate (`why rate`, scope-core `Idle::Rate`) draws its
/// reason text "Timebase too slow" after the label: the `--scope` run takes the reply and the
/// picture differs from those of the other reasons (`why peak`, `why off`).
#[test]
fn scope_why_rate_draws_the_reason_after_the_decode_label() {
    let reply = |why: &str| {
        format!(
            "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 \
            hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 \
            dec 291 why {why} show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0"
        )
    };
    let setup2 = "SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 mres - \
        pk - ln1 - ln2 - cf 0 -";
    let pic = |why: &str| scope_picture(&format!("why_{why}"), &[&reply(why), setup2]);
    let (rate, peak, off) = (pic("rate"), pic("peak"), pic("off"));
    assert_eq!(rate.0, 0, "the reply with `why rate` is read");
    assert_ne!(rate.1, peak.1, "the text differs from `Sample mode only`");
    assert_ne!(rate.1, off.1, "a reason is drawn where `off` draws none");
}

/// A list open on a replayed menu: the picture shows the list with its highlight on entry 0, the
/// unit's highlight is not in the reply, so `held` keeps `list` (and drops `menu`, which is drawn).
#[test]
fn an_open_list_stays_held_after_the_menu_replay() {
    // the path code of the Trigger menu as the unit sends it
    let user = ui::menu::UserSettings::new();
    let mut open = ui::menu::Menu::new();
    open.key(&mut user.clone(), ui::screen::fft_items(None), ui::menu::Key::Trigger, 0);
    let mp = open.path_code(&user).map(|c| c.to_string()).join(" ");
    let d = setup3_of_reply(&format!(
        "SETUP3 mp {mp} on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -"
    ))
    .unwrap();
    let mut held = Held { menu: true, list: true, ..Held::default() };
    let menu = replay_menu(&d, &user, None, &mut held);
    assert!(menu.is_open());
    assert_eq!(held, Held { list: true, ..Held::default() });
    let mut held = Held { menu: true, ..Held::default() };
    replay_menu(&d, &user, None, &mut held);
    assert!(held.is_empty());
}
