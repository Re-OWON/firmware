//! Host tests of the key policy (app/src/controls.rs; a child module of it, so the private helpers
//! are in reach).

use super::*;
use scope_core::acq::Sweep;
use scope_core::acq::{AcqMode, Depth, Slope};
use scope_core::fe::Coupling;
use scope_core::take::FftSize;
use scope_core::timebase::Tb;
use std::{vec, vec::Vec};

/// `arrow` with no held record: the horizontal position belongs to the record `s` starts.
fn arrow(s: &mut Setup, focus: Focus, key: Arrow, means: Means, repeat: u16) -> bool {
    super::arrow(s, focus, key, means, None, repeat)
}

fn menu_of(s: &Setup) -> AcqChoices {
    let menu = MenuChoices {
        on: [s.ch[0].on, s.ch[1].on],
        coupling: [s.ch[0].coupling, s.ch[1].coupling],
        bw_limit: s.bw_limit,
        depth: s.depth,
        trig_source: s.trig_source,
        slope: s.slope,
        sweep: s.sweep,
        trig_ac: s.trig_ac,
        trig_qual: s.trig_qual,
        trig_decode: s.trig_decode,
        probes: [scope_core::user::Probe::X10; 2],
        xy: s.xy,
        mode: s.mode,
        lp: s.seg_lp.lp(),
    };
    let invert = [s.ch[0].invert, s.ch[1].invert];
    AcqChoices {
        menu,
        runtime: RuntimeChoices { invert, segments: s.seg_lp.segments(), fft: None },
    }
}

