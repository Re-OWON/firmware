//! `App::key_after_menu` branch by branch: what one scope-mode key changes and what it reports, for
//! the events the menu hands over (`Event::Do`, an FFT item) and for the keys it ignores in each
//! focus.
use super::*;
use crate::acquisition::{StartNote, StartRefused};
use crate::autoset::Next;
use crate::command::{AfterMenu, KeyDid};
use crate::keyrep::Press;
use fpgamap::regs::addr::SEQUENCE;
use scope_core::autoset::Found;
use scope_core::fft::Source;
use scope_core::focus::Focus;
use scope_core::measure::{Extremes, StatsRaw};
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

/// Cursor Type FFT: Left / Right move the line on the spectrum.
#[test]
fn arrows_move_a_spectrum_line() {
    let mut u = cursor_unit(4, 0);
    let was = u.cursors;
    assert_eq!(after(&mut u, Key::Right, 0, Event::Ignored), REDRAW);
    assert_eq!(u.cursors.cols, [was.cols[0] + 1, was.cols[1]]);
}

/// Down walks the line over the five peaks from the strongest to the weakest, Up back; the user
/// would otherwise read another peak than the next one of the table.
#[test]
fn down_goes_to_the_next_weaker_peak_and_up_to_the_next_stronger() {
    use scope_core::fft::{Mode, Peak, Source};
    use scope_core::fft_peaks::ShownPeaks;
    use ui::cursor::{COL_MAX, COL_MIN};
    // strongest first; every other column is the floor of the spectrum
    let peaks = [(150, 1700), (40, 1600), (240, 1500), (110, 1400), (220, 1300)];
    let mut codes = [100i16; scope_core::fft_mcu::COLUMNS];
    for (c, code) in peaks {
        codes[c] = code;
    }
    let column = |row: usize| COL_MIN + peaks[row].0 as i32;
    let mut u = cursor_unit(4, 0);
    let _ = u.app.start_shown(&mut u.engine, *u.app.user);
    let free = u.cursors.cols;
    let view = Fft { on: true, ..Fft::DEFAULT };
    u.engine.set_fft_view(&view);
    assert_eq!(after(&mut u, Key::Down, 0, Event::Ignored), NOTHING, "no run");
    u.engine.traces[0].update(&codes, Mode::Normal, 0, Peak { bin: 4096, code: -92, fine: 0 });
    let shown = *u.app.user;
    u.engine.peaks = ShownPeaks::of(&u.engine.traces, &view, &shown, [0; 2]);
    u.engine.set_fft_view(&Fft { on: false, ..view });
    assert_eq!(after(&mut u, Key::Down, 0, Event::Ignored), NOTHING, "the view off");
    // the same with the table shown and not shown
    for shown in [false, true] {
        u.engine.set_fft_view(&Fft { peaks: shown, ..view });
        for key in [Key::Up, Key::Down] {
            u.cursors.cols = free;
            assert_eq!(after(&mut u, key, 0, Event::Ignored), REDRAW, "from no peak");
            assert_eq!(u.cursors.cols, [column(0), free[1]]);
        }
        for (key, rows) in [(Key::Down, [1, 2, 3, 4]), (Key::Up, [3, 2, 1, 0])] {
            for row in rows {
                assert_eq!(after(&mut u, key, 1, Event::Ignored), NOTHING, "a held key");
                assert_eq!(after(&mut u, key, 0, Event::Ignored), REDRAW);
                assert_eq!(u.cursors.cols, [column(row), free[1]]);
            }
            assert_eq!(after(&mut u, key, 0, Event::Ignored), NOTHING, "no further row");
        }
    }
    // with a second spectrum three of the peaks have a row on the screen
    let both = Source::Both { next_ch2: false };
    u.engine.traces[1] = u.engine.traces[0].clone();
    let view = Fft { source: both, peaks: true, ..view };
    let mut two = shown;
    two.ch[1].on = true;
    u.engine.peaks = ShownPeaks::of(&u.engine.traces, &view, &two, [0; 2]);
    u.engine.set_fft_view(&view);
    u.cursors.cols = [column(1), free[1]];
    assert_eq!(after(&mut u, Key::Down, 0, Event::Ignored), REDRAW);
    assert_eq!(u.cursors.cols, [column(2), free[1]]);
    assert_eq!(after(&mut u, Key::Down, 0, Event::Ignored), NOTHING, "no row further down");
    // A-B: B moves by the step of A and stops at the range end
    u.app.settings.set(Setting::CursorActive, 2);
    u.cursors.cols = [column(1), COL_MAX - 10];
    assert_eq!(after(&mut u, Key::Down, 0, Event::Ignored), REDRAW);
    assert_eq!(u.cursors.cols, [column(2), COL_MAX]);
}

