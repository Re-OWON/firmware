//! Host tests of the note line (ui/src/note.rs): per text, the state that produces it -> the note
//! string and tone, and the rows drawn: only inside the note band, nothing of the trace area outside it changes.
extern crate std;
use crate::draw::KEY_AREA;
use crate::gen_screen::{Field, GenUi};
use crate::gen_tests::Rig;
use crate::menu::Key;
use crate::note::*;
use crate::selfcal_note::SelfCalNote;
use crate::tests::image;
use crate::{Code, Frame, HEIGHT, WIDTH, palette};
use fpgamap::selfcal::Fail;
use std::vec::Vec;

/// The screens the note draws over (it shows in every mode): scope reference, GEN, DMM.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn screens() -> [(&'static str, std::boxed::Box<dyn Fn(&mut Frame)>); 3] {
    [
        ("scope", std::boxed::Box::new(crate::main_screen::reference)),
        (
            "gen",
            std::boxed::Box::new(|f: &mut Frame| {
                crate::gen_screen::draw(
                    f,
                    &crate::gen_screen::view(&crate::gen_screen::GenSettings::new(), &GenUi::new()),
                );
            }),
        ),
        (
            "dmm",
            std::boxed::Box::new(|f: &mut Frame| {
                crate::dmm_screen::draw(f, &crate::dmm_screen::view(&dmm::Session::new()));
            }),
        ),
    ]
}

/// The note shows `want` in `tone`; with it drawn, every changed pixel of every screen lies inside
/// the note's own rectangle (the `BAND` rows, centred, at most MAX_CHARS wide), the text ink has
/// the tone's colour (`tone_ink`), the box is framed with LINE, and the band is part of the trace
/// area (so nothing outside it, bars included, is touched).
/// The unit gap and the Ohm text of the GEN limit notes (touching, the omega).
const GAP: &str = "";
const OHM: &str = "\u{3a9}";

#[expect(
    clippy::assertions_on_constants,
    reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
)]
fn check(note: &Note, want: &str, tone: Tone) {
    assert_eq!(note.text(), Some(want));
    assert_eq!(note.tone(), tone);
    assert!(want.len() <= MAX_CHARS, "{want}");
    let area = note.area().expect("area while shown");
    assert_eq!((area.y0, area.y1), (BAND.y0, BAND.y1));
    assert!(
        area.x0 >= KEY_AREA.x0 && area.x1 <= KEY_AREA.x1,
        "inside the trace area columns: {area:?}"
    );
    assert!(BAND.y0 > KEY_AREA.y0 && BAND.y1 < KEY_AREA.y1);
    assert_eq!(area.x0 + area.x1 + 1, WIDTH as i32, "centred");
    let ink = tone_ink(tone);
    for (name, draw) in screens() {
        let base = image(|f| draw(f));
        let with = image(|f| {
            draw(f);
            note.draw(f);
        });
        let mut changed: Vec<(i32, i32)> = Vec::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if base.get(x, y) != with.get(x, y) {
                    changed.push((x as i32, y as i32));
                }
            }
        }
        assert!(!changed.is_empty(), "{name}: {want} draws nothing");
        assert!(
            changed.iter().all(|&(x, y)| area.contains(x, y)),
            "{name}: {want} draws outside its band"
        );
        let inked = (area.x0..=area.x1)
            .flat_map(|x| (BAND.y0..=BAND.y1).map(move |y| (x, y)))
            .filter(|&(x, y)| with.get(x as usize, y as usize) == ink)
            .count();
        assert!(inked > 20, "{name}: {want} has no {ink:?} ink ({inked})");
        // the border is the LINE frame; inside it the PANEL fill (+ ink): no other colour
        for x in area.x0..=area.x1 {
            for y in BAND.y0..=BAND.y1 {
                let c = with.get(x as usize, y as usize);
                let on_border = x == area.x0 || x == area.x1 || y == BAND.y0 || y == BAND.y1;
                if on_border {
                    assert_eq!(c, crate::carbon::LINE, "{name}: {want} frame pixel {x},{y}");
                } else {
                    assert!(
                        c == palette::PANEL || c == ink,
                        "{name}: {want} pixel {x},{y} = {c:?}"
                    );
                }
            }
        }
    }
}

/// The ink of each tone: white information and hint, red failure.
fn tone_ink(tone: Tone) -> Code {
    match tone {
        Tone::Info | Tone::Hint => Code::WHITE,
        Tone::Error => palette::RED,
    }
}

