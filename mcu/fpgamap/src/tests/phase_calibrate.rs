//! Host tests of fpgamap: capture phase scan, check and centring on the unit-eye model (`Eye`,
//! tests.rs).
use super::*;
use scope_core::channel::ChannelId::{Ch1, Ch2};

#[test]
fn phase_calibrate_settled() {
    needs_phase_stepper!();
    // clean runs 2..29 (28) and 35..59 (25): centre 15
    let mut e = eye(0, 0);
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(15)
    );
    // settle (`SETTLED_RUN` records) + 2 per phase
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}

#[test]
fn phase_calibrate_takes_the_window_after_lane_a_when_it_is_the_shorter() {
    needs_phase_stepper!();
    // lane b's zone at 24..=26: runs 2..23 (22 steps, after lane a's zone 60..1) and 27..59 (33
    // steps). The longest-run rule took 43 (the window that draws CH2 one ADC sample ahead of CH1
    // on the unit); the scan takes 12, with the records of the default scan: the lanes' side costs
    // no record
    let mut e = eye(0, 0);
    e.zone_b = 24..=26;
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(12)
    );
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // lane b's zone not visible at all: the run after lane a's zone (2..59), centre 30
    let mut e = eye(0, 0);
    e.zone_b = 100..=100;
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(30)
    );
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}

#[test]
fn phase_calibrate_waits_for_the_lanes_to_flip() {
    needs_phase_stepper!();
    // After a slot switch CH2 does not flip for a while. Without the settle wait its zone 30..34
    // stays invisible and the run 2..59 gives 30, next to it.
    let mut e = eye(0, 50);
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(15)
    );
    assert_eq!(e.records, 50 + phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // a short dropout during the scan is retried
    let mut e = eye(40, 42);
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(15)
    );
}

#[test]
fn phase_check_judges_a_stored_phase() {
    needs_phase_stepper!();
    // a stored phase whose +-CHECK_MARGIN neighbours are inside the clean run = Clean; the phase or
    // a neighbour in CH1's zone (60..63, 0..1) or CH2's (30..34) = Glitch; settle + 3 x (discard +
    // 1 judged record) when clean (the unit eye flips both ways per record)
    let mut t = phase::Trace::default();
    let check = |e: &mut Eye, p: u8, t: &mut phase::Trace| {
        phase::check_logged(
            e,
            &mut test_claim(Scan),
            phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
            &mut || {},
            scan_ctx(10, t, None, &mut |_, _| {}),
            p,
        )
    };
    let mut e = eye(0, 0);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Clean);
    assert_eq!((e.records, t.attempts, t.void_phase), (phase::SETTLED_RUN + 6, 1, None));
    // 0, 62, 32, 33: the phase glitches; 6 (-8 = 62), 24 (+8 = 32), 40 (-8 = 32): only a margin
    // neighbour does
    for p in [0, 62, 32, 64 + 33, 6, 24, 40] {
        let mut e = eye(0, 0);
        assert_eq!(check(&mut e, p, &mut t), phase::Check::Glitch, "phase {p}");
    }
    // never settles (fresh configuration, input off GND): no verdict, bounded by SETTLE_RECORDS
    let mut e = eye(0, u32::MAX);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert_eq!(
        (e.records, t.settle_records, t.void_phase),
        (phase::SETTLE_RECORDS, phase::SETTLE_RECORDS, None)
    );
    // settles, then lane b stops flipping at the phase: no verdict after RETRIES judged records,
    // the phase named
    let stop = phase::SETTLED_RUN + 1;
    let mut e = eye(stop, u32::MAX);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert_eq!((e.records, t.void_phase), (stop + phase::RETRIES, Some(12)));
    // READY never comes: no verdict
    let mut e = eye(0, 0);
    e.ready = false;
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert!(t.no_ready);
}

