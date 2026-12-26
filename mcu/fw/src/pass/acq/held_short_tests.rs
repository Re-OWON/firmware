//! Host test (FWHOST harness + the fpga-model FIFO): the FFT view switched on over a held 4K / 8K
//! record. The state (menu, RUN/STOP key, `FFT 1`, loop passes) is the fw's; the harness bus holds
//! no record, so the runs are started on a model bus of the held record with the options the loop's
//! own start builds (`loop_fft_take`, `decode_want` + `run_take`).
use super::*;
use crate::console_cmd::host_harness::Harness;
use crate::pass::take_run::decode_want;
use app::command::Command;
use fpgamap::take_run::{Outcome, RunReads, RunRecord};
use scope_core::decode::menu::{DEFAULT, DecodeItem};
use scope_core::readout::Holder;
use scope_core::setup::Setup;
use scope_core::user::Setting;

type Model = fpga_model::RegFile<fpga_model::Take>;

/// The refusal text of a loop start whose take is longer than the record (fpgamap run_start.rs).
const SHORT: &str = "record shorter than the FFT";
/// Menu Record length options below the FFT sizes.
const LENGTH_4K: u8 = 0;
const LENGTH_8K: u8 = 1;

/// The harness bus says stopped, the menu has the record length, UART decode on and the trigger
/// mode (`single`: Single), the RUN/STOP key holds the record, the FFT view goes on.
fn held_then_fft(length: u8, single: bool) -> Harness {
    let mut h = Harness::boot(crate::test_drive::drive());
    // Trigger > Type: Auto, Normal, Single
    if single {
        for key in ["KEY TRIGGER", "KEY F3", "KEY F3", "KEY RETURN"] {
            assert!(h.line(key).starts_with(key));
        }
    }
    {
        let acq = &mut *h.s.acq;
        let mut v = acq.app.settings().values();
        v[Setting::RecordLength as usize] = length;
        let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(Command::MenuValues(&v), &mut ports), Ok(true));
        let on = Command::SetDecode(DecodeItem::Decode.put(DEFAULT, 1));
        assert!(app.apply(on, &mut ports).is_ok());
    }
    // the menu's choices reach the user's setup and the running record restarts with them, as a
    // menu key does (pass::boot apply_menu, pass::keys fft_view_apply)
    {
        let acq = &mut *h.s.acq;
        let means = acq.acquire.engine.trig_means();
        acq.app.menu_apply(&acq.take_run, means);
        let (app, mut ports) = acq.app_view(&mut h.s.hw.fpga);
        app.restart_with(&mut ports);
    }
    // the bus ran until now, so the record length restarted the run with its depth; now the bus
    // says stopped (a finished record)
    h.passes(300);
    h.s.hw.fpga.ungated().0.rows.answer(
        fpgamap::regs::STATUS.addr(),
        fpgamap::regs::status::STOPPED | fpgamap::regs::status::DONE_ANY,
    );
    // a Single holds its record by itself once the bus says stopped (fpgamap start.rs `held`)
    // a Single is armed by RUN (STOP, RUN: the start arms the menu's sweep), then the bus says it
    // finished; a held record is the key's STOP
    for _ in 0..if single { 2 } else { 1 } {
        assert!(h.line("KEY RUNSTOP").starts_with("KEY RUNSTOP"));
    }
    assert!(h.line("FFT 1").starts_with("FFT on"));
    h.passes(300);
    h
}

/// A held record of `setup`: the codes of a ring as the harness's setup would write them.
fn model(setup: &Setup) -> Model {
    let acq = setup.acq();
    let n = acq.derive().regs.ring_log2();
    let lane = |l: usize| -> Vec<i8> {
        (0..fpga_model::Record::capacity(fpga_model::Fmt::Dual, n))
            .map(|k| (((k * 3 + l * 17) % 120) as i32 - 60) as i8)
            .collect()
    };
    let (a, b) = (lane(0), lane(1));
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        n,
        0,
        [&a, &b],
        Some((acq.derive().trig_sample as usize, 0)),
    );
    fpga_model::RegFile::with(fpga_model::Take::held(
        vec![record],
        fpgamap::regs::status::STOPPED | fpgamap::regs::status::DONE_ANY,
    ))
}