/// Tone table: every put site of the note, its tone, ink and time. Red only for failures (not saved, write
/// error, Self-cal fail); a refused key or a limit is a white hint that lasts as long as an error (ERROR_MS); Self-cal
/// results stay until the next key.
#[test]
fn tone_table_every_put_site() {
    type Put = fn(&mut Note);
    const UNTIL_KEY: Option<u32> = None;
    let table: [(&str, Put, Tone, Option<u32>); 44] = [
        ("Saved to S1", |n| n.setting_saved(0, 0), Tone::Info, Some(INFO_MS)),
        ("Recalled S1", |n| n.setting_recalled(0, 0), Tone::Info, Some(INFO_MS)),
        ("S1 is empty", |n| n.setting_empty(0, 0), Tone::Hint, Some(ERROR_MS)),
        (
            "Drive not usable",
            |n| assert!(n.file_result(0, FileResult::NotUsable, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "Saved WAVE3.CSV",
            |n| assert!(n.file_result(0, FileResult::Saved, "WAVE3.CSV")),
            Tone::Info,
            Some(INFO_MS),
        ),
        (
            "Full",
            |n| assert!(n.file_result(0, FileResult::Full, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "No drive",
            |n| assert!(n.file_result(0, FileResult::NoDrive, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "Busy - retry",
            |n| assert!(n.file_result(0, FileResult::Busy, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "Write error - not saved",
            |n| assert!(n.file_result(0, FileResult::WriteError, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "WAVE3.CSV exists",
            |n| assert!(n.file_result(0, FileResult::Exists, "WAVE3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "No file",
            |n| assert!(n.file_result(0, FileResult::NoFile, "ARB3.CSV")),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "ARB3.CSV: bad file",
            |n| assert!(n.file_result(0, FileResult::BadFile, "ARB3.CSV")),
            Tone::Error,
            Some(ERROR_MS),
        ),
        ("Battery low - not saved", |n| n.battery_low(0), Tone::Error, Some(ERROR_MS)),
        ("USB host writing - retry", |n| n.usb_host_writing(0), Tone::Error, Some(ERROR_MS)),
        ("Self-cal needed", |n| n.selfcal_needed(0), Tone::Hint, Some(ERROR_MS)),
        ("Calibration record bad - no trace", |n| n.cal_refused(0), Tone::Error, UNTIL_KEY),
        ("Done", |n| assert!(n.selfcal_result(0, SelfCalNote::Done)), Tone::Info, UNTIL_KEY),
        (
            "Inputs not idle - disconnect them",
            |n| assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::Signal))),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Inputs not idle - disconnect them",
            |n| assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::Clipped))),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Offset out of range",
            |n| assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::Range))),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Did not converge",
            |n| assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::NoConverge))),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "No acquisition - retry",
            |n| assert!(n.selfcal_result(0, SelfCalNote::NoAcquisition)),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Cancelled",
            |n| assert!(n.selfcal_result(0, SelfCalNote::Cancelled)),
            Tone::Info,
            UNTIL_KEY,
        ),
        ("FPGA clock fault: restarted", |n| n.fpga_restarted(0, false), Tone::Error, UNTIL_KEY),
        (
            "FPGA clock fault: restarted, generator off",
            |n| n.fpga_restarted(0, true),
            Tone::Error,
            UNTIL_KEY,
        ),
        ("FPGA clock fault: switch off and on", |n| n.fpga_clock_fault(0), Tone::Error, UNTIL_KEY),
        (
            "FPGA image missing: charge, press Power",
            |n| n.fpga_update(0, FpgaUpdate::Broken),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "No FPGA image: charge, switch off and on",
            |n| n.fpga_update(0, FpgaUpdate::Missing),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Settings lost - factory settings loaded",
            |n| n.settings_fallback(0, SettingsFallback::Damaged),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Settings format changed - factory settings",
            |n| n.settings_fallback(0, SettingsFallback::OtherVersion),
            Tone::Hint,
            UNTIL_KEY,
        ),
        (
            "No drive - settings are not kept",
            |n| n.settings_fallback(0, SettingsFallback::NoDrive),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Drive not usable: System > System > Unsafe",
            |n| n.settings_fallback(0, SettingsFallback::NoStore),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "TABLE.BIN changed: System 2/2 > Restore",
            |n| n.table_changed(0, false),
            Tone::Hint,
            UNTIL_KEY,
        ),
        (
            "TABLE.BIN missing: System 2/2 > Restore",
            |n| n.table_changed(0, true),
            Tone::Hint,
            UNTIL_KEY,
        ),
        ("TABLE.BIN restored", |n| n.table_restored(0, true), Tone::Info, Some(INFO_MS)),
        ("TABLE.BIN not restored", |n| n.table_restored(0, false), Tone::Error, Some(ERROR_MS)),
        ("Max 2.500", |n| n.gen_limit(0, 2500, Some(50)), Tone::Hint, Some(ERROR_MS)),
        ("Max 5.000", |n| n.gen_limit(0, 5000, None), Tone::Hint, Some(ERROR_MS)),
        ("Max offset 1.250", |n| n.gen_offset_limit(0, 1250), Tone::Hint, Some(ERROR_MS)),
        (
            "Max 25.000",
            |n| n.gen_freq_max(0, 25_000_000_000_000, "Sine"),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        ("Min 0.1", |n| n.gen_freq_min(0), Tone::Hint, Some(ERROR_MS)),
        ("Scope key - Mode to the scope", |n| n.scope_key(0, Key::Ch1), Tone::Hint, Some(ERROR_MS)),
        ("No signal", |n| n.no_signal(0), Tone::Hint, Some(ERROR_MS)),
        ("Upgrade armed", |n| n.upgrade_armed(0), Tone::Info, Some(INFO_MS)),
    ];
    let mut seen = std::vec::Vec::new();
    for (text, put, tone, time) in table {
        let mut n = Note::new();
        put(&mut n);
        let shown = n.text().expect("shown");
        assert!(shown.starts_with(text), "{shown:?} vs {text:?}");
        assert_eq!(n.tone(), tone, "{text}");
        seen.push(tone);
        if tone == Tone::Error {
            assert_ne!(tone_ink(tone), Code::WHITE);
        }
        match time {
            Some(ms) => {
                assert!(!n.expire(ms - 1), "{text}: still shown at {}", ms - 1);
                assert!(n.expire(ms), "{text}: gone at {ms}");
            }
            None => assert!(!n.expire(1_000_000), "{text}: stays until the next key"),
        }
    }
    for t in [Tone::Info, Tone::Hint, Tone::Error] {
        assert!(seen.contains(&t), "{t:?} has a put site");
    }
}

/// Every scope key on DMM / GEN shows the same refusal text.
#[test]
fn scope_key_one_refusal_text() {
    for k in [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        let mut n = Note::new();
        n.scope_key(0, k);
        check(&n, "Scope key - Mode to the scope", Tone::Hint);
    }
}

#[test]
fn setting_saved_to_s3() {
    let mut n = Note::new();
    n.setting_saved(0, 2);
    check(&n, "Saved to S3", Tone::Info);
}

#[test]
fn setting_recalled_s3() {
    let mut n = Note::new();
    n.setting_recalled(0, 2);
    check(&n, "Recalled S3", Tone::Info);
}

#[test]
fn setting_s3_is_empty() {
    let mut n = Note::new();
    n.setting_empty(0, 2);
    check(&n, "S3 is empty", Tone::Hint);
}

#[test]
fn file_saved_wave3_csv_and_image() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::Saved, "WAVE3.CSV"));
    check(&n, "Saved WAVE3.CSV", Tone::Info);
    assert!(n.file_result(0, FileResult::Saved, "IMAGE3.BMP"));
    check(&n, "Saved IMAGE3.BMP", Tone::Info);
}

