//! Which trigger a load puts in force. A stored state holds the trigger twice: as menu values and
//! in the setup bytes. On every load path the menu values decide; the trigger level, the timebase
//! and the positions are in the setup bytes only and come from there.
use crate::command::{App, SavedState};
use crate::command_tests::Unit;
use crate::settings_rules_tests::recall;
use fat::SECTOR;
use scope_core::acq::{Slope, Sweep, TrigKind, TrigQual};
use scope_core::decode::menu::{Protocol, protocol, with_protocol};
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use settings::{Context, SLOTS, Saved, SlotOp, Slots, State, decode, decode_slot, encode};
use ui::menu::{SETTINGS, Setting, UserSettings, appended_values};
use ui::refs::RefMenuWrite;

/// The menu values of the shortest record of the current format version: up to the last digit of
/// the 11-bit serial value, without the wider value and the decode options.
const FEWEST: usize = Setting::TriggerDigit0 as usize + 1;

fn with_values(mut u: UserSettings, values: &[(Setting, u8)]) -> UserSettings {
    values.iter().for_each(|&(s, v)| u.set(s, v));
    u
}

/// Trigger on CH2, falling, Normal, AC, Slope: shorter than time 5, band 1, holdoff 4.
fn slope_menu() -> UserSettings {
    let values = [
        (Setting::Ch2Switch, 0),
        (Setting::TriggerSource, 1),
        (Setting::TriggerSlope, 1),
        (Setting::TriggerMode, 1),
        (Setting::TriggerCoupling, 1),
        (Setting::TriggerType, TrigKind::Slope as u8),
        (Setting::TriggerCondition, 1),
        (Setting::TriggerTime, 5),
        (Setting::TriggerBand, 1),
        (Setting::TriggerHoldoff, 4),
    ];
    with_values(UserSettings::new(), &values)
}

/// The same with Mode Serial on the CAN ID 0x123.
fn serial_menu() -> UserSettings {
    let mut u = slope_menu();
    u.set_decode(with_protocol(u.decode(), Protocol::Can));
    let values = [
        (Setting::TriggerType, TrigKind::Serial as u8),
        (Setting::TriggerDigit2, 1),
        (Setting::TriggerDigit1, 2),
        (Setting::TriggerDigit0, 3),
    ];
    with_values(u, &values)
}

/// Setup bytes whose trigger differs from both menus in every field.
fn other_setup() -> Setup {
    let trig_qual =
        TrigQual { kind: TrigKind::Pulse, time: 3, band: 2, ..Setup::default().trig_qual };
    let mut s = Setup { trig_qual, sweep: Sweep::Single, tb: Tb::Us5, ..Setup::default() };
    (s.trig_level_px, s.h_pos_ps) = (17, 2_000_000);
    (s.ch[0].range, s.ch[1].pos) = (5, -20);
    s
}

/// `st` in the current state and in every slot, stored and as the flash holds it.
fn stored<const M: usize>(st: State<M>) -> [u8; SECTOR] {
    let saved = Saved {
        current: st,
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        gen: None,
        phase: None,
    };
    let mut sector = [0u8; SECTOR];
    for slot in 0..SLOTS {
        encode(
            &saved,
            &SlotOp::Put(slot, st),
            if slot > 0 { Slots::Kept } else { Slots::Empty },
            Context { seq: 1, master: 0, defaults: &st.menu },
            &mut sector,
        );
    }
    sector
}

/// The start of the scope on the record `b`.
fn booted(b: &[u8; SECTOR]) -> App {
    let (_, saved) = decode::<SETTINGS>(b, 0, &appended_values()).expect("a valid record");
    let mut app = App::fresh(); // the fw's start (pass::boot new_app)
    app.load_boot(&saved.current, |_| RefMenuWrite { display: 0 });
    app
}

