//! The rules between the settings hold whatever path changes them: random keys, SCPI messages,
//! `*RST`, recalled settings and the console commands on one unit, checked after every step.
extern crate std;
use scope_core::timebase::Tb;
use std::format;
use std::string::String;

use crate::command::{Command, FftView, Start};
use crate::command_tests::{Unit, assert_same};
use crate::controls::NO_MEANS;
use scope_core::acq::{Depth, OtherLevel, TrigKind};
use scope_core::channel::ChannelId;
use scope_core::decode::menu::DecodeItem;
use scope_core::fft::{Fft, Source};
use scope_core::user::CURSOR_NONE;
use ui::menu::{Key, Setting, UserSettings};
use ui::refs::RefMenuWrite;

/// The console `SHADOW DEPTH`: the override, the menu apply, the restart when the Setup changed.
fn console_depth(u: &mut Unit, depth: Option<Depth>) {
    u.engine.depth = depth;
    if u.app.menu_apply(&u.engine, NO_MEANS, None) {
        let _ = u.app.start(Start::Restart, &mut u.engine);
    }
}

/// A recalled setting as the fw runs it: the choices and their Setup, then `Command::Recall`.
pub(crate) fn recall(u: &mut Unit, st: &crate::command::SavedState) {
    let setup = u.app.load_state(st, |_| RefMenuWrite { display: 0 }, &u.engine, NO_MEANS);
    let _ = u.app.apply(Command::Recall(setup), &mut u.engine);
}

const COMMANDS: [&str; 26] = [
    ":CH1:DISPlay OFF",
    ":CH1:DISPlay ON",
    ":CH2:DISPlay OFF",
    ":CH2:DISPlay ON",
    ":CH1:COUPling AC",
    ":CH2:SCALe 1",
    ":ACQuire:DEPMem 4K",
    ":ACQuire:DEPMem 32K",
    ":ACQuire:DEPMem 64K",
    ":ACQuire:MODe PEAK",
    ":ACQuire:MODe ETS",
    ":ACQuire:SEGMents 4",
    ":ACQuire:SEGMents OFF",
    ":TRIGger:TYPE SERial",
    ":TRIGger:TYPE EDGE",
    ":TRIGger:QUALifier HIGH",
    ":TRIGger:QUALifier LOW",
    ":DECode:TYPE I2C",
    ":DECode:TYPE UART",
    ":DECode:TYPE NEC",
    ":DECode:TYPE OFF",
    ":HORizontal:SCALe 1ms",
    ":RUNNing STOP",
    ":RUNNing RUN",
    "*RST",
    "*RST",
];

const KEYS: [Key; 13] = [
    Key::Ch1,
    Key::Ch2,
    Key::Hor,
    Key::Trigger,
    Key::Measure,
    Key::F1,
    Key::F2,
    Key::F3,
    Key::F4,
    Key::Up,
    Key::Down,
    Key::Return,
    Key::RunStop,
];

/// The walk's messages are commands the tree takes (a refused word would leave its rule untested);
/// the HDS2202 has no 64K and refuses it.
#[test]
fn the_random_messages_are_accepted() {
    for msg in COMMANDS {
        let mut u = Unit::boot();
        if msg.ends_with("64K") {
            u.scpi(":CH2:DISPlay OFF");
        }
        u.scpi(msg);
        let refused = crate::board_facts::is_hds2202() && msg.ends_with("64K");
        let answer = if refused { "-224," } else { "0," };
        assert!(u.scpi(":SYSTem:ERRor?").starts_with(answer), "{msg}");
    }
}