#[test]
fn file_battery_low_not_saved() {
    let mut n = Note::new();
    n.battery_low(0);
    check(&n, "Battery low - not saved", Tone::Error);
}

#[test]
fn file_usb_host_writing_retry() {
    let mut n = Note::new();
    n.usb_host_writing(0);
    check(&n, "USB host writing - retry", Tone::Error);
}

/// The Up+Down Trigger Center chord without a signal: a white hint "No signal" on the note line, tag "NoSig" (console NOTE?),
/// drawn only inside the band.
#[test]
fn trigger_centre_chord_no_signal() {
    let mut n = Note::new();
    n.no_signal(0);
    check(&n, "No signal", Tone::Hint);
    assert_eq!(n.tag(), "NoSig");
    assert!(n.expire(ERROR_MS));
    assert_eq!((n.text(), n.tag()), (None, ""));
}

/// A change deferred on a held record: a white hint, no tag.
#[test]
fn stopped_applies_at_run_hint() {
    let mut n = Note::new();
    n.stopped_applies_at_run(0);
    check(&n, "Stopped: applies at Run", Tone::Hint);
    assert_eq!(n.tag(), "");
}

#[test]
fn file_full_and_no_drive() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::Full, "WAVE3.CSV"));
    check(&n, "Full", Tone::Error);
    assert!(n.file_result(0, FileResult::NoDrive, "WAVE3.CSV"));
    check(&n, "No drive", Tone::Error);
}

