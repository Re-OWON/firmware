//! Host tests of fpgamap: the SCPI screen read-out has the points of the picture, of a running
//! record and of a held one that is looked at closer; it waits for the first picture of a held one.
use super::*;
use crate::acquire::Acquire;
use crate::screen_wait::ScreenWait;
use crate::take_run::{Arena, Outcome, RunReads, RunRecord, TakeRunBufs, TakeRunner};
use fpga_model::{Fmt, Record};
use scope_core::acq::{Depth, Sweep};
use scope_core::channel::ChannelId;
use scope_core::readout::{Holder, ReadOut};
use scope_core::setup::{Setup, display_window};
use scope_core::spans::{ColumnSpans, EMPTY, SPAN_COLS, Style};
use scope_core::timebase::Tb;
use scope_core::window::{Mode, SCREEN_POINTS};

/// A finished Single record at 2 ms/div: 32K of both channels or 64K of CH1.
fn setup(depth: Depth) -> Setup {
    let mut s = Setup { depth, tb: Tb::Ms2, sweep: Sweep::Single, ..Setup::default() };
    s.ch[0].on = true;
    s.ch[1].on = depth == Depth::K32;
    s
}

/// The record of `s`: a sine of 9.3 samples that crosses the trigger level 0.4 samples before the
/// trigger sample; CH2 is its negative. `stopped` = STOPPED of the status: 0 while the acquisition
/// runs.
fn sine(s: &Setup, stopped: u16) -> RegFile<Take> {
    let d = s.acq().derive();
    let trig = d.trig_sample as usize;
    let at = |k: usize| {
        let x = (k as f64 - trig as f64 + 0.4) / 9.3;
        (60.0 * (std::f64::consts::TAU * x).sin()).round() as i8
    };
    let x: Vec<i8> = (0..s.depth.samples() as usize).map(at).collect();
    let negative: Vec<i8> = x.iter().map(|v| -v).collect();
    let (fmt, other): (_, &[i8]) =
        if d.regs.single() { (Fmt::Single, &[]) } else { (Fmt::Dual, &negative) };
    let trigger = Some((trig / fmt.per_elem(), 0));
    let record = Record::new(fmt, d.regs.ring_log2(), 100, [&x, other], trigger);
    RegFile::with(Take::held(vec![record], stopped | regs::status::DONE_ANY))
}

/// Draws the picture of the held record of `engine` at `s` to its end.
fn draw(run: &mut TakeRunner, b: &mut RegFile<Take>, s: &Setup, engine: &Acquire) {
    let rec = engine.record();
    let record = RunRecord { setup: Some(s), view: rec };
    run.start(&mut *b, record, RunReads::default(), 0, Holder::TakeRun).expect("a run");
    for _ in 0..10_000 {
        if !run.active() {
            break;
        }
        run.poll(b, Some(s), 0, rec, &mut ());
    }
    assert!(matches!(run.outcome(), Outcome::Spans { .. }), "the run ends with spans");
}

/// `codes` are the points of the INTERP picture `run` has drawn of `ch`: the codes 2j and 2j + 1
/// are point j.
fn assert_picture(codes: &[i8], run: &TakeRunner, mode: Mode, ch: ChannelId, what: &str) {
    assert_eq!(codes.len(), SCREEN_POINTS, "{what}");
    let mut spans = [EMPTY; SPAN_COLS];
    let y = scope_core::window::Render::default().y[ch.index()];
    let mut lane = ColumnSpans::new(&mut spans, y, Style::of(mode), 300, (0, 0));
    for pair in codes.chunks(2) {
        assert_eq!(pair[0], pair[1], "{what}");
        lane.push(pair[0]);
    }
    assert!(spans == run.spans()[ch.index()], "{what}: not the picture");
}

/// A host that reads a running scope at 5 ns/div gets the curve on the screen, of the trigger
/// source and of the other channel: the crossing lies between two samples, so points from the
/// nominal place stand up to a sample (40 columns) beside it. Coupling AC: the level counts from
/// the running mean, which the read-out needs too.
#[test]
fn running_read_out_has_the_points_of_the_picture() {
    use scope_core::acq::Slope;
    for (source, slope) in [(ChannelId::Ch1, Slope::Rising), (ChannelId::Ch2, Slope::Falling)] {
        for trig_ac in [false, true] {
            let mut s = Setup { depth: Depth::K4, tb: Tb::Ns5, ..Setup::default() };
            (s.trig_source, s.slope, s.trig_ac) = (source, slope, trig_ac);
            s.trig_level_px = 0;
            s.ch[0].on = true;
            s.ch[1].on = true;
            let mut b = sine(&s, 0);
            let engine = Acquire::new();
            let mut arena = vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4];
            let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
            let (mut bufs, readout) = (Box::new(TakeRunBufs::new()), ReadOut::new());
            let mut run = TakeRunner::new(arena, &mut bufs, &readout, || 0);
            draw(&mut run, &mut b, &s, &engine);
            let (rec, mut wait) = (engine.record(), ScreenWait::new());
            let mode = display_window(&s, &rec).mode;
            assert!(matches!(mode, Mode::Interp(_)));
            for ch in ChannelId::BOTH {
                wait.start(&mut b, Some(&s), rec, 0, ch, &readout);
                let codes = wait.poll(&mut b, Some(&s), rec, 1, None).flatten().expect("codes");
                let what = format!("source {source:?} AC {trig_ac}, {ch:?}");
                assert_picture(codes, &run, mode, ch, &what);
                wait.reply_done();
            }
        }
    }
}

