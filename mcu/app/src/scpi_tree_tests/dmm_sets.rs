//! Sequences of `:DMM` sets: the meter ends in the state they ask for, or a set answers an error.
use super::*;
use dmm::{ChipKey, Func, Input, Pattern, Reading, Session, Step, Unit};

const CONFLICT: &str = "-221,\"Settings conflict\"";

/// The firmware's session, the SCPI bench and a chip that takes every key.
struct Meter {
    bench: Bench,
    session: Session,
    chip: Reading,
}

impl Meter {
    /// The chip measures DC V in auto range; one frame showed it.
    fn new() -> Meter {
        let chip = reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, true);
        let bench = dmm_bench(chip);
        Meter { session: bench.i.dmm, bench, chip }
    }

    /// One message, as fw pass/scpi_link.rs runs it.
    fn send(&mut self, msg: &str) -> String {
        self.bench.i.dmm = self.session.remote_copy();
        let reply = self.bench.run(msg);
        if self.bench.take_changes() & change::DMM != 0 {
            self.session.remote_apply(self.bench.i.dmm);
        }
        reply
    }

    /// The link sends the queued keys (fw pass/dmm.rs) until none is left.
    fn send_keys(&mut self) {
        while let Some(plan) = self.session.next_plan(false) {
            for &step in plan.steps() {
                self.chip_takes(step);
            }
        }
    }

    /// The chip takes one step. Its keys and cycles are those of the meter's key table (SELECT
    /// cycles DC <-> AC and Ohm -> Cont -> Diode -> Ohm, REL toggles, RANGE leaves auto, AUTO sets
    /// it) and of the header of `mcu/dmm/src/lib.rs` (a pattern change starts the first function of
    /// the new input group).
    ///
    /// HYPOTHESIS: a switch of function clears REL and sets AUTO; a unit log of the chip frames
    /// after a SELECT or a pattern step would prove it.
    fn chip_takes(&mut self, step: Step) {
        let to = |func, input| Some((func, input));
        let switched = match step {
            Step::Pattern(Pattern::V) => to(Func::Dcv, Input::V),
            Step::Pattern(Pattern::MilliV) => to(Func::Dcv, Input::MilliV),
            Step::Pattern(Pattern::A) => to(Func::Dca, Input::A),
            Step::Pattern(Pattern::MilliA) => to(Func::Dca, Input::MilliA),
            Step::Pattern(Pattern::Ohm) => to(Func::Ohm, Input::Res),
            Step::Pattern(Pattern::Cap) => to(Func::Cap, Input::Cap),
            s if s == ChipKey::Select.step() => {
                let next = match self.chip.func.unwrap() {
                    Func::Dcv => Func::Acv,
                    Func::Acv => Func::Dcv,
                    Func::Dca => Func::Aca,
                    Func::Aca => Func::Dca,
                    Func::Ohm => Func::Cont,
                    Func::Cont => Func::Diode,
                    Func::Diode => Func::Ohm,
                    Func::Cap => Func::Cap,
                };
                to(next, self.chip.input.unwrap())
            }
            s => {
                self.chip.rel ^= s == ChipKey::Rel.step();
                self.chip.auto |= s == ChipKey::Auto.step();
                self.chip.auto &= s != ChipKey::Range.step();
                None
            }
        };
        if let Some((func, input)) = switched {
            (self.chip.func, self.chip.input) = (Some(func), Some(input));
            (self.chip.rel, self.chip.auto) = (false, true);
        }
    }

    /// Frames show the chip as it is now.
    fn show(&mut self, frames: u32) {
        for _ in 0..frames {
            self.session.set_last(Some(self.chip));
            self.session.set_hold(self.session.hold()); // not held: the frame is the shown reading
            self.session.set_frames(self.session.frames() + 1);
            self.send_keys();
        }
    }

    /// The RANGE presses of the range goal arrived: the chip shows the manual range.
    fn range_reached(&mut self) {
        assert!(self.session.range_goal().is_some());
        self.session.set_range_goal(None);
        self.chip.auto = false;
    }

    fn func(&self) -> Func {
        self.chip.func.unwrap()
    }
}

