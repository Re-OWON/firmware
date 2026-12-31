//! A stopped record looked at with another time base: Left / Right and the offset command move
//! through the whole record, Run goes back to the ranges of the user's own Setup.
use super::*;
use crate::controls::{HeldRecord, arrow};
use scope_core::acq::{Acq, AcqMode, ROLL_FROM_TB};
use scope_core::focus::{Arrow, Focus};
use scope_core::setup::display_window;
use scope_core::window::Window;

/// 32K at 2 ms/div (1.25 MSa/s), stopped and looked at with 10 us/div.
fn zoomed() -> (Unit, Acq) {
    let mut u = Unit::boot();
    let mut setup = *u.app.user;
    (setup.tb, setup.depth) = (Tb::Ms2, Depth::K32);
    *u.app.user = setup;
    u.app.restart_user(&mut u.engine);
    u.key(Key::RunStop);
    u.scpi(":HORizontal:SCALe 10us");
    assert_eq!((u.engine.stopped, u.engine.picture), (true, Some(Tb::Us10)));
    let acq = u.app.acq_setup.unwrap().record_acq(u.engine.split);
    (u, acq)
}

#[test]
fn a_zoomed_record_is_reached_to_both_ends_and_run_takes_the_users_range() {
    let (mut u, acq) = zoomed();
    let (lo, hi) = Window::pan_range_ps(&acq, Tb::Us10);
    let own = Window::h_range_ps(&u.app.user.acq());
    assert!(hi > own.1 && lo < own.0, "the record is longer than one the user's Setup makes");
    for (offset, end) in [("-100000", lo), ("100000", hi)] {
        u.scpi(&format!(":HORizontal:OFFSet {offset}"));
        assert_eq!(u.app.user.h_pos_ps, end, "{offset}");
        assert_eq!(u.app.acq_setup.map(|s| s.h_pos_ps), Some(end));
    }
    // another setting changed in Stop leaves the picture where it is
    u.scpi(":CH1:SCALe 500mV");
    assert_eq!(u.app.acq_setup.map(|s| (s.tb, s.h_pos_ps)), Some((Tb::Ms2, hi)));
    u.key(Key::RunStop);
    let user = *u.app.user;
    assert_eq!((user.tb, user.h_pos_ps), (Tb::Us10, Window::h_range_ps(&user.acq()).1));
    assert_eq!((u.engine.stopped, u.app.acq_setup), (false, Some(user)));
}

/// A stopped record cut far from its trigger does not hold position 0. `*RST` starts another
/// record, so the trigger is back in the screen centre, as after a `*RST` of a running scope.
#[test]
fn a_reset_in_stop_takes_no_position_of_the_record_it_ends() {
    for offset in ["-100000", "100000"] {
        let reset = |stop: bool| {
            let mut u = Unit::boot();
            u.scpi(&format!(":HORizontal:OFFSet {offset}"));
            if stop {
                u.key(Key::RunStop);
                let shown = u.app.acq_setup.unwrap();
                let (lo, hi) = Window::pan_range_ps(&shown.record_acq(u.engine.split), shown.tb);
                assert!(u.engine.stopped && (lo > 0 || hi < 0), "{offset}: {lo}..{hi}");
            }
            u.scpi("*RST");
            assert!(!u.engine.stopped);
            (*u.app.user, u.app.acq_setup)
        };
        let (user, started) = reset(true);
        assert_eq!(user.h_pos_ps, 0, "{offset}");
        assert_eq!((user, started), reset(false), "{offset}");
    }
}

/// One press = 5 columns of the picture in whole samples; a held key (first repeat after 500 ms,
/// then one per 100 ms) is at the end of the record within 10 s.
#[test]
fn left_and_right_step_by_the_picture() {
    let (u, acq) = zoomed();
    let held = HeldRecord { shown: u.app.acq_setup.unwrap(), rec: u.engine.record() };
    let mut s = *u.app.user;
    let press = |s: &mut Setup, repeat| {
        arrow(s, Focus::Horizontal, Arrow::Right, NO_MEANS, Some(&held), repeat)
    };
    assert!(press(&mut s, 0));
    // 5 columns of 400 ns = 2.5 samples of 800 ns
    assert_eq!(s.h_pos_ps, 3 * 800_000);
    let end = Window::pan_range_ps(&acq, Tb::Us10).1;
    let repeats = (1..=96).take_while(|&n| press(&mut s, n)).count();
    assert_eq!(s.h_pos_ps, end, "after {repeats} repeats");
    assert!(repeats < 96);
}

