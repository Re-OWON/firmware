//! Which trigger a load puts in force. A stored state holds the trigger twice: as menu values and
//! in the setup bytes. On every load path the menu values decide; the trigger level, the timebase
//! and the positions are in the setup bytes only and come from there.
use crate::command::{App, SavedState};
use crate::command_tests::Unit;
use crate::settings_rules_tests::recall;
use fat::SECTOR;
use scope_core::acq::{Slope, Sweep, TrigKind, TrigQual};
use scope_core::decode::menu::{Protocol, with_protocol};
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use settings::{
    Context, SETUP_LEN, SLOTS, Saved, Slot, SlotOp, Slots, State, decode, decode_slot, encode,
};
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
    for slot in Slot::ALL {
        encode(
            &saved,
            &SlotOp::Put(slot, st),
            if slot.index() > 0 { Slots::Kept } else { Slots::Empty },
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

/// The recall of `slot` of the record `b` on a running scope.
fn recalled(b: &[u8; SECTOR], slot: Slot) -> App {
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
    for slot in Slot::ALL {
        assert_slope(&recalled(&b, slot), "recall");
    }
}

#[test]
fn start_and_recall_take_the_serial_trigger_of_the_menu_values() {
    let b = stored(State { setup: other_setup(), menu: serial_menu().values(), measures: 0 });
    for (app, path) in [(booted(&b), "start"), (recalled(&b, Slot::ALL[7]), "recall")] {
        let q = app.user().trig_qual;
        assert_eq!(
            (q.kind, app.user().trig_decode.get().protocol),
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
    assert_slope(&recalled(&b, Slot::ALL[0]), "recall");
}

/// Default Setting, Factory Setting and a start without a record load the power-on state.
#[test]
fn default_setting_and_reset_end_on_the_power_on_trigger() {
    let menu = UserSettings::new();
    let power_on =
        SavedState { setup: Setup::default(), menu: menu.values(), measures: menu.measures_low() };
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

/// Copy A of a NSETUP.BIN written by the build of commit c960e2091e (56 menu values, a measures
/// mask of 16 bits) in hex: the header with the current state, the state of S3 (the one used slot)
/// and the CRC. The other slots are zero bytes; the blocks behind the record are left out (0xFF).
const MASK16_CURRENT: &str = concat!(
    "4e53455406003800090000000401000500000001000aecff000900000002110080841e0000000000",
    "00010003020000000180000100000000030000000000000101000000010101010000000000000004",
    "0301020303060105010401020302000000000000000000000c0c",
);
const MASK16_S3: &str = concat!(
    "01000500000001000aecff000900000002110080841e000000000000010003020000000180000001",
    "00000002000000000000000000000001010101000000000000000903010003000401050104000000",
    "00000000000000000000000c00",
);
const MASK16_CRC: &str = "49943939";
/// The menu values of that build.
const MASK16_VALUES: usize = 56;

fn mask16_record() -> [u8; SECTOR] {
    let state_len = SETUP_LEN + 2 + MASK16_VALUES;
    let crc_at = 13 + (1 + SLOTS) * state_len;
    let mut b = [0xFF; SECTOR];
    b[..crc_at].fill(0);
    let parts = [(0, MASK16_CURRENT), (13 + 3 * state_len, MASK16_S3), (crc_at, MASK16_CRC)];
    for (at, hex) in parts {
        for (k, byte) in b[at..at + hex.len() / 2].iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * k..2 * k + 2], 16).expect("hex");
        }
    }
    b
}

/// A record written while the measures mask had 16 bits: the current state and the used slot load
/// with their chosen types (Freq and Duty) and every menu value unchanged, and the types past bit
/// 15 are not chosen.
#[test]
fn a_record_with_a_mask_of_16_bits_loads_with_its_types_and_values_unchanged() {
    let b = mask16_record();
    let values = |hex: &str, at: usize| {
        let digits = hex.as_bytes()[2 * at..].chunks(2);
        let bytes = digits.map(|d| core::str::from_utf8(d).ok());
        bytes
            .map(|d| u8::from_str_radix(d.expect("hex"), 16).expect("hex"))
            .collect::<std::vec::Vec<u8>>()
    };
    let current = values(MASK16_CURRENT, 13 + SETUP_LEN + 2);
    let slot = values(MASK16_S3, SETUP_LEN + 2);
    assert_eq!((current.len(), slot.len()), (MASK16_VALUES, MASK16_VALUES));
    for (app, want, path) in
        [(booted(&b), current, "start"), (recalled(&b, Slot::ALL[2]), slot, "recall")]
    {
        let u = app.settings();
        assert_eq!(u.measures(), 0x8001, "{path}");
        assert_eq!(u.values()[..MASK16_VALUES], want, "{path}");
        assert_eq!(u.get(Setting::MeasuresHigh), 0, "{path}");
    }
    for empty in Slot::ALL.into_iter().filter(|s| s.index() != 2) {
        assert!(decode_slot::<SETTINGS>(&b, &appended_values(), empty).is_none(), "{empty:?}");
    }
}

/// The types of mask bits 16 and 17 (the power kinds) come back from the current state and from a
/// slot, beside types of the low 16 bits.
#[test]
fn the_power_kinds_survive_a_record_and_a_slot() {
    let state = |mask: u32| {
        let mut u = UserSettings::new();
        u.set_measures(mask);
        let measures = u.measures() as u16;
        State { setup: Setup::default(), menu: u.values(), measures }
    };
    let loaded = |st: &State<SETTINGS>| {
        let mut u = UserSettings::new();
        ui::menu::load_values(&mut u, &st.menu);
        u.load_measures(st.measures, &st.menu);
        u.measures()
    };
    let defaults = UserSettings::new().values();
    let saved = Saved::<SETTINGS> {
        current: state(0x3_8001),
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        gen: None,
        phase: None,
    };
    let mut sector = [0u8; fat::SECTOR];
    encode(
        &saved,
        &SlotOp::Put(Slot::ALL[0], state(0x2_0040)),
        Slots::Empty,
        Context { seq: 1, master: 0, defaults: &defaults },
        &mut sector,
    );
    let (_, back) = decode::<SETTINGS>(&sector, 0, &defaults).unwrap();
    assert_eq!(loaded(&back.current), 0x3_8001);
    let slot = settings::decode_slot::<SETTINGS>(&sector, &defaults, Slot::ALL[0]).unwrap();
    assert_eq!(loaded(&slot), 0x2_0040);
}