/// What a sequence ends in: the function, REL, AUTO.
type End = (Func, bool, bool);

const SEQUENCES: [(&[&str], End); 14] = [
    (&[":DMM:CONF:VOLT AC", ":DMM:CONF:VOLT DC"], (Func::Dcv, false, true)),
    (&[":DMM:CONF:VOLT AC", ":DMM:CONF:VOLT AC"], (Func::Acv, false, true)),
    (&[":DMM:CONF RES", ":DMM:CONF CONT"], (Func::Cont, false, true)),
    (&[":DMM:CONF DIOD", ":DMM:CONF RES"], (Func::Ohm, false, true)),
    (&[":DMM:CONF:CURR AC", ":DMM:CONF:CURR DC"], (Func::Dca, false, true)),
    (&[":DMM:CONF RES", ":DMM:CONF:VOLT AC"], (Func::Acv, false, true)),
    (&[":DMM:CONF RES", ":DMM:AUTo ON"], (Func::Ohm, false, true)),
    (&[":DMM:CONF RES", ":DMM:AUTo OFF"], (Func::Ohm, false, false)),
    (&[":DMM:CONF RES", ":DMM:REL ON"], (Func::Ohm, true, true)),
    (&[":DMM:REL ON", ":DMM:AUTo ON"], (Func::Dcv, true, true)),
    (&[":DMM:REL ON", ":DMM:AUTo OFF", ":DMM:REL OFF"], (Func::Dcv, false, false)),
    (&[":DMM:AUTo OFF", ":DMM:REL ON", ":DMM:AUTo ON"], (Func::Dcv, true, true)),
    (&[":DMM:REL ON", ":DMM:CONF:VOLT DC"], (Func::Dcv, true, true)),
    (&[":DMM:REL ON", ":DMM:CONF RES", ":DMM:CONF:VOLT DC"], (Func::Dcv, false, true)),
];

fn assert_ends_in(m: &mut Meter, how: &str, sets: &[&str], (func, rel, auto): End) {
    m.send_keys();
    assert_eq!((m.func(), m.chip.rel, m.chip.auto), (func, rel, auto), "{how}: {sets:?}");
    m.bench.no_error();
    let on_off = |on| if on { "ON" } else { "OFF" };
    let want = format!("{};{}", on_off(rel), on_off(auto));
    assert_eq!(m.send(":DMM:REL?;:DMM:AUTo?"), want, "{how}, before a frame: {sets:?}");
    m.show(6);
    assert_eq!(m.send(":DMM:REL?;:DMM:AUTo?"), want, "{how}, after the frames: {sets:?}");
}

#[test]
fn the_sets_of_one_message_all_reach_the_meter() {
    for (sets, end) in SEQUENCES {
        let mut m = Meter::new();
        m.send(&sets.join(";"));
        assert_ends_in(&mut m, "one message", sets, end);
    }
}

#[test]
fn the_sets_of_quick_messages_all_reach_the_meter() {
    for (sets, end) in SEQUENCES {
        // the keys of a set still wait for the link when the next one comes
        let mut m = Meter::new();
        for set in sets {
            m.send(set);
        }
        assert_ends_in(&mut m, "keys queued", sets, end);
        // the keys are sent, no frame shows them yet
        let mut m = Meter::new();
        for set in sets {
            m.send(set);
            m.send_keys();
        }
        assert_ends_in(&mut m, "keys sent", sets, end);
        // the frames showed each set
        let mut m = Meter::new();
        for set in sets {
            m.send(set);
            m.show(6);
        }
        assert_ends_in(&mut m, "frames between", sets, end);
    }
}