/// `steps` random changes; `check` sees the unit after each one, with the last steps as text.
fn random_steps(steps: u32, seed: u64, mut check: impl FnMut(&mut Unit, &str)) {
    let mut seed = seed;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut u = Unit::boot();
    let mut saved = u.app.saved_state();
    let mut last = std::collections::VecDeque::new();
    for step in 0..steps {
        let what: String = match rnd(32) {
            0..=19 => {
                let k = KEYS[rnd(KEYS.len())];
                u.key(k);
                format!("{k:?}")
            }
            20..=26 => {
                let n = 1 + rnd(3);
                let msg = (0..n)
                    .map(|_| COMMANDS[rnd(COMMANDS.len())])
                    .collect::<std::vec::Vec<_>>()
                    .join(";");
                u.scpi(&msg);
                msg
            }
            27 => {
                let source =
                    [Source::Ch1, Source::Ch2, Source::Math, Source::Both { next_ch2: false }]
                        [rnd(4)];
                let on = rnd(3) != 0;
                u.console_fft_view(&Fft { on, source, ..Default::default() });
                format!("console FFT {on} {source:?}")
            }
            28 => {
                let d = [None, Some(Depth::S8K)][rnd(2)];
                console_depth(&mut u, d);
                format!("console DEPTH {d:?}")
            }
            29 => {
                saved = u.app.saved_state();
                "save".into()
            }
            30 => {
                recall(&mut u, &saved);
                "recall".into()
            }
            _ => {
                u.app.settings.set_math(rnd(4) as u8 + 1);
                u.app.settings.set_trend(false);
                let off = Fft { on: false, ..u.engine.fft_view().unwrap_or_default() };
                u.console_fft_view(&off);
                "Math on (its key on a menu page)".into()
            }
        };
        last.push_back(what);
        if last.len() > 6 {
            last.pop_front();
        }
        check(&mut u, &format!("seed step {step}, last steps {last:?}"));
    }
}

/// Who asks for span lane 1: Trend, Math, the FFT view. The FFT view of the Math stream is one
/// owner with Math.
fn lane1_owners(u: &Unit) -> usize {
    let s = &u.app.settings;
    let fft = u.engine.fft_view().filter(|f| f.on);
    let math = s.math() != 0 && !fft.is_some_and(|f| f.source.is_math());
    usize::from(s.trend()) + usize::from(math) + usize::from(fft.is_some())
}

/// Math on, then the console's FFT view: the FFT view takes lane 1, as its key does.
#[test]
fn console_fft_takes_lane_1_from_math_and_trend() {
    for trend in [false, true] {
        let mut u = Unit::boot();
        u.app.settings.set_math(if trend { 0 } else { 1 });
        u.app.settings.set_trend(trend);
        u.console_fft_view(&Fft { on: true, ..Default::default() });
        assert_eq!(
            (u.app.settings.math(), u.app.settings.trend(), lane1_owners(&u)),
            (0, false, 1),
            "Trend {trend}"
        );
    }
}

/// Lane 1 has at most one owner, the FFT view of CH1+CH2 runs without a Hold mode, and Mode Serial
/// and the trigger qualifier are stored only while they can run.
#[test]
fn every_path_keeps_the_exclusions() {
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03] {
        random_steps(20_000, seed, |u, at| {
            let s = &u.app.settings;
            assert!(
                lane1_owners(u) <= 1,
                "{at}: Math {}, Trend {}, FFT {:?}",
                s.math(),
                s.trend(),
                u.engine.fft_view()
            );
            let both = u.engine.fft_view().is_some_and(|f| f.on && f.source.is_both());
            assert!(!both || s.hold() == 0, "{at}: FFT of CH1+CH2 with Hold {}", s.hold());
            let serial = s.get(Setting::TriggerType) == TrigKind::Serial as u8;
            assert!(
                !serial || s.serial_allowed(),
                "{at}: Mode Serial with decode {}",
                DecodeItem::Decode.get(s.decode())
            );
            assert!(
                s.get(Setting::TriggerQualifier) == 0 || s.qualifier_refused().is_none(),
                "{at}: Qualifier with {:?}",
                s.qualifier_refused()
            );
        });
    }
}

/// The user Setup is the one the menu choices give: a menu apply after any step changes nothing.
#[test]
fn a_menu_apply_after_any_step_changes_nothing() {
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03] {
        random_steps(20_000, seed, |u, at| {
            let before = *u.app.user;
            assert!(
                !u.app.menu_apply(&u.engine, NO_MEANS, None),
                "{at}:\n{before:?}\nmenu apply gives\n{:?}",
                *u.app.user
            );
        });
    }
}

