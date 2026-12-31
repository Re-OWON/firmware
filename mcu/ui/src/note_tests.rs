//! Host tests of the note line (ui/src/note.rs): per text, the state that produces it -> the note
//! string and tone, and the rows drawn: only inside the note band, nothing of the trace area
//! outside it changes.
extern crate std;
use crate::draw::KEY_AREA;
use crate::gen_screen::{Field, GenUi};
use crate::gen_tests::Rig;
use crate::menu::Key;
use crate::note::*;
use crate::selfcal_note::SelfCalNote;
use crate::tests::image;
use crate::{Code, Frame, HEIGHT, WIDTH, carbon};
use scope_core::channel::ChannelId;
use scope_core::gen_field::Kind;
use scope_core::selfcal::Fail;
use scope_core::user::QualifierRefused;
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
                        c == carbon::SURFACE || c == ink,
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
        Tone::Error => carbon::RED,
    }
}

/// The GEN limit, scope-key and no-signal put sites of the table.
fn gen_put_sites() -> [(&'static str, Message<'static>, Tone, Option<u32>); 11] {
    [
        (
            "Max 2.500Vpp at 50\u{3a9}",
            Message::GenLimit { max_mv: 2500, ohm: Some(50) },
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Max 5.000Vpp at High Z",
            Message::GenLimit { max_mv: 5000, ohm: None },
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Max offset 1.250V at this amplitude",
            Message::GenOffsetLimit { max_mv: 1250 },
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Max 25.000MHz for Sine",
            Message::GenFreqMax { max_uhz: 25_000_000_000_000, shape: "Sine" },
            Tone::Hint,
            Some(ERROR_MS),
        ),
        ("Min 0.1Hz", Message::GenFreqMin, Tone::Hint, Some(ERROR_MS)),
        ("Scope key - Mode to the scope", Message::ScopeKey(Key::Ch1), Tone::Hint, Some(ERROR_MS)),
        ("No signal", Message::NoSignal, Tone::Hint, Some(ERROR_MS)),
        (
            "No signal - AUTO again searches longer",
            Message::AutoNoSignal,
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "No frequency - AUTO again searches longer",
            Message::AutoNoFrequency,
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Qualifier: FPGA image has none",
            Message::Qualifier(QualifierRefused::Image),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Qualifier off: needs CH1 and CH2",
            Message::Qualifier(QualifierRefused::OneChannel),
            Tone::Hint,
            Some(ERROR_MS),
        ),
    ]
}