/// A lane stuck on one sign proves nothing, whichever sign: lane b all negative (below the flip)
/// after the settle gives no verdict at the judged phase, as all-positive does.
#[test]
fn phase_check_lane_stuck_negative_is_unproven() {
    needs_phase_stepper!();
    let mut t = phase::Trace::default();
    let stop = phase::SETTLED_RUN + 1;
    let mut e = eye(stop, u32::MAX);
    e.unsettled_negative = true;
    let verdict = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
        &mut || {},
        scan_ctx(10, &mut t, None, &mut |_, _| {}),
        12,
    );
    assert_eq!(verdict, phase::Check::Unproven);
    assert_eq!((e.records, t.void_phase), (stop + phase::RETRIES, Some(12)));
}

/// The phase that gave no verdict is reported inside 0..PERIOD: the stored phase 60 judges 60, 52
/// and 4 (= 60 + 8 wrapped, no bad zone of lane a);
/// lane b stops flipping before the third.
#[test]
fn phase_check_void_phase_wraps_past_the_period() {
    let mut t = phase::Trace::default();
    // phase q_k: discarded record SR + 2k, judged SR + 2k + 1
    let mut e = eye(phase::SETTLED_RUN + 5, u32::MAX);
    e.zone_a = false;
    let verdict = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
        &mut || {},
        scan_ctx(10, &mut t, None, &mut |_, _| {}),
        60,
    );
    assert_eq!(verdict, phase::Check::Unproven);
    assert_eq!(t.void_phase, Some(4));
}

#[test]
fn phase_calibrate_unsettled_is_bounded() {
    needs_phase_stepper!();
    // never flips: one attempt ends after SETTLE_RECORDS; a settle timeout is not retried (it would
    // repeat)
    let mut e = eye(0, u32::MAX);
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Unsettled
    );
    assert_eq!(e.records, phase::SETTLE_RECORDS);
    // stops flipping mid-scan: the attempt is void after RETRIES, the rest of its phases are not
    // measured; the retry then times out in its settle wait records 0..SETTLED_RUN-1 settle, phase
    // p = SR + 2p (discarded), SR + 2p + 1 judged
    let stop = phase::SETTLED_RUN + 2 * 8 + 1;
    let mut e = eye(stop, u32::MAX);
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Unsettled
    );
    assert_eq!(e.records, stop + phase::RETRIES + phase::SETTLE_RECORDS);
}

#[test]
fn phase_calibrate_trace_names_the_failing_stage() {
    needs_phase_stepper!();
    // PHASE? reports how the scan went
    let mut t = phase::Trace::default();
    let mut e = eye(0, 50);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::Centre(15)
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: 50 + phase::SETTLED_RUN,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // never flips: the settle wait times out after `SETTLE_RECORDS`, one attempt (`attempts: 1`)
    let mut e = eye(0, u32::MAX);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: phase::SETTLE_RECORDS,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // stops flipping at phase 8's judged record: attempt 1 void, 2 times out in the settle wait
    let mut e = eye(phase::SETTLED_RUN + 2 * 8 + 1, u32::MAX);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 2,
            settle_records: phase::SETTLE_RECORDS,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // a void scan whose retry settles and finds the centre: the trace shows attempt 2, no void
    let mut e =
        eye(phase::SETTLED_RUN + 2 * 8 + 1, phase::SETTLED_RUN + 2 * 8 + 1 + phase::RETRIES + 5);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::Centre(15)
    );
    assert_eq!(t.attempts, 2);
    assert_eq!(t.void_phase, None);
}

/// PHASE? after a scan without READY and after a scan the total budget ended (the first four
/// traces: `phase_calibrate_trace_names_the_failing_stage`).
#[test]
fn phase_calibrate_trace_names_no_ready_and_the_budget_out() {
    let mut t = phase::Trace::default();
    // no READY: one record, no retry (only a voided scan is retried); the trace says noready
    let mut e = eye(0, 0);
    e.ready = false;
    let mut waits = 0;
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || waits += 1, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!((e.records, waits), (1, 10));
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: 1,
            no_ready: true,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // slow records (READY after 7 polls each, like forced records without trigger edges): the total
    // budget ends the calibrate (watchdog bound), not the record count
    let mut e = eye(0, u32::MAX);
    e.ready_after = 7;
    let mut waits = 0u32;
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, 100, &mut || waits += 1, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(waits, 100);
    assert!(t.budget_out && t.no_ready && t.attempts == 1);
}