/// The staged record is a copy of the whole choices: a data log, a Bode sweep, a Hold mode and Math
/// that start or end between the message and its apply stay as they are then.
#[test]
fn a_staged_message_writes_no_old_runtime_option_back() {
    for on in [true, false] {
        let set = |s: &mut UserSettings, on: bool| {
            s.set_log_running(on);
            s.set_bode_running(on);
            s.set_on_fail_stop(on);
            s.set_decode_list(on);
            s.set_hold(u8::from(on));
            s.set_math(u8::from(on));
            s.set_show(if on { 3 } else { 1 });
            s.set_bode(0, u8::from(on));
        };
        for msg in [
            ":CH1:COUPling AC",
            ":DECode:TYPE I2C",
            ":CH1:SCALe 1",
            ":CH1:COUPling AC;:DECode:TYPE I2C;:CH1:SCALe 1",
        ] {
            let mut u = Unit::boot();
            set(&mut u.app.settings, !on);
            u.scpi_between(msg, |app| set(&mut app.settings, on));
            let s = &u.app.settings;
            let now = (
                s.log_running(),
                s.bode_running(),
                s.on_fail_stop(),
                s.decode_list(),
                s.hold(),
                s.math(),
                s.bode(0),
            );
            assert_eq!(now, (on, on, on, on, u8::from(on), u8::from(on), u8::from(on)), "{msg}");
        }
    }
}

/// `*RST`: Math, Hold, Trend, Show and Invert at their power-on state, the display preferences
/// kept; a running data log goes on (the file side ends it), also one that started after the
/// message staged its changes.
#[test]
fn rst_sets_the_runtime_options_to_their_defaults() {
    let mut u = Unit::boot();
    let s = &mut u.app.settings;
    s.set_math(2);
    s.set_hold(1);
    s.set_trend(true);
    s.set_measures(5);
    s.set_show(3);
    s.set_invert(scope_core::channel::ChannelId::Ch2, true);
    s.set_seg_choice(2);
    s.set(Setting::Brightness, 3);
    s.set(Setting::LogInterval, 2);
    let mut want = UserSettings::new();
    want.set(Setting::Brightness, 3);
    want.set(Setting::LogInterval, 2);
    want.set_log_running(true);
    u.scpi_between("*RST", |app| app.set_log_running(true));
    assert_eq!(*u.app.settings, want);
    assert!(!u.app.menu_apply(&u.engine, NO_MEANS, None), "the Setup is the reset choices'");
}

/// Cursor Type FFT without a spectrum: the menu reads FFT, no line is on the screen and the arrows
/// move nothing.
#[test]
fn cursor_type_fft_ends_at_none_with_the_fft_view_off() {
    let mut u = Unit::boot();
    let fft = |on| Fft { on, ..Default::default() };
    let cursor = |u: &Unit| u.app.settings.get(Setting::CursorType);
    u.app.settings.set(Setting::CursorType, 4);
    let stored = u.app.saved_state();
    recall(&mut u, &stored);
    assert_eq!(cursor(&u), CURSOR_NONE, "stored, the view off");
    u.console_fft_view(&fft(true));
    recall(&mut u, &stored);
    assert_eq!(cursor(&u), 4, "stored, the view on");
    u.console_fft_view(&fft(false));
    assert_eq!(cursor(&u), CURSOR_NONE, "the view switched off");
}

/// A recalled state brings its own Invert, Default Setting ends it Off; Segments are not stored and
/// end Off: in the Setup, in the choices and in the menu's view of them, whatever the value before.
#[test]
fn recall_takes_the_stored_invert_and_ends_segments_off() {
    for default in [false, true] {
        let mut u = Unit::boot();
        let want = [false, !default];
        let stored = if default {
            let fresh = UserSettings::new();
            crate::command::SavedState {
                setup: scope_core::setup::Setup::default(),
                menu: fresh.values(),
                measures: fresh.measures_low(),
            }
        } else {
            u.app.settings.set_invert(scope_core::channel::ChannelId::Ch2, true);
            u.app.user.ch[1].invert = true;
            u.app.saved_state()
        };
        u.scpi(":ACQuire:SEGMents 4");
        (0..2).for_each(|c| {
            u.app.settings.set_invert(scope_core::channel::ChannelId::BOTH[c], !want[c]);
            u.app.user.ch[c].invert = !want[c];
        });
        assert_eq!((u.app.user.seg_lp.segments(), u.app.settings.seg_choice()), (2, 2));
        recall(&mut u, &stored);
        let ctx = if default { "Default Setting" } else { "recall" };
        assert_eq!(u.app.user.ch.map(|c| c.invert), want, "{ctx}: Setup");
        assert_eq!(u.app.user.seg_lp.segments(), 0, "{ctx}: Setup segments");
        let menu =
            [0, 1].map(|c| u.app.settings.invert(scope_core::channel::ChannelId::BOTH[c]) == 1);
        assert_eq!(menu, want, "{ctx}: menu");
        assert_eq!(u.app.settings.seg_choice(), 0, "{ctx}: menu segments");
        let c = u.app.settings.acq_choices().runtime;
        assert_eq!((c.invert, c.segments), (want, 0), "{ctx}: choices");
        assert!(
            !u.app.menu_apply(&u.engine, NO_MEANS, None),
            "{ctx}: the next menu apply changes nothing"
        );
    }
}

