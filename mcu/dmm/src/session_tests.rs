//! Host tests of the DMM session (dmm session.rs: enter / leave / chip_silent / frame / goal_step
//! / hold / plan slot).
extern crate std;
use crate::session::asks::SET_LAG_FRAMES;
use crate::session::*;
use crate::stats::{Stat, StatValue};
use crate::{Func, OVERLOAD_COUNT, Reading, Unit};
use scope_core::model::CapTop;

/// Payload b1..b7 (tests' layout): code/range nibbles, count big endian, b4..b7.
fn pl(code: u8, range: u8, count: u16, b4: u8, b5: u8, b6: u8, b7: u8) -> [u8; 7] {
    let c = count.to_be_bytes();
    [code << 4 | range, c[0], c[1], b4, b5, b6, b7]
}
/// DC V input, range 2, 1.234 V, auto.
const DCV: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0];

fn running() -> Session {
    let mut d = Session::new();
    let _ = d.enter();
    d.link = Link::Running; // as after a first frame, with frames still 0
    d
}

/// A capacitor above 2 mF: the scope with the 20 mF range shows its value, one without it shows OL
/// in its highest range, also after the meter was left and entered again.
#[test]
fn the_20_mf_range_is_shown_only_on_a_model_that_has_it() {
    for (top, index, count) in [(CapTop::Mf20, 7, 470), (CapTop::Mf2, 6, OVERLOAD_COUNT)] {
        let mut d = Session::new();
        d.set_cap_top(top);
        for _ in 0..2 {
            let _ = d.enter();
            let _ = d.frame(&pl(0xE, 7, 470, 0x20, 0, 0, 0x80));
            let r = d.shown().unwrap();
            assert_eq!(
                (r.range_index(), r.count, r.overload()),
                (index, count, top == CapTop::Mf2)
            );
            // the range below it is the same on both
            let _ = d.frame(&pl(0xE, 6, 1234, 0x10, 0, 0, 0x80));
            let r = d.shown().unwrap();
            assert_eq!((r.range_index(), r.count, r.overload()), (6, 1234, false));
        }
    }
}

#[test]
fn range_kick_on_low_input_range_0() {
    let mut d = running();
    assert_eq!(d.frame(&pl(1, 0, 5, 0x03, 0x02, 0, 0)), Some(crate::kick_plan()));
    assert_eq!(d.frame(&pl(1, 1, 5, 0x03, 0x02, 0, 0)), None);
    // short payload: no reading
    assert_eq!(d.frame(&DCV[..5]), None);
    assert_eq!(d.frames, 2);
}

/// The two recorded V-input frames. `30 00 00 00 00 20 00` (start state, no AC/DC bit) measures
/// nothing: no shown value, no state, no press; `31 00 12 0c 01 20 00` (DCV, open leads) measures.
#[test]
fn start_state_frame_is_not_measuring() {
    let zero = [0x30, 0, 0, 0, 0, 0x20, 0];
    let dcv = [0x31, 0x00, 0x12, 0x0c, 0x01, 0x20, 0x00];
    let mut d = running();
    assert_eq!(d.frame(&zero), None);
    assert!(!d.last.unwrap().measuring());
    assert_eq!((d.shown(), d.state(), d.meter(), d.frames), (None, None, Meter::Streaming, 1));
    assert_eq!(d.frame(&dcv), None);
    let r = d.shown().unwrap();
    assert!(r.measuring());
    assert_eq!(
        (r.func, r.count, r.exp, d.meter()),
        (Some(Func::Dcv), 0x12, 4, Meter::Measuring(r))
    );
    // back to the start state: the value goes, no function is carried over
    let _ = d.frame(&zero);
    assert_eq!((d.shown(), d.state(), d.meter()), (None, None, Meter::Streaming));
    // no automatic RANGE press on a non-measuring mV frame (range 0)
    assert_eq!(d.frame(&[0x10, 0, 0, 0, 0, 0x20, 0]), None);
    // held: the held reading stays on show
    let _ = d.frame(&dcv);
    d.set_hold(true);
    let _ = d.frame(&zero);
    assert_eq!((d.shown(), d.meter()), (Some(r), Meter::Measuring(r)));
    d.set_hold(false);
    assert_eq!((d.shown(), d.meter()), (None, Meter::Streaming));
}

/// `enter` resets the session starts the link and returns the mode plan; no frame in time
/// fails the start until a late one.
#[test]
fn enter_resets_and_starts() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.set_hold(true);
    d.set_note(Note::Logging);
    d.range_goal = Some(RangeGoal { index: 1, presses: 3, wait: 0 });
    assert_eq!(d.enter(), crate::mode_plan());
    let mut fresh = Session::new();
    fresh.link = Link::Starting;
    assert_eq!(d, fresh);
    d.chip_silent();
    assert_eq!((d.link, d.note, d.meter()), (Link::Failed, Some(Note::ChipSilent), Meter::Failed));
    let _ = d.frame(&DCV); // a late frame recovers
    assert_eq!((d.link, d.note), (Link::Running, None));
}

/// The chip stops sending while a value is on show: the user must not read it as live, by any key;
/// the statistics keep what they have and the next frame shows a value again.
#[test]
fn a_silent_chip_shows_no_value_until_its_next_frame() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.stats_toggle();
    let _ = d.frame(&DCV);
    let taken = d.stats.n;
    d.chip_silent();
    assert_eq!((d.meter(), d.shown(), d.note), (Meter::Failed, None, Some(Note::ChipSilent)));
    assert!(d.chip_up(), "keys and queries still work");
    d.set_hold(false); // an F key ends the hold
    d.key_pressed();
    assert_eq!((d.meter(), d.stats.n), (Meter::Failed, taken));
    let _ = d.frame(&DCV);
    assert_eq!((d.link, d.note), (Link::Running, None));
    assert_eq!(d.shown().map(|r| r.count), Some(1234));
}

