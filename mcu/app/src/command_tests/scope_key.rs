//! `App::key_after_menu` branch by branch: what one scope-mode key changes and what it reports, for
//! the events the menu hands over (`Event::Do`, an FFT item) and for the keys it ignores in each
//! focus.
use super::*;
use crate::acquisition::{StartNote, StartRefused};
use crate::command::{AfterMenu, KeyDid};
use crate::keyrep::Press;
use fpgamap::regs::addr::SEQUENCE;
use scope_core::channel::ChannelId;
use scope_core::fft::Source;
use scope_core::focus::Focus;
use ui::cursor::Cursors;
use ui::menu::{Act, KeyResult, Setting};
use ui::note::Message;

const REDRAW: AfterMenu = AfterMenu { redraw: true, did: KeyDid::Nothing };
const NOTHING: AfterMenu = AfterMenu { redraw: false, did: KeyDid::Nothing };

/// The second stage alone: `key` with the menu's `event`, `repeat` steps into a hold.
fn after(u: &mut Unit, key: Key, repeat: u16, event: impl Into<KeyResult>) -> AfterMenu {
    let press = Press { key, repeat };
    let (e, m, c, n) = (&mut u.engine, &mut u.menu, &mut u.cursors, &mut u.note);
    u.app.key_after_menu(e, m, c, n, press, event.into(), 1000)
}

/// A booted unit in `focus`.
fn focused(focus: Focus) -> Unit {
    let mut u = Unit::boot();
    u.menu.set_focus(focus);
    u
}

/// The acquisition starts since the boot.
fn starts(u: &Unit) -> usize {
    u.engine.bus.writes_to(SEQUENCE)
}

/// The Cursor focus with cursor `kind` (1 = CH1 voltage, 3 = time) and active line `active`.
fn cursor_unit(kind: u8, active: u8) -> Unit {
    let mut u = focused(Focus::Cursor);
    u.app.settings.set(Setting::CursorType, kind);
    u.app.settings.set(Setting::CursorActive, active);
    u
}

#[test]
fn arrows_in_the_cursor_focus_move_the_lines_and_not_the_setup() {
    let mut u = cursor_unit(1, 0);
    let (user, was) = (*u.app.user, u.cursors);
    assert_eq!(after(&mut u, Key::Up, 0, Event::Ignored), REDRAW);
    assert_eq!(u.cursors.rows, [was.rows[0] - 1, was.rows[1]]);
    // a voltage cursor has no Left / Right: nothing moves, also not the horizontal position
    assert_eq!(after(&mut u, Key::Left, 0, Event::Ignored), NOTHING);
    assert_eq!((*u.app.user, u.cursors.cols), (user, was.cols));
    assert_eq!(starts(&u), 0);
}

#[test]
fn a_key_the_menu_took_does_not_move_the_lines() {
    let mut u = cursor_unit(1, 0);
    let was = u.cursors;
    assert_eq!(after(&mut u, Key::Up, 0, Event::Redraw), REDRAW);
    assert_eq!(u.cursors, was);
}

#[test]
fn chords_in_the_cursor_focus_centre_the_active_line_or_the_trigger_time() {
    let mut u = cursor_unit(3, 1);
    let was = u.cursors;
    let centre = (was.cols[0] + was.cols[1]) / 2;
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), REDRAW);
    assert_eq!(u.cursors, Cursors { cols: [was.cols[0], centre], ..was });
    assert_eq!(starts(&u), 0);
    // Left+Right keeps its scope meaning: the horizontal position to 0, a restart
    u.app.user.h_pos_ps = 5_000_000;
    assert_eq!(after(&mut u, Key::LeftRight, 0, Event::Ignored), REDRAW);
    assert_eq!(u.app.user.h_pos_ps, 0);
    assert!(starts(&u) > 0);
}