/// The later put sites of the table: their tone and time.
fn later_put_sites() -> [(&'static str, Message<'static>, Tone, Option<u32>); 13] {
    const UNTIL_KEY: Option<u32> = None;
    [
        ("Source CH2: CH1 is off", Message::SourceOff(ChannelId::Ch1), Tone::Hint, Some(ERROR_MS)),
        ("Source CH1: CH2 is off", Message::SourceOff(ChannelId::Ch2), Tone::Hint, Some(ERROR_MS)),
        ("Baud set to 115200", Message::BaudFind(Ok(115_200)), Tone::Info, Some(INFO_MS)),
        (
            "Baud not found: use a faster time base",
            Message::BaudFind(Err(scope_core::decode::baud_find::NotFound::TooSlow)),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        ("At limit", Message::GenEdge, Tone::Hint, Some(ERROR_MS)),
        ("Levels changed", Message::GenLevelsChanged, Tone::Hint, Some(ERROR_MS)),
        ("Edges changed", Message::GenEdgesChanged, Tone::Hint, Some(ERROR_MS)),
        ("Stopped: applies at Run", Message::AppliesAtRun, Tone::Hint, Some(ERROR_MS)),
        (
            "Saved WAVE3.CSV, list cut",
            Message::File(FileResult::ListCut, "WAVE3.CSV"),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "Done - not saved, lost at power-off",
            Message::SelfCal(SelfCalNote::Unsaved),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "No factory calibration record",
            Message::SelfCal(SelfCalNote::NoCalibration),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Bode: Stop must be above Start",
            Message::Bode(BodeRefused::Range),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "No gen cal",
            Message::Bode(BodeRefused::Generator(crate::gen_screen::GenNote::NoCal)),
            Tone::Error,
            Some(ERROR_MS),
        ),
    ]
}

/// One table row per variant: a new `Message` variant stops this match (no `_` arm) until it has a
/// row.
fn variant_of(m: &Message) -> usize {
    match m {
        Message::SettingSaved(_) => 0,
        Message::SettingRecalled(_) => 1,
        Message::SettingEmpty(_) => 2,
        Message::SettingsNotErased => 3,
        Message::File(..) => 4,
        Message::BatteryLow => 5,
        Message::UsbHostWriting => 6,
        Message::SelfCalNeeded => 7,
        Message::CalibrationBad => 8,
        Message::FpgaImageBad => 9,
        Message::Settings(_) => 10,
        Message::TableChanged => 11,
        Message::TableMissing => 12,
        Message::TableRestored(_) => 13,
        Message::SelfCal(_) => 14,
        Message::GenLimit { .. } => 15,
        Message::GenOffsetLimit { .. } => 16,
        Message::GenEdge => 17,
        Message::GenFreqMax { .. } => 18,
        Message::GenFreqMin => 19,
        Message::ScopeKey(_) => 20,
        Message::NoSignal => 21,
        Message::AppliesAtRun => 22,
        Message::FpgaRestarted { .. } => 23,
        Message::FpgaClockFault => 24,
        Message::Bode(_) => 25,
        Message::Qualifier(_) => 26,
        Message::DriveUnprotected => 27,
        Message::AutoNoSignal => 28,
        Message::AutoNoFrequency => 29,
        Message::BaudFind(_) => 30,
        Message::GenLevelsChanged => 31,
        Message::GenEdgesChanged => 32,
        Message::SourceOff(_) => 33,
        // no value on the default board, so no row can name it
        Message::AdcDown(_) => 34,
    }
}

/// Every `Message` variant the default board can show has at least one row in the table.
fn every_variant_has_a_row(table: &[(&str, Message, Tone, Option<u32>)]) {
    for v in 0..=33 {
        assert!(
            table.iter().any(|row| variant_of(&row.1) == v),
            "no table row for Message variant {v}"
        );
    }
}

/// The put sites of the setting slots, the files, the low battery and the USB host write: all last
/// a fixed time (INFO_MS, or ERROR_MS for errors and hints), but for the unsafe drive (until the
/// next key).
fn store_put_sites() -> [(&'static str, Message<'static>, Tone, Option<u32>); 17] {
    [
        ("Saved to S1", Message::SettingSaved(0), Tone::Info, Some(INFO_MS)),
        ("Recalled S1", Message::SettingRecalled(0), Tone::Info, Some(INFO_MS)),
        ("S1 is empty", Message::SettingEmpty(0), Tone::Hint, Some(ERROR_MS)),
        ("Write error - S1-S8 not erased", Message::SettingsNotErased, Tone::Error, Some(ERROR_MS)),
        (
            "Drive not usable",
            Message::File(FileResult::NotUsable, "WAVE3.CSV"),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "Saved WAVE3.CSV",
            Message::File(FileResult::Saved, "WAVE3.CSV"),
            Tone::Info,
            Some(INFO_MS),
        ),
        (
            "Drive full - not saved",
            Message::File(FileResult::Full, "WAVE3.CSV"),
            Tone::Error,
            Some(ERROR_MS),
        ),
        ("No drive", Message::File(FileResult::NoDrive, "WAVE3.CSV"), Tone::Error, Some(ERROR_MS)),
        ("Busy - retry", Message::File(FileResult::Busy, "WAVE3.CSV"), Tone::Error, Some(ERROR_MS)),
        (
            "Write error - not saved",
            Message::File(FileResult::WriteError, "WAVE3.CSV"),
            Tone::Error,
            Some(ERROR_MS),
        ),
        (
            "WAVE3.CSV exists",
            Message::File(FileResult::Exists, "WAVE3.CSV"),
            Tone::Error,
            Some(ERROR_MS),
        ),
        ("No file", Message::File(FileResult::NoFile, "ARB3.CSV"), Tone::Hint, Some(ERROR_MS)),
        (
            "Slow sweep: press Stop, then save",
            Message::File(FileResult::StopFirst, "WAVE3.CSV"),
            Tone::Hint,
            Some(ERROR_MS),
        ),
        (
            "ARB3.CSV: bad file",
            Message::File(FileResult::BadFile, "ARB3.CSV"),
            Tone::Error,
            Some(ERROR_MS),
        ),
        ("Battery low - not saved", Message::BatteryLow, Tone::Error, Some(ERROR_MS)),
        ("USB host writing - retry", Message::UsbHostWriting, Tone::Error, Some(ERROR_MS)),
        ("No save. Restart: System > System > Unsafe", Message::DriveUnprotected, Tone::Hint, None),
    ]
}

/// The put sites of the self-calibration: needed (a hint) and every result (until the next key).
fn self_cal_put_sites() -> [(&'static str, Message<'static>, Tone, Option<u32>); 8] {
    const UNTIL_KEY: Option<u32> = None;
    [
        ("Self-cal needed", Message::SelfCalNeeded, Tone::Hint, Some(ERROR_MS)),
        ("Self-cal done", Message::SelfCal(SelfCalNote::Done), Tone::Info, UNTIL_KEY),
        (
            "Inputs not idle - disconnect them",
            Message::SelfCal(SelfCalNote::Failed(Fail::Signal)),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Inputs not idle - disconnect them",
            Message::SelfCal(SelfCalNote::Failed(Fail::Clipped)),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Offset out of range",
            Message::SelfCal(SelfCalNote::Failed(Fail::Range)),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Self-cal did not converge",
            Message::SelfCal(SelfCalNote::Failed(Fail::NoConverge)),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "No acquisition - retry",
            Message::SelfCal(SelfCalNote::NoAcquisition),
            Tone::Error,
            UNTIL_KEY,
        ),
        ("Self-cal cancelled", Message::SelfCal(SelfCalNote::Cancelled), Tone::Info, UNTIL_KEY),
    ]
}

/// The put sites of a bad calibration record and of the FPGA (image, clock, update): until the next
/// key.
fn fpga_and_record_put_sites() -> [(&'static str, Message<'static>, Tone, Option<u32>); 5] {
    const UNTIL_KEY: Option<u32> = None;
    [
        ("Calibration record bad - no trace", Message::CalibrationBad, Tone::Error, UNTIL_KEY),
        ("FPGA image does not answer - no trace", Message::FpgaImageBad, Tone::Error, UNTIL_KEY),
        (
            "FPGA clock fault: restarted",
            Message::FpgaRestarted { generator_was_on: false },
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "FPGA clock fault: restarted, generator off",
            Message::FpgaRestarted { generator_was_on: true },
            Tone::Error,
            UNTIL_KEY,
        ),
        ("FPGA clock fault: switch off and on", Message::FpgaClockFault, Tone::Error, UNTIL_KEY),
    ]
}

/// The put sites of the settings fallbacks and of TABLE.BIN: until the next key, but for the
/// restore result.
fn settings_fallback_and_table_put_sites()
-> [(&'static str, Message<'static>, Tone, Option<u32>); 9] {
    const UNTIL_KEY: Option<u32> = None;
    [
        (
            "Settings lost - factory settings loaded",
            Message::Settings(SettingsFallback::Damaged),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Settings format changed - factory settings",
            Message::Settings(SettingsFallback::OtherVersion),
            Tone::Hint,
            UNTIL_KEY,
        ),
        (
            "No drive - settings are not kept",
            Message::Settings(SettingsFallback::NoDrive),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Drive not usable: System > System > Unsafe",
            Message::Settings(SettingsFallback::NoStore),
            Tone::Error,
            UNTIL_KEY,
        ),
        (
            "Drive full - settings are not kept",
            Message::Settings(SettingsFallback::DriveFull),
            Tone::Error,
            UNTIL_KEY,
        ),
        ("TABLE.BIN changed: System 2/2 > Restore", Message::TableChanged, Tone::Hint, UNTIL_KEY),
        ("TABLE.BIN missing: System 2/2 > Restore", Message::TableMissing, Tone::Hint, UNTIL_KEY),
        ("TABLE.BIN restored", Message::TableRestored(true), Tone::Info, Some(INFO_MS)),
        ("TABLE.BIN not restored", Message::TableRestored(false), Tone::Error, Some(ERROR_MS)),
    ]
}

/// Tone table: every put site of the note, its tone, ink and time. Red only for failures (not
/// saved, write error, Self-cal fail); a refused key or a limit is a white hint that lasts as long
/// as an error (ERROR_MS); Self-cal results stay until the next key.
#[test]
fn tone_table_every_put_site() {
    let mut table = std::vec::Vec::new();
    table.extend(store_put_sites());
    table.extend(self_cal_put_sites());
    table.extend(fpga_and_record_put_sites());
    table.extend(settings_fallback_and_table_put_sites());
    table.extend(gen_put_sites());
    table.extend(later_put_sites());
    every_variant_has_a_row(&table);
    let mut seen = std::vec::Vec::new();
    for (text, message, tone, time) in table {
        let mut n = Note::new();
        assert!(n.show(0, message));
        let shown = n.text().expect("shown");
        assert_eq!(shown, text, "the whole text");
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

/// A cut inside a character drops that character, not the note.
#[test]
fn an_overlong_text_is_cut_between_characters() {
    let fits = "x".repeat(MAX_CHARS - 1);
    let n = Note::showing(&std::format!("{fits}\u{3a9}"), Tone::Info);
    assert_eq!(n.text(), Some(fits.as_str()));
}

/// The texts with a number or a name in them fit the slot at their widest: the slot cuts a longer
/// one in silence.
#[test]
fn the_widest_variable_texts_fit_the_slot() {
    const FILE: &str = "ABCDEFGH.CSV"; // the longest name of the drive (8.3)
    let shape = Kind::ALL.map(Kind::name).into_iter().max_by_key(|n| n.len()).unwrap();
    for message in [
        Message::SettingSaved(7),
        Message::SettingRecalled(7),
        Message::SettingEmpty(7),
        Message::File(FileResult::Saved, FILE),
        Message::File(FileResult::ListCut, FILE),
        Message::File(FileResult::Exists, FILE),
        Message::File(FileResult::BadFile, FILE),
        Message::GenLimit { max_mv: u32::MAX, ohm: Some(u16::MAX) },
        Message::GenOffsetLimit { max_mv: u32::MAX },
        Message::GenFreqMax { max_uhz: u64::from(u32::MAX) * 1_000_000_000, shape },
        Message::GenFreqMin,
    ] {
        let text = std::format!("{message}");
        assert!(text.len() <= MAX_CHARS, "{text}");
    }
}

/// Every scope key on DMM / GEN shows the same refusal text.
#[test]
fn scope_key_one_refusal_text() {
    for k in [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        let mut n = Note::new();
        n.show(0, Message::ScopeKey(k));
        check(&n, "Scope key - Mode to the scope", Tone::Hint);
    }
}

#[test]
fn setting_saved_to_s3() {
    let mut n = Note::new();
    n.show(0, Message::SettingSaved(2));
    check(&n, "Saved to S3", Tone::Info);
}

#[test]
fn setting_recalled_s3() {
    let mut n = Note::new();
    n.show(0, Message::SettingRecalled(2));
    check(&n, "Recalled S3", Tone::Info);
}

#[test]
fn setting_s3_is_empty() {
    let mut n = Note::new();
    n.show(0, Message::SettingEmpty(2));
    check(&n, "S3 is empty", Tone::Hint);
}

#[test]
fn file_saved_wave3_csv_and_image() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::Saved, "WAVE3.CSV")));
    check(&n, "Saved WAVE3.CSV", Tone::Info);
    assert!(n.show(0, Message::File(FileResult::Saved, "IMAGE3.BMP")));
    check(&n, "Saved IMAGE3.BMP", Tone::Info);
}