/// A held reading stays through the silence; its release brings no old value back.
#[test]
fn a_held_reading_stays_while_the_chip_is_silent() {
    let mut d = running();
    let _ = d.frame(&DCV);
    d.set_hold(true);
    d.chip_silent();
    assert_eq!(d.shown().map(|r| r.count), Some(1234));
    assert_eq!((d.meter(), d.note), (Meter::Measuring(d.shown().unwrap()), Some(Note::ChipSilent)));
    d.set_hold(false);
    assert_eq!((d.meter(), d.shown()), (Meter::Failed, None));
}

/// The silence of a chip that was switched off is none.
#[test]
fn a_meter_that_was_left_has_no_silent_chip() {
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = d.leave();
    d.chip_silent();
    assert_eq!((d.link, d.note), (Link::Off, None));
}

/// `leave` stops the link and returns the leave plan; the last reading stays.
#[test]
fn leave_stops_the_link() {
    let mut d = running();
    let _ = d.frame(&DCV);
    assert_eq!(d.leave(), crate::leave_plan());
    assert_eq!(d.link, Link::Off);
    assert_eq!(d.last.unwrap().count, 1234);
}

/// A frame sets Running, counts, updates last / shown (not shown while held) and makes the chip
/// take keys (`chip_up`). The first frame after an entry timeout clears its note.
#[test]
fn frame_keeps_link_counts_and_shows() {
    let mut d = Session::new();
    let _ = d.enter();
    assert_eq!((d.meter(), d.chip_up()), (Meter::Starting, false));
    assert_eq!(d.frame(&DCV), None);
    let shown = d.shown().unwrap();
    assert_eq!(
        (d.link, d.frames, d.meter(), d.chip_up()),
        (Link::Running, 1, Meter::Measuring(shown), true)
    );
    assert_eq!(shown.count, 1234);
    d.set_hold(true);
    let _ = d.frame(&pl(3, 2, 999, 0x10, 0x01, 0x20, 0));
    assert_eq!((d.shown().unwrap().count, d.last.unwrap().count, d.frames), (1234, 999, 2));
    d.set_hold(false);
    assert_eq!(d.shown().unwrap().count, 999);
    // an entry without frames in time: note, keys refused; the first frame clears the note
    let _ = d.enter();
    d.chip_silent();
    assert_eq!((d.note, d.chip_up()), (Some(Note::ChipSilent), false));
    let _ = d.frame(&DCV);
    assert_eq!(
        (d.note, d.meter(), d.chip_up()),
        (None, Meter::Measuring(d.shown().unwrap()), true)
    );
    let _ = d.leave();
    assert_eq!((d.meter(), d.chip_up()), (Meter::Off, false));
}

/// `goal_step`: press toward the goal, settle `GOAL_SETTLE_FRAMES` frames, stop when reached, give
/// up after the presses.
#[test]
fn goal_step_presses_settles_reaches_gives_up() {
    let mut d = running();
    let manual: Reading = crate::decode(&pl(3, 2, 1234, 0x10, 0x01, 0, 0)).unwrap();
    assert!(!manual.auto);
    assert_eq!(d.goal_step(&manual), None, "no goal");
    let idx = manual.range_index();
    // reached: the goal ends without a press
    d.range_goal = Some(RangeGoal { index: idx, presses: GOAL_PRESSES, wait: 0 });
    assert_eq!(d.goal_step(&manual), None);
    assert_eq!(d.range_goal, None);
    // another index: one press, then the settle frames
    d.range_goal = Some(RangeGoal { index: idx.wrapping_add(1), presses: 2, wait: 0 });
    assert_eq!(d.goal_step(&manual), crate::range_plan(manual.state()));
    assert!(crate::range_plan(manual.state()).is_some());
    assert_eq!(
        d.range_goal,
        Some(RangeGoal { index: idx.wrapping_add(1), presses: 1, wait: GOAL_SETTLE_FRAMES })
    );
    for _ in 0..GOAL_SETTLE_FRAMES {
        assert_eq!(d.goal_step(&manual), None);
    }
    assert_eq!(d.goal_step(&manual), crate::range_plan(manual.state()));
    for _ in 0..GOAL_SETTLE_FRAMES {
        assert_eq!(d.goal_step(&manual), None);
    }
    // presses used up: given up with a note
    assert_eq!(d.goal_step(&manual), None);
    assert_eq!((d.range_goal, d.note), (None, Some(Note::RangeNotReached)));
    // auto range on the goal index still presses (auto -> manual)
    let auto = crate::decode(&DCV).unwrap();
    d.range_goal = Some(RangeGoal { index: auto.range_index(), presses: 1, wait: 0 });
    assert_eq!(d.goal_step(&auto), crate::range_plan(auto.state()));
}

/// REL comes from the frame flag (b7 bit 6) only; the app keeps no state of its own.
#[test]
fn rel_from_frame_flag_only() {
    let mut d = running();
    d.frame(&DCV);
    assert!(!d.rel_active());
    d.frame(&pl(3, 2, 0, 0x10, 0x01, 0x20, 0x40));
    assert!(d.rel_active());
    d.frame(&DCV);
    assert!(!d.rel_active());
    let _ = d.enter();
    assert!(!d.rel_active());
}

/// `last_measuring` is set by each measuring frame, never by one that measures nothing; it is
/// offered (`last_function`) only while the latest frame is on the same input; `state()` ignores
/// it; `enter` resets, `leave` keeps.
#[test]
fn last_function_follows_measuring_frames_on_the_same_input() {
    let zero_v = [0x30, 0, 0, 0, 0, 0x20, 0];
    let ohm = pl(0xB, 0, 1234, 0x20, 0, 0x30, 0);
    let mut d = running();
    assert_eq!(d.last_function(), None);
    let _ = d.frame(&ohm);
    // the Ohm reading is on show; the latest frame (itself) is on the Ohm input
    assert_eq!(d.last_function().map(|r| r.func), Some(Some(Func::Ohm)));
    // the V-input start frame: another input, nothing offered; the state stays None
    let _ = d.frame(&zero_v);
    assert_eq!((d.last_function(), d.state(), d.shown()), (None, None, None));
    // DC V, then the start frame on the same input: DC V offered, state still None
    let _ = d.frame(&DCV);
    let _ = d.frame(&zero_v);
    assert_eq!(d.last_function().map(|r| r.func), Some(Some(Func::Dcv)));
    assert_eq!(d.state(), None);
    let _ = d.leave();
    assert_eq!(d.last_function().map(|r| r.func), Some(Some(Func::Dcv)), "leave keeps it");
    let _ = d.enter();
    assert_eq!(d.last_function(), None, "enter resets it");
    let mut fresh = Session::new();
    fresh.link = Link::Starting;
    assert_eq!(d, fresh);
}