/// One loop start as `loop_start` makes it (the FFT take, the job's decode read) on `m` and its run
/// to the end; the start's result.
fn loop_run(acq: &mut AcqState, m: &mut Model, setup: &Setup) -> Result<bool, &'static str> {
    let rec = acq.acquire.engine.record();
    let want = decode_want(&mut *m, acq);
    let decode = acq.decode.run_take(want.ok(), 0);
    let started = acq.take_run.start(
        &mut *m,
        RunRecord { setup: Some(setup), held: true, view: rec },
        RunReads { fft: loop_fft_take(acq), may_keep: decode.is_some(), defer: false, decode },
        0,
        Holder::TakeLoop,
    );
    let mut steps = 0;
    while acq.take_run.active() {
        if acq.take_run.compute_pending() {
            acq.take_run.compute_step(Some(setup));
        } else {
            acq.take_run.poll(&mut *m, Some(setup), 0, rec, &mut *acq.decode);
        }
        steps += 1;
        assert!(steps < 200_000);
    }
    started
}

/// Menu 4K and 8K, FFT off, a held record (RUN/STOP; a Single the same), then the FFT view on: the
/// loop's first run carries the 8K FFT take of the padded record, the next two keep that result
/// and carry the decode reads; a move of the horizontal position moves the window; RUN then gives
/// the FFT depth and a run with the FFT take.
#[test]
fn the_fft_view_over_a_held_short_record_keeps_the_runs() {
    for (length, samples) in [(LENGTH_4K, 4000), (LENGTH_8K, 8000)] {
        for single in [false, true] {
            let what = format!("{samples} samples, single {single}");
            let mut h = held_then_fft(length, single);
            let acq = &mut *h.s.acq;
            let setup = acq.app.acq_setup().expect("the held record's setup");
            assert_eq!(setup.depth.samples(), samples, "{what}: the held record stays");
            assert!(acq.take_run.fft_view_cfg().is_some_and(|v| v.on), "{what}: the view is on");
            let take = loop_fft_take(acq).expect("the FFT take of a short record").take;
            assert_eq!(take.size, scope_core::take::FftSize::K8, "{what}: the 8K take");
            assert_ne!(acq.take_loop.counts().last_fail, Some(SHORT), "{what}: no short refusal");
            // each run: display and measure reads and an FFT result; the decode job reaches Done
            let mut m = model(&setup);
            let mut phases = Vec::new();
            for carries_fft in [true, false, false] {
                m.clear_log();
                assert_eq!(loop_run(acq, &mut m, &setup), Ok(carries_fft), "{what}");
                assert!(matches!(acq.take_run.outcome(), Outcome::Spans { .. }), "{what}");
                assert!(acq.take_run.fft().is_some(), "{what}: an FFT result");
                assert!(m.reads_of(fpgamap::regs::addr::RECORD_FIFO) > 0, "{what}: reads");
                phases.push(acq.decode.phase());
            }
            assert_eq!(phases.last(), Some(&scope_core::decode::job::Phase::Done), "{what}");
            // the horizontal position moves the display window of the held record
            let (was, at) = (
                setup.h_pos_ps,
                scope_core::setup::display_window(&setup, &acq.acquire.engine.record()),
            );
            for key in ["KEY HOR", "KEY RIGHT"] {
                assert!(h.line(key).starts_with(key), "{what}: {key}");
            }
            h.passes(50);
            let acq = &mut *h.s.acq;
            let moved = acq.app.acq_setup().expect("setup");
            let to = scope_core::setup::display_window(&moved, &acq.acquire.engine.record());
            assert!(moved.h_pos_ps != was && to != at, "{what}: h_pos {was} -> {}", moved.h_pos_ps);
            assert_eq!(moved.depth.samples(), samples, "{what}: still the held record");
            // RUN: the FFT depth, and a run that carries the FFT take
            assert!(h.line("KEY RUNSTOP").starts_with("KEY RUNSTOP"));
            h.passes(300);
            let acq = &mut *h.s.acq;
            let run = acq.app.acq_setup().expect("the running setup");
            assert!(run.depth.samples() >= 8192, "{what}: {:?}", run.depth);
            assert!(loop_fft_take(acq).is_some(), "{what}: the FFT take after RUN");
            let mut m = model(&run);
            assert!(loop_run(acq, &mut m, &run).is_ok(), "{what}: the FFT run starts");
            assert!(matches!(acq.take_run.outcome(), Outcome::Spans { .. }), "{what}");
            assert!(acq.take_run.fft().is_some(), "{what}: the run carries the FFT");
        }
    }
}