/// The offset command and the HEAD of the screen read-out speak of the picture; a time base outside
/// the limits of the record leaves the picture, and only the scale command gives it (it is the one
/// Run starts with).
#[test]
fn the_offset_command_and_the_screen_head_have_the_divisions_of_the_picture() {
    let (mut u, _) = zoomed();
    let mut position = |scale: &str, label: &str| {
        u.scpi(&format!(":HORizontal:SCALe {scale}"));
        u.scpi(":HORizontal:OFFSet 2");
        assert_eq!(u.app.user.h_pos_ps, 2 * 10_000_000 / 800_000 * 800_000, "{scale}");
        assert_eq!(u.scpi(":HORizontal:OFFSet?").trim(), "2.00", "{scale}");
        let head = u.scpi(":DATa:WAVe:SCReen:HEAD?");
        assert!(head.contains(r#""TIMEBASE":{"SCALE":"10us","HOFFSET":50}"#), "{scale}: {head}");
        assert_eq!(u.app.user.tb.label(), label);
    };
    position("10us", "10us");
    position("5ns", "5.0ns");
}

/// A stopped roll at each end of its record: a press beyond the end leaves the position there, and
/// the first press back moves the picture. Else the user presses Left or Right many times and the
/// picture stands still. The end is reached by the keys, the offset command, the jump of the event
/// list and a stop with a position that only a running roll takes.
#[test]
fn a_stopped_roll_moves_with_the_first_press_back_from_each_end() {
    for mode in [AcqMode::Sample, AcqMode::Peak] {
        let mut u = Unit::boot();
        (u.app.user.tb, u.app.user.mode) = (ROLL_FROM_TB, mode);
        let acq = u.app.user.acq();
        let (_, far) = Window::h_range_ps(&acq);
        let sample_ps = acq.derive().sample_ps() as i64;
        let last = acq.depth.samples() - 1;
        for (out, back, stop_at, offset, sample) in [
            (Arrow::Right, Arrow::Left, far, "100000", 0),
            (Arrow::Left, Arrow::Right, -far, "-100000", last),
        ] {
            for way in ["stop", "keys", "offset", "jump"] {
                u.app.user.h_pos_ps = if way == "stop" { stop_at } else { 0 };
                u.app.restart_user(&mut u.engine);
                u.key(Key::RunStop);
                let shown = u.app.acq_setup.unwrap();
                assert!(shown.roll() && u.engine.stopped);
                let held = HeldRecord { shown, rec: u.engine.record() };
                let press = |u: &mut Unit, key| {
                    arrow(&mut u.app.user, Focus::Horizontal, key, NO_MEANS, Some(&held), 0);
                    u.app.restart_with(&mut u.engine);
                    let first = display_window(&u.app.acq_setup.unwrap(), &held.rec).first();
                    (u.app.user.h_pos_ps / sample_ps, first)
                };
                match way {
                    "keys" => (0..200).for_each(|_| _ = press(&mut u, out)),
                    "offset" => _ = u.scpi(&format!(":HORizontal:OFFSet {offset}")),
                    "jump" => assert!(u.app.list_jump(&mut u.engine, sample)),
                    _ => {}
                }
                let picture = display_window(&u.app.acq_setup.unwrap(), &held.rec).first();
                let (end, still) = (press(&mut u, out), press(&mut u, out));
                let moved = press(&mut u, back);
                let ctx = format!("{mode:?} {out:?} {way}: end {end:?}, {still:?}, back {moved:?}");
                assert!(end == still && end.1 == picture, "{ctx}");
                assert_eq!((moved.0 - end.0).abs(), i64::from((moved.1 - end.1).abs()), "{ctx}");
                assert_ne!(moved.1, end.1, "{ctx}");
            }
        }
    }
}

/// Trigger Mode Serial, stopped: a decode option decodes the held record again at once, so the
/// scope must not say that it waits for Run. What the trigger looks for does wait and says so. Run
/// triggers with the options of the menu.
#[test]
fn a_decode_option_changed_in_stop_brings_no_note_and_run_triggers_with_it() {
    const WAITS: Option<&str> = Some("Stopped: applies at Run");
    // the clock of a two-wire protocol has another probe than its data
    let stopped = || {
        let mut u = Unit::boot();
        u.scpi(":CH1:PROBe 1X;:CH2:PROBe 10X;:DECode:TYPE UART;:TRIGger:TYPE SERial");
        for key in [Key::Measure, Key::F4, Key::F1, Key::F4, Key::RunStop] {
            u.key(key);
        }
        assert!(u.engine.stopped && u.app.acq_setup == Some(*u.app.user));
        u.note = ui::note::Note::new();
        u
    };
    type Change = fn(&mut Unit);
    let changes: [(&str, Change, Option<&str>); 5] = [
        ("Format", |u| _ = u.key(Key::F1), None),
        ("Baud", |u| _ = u.scpi(":DECode:BAUD 115200"), None),
        ("protocol", |u| _ = u.scpi(":DECode:TYPE I2C"), None),
        ("level", |u| _ = u.scpi(":TRIGger:EDGe:LEVel 1"), WAITS),
        ("Digit 1", |u| _ = u.scpi(":TRIGger:SERial:DATA 16"), WAITS),
    ];
    for (what, change, note) in changes {
        let mut u = stopped();
        let shown = u.app.acq_setup;
        change(&mut u);
        assert_ne!(shown, Some(*u.app.user), "{what}: the user's Setup changed");
        assert_eq!((u.engine.stopped, u.app.acq_setup), (true, shown), "{what}");
        assert_eq!(u.note.text(), note, "{what}");
        u.key(Key::RunStop);
        assert_eq!((u.engine.stopped, u.app.acq_setup), (false, Some(*u.app.user)), "{what}");
        let trigger = u.app.user.trig_decode.get();
        assert_eq!(trigger, u.app.settings.decode(), "{what}: Run triggers with the options");
    }
}