#[test]
fn rel_after_a_queued_ac_function_is_refused() {
    let mut m = Meter::new();
    m.send(":DMM:CONF:VOLT AC;:DMM:REL ON");
    assert_eq!(m.bench.err(), CONFLICT);
    m.send_keys();
    assert_eq!((m.func(), m.chip.rel), (Func::Acv, false));
    assert_eq!(m.send(":DMM:REL?"), "OFF");
}

/// A manual range is reached frame by frame: a later set keeps it, ends it by its own meaning, or
/// is refused.
#[test]
fn a_manual_range_is_not_lost_to_a_later_set() {
    let goal = |m: &Meter| m.session.range_goal().map(|g| g.index);
    let mut m = Meter::new();
    m.send(":DMM:RANG 20V;:DMM:REL ON");
    assert_eq!((m.bench.err().as_str(), goal(&m)), (CONFLICT, Some(2)));
    for set in [":DMM:AUTo OFF", ":DMM:CONF:VOLT DC"] {
        m.send(set);
        assert_eq!(goal(&m), Some(2), "{set}");
    }
    m.send(":DMM:AUTo ON");
    assert_eq!(goal(&m), None, "auto range replaces the manual one");
    m.bench.no_error();
}

/// The range is looked for on the function asked before it, not on the frames before the switch.
#[test]
fn a_range_after_a_queued_function_waits_for_the_switch() {
    let mut m = Meter::new();
    m.send(":DMM:CONF:VOLT AC;:DMM:RANG 20V");
    let goal = m.session.range_goal().unwrap();
    assert_eq!((goal.index, goal.wait), (2, dmm::SWITCH_SETTLE_FRAMES));
    m.send_keys();
    assert_eq!(m.func(), Func::Acv);
}

/// More keys than the queue holds: the set that finds no room answers an error, the ones before it
/// stay.
#[test]
fn a_set_without_room_for_its_keys_answers_an_error() {
    let mut m = Meter::new();
    let mut taken = false;
    while m.bench.err().starts_with("0,") {
        taken = !taken;
        assert!(m.session.queued().is_none_or(|p| p.steps().len() <= dmm::PLAN_MAX));
        m.send(if taken { ":DMM:REL ON" } else { ":DMM:REL OFF" });
        assert!(m.session.queued().is_some());
        if m.session.queued().unwrap().steps().len() == 1 && !taken {
            panic!("a REL press was lost");
        }
    }
    m.send_keys();
    assert_eq!(m.chip.rel, !taken, "the refused set changed nothing");
    assert_eq!(m.send(":DMM:REL?"), if taken { "OFF" } else { "ON" });
}

/// A key on the panel replaces what the sets queued, and the queries follow the frames again.
#[test]
fn a_panel_key_replaces_the_keys_of_the_sets() {
    let mut m = Meter::new();
    m.send(":DMM:REL ON");
    m.session.queue(dmm::auto_plan());
    assert_eq!(m.session.queued(), Some(dmm::auto_plan()));
    assert_eq!(m.send(":DMM:REL?"), "OFF");
}

/// A manual range on another function, reached long after the function switch brought auto range.
fn on_a_reached_range() -> Meter {
    let mut m = Meter::new();
    m.send(":DMM:CONF RES");
    m.show(6);
    m.send(":DMM:RANG 20V");
    m.show(6);
    m.range_reached();
    m.show(6);
    m
}

#[test]
fn a_reached_manual_range_reads_manual_behind_a_rel_press() {
    assert_eq!(on_a_reached_range().send(":DMM:REL ON;:DMM:AUTo?"), "OFF");
}

#[test]
fn auto_off_keeps_a_reached_manual_range_behind_a_rel_press() {
    let mut m = on_a_reached_range();
    m.send(":DMM:REL ON;:DMM:AUTo OFF");
    m.bench.no_error();
    let rel = ::dmm::rel_plan(m.session.state(), false);
    assert_eq!(m.session.queued(), rel, "no RANGE press");
}