/// A host that reads a stopped record at a finer time base gets the curve on the screen: the codes
/// 2j and 2j + 1 are point j of the picture, at every such time base, in the middle and at both
/// ends of the pan range, where a read-out from the nominal place repeats an end sample.
#[test]
fn held_read_out_has_the_points_of_the_picture() {
    for depth in [Depth::K32, Depth::K64] {
        let taken = setup(depth);
        let mut b = sine(&taken, regs::status::STOPPED);
        let mut views = 0;
        for tb in Tb::ALL.into_iter().filter(|&tb| tb < taken.tb) {
            let mut engine = Acquire::new();
            if !engine.view(&mut b, &taken, tb)
                || !matches!(display_window(&taken, &engine.record()).mode, Mode::Interp(_))
            {
                continue;
            }
            views += 1;
            let mut arena = vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4];
            let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
            let (mut bufs, readout) = (Box::new(TakeRunBufs::new()), ReadOut::new());
            let mut run = TakeRunner::new(arena, &mut bufs, &readout, || 0);
            for far in [0, i64::MAX / 4, -i64::MAX / 4] {
                let mut s = Setup { h_pos_ps: far, ..taken };
                s.h_pos_ps = engine.pan(&mut b, &taken, &s).expect("a held record pans");
                draw(&mut run, &mut b, &s, &engine);
                let (rec, mut wait) = (engine.record(), ScreenWait::new());
                for ch in ChannelId::BOTH.into_iter().filter(|ch| s.ch[ch.index()].on) {
                    let what = format!("{depth:?} at {} {far} {ch:?}", tb.label());
                    wait.start(&mut b, Some(&s), rec, 0, ch, &readout);
                    let codes = wait.poll(&mut b, Some(&s), rec, 1, run.held_trace(&s, &rec));
                    let codes = codes.flatten().expect("codes");
                    assert_picture(codes, &run, display_window(&s, &rec).mode, ch, &what);
                    wait.reply_done();
                }
            }
        }
        assert!(views > 3, "{depth:?}: {views} time bases");
    }
}

/// The read-out of CH1 of the held record `taken` at 1 us/div that no picture was drawn of. A
/// query of the held record waits at once, one of a Single record still running (`held` false) from
/// its READY on; `draws` = the take run draws the picture meanwhile, else the wait ends at the
/// READY deadline.
fn read_before_the_picture(taken: &Setup, held: bool, draws: bool) {
    let mut b = sine(taken, regs::status::STOPPED);
    let mut engine = Acquire::new();
    assert!(engine.view(&mut b, taken, Tb::Us1), "the record can be looked at");
    let (s, rec, ch) = (Some(taken), engine.record(), ChannelId::Ch1);
    let mut arena = vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4];
    let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
    let (mut bufs, readout) = (Box::new(TakeRunBufs::new()), ReadOut::new());
    let mut run = TakeRunner::new(arena, &mut bufs, &readout, || 0);
    let mut wait = ScreenWait::new();
    let trace = run.held_trace(taken, &rec);
    assert!(trace.is_some_and(|t| t.crossing.is_none()), "no picture yet");
    if held {
        assert!(wait.wait_for_picture(&mut b, s, rec, 5, ch, trace));
    } else {
        assert!(!wait.wait_for_picture(&mut b, s, rec, 0, ch, None));
        wait.start(&mut b, s, rec, 0, ch, &readout);
        assert_eq!(wait.poll(&mut b, s, rec, 5, trace), None, "held at its READY");
    }
    assert!(!readout.is_held(Holder::Screen), "the take run can read");
    let limit = 5 + taken.acq().ready_deadline_ms();
    assert_eq!(wait.take_due(s, rec, limit - 1, trace), None);
    assert_eq!(wait.poll(&mut b, s, rec, limit - 1, trace), None);
    let at = if draws { 6 } else { limit };
    if draws {
        draw(&mut run, &mut b, taken, &engine);
    }
    let trace = run.held_trace(taken, &rec);
    assert_eq!(trace.is_some_and(|t| t.crossing.is_some()), draws);
    assert_eq!(wait.take_due(s, rec, at, trace), Some(ch));
    wait.start(&mut b, s, rec, at, ch, &readout);
    let codes = wait.poll(&mut b, s, rec, at, trace).flatten().expect("codes");
    assert_eq!(codes.len(), SCREEN_POINTS);
}

/// A host that changes the time base of a stopped record and reads it in one message, or reads a
/// Single record that has just finished, gets the picture: read at once, the curve would stand
/// beside the one on the screen. Without a picture it gets its answer at the time limit.
#[test]
fn a_read_out_waits_for_the_first_picture_of_the_held_record() {
    for held in [true, false] {
        for draws in [true, false] {
            read_before_the_picture(&setup(Depth::K32), held, draws);
        }
    }
}