/// The start after a power-off: the saved Invert is in force in the Setup and shown by the menu.
#[test]
fn invert_is_back_after_a_power_off() {
    let mut u = Unit::boot();
    u.app.settings.set_invert(scope_core::channel::ChannelId::Ch1, true);
    u.app.user.ch[0].invert = true;
    let stored = u.app.saved_state();

    let mut app = crate::command::App::fresh(); // the fw's start
    app.load_boot(&stored, |_| RefMenuWrite { display: 0 });
    assert_eq!(app.user.ch.map(|c| c.invert), [true, false]);
    assert_eq!(
        [0, 1].map(|c| app.settings.invert(scope_core::channel::ChannelId::BOTH[c])),
        [1, 0]
    );
}

/// Math acquires both channels and refuses 64K; `*RST` ends it, so the same message may ask for
/// 64K.
#[test]
fn rst_makes_64k_available_after_math() {
    if crate::board_facts::is_hds2202() {
        return; // no 64K, with or without Math
    }
    let mut u = Unit::boot();
    u.app.settings.set_math(1);
    u.scpi("*RST;:CH2:DISPlay OFF;:ACQuire:DEPMem 64K");
    assert!(u.scpi(":SYSTem:ERRor?").starts_with("0,"));
    assert_eq!((u.scpi(":ACQuire:DEPMem?").as_str(), u.app.user.depth), ("64K", Depth::K64));
}

/// A message with more changes than the queue holds takes none of the refused command: choices and
/// Setup stay in step.
#[test]
fn a_refused_command_stages_nothing() {
    let mut u = Unit::boot();
    let fill = [":RUNNing STOP;:RUNNing RUN"; crate::scpi_tree::PENDING / 2].join(";");
    u.scpi(&format!("{fill};:CH2:DISPlay OFF"));
    assert!(u.scpi(":SYSTem:ERRor?").starts_with("-223,"));
    assert!(u.app.settings.acq_on()[1] && u.app.user.ch[1].on);
}

/// `*RST` behind a queue without room: the whole reset, also of what the message itself changed.
#[test]
fn rst_behind_a_full_queue_resets_everything() {
    let mut u = Unit::boot();
    let fresh = (*u.app.user, u.app.gen.f_uhz(), u.app.settings.values());
    u.scpi(":CH1:COUPling AC;:CH1:SCALe 5;:FUNCtion:FREQuency 12345;:RUNNing STOP;:MODe DMM");
    assert_ne!((*u.app.user, u.app.gen.f_uhz()), (fresh.0, fresh.1));
    assert_eq!((u.scpi(":MODe?").as_str(), u.scpi(":RUNNing?").as_str()), ("DMM", "STOP"));
    let fill = [":RUNNing RUN;:RUNNing STOP"; crate::scpi_tree::PENDING / 2].join(";");
    u.scpi(&format!("{fill};*RST"));
    assert!(u.scpi(":SYSTem:ERRor?").starts_with("0,"));
    assert_eq!((*u.app.user, u.app.gen.f_uhz(), u.app.settings.values()), fresh);
    assert_eq!((u.scpi(":MODe?").as_str(), u.scpi(":RUNNing?").as_str()), ("OSC", "RUN"));
}

/// The kept display preference a message sets ahead of its `*RST` stays set; its other changes go.
#[test]
fn rst_keeps_the_display_choice_of_its_own_message() {
    let mut u = Unit::boot();
    u.scpi(":DISPlay:BACKlighttime 60;:CH1:COUPling AC;:RUNNing STOP;*RST");
    assert_eq!(u.scpi(":DISPlay:BACKlighttime?;:CH1:COUPling?;:RUNNing?"), "60s;DC;RUN");
    // the same message without the reset takes all three: the reset is what drops two of them
    let mut u = Unit::boot();
    u.scpi(":DISPlay:BACKlighttime 60;:CH1:COUPling AC;:RUNNing STOP");
    assert_eq!(u.scpi(":DISPlay:BACKlighttime?;:CH1:COUPling?;:RUNNing?"), "60s;AC;STOP");
}