/// The firmware's redraw key (`ui::dmm_screen::DmmView` equality) holds `last_function()` beside
/// meter / shown / hold / note / state: two sessions equal in all the others but with a different
/// offered function must differ in it, so the page redraws when the name appears.
#[test]
fn last_function_differs_where_everything_else_is_equal() {
    let zero_v = [0x30, 0, 0, 0, 0, 0x20, 0];
    let mut named = running();
    let _ = named.frame(&DCV);
    let _ = named.frame(&zero_v);
    let mut unnamed = running();
    let _ = unnamed.frame(&zero_v);
    assert_eq!(
        (named.link, named.shown(), named.hold, named.note, named.state()),
        (unnamed.link, unnamed.shown(), unnamed.hold, unnamed.note, unnamed.state())
    );
    assert_ne!(named.last_function(), unnamed.last_function());
}

// The chip plan slot and the leave state (fw pass::modes::pass_dmm runs what they decide).

#[test]
fn enter_drops_a_queued_plan_and_a_running_leave() {
    let mut d = running();
    d.queue(crate::auto_plan());
    d.leave_running(true);
    assert_eq!(d.enter(), crate::mode_plan());
    assert_eq!(d.queued(), None);
    assert!(!d.close_due(false), "no leave running after an entry");
    assert_eq!(d.next_plan(false), None);
}

#[test]
fn leave_holds_queued_plans_until_the_leave_plan_is_done() {
    let mut d = running();
    d.queue(crate::auto_plan());
    assert_eq!(d.leave(), crate::leave_plan());
    assert_eq!(d.link, Link::Off);
    assert_eq!(d.queued(), None, "leave drops the queued plan");
    d.leave_running(true);
    // a plan queued while the leave plan runs (e.g. an SCPI set) waits for the close
    d.queue(crate::kick_plan());
    assert!(!d.close_due(true), "leave plan still running");
    assert_eq!(d.next_plan(false), None, "no plan while leaving");
    assert!(d.close_due(false), "leave plan done: close once");
    assert!(!d.close_due(false));
    assert_eq!(d.next_plan(false), Some(crate::kick_plan()));
    // a refused leave plan: nothing to close, plans run
    let mut d = running();
    let _ = d.leave();
    d.leave_running(false);
    assert!(!d.close_due(false));
    d.queue(crate::auto_plan());
    assert_eq!(d.next_plan(false), Some(crate::auto_plan()));
}

#[test]
fn panel_keys_wait_for_an_idle_link_in_their_order() {
    let state = crate::decode(&DCV).unwrap().state();
    let range = crate::range_plan(state).unwrap();
    let mut d = running();
    d.queue(crate::auto_plan());
    d.queue(range);
    assert_eq!(d.next_plan(true), None, "link busy: stays queued");
    let both = d.next_plan(false).unwrap();
    assert_eq!(both.steps(), [crate::auto_plan().steps(), range.steps()].concat());
    assert_eq!(d.next_plan(false), None, "taken once");
    // a new input resets what the keys before it set: only its own steps go out
    let amps = crate::plan_to(state, crate::fkey_target(2, state).unwrap());
    d.queue(range);
    d.queue(amps);
    assert_eq!(d.next_plan(false), Some(amps));
    // more presses than a plan holds: those that wait stay
    for _ in 0..=crate::PLAN_MAX {
        d.queue(range);
    }
    let presses = d.queued().unwrap().steps().iter().filter(|s| **s == range.steps()[0]).count();
    assert_eq!(presses, crate::PLAN_MAX / 2);
}

#[test]
fn frame_kick_is_queued_only_when_no_plan_waits() {
    let low = pl(1, 0, 5, 0x03, 0x02, 0, 0); // mV input at range 0: automatic RANGE press
    let mut d = running();
    d.frame_in(&low);
    assert_eq!(d.queued(), Some(crate::kick_plan()));
    let mut d = running();
    d.queue(crate::auto_plan());
    d.frame_in(&low);
    assert_eq!(d.queued(), Some(crate::auto_plan()), "a key plan is not replaced by the kick");
}

#[test]
fn scpi_link_plan_take() {
    let mut d = running();
    d.queue(crate::auto_plan());
    d.leave_running(true);
    // the SCPI copy starts without a plan
    let mut r = d.remote_copy();
    assert_eq!(r.queued(), None);
    // a message without a plan keeps the queued one; its state comes back
    r.hold = true;
    d.remote_apply(r);
    assert!(d.hold);
    assert_eq!(d.queued(), Some(crate::auto_plan()));
    assert!(d.close_due(false), "the leave state stays the link's");
    // a message plan replaces the queued one
    let mut r = d.remote_copy();
    r.queue(crate::kick_plan());
    d.remote_apply(r);
    assert_eq!(d.queued(), Some(crate::kick_plan()));
    // *RST drops only the message's plan
    let mut r = d.remote_copy();
    r.queue(crate::auto_plan());
    r.drop_sets();
    d.remote_apply(r);
    assert_eq!(d.queued(), Some(crate::kick_plan()));
}

// ----------------------------------------------------------------------------- Min / Max / Average

/// DC V frame with `count` at exp 3 (b4 bit 4); `neg` sets b4 bit 0 (decode: `negative`).
fn dcv(count: u16, neg: bool) -> [u8; 7] {
    let mut p = pl(3, 2, count, 0x10, 0x01, 0x20, 0);
    if neg {
        p[3] |= 0x01; // b4 bit 0 = negative
    }
    p
}