#[test]
fn file_battery_low_not_saved() {
    let mut n = Note::new();
    n.show(0, Message::BatteryLow);
    check(&n, "Battery low - not saved", Tone::Error);
}

#[test]
fn file_usb_host_writing_retry() {
    let mut n = Note::new();
    n.show(0, Message::UsbHostWriting);
    check(&n, "USB host writing - retry", Tone::Error);
}

/// The Up+Down Trigger Center chord without a signal: a white hint "No signal" on the note line,
/// tag "NoSig" (console NOTE?), drawn only inside the band.
#[test]
fn trigger_centre_chord_no_signal() {
    let mut n = Note::new();
    n.show(0, Message::NoSignal);
    check(&n, "No signal", Tone::Hint);
    assert_eq!(n.tag(), "NoSig");
    assert!(n.expire(ERROR_MS));
    assert_eq!((n.text(), n.tag()), (None, ""));
}

/// A change deferred on a held record: a white hint, no tag.
#[test]
fn stopped_applies_at_run_hint() {
    let mut n = Note::new();
    n.show(0, Message::AppliesAtRun);
    check(&n, "Stopped: applies at Run", Tone::Hint);
    assert_eq!(n.tag(), "");
}

#[test]
fn file_full_and_no_drive() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::Full, "WAVE3.CSV")));
    check(&n, "Drive full - not saved", Tone::Error);
    assert!(n.show(0, Message::File(FileResult::NoDrive, "WAVE3.CSV")));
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
        assert!(!n.show(0, Message::File(r, "WAVE3.CSV")), "{r:?}");
        assert_eq!(n.text(), None, "{r:?}");
    }
}