/// A unit with a cursor line on the spectra of both channels, `ch1` and `ch2` = (column, level) of
/// their peaks over a floor, strongest first.
fn unit_with_peaks(ch1: &[(usize, i16)], ch2: &[(usize, i16)]) -> Unit {
    use scope_core::fft::{Mode, Peak, Source};
    let mut u = cursor_unit(4, 0);
    let mut setup = *u.app.user;
    (setup.ch[0].on, setup.ch[1].on) = (true, !ch2.is_empty());
    let _ = u.app.start_shown(&mut u.engine, setup);
    let source = if ch2.is_empty() { Source::Ch1 } else { Source::Both { next_ch2: false } };
    let view = Fft { on: true, source, ..Fft::DEFAULT };
    u.engine.set_fft_view(&view);
    for (trace, peaks) in u.engine.traces.iter_mut().zip([ch1, ch2]) {
        let mut codes = [100i16; scope_core::fft_mcu::COLUMNS];
        for &(c, code) in peaks {
            codes[c] = code;
        }
        trace.update(&codes, Mode::Normal, 0, Peak { bin: 4096, code: -92, fine: 0 });
    }
    u.engine.peaks = scope_core::fft_peaks::ShownPeaks::of(&u.engine.traces, &view, &setup, [0; 2]);
    u
}

/// The columns of line A over `presses` presses of `key` from column `from`, up to the press that
/// goes no further.
fn walk(u: &mut Unit, from: usize, key: Key, presses: usize) -> Vec<usize> {
    use ui::cursor::COL_MIN;
    u.cursors.cols[0] = COL_MIN + from as i32;
    (0..presses)
        .map_while(|_| {
            let moved = after(u, key, 0, Event::Ignored) == REDRAW;
            moved.then_some((u.cursors.cols[0] - COL_MIN) as usize)
        })
        .collect()
}

/// A peak moves by a column from record to record: the line beside it still reads it, and Down goes
/// back to the strongest peak instead of on to the next weaker one.
#[test]
fn down_goes_on_from_the_peak_the_line_reads_one_column_beside_it() {
    let mut u = unit_with_peaks(&[(150, 1700), (40, 1600), (240, 1500)], &[]);
    for beside in [149, 151] {
        assert_eq!(walk(&mut u, beside, Key::Down, 9), [40, 240]);
    }
    assert_eq!(walk(&mut u, 41, Key::Up, 9), [150]);
}