#[test]
fn stats_off_collects_nothing_and_on_tracks_min_max_avg() {
    let mut d = running();
    d.frame(&dcv(1000, false));
    assert_eq!(values(&d.stats), None);
    d.stats.toggle();
    for c in [1000, 3000, 2000] {
        d.frame(&dcv(c, false));
    }
    assert_eq!(
        values(&d.stats),
        Some([sv(1000, 3, Unit::V), sv(3000, 3, Unit::V), sv(2000, 3, Unit::V)])
    );
    assert_eq!(d.stats.n, 3);
}

/// A frame while the link is Off (no entry, or left) changes nothing and queues no press.
#[test]
fn a_frame_while_the_link_is_off_does_nothing() {
    let mut d = Session::new();
    d.stats.toggle();
    assert_eq!(d.frame(&dcv(1000, false)), None);
    assert_eq!((d.link(), d.frames(), d.stats.n, d.shown()), (Link::Off, 0, 0, None));
}

#[test]
fn stats_reset_key_and_quantity_change_restart() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&dcv(1000, false));
    d.frame(&dcv(3000, false));
    d.stats.reset();
    assert!(d.stats.on);
    assert_eq!(values(&d.stats), None);
    d.frame(&dcv(500, false));
    assert_eq!(values(&d.stats), Some([sv(500, 3, Unit::V); 3]));
    // another input (mV, frame code 1, AC: b5 bit 1) restarts the statistics
    d.frame(&pl(1, 2, 700, 0x10, 0x02, 0x20, 0));
    assert_eq!(d.stats.n, 1);
    // REL change restarts too
    d.frame(&pl(1, 2, 700, 0x10, 0x02, 0x20, 0x40));
    assert_eq!(d.stats.n, 1);
}

/// DC V and AC V share the input, the unit and the frame code: the function alone restarts the
/// statistics.
#[test]
fn stats_restart_on_a_function_change_at_the_same_input() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&dcv(1000, false));
    d.frame(&dcv(3000, false));
    d.frame(&pl(3, 2, 500, 0x10, 0x02, 0x20, 0));
    assert_eq!((d.stats.n, values(&d.stats)), (1, Some([sv(500, 3, Unit::V); 3])));
}

#[test]
fn stats_skip_overload_and_nonmeasuring_and_scale_exp() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&dcv(1234, false)); // exp 3
    d.frame(&dcv(0xFFFF, false)); // OL
    d.frame(&pl(3, 2, 9876, 0x00, 0x01, 0x20, 0)); // exp 1: 987.6 V -> key 9876000, same quantity
    assert_eq!(d.stats.n, 2);
    // shown at the latest exp (1 decimal), rounded half away from zero: 1.234 V = 1.2 V
    let [min, max, _] = values(&d.stats).unwrap();
    assert_eq!((min, max), (sv(12, 1, Unit::V), sv(9876, 1, Unit::V)));
    d.frame(&dcv(1234, true));
    assert_eq!(values(&d.stats).unwrap()[0], sv(-1234, 3, Unit::V));
    d.stats.toggle();
    assert!(!d.stats.on);
    assert_eq!(d.stats.n, 0);
}

/// A reload resets the chip's power: `restart_after_reload` returns the start plan again and keeps
/// the function, input and manual range of the last measuring frame for the first measuring frame
/// of the new start (not back to DCV).
#[test]
fn restart_after_reload_keeps_function_input_and_range() {
    let mv = pl(1, 1, 5, 0x03, 0x02, 0, 0); // mV input, manual
    let dcv_manual = pl(3, 2, 1234, 0x10, 0x01, 0, 0); // DC V, manual range 2
    let mut d = running();
    let _ = d.frame(&mv);
    assert_eq!(d.restart_after_reload(), Some(crate::mode_plan()));
    assert_eq!((d.link, d.frames, d.state()), (Link::Starting, 0, None));
    // the chip starts as DCV auto: the first measuring frame asks for the mV input
    let start = [0x31, 0x00, 0x12, 0x0c, 0x01, 0x20, 0x00];
    let p = d.frame(&start).expect("plan to the kept input");
    assert!(p.steps().contains(&crate::Step::Pattern(crate::Pattern::MilliV)), "{:?}", p.steps());
    assert_eq!(d.frame(&mv), None, "settling after the input switch");
    assert_eq!(d.range_goal.map(|g| g.index), Some(0));
    assert_eq!(
        (d.frame(&mv), d.frame(&mv)),
        (None, None),
        "the kept range 0 of the mV input is the one shown"
    );
    assert_eq!(d.range_goal, None);
    // a manual DC V range: no plan to the function (same), the range goal is the kept index
    let mut d = running();
    let _ = d.frame(&dcv_manual);
    let _ = d.restart_after_reload().unwrap();
    assert_eq!(
        d.frame(&start),
        Some(crate::Plan::key(crate::ChipKey::Range)),
        "first RANGE press toward range 2"
    );
    assert_eq!(d.range_goal.map(|g| g.index), Some(2));
    // auto range stays auto: no goal
    let mut d = running();
    let _ = d.frame(&DCV);
    let _ = d.restart_after_reload().unwrap();
    assert_eq!((d.frame(&start), d.range_goal), (None, None));
}

/// While the keys of a `:DMM` set wait or are on the link, a frame of the old mV input at range 0
/// is older than them: no RANGE kick behind the switch (V would come up in a manual range).
#[test]
fn no_range_kick_while_the_keys_of_a_set_wait() {
    let mv0 = pl(1, 0, 5, 0x03, 0x02, 0, 0); // mV input, range 0
    let mut d = running();
    let to = crate::State { func: Func::Dcv, input: crate::Input::V };
    assert!(d.queue_set(crate::auto_plan(), Some(to)));
    assert!(d.next_plan(false).is_some(), "the set is on the link");
    d.frame_in(&mv0);
    assert_eq!(d.queued(), None, "the old input's frame queues no RANGE press");
}

