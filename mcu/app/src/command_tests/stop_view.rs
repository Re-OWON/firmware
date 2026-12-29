//! A stopped record looked at with another time base: Left / Right and the offset command move
//! through the whole record, Run goes back to the ranges of the user's own Setup.
use super::*;
use crate::controls::{HeldRecord, arrow};
use scope_core::acq::Acq;
use scope_core::focus::{Arrow, Focus};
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