/// A manual range ends the auto state asked just before it.
#[test]
fn a_manual_range_replaces_an_auto_range_asked_before() {
    let mut m = Meter::new();
    m.send(":DMM:AUTo ON;:DMM:RANG 20V");
    m.send_keys();
    m.show(1); // the chip shows auto range: the range is looked for from here on
    m.range_reached();
    m.show(1);
    assert_eq!(m.send(":DMM:AUTo?"), "OFF");
}

/// REL switched off on the panel, or by leaving and entering the meter, is off for the next set.
#[test]
fn rel_ended_off_the_sets_is_pressed_again() {
    let panel_key = |m: &mut Meter| {
        m.session.key_pressed();
        m.session.queue(::dmm::rel_plan(m.session.state(), false).unwrap());
    };
    let new_entry = |m: &mut Meter| {
        m.session.leave();
        m.session.enter();
        m.chip.rel = false;
    };
    type Ending = fn(&mut Meter);
    let ends: [(&str, Ending); 2] = [("panel", panel_key), ("entry", new_entry)];
    let pressed = ends.map(|(how, end)| {
        let mut m = Meter::new();
        m.send(":DMM:REL ON");
        m.show(6);
        end(&mut m);
        m.show(6);
        assert!(!m.chip.rel, "{how}");
        m.send(":DMM:AUTo ON;:DMM:REL ON");
        m.send_keys();
        m.bench.no_error();
        (how, m.chip.rel)
    });
    assert_eq!(pressed, [("panel", true), ("entry", true)]);
}

/// REL ON, then a manual range: the frames from before the REL key still show auto range, a RANGE
/// press on them would step a range the chip has already fixed.
#[test]
fn a_manual_range_behind_a_rel_press_waits_until_rel_is_shown() {
    const AUTO_20V: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0x00];
    const REL_20V: [u8; 7] = [0x32, 0x00, 0x00, 0x10, 0x01, 0x00, 0x40];
    let mut m = Meter::new();
    m.session.frame_in(&AUTO_20V);
    m.send(":DMM:REL ON;:DMM:RANG 20V");
    m.bench.no_error();
    m.send_keys();
    for payload in [[AUTO_20V; 7], [REL_20V; 7]].concat() {
        m.session.frame_in(&payload);
        assert_eq!(m.session.queued(), None, "no RANGE press");
    }
    assert_eq!(m.session.range_goal(), None, "the range is reached");
}

/// A REL press the chip did not take is given up after its own frames, whatever is set meanwhile.
#[test]
fn a_later_set_does_not_renew_a_refused_rel() {
    let mut m = Meter::new();
    m.send(":DMM:REL ON");
    m.send_keys();
    m.chip.rel = false;
    m.show(u32::from(dmm::SET_END_FRAMES) - 1);
    assert_eq!(m.send(":DMM:AUTo ON;:DMM:REL?"), "ON", "its frames still run");
    m.show(1);
    assert_eq!(m.send(":DMM:REL?"), "OFF");
}

/// The AUTO press that still waits serves the later set too; the manual range between them ends.
#[test]
fn auto_range_behind_a_waiting_auto_press_ends_the_manual_range() {
    let mut m = Meter::new();
    for set in [":DMM:AUTo ON", ":DMM:AUTo ON", ":DMM:RANG 20V", ":DMM:AUTo ON"] {
        m.send(set);
    }
    assert_eq!(m.session.range_goal(), None);
    m.show(6);
    assert!(m.chip.auto);
    assert_eq!(m.send(":DMM:AUTo?"), "ON");
    m.bench.no_error();
}