/// After an earlier `:DMM` set the range kick's own plan is no set key: the frames behind it still
/// wait `SWITCH_SETTLE_FRAMES` before a second RANGE press.
#[test]
fn one_range_kick_per_settle_time_after_a_set() {
    let mv0 = pl(1, 0, 5, 0x03, 0x02, 0, 0);
    let mut d = running();
    assert!(d.queue_set(crate::auto_plan(), None));
    d.frame_in(&mv0); // older than the keys of the set
    assert!(d.next_plan(false).is_some());
    assert_eq!(d.next_plan(false), None, "the set is through");
    d.frame_in(&mv0);
    assert_eq!(d.queued(), Some(crate::kick_plan()), "the first kick");
    d.frame_in(&mv0); // a frame while the kick plan waits
    assert!(d.next_plan(false).is_some());
    d.frame_in(&mv0); // a frame while the kick is on the link
    assert_eq!(d.next_plan(false), None, "the kick is through");
    for _ in 0..SWITCH_SETTLE_FRAMES {
        d.frame_in(&mv0);
        assert_eq!(d.queued(), None, "no second kick inside the settle time");
    }
}

/// A chip key (or a `:DMM` set) between the reload and the first measuring frame is the newer wish:
/// the resume of the old function and range must not undo it nor press RANGE on it.
#[test]
fn a_key_after_a_reload_cancels_the_resume() {
    let dcv_manual = pl(3, 2, 1234, 0x10, 0x01, 0, 0); // DC V, manual range 2
    let start = [0x31, 0x00, 0x12, 0x0c, 0x01, 0x20, 0x00];
    let zero = [0x30, 0, 0, 0, 0, 0x20, 0];
    // a DMM key (here AUTO) queued before the first measuring frame
    let mut d = running();
    let _ = d.frame(&dcv_manual);
    let _ = d.restart_after_reload().unwrap();
    assert_eq!(d.frame(&zero), None);
    d.key_pressed();
    d.queue(crate::auto_plan());
    assert_eq!(d.frame(&start), None, "no resume plan or RANGE press after the key");
    assert_eq!(d.range_goal, None);
    // a `:DMM` set with a new function (queue_set) in the same window
    let mut d = running();
    let _ = d.frame(&dcv_manual);
    let _ = d.restart_after_reload().unwrap();
    assert_eq!(d.frame(&zero), None);
    let to = crate::State { func: Func::Dcv, input: crate::Input::MilliV };
    assert!(d.queue_set(crate::auto_plan(), Some(to)));
    d.key_pressed();
    assert_eq!(d.frame(&start), None);
    assert_eq!(d.range_goal, None);
}

/// DMM mode not entered (or left): no start plan; no measuring frame before: the plain entry plan,
/// nothing kept.
#[test]
fn restart_after_reload_needs_the_dmm_open() {
    let mut d = Session::new();
    assert_eq!(d.restart_after_reload(), None);
    let mut d = running();
    let _ = d.leave();
    assert_eq!(d.restart_after_reload(), None);
    let mut d = running();
    assert_eq!(d.restart_after_reload(), Some(crate::mode_plan()));
    assert_eq!(d.frame(&DCV), None);
}

/// Auto range stepping Ohm -> kOhm keeps the minimum (the unit family is the key).
#[test]
fn stats_keep_extremes_across_unit_scale_of_one_quantity() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&pl(0xB, 0, 1500, 0x00, 0x01, 0x20, 0)); // 150.0 Ohm (range 0 = Ohm), exp 1
    d.frame(&pl(0xB, 1, 1000, 0x10, 0x01, 0x20, 0)); // 1.000 kOhm (range 1 = kOhm)
    assert_eq!(d.stats.n, 2, "no restart at the unit step");
    // in the live unit (kOhm) and its 3 decimals: min 150 Ohm = 0.150 kOhm, max 1.000 kOhm
    let [min, max, _] = values(&d.stats).unwrap();
    assert_eq!((min, max), (sv(150, 3, Unit::KOhm), sv(1000, 3, Unit::KOhm)));
    // and back down: the values follow the new live unit (Ohm): 1000.0 Ohm and 120.0 Ohm
    d.frame(&pl(0xB, 0, 1200, 0x00, 0x01, 0x20, 0));
    let [min, max, _] = values(&d.stats).unwrap();
    assert_eq!((min, max), (sv(1200, 1, Unit::Ohm), sv(10000, 1, Unit::Ohm)));
}

/// A reload keeps the Hold and the Min / Max / Average, and a second reload before the first
/// reading keeps the function and range of the first.
#[test]
fn restart_after_reload_keeps_hold_stats_and_survives_a_second_reload() {
    let mv = pl(1, 1, 5, 0x03, 0x02, 0, 0); // mV input, manual
    let mut d = running();
    d.stats.toggle();
    let _ = d.frame(&dcv(1000, false));
    let _ = d.frame(&dcv(3000, false));
    let _ = d.frame(&mv);
    d.set_hold(true);
    let shown = d.shown();
    assert!(shown.is_some());
    let _ = d.restart_after_reload().unwrap();
    assert!(d.hold(), "hold kept");
    assert_eq!(d.shown(), shown, "the held reading stays on show");
    assert!(
        d.stats.on && d.stats.n == 1,
        "statistics kept (the mV frame restarted them): on {} n {}",
        d.stats.on,
        d.stats.n
    );
    // a second reload before the first reading: the target and range are still the first ones
    let _ = d.restart_after_reload().unwrap();
    let start = [0x31, 0x00, 0x12, 0x0c, 0x01, 0x20, 0x00];
    let p = d.frame(&start).expect("plan to the kept input after two reloads");
    assert!(p.steps().contains(&crate::Step::Pattern(crate::Pattern::MilliV)), "{:?}", p.steps());
}