/// The budget ends inside the phase loop: the attempt is voided at that phase and no second attempt
/// runs on the empty budget (READY never failed: no_ready stays false).
#[test]
fn phase_calibrate_budget_out_in_the_phase_loop_voids_without_a_second_attempt() {
    let mut e = eye(0, 0);
    e.ready_after = 1;
    let mut t = phase::Trace::default();
    let budget = phase::SETTLED_RUN + 3;
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, budget, &mut || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert!(t.budget_out && !t.no_ready && t.attempts == 1 && t.void_phase.is_some(), "{t:?}");
}

#[test]
fn phase_calibrate_low_duty_lane_is_judged_over_records() {
    needs_phase_stepper!();
    // device: CH2 at GND shows 7..80 negative samples of 512 per record (14..160 of 1024 by the old
    // double count).
    // Records alternating 20 / 40 negative (a flipping word = one negative sample) dip under
    // MIN_SIGN (32) one by one but flip on: the summed records find the unit-eye centre.
    let mut e = eye(0, 0);
    e.b_flips = Some(|r| if r % 2 == 0 { 20 } else { 40 });
    let mut t = phase::Trace::default();
    let mut log: Vec<(u8, [u16; 2])> = Vec::new();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        &mut || {},
        scan_ctx(10, &mut t, None, &mut |p, r| log.push((p, r.negative))),
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.attempts, t.settle_records, t.void_phase), (1, phase::SETTLED_RUN, None));
    assert!(log.iter().any(|&(_, n)| n[1] == 20) && log.iter().any(|&(_, n)| n[1] == 40));
    // a lane with 1 negative sample per record (SETTLE_SIGN is 2) does not flip enough to settle:
    // no scan on it
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 1);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(t.settle_records, phase::SETTLE_RECORDS);
}

#[test]
fn phase_centre_moves_a_lane_onto_the_flip() {
    needs_phase_stepper!();
    // lane b at 2 negative samples per record (2 flipping words) at the scan setup's DAC 1000;
    // every DAC code lower adds 20 flipping words (span 3000: 20 DAC codes per code of trace).
    // Centring trims it down until >= 20 % of the 512 samples are negative (CENTRED 103); lane a
    // (256) is left alone; the scan then finds the unit-eye centre in one attempt.
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    assert_eq!(
        (ofs.trimmed(Ch2, -1000), ofs.trimmed(Ch2, 500), ofs.trimmed(Ch1, 0)),
        (980, 1010, 2000)
    );
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 2);
    e.b_by_dac = Some(|d| (2 + 20 * u32::from(1000 - d.min(1000))).min(256));
    let mut t = phase::Trace::default();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        &mut || {},
        scan_ctx(10, &mut t, Some(&ofs), &mut |_, _| {}),
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.attempts, t.void_phase, t.trim_milli[0]), (1, None, 0));
    assert!(t.trim_milli[1] <= -500 && t.centre_steps >= 1, "{t:?}");
    let d = ofs.trimmed(Ch2, t.trim_milli[1]);
    assert!((2 + 20 * u32::from(1000 - d)) >= phase::CENTRED, "dac {d}");
    // without centring the same lane never settles (1 negative sample per record < SETTLE_SIGN)
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 1);
    assert_eq!(
        phase::calibrate(
            &mut e,
            &mut test_claim(Scan),
            u32::MAX,
            &mut || {},
            scan_ctx(10, &mut t, None, &mut |_, _| {})
        ),
        phase::Scan::Unsettled
    );
    // a lane whose trace sits below the flip (all negative) is moved up
    let mut e = eye(0, 0);
    e.b_by_dac = Some(|d| if d >= 1010 { 256 } else { 512 });
    e.ofs_b = Some(1000);
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        &mut || {},
        scan_ctx(10, &mut t, Some(&ofs), &mut |_, _| {}),
    );
    // the centre is the one of the clean runs, CH1 stays untrimmed, CH2's trim moves up until its
    // DAC (1010 on) reads the flip
    assert_eq!(scan, phase::Scan::Centre(15), "{t:?}");
    assert_eq!((t.attempts, t.void_phase, t.trim_milli[0]), (1, None, 0), "{t:?}");
    assert!(t.trim_milli[1] >= 500 && t.centre_steps >= 1, "{t:?} {scan:?}");
    let d = ofs.trimmed(Ch2, t.trim_milli[1]);
    assert!(d >= 1010, "dac {d}");
}