#[test]
fn file_results_without_a_design_text_are_not_routed() {
    let mut n = Note::new();
    for r in [
        FileResult::NoData,
        FileResult::NoList,
        FileResult::ChannelOff,
        FileResult::LogFull,
        FileResult::LogStopped,
        FileResult::BadName,
    ] {
        assert!(!n.file_result(0, r, "WAVE3.CSV"), "{r:?}");
        assert_eq!(n.text(), None, "{r:?}");
    }
}

/// The word of every result, as host scripts read it in the `SAVE` line. The menu item box shows it too
/// (fw `log_step`), all but NotUsable, which is too wide for it and goes to the note line.
#[test]
fn file_result_words() {
    let words = [
        (FileResult::Saved, "Saved"),
        (FileResult::Full, "Full"),
        (FileResult::Exists, "Exists"),
        (FileResult::WriteError, "Error"),
        (FileResult::NoDrive, "No drive"),
        (FileResult::NotUsable, "Drive not usable"),
        (FileResult::Busy, "Busy"),
        (FileResult::NoFile, "No file"),
        (FileResult::BadFile, "Bad file"),
        (FileResult::NoData, "No data"),
        (FileResult::NoList, "No list"),
        (FileResult::ListCut, "List cut"),
        (FileResult::ChannelOff, "CH off"),
        (FileResult::LogFull, "Log full"),
        (FileResult::LogStopped, "Log stopped"),
        (FileResult::BadName, "Bad name"),
    ];
    let (x0, x1) = crate::softkeys::box_cols(1);
    for (r, word) in words {
        assert_eq!(r.word(), word);
        let w = crate::face::T2.s.width(word);
        assert_eq!(
            w <= x1 - x0 + 1,
            r != FileResult::NotUsable,
            "{word}: {w} px in a {} px box",
            x1 - x0 + 1
        );
    }
}

/// The export of a decode list longer than its pages reach: saved, and
/// the note says that it is cut.
#[test]
fn file_list_cut() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::ListCut, "DECODE.CSV"));
    check(&n, "Saved DECODE.CSV, list cut", Tone::Hint);
}

/// Gen > Type ARB<n> without ARB<n>.CSV.
#[test]
fn file_no_file() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::NoFile, "ARB3.CSV"));
    check(&n, "No file", Tone::Hint);
}

#[test]
fn file_busy_retry() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::Busy, "WAVE3.CSV"));
    check(&n, "Busy - retry", Tone::Error);
}

#[test]
fn file_write_error_not_saved() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::WriteError, "WAVE3.CSV"));
    check(&n, "Write error - not saved", Tone::Error);
}

#[test]
fn file_exists() {
    let mut n = Note::new();
    assert!(n.file_result(0, FileResult::Exists, "IMAGE3.BMP"));
    check(&n, "IMAGE3.BMP exists", Tone::Error);
}

#[test]
fn gen_offset_limit() {
    let mut n = Note::new();
    n.gen_offset_limit(0, 1250);
    check(&n, &std::format!("Max offset 1.250{GAP}V at this amplitude"), Tone::Hint);
}

#[test]
fn gen_freq_max_for_sine() {
    let mut n = Note::new();
    n.gen_freq_max(0, 25_000_000_000_000, "Sine");
    check(&n, &std::format!("Max 25.000{GAP}MHz for Sine"), Tone::Hint);
    // the real top of each shape (fpgamap gen.rs max_uhz): sine 30 MHz, square 6, ramp 1
    n.gen_freq_max(0, 6_000_000_000_000, "Square");
    check(&n, &std::format!("Max 6.000{GAP}MHz for Square"), Tone::Hint);
}