#[test]
fn arrows_and_chords_in_the_channel_focus_move_the_position() {
    let mut u = focused(Focus::Channel(scope_core::channel::ChannelId::Ch1));
    let was = u.app.user.ch[0].pos;
    assert_eq!(after(&mut u, Key::Up, 0, Event::Ignored), REDRAW);
    assert!(u.app.user.ch[0].pos > was);
    assert_eq!(u.app.acq_setup, Some(*u.app.user), "restarted with the change");
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), REDRAW);
    assert_eq!(u.app.user.ch[0].pos, 0);
    // already centred: nothing changes, nothing restarts
    u.engine.bus.clear_log();
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), NOTHING);
    assert_eq!(starts(&u), 0);
}

#[test]
fn a_held_arrow_moves_further_than_a_press() {
    let moved = |repeat| {
        let mut u = focused(Focus::Channel(scope_core::channel::ChannelId::Ch1));
        let was = u.app.user.ch[0].pos;
        let _ = after(&mut u, Key::Down, repeat, Event::Ignored);
        was - u.app.user.ch[0].pos
    };
    assert!(moved(0) > 0);
    assert!(moved(200) > moved(0));
}

#[test]
fn the_trigger_chord_without_a_record_waits_and_changes_nothing() {
    let mut u = focused(Focus::Trigger);
    let user = *u.app.user;
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), NOTHING);
    assert!(u.app.centre().pending());
    assert_eq!((*u.app.user, starts(&u)), (user, 0));
}

#[test]
fn keys_in_the_fft_focus_change_the_view_and_not_the_acquisition() {
    let mut u = focused(Focus::Fft);
    let view = Fft { on: true, ..Default::default() };
    u.engine.set_fft_view(&view);
    let user = *u.app.user;
    assert_eq!(after(&mut u, Key::Up, 0, Event::Ignored), REDRAW);
    assert_ne!(u.engine.view, Some(view));
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), REDRAW);
    assert_eq!(u.engine.view, Some(view), "the reference level back to its default");
    assert_eq!(after(&mut u, Key::UpDown, 0, Event::Ignored), NOTHING);
    assert_eq!(after(&mut u, Key::LeftRight, 0, Event::Ignored), NOTHING, "start is 0 already");
    assert_eq!((*u.app.user, starts(&u)), (user, 0));
}

#[test]
fn fft_items_step_forward_and_back_and_the_menu_choices_follow() {
    let mut u = Unit::boot();
    assert_eq!(after(&mut u, Key::F1, 0, Event::Fft(MenuItem::OnOff)), REDRAW);
    let on = u.engine.view.unwrap();
    assert!(on.on);
    assert!(starts(&u) > 0, "the record depth follows the FFT size");
    let _ = after(&mut u, Key::F2, 0, Event::Fft(MenuItem::Window));
    assert_ne!(u.engine.view.unwrap().window, on.window);
    let _ = after(&mut u, Key::Up, 0, Event::FftBack(MenuItem::Window));
    assert_eq!(u.engine.view, Some(on));
}

#[test]
fn math_off_takes_the_math_source_of_the_fft_with_it() {
    let mut u = Unit::boot();
    u.engine.set_fft_view(&Fft { on: true, source: Source::Math, ..Default::default() });
    assert_eq!(after(&mut u, Key::F1, 0, Event::Reapply), REDRAW);
    assert_eq!(u.engine.view.unwrap().source, Source::Ch1);
}

#[test]
fn hor_centre_item_restarts_only_when_the_position_changes() {
    let mut u = Unit::boot();
    assert_eq!(after(&mut u, Key::F1, 0, Event::Do(Act::HorCenter)), REDRAW);
    assert_eq!(starts(&u), 0);
    u.app.user.h_pos_ps = -7_000_000;
    assert_eq!(after(&mut u, Key::F1, 0, Event::Do(Act::HorCenter)), REDRAW);
    assert_eq!(u.app.user.h_pos_ps, 0);
    assert_eq!(u.app.acq_setup, Some(*u.app.user));
    assert!(starts(&u) > 0);
}