/// `:HORizontal:OFFSet` puts the trigger position on a whole sample, as the arrow keys do: the
/// window moves by whole samples, so the marker stands on the trace's trigger point.
#[test]
fn a_horizontal_offset_lands_on_a_whole_sample() {
    for tb in Tb::ALL {
        for div in ["0", "0.5", "1", "-1.3", "2.99", "1e9"] {
            let mut u = Unit::boot();
            u.app.user.tb = tb;
            u.scpi(&format!(":HORizontal:OFFSet {div}"));
            let sample = u.app.user.acq().derive().sample_ps() as i64;
            let asked = div.parse::<f64>().unwrap() * tb.ns() as f64 * 1e3;
            let ps = u.app.user.h_pos_ps;
            assert_eq!(ps % sample, 0, "timebase {tb:?}, {div} div: {ps} ps at {sample} ps");
            if asked < 1e12 {
                assert!((ps as f64 - asked).abs() <= sample as f64 / 2.0, "timebase {tb:?}, {div}");
            }
        }
    }
    let mut u = Unit::boot();
    assert_eq!(u.scpi(":HORizontal:SCALe 5ns;:HORizontal:OFFSet 1;:HORizontal:OFFSet?"), "1.60");
}

/// A unit with the Trigger menu on the page of the Qualifier item (its second item in Mode Edge).
fn at_qualifier() -> Unit {
    let mut u = Unit::boot();
    for key in [Key::Trigger, Key::F4, Key::F4, Key::F4] {
        u.key(key);
    }
    u
}

fn qualifier(u: &Unit) -> (u8, OtherLevel) {
    (u.app.settings.get(Setting::TriggerQualifier), u.app.user.trig_qual.other)
}

#[test]
fn the_qualifier_item_and_its_scpi_word_write_the_same() {
    let mut k = at_qualifier();
    let mut s = at_qualifier();
    for (word, stored) in [
        ("HIGH", (1, OtherLevel::High)),
        ("LOW", (2, OtherLevel::Low)),
        ("OFF", (0, OtherLevel::Any)),
    ] {
        k.key(Key::F2);
        s.scpi(&format!(":TRIGger:QUALifier {word}"));
        assert_eq!(s.scpi(":SYSTem:ERRor?;:TRIGger:QUALifier?"), format!("0,\"No error\";{word}"));
        assert_eq!((qualifier(&k), qualifier(&s)), (stored, stored), "{word}");
        assert_eq!(k.app.acq_setup, Some(*k.app.user), "{word}: the acquisition runs it");
        assert_same(&k, &s, word);
        assert_eq!(k.note.text(), None, "{word}");
    }
}

/// With one channel, or an image without the qualifier, the item stays Off and names the cause, and
/// the SCPI word is a settings conflict.
#[test]
fn a_refused_qualifier_stays_off_and_names_its_cause() {
    type Refuse = fn(&mut Unit);
    let causes: [(Refuse, &str); 3] = [
        (|u| drop(u.scpi(":CH1:DISPlay OFF")), "Qualifier off: needs CH1 and CH2"),
        (|u| drop(u.scpi(":CH2:DISPlay OFF")), "Qualifier off: needs CH1 and CH2"),
        (|u| u.app.set_image_qualifier(false), "Qualifier: FPGA image has none"),
    ];
    for (refuse, note) in causes {
        let mut u = at_qualifier();
        refuse(&mut u);
        for word in ["HIGH", "LOW"] {
            u.scpi(&format!(":TRIGger:QUALifier {word}"));
            assert_eq!(u.scpi(":SYSTem:ERRor?"), "-221,\"Settings conflict\"", "{note}: {word}");
            assert_eq!(qualifier(&u), (0, OtherLevel::Any), "{note}: {word}");
        }
        u.scpi(":TRIGger:QUALifier OFF");
        assert!(u.scpi(":SYSTem:ERRor?").starts_with("0,"), "{note}: OFF is always taken");
        assert_eq!(u.note.text(), None, "{note}: no note before the key");
        u.key(Key::F2);
        assert_eq!(qualifier(&u), (0, OtherLevel::Any), "{note}: key");
        assert_eq!(u.note.text(), Some(note));
    }
}