/// Peaks of the two channels in columns side by side, each channel the stronger one once: on the
/// weaker of the two a line reads the stronger one, and the walk goes in a circle over two peaks or
/// stays where it is.
#[test]
fn down_reaches_the_last_peak_where_those_of_both_channels_meet() {
    let ch1 = [(100, 1700), (200, 1500), (30, 1300)];
    let ch2 = [(201, 1600), (101, 1400), (230, 1200)];
    let mut u = unit_with_peaks(&ch1, &ch2);
    assert_eq!(walk(&mut u, 0, Key::Down, 9), [100, 201, 30, 230]);
    assert_eq!(walk(&mut u, 230, Key::Up, 9), [30, 201, 100]);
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
    assert!(u.app.autoset().is_some());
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
    // a key that changes nothing ends it too: back to the user Setup, a redraw
    let mut u = Unit::boot();
    in_second_look(&mut u);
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

/// A reading of the stats block, 1 kHz on both channels.
fn block(min: i8, max: i8) -> [StatsRaw; 2] {
    let extremes = Some(Extremes { min, max });
    [StatsRaw { events: 66, ticks: 66 * 125_000, extremes }; 2]
}

/// `stats` read and judged at `ms`.
fn look(u: &mut Unit, stats: &[StatsRaw; 2], ms: u32) -> Option<Next> {
    u.app.autoset_stats(stats);
    u.app.autoset_step(&mut u.engine, &mut u.note, stats, &[0; 2], ms).map(|l| l.next)
}

/// AUTO at 1000 ms on a signal taller than the screen: the second look runs with other ranges.
fn in_second_look(u: &mut Unit) {
    let _ = after(u, Key::Auto, 0, Event::Ignored);
    assert_eq!(look(u, &block(-120, 119), 1000), Some(Next::Look));
    assert_ne!(u.app.acq_setup, Some(*u.app.user));
}

/// Fault: AUTO that cannot start leaves the user with a Setup of its own or without a reason.
#[test]
fn a_start_refused_in_an_autoset_pass_keeps_the_user_setup_and_names_the_reason() {
    for stats in [block(-120, 119), block(0, 1)] {
        let mut u = Unit::boot();
        u.app.user.trig_level_px = 25;
        in_second_look(&mut u);
        let (user, values) = (*u.app.user, u.app.settings.values());
        u.engine.master = false;
        assert_eq!(look(&mut u, &stats, 1700), Some(Next::Refused));
        assert!(u.app.autoset().is_none() && u.app.acq_setup.is_none());
        assert_eq!((*u.app.user, u.app.settings.values()), (user, values));
        assert!(u.note == note_of(Message::CalibrationBad, 1700), "the reason");
    }
}

/// Fault: a counter that still has the clocks of the range before gives AUTO a wrong timebase, or
/// one that never settles makes it run for ever.
#[test]
fn an_autoset_look_waits_for_a_sure_counter_for_five_seconds_at_most() {
    let mut u = Unit::boot();
    in_second_look(&mut u);
    let mut unsure = block(-50, 50);
    unsure[0].events = 0;
    assert_eq!(look(&mut u, &unsure, 5999), None);
    assert!(matches!(look(&mut u, &unsure, 6000), Some(Next::End(_))));
}

/// Fault: the second press looks as briefly as the first, takes the last block of a slow signal
/// for its height, or asks for a third press.
#[test]
fn auto_again_after_no_signal_takes_the_envelope_of_two_seconds() {
    let nothing = Some(Next::End(Found::Nothing));
    let no_reading = [StatsRaw::default(); 2]; // an FPGA image without the rows of the extremes
    let mut u = Unit::boot();
    let user = *u.app.user;
    let auto = |u: &mut Unit, ms| u.app.apply(Command::Autoset { ms }, &mut u.engine);
    assert_eq!(auto(&mut u, 1000), Ok(true));
    assert_eq!(look(&mut u, &no_reading, 1100), nothing);
    assert_eq!((*u.app.user, u.app.acq_setup), (user, Some(user)));
    assert!(u.note == note_of(Message::AutoNoSignal, 1100));
    // the second press: a rise from -50 to 50 codes, each block flat
    assert_eq!(auto(&mut u, 11_100), Ok(true));
    for (code, ms) in [(-50, 11_200), (0, 12_000), (50, 13_099)] {
        assert_eq!(look(&mut u, &block(code, code), ms), None);
    }
    let stats = block(50, 50);
    let judged = u.app.autoset_step(&mut u.engine, &mut u.note, &stats, &[0; 2], 13_100).unwrap();
    assert_eq!((judged.wait_ms, judged.seen[0].map(|s| (s.min, s.max))), (2000, Some((-50, 50))));
    // it ends without a signal: no third search is offered
    let mut u = Unit::boot();
    for (key, end, message) in [
        (1000, 1100, Message::AutoNoSignal),
        (2000, 4000, Message::NoSignal),
        (5000, 5100, Message::AutoNoSignal),
        // later than 10 s after the end: a first press
        (15_101, 15_200, Message::AutoNoSignal),
    ] {
        assert_eq!(auto(&mut u, key), Ok(true));
        assert_eq!(look(&mut u, &no_reading, end), nothing, "{key}");
        assert_eq!(u.note.text(), note_of(message, end).text(), "{key}");
    }
}

/// Fault: AUTO again with a signal connected since the first press takes 2 s for each look, or an
/// open input whose noise the counter reads (17 codes at 10 mV/div) ends the long look.
#[test]
fn auto_again_ends_a_long_look_when_a_signal_has_a_frequency() {
    let mut u = Unit::boot();
    for ch in &mut u.app.user.ch {
        ch.range = scope_core::fe::RANGE_MIN;
    }
    let auto = |u: &mut Unit, ms| u.app.apply(Command::Autoset { ms }, &mut u.engine);
    assert_eq!(auto(&mut u, 1000), Ok(true));
    assert_eq!(look(&mut u, &[StatsRaw::default(); 2], 1100), Some(Next::End(Found::Nothing)));
    assert_eq!(auto(&mut u, 2000), Ok(true));
    assert_eq!(look(&mut u, &block(-8, 9), 2100), None, "noise");
    assert_eq!(look(&mut u, &block(-120, 119), 2200), Some(Next::Look));
    // the signal goes away: this is still the end of the second press
    u.note = ui::note::Note::new();
    let rail =
        [StatsRaw { extremes: Some(Extremes { min: 60, max: 61 }), ..Default::default() }; 2];
    let mut ms = 3000;
    while look(&mut u, &rail, ms) == Some(Next::Look) {
        ms += 100;
    }
    assert!(u.app.autoset().is_none() && ms < 7000);
    assert_eq!((u.app.autoset_failed_ms, u.note.text()), (None, None));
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
            in_second_look(&mut u);
            let (pass, before) = (u.app.acq_setup, starts(&u));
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

/// Sweep Normal, AUTO, STOP in its first look, then sweep Auto from the menu: the sweep differs
/// from the one armed at the STOP, so the held record restarts (AUTO/NORMAL/SINGLE is the arm
/// command) and the scope runs.
#[test]
fn a_sweep_chosen_after_stop_in_an_autoset_restarts_the_held_record() {
    use scope_core::acq::Sweep;
    let mut u = focused(Focus::Trigger);
    u.app.settings.set(Setting::TriggerMode, Sweep::Normal as u8);
    let _ = after(&mut u, Key::F4, 0, Event::Set(Setting::TriggerMode, Sweep::Normal as u8));
    assert_eq!(u.app.user.sweep, Sweep::Normal);
    let _ = after(&mut u, Key::Auto, 0, Event::Ignored);
    let _ = after(&mut u, Key::RunStop, 0, Event::Ignored);
    assert!(u.engine.stopped, "STOP holds the pass");
    let before = starts(&u);
    u.app.settings.set(Setting::TriggerMode, Sweep::Auto as u8);
    let _ = after(&mut u, Key::F4, 0, Event::Set(Setting::TriggerMode, Sweep::Auto as u8));
    assert_eq!(u.app.user.sweep, Sweep::Auto);
    assert!(!u.engine.stopped, "the sweep choice arms: the record is not held");
    assert_eq!((starts(&u) > before, u.app.acq_setup), (true, Some(*u.app.user)));
}

/// AUTO on a signal ends with an edge trigger, no holdoff and no qualifier (the user
/// manual says AUTO "ensures a stable display of any waveform"): the Setup it leaves, the menu
/// values SCPI reads. The time and band of the other types stay for the next pick.
#[test]
fn autoset_ends_with_a_plain_edge_trigger() {
    use scope_core::acq::{OtherLevel, TrigKind};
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
        let _ = u.app.apply(Command::Autoset { ms: 1000 }, &mut u.engine);
        let next = (0..5).find_map(|n| {
            look(&mut u, &block(-60, 60), 1000 + n * 700).filter(|next| *next != Next::Look)
        });
        assert_eq!(next, Some(Next::End(Found::Signal)), "{kind:?}");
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

/// Fault: AUTO finds the DC voltage behind an AC channel, but the setting stays AC, so the next
/// start blocks the voltage and the line jumps to GND. The coupling AUTO ends with is the one SCPI
/// reads, the menu shows, the record of the settings keeps and the next start takes; a channel
/// that AUTO did not switch keeps its own.
#[test]
fn the_coupling_auto_ends_with_is_the_setting_and_stays_at_the_next_start() {
    use scope_core::channel::ChannelId;
    use scope_core::fe::{Coupling, vdiv_uv};
    // what is on an input: nothing, 1 V DC, or 4 Vpp at 1 kHz, which AC coupling passes
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Input {
        Open,
        Dc,
        Sine,
    }
    let read = |u: &Unit, inputs: [Input; 2]| {
        let s = u.app.acq_setup.unwrap();
        ChannelId::each(|c| {
            let ch = s.ch[c.index()];
            let codes = |uv: i32| ch.pos + uv * 25 / vdiv_uv(ch.range) as i32;
            let code = |uv: i32| codes(uv).clamp(-120, 119) as i8;
            let (min, max, events) = match inputs[c.index()] {
                Input::Dc if ch.coupling == Coupling::Dc => (1_000_000, 1_000_000, 0),
                Input::Sine => (-2_000_000, 2_000_000, 66),
                Input::Open | Input::Dc => (0, 0, 0),
            };
            let extremes = Some(Extremes { min: code(min), max: code(max) });
            StatsRaw { events, ticks: events * 125_000, extremes }
        })
    };
    use Input::{Dc, Open, Sine};
    for (inputs, before, found, want) in [
        ([Dc, Dc], "AC;AC", Found::NoFrequency, "DC;DC"),
        ([Dc, Open], "AC;AC", Found::NoFrequency, "DC;AC"),
        ([Sine, Dc], "AC;AC", Found::Signal, "AC;DC"),
        ([Open, Dc], "GND;DC", Found::NoFrequency, "GND;DC"),
        ([Open, Open], "AC;AC", Found::Nothing, "AC;AC"),
    ] {
        let mut u = Unit::boot();
        let (one, two) = before.split_once(';').unwrap();
        u.scpi(&format!(":CH1:DISPlay ON;:CH2:DISPlay ON;:CH1:COUPling {one};:CH2:COUPling {two}"));
        let _ = after(&mut u, Key::Auto, 0, Event::Ignored);
        let end = (1..20).find_map(|n| {
            let stats = read(&u, inputs);
            look(&mut u, &stats, 1000 + n * 250).filter(|next| *next != Next::Look)
        });
        assert_eq!(end, Some(Next::End(found)), "{inputs:?}");
        let shown = u.app.acq_setup.unwrap().ch;
        let scpi = u.scpi(":CH1:COUPling?;:CH2:COUPling?");
        assert_eq!(scpi, want, "{inputs:?}");
        let coupling = shown.map(|c| c.coupling);
        assert_eq!(u.app.settings.choices().coupling, coupling, "{inputs:?}: the menu");
        assert_eq!(u.app.saved_state().setup.ch, shown, "{inputs:?}: the saved Setup");
        // a setting of the trigger restarts: the channels stay as AUTO shows them
        let before = starts(&u);
        u.scpi(":TRIGger:SINGle:EDGe FALL");
        assert!(starts(&u) > before, "{inputs:?}");
        assert_eq!(u.app.acq_setup.unwrap().ch, shown, "{inputs:?}: the next start");
    }
}