/// Over every menu choice (channels, depth, Peak, XY, sweep) x FFT size x timebase, the FFT view on
/// gives the depth of the FFT size and a record that is not deep (one slot: a STOP keeps the last
/// complete record); off again gives the menu's depth back.
#[test]
fn fft_view_record_is_never_deep() {
    let mut n = 0;
    for on in [[true, true], [true, false], [false, true], [false, false]] {
        for depth in Depth::ALL {
            for (peak, xy) in [(false, false), (true, false), (false, true), (true, true)] {
                for sweep in [Sweep::Auto, Sweep::Normal, Sweep::Single] {
                    for size in [FftSize::K8, FftSize::K16] {
                        for tb in Tb::ALL {
                            let mut s = Setup { tb, ..Setup::default() };
                            let mut m = menu_of(&s);
                            (
                                m.menu.on,
                                m.menu.depth,
                                m.menu.mode,
                                m.menu.xy,
                                m.menu.sweep,
                                m.runtime.fft,
                            ) = (
                                on,
                                depth,
                                if peak { AcqMode::Peak } else { AcqMode::Sample },
                                xy,
                                sweep,
                                Some(size),
                            );
                            apply_menu(&mut s, &m, NO_MEANS, None);
                            assert_eq!(s.depth, fft_depth(size));
                            assert!(
                                !s.acq().derive().deep() && !s.mode.is_peak(),
                                "{m:?} tb {tb:?}: {:?}",
                                s.acq().derive().regs
                            );
                            m.runtime.fft = None;
                            apply_menu(&mut s, &m, NO_MEANS, None);
                            assert_eq!(s.depth, coerce_depth(on, depth, peak), "{m:?}");
                            n += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(n > 0);
    assert_eq!(
        (
            scope_core::take::fft_take_size(1024),
            scope_core::take::fft_take_size(8192),
            scope_core::take::fft_take_size(16384)
        ),
        (FftSize::K8, FftSize::K8, FftSize::K16)
    );
}

#[test]
fn trigger_centre_is_the_middle_of_the_extremes() {
    let mut s = Setup::default();
    s.ch[0].pos = 25;
    // DC: the level counts from the GND marker (pos 25): middle of 10..90 = 50 -> 25 above the
    // marker
    assert!(trig_centre(&mut s, 10, 90, NO_MEANS));
    assert_eq!(s.trig_level_px, 25);
    assert!(!trig_centre(&mut s, 10, 90, NO_MEANS), "already there");
    // negative / odd: middle of -101..-50 = -75.5 -> -76 (half away from zero), minus pos 25
    assert!(trig_centre(&mut s, -101, -50, NO_MEANS));
    assert_eq!(s.trig_level_px, -76 - 25);
    // AC: from the running mean of the source (CH2 here)
    let mut s = Setup {
        trig_source: scope_core::channel::ChannelId::Ch2,
        trig_ac: true,
        ..Setup::default()
    };
    assert!(trig_centre(&mut s, -20, 40, [0, 4]));
    assert_eq!(s.trig_level_px, 10 - 4);
    // the clamp keeps the level on screen
    let mut s = Setup::default();
    s.ch[0].pos = -100;
    trig_centre(&mut s, 120, 127, NO_MEANS);
    assert!(s.trig_level_px + level_ref(&s, NO_MEANS) <= LEVEL_SPAN_PX);
    // and at the bottom
    s.ch[0].pos = 100;
    trig_centre(&mut s, -127, -120, NO_MEANS);
    assert!(s.trig_level_px + level_ref(&s, NO_MEANS) >= -LEVEL_SPAN_PX);
}

/// Up (one single press of the physical chord, the level steps, the restart clears the record),
/// then the Up+Down chord before the next 100 ms measurement: the chord waits, the next record
/// centres the level at (min+max)/2; the chord must not find "no record", show "No signal" and
/// leave the level one step off.
#[test]
fn trigger_centre_chord_after_a_level_step_centres_on_the_next_record() {
    let (min, max) = (-30i32, 70i32);
    let mut s = Setup::default();
    // the fw: restart_with clears meas_last on every changed Setup; the measure tick refills it
    assert!(arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 0));
    let stepped = s.trig_level_px;
    let mut meas: Option<(i32, i32)> = None;
    // chord within 100 ms: no record yet, the source is live
    let mut wait = CentreWait::default();
    wait.start(&s, true, 0);
    assert_eq!(wait.tick(&mut s, meas, 0, NO_MEANS), CentreTick::Idle);
    assert!(wait.pending());
    assert_eq!(s.trig_level_px, stepped, "nothing changes before the record");
    // a tick without a record: still pending
    assert_eq!(wait.tick(&mut s, None, 999, NO_MEANS), CentreTick::Idle);
    // the record arrives
    meas = Some((min, max));
    assert_eq!(wait.tick(&mut s, meas, 999, NO_MEANS), CentreTick::Centred(true));
    assert!(!wait.pending());
    assert_eq!(s.trig_level_px + level_ref(&s, NO_MEANS), (min + max) / 2, "level = (min+max)/2");
    s.trig_level_px += 3;
    // a record at hand: centred at once, nothing pending
    wait.start(&s, true, 0);
    assert_eq!(wait.tick(&mut s, meas, 0, NO_MEANS), CentreTick::Centred(true));
    assert!(!wait.pending());
    // source off / nothing runs: the red note, nothing pending
    wait.start(&s, false, 0);
    assert_eq!(wait.tick(&mut s, None, 0, NO_MEANS), CentreTick::NoSignal);
    assert!(!wait.pending());
}

fn waiting(deadline_ms: u32) -> CentreWait {
    CentreWait { deadline_ms: Some(deadline_ms), ..CentreWait::default() }
}

/// A pending chord with no record of the source until its deadline gives up with the "No signal"
/// note and ends the wait (limit: Normal, no trigger, source on, no record ever = nothing shown).
#[test]
fn pending_trigger_centre_without_a_record_until_its_deadline_is_no_signal() {
    let mut s = Setup::default();
    let level = s.trig_level_px;
    let deadline = 5_000u32 + 1000;
    // inside the wait: still pending, nothing changes
    let mut wait = waiting(deadline);
    assert_eq!(wait.tick(&mut s, None, deadline - 1, NO_MEANS), CentreTick::Idle);
    assert_eq!(wait, waiting(deadline));
    // at the deadline, no update: the red note, once
    assert_eq!(wait.tick(&mut s, None, deadline, NO_MEANS), CentreTick::NoSignal);
    assert_eq!(wait.tick(&mut s, None, deadline, NO_MEANS), CentreTick::Idle);
    assert_eq!(s.trig_level_px, level);
    // the record arrives in time: centred, no note
    let tick = waiting(deadline).tick(&mut s, Some((-30, 70)), deadline - 500, NO_MEANS);
    assert_eq!(tick, CentreTick::Centred(true));
    // a record at hand wins over an expired deadline
    let tick = waiting(deadline).tick(&mut s, Some((-10, 90)), deadline + 500, NO_MEANS);
    assert_eq!(tick, CentreTick::Centred(true));
    // wrapping ms counter: chord at u32::MAX - 100, deadline = chord + 1000 wraps past u32::MAX to
    // 899
    let wrapped = (u32::MAX - 100).wrapping_add(1000);
    assert_eq!(wrapped, 899);
    let mut at = |now_ms| waiting(wrapped).tick(&mut s, None, now_ms, NO_MEANS);
    assert_eq!(at(898), CentreTick::Idle);
    assert_eq!(at(899), CentreTick::NoSignal);
    // before the counter wraps the deadline is still ahead: waiting
    assert_eq!(at(u32::MAX - 100), CentreTick::Idle);
}

/// A chord is pending, a console / SCPI stop (or a setup change) clears it, and 3 s later (past the
/// deadline) the tick gives no "No signal" note and no record centres the level.
#[test]
fn a_cleared_chord_gives_no_note_3_s_later() {
    let mut s = Setup::default();
    let chord = 10_000u32;
    let mut wait = CentreWait::default();
    wait.start(&s, true, chord);
    // without the clear: 3 s later the note appears
    let mut kept = wait;
    assert_eq!(kept.tick(&mut s, None, chord + 3000, NO_MEANS), CentreTick::NoSignal);
    wait.clear();
    assert!(!wait.pending());
    assert_eq!(wait.tick(&mut s, None, chord + 3000, NO_MEANS), CentreTick::Idle);
    assert_eq!(wait.tick(&mut s, Some((-30, 70)), chord + 3000, NO_MEANS), CentreTick::Idle);
}

fn tb_of(label: &str) -> Tb {
    Tb::ALL.into_iter().find(|t| t.label() == label).unwrap()
}

/// Normal at 100 ms/div (a record takes >= 1.3 s): the chord does not give up at 1000 ms, the first
/// record at 1400 ms centres, and with none the note comes at the deadline. A flat 1000 ms wait
/// would give NoSignal at the tick of chord + 1000 ms and the level would never centre.
#[test]
fn pending_trigger_centre_waits_for_a_slow_timebase_record() {
    let mut s = Setup { tb: tb_of("100ms"), sweep: Sweep::Normal, ..Setup::default() };
    let chord = 20_000u32;
    let mut wait = CentreWait::default();
    wait.start(&s, true, chord);
    let deadline = chord + CentreWait::wait_ms(&s);
    assert_eq!(wait.deadline_ms, Some(deadline));
    assert_eq!(wait.tick(&mut s, None, chord + 1000, NO_MEANS), CentreTick::Idle);
    assert_eq!(
        { wait }.tick(&mut s, Some((-30, 70)), chord + 1400, NO_MEANS),
        CentreTick::Centred(true)
    );
    assert_eq!(wait.tick(&mut s, None, deadline, NO_MEANS), CentreTick::NoSignal);
}

/// The wait is 1000 ms + two records, capped at READY_MAX_MS.
#[test]
fn centre_wait_is_one_second_plus_two_records_capped() {
    let at = |label: &str, sweep| Setup { tb: tb_of(label), sweep, ..Setup::default() };
    let one = at("1.0ms", Sweep::Normal);
    assert_eq!(CentreWait::wait_ms(&one), 1032); // 1000 + 2 x the 16 ms record counts
    assert_eq!(CentreWait::wait_ms(&at("1.0us", Sweep::Normal)), 1000);
    assert!(
        CentreWait::wait_ms(&at("20ms", Sweep::Auto)) <= 1700,
        /* 1640: the plan said 1600, the record is 320 ms */ "{}",
        CentreWait::wait_ms(&at("20ms", Sweep::Auto))
    );
    let s = at("100ms", Sweep::Normal);
    assert!(
        u64::from(CentreWait::wait_ms(&s)) >= 2 * s.acq().record_ms() + 1000,
        "{}",
        CentreWait::wait_ms(&s)
    );
    assert_eq!(CentreWait::wait_ms(&at("1000s", Sweep::Normal)), scope_core::acq::READY_MAX_MS);
}

#[test]
fn xy_menu_choice_changes_the_setup() {
    let mut s = Setup::default();
    let mut m = menu_of(&s);
    assert!(!apply_menu(&mut s, &m, NO_MEANS, None));
    m.menu.xy = true;
    assert!(
        apply_menu(&mut s, &m, NO_MEANS, None),
        "XY on restarts the acquisition (start writes xy_on)"
    );
    assert!(s.xy);
    assert!(!apply_menu(&mut s, &m, NO_MEANS, None));
}

/// The Peak setting reaches the Setup only with XY and the FFT view off; a change of the effective
/// peak restarts; Peak caps 64K to 32K in the apply guard.
#[test]
fn peak_choice_follows_xy_and_fft() {
    let mut s = Setup::default();
    let mut m = menu_of(&s);
    m.menu.mode = AcqMode::Peak;
    assert!(apply_menu(&mut s, &m, NO_MEANS, None), "peak on restarts");
    assert!(
        s.mode.is_peak() && s.acq().mode.is_peak() && s.acq().derive().peak_active(),
        "500 us/div 4K: PEAK row on"
    );
    assert!(!apply_menu(&mut s, &m, NO_MEANS, None));
    m.menu.xy = true;
    assert!(apply_menu(&mut s, &m, NO_MEANS, None), "XY on: peak off = a change");
    assert!(!s.mode.is_peak());
    m.menu.xy = false;
    m.runtime.fft = Some(FftSize::K8);
    assert!(
        apply_menu(&mut s, &m, NO_MEANS, None),
        "XY off with the FFT view on: still a change (xy)"
    );
    assert!(!s.mode.is_peak(), "FFT view on: Sample");
    m.runtime.fft = None;
    assert!(apply_menu(&mut s, &m, NO_MEANS, None), "FFT view off: peak back = restart");
    assert!(s.mode.is_peak());
    m.menu.mode = AcqMode::Sample;
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    assert!(!s.mode.is_peak());
    // Guard: one channel at 64K with the Peak setting stores 32K (also with XY on: the setting
    // caps); the HDS2202 has 32K in place of 64K from the start
    let longest = crate::board_facts::longest_record().0;
    let mut one = Setup::default();
    let mut m = menu_of(&one);
    m.menu.on = [true, false];
    m.menu.depth = Depth::K64;
    assert!(apply_menu(&mut one, &m, NO_MEANS, None));
    assert_eq!(one.depth, longest);
    m.menu.mode = AcqMode::Peak;
    assert!(apply_menu(&mut one, &m, NO_MEANS, None));
    assert_eq!(one.depth, Depth::K32);
    m.menu.xy = true;
    apply_menu(&mut one, &m, NO_MEANS, None);
    assert_eq!((one.depth, one.mode.is_peak()), (Depth::K32, false));
    assert_eq!(coerce_depth([true, false], Depth::K64, false), longest);
    assert_eq!(coerce_depth([true, false], Depth::K64, true), Depth::K32);
    assert!(
        !depth_allowed([false, true], Depth::K64, true)
            && depth_allowed([false, true], Depth::K32, true)
    );
}

/// A held Right (repeat 31+) steps 1000x the single step; Up+Down centres the channel position.
#[test]
fn held_key_acceleration_and_pos_centre() {
    let mut s = Setup::default();
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Right, NO_MEANS, 0));
    // the fastest time base: even 1000 single steps (8 us) stay inside the +-32 us range, so the
    // step of each repeat band shows exactly and is not clamped at the range end
    let at_fastest = |repeat: u16| {
        let mut t = Setup { tb: Tb::Ns5, ..Setup::default() };
        assert!(arrow(&mut t, Focus::Horizontal, Arrow::Right, NO_MEANS, repeat));
        assert!(t.h_pos_ps < Window::h_range_ps(&t.acq()).1, "inside the range at repeat {repeat}");
        t.h_pos_ps
    };
    let one = at_fastest(0);
    assert_eq!(
        [at_fastest(10), at_fastest(11), at_fastest(21), at_fastest(31)],
        [one, 10 * one, 100 * one, 1000 * one]
    );
    assert_eq!(
        [h_step_mult(10), h_step_mult(11), h_step_mult(21), h_step_mult(u16::MAX)],
        [1, 10, 100, 1000]
    );
    s.ch[1].pos = 40;
    assert!(pos_centre(&mut s, ChannelId::Ch2));
    assert_eq!(s.ch[1].pos, 0);
    assert!(!pos_centre(&mut s, ChannelId::Ch2));
}

/// A change of trigger type, condition, time, band or holdoff (menu values TriggerType..
/// TriggerHoldoff) reaches the Setup and restarts the acquisition (apply_menu true = stop -> start
/// writes the trigger rows), in Auto / Normal / Single alike; the same values again = no restart.
#[test]
fn trigger_type_change_restarts() {
    use scope_core::acq::{TrigKind, TrigQual};
    use scope_core::user::{Setting, UserSettings};
    for sweep in [Sweep::Auto, Sweep::Normal, Sweep::Single] {
        let mut s = Setup { sweep, ..Setup::default() };
        let mut u = UserSettings::new();
        u.set(Setting::TriggerMode, sweep as u8);
        assert!(
            !apply_menu(&mut s, &u.acq_choices(), NO_MEANS, None),
            "{sweep:?}: edge default = no restart"
        );
        assert_eq!(s.trig_qual, TrigQual::EDGE);
        for (set, v) in [
            (Setting::TriggerType, 1u8),
            (Setting::TriggerCondition, 1),
            (Setting::TriggerTime, 7),
            (Setting::TriggerBand, 2),
            (Setting::TriggerHoldoff, 9),
            (Setting::TriggerType, 5),
        ] {
            u.set(set, v);
            assert!(
                apply_menu(&mut s, &u.acq_choices(), NO_MEANS, None),
                "{sweep:?} {set:?} = {v}: restart"
            );
            assert!(
                !apply_menu(&mut s, &u.acq_choices(), NO_MEANS, None),
                "{sweep:?} {set:?}: same again = none"
            );
        }
        assert_eq!(
            s.trig_qual,
            TrigQual {
                kind: TrigKind::Window,
                shorter: true,
                time: 7,
                band: 2,
                holdoff: 9,
                ..TrigQual::EDGE
            }
        );
        let r = s.trig().regs();
        assert_eq!(
            (r.kind, r.time, r.holdoff),
            (5, scope_core::acq::time_clocks(7), scope_core::acq::time_clocks(8))
        );
    }
}

#[test]
fn menu_choices_reach_the_setup() {
    let mut s = Setup::default();
    assert!(
        !apply_menu(&mut s, &menu_of(&Setup::default()), NO_MEANS, None),
        "same choices = no restart"
    );
    let mut m = menu_of(&s);
    m.menu.sweep = Sweep::Normal; // seen on the device: Trigger Mode Normal, screen still 'Auto'
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    assert_eq!(s.sweep, Sweep::Normal);
    m.menu.on[1] = false;
    m.menu.coupling[0] = Coupling::Ac;
    m.menu.bw_limit[1] = true;
    m.menu.depth = Depth::K8;
    m.menu.trig_source = scope_core::channel::ChannelId::Ch2;
    m.menu.slope = Slope::Falling;
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    assert_eq!(menu_of(&s), m);
    let (tb, range, pos, level) = (s.tb, s.ch[0].range, s.ch[0].pos, s.trig_level_px);
    assert_eq!((tb, range, pos, level), (Tb::Us500, 10, 0, 0), "panel values are not menu choices");
}

/// Repeat numbers a key held for `ms` produces (first at 500 ms, then every 100 ms).
fn repeats_until(ms: u32) -> Vec<u16> {
    (1..).take_while(|&n| 500 + (u32::from(n) - 1) * 100 <= ms).collect()
}

#[test]
fn held_channel_position_accelerates_and_clamps() {
    let mut s = Setup::default();
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.ch[0].pos, STEP_PX, "single press = one step");
    let mut s = Setup::default();
    let reps = repeats_until(2500);
    let mut last = 0;
    for &r in &reps {
        arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, r);
        assert_eq!(s.ch[0].pos - last, (STEP_PX * step_mult(r)).min(POS_SPAN - last));
        last = s.ch[0].pos;
    }
    let mut s = Setup::default();
    s.ch[0].pos = -POS_SPAN;
    arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, *reps.last().unwrap());
    assert_eq!(
        s.ch[0].pos,
        -POS_SPAN + STEP_PX * 25,
        "held 2.5 s: x25 (one step is more than a division)"
    );
    s.ch[0].pos = POS_SPAN - 3;
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, 30));
    assert_eq!(s.ch[0].pos, POS_SPAN, "clamped at the range end");
    assert!(!arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, 30));
    s.ch[0].pos = -POS_SPAN + 3;
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Down, NO_MEANS, 30));
    assert_eq!(s.ch[0].pos, -POS_SPAN);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn held_trigger_level_accelerates_and_clamps() {
    let mut s = Setup::default();
    assert!(arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.trig_level_px, STEP_PX, "single press = one step");
    let mut s = Setup::default();
    s.trig_level_px = -LEVEL_SPAN_PX;
    arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, *repeats_until(2500).last().unwrap());
    assert_eq!(s.trig_level_px, -LEVEL_SPAN_PX + STEP_PX * 25, "held 2.5 s: x25");
    arrow(&mut s, Focus::Trigger, Arrow::Down, NO_MEANS, 10);
    assert_eq!(s.trig_level_px, -LEVEL_SPAN_PX + STEP_PX * 20, "x5 from repeat 6");
    s.trig_level_px = LEVEL_SPAN_PX - 2;
    assert!(arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 40));
    assert_eq!(s.trig_level_px, LEVEL_SPAN_PX, "clamped at the range end");
    assert!(!arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 40));
}