/// The word of every result, as host scripts read it in the `SAVE` line. The menu item box shows it
/// too (fw `log_step`), all but NotUsable, which is too wide for it and goes to the note line.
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
        (FileResult::StopFirst, "Stop first"),
        (FileResult::LogFull, "Log full"),
        (FileResult::LogStopped, "Log stopped"),
        (FileResult::BadName, "Bad name"),
    ];
    let (x0, x1) = crate::softkeys::box_cols(1);
    for (r, word) in words {
        assert_eq!(r.word(), word);
        let w = crate::face::FACE_S.width(word);
        assert_eq!(
            w <= x1 - x0 + 1,
            r != FileResult::NotUsable,
            "{word}: {w} px in a {} px box",
            x1 - x0 + 1
        );
    }
}

/// A slow running record asks for Stop before the save: a hint on the note line, inside the band
/// and as wide as the widest note (266 px).
#[test]
fn stop_first_is_a_hint_on_the_note_line_inside_the_band() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::StopFirst, "WAVE3.CSV")));
    check(&n, "Slow sweep: press Stop, then save", Tone::Hint);
    let area = n.area().unwrap();
    assert!(area.x1 - area.x0 < 264 + 2, "{} px", area.x1 - area.x0 + 1);
    assert!(area.x0 >= BAND.x0 && area.x1 <= BAND.x1, "{area:?}");
}