/// What takes the second channel or the image's qualifier away ends a set qualifier: in the
/// settings and in the Setup. The key that did it names the cause.
#[test]
fn a_set_qualifier_ends_with_its_channel_or_image() {
    let set = || {
        let mut u = Unit::boot();
        u.scpi(":TRIGger:QUALifier LOW");
        assert_eq!(qualifier(&u), (2, OtherLevel::Low));
        u
    };
    let mut u = set();
    u.scpi(":CH2:DISPlay OFF");
    assert_eq!(qualifier(&u), (0, OtherLevel::Any), "SCPI");
    assert_eq!(u.app.acq_setup, Some(*u.app.user));

    let mut u = set();
    u.key(Key::Ch2);
    assert_eq!((qualifier(&u), u.note.text()), ((2, OtherLevel::Low), None), "menu only");
    u.key(Key::F1); // Switch
    assert_eq!(qualifier(&u), (0, OtherLevel::Any), "key");
    assert_eq!(u.note.text(), Some("Qualifier off: needs CH1 and CH2"));

    let mut u = set();
    u.app.set_image_qualifier(false);
    assert_eq!(qualifier(&u), (0, OtherLevel::Any), "image");
    u.app.set_image_qualifier(true);
    assert_eq!(qualifier(&u), (0, OtherLevel::Any), "an ended qualifier does not come back");
}

/// Math acquires a channel whose Switch is Off, so the qualifier has its samples.
#[test]
fn math_allows_the_qualifier_with_one_channel_shown() {
    let mut u = Unit::boot();
    u.scpi(":CH2:DISPlay OFF");
    for key in [Key::Ch1, Key::F4, Key::F2] {
        u.key(key);
    }
    assert_ne!(u.app.settings.math(), 0);
    u.scpi(":TRIGger:QUALifier HIGH");
    assert!(u.scpi(":SYSTem:ERRor?").starts_with("0,"));
    assert_eq!(qualifier(&u), (1, OtherLevel::High));
    u.app.settings.set_math(0);
    assert_eq!(u.app.settings.get(Setting::TriggerQualifier), 0, "Math off ends it");
}

/// With one channel acquired the trigger source is that channel on every way in, and a key says
/// why; Math acquires both, so it leaves the source alone.
#[test]
fn the_trigger_source_is_a_channel_that_is_on() {
    let source = |u: &Unit| {
        let ran = u.app.acq_setup.map(|s| s.trig_source);
        assert_eq!(ran, Some(u.app.user.trig_source), "the acquisition runs it");
        (u.app.settings.get(Setting::TriggerSource), u.app.user.trig_source)
    };
    const CH1: (u8, ChannelId) = (0, ChannelId::Ch1);
    const CH2: (u8, ChannelId) = (1, ChannelId::Ch2);
    let on_ch2 = || {
        let mut u = Unit::boot();
        u.scpi(":TRIGger:SOURce CH2");
        assert_eq!(source(&u), CH2);
        u
    };

    let mut u = on_ch2();
    u.scpi(":CH2:DISPlay OFF");
    assert_eq!((source(&u), u.scpi(":TRIGger:SOURce?")), (CH1, "CH1".into()), "SCPI");
    u.scpi(":TRIGger:SOURce CH2");
    assert_eq!(u.scpi(":SYSTem:ERRor?"), "-221,\"Settings conflict\"");
    assert_eq!((source(&u), u.note.text()), (CH1, None), "a refused word");
    u.key(Key::Trigger);
    u.key(Key::F1); // Source
    assert_eq!((source(&u), u.note.text()), (CH1, Some("Source CH1: CH2 is off")), "Source key");
    u.scpi(":CH2:DISPlay ON;:CH1:DISPlay OFF");
    assert_eq!(source(&u), CH2, "the other way round");

    let mut u = on_ch2();
    u.key(Key::Ch2);
    u.key(Key::F1); // Switch
    assert_eq!((source(&u), u.note.text()), (CH1, Some("Source CH1: CH2 is off")), "Switch key");

    let mut st = on_ch2().app.saved_state();
    st.menu[Setting::Ch2Switch as usize] = 1;
    let mut u = Unit::boot();
    recall(&mut u, &st);
    assert_eq!(source(&u), CH1, "a loaded record");

    let mut u = on_ch2();
    for key in [Key::Ch1, Key::F4, Key::F2] {
        u.key(key);
    }
    assert_ne!(u.app.settings.math(), 0);
    u.scpi(":CH2:DISPlay OFF");
    assert_eq!(source(&u), CH2, "Math acquires CH2");
}

