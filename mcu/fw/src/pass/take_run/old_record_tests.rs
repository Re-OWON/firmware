//! A stop before the first record of a changed setup: the FPGA still answers a take with the record
//! made before the change. Read under the new setup its values are wrong (V/div: by the ratio of
//! the ranges, time base: the frequency).
use crate::console_cmd::host_harness::{Harness, drive_with};
use app::command::Command;
use fpgamap::Bus;
use fpgamap::regs::{self, addr, events::RECORD_DONE, status};
use scope_core::acq::Sweep;
use scope_core::setup::Setup;
use scope_core::timebase::Tb;

/// Passes in which the take loop starts a run, also after a failed one (`LOOP_RETRY_MS`).
const PASSES: u32 = 200;

fn answer(h: &mut Harness, status: u16, events: u16) {
    let rows = &mut h.s.hw.fpga.ungated().0.rows;
    rows.answer(addr::STATUS, status);
    rows.answer(addr::EVENTS, events);
}

fn apply(h: &mut Harness, c: Command<'_>) {
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    app.apply(c, &mut ports).expect("applied");
}

fn change(h: &mut Harness, f: impl FnOnce(&mut Setup)) {
    let mut setup = *h.s.acq.app.user();
    f(&mut setup);
    apply(h, Command::SetUser(setup));
    h.passes(1);
}

/// A running Normal acquisition without a record.
fn normal() -> Harness {
    let mut h = Harness::boot(drive_with(&[]));
    answer(&mut h, 0, 0);
    change(&mut h, |s| s.sweep = Sweep::Normal);
    h
}

/// The running acquisition finishes a record; one pass sees the event.
fn record(h: &mut Harness) {
    answer(h, status::DONE_ANY, RECORD_DONE);
    h.passes(1);
    answer(h, status::DONE_ANY, 0);
}

/// RUN/STOP, then the takes of the stopped scope.
fn takes_after_stop(h: &mut Harness) -> usize {
    let done = h.s.hw.fpga.ungated().0.read_row(regs::STATUS) & status::DONE_ANY;
    apply(h, Command::RunStop { stop: true });
    takes_when_stopped(h, done)
}

fn takes_when_stopped(h: &mut Harness, done: u16) -> usize {
    answer(h, status::STOPPED | done, 0);
    h.s.hw.fpga.ungated().0.clear_log();
    h.passes(PASSES);
    h.s.hw.fpga.ungated().0.writes_to(addr::CMD_TAKE)
}

#[test]
fn a_stop_after_a_changed_range_reads_no_record_of_the_old_range() {
    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.ch[0].range += 1);
    assert_eq!(takes_after_stop(&mut h), 0);
}

#[test]
fn a_stop_after_a_changed_time_base_reads_no_record_of_the_old_one() {
    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.tb = if s.tb == Tb::Ms1 { Tb::Us500 } else { Tb::Ms1 });
    assert_eq!(takes_after_stop(&mut h), 0);
}

/// One channel or two of the same depth: the same two rings, so the FPGA keeps the old record.
#[test]
fn a_stop_after_a_channel_switched_off_reads_no_record_of_both() {
    let mut h = normal();
    change(&mut h, |s| (s.ch[0].on, s.ch[1].on) = (true, true));
    record(&mut h);
    let rings = |h: &Harness| h.s.acq.app.user().acq().derive().regs.ring_log2();
    let before = rings(&h);
    change(&mut h, |s| s.ch[1].on = false);
    assert_eq!(rings(&h), before);
    assert_eq!(takes_after_stop(&mut h), 0);
}

/// A saved picture stops the recorder of a scope that runs for the user.
#[test]
fn a_screenshot_after_a_changed_range_reads_no_record_of_the_old_range() {
    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.ch[0].range += 1);
    let setup = *h.s.acq.app.user();
    h.s.acq.acquire.engine.shot_hold(&mut h.s.hw.fpga, Some(&setup));
    assert!(h.s.acq.acquire.engine.record().shot_hold);
    assert_eq!(takes_when_stopped(&mut h, status::DONE_ANY), 0);
}

#[test]
fn a_stop_reads_the_record_that_fits_the_setup() {
    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.trig_level_px += 10);
    assert!(takes_after_stop(&mut h) > 0, "another trigger level");

    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.ch[0].range += 1);
    change(&mut h, |s| s.ch[0].range -= 1);
    assert!(takes_after_stop(&mut h) > 0, "back at the range of the record");

    let mut h = normal();
    record(&mut h);
    change(&mut h, |s| s.ch[0].range += 1);
    record(&mut h);
    assert!(takes_after_stop(&mut h) > 0, "a record of the new range");
}

#[test]
fn a_stop_without_any_record_starts_no_take() {
    assert_eq!(takes_after_stop(&mut normal()), 0);
}