/// The export of a decode list longer than its pages reach: saved, and the note says that it is
/// cut.
#[test]
fn file_list_cut() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::ListCut, "DECODE.CSV")));
    check(&n, "Saved DECODE.CSV, list cut", Tone::Hint);
}

/// Gen > Type ARB<n> without ARB<n>.CSV.
#[test]
fn file_no_file() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::NoFile, "ARB3.CSV")));
    check(&n, "No file", Tone::Hint);
}

#[test]
fn file_busy_retry() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::Busy, "WAVE3.CSV")));
    check(&n, "Busy - retry", Tone::Error);
}

#[test]
fn file_write_error_not_saved() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::WriteError, "WAVE3.CSV")));
    check(&n, "Write error - not saved", Tone::Error);
}

#[test]
fn file_exists() {
    let mut n = Note::new();
    assert!(n.show(0, Message::File(FileResult::Exists, "IMAGE3.BMP")));
    check(&n, "IMAGE3.BMP exists", Tone::Error);
}

#[test]
fn gen_offset_limit() {
    let mut n = Note::new();
    n.show(0, Message::GenOffsetLimit { max_mv: 1250 });
    check(&n, &std::format!("Max offset 1.250{GAP}V at this amplitude"), Tone::Hint);
}

#[test]
fn gen_freq_max_for_sine() {
    let mut n = Note::new();
    n.show(0, Message::GenFreqMax { max_uhz: 25_000_000_000_000, shape: "Sine" });
    check(&n, &std::format!("Max 25.000{GAP}MHz for Sine"), Tone::Hint);
    // the real top of each shape (fpgamap gen.rs max_uhz): sine 30 MHz, square 6, ramp 1
    n.show(0, Message::GenFreqMax { max_uhz: 6_000_000_000_000, shape: "Square" });
    check(&n, &std::format!("Max 6.000{GAP}MHz for Square"), Tone::Hint);
}