/// Overshoot of the centring: DAC 1000 reads all positive, 990 all negative, 995 half and half. The
/// first step (-500 milli-codes = DAC 990) overshoots, the second goes back by the halved step
/// (+250): trim -250, in 2 steps.
#[test]
fn phase_centre_halves_the_step_after_an_overshoot() {
    needs_phase_stepper!();
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    assert_eq!((ofs.trimmed(Ch2, -500), ofs.trimmed(Ch2, -250)), (990, 995));
    let mut e = eye(0, 0);
    e.ofs_b = Some(1000);
    e.b_by_dac = Some(|d| match d {
        1000.. => 0,
        995..=999 => 256,
        _ => 512,
    });
    let mut t = phase::Trace::default();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        &mut || {},
        scan_ctx(10, &mut t, Some(&ofs), &mut |_, _| {}),
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.trim_milli, t.centre_steps), ([0, -250], 2), "{t:?}");
}

#[test]
fn phase_calibrate_logs_every_record_with_its_phase() {
    needs_phase_stepper!();
    // per-lane scan log: every record reaches the log, settle records at FALLBACK, then each
    // phase's discarded + judged record at that phase; lane b's negative count shows its side of
    // GND (0 while not flipping)
    let mut t = phase::Trace::default();
    let mut e = eye(0, 50);
    let mut log: Vec<(u8, [u16; 2])> = Vec::new();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        &mut || {},
        scan_ctx(10, &mut t, None, &mut |p, r| log.push((p, r.negative))),
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!(log.len() as u32, e.records);
    assert_eq!(log[0], (phase::FALLBACK, [256, 0]));
    assert_eq!(log[50], (phase::FALLBACK, [256, 256]));
    let settle = (50 + phase::SETTLED_RUN) as usize;
    assert!(log[..settle].iter().all(|&(p, _)| p == phase::FALLBACK));
    assert_eq!((log[settle].0, log[settle + 1].0, log[settle + 2].0), (0, 0, 1));
    assert_eq!(log.last().unwrap().0, phase::PERIOD - 1);
}

/// Cold power-on model (unit): lane b sits off the flip until the centring trims it down 4 x 500
/// milli-codes (DAC 1000 -> 960), every record costs 10 polls (cold records are slower). Centring =
/// 5 x CENTRE_SETTLE records, settle SETTLED_RUN, 3 phases x 2 records: 86 records.
fn cold_eye() -> (Eye, phase::Offsets) {
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    let mut e = eye(0, 0);
    e.ready_after = 10;
    e.ofs_b = Some(1000);
    e.b_by_dac = Some(|d| if d <= 960 { 128 } else { 2 });
    (e, ofs)
}

/// Polls of the cold model's settle + 3 judged phases: 26 records x 10, + 1 (the last record's
/// READY needs its 11th STATUS read inside the record's poll allowance).
const COLD_VERDICT_POLLS: u32 = (phase::SETTLED_RUN + 6) * 10 + 1;