/// The frames that arrive while the automatic RANGE press runs (still range 0) do not queue a
/// second press; the press is retried after `SWITCH_SETTLE_FRAMES` frames, and a frame off range 0
/// clears the wait.
#[test]
fn range_kick_is_not_repeated_while_the_press_settles() {
    let low0 = pl(1, 0, 5, 0x03, 0x02, 0, 0);
    let low1 = pl(1, 1, 5, 0x03, 0x02, 0, 0);
    let mut d = running();
    assert_eq!(d.frame(&low0), Some(crate::kick_plan()));
    for _ in 0..SWITCH_SETTLE_FRAMES {
        assert_eq!(d.frame(&low0), None, "press in flight");
    }
    assert_eq!(d.frame(&low0), Some(crate::kick_plan()), "retry once the settle time is over");
    assert_eq!(d.frame(&low1), None);
    assert_eq!(
        d.frame(&low0),
        Some(crate::kick_plan()),
        "range left and entered again: new press at once"
    );
}

/// Case B: another function whose first frame is an overload restarts the statistics (no old 5.000
/// V value is left to be shown with an Ohm unit); also Continuity and Diode.
#[test]
fn stats_restart_when_the_first_frame_of_another_function_is_ol() {
    let ohm_ol = pl(0xB, 5, 0xFFFF, 0x00, 0x01, 0x20, 0);
    let cont_ol = pl(0xB, 0, 0xFFFF, 0x20, 0, 0x20, 0x08);
    let diode_ol = pl(0xB, 0, 0xFFFF, 0x08, 0, 0x20, 0x02);
    for ol in [ohm_ol, cont_ol, diode_ol] {
        let mut d = running();
        d.stats.toggle();
        d.frame(&dcv(5000, false));
        assert_eq!(values(&d.stats), Some([sv(5000, 3, Unit::V); 3]));
        d.frame(&ol);
        assert_eq!((d.stats.n, values(&d.stats)), (0, None), "{ol:02x?}");
        // the same overload again joins nothing; a reading of that function starts the values
        d.frame(&ol);
        assert_eq!(values(&d.stats), None);
        d.frame(&pl(0xB, 2, 4700, 0x10, 0x01, 0x20, 0));
        assert_eq!(d.stats.n, 1, "{ol:02x?}");
    }
}

/// Case A: an overload frame of the same quantity (the chip ranged up) joins nothing, restarts
/// nothing and leaves the unit and the decimals of the values alone.
#[test]
fn stats_keep_values_unit_and_decimals_over_an_ol_range_up() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&pl(0xB, 2, 4700, 0x10, 0x01, 0x20, 0)); // 4.700 kOhm (range 2 = 20 kOhm)
    d.frame(&pl(0xB, 5, 0xFFFF, 0x00, 0x01, 0x20, 0)); // OL on the 20 MOhm range
    assert_eq!((d.stats.n, values(&d.stats)), (1, Some([sv(4700, 3, Unit::KOhm); 3])));
}

/// An overload frame of a capacitance run (the chip sets no unit bit there) restarts nothing and
/// joins nothing.
#[test]
fn stats_ol_frame_without_a_unit_keeps_the_family() {
    let mut d = running();
    d.stats.toggle();
    d.frame(&pl(0xE, 2, 1000, 0x10, 0x01, 0xA0, 0)); // 1.000 nF (b6 bit 7)
    let before = d.stats;
    d.frame(&pl(0xE, 7, 0xFFFF, 0x00, 0x01, 0x20, 0)); // OL, no unit bit
    assert_eq!((d.stats.n, values(&d.stats)), (1, values(&before)));
    assert_eq!((d.stats.unit(), d.stats.exp()), (before.unit(), before.exp()));
}

/// 1.5 V with peaks beyond the fixed 2 V range must not read "Max 1.500 V".
#[test]
fn stats_tell_that_a_voltage_was_beyond_the_range() {
    let on = || {
        let mut d = running();
        d.stats.toggle();
        d
    };
    let (some, ol, no) = (|c| Stat::Value(sv(c, 4, Unit::V)), Stat::Overload, Stat::Empty);
    let volt = |count, neg| pl(3, 1, count, 0x08 | u8::from(neg), 0x01, 0, 0); // manual 2 V
    let mut d = on();
    d.frame(&volt(15000, false));
    d.frame(&volt(0xFFFF, false));
    d.frame(&volt(14000, false));
    assert_eq!(d.stats.shown(), [some(14000), ol, no]);
    d.frame(&volt(0xFFFF, true));
    assert_eq!(d.stats.shown(), [ol, ol, no]);
    d.stats_reset(); // Down
    assert_eq!(d.stats.shown(), [no; 3]);
    d.frame(&volt(0xFFFF, true));
    d.frame(&volt(14000, false));
    assert_eq!(d.stats.shown(), [ol, some(14000), no]);

    // AC has no sign
    let mut d = on();
    d.frame(&pl(3, 1, 0xFFFF, 0x09, 0x02, 0, 0));
    assert_eq!(d.stats.shown(), [no, ol, no]);

    // a resistance beyond the range: open leads
    let mut d = on();
    d.frame(&pl(0xB, 1, 1500, 0x10, 0x01, 0, 0));
    let before = d.stats.shown();
    d.frame(&pl(0xB, 1, 0xFFFF, 0x10, 0x01, 0, 0));
    assert_eq!(d.stats.shown(), before);

    // the automatic mode leaves the 2 V range for the 20 V range; beyond its last range it is told
    let mut d = on();
    d.frame(&pl(3, 1, 0xFFFF, 0x08, 0x01, 0x20, 0));
    d.frame(&pl(3, 2, 5000, 0x10, 0x01, 0x20, 0));
    assert_eq!(values(&d.stats), Some([sv(5000, 3, Unit::V); 3]));
    d.frame(&pl(3, 4, 0xFFFF, 0x40, 0x01, 0x20, 0));
    assert_eq!(d.stats.shown()[1], ol);

    // the mV input at range 0 gets its automatic RANGE press; in its one range the mark counts
    let mut d = on();
    d.frame(&pl(1, 0, 0xFFFF, 0x02, 0x01, 0, 0));
    assert_eq!(d.stats.shown(), [no; 3]);
    d.frame(&pl(1, 1, 0xFFFF, 0x02, 0x01, 0x20, 0));
    assert_eq!(d.stats.shown(), [no, ol, no]);
}