#[test]
fn gen_freq_min() {
    let mut n = Note::new();
    n.show(0, Message::GenFreqMin);
    check(&n, &std::format!("Min 0.1{GAP}Hz"), Tone::Hint);
}

#[test]
fn gen_edge() {
    let mut n = Note::new();
    n.show(0, Message::GenEdge);
    check(&n, "At limit", Tone::Hint);
}

#[test]
fn selfcal_done() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::Done)));
    check(&n, "Self-cal done", Tone::Info);
    assert_eq!(n.tag(), "Done");
}

#[test]
fn selfcal_not_saved() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::Unsaved)));
    check(&n, "Done - not saved, lost at power-off", Tone::Error);
    assert_eq!(n.tag(), "Unsaved");
    assert!(!n.expire(1_000_000), "stays until the next key");
}

#[test]
fn selfcal_inputs_not_idle() {
    let mut n = Note::new();
    for end in [SelfCalNote::Failed(Fail::Signal), SelfCalNote::Failed(Fail::Clipped)] {
        assert!(n.show(0, Message::SelfCal(end)));
        check(&n, "Inputs not idle - disconnect them", Tone::Error);
        assert_eq!(n.tag(), end.tag());
    }
}

#[test]
fn selfcal_offset_out_of_range() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::Failed(Fail::Range))));
    check(&n, "Offset out of range", Tone::Error);
}

#[test]
fn selfcal_did_not_converge() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::Failed(Fail::NoConverge))));
    check(&n, "Self-cal did not converge", Tone::Error);
}

#[test]
fn selfcal_no_acquisition_retry() {
    let mut n = Note::new();
    for end in [SelfCalNote::Failed(Fail::NoData), SelfCalNote::NoAcquisition] {
        assert!(n.show(0, Message::SelfCal(end)));
        check(&n, "No acquisition - retry", Tone::Error);
    }
}

/// Without the factory record a retry cannot help: the text does not ask for one.
#[test]
fn selfcal_no_calibration_does_not_ask_for_a_retry() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::NoCalibration)));
    check(&n, "No factory calibration record", Tone::Error);
}