#[test]
fn step_mult_table_and_h_table_unchanged() {
    let m: Vec<i32> = [0u16, 1, 5, 6, 15, 16, 17, u16::MAX].iter().map(|&r| step_mult(r)).collect();
    assert_eq!(m, vec![1, 1, 1, 5, 5, 25, 25, 25]);
    assert_eq!([0u16, 10, 11, 20, 21, 30, 31].map(h_step_mult), [1, 1, 10, 10, 100, 100, 1000]);
}

#[test]
fn channel_arrows_move_position_and_vdiv_within_range() {
    let mut s = Setup::default();
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch2), Arrow::Up, NO_MEANS, 0));
    assert_eq!((s.ch[0].pos, s.ch[1].pos), (0, STEP_PX), "only the selected channel");
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch2), Arrow::Down, NO_MEANS, 0));
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch2), Arrow::Down, NO_MEANS, 0));
    assert_eq!(s.ch[1].pos, -STEP_PX);
    for _ in 0..100 {
        arrow(&mut s, Focus::Channel(ChannelId::Ch2), Arrow::Down, NO_MEANS, 0);
    }
    assert_eq!(s.ch[1].pos, -POS_SPAN);
    assert!(
        !arrow(&mut s, Focus::Channel(ChannelId::Ch2), Arrow::Down, NO_MEANS, 0),
        "at the end: no change, no restart"
    );
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Right, NO_MEANS, 0));
    assert_eq!(s.ch[0].range, 11, "Right = larger V/div (2 V)");
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Left, NO_MEANS, 0));
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Left, NO_MEANS, 0));
    assert_eq!(s.ch[0].range, 9);
    for _ in 0..20 {
        arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Left, NO_MEANS, 0);
    }
    assert_eq!(s.ch[0].range, RANGE_MIN);
    assert!(!arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Left, NO_MEANS, 0));
    for _ in 0..20 {
        arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Right, NO_MEANS, 0);
    }
    assert_eq!(s.ch[0].range, RANGE_MAX);
    assert!(!arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Right, NO_MEANS, 0));
}