#[test]
fn trigger_centre_item_uses_the_last_record() {
    let mut u = held_with_record(-20, 80);
    let shown_pos = u.app.acq_setup().unwrap().ch[0].pos;
    assert_eq!(after(&mut u, Key::F1, 0, Event::Do(Act::TriggerCenter)), REDRAW);
    assert_eq!(u.app.user.trig_level_px, 30 - shown_pos);
}

#[test]
fn force_item_forces_once_and_restarts_nothing() {
    let mut u = Unit::boot();
    let mut direct = RegFile::default();
    fpgamap::start::force(&mut direct);
    assert_eq!(after(&mut u, Key::F1, 0, Event::Do(Act::Force)), REDRAW);
    assert_eq!(u.engine.bus.writes(), direct.writes());
}

#[test]
fn segment_next_without_finished_segments_shows_none() {
    let mut u = Unit::boot();
    assert_eq!(after(&mut u, Key::F2, 0, Event::Do(Act::SegmentNext)), REDRAW);
    assert!(u.engine.picked.is_empty());
}

#[test]
fn auto_and_run_stop_act_only_when_the_menu_ignored_them() {
    let mut u = Unit::boot();
    assert_eq!(after(&mut u, Key::Auto, 0, Event::Redraw), REDRAW);
    assert!(u.app.autoset().is_none());
    assert_eq!(after(&mut u, Key::RunStop, 0, Event::Redraw), REDRAW);
    assert!(!u.engine.stopped);
    assert_eq!(
        after(&mut u, Key::Auto, 0, Event::Ignored),
        AfterMenu { redraw: true, did: KeyDid::Autoset }
    );
    assert_eq!(u.app.autoset().unwrap().due_ms, {
        let mut other = Unit::boot();
        let _ = other.app.apply(Command::Autoset { ms: 1000 }, &mut other.engine);
        other.app.autoset().unwrap().due_ms
    });
    // RUN/STOP ends the autoset (user Setup back) and stops in the same key
    assert_eq!(
        after(&mut u, Key::RunStop, 0, Event::Ignored),
        AfterMenu { redraw: true, did: KeyDid::RunStop }
    );
    assert!(u.app.autoset().is_none() && u.engine.stopped);
    assert_eq!(u.app.acq_setup, Some(*u.app.user));
}

#[test]
fn a_key_that_changes_the_setup_ends_an_autoset_with_one_start() {
    let one_start = {
        let mut u = focused(Focus::Channel(scope_core::channel::ChannelId::Ch1));
        let _ = after(&mut u, Key::Up, 0, Event::Ignored);
        starts(&u)
    };
    let mut u = with_autoset();
    u.menu.set_focus(Focus::Channel(scope_core::channel::ChannelId::Ch1));
    assert_eq!(after(&mut u, Key::Up, 0, Event::Ignored), REDRAW);
    assert!(u.app.autoset().is_none());
    assert_eq!(starts(&u), one_start);
    // a key that changes nothing ends it too: back to the user Setup (here not the one autoset
    // starts with), a redraw
    let mut u = Unit::boot();
    u.app.user.h_pos_ps = 5_000_000;
    let _ = after(&mut u, Key::Auto, 0, Event::Ignored);
    assert_ne!(u.app.acq_setup, Some(*u.app.user));
    assert_eq!(after(&mut u, Key::F4, 0, Event::Ignored), REDRAW);
    assert!(u.app.autoset().is_none());
    assert_eq!(u.app.acq_setup, Some(*u.app.user));
}

#[test]
fn a_key_that_only_cancels_a_confirm_panel_redraws_once() {
    let mut u = Unit::boot();
    u.key(Key::System);
    u.key(Key::F3);
    assert!(u.menu.confirm_slot().is_some(), "the confirm prompt is open");
    // a voltage cursor ignores Left: the key changes nothing of its own
    u.app.settings.set(Setting::CursorType, 1);
    u.menu.set_focus(Focus::Cursor);
    let press = |u: &mut Unit| {
        let result = u.app.menu_key(&mut u.menu, Default::default(), Key::Left, 1000);
        let event = result.event;
        assert_eq!(event, Event::Ignored);
        after(u, Key::Left, 0, result)
    };
    assert_eq!(press(&mut u), REDRAW);
    assert_eq!(press(&mut u), NOTHING);
}