/// The recall of slot `slot` of the record `b` on a running scope.
fn recalled(b: &[u8; SECTOR], slot: usize) -> App {
    let st = decode_slot::<SETTINGS>(b, &appended_values(), slot).expect("a used slot");
    let mut u = Unit::boot();
    recall(&mut u, &st);
    assert!(u.app.acq_setup().is_some_and(|a| a.trig_qual == u.app.user().trig_qual));
    assert!(u.app.acq_setup().is_some_and(|a| a.trig_decode == u.app.user().trig_decode));
    u.app
}

fn trigger(s: &Setup) -> (u8, Slope, Sweep, bool, TrigQual) {
    (s.trig_source as u8, s.slope, s.sweep, s.trig_ac, s.trig_qual)
}

/// The trigger is the one of `slope_menu`, the rest the one of `other_setup`.
fn assert_slope(app: &App, path: &str) {
    let s = app.user();
    let want = TrigQual {
        kind: TrigKind::Slope,
        shorter: true,
        time: 5,
        band: 1,
        holdoff: 4,
        ..TrigQual::default()
    };
    assert_eq!(trigger(s), (1, Slope::Falling, Sweep::Normal, true, want), "{path}");
    assert_setup_part(s, path);
}

/// What only the setup bytes hold.
fn assert_setup_part(s: &Setup, path: &str) {
    let o = other_setup();
    assert_eq!((s.trig_level_px, s.tb, s.h_pos_ps), (o.trig_level_px, o.tb, o.h_pos_ps), "{path}");
    let ch = |s: &Setup| s.ch.map(|c| (c.range, c.pos));
    assert_eq!(ch(s), ch(&o), "{path}");
}

#[test]
fn start_and_recall_take_the_trigger_of_the_menu_values() {
    let b = stored(State { setup: other_setup(), menu: slope_menu().values(), measures: 0 });
    assert_slope(&booted(&b), "start");
    for slot in 0..SLOTS {
        assert_slope(&recalled(&b, slot), "recall");
    }
}

#[test]
fn start_and_recall_take_the_serial_trigger_of_the_menu_values() {
    let b = stored(State { setup: other_setup(), menu: serial_menu().values(), measures: 0 });
    for (app, path) in [(booted(&b), "start"), (recalled(&b, 7), "recall")] {
        let q = app.user().trig_qual;
        assert_eq!(
            (q.kind, protocol(app.user().trig_decode.get())),
            (TrigKind::Serial, Protocol::Can),
            "{path}"
        );
        assert_eq!((q.serial_value().id, q.holdoff), (0x123, 4), "{path}");
        assert_setup_part(app.user(), path);
    }
}

#[test]
fn start_and_recall_of_a_short_record_take_the_trigger_of_its_menu_values() {
    let menu: [u8; FEWEST] = slope_menu().values()[..FEWEST].try_into().unwrap();
    let b = stored(State { setup: other_setup(), menu, measures: 0 });
    assert_slope(&booted(&b), "start");
    assert_slope(&recalled(&b, 0), "recall");
}

/// Default Setting, Factory Setting and a start without a record load the power-on state.
#[test]
fn default_setting_and_reset_end_on_the_power_on_trigger() {
    let menu = UserSettings::new();
    let power_on =
        SavedState { setup: Setup::default(), menu: menu.values(), measures: menu.measures() };
    let want = trigger(App::new(power_on.setup, menu).user());
    let running = || {
        let mut u = Unit::boot();
        let st = State { setup: other_setup(), menu: slope_menu().values(), measures: 0 };
        recall(&mut u, &st);
        assert_ne!(trigger(u.app.user()), want);
        u
    };
    let mut u = running();
    recall(&mut u, &power_on);
    assert_eq!(trigger(u.app.user()), want, "Default Setting");
    let mut u = running();
    u.scpi("*RST");
    assert_eq!(trigger(u.app.user()), want, "*RST");
    assert_eq!(trigger(&Setup::default()), want, "the power-on Setup and menu agree");
}