#[test]
fn horizontal_arrows_step_the_timebase() {
    let mut s = Setup::default();
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.tb, Tb::Ms1, "Up = slower (1.0ms)");
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Down, NO_MEANS, 0));
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Down, NO_MEANS, 0));
    assert_eq!(s.tb, Tb::Us200);
    s.tb = Tb::Ns5;
    assert!(!arrow(&mut s, Focus::Horizontal, Arrow::Down, NO_MEANS, 0));
    s.tb = Tb::SLOWEST;
    assert!(!arrow(&mut s, Focus::Horizontal, Arrow::Up, NO_MEANS, 0));
}

#[test]
fn horizontal_left_right_move_the_trigger_within_the_record() {
    let mut s = Setup::default(); // 500 us/div, 4K: 20 us per column
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Right, NO_MEANS, 0));
    assert_eq!(s.h_pos_ps, 5 * 20_000_000, "Right = trigger 5 columns right");
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Left, NO_MEANS, 0));
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Left, NO_MEANS, 0));
    assert_eq!(s.h_pos_ps, -5 * 20_000_000);
    // Stops at the record end: the window stays inside the record.
    let mut n = 0;
    while arrow(&mut s, Focus::Horizontal, Arrow::Left, NO_MEANS, 0) {
        n += 1;
        assert!(n < 1000);
    }
    let (lo, hi) = Window::h_range_ps(&s.acq());
    assert_eq!(s.h_pos_ps, lo);
    assert!(lo < 0 && hi > 0);
    // Kept in time across a faster timebase, re-clamped at a slower one.
    let kept = 100_000_000;
    s.h_pos_ps = kept;
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Down, NO_MEANS, 0));
    assert_eq!(s.h_pos_ps, kept);
    for _ in Tb::ALL {
        arrow(&mut s, Focus::Horizontal, Arrow::Up, NO_MEANS, 0);
    }
    let (_, hi) = Window::h_range_ps(&s.acq());
    assert_eq!(s.h_pos_ps, kept.min(hi));
    // Hor Center.
    s.tb = Tb::Us500;
    s.h_pos_ps = kept;
    assert!(hor_centre(&mut s));
    assert_eq!(s.h_pos_ps, 0);
    assert!(!hor_centre(&mut s));
    // A depth change re-clamps too.
    s.h_pos_ps = i64::MAX;
    let m = menu_of(&s);
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    assert_eq!(s.h_pos_ps, Window::h_range_ps(&s.acq()).1);
}