#[test]
fn selfcal_cancelled() {
    let mut n = Note::new();
    assert!(n.show(0, Message::SelfCal(SelfCalNote::Cancelled)));
    check(&n, "Self-cal cancelled", Tone::Info);
    assert!(!n.show(0, Message::SelfCal(SelfCalNote::Running)), "state words are not results");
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
    n.show(0, Message::GenLimit { max_mv: mv, ohm });
    check(&n, &std::format!("Max 2.500{GAP}Vpp at 50{GAP}{OHM}"), Tone::Hint);
    // the next key clears the refusal; a step below the limit is no refusal
    g.key(Key::Down);
    assert_eq!(g.limit_refused(), None);
    // High Z: the same pattern at the open-circuit amplitude
    g.set_high_z(true);
    g.set(Field::Ampl, 5000);
    g.key(Key::Up);
    let (mv, ohm) = g.limit_refused().expect("refused at High Z");
    n.show(0, Message::GenLimit { max_mv: mv, ohm });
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
fn timing_info_3s_error_5s_selfcal_until_key() {
    let mut n = Note::new();
    n.show(1000, Message::SettingSaved(0));
    assert!(!n.expire(1000 + INFO_MS - 1));
    assert!(n.text().is_some());
    assert!(n.expire(1000 + INFO_MS), "info goes after 3 s");
    assert_eq!(n.text(), None);
    assert!(!n.expire(1000 + INFO_MS), "gone once");
    n.show(5000, Message::BatteryLow);
    assert!(!n.expire(5000 + INFO_MS), "an error outlasts 3 s");
    assert!(n.expire(5000 + ERROR_MS), "error goes after 5 s");
    n.show(10, Message::SelfCal(SelfCalNote::Done));
    assert!(!n.expire(10u32.wrapping_add(1_000_000)), "a Self-cal result stays");
    assert!(n.clear(), "any key clears it");
    assert_eq!((n.text(), n.tag()), (None, ""));
    assert!(!n.clear());
    // the ms counter wraps
    n.show(u32::MAX - 10, Message::SettingSaved(0));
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

/// The notes of a start on factory settings: exact text, tone, console tag, kept until a key,
/// inside the band in this look; with NOTE_PPM_DIR set the scope screen with each note goes to
/// `settings_<tag>.ppm` for a look at the renders.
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
        (
            SettingsFallback::DriveFull,
            "Drive full - settings are not kept",
            Tone::Error,
            "DriveFull",
        ),
    ];
    for (why, text, tone, tag) in want {
        let mut n = Note::new();
        n.show(7, Message::Settings(why));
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

/// One slot, the last call wins: the boot order Self-cal needed, settings note, calibration record
/// note leaves the last one.
#[test]
fn boot_notes_last_call_is_on_the_screen() {
    let mut n = Note::new();
    n.show(0, Message::SelfCalNeeded);
    n.show(0, Message::Settings(SettingsFallback::Damaged));
    assert_eq!(n.text(), Some("Settings lost - factory settings loaded"));
    n.show(0, Message::CalibrationBad);
    assert_eq!(n.text(), Some("Calibration record bad - no trace"));
    n.show(0, Message::SelfCalNeeded);
    n.show(0, Message::Settings(SettingsFallback::NoDrive));
    assert_eq!((n.text(), n.tag()), (Some("No drive - settings are not kept"), "NoDrive"));
}

/// The four result texts of the note, each within MAX_CHARS;
/// the console tag and the file word that host scripts read stay the short ones.
#[test]
fn result_notes_fit_the_line_and_keep_their_short_tags() {
    let rows = [
        (Message::SelfCal(SelfCalNote::Done), "Self-cal done", "Done"),
        (Message::SelfCal(SelfCalNote::Cancelled), "Self-cal cancelled", "Cancel"),
        (
            Message::SelfCal(SelfCalNote::Failed(Fail::NoConverge)),
            "Self-cal did not converge",
            "Fail conv",
        ),
        (Message::File(FileResult::Full, "WAVE3.CSV"), "Drive full - not saved", ""),
    ];
    for (message, text, tag) in rows {
        let mut n = Note::new();
        assert!(n.show(0, message));
        assert_eq!(n.text(), Some(text));
        assert!(text.len() <= MAX_CHARS, "{text}");
        assert_eq!(n.tag(), tag);
    }
    assert_eq!(FileResult::Full.word(), "Full");
}