/// A change made while the record is held waits for RUN and says so on the note line.
#[test]
fn the_stop_note_is_shown_once_for_the_key_that_deferred_a_change() {
    let mut u = Unit::boot();
    u.key(Key::RunStop);
    let mut expected = ui::note::Note::new();
    assert!(u.note == expected);
    u.app.user.trig_level_px += 1;
    u.menu.set_focus(Focus::Trigger);
    let _ = after(&mut u, Key::Up, 0, Event::Ignored);
    assert_eq!(u.app.take_start_note(), None, "taken by the key");
    expected.show(1000, Message::AppliesAtRun);
    assert!(u.note == expected);
    // a note left by another path does not show at the next key
    let mut u = Unit::boot();
    u.app.start_note = Some(StartNote::AppliesAtRun);
    let _ = after(&mut u, Key::F4, 0, Event::Ignored);
    assert!(u.note == ui::note::Note::new());
}

/// A unit whose last start is refused: the calibration record does not parse.
fn refused_unit() -> Unit {
    let mut u = Unit::boot();
    u.engine.master = false;
    u.app.restart_user(&mut u.engine);
    assert_eq!(u.app.start_note, Some(StartNote::Refused(StartRefused::Calibration)));
    u.app.start_note = None;
    u
}

/// RUN/STOP, AUTO, an arrow and a recall after a refused start try it again: the note names the
/// reason while it is refused, and the acquisition runs once the reason is gone.
#[test]
fn after_a_refused_start_the_next_key_starts_or_names_the_reason() {
    let mut reason = ui::note::Note::new();
    reason.show(1000, Message::CalibrationBad);
    for (key, did) in
        [(Key::RunStop, KeyDid::RunStop), (Key::Auto, KeyDid::Autoset), (Key::Up, KeyDid::Nothing)]
    {
        let mut u = refused_unit();
        u.menu.set_focus(Focus::Trigger);
        assert_eq!(after(&mut u, key, 0, Event::Ignored).did, KeyDid::Nothing, "{key:?}");
        assert!(u.note == reason, "{key:?}: the note names the reason");
        assert!(u.app.acq_setup.is_none() && u.app.autoset.is_none(), "{key:?}");
        u.engine.master = true;
        assert_eq!(after(&mut u, key, 0, Event::Ignored).did, did, "{key:?}");
        assert!(u.app.acq_setup.is_some(), "{key:?}: it runs");
        assert_eq!(u.app.autoset.is_some(), key == Key::Auto);
    }
    // a recalled setting: the reply follows the start
    let mut u = refused_unit();
    let s = *u.app.user();
    let refused = Err(scpi::Error::HARDWARE_MISSING);
    assert_eq!(u.app.apply(Command::Recall(s), &mut u.engine), refused);
    assert_eq!(u.app.take_start_note(), Some(Message::CalibrationBad));
    assert_eq!(u.app.apply(Command::RunStop { stop: false }, &mut u.engine), refused);
    u.engine.master = true;
    assert_eq!(u.app.apply(Command::RunStop { stop: false }, &mut u.engine), Ok(true));
    assert!(!u.engine.stopped);
}

/// The note line with `message` as shown at `ms`.
fn note_of(message: Message<'static>, ms: u32) -> ui::note::Note {
    let mut n = ui::note::Note::new();
    n.show(ms, message);
    n
}