/// AUTo ON, then the manual range the chip already shows: the frames that still show the range from
/// before the AUTO press do not count as the range reached.
#[test]
fn a_manual_range_the_chip_shows_follows_an_auto_press_set_before_it() {
    const MANUAL_20V: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x00, 0x00];
    const AUTO_20V: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0x00];
    let mut m = Meter::new();
    m.chip.auto = false;
    m.session.frame_in(&MANUAL_20V);
    m.send(":DMM:AUTo ON;:DMM:RANG 20V");
    m.bench.no_error();
    // the chip frames show its state two frames late (the press settle time)
    let mut shown = [false; 2];
    for _ in 0..14 {
        let payload = if shown[0] { AUTO_20V } else { MANUAL_20V };
        shown = [shown[1], m.chip.auto];
        m.session.frame_in(&payload);
        while let Some(plan) = m.session.next_plan(false) {
            for &step in plan.steps() {
                m.chip_takes(step);
            }
        }
    }
    assert!(!m.chip.auto, "the meter ends in the manual range");
    assert_eq!(m.session.range_goal(), None);
}

/// `:DMM:CONFigure RES;:DMM:MEAS?` on 1.234 V must not read as 1.234 ohm: no value until the frames
/// show what the set asked for. A new range alone, or a set that presses nothing, keeps the value.
#[test]
fn meas_has_no_value_until_the_frames_show_a_new_function_or_rel() {
    const OLD: &str = "1.2340e+00";
    const NONE: &str = "9.91e37";
    for (set, meanwhile) in [
        (":DMM:CONF RES", NONE),
        (":DMM:CONF:VOLT AC", NONE),
        (":DMM:RANG 200MV", NONE),
        (":DMM:REL ON", NONE),
        (":DMM:AUTo OFF", OLD),
        (":DMM:RANG 20V", OLD),
        (":DMM:CONF:VOLT DC", OLD),
    ] {
        let mut m = Meter::new();
        let before = m.chip;
        let same_message = m.send(&format!("{set};:DMM:MEAS?"));
        m.send_keys();
        let after = std::mem::replace(&mut m.chip, before);
        m.show(6); // these frames are still from before the keys
        m.chip = after;
        let old_frames = m.send(":DMM:MEAS?");
        m.chip.count = 4700;
        m.show(2); // the first one of a new function may hold no measured value
        let settled = m.send(":DMM:MEAS?");
        m.bench.no_error();
        let got = [same_message.as_str(), &old_frames, &settled];
        assert_eq!(got, [meanwhile, meanwhile, "4.7000e+00"], "{set}");
    }
}

/// `:DMM:CONFigure CONTinuity` with open leads must not read 0 ohm, a short: the chip shows the new
/// function with count 0 for up to 0.7 s before its first measured frame, one frame a look.
#[test]
fn meas_skips_the_zero_frames_the_chip_sends_before_it_measures() {
    // the chip's frames: continuity, diode, capacitance with the frames before a measured one
    const CONT: [u8; 7] = [0xB0, 0x00, 0x00, 0x20, 0x00, 0x10, 0x18];
    const DIODE: [u8; 7] = [0xB0, 0x00, 0x00, 0x0C, 0x00, 0x10, 0x02];
    const CAP: [u8; 7] = [0xE0, 0x00, 0x00, 0x08, 0x00, 0xA0, 0x80];
    for (set, stale, looks) in
        [(":DMM:CONF CONT", CONT, 7), (":DMM:CONF DIOD", DIODE, 7), (":DMM:CONF CAP", CAP, 1)]
    {
        let mut m = Meter::new();
        m.send(set);
        m.send_keys();
        for look in 0..looks {
            m.session.frame_in(&stale);
            assert_eq!(m.send(":DMM:MEAS?"), "9.91e37", "{set}, look {look}");
        }
        let measured = [stale[0], 0x04, 0xD2, stale[3], stale[4], stale[5], stale[6]];
        for _ in 0..2 {
            m.session.frame_in(&measured); // the firmware keeps one look back
        }
        let value = m.send(":DMM:MEAS?");
        assert!(value.starts_with("1.2340e"), "{set}: {value}");
        m.bench.no_error();
    }
}