/// The timebase change re-clamps to the range (beyond the old pan range, not to it): the range end
/// at one timebase is kept in time at a slower one and cut to the new end at a faster one.
#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn timebase_change_reclamps_to_the_h_range() {
    let mut s = Setup::default();
    // 200 us/div, 4K: the range reaches +9.968 / -10 div, far beyond the pan range
    s.tb = Tb::Us200;
    s.h_pos_ps = i64::MAX;
    let m = menu_of(&s);
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    let (lo, hi) = Window::h_range_ps(&s.acq());
    assert_eq!(s.h_pos_ps, hi);
    let (plo, phi) = Window::pan_range_ps(&s.acq().centred(), s.tb); // the centred record's range
    assert!(hi > phi && lo < plo, "{lo} {hi} pan {plo} {phi}");
    // slower timebase: the same time is within the (wider in time) range
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.h_pos_ps, hi);
    // faster: cut to the new end
    for _ in 0..3 {
        assert!(arrow(&mut s, Focus::Horizontal, Arrow::Down, NO_MEANS, 0));
    }
    let (_, hi2) = Window::h_range_ps(&s.acq());
    assert!(hi2 < hi);
    assert_eq!(s.h_pos_ps, hi2);
}

/// A second channel doubles the sample time: the T mark stays on the trigger sample.
#[test]
fn the_trigger_mark_is_at_the_trigger_sample_after_a_channel_is_switched_on() {
    let mut s = Setup { tb: Tb::Ns5, ..Setup::default() };
    let mut m = menu_of(&s);
    m.menu.on = [true, false];
    apply_menu(&mut s, &m, NO_MEANS, None);
    assert!(arrow(&mut s, Focus::Horizontal, Arrow::Right, NO_MEANS, 0));
    assert_eq!(s.h_pos_ps, s.acq().derive().sample_ps() as i64);
    m.menu.on = [true, true];
    assert!(apply_menu(&mut s, &m, NO_MEANS, None));
    let (acq, win) = (s.acq(), Window::at(&s.acq(), s.h_pos_ps));
    let off_centre = acq.derive().trig_sample - win.centre();
    assert_eq!(
        ui::main_screen::trig_time_col(s.h_pos_ps, s.tb.ns() * 1000),
        ui::cursor::TRIG_COL + off_centre * i32::from(win.ratios().1)
    );
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn horizontal_step_is_whole_samples_at_fast_timebases() {
    let mut s = Setup::default();
    s.tb = Tb::Ns5; // fastest: a 5-column step is below one sample
    let mut last = Window::at(&s.acq(), s.h_pos_ps).first();
    for _ in 0..5 {
        assert!(arrow(&mut s, Focus::Horizontal, Arrow::Right, NO_MEANS, 0));
        let w = Window::at(&s.acq(), s.h_pos_ps).first();
        assert_eq!(w, last - 1, "one sample per press");
        last = w;
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn trigger_level_follows_a_position_change() {
    let mut s = Setup::default();
    s.trig_level_px = LEVEL_SPAN_PX;
    assert!(arrow(&mut s, Focus::Channel(ChannelId::Ch1), Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.ch[0].pos + s.trig_level_px, LEVEL_SPAN_PX, "level kept on screen");
}

/// Runt, slope and window trigger on a band around the level, and the screen marks only the level:
/// a band that is not centred on it triggers elsewhere than the user sees. Every way to a level at
/// the end: the keys, a wider band or another type from the menu, the position, AC with a mean.
#[test]
fn the_level_mark_is_the_middle_of_the_trigger_band() {
    use scope_core::acq::{TrigKind, TrigQual};
    let centred = |s: &Setup, mean: i32, what: &str| {
        let t = s.trig();
        let [hi, lo] = t.levels_within(t.source, i16::from(i8::MAX), mean as i16).map(i32::from);
        let level = if s.trig_ac { s.trig_level_px } else { s.ch[0].pos + s.trig_level_px };
        // a band of an odd number of codes has its extra code above the level
        let odd = (hi - lo) % 2;
        assert_eq!(hi - level, level - lo + odd, "{what}: {:?} mean {mean}", s.trig_qual);
    };
    for kind in [TrigKind::Window, TrigKind::Slope, TrigKind::Runt] {
        for (band, key) in (0..4).rev().flat_map(|b| [Arrow::Up, Arrow::Down].map(|k| (b, k))) {
            let banded = TrigQual { kind, band, ..TrigQual::EDGE };
            let to_end = |s: &mut Setup, means| {
                for _ in 0..100 {
                    arrow(s, Focus::Trigger, key, means, 0);
                }
            };
            let mut s = Setup { trig_qual: banded, ..Setup::default() };
            to_end(&mut s, NO_MEANS);
            centred(&s, 0, "keys");
            for _ in 0..100 {
                arrow(&mut s, Focus::Channel(ChannelId::Ch1), key, NO_MEANS, 0);
            }
            centred(&s, 0, "position");
            // the level at the end with the edge type or the narrowest band, then the menu
            for from in [TrigQual::EDGE, TrigQual { band: 0, ..banded }] {
                let mut s = Setup { trig_qual: from, ..Setup::default() };
                to_end(&mut s, NO_MEANS);
                let mut m = menu_of(&s);
                m.menu.trig_qual = banded;
                apply_menu(&mut s, &m, NO_MEANS, None);
                centred(&s, 0, "menu");
            }
            for mean in [-100, 0, 100] {
                let mut s = Setup { trig_qual: banded, trig_ac: true, ..Setup::default() };
                to_end(&mut s, [mean, 0]);
                centred(&s, mean, "AC");
            }
        }
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn ac_trigger_level_counts_from_the_running_mean() {
    // AC threshold = mean + level; the clamp keeps mean + level on screen, not pos + level.
    let mut s = Setup::default();
    s.trig_ac = true;
    s.ch[0].pos = -60;
    let means = [70, 0];
    for _ in 0..100 {
        arrow(&mut s, Focus::Trigger, Arrow::Up, means, 0);
    }
    assert_eq!(means[0] + s.trig_level_px, LEVEL_SPAN_PX, "top from the mean");
    for _ in 0..100 {
        arrow(&mut s, Focus::Trigger, Arrow::Down, means, 0);
    }
    assert_eq!(means[0] + s.trig_level_px, -LEVEL_SPAN_PX, "bottom from the mean");
    // DC -> AC by the menu re-clamps against the mean
    let mut d = Setup::default();
    d.trig_level_px = 90;
    let mut m = menu_of(&d);
    m.menu.trig_ac = true;
    assert!(apply_menu(&mut d, &m, [50, 0], None));
    assert_eq!(50 + d.trig_level_px, LEVEL_SPAN_PX);
    assert_eq!(level_ref(&d, [50, -7]), 50);
    d.trig_source = scope_core::channel::ChannelId::Ch2;
    assert_eq!(level_ref(&d, [50, -7]), -7);
}

/// In Serial the level reference (DC position / AC mean), the Center source and the SCPI level
/// channel are the engine's lane (I2C: CH2 by default), not the edge Source item.
#[test]
fn serial_level_reference_is_the_engine_lane() {
    use scope_core::acq::{TrigKind, TrigQual};
    use scope_core::decode::menu::{self as dm, Protocol};
    let mut s = Setup::default();
    s.ch[0].pos = 25;
    s.ch[1].pos = -10;
    s.trig_source = scope_core::channel::ChannelId::Ch1;
    s.trig_qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE };
    s.trig_decode = dm::PackedOptions::new(dm::with_protocol(dm::DEFAULT, Protocol::I2c));
    assert_eq!(level_ref(&s, [50, -7]), -10, "DC: the data lane's position");
    s.trig_ac = true;
    assert_eq!(level_ref(&s, [50, -7]), -7, "AC: the data lane's mean");
    let mut meas = [None, None];
    let ext = |lo: i8, hi: i8| {
        let l = scope_core::meas_stream::SignalLevels {
            n: 100,
            min: lo,
            max: hi,
            top: hi,
            base: lo,
            rest: None,
            sum: 0,
            sq: 0,
            tone: None,
            rail: scope_core::meas_stream::Rail::HIGHEST,
        };
        scope_core::measure::Update::of(
            Some(l),
            None,
            None,
            scope_core::measure::StatsRaw { events: 0, ticks: 0, extremes: None },
        )
    };
    meas[0] = ext(1, 2);
    meas[1] = ext(-20, 30);
    assert_eq!(source_extremes(&s, &s, &meas, None, NO_MEANS), Some((-20, 30)));
    s.trig_qual.kind = TrigKind::Edge;
    assert_eq!(level_ref(&s, [50, -7]), 50, "Edge: the Source item");
    assert_eq!(source_extremes(&s, &s, &meas, None, NO_MEANS), Some((1, 2)));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn trigger_level_stays_on_screen() {
    let mut s = Setup::default();
    s.trig_source = scope_core::channel::ChannelId::Ch2;
    s.ch[1].pos = 50;
    assert!(arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 0));
    assert_eq!(s.trig_level_px, STEP_PX);
    for _ in 0..100 {
        arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 0);
    }
    assert_eq!(s.ch[1].pos + s.trig_level_px, LEVEL_SPAN_PX, "top of the screen");
    assert!(!arrow(&mut s, Focus::Trigger, Arrow::Up, NO_MEANS, 0));
    for _ in 0..100 {
        arrow(&mut s, Focus::Trigger, Arrow::Down, NO_MEANS, 0);
    }
    assert_eq!(s.ch[1].pos + s.trig_level_px, -LEVEL_SPAN_PX, "bottom of the screen");
    assert_eq!(s.ch[0].pos, 0);
}

#[test]
fn chord_routing() {
    assert_eq!(
        chord(Focus::Channel(ChannelId::Ch2), ChordKey::UpDown),
        Some(Chord::PosCentre(scope_core::channel::ChannelId::Ch2))
    );
    assert_eq!(
        chord(Focus::Channel(ChannelId::Ch1), ChordKey::UpDown),
        Some(Chord::PosCentre(scope_core::channel::ChannelId::Ch1))
    );
    for f in [
        Focus::Channel(ChannelId::Ch1),
        Focus::Channel(ChannelId::Ch2),
        Focus::Horizontal,
        Focus::Trigger,
        Focus::Cursor,
    ] {
        assert_eq!(chord(f, ChordKey::LeftRight), Some(Chord::HorCentre), "Left+Right in {f:?}");
    }
    // Chords: Cursor Up+Down = the lines to the centre, FFT Up+Down = reference to default, FFT
    // Left+Right = start to 0 Hz
    assert_eq!(chord(Focus::Cursor, ChordKey::UpDown), Some(Chord::CursorCentre));
    assert_eq!(chord(Focus::Fft, ChordKey::UpDown), Some(Chord::FftRefDefault));
    assert_eq!(chord(Focus::Fft, ChordKey::LeftRight), Some(Chord::FftStartZero));
    assert_eq!(chord(Focus::Horizontal, ChordKey::UpDown), None);
}

#[test]
fn up_down_in_trigger_focus_is_trig_centre() {
    assert_eq!(
        chord(Focus::Trigger, ChordKey::UpDown),
        Some(Chord::TrigCentre),
        "Up+Down in Trigger focus = TrigCentre"
    );
}

#[test]
fn trigger_focus_left_changes_h_position_equal_to_hor_focus_for_repeats_0_11_21() {
    for repeat in [0u16, 11, 21] {
        for key in [Arrow::Left, Arrow::Right] {
            let mut h = Setup::default();
            let mut t = Setup::default();
            assert!(arrow(&mut h, Focus::Horizontal, key, NO_MEANS, repeat));
            assert!(
                arrow(&mut t, Focus::Trigger, key, NO_MEANS, repeat),
                "{key:?} repeat {repeat} changes h_pos"
            );
            assert_ne!(t.h_pos_ps, 0);
            assert_eq!(t.h_pos_ps, h.h_pos_ps, "{key:?} repeat {repeat}");
            assert_eq!(t, h);
        }
    }
    // same clamp: pushed to the record end both stop at the same position
    let (mut h, mut t) = (Setup::default(), Setup::default());
    while arrow(&mut h, Focus::Horizontal, Arrow::Left, NO_MEANS, 21) {}
    while arrow(&mut t, Focus::Trigger, Arrow::Left, NO_MEANS, 21) {}
    assert_eq!(t.h_pos_ps, h.h_pos_ps);
    assert_eq!(t.h_pos_ps, Window::h_range_ps(&t.acq()).0);
    // Trigger Up/Down still moves the level, not the position
    let mut u = Setup::default();
    assert!(arrow(&mut u, Focus::Trigger, Arrow::Up, NO_MEANS, 0));
    assert_eq!(u.h_pos_ps, 0);
}

// ---- the stored focus, one test per row of the focus table ----
fn fs(f: Focus) -> FocusState {
    FocusState::POWER_UP.after(match f {
        Focus::Channel(c) => FocusEvent::ChannelKey(c),
        Focus::Horizontal => FocusEvent::HorKey,
        Focus::Trigger => FocusEvent::TrigKey,
        Focus::Cursor => FocusEvent::CursorTypeSet { type_on: true },
        Focus::Fft => FocusEvent::FftSwitched(true),
    })
}

#[test]
fn focus_row_power_up_is_ch1() {
    assert_eq!(FocusState::POWER_UP.focus(), Focus::Channel(ChannelId::Ch1));
}

#[test]
fn focus_row_channel_key() {
    for from in [
        Focus::Horizontal,
        Focus::Trigger,
        Focus::Cursor,
        Focus::Fft,
        Focus::Channel(ChannelId::Ch2),
    ] {
        assert_eq!(
            fs(from).after(FocusEvent::ChannelKey(ChannelId::Ch1)).focus(),
            Focus::Channel(ChannelId::Ch1),
            "CH1 from {from:?}"
        );
        assert_eq!(
            fs(from).after(FocusEvent::ChannelKey(ChannelId::Ch2)).focus(),
            Focus::Channel(ChannelId::Ch2),
            "CH2 from {from:?}"
        );
    }
}

#[test]
fn focus_row_hor_key() {
    for from in [Focus::Channel(ChannelId::Ch2), Focus::Trigger, Focus::Cursor, Focus::Fft] {
        assert_eq!(
            fs(from).after(FocusEvent::HorKey).focus(),
            Focus::Horizontal,
            "HOR from {from:?}"
        );
    }
}

#[test]
fn focus_row_trig_key() {
    for from in [Focus::Channel(ChannelId::Ch2), Focus::Horizontal, Focus::Cursor, Focus::Fft] {
        assert_eq!(
            fs(from).after(FocusEvent::TrigKey).focus(),
            Focus::Trigger,
            "TRIG from {from:?}"
        );
    }
}

#[test]
fn focus_row_cursor_menu_opened_with_type_not_none() {
    let s = fs(Focus::Trigger).after(FocusEvent::CursorMenuOpened { type_on: true });
    assert_eq!(s.focus(), Focus::Cursor);
    // Type None: opening the menu leaves the focus alone
    let s = fs(Focus::Trigger).after(FocusEvent::CursorMenuOpened { type_on: false });
    assert_eq!(s.focus(), Focus::Trigger);
}

#[test]
fn focus_row_cursor_type_set_not_none() {
    let s = fs(Focus::Horizontal).after(FocusEvent::CursorTypeSet { type_on: true });
    assert_eq!(s.focus(), Focus::Cursor);
    assert_eq!(
        s.after(FocusEvent::CursorTypeSet { type_on: true }),
        s,
        "Type CH1 V -> Time: stays CURSOR, same before"
    );
}

#[test]
fn focus_row_cursor_type_none_returns_to_the_focus_before() {
    for before in [Focus::Channel(ChannelId::Ch2), Focus::Horizontal, Focus::Trigger] {
        let s = fs(before).after(FocusEvent::CursorTypeSet { type_on: true });
        assert_eq!(
            s.after(FocusEvent::CursorTypeSet { type_on: false }).focus(),
            before,
            "before {before:?}"
        );
    }
    // Type None while the focus is not CURSOR: unchanged
    assert_eq!(
        fs(Focus::Trigger).after(FocusEvent::CursorTypeSet { type_on: false }).focus(),
        Focus::Trigger
    );
}

#[test]
fn focus_row_fft_menu_opened_while_fft_on() {
    assert_eq!(
        fs(Focus::Channel(ChannelId::Ch1))
            .after(FocusEvent::FftMenuOpened { fft_on: true })
            .focus(),
        Focus::Fft
    );
    assert_eq!(
        fs(Focus::Channel(ChannelId::Ch1))
            .after(FocusEvent::FftMenuOpened { fft_on: false })
            .focus(),
        Focus::Channel(ChannelId::Ch1)
    );
}

#[test]
fn focus_row_fft_switched_on() {
    assert_eq!(fs(Focus::Trigger).after(FocusEvent::FftSwitched(true)).focus(), Focus::Fft);
}

#[test]
fn focus_row_fft_off_returns_to_the_focus_before() {
    for before in [Focus::Channel(ChannelId::Ch2), Focus::Horizontal, Focus::Trigger, Focus::Cursor]
    {
        let s = fs(before).after(FocusEvent::FftSwitched(true));
        assert_eq!(s.after(FocusEvent::FftSwitched(false)).focus(), before, "before {before:?}");
    }
    assert_eq!(
        fs(Focus::Trigger).after(FocusEvent::FftSwitched(false)).focus(),
        Focus::Trigger,
        "Off while not FFT"
    );
}

/// FFT on, Cursor Type on (before = FFT), FFT off, Type None must not return to the FFT focus.
#[test]
fn focus_fft_off_while_cursor_clears_the_fft_before() {
    let s = fs(Focus::Horizontal)
        .after(FocusEvent::FftSwitched(true))
        .after(FocusEvent::CursorTypeSet { type_on: true });
    assert_eq!(s.focus(), Focus::Cursor);
    assert_eq!(s.before(), Focus::Fft);
    let s = s.after(FocusEvent::FftSwitched(false));
    assert_eq!(s.focus(), Focus::Cursor, "FFT Off while CURSOR: the focus stays");
    assert_eq!(s.before(), Focus::Channel(ChannelId::Ch1), "the FFT before is gone (CH1)");
    assert_eq!(
        s.after(FocusEvent::CursorTypeSet { type_on: false }).focus(),
        Focus::Channel(ChannelId::Ch1)
    );
}

#[test]
fn focus_state_is_one_byte() {
    assert_eq!(core::mem::size_of::<FocusState>(), 1);
}

#[test]
fn arrow_in_cursor_and_fft_focus_changes_nothing() {
    let mut s = Setup::default();
    for f in [Focus::Cursor, Focus::Fft] {
        for a in [Arrow::Up, Arrow::Down, Arrow::Left, Arrow::Right] {
            assert!(!arrow(&mut s, f, a, NO_MEANS, 0), "{f:?} {a:?}");
        }
    }
}

fn fft_zoomed() -> Fft {
    Fft {
        zoom: 2,
        size: scope_core::fft::Size::K8,
        start_bin: 1000,
        ref_code: 2500,
        ..Fft::default()
    }
}

#[test]
fn fft_up_raises_the_reference_level() {
    let mut f = fft_zoomed();
    assert!(fft_arrow(&mut f, Arrow::Up, 0));
    assert_eq!(f.ref_code, 2500 + FFT_REF_STEP as u16);
    assert_eq!(f.start_bin, 1000, "only the reference moved");
    let mut top = Fft { ref_code: FFT_REF_MAX, ..f };
    assert!(!fft_arrow(&mut top, Arrow::Up, 0), "clamped at the register end");
}

#[test]
fn fft_down_lowers_the_reference_level() {
    let mut f = fft_zoomed();
    assert!(fft_arrow(&mut f, Arrow::Down, 0));
    assert_eq!(f.ref_code, 2500 - FFT_REF_STEP as u16);
    let mut f = fft_zoomed();
    assert!(fft_arrow(&mut f, Arrow::Down, 6), "held x5");
    assert_eq!(f.ref_code, 2500 - 5 * FFT_REF_STEP as u16);
    let mut bottom = Fft { ref_code: 0, ..f };
    assert!(!fft_arrow(&mut bottom, Arrow::Down, 0), "clamped at 0");
}

/// Left / Right move the left edge by two divisions, to 0 Hz and to half the sample rate at the
/// right edge; at x1 the whole spectrum is shown and nothing moves.
#[test]
fn fft_left_and_right_pan_by_two_divisions_inside_the_spectrum() {
    // 8K, x5: from bin 1000 the left edge is division 12; the last one is 50 - 12 = 38
    let mut f = fft_zoomed();
    let first = |f: &Fft| fft::columns(f).first_div();
    assert_eq!(first(&f), 12);
    for (key, repeat, want) in [
        (Arrow::Right, 0, 14),
        (Arrow::Left, 0, 12),
        (Arrow::Left, 6, 2),
        (Arrow::Left, 0, 0),
        (Arrow::Right, 0, 2),
    ] {
        assert!(fft_arrow(&mut f, key, repeat));
        assert_eq!((first(&f), f.ref_code), (want, 2500), "{key:?}");
    }
    let mut end = Fft { start_bin: u16::MAX, ..f };
    fft_arrow(&mut end, Arrow::Right, 0);
    assert_eq!(first(&end), 38);
    assert!(!fft_arrow(&mut end, Arrow::Right, 0), "half the sample rate is at the right edge");
    let mut zero = Fft { start_bin: 0, ..f };
    assert!(!fft_arrow(&mut zero, Arrow::Left, 0), "0 Hz is at the left edge");
    for key in [Arrow::Left, Arrow::Right] {
        assert!(!fft_arrow(&mut Fft { zoom: 0, ..f }, key, 0), "x1: no pan");
    }
}

/// The 16K view gives the S16K record depth and Sample acquisition (menu_choices then put_choices).
#[test]
fn fft_16k_view_gives_depth_s16k_and_sample_mode() {
    struct View(Option<Fft>);
    impl crate::command::FftView for View {
        fn fft_view(&self) -> Option<Fft> {
            self.0
        }
        fn set_fft_view(&mut self, view: &Fft) {
            self.0 = Some(*view);
        }
        fn depth(&self) -> Option<Depth> {
            None
        }
    }
    for (size, depth) in
        [(scope_core::fft::Size::K16, Depth::S16K), (scope_core::fft::Size::K8, Depth::S8K)]
    {
        let view = View(Some(Fft { on: true, size, ..Fft::default() }));
        let mut c = menu_choices(&scope_core::user::UserSettings::new(), &view);
        c.menu.mode = AcqMode::Peak;
        let mut s = Setup::default();
        scope_core::user::put_choices(&mut s, &c);
        assert_eq!((s.depth, s.mode), (depth, AcqMode::Sample), "{size:?}");
    }
}

#[test]
fn fft_up_down_chord_sets_the_reference_level_to_default() {
    let mut f = fft_zoomed();
    assert!(fft_ref_to_default(&mut f));
    assert_eq!(f.ref_code, Fft::default().ref_code);
    assert_eq!(f.start_bin, 1000, "start stays");
    assert!(!fft_ref_to_default(&mut f), "already default");
}

/// Up+Down in the linear unit returns to the linear default (the window's 0 dBFS code), not the dB
/// 0 (every column at or above the reference = full scale: a flat line on the top row). A tone
/// column and the floor draw on different rows after the chord.
#[test]
fn fft_up_down_chord_in_linear_leaves_a_trace() {
    use scope_core::fft::Window as Win;
    use scope_core::fft_view::row;
    for win in [Win::Rect, Win::Hann, Win::FlatTop] {
        let mut f = Fft { on: true, window: win, ..Fft::default() }
            .with_unit(scope_core::fft::Unit::Linear);
        assert!(fft_arrow(&mut f, Arrow::Up, 0));
        assert!(fft_ref_to_default(&mut f));
        assert_eq!(f.ref_code, f.default_ref(), "{win:?}");
        assert_eq!(
            f.ref_code,
            Fft { window: win, ..Fft::default() }.with_unit(scope_core::fft::Unit::Linear).ref_code,
            "{win:?}: the with_unit default"
        );
        assert!(f.ref_code > 0, "{win:?}: not the dB 0");
        let zero = i32::from(fft::ZERO_DBFS_CODE);
        // -6 dBFS tone, -36 dBFS floor
        let (tone, floor) = (row(zero - 64 * 2, &f), row(zero - 64 * 12, &f));
        assert!(tone > floor + 50, "{win:?}: tone row {tone} vs floor row {floor}");
        assert!(tone < 99, "{win:?}: the tone below the top row");
    }
}

#[test]
fn fft_left_right_chord_sets_the_start_to_zero_hz() {
    let mut f = fft_zoomed();
    assert!(fft_start_to_zero(&mut f));
    assert_eq!(f.start_bin, 0);
    assert_eq!(f.ref_code, 2500, "reference stays");
    assert!(!fft_start_to_zero(&mut f), "already 0 Hz");
}