/// A running autoset whose settle time and measure updates are over; its due ms.
fn autoset_due(u: &mut Unit) -> u32 {
    let _ = u.app.apply(Command::Autoset { ms: 1000 }, &mut u.engine);
    for _ in 0..crate::autoset::AUTOSET_UPDATES {
        u.app.autoset_measured();
    }
    u.app.autoset().unwrap().due_ms
}

/// The start of the last autoset pass is refused: the user Setup and the settings stay, the note
/// names the reason; the same when the pass measured nothing.
#[test]
fn a_start_refused_in_an_autoset_pass_keeps_the_user_setup_and_names_the_reason() {
    for measured in [true, false] {
        let mut u = Unit::boot();
        u.app.user.trig_level_px = 25;
        let mut due = autoset_due(&mut u);
        let (user, values) = (*u.app.user, u.app.settings.values());
        if measured {
            // passes until the run would end: the last start is the refused one
            u.app.meas_last = record_of(-60, 60);
            for _ in 0..10 {
                let shown = u.app.acq_setup.unwrap();
                let m = ChannelId::each(|c| {
                    u.app.meas_last[c.index()]
                        .filter(|_| shown.ch[c.index()].on)
                        .map(|r| scope_core::autoset::ch_meas(&r, &shown, c))
                });
                let mut model = u.app.autoset().unwrap().model;
                if matches!(model.step(&shown, m), scope_core::autoset::Step::Done(_)) {
                    break;
                }
                assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due));
                u.app.meas_last = record_of(-60, 60);
                for _ in 0..crate::autoset::AUTOSET_UPDATES {
                    u.app.autoset_measured();
                }
                due = u.app.autoset().unwrap().due_ms;
            }
        }
        u.engine.master = false;
        assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due));
        assert!(u.app.autoset().is_none() && u.app.acq_setup.is_none());
        assert_eq!((*u.app.user, u.app.settings.values()), (user, values), "{measured}");
        assert!(u.note == note_of(Message::CalibrationBad, due), "{measured}: the reason");
    }
}

/// CH2 flat off GND beside a counted signal on CH1: each pass is due after the model's `pass_ms`,
/// one of them later than its records alone ask for.
#[test]
fn an_autoset_pass_is_due_after_the_time_the_model_asks_for() {
    let mut u = Unit::boot();
    u.app.user.ch[1].on = true;
    let mut due = autoset_due(&mut u);
    let mut longer = 0;
    while let Some(run) = u.app.autoset() {
        let mut model = run.model;
        let shown = u.app.acq_setup.unwrap();
        let [mut fast, _] = record_of(-60, 60);
        let [mut flat, _] = record_of(60, 60);
        // 1 MHz in the counter's window of 2^23 clocks
        fast.as_mut().unwrap().stats =
            scope_core::measure::StatsRaw { events: 67_109, ticks: 1 << 23, extremes: None };
        flat.as_mut().unwrap().levels.sum = 60 * 1000;
        u.app.meas_last = [fast, flat];
        let m = ChannelId::each(|c| {
            u.app.meas_last[c.index()].map(|r| scope_core::autoset::ch_meas(&r, &shown, c))
        });
        let step = model.step(&shown, m);
        for _ in 0..crate::autoset::AUTOSET_UPDATES {
            u.app.autoset_measured();
        }
        assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due));
        if let scope_core::autoset::Step::Again(next) = step {
            let pass_ms = model.pass_ms(&next);
            longer += u32::from(pass_ms > scope_core::autoset::fresh_ms(&next));
            assert_eq!(u.app.autoset().unwrap().due_ms, due + pass_ms);
            due += pass_ms;
        }
    }
    assert_eq!(longer, 1);
}

/// A pass whose counter still shows the events of its range change is not read: its period would be
/// the timebase AUTO ends at.
#[test]
fn an_autoset_pass_waits_for_a_sure_counter() {
    let mut u = Unit::boot();
    let due = autoset_due(&mut u);
    u.app.meas_last = record_of(0, 3);
    u.app.meas_last[0].as_mut().unwrap().stats.ticks = 286_861;
    assert!(!u.app.autoset_step(&mut u.engine, &mut u.note, due));
    assert!(u.app.autoset().is_some());
    u.app.meas_last = record_of(0, 3);
    assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due + 450));
}

