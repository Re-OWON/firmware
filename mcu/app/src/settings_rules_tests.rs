//! The rules between the settings hold whatever path changes them: random keys, SCPI messages, `*RST`, recalled
//! settings and the console commands on one unit, checked after every step.
extern crate std;
use std::format;
use std::string::String;

use crate::command::{Command, FftView, Start};
use crate::command_tests::Unit;
use crate::controls::{apply_menu, menu_choices, NO_MEANS};
use fpgamap::acq::{Depth, TrigKind};
use fpgamap::decode_menu::DecodeItem;
use fpgamap::fft::{Fft, Source};
use ui::menu::{Key, Setting};
use ui::refs::RefMenuWrite;

/// The console `SHADOW DEPTH`: the override, the menu apply, the restart when the Setup changed.
fn console_depth(u: &mut Unit, depth: Option<Depth>) {
    u.engine.depth = depth;
    if u.app.menu_apply(&u.engine, NO_MEANS) {
        let _ = u.app.start(Start::Restart, &mut u.engine);
    }
}

/// A recalled setting as the fw runs it: the choices, their Setup, then `Command::Recall`.
fn recall(u: &mut Unit, st: &crate::command::SavedState) {
    u.app.load_state(st, |_| RefMenuWrite { display: 0 });
    let mut setup = st.setup;
    apply_menu(&mut setup, &menu_choices(&u.app.settings, &u.engine), NO_MEANS);
    let _ = u.app.apply(Command::Recall(setup), &mut u.engine);
}

const COMMANDS: [&str; 24] = [
    ":CH1:DISPlay OFF", ":CH1:DISPlay ON", ":CH2:DISPlay OFF", ":CH2:DISPlay ON", ":CH1:COUPling AC", ":CH2:SCALe 1",
    ":ACQuire:DEPMem 4K", ":ACQuire:DEPMem 32K", ":ACQuire:DEPMem 64K", ":ACQuire:MODe PEAK", ":ACQuire:MODe SAMPle",
    ":ACQuire:SEGMents 4", ":ACQuire:SEGMents OFF", ":TRIGger:TYPE SERial", ":TRIGger:TYPE EDGE", ":DECode:TYPE I2C",
    ":DECode:TYPE UART", ":DECode:TYPE NEC", ":DECode:TYPE OFF", ":HORizontal:SCALe 1ms", ":RUNNing STOP", ":RUNNing RUN",
    "*RST", "*RST",
];

const KEYS: [Key; 13] = [
    Key::Ch1, Key::Ch2, Key::Hor, Key::Trigger, Key::Measure, Key::F1, Key::F2, Key::F3, Key::F4, Key::Up, Key::Down, Key::Return,
    Key::RunStop,
];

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
                let msg = (0..n).map(|_| COMMANDS[rnd(COMMANDS.len())]).collect::<std::vec::Vec<_>>().join(";");
                u.scpi(&msg);
                msg
            }
            27 => {
                let source = [Source::Ch1, Source::Ch2, Source::Math, Source::Both { next_ch2: false }][rnd(4)];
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

/// Who asks for span lane 1: Trend, Math, the FFT view. The FFT view of the Math stream is one owner with Math.
fn lane1_owners(u: &Unit) -> usize {
    let s = &u.app.settings;
    let fft = u.engine.fft_view().filter(|f| f.on);
    let math = s.math() != 0 && !fft.is_some_and(|f| f.source.is_math());
    usize::from(s.trend()) + usize::from(math) + usize::from(fft.is_some())
}

/// Math on, then the console `FFT 1`: the FFT view takes lane 1, as its key does.
#[test]
fn console_fft_takes_lane_1_from_math_and_trend() {
    for trend in [false, true] {
        let mut u = Unit::boot();
        u.app.settings.set_math(if trend { 0 } else { 1 });
        u.app.settings.set_trend(trend);
        u.console_fft_view(&Fft { on: true, ..Default::default() });
        assert_eq!((u.app.settings.math(), u.app.settings.trend(), lane1_owners(&u)), (0, false, 1), "Trend {trend}");
    }
}

/// Lane 1 has at most one owner, the FFT view of CH1+CH2 runs without a Hold mode, and Mode Serial is stored only while
/// it can run.
#[test]
fn every_path_keeps_the_exclusions() {
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03] {
        random_steps(20_000, seed, |u, at| {
            let s = &u.app.settings;
            assert!(lane1_owners(u) <= 1, "{at}: Math {}, Trend {}, FFT {:?}", s.math(), s.trend(), u.engine.fft_view());
            let both = u.engine.fft_view().is_some_and(|f| f.on && f.source.is_both());
            assert!(!both || s.hold() == 0, "{at}: FFT of CH1+CH2 with Hold {}", s.hold());
            let serial = s.get(Setting::TriggerType) == TrigKind::Serial as u8;
            assert!(!serial || s.serial_allowed(), "{at}: Mode Serial with decode {}", DecodeItem::OnOff.get(s.decode()));
        });
    }
}

/// The user Setup is the one the menu choices give: a menu apply after any step changes nothing.
#[test]
fn a_menu_apply_after_any_step_changes_nothing() {
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03] {
        random_steps(20_000, seed, |u, at| {
            let before = u.app.user;
            assert!(!u.app.menu_apply(&u.engine, NO_MEANS), "{at}:\n{before:?}\nmenu apply gives\n{:?}", u.app.user);
        });
    }
}