/// `Session` is Copy and the SCPI message copies it: the unit and the decimals of the values fit
/// the padding of `Stats` (37 of 40 bytes): no RAM added.
#[test]
fn stats_keep_their_size() {
    assert_eq!(size_of::<Stats>(), 40);
}

/// -1.2345 A, then 1.000 uA of the same function and input (the unit of the reading is set by hand:
/// the chip's input fixes it, so the frames alone never mix them): the minimum is not cut.
#[test]
fn stats_negative_a_against_ua_is_not_cut() {
    let mut d = running();
    d.stats.toggle();
    let mut big = crate::decode(&pl(9, 2, 12345, 0x09, 0x01, 0x20, 0)).unwrap();
    big.unit = Unit::A;
    d.stats.add(&big);
    d.stats.add(&crate::decode(&pl(9, 2, 1000, 0x10, 0x01, 0x20, 0)).unwrap());
    assert_eq!(d.stats.unit(), Unit::MicroA);
    // 3 decimals in the larger unit: -1.2345 A -> -1.235 A (half away from zero)
    let [min, max, avg] = values(&d.stats).unwrap();
    assert_eq!((min, max), (sv(-1235, 3, Unit::A), sv(1000, 3, Unit::MicroA)));
    assert_eq!(avg, sv(-61725, 2, Unit::MilliA)); // -617.25 mA: under 1000 mA, 2 decimals
}

/// The shown value of a signed `count` with `exp` decimals in `unit`.
/// The three values of `s`; None when one of them has no value.
fn values(s: &Stats) -> Option<[StatValue; 3]> {
    let v = s.shown().map(|v| if let Stat::Value(v) = v { Some(v) } else { None });
    Some([v[0]?, v[1]?, v[2]?])
}

fn sv(count: i32, exp: u8, unit: Unit) -> StatValue {
    StatValue { count: count.unsigned_abs(), negative: count < 0, exp, unit }
}

/// Every pairing of a latest unit and an earlier value of its family: the shown count never exceeds
/// `MAX_COUNT` and keeps its value to the shown decimals; the text is short for the buffer and for
/// the screen column (see ui `stats_texts_fit_their_column`).
#[test]
fn stats_shown_count_fits_and_keeps_the_value() {
    for latest in ALL_UNITS {
        for earlier in ALL_UNITS {
            let fam = |u| crate::stats::key_of(&sv(1, 4, u)).0;
            if fam(latest) != fam(earlier) {
                continue;
            }
            for exp in 1..=4u8 {
                for exp_e in 1..=4u8 {
                    let mut st = Stats::new();
                    st.toggle();
                    let mut keys = [0i64; 2];
                    for (i, (unit, e, neg)) in
                        [(earlier, exp_e, true), (latest, exp, false)].into_iter().enumerate()
                    {
                        let mut r = crate::decode(&pl(9, 2, 65000, 0x00, 0x01, 0x20, 0)).unwrap();
                        (r.unit, r.exp, r.negative) = (unit, e, neg);
                        if r.overload() {
                            r.count = 11; // A: the full scale is 10 A
                        }
                        st.add(&r);
                        keys[i] = crate::stats::key_of(&sv(
                            i32::from(r.count) * if neg { -1 } else { 1 },
                            e,
                            unit,
                        ))
                        .1;
                    }
                    let [min, max, _] = values(&st).unwrap();
                    // the shown value is the stored one to the half of its last decimal
                    for (v, k) in [(min, keys[0]), (max, keys[1])] {
                        let step = 10i64.pow(u32::from(4 - v.exp))
                            * crate::stats::key_of(&sv(1, 4, v.unit)).1;
                        assert!((crate::stats::key_of(&v).1 - k).abs() * 2 <= step, "{v:?} {k}");
                    }
                    for v in values(&st).unwrap() {
                        assert!(v.count <= crate::stats::MAX_COUNT, "{latest:?} {earlier:?} {v:?}");
                        let t = crate::text::stat_text("Min ", &Stat::Value(v));
                        assert!(t.as_str().len() <= 4 + 1 + 6 + 1 + 3, "{}", t.as_str());
                    }
                }
            }
        }
    }
}

/// Literal values over each step of a unit family (the pairing test uses the same `key_of` on both
/// sides): 25.00 of the smaller unit and 1.000 of the next show as 0.025 and 1.000 of it.
#[test]
fn stats_shown_across_each_family_step_in_literal_values() {
    let steps = [
        (Unit::Ohm, Unit::KOhm),
        (Unit::KOhm, Unit::MOhm),
        (Unit::MicroA, Unit::MilliA),
        (Unit::MilliA, Unit::A),
        (Unit::PicoF, Unit::NanoF),
        (Unit::NanoF, Unit::MicroF),
        (Unit::MicroF, Unit::MilliF),
        (Unit::MicroV, Unit::MilliV),
        (Unit::MilliV, Unit::V),
    ];
    for (small, big) in steps {
        let mut st = Stats::new();
        st.toggle();
        for (unit, count, exp) in [(small, 2500, 2), (big, 1000, 3)] {
            let mut r = crate::decode(&pl(9, 2, 65000, 0x00, 0x01, 0x20, 0)).unwrap();
            (r.unit, r.exp, r.count, r.negative) = (unit, exp, count, false);
            st.add(&r);
        }
        let [min, max, _] = values(&st).unwrap();
        assert_eq!((min, max), (sv(25, 3, big), sv(1000, 3, big)), "{small:?} -> {big:?}");
    }
}