/// The record the Trigger Center wait waits for arrives, the start with the new level is refused.
#[test]
fn a_start_refused_in_the_trigger_centre_wait_names_the_reason() {
    let mut u = focused(Focus::Trigger);
    let _ = after(&mut u, Key::UpDown, 0, Event::Ignored);
    assert!(u.app.centre().pending());
    u.app.meas_last = record_of(-20, 80);
    u.engine.master = false;
    assert!(u.app.centre_tick(&mut u.engine, &mut u.note, 1500));
    assert!(!u.app.centre().pending() && u.app.acq_setup.is_none());
    assert!(u.note == note_of(Message::CalibrationBad, 1500));
}

/// Trigger > Center does what the Up+Down chord does, also before the first record after a change.
#[test]
fn trigger_centre_item_waits_for_the_next_record_as_the_chord_does() {
    let mut u = Unit::boot();
    let _ = after(&mut u, Key::F4, 0, Event::Do(Act::TriggerCenter));
    assert!(u.app.centre().pending(), "no record yet: the next one centres");
    assert!(u.note == ui::note::Note::new());
    u.app.meas_last = record_of(-20, 80);
    assert!(u.app.centre_tick(&mut u.engine, &mut u.note, 1500));
    assert_eq!(u.app.user.trig_level_px, 30 - u.app.user.ch[0].pos);
    // the source is off: the note line
    let mut u = Unit::boot();
    u.app.user.ch[0].on = false;
    let _ = after(&mut u, Key::F4, 0, Event::Do(Act::TriggerCenter));
    assert!(!u.app.centre().pending());
    assert!(u.note == note_of(Message::NoSignal, 1000));
}

/// STOP during an autoset holds the record of its pass (a start would leave none), says that the
/// settings wait, and stays STOP on the next setting; RUN takes the user Setup.
#[test]
fn stop_during_an_autoset_holds_the_pass_and_run_takes_the_user_setup() {
    use scope_core::acq::Sweep;
    for remote in [false, true] {
        for h_pos_only in [false, true] {
            let mut u = focused(Focus::Trigger);
            u.app.user.h_pos_ps = 5_000_000;
            if !h_pos_only {
                u.app.user.sweep = Sweep::Normal;
            }
            let _ = after(&mut u, Key::Auto, 0, Event::Ignored);
            let (pass, before) = (u.app.acq_setup, starts(&u));
            assert_ne!(pass, Some(*u.app.user));
            if remote {
                u.scpi(":RUNN STOP");
            } else {
                let did = after(&mut u, Key::RunStop, 0, Event::Ignored);
                assert_eq!(did, AfterMenu { redraw: true, did: KeyDid::RunStop });
            }
            assert!(u.app.autoset().is_none() && u.engine.stopped);
            assert_eq!((u.app.acq_setup, starts(&u)), (pass, before), "the pass is held");
            assert!(u.note == note_of(Message::AppliesAtRun, 1000));
            let _ = after(&mut u, Key::Up, 0, Event::Ignored);
            assert!(u.engine.stopped, "a setting keeps STOP");
            let user = *u.app.user;
            let _ = after(&mut u, Key::RunStop, 0, Event::Ignored);
            assert!(!u.engine.stopped);
            assert_eq!((*u.app.user, u.app.acq_setup), (user, Some(user)));
        }
    }
}