/// Mode Serial of a one-lane protocol needs the channel of Decode > Input on every way in: with it
/// off the trigger would wait for the byte on a channel nobody measures. Math acquires both.
#[test]
fn mode_serial_needs_its_input_channel() {
    const SERIAL: u8 = TrigKind::Serial as u8;
    let mode = |u: &Unit| {
        let ran = u.app.acq_setup.map(|s| s.trig_qual.kind);
        assert_eq!(ran, Some(u.app.user.trig_qual.kind), "the acquisition runs it");
        assert_eq!(u.app.settings.get(Setting::TriggerType), u.app.user.trig_qual.kind as u8);
        u.app.user.trig_qual.kind
    };
    let uart_on_ch2 = |ch2: &str| {
        let mut u = Unit::boot();
        u.scpi(&format!(":DECode:TYPE UART;:DECode:INPut CH2;:CH2:DISPlay {ch2}"));
        assert_eq!(u.scpi(":SYSTem:ERRor?"), "0,\"No error\"");
        u
    };
    // TRIG page 3, Mode: Serial is the last option
    let press_mode_to_the_last = |u: &mut Unit| {
        for key in [Key::Trigger, Key::F4, Key::F4] {
            u.key(key);
        }
        for _ in 0..SERIAL {
            u.key(Key::F1);
        }
    };

    let mut u = uart_on_ch2("OFF");
    press_mode_to_the_last(&mut u);
    assert_eq!(mode(&u), TrigKind::Edge, "Mode key: Serial is skipped");
    u.scpi(":TRIGger:TYPE SERial");
    assert_eq!(u.scpi(":SYSTem:ERRor?"), "-221,\"Settings conflict\"");
    assert_eq!((mode(&u), u.scpi(":TRIGger:TYPE?")), (TrigKind::Edge, "EDGE".into()), "SCPI");
    u.scpi(":DECode:INPut CH1;:TRIGger:TYPE SERial");
    assert_eq!(mode(&u), TrigKind::Serial, "Input CH1 is on");
    u.scpi(":DECode:INPut CH2");
    assert_eq!(mode(&u), TrigKind::Edge, "the input moves to the channel that is off");

    let mut u = uart_on_ch2("ON");
    press_mode_to_the_last(&mut u);
    assert_eq!(mode(&u), TrigKind::Serial, "Mode key with CH2 on");
    u.scpi(":TRIGger:TYPE EDGE;:TRIGger:TYPE SERial;:CH1:DISPlay OFF");
    assert_eq!(mode(&u), TrigKind::Serial, "SCPI, only CH2 on");

    let mut st = u.app.saved_state();
    let mut u = Unit::boot();
    recall(&mut u, &st);
    assert_eq!(mode(&u), TrigKind::Serial, "a loaded record with CH2 on");
    st.menu[Setting::Ch1Switch as usize] = 0;
    st.menu[Setting::Ch2Switch as usize] = 1;
    recall(&mut u, &st);
    assert_eq!(mode(&u), TrigKind::Edge, "a loaded record with CH2 off");

    let mut u = uart_on_ch2("OFF");
    for key in [Key::Ch1, Key::F4, Key::F2] {
        u.key(key);
    }
    assert_ne!(u.app.settings.math(), 0);
    u.scpi(":TRIGger:TYPE SERial");
    assert_eq!(mode(&u), TrigKind::Serial, "Math acquires CH2");
}

/// `*RST` sets the qualifier Off and keeps what the loaded image has.
#[test]
fn rst_ends_the_qualifier_and_keeps_the_image_flag() {
    let mut u = Unit::boot();
    u.scpi(":TRIGger:QUALifier HIGH");
    u.scpi("*RST");
    assert_eq!(qualifier(&u), (0, OtherLevel::Any));
    u.scpi(":TRIGger:QUALifier HIGH");
    assert_eq!(qualifier(&u), (1, OtherLevel::High), "the image still has it");
    u.app.set_image_qualifier(false);
    u.scpi("*RST");
    u.scpi(":TRIGger:QUALifier HIGH");
    assert!(u.scpi(":SYSTem:ERRor?").starts_with("-221,"), "the image still has none");
    assert_eq!(qualifier(&u), (0, OtherLevel::Any));
}