#[test]
fn gen_freq_min() {
    let mut n = Note::new();
    n.gen_freq_min(0);
    check(&n, &std::format!("Min 0.1{GAP}Hz"), Tone::Hint);
}

#[test]
fn gen_edge() {
    let mut n = Note::new();
    n.gen_edge(0);
    check(&n, "At limit", Tone::Hint);
}

#[test]
fn selfcal_done() {
    let mut n = Note::new();
    assert!(n.selfcal_result(0, SelfCalNote::Done));
    check(&n, "Done", Tone::Info);
    assert_eq!(n.tag(), "Done");
}

#[test]
fn selfcal_not_saved() {
    let mut n = Note::new();
    assert!(n.selfcal_result(0, SelfCalNote::Unsaved));
    check(&n, "Done - not saved, lost at power-off", Tone::Error);
    assert_eq!(n.tag(), "Unsaved");
    assert!(!n.expire(1_000_000), "stays until the next key");
}

#[test]
fn selfcal_inputs_not_idle() {
    let mut n = Note::new();
    for end in [SelfCalNote::Failed(Fail::Signal), SelfCalNote::Failed(Fail::Clipped)] {
        assert!(n.selfcal_result(0, end));
        check(&n, "Inputs not idle - disconnect them", Tone::Error);
        assert_eq!(n.tag(), end.tag());
    }
}

#[test]
fn selfcal_offset_out_of_range() {
    let mut n = Note::new();
    assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::Range)));
    check(&n, "Offset out of range", Tone::Error);
}

#[test]
fn selfcal_did_not_converge() {
    let mut n = Note::new();
    assert!(n.selfcal_result(0, SelfCalNote::Failed(Fail::NoConverge)));
    check(&n, "Did not converge", Tone::Error);
}

#[test]
fn selfcal_no_acquisition_retry() {
    let mut n = Note::new();
    for end in
        [SelfCalNote::Failed(Fail::NoData), SelfCalNote::NoCalibration, SelfCalNote::NoAcquisition]
    {
        assert!(n.selfcal_result(0, end));
        check(&n, "No acquisition - retry", Tone::Error);
    }
}

#[test]
fn selfcal_cancelled() {
    let mut n = Note::new();
    assert!(n.selfcal_result(0, SelfCalNote::Cancelled));
    check(&n, "Cancelled", Tone::Info);
    assert!(!n.selfcal_result(0, SelfCalNote::Running), "state words are not results");
}

/// GEN: Up on the Amplitude field at the limit -> "Max 2.500Vpp at 50Ω" (the key's state, not a
/// typed text).
#[test]
fn gen_limit_refused_step() {
    let mut g = Rig::new(); // 5 Vpp open circuit, 50 Ohm load: 2.500 Vpp at the load
    g.select(crate::gen_screen::Row::Ampl);
    assert_eq!(g.field(), Field::Ampl);
    g.set(Field::Ampl, 2500);
    assert_eq!(g.limit_refused(), None);
    g.key(Key::Up);
    let (mv, ohm) = g.limit_refused().expect("refused");
    let mut n = Note::new();
    n.gen_limit(0, mv, ohm);
    check(&n, &std::format!("Max 2.500{GAP}Vpp at 50{GAP}{OHM}"), Tone::Hint);
    // the next key clears the refusal; a step below the limit is no refusal
    g.key(Key::Down);
    assert_eq!(g.limit_refused(), None);
    // High Z: the same pattern at the open-circuit amplitude
    g.set_high_z(true);
    g.set(Field::Ampl, 5000);
    g.key(Key::Up);
    let (mv, ohm) = g.limit_refused().expect("refused at High Z");
    n.gen_limit(0, mv, ohm);
    check(&n, &std::format!("Max 5.000{GAP}Vpp at High Z"), Tone::Hint);
}

#[test]
fn gen_down_and_other_fields_are_no_limit_refusal() {
    let mut g = Rig::new();
    g.select(crate::gen_screen::Row::Ampl);
    g.set(Field::Ampl, 2500);
    g.key(Key::Down);
    assert_eq!(g.limit_refused(), None);
    g.select(crate::gen_screen::Row::Offset); // Offset row: no note text for its limit
    g.set(Field::Offset, 1250);
    g.key(Key::Up);
    assert_eq!(g.limit_refused(), None);
}

#[test]
fn upgrade_armed() {
    let mut n = Note::new();
    n.upgrade_armed(0);
    check(&n, "Upgrade armed: switch off and on to update", Tone::Info);
}