#[test]
fn phase_check_cold_centring_keeps_the_verdict_budget() {
    needs_phase_stepper!();
    // Each stage has its own budget: a centring of 4 steps spends more than one budget for settle
    // and judge holds, and the verdict still gets all of its polls (else: Unproven).
    let (mut e, ofs) = cold_eye();
    let mut t = phase::Trace::default();
    let budget =
        phase::CheckBudget { centre: phase::CENTRE_RECORDS_MAX * 10, verdict: COLD_VERDICT_POLLS };
    let mut waits = 0u32;
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        &mut || waits += 1,
        scan_ctx(20, &mut t, Some(&ofs), &mut |_, _| {}),
        12,
    );
    assert_eq!(c, phase::Check::Clean, "{t:?}");
    assert_eq!(
        (t.centre_steps, t.trim_milli, t.settle_records),
        (4, [0, -2000], phase::SETTLED_RUN)
    );
    assert!(!t.budget_out && !t.centre_budget_out && t.void_phase.is_none(), "{t:?}");
    assert_eq!((e.records, waits), (86, 860));
}

#[test]
fn phase_check_out_of_budget_stays_unproven() {
    needs_phase_stepper!();
    // the verdict budget truly runs out (one record short of the 3 judged phases): Unproven,
    // budget, the stored phase named, as on the unit
    let (mut e, ofs) = cold_eye();
    let mut t = phase::Trace::default();
    let budget = phase::CheckBudget {
        centre: phase::CENTRE_RECORDS_MAX * 10,
        verdict: COLD_VERDICT_POLLS - 10,
    };
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        &mut || {},
        scan_ctx(20, &mut t, Some(&ofs), &mut |_, _| {}),
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.budget_out && !t.centre_budget_out && t.void_phase == Some(20), "{t:?}");
    // the settle wait cannot finish: Unproven, budget, no phase judged
    let (mut e, ofs) = cold_eye();
    let budget = phase::CheckBudget {
        centre: phase::CENTRE_RECORDS_MAX * 10,
        verdict: (phase::SETTLED_RUN - 1) * 10,
    };
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        &mut || {},
        scan_ctx(20, &mut t, Some(&ofs), &mut |_, _| {}),
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.budget_out && t.void_phase.is_none(), "{t:?}");
    // the centring's budget runs out after 2 of its 4 steps: reported apart (centrebudget); lane b,
    // still off the flip, never settles and the verdict budget ends the check: Unproven, bounded by
    // centre + verdict polls
    let (mut e, ofs) = cold_eye();
    let budget =
        phase::CheckBudget { centre: 3 * phase::CENTRE_SETTLE * 10, verdict: COLD_VERDICT_POLLS };
    let mut waits = 0u32;
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        &mut || waits += 1,
        scan_ctx(20, &mut t, Some(&ofs), &mut |_, _| {}),
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.centre_budget_out && t.budget_out && t.centre_steps == 2, "{t:?}");
    assert_eq!(waits, budget.centre + budget.verdict);
}

#[test]
fn phase_calibrate_no_clean_and_all_clean() {
    needs_phase_stepper!();
    let mut e = eye(0, 0);
    e.zone_a = false;
    // CH2 zone only: run 35..29 (59 long, wraps) -> centre 35 + 29 = 64 -> 0
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::Centre(0)
    );
    // every phase bad after the settle: no clean phase, the scan is complete and not void
    let mut e = eye(0, 0);
    e.all_bad_from = Some(phase::SETTLED_RUN);
    let mut t = phase::Trace::default();
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, &mut || {}, &mut t),
        phase::Scan::NoClean
    );
    assert_eq!((t.attempts, t.void_phase), (1, None));
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // no zone visible in either lane: every phase clean, no centre
    let mut e = eye(0, 0);
    e.zone_a = false;
    e.zone_b = 100..=100;
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, &mut || {}),
        phase::Scan::AllClean
    );
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}