/// Sweep Normal, AUTO, STOP in its first pass, then sweep Auto from the menu: the user Setup then
/// equals the pass except h_pos, but the sweep differs from the one armed at the STOP, so the held
/// record restarts (AUTO/NORMAL/SINGLE is the arm command) and the scope runs.
#[test]
fn a_sweep_chosen_after_stop_in_an_autoset_pass_restarts_the_held_record() {
    use scope_core::acq::Sweep;
    let mut u = focused(Focus::Trigger);
    u.app.settings.set(Setting::TriggerMode, Sweep::Normal as u8);
    let _ = after(&mut u, Key::F4, 0, Event::Set(Setting::TriggerMode, Sweep::Normal as u8));
    assert_eq!(u.app.user.sweep, Sweep::Normal);
    let _ = after(&mut u, Key::Auto, 0, Event::Ignored);
    let pass = u.app.acq_setup.unwrap();
    assert_eq!(pass.sweep, Sweep::Auto, "the autoset pass runs in Auto");
    let _ = after(&mut u, Key::RunStop, 0, Event::Ignored);
    assert!(u.engine.stopped, "STOP holds the pass");
    let before = starts(&u);
    u.app.settings.set(Setting::TriggerMode, Sweep::Auto as u8);
    let _ = after(&mut u, Key::F4, 0, Event::Set(Setting::TriggerMode, Sweep::Auto as u8));
    assert_eq!(u.app.user.sweep, Sweep::Auto);
    assert!(!u.engine.stopped, "the sweep choice arms: the record is not held");
    assert_eq!((starts(&u) > before, u.app.acq_setup), (true, Some(*u.app.user)));
}

/// AUTO on a signal runs and ends with an edge trigger, no holdoff and no qualifier (the user
/// manual says AUTO "ensures a stable display of any waveform"): the passes, the Setup it leaves,
/// the menu values SCPI reads. The time and band of the other types stay for the next pick.
#[test]
fn autoset_runs_and_ends_with_a_plain_edge_trigger() {
    use scope_core::acq::{OtherLevel, TrigKind, TrigQual};
    for kind in [
        TrigKind::Edge,
        TrigKind::Pulse,
        TrigKind::Timeout,
        TrigKind::Runt,
        TrigKind::Slope,
        TrigKind::Window,
        TrigKind::Serial,
    ] {
        let mut u = Unit::boot();
        u.app.settings.set(Setting::TriggerType, kind as u8);
        u.app.settings.set(Setting::TriggerTime, 9);
        u.app.settings.set(Setting::TriggerBand, 2);
        u.app.settings.set(Setting::TriggerHoldoff, 4);
        u.app.settings.set(Setting::TriggerQualifier, 1);
        let choices = crate::controls::menu_choices(&u.app.settings, &u.engine);
        scope_core::user::put_choices(&mut u.app.user, &choices);
        assert_eq!(
            (u.app.user.trig_qual.kind, u.app.user.trig_qual.holdoff, u.app.user.trig_qual.other),
            (kind, 4, OtherLevel::High),
            "{kind:?}"
        );
        let mut due = autoset_due(&mut u);
        for _ in 0..12 {
            assert_eq!(u.app.acq_setup.unwrap().trig_qual, TrigQual::EDGE, "{kind:?} pass");
            u.app.meas_last = record_of(-60, 60);
            for _ in 0..crate::autoset::AUTOSET_UPDATES {
                u.app.autoset_measured();
            }
            assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due));
            let Some(run) = u.app.autoset() else { break };
            due = run.due_ms;
        }
        assert!(u.app.autoset().is_none(), "{kind:?}: the run ended");
        assert_eq!(u.app.user.trig_qual.kind, TrigKind::Edge, "{kind:?}");
        assert_eq!(u.app.user.trig_qual.holdoff, 0, "{kind:?}");
        assert_eq!(u.app.user.trig_qual.other, OtherLevel::Any, "{kind:?}");
        let s = &u.app.settings;
        assert_eq!(
            (
                s.get(Setting::TriggerType),
                s.get(Setting::TriggerHoldoff),
                s.get(Setting::TriggerQualifier)
            ),
            (0, 0, 0),
            "{kind:?}"
        );
        assert_eq!((s.get(Setting::TriggerTime), s.get(Setting::TriggerBand)), (9, 2), "{kind:?}");
    }
}