#[test]
fn timing_info_3s_error_5s_selfcal_until_key() {
    let mut n = Note::new();
    n.setting_saved(1000, 0);
    assert!(!n.expire(1000 + INFO_MS - 1));
    assert!(n.text().is_some());
    assert!(n.expire(1000 + INFO_MS), "info goes after 3 s");
    assert_eq!(n.text(), None);
    assert!(!n.expire(1000 + INFO_MS), "gone once");
    n.battery_low(5000);
    assert!(!n.expire(5000 + INFO_MS), "an error outlasts 3 s");
    assert!(n.expire(5000 + ERROR_MS), "error goes after 5 s");
    n.selfcal_result(10, SelfCalNote::Done);
    assert!(!n.expire(10u32.wrapping_add(1_000_000)), "a Self-cal result stays");
    assert!(n.clear(), "any key clears it");
    assert_eq!((n.text(), n.tag()), (None, ""));
    assert!(!n.clear());
    // the ms counter wraps
    n.setting_saved(u32::MAX - 10, 0);
    assert!(!n.expire(u32::MAX));
    assert!(n.expire(INFO_MS - 11));
}

#[test]
fn note_shows_nothing_when_empty() {
    let n = Note::new();
    assert_eq!((n.text(), n.area()), (None, None));
    let base = image(crate::main_screen::reference);
    let with = image(|f| {
        crate::main_screen::reference(f);
        n.draw(f);
    });
    assert_eq!(base.as_bytes(), with.as_bytes());
}

#[test]
fn sleeptest_line_with_seconds_or_bare_stays_until_key() {
    let mut n = Note::new();
    n.sleeptest(0, "2/6 ADC SLEEP", 60);
    assert_eq!(n.text(), Some("2/6 ADC SLEEP 60s"));
    assert!(!n.expire(1_000_000), "the state line stays");
    n.sleeptest(0, "SLEEPTEST DONE", 0);
    assert_eq!(n.text(), Some("SLEEPTEST DONE"));
    assert!(n.clear());
}

/// The four notes of a start on factory settings: exact text, tone, console tag, kept until a key, inside the band in this
/// look; with NOTE_PPM_DIR set the scope screen with each note goes to `settings_<tag>.ppm` for the review renders.
#[test]
fn settings_fallback_notes_text_tag_and_picture() {
    let want = [
        (SettingsFallback::Damaged, "Settings lost - factory settings loaded", Tone::Error, "Lost"),
        (
            SettingsFallback::OtherVersion,
            "Settings format changed - factory settings",
            Tone::Hint,
            "Format",
        ),
        (SettingsFallback::NoDrive, "No drive - settings are not kept", Tone::Error, "NoDrive"),
        (
            SettingsFallback::NoStore,
            "Drive not usable: System > System > Unsafe",
            Tone::Error,
            "NoStore",
        ),
    ];
    for (why, text, tone, tag) in want {
        let mut n = Note::new();
        n.settings_fallback(7, why);
        check(&n, text, tone);
        assert_eq!(n.tag(), tag);
        assert!(!n.expire(1_000_000), "{text}: stays until a key");
        let area = n.area().unwrap();
        assert!(
            area.x1 - area.x0 < text_width_of(text) + 2 * PAD + 2 && area.x1 - area.x0 < 264 + 2,
            "{text}: box wider than its text"
        );
        if let Ok(dir) = std::env::var("NOTE_PPM_DIR") {
            let img = image(|f| {
                crate::main_screen::reference(f);
                n.draw(f);
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/settings_{tag}.ppm"));
        }
    }
}

fn text_width_of(text: &str) -> i32 {
    crate::draw::text_width(text)
}

/// One slot, the last call wins: the boot order Self-cal needed, settings note, calibration record note leaves the last one.
#[test]
fn boot_notes_last_call_is_on_the_screen() {
    let mut n = Note::new();
    n.selfcal_needed(0);
    n.settings_fallback(0, SettingsFallback::Damaged);
    assert_eq!(n.text(), Some("Settings lost - factory settings loaded"));
    n.cal_refused(0);
    assert_eq!(n.text(), Some("Calibration record bad - no trace"));
    n.selfcal_needed(0);
    n.settings_fallback(0, SettingsFallback::NoDrive);
    assert_eq!((n.text(), n.tag()), (Some("No drive - settings are not kept"), "NoDrive"));
}