/// The key of 1.0000 of each unit is its size against the smallest unit of its family (1000 per
/// step: kOhm 10^3 Ohm, nF 10^3 pF, mF 10^9 pF), and a unit of another family never shares a key.
#[test]
fn stats_key_of_each_unit_is_its_size_in_the_smallest_unit_of_its_family() {
    let families = [
        [(Unit::Ohm, 1), (Unit::KOhm, 1_000), (Unit::MOhm, 1_000_000)].as_slice(),
        &[(Unit::MicroA, 1), (Unit::MilliA, 1_000), (Unit::A, 1_000_000)],
        &[
            (Unit::PicoF, 1),
            (Unit::NanoF, 1_000),
            (Unit::MicroF, 1_000_000),
            (Unit::MilliF, 1_000_000_000),
        ],
        &[(Unit::MicroV, 1), (Unit::MilliV, 1_000), (Unit::V, 1_000_000)],
    ];
    let mut seen = std::vec::Vec::new();
    for family in families {
        let id = crate::stats::key_of(&sv(1, 4, family[0].0)).0;
        assert!(!seen.contains(&id), "{family:?}");
        seen.push(id);
        for &(unit, key) in family {
            assert_eq!(crate::stats::key_of(&sv(1, 4, unit)), (id, key), "{unit:?}");
        }
    }
}

const ALL_UNITS: [Unit; 13] = [
    Unit::Ohm,
    Unit::KOhm,
    Unit::MOhm,
    Unit::MicroA,
    Unit::MilliA,
    Unit::A,
    Unit::PicoF,
    Unit::NanoF,
    Unit::MicroF,
    Unit::MilliF,
    Unit::MicroV,
    Unit::MilliV,
    Unit::V,
];

/// A reload between a `:DMM` function + range set and the first frame of the new function: the
/// resume asks for the new function with the new range index, not for the old one with it.
#[test]
fn restart_after_reload_resumes_the_function_a_set_asked_for() {
    use crate::{Input, State};
    let ohm = State { func: Func::Ohm, input: Input::Res };
    let mut d = running();
    d.frame(&dcv(1234, false));
    assert!(d.queue_set(crate::mode_plan(), Some(ohm)));
    d.set_range_goal(Some(RangeGoal { index: 3, presses: 2, wait: 0 }));
    let _ = d.restart_after_reload().unwrap();
    let want = Resume { target: Target { func: Func::Ohm, low: false }, range: Some(3) };
    assert_eq!(d.resume, Some(want));
    // no set: the function and the manual range of the last measuring frame
    let mut d = running();
    d.frame(&pl(3, 2, 1234, 0x10, 0x01, 0, 0));
    let _ = d.restart_after_reload().unwrap();
    assert_eq!(d.resume.map(|r| (r.target.func, r.range)), Some((Func::Dcv, Some(2))));
}

const OHM: crate::State = crate::State { func: Func::Ohm, input: crate::Input::Res };
const DC_V: crate::State = crate::State { func: Func::Dcv, input: crate::Input::V };

/// An Ohm frame in auto range.
fn ohm() -> [u8; 7] {
    pl(0xB, 1, 1500, 0x10, 0x01, 0x20, 0)
}

/// A set to `to` whose keys are sent.
fn set_sent(d: &mut Session, to: crate::State) {
    assert!(d.queue_set(crate::mode_plan(), Some(to)));
    assert!(d.next_plan(false).is_some(), "the switch keys run");
    assert!(d.next_plan(false).is_none(), "the link is idle again: the keys are sent");
}

/// The value read after a set is of the new function: the old one is held back however many frames
/// the chip needs, and so is the first frame of the new one, which may hold no measured value.
#[test]
fn a_function_set_is_settled_by_the_second_frame_that_shows_it() {
    let mut d = running();
    d.frame_in(&dcv(1234, false));
    set_sent(&mut d, OHM);
    for _ in 0..SWITCH_SETTLE_FRAMES + 3 {
        d.frame_in(&dcv(1234, false));
        assert!(d.reading_outdated(), "still DC V");
    }
    d.frame_in(&ohm());
    assert!(d.reading_outdated() && d.sets_settling());
    d.frame_in(&ohm());
    assert!(!d.reading_outdated() && !d.sets_settling());
}

/// A switch the chip refused stops counting after `SET_END_FRAMES`; no RANGE press of a range goal
/// goes out on the old function meanwhile.
#[test]
fn a_function_the_chip_never_shows_ends_after_its_frames() {
    let mut d = running();
    d.frame_in(&dcv(1234, false));
    set_sent(&mut d, OHM);
    d.set_range_goal(Some(RangeGoal { index: 3, presses: GOAL_PRESSES, wait: 0 }));
    for _ in 1..SET_END_FRAMES {
        d.frame_in(&dcv(1234, false));
        assert_eq!((d.switching_to(), d.queued()), (Some(OHM), None));
    }
    d.frame_in(&dcv(1234, false));
    assert_eq!(d.switching_to(), None);
}

/// Ohm and back to DC V before a frame showed Ohm: the DC V frames from before the keys are not the
/// answer, the chip may show Ohm after them. It settles without Ohm shown, long before the end.
#[test]
fn a_set_back_to_the_shown_function_waits_for_the_lag_of_the_chip() {
    let mut d = running();
    d.frame_in(&dcv(1234, false));
    set_sent(&mut d, OHM);
    set_sent(&mut d, DC_V);
    for _ in 0..=SET_LAG_FRAMES {
        d.frame_in(&dcv(1234, false));
        assert!(d.reading_outdated());
    }
    d.frame_in(&dcv(1234, false));
    assert!(!d.reading_outdated());
}

/// A key on the panel behind the sent keys of a set: the old function is not the answer of the set,
/// and a key that leads elsewhere holds the answer back for the lag of the chip only. Keys that
/// never left the queue hold nothing back.
#[test]
fn a_panel_key_behind_a_sent_set_keeps_the_old_function_back_for_the_lag() {
    let mut d = running();
    d.frame_in(&dcv(1234, false));
    set_sent(&mut d, OHM);
    d.queue(crate::auto_plan());
    for _ in 1..SET_LAG_FRAMES {
        d.frame_in(&dcv(1234, false));
        assert!(d.reading_outdated());
    }
    d.frame_in(&dcv(1234, false));
    assert!(!d.reading_outdated());

    let mut d = running();
    d.frame_in(&dcv(1234, false));
    assert!(d.queue_set(crate::mode_plan(), Some(OHM)));
    d.queue(crate::auto_plan());
    assert!(!d.reading_outdated(), "the key replaced the set");
}
