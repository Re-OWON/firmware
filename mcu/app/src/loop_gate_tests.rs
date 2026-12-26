//! Host tests of the main-loop diagnostics and gates moved from console/src/tests.rs, assertions
//! unchanged.
use crate::scangate::{Busy, ScanBusy, ScanEntry, scan_gate};
use scope_core::timebase::Tb;

#[test]
fn loopstat_painted_run() {
    use crate::diag::*;
    assert_eq!(painted_words([PAINT, PAINT, 0, PAINT]), 2);
    assert_eq!(painted_words([1u32, PAINT]), 0);
    assert_eq!(painted_words([PAINT; 5]), 5);
    assert_eq!(painted_words(core::iter::empty()), 0);
}

// loophold: the hold decision, its edges and the run gaps across a pause
#[test]
fn loop_holds_on_dmm_and_gen_unless_selfcal_runs() {
    use crate::loophold::holds;
    // (dmm, gen, self-cal running) -> hold
    for (dmm, gen, cal, want) in [
        (false, false, false, false), // scope
        (false, false, true, false),  // scope, Self-cal
        (true, false, false, true),   // DMM
        (true, false, true, false),   // DMM, remote Self-cal needs the runs
        (false, true, false, true),   // GEN
        (false, true, true, false),   // GEN, remote Self-cal
    ] {
        assert_eq!(holds(dmm || gen, cal), want, "dmm {dmm} gen {gen} selfcal {cal}");
    }
}

#[test]
fn loop_hold_edges_follow_the_screen() {
    use crate::loophold::{HoldStep::*, LoopHold};
    let mut h = LoopHold::new();
    // scope, scope -> DMM, DMM, DMM -> GEN, GEN -> Self-cal in GEN, back -> scope
    let passes = [
        ((false, false, false), Same, false),
        ((true, false, false), Begins, true),
        ((true, false, false), Same, true),
        ((false, true, false), Same, true), // DMM -> GEN: still held, no edge
        ((false, true, true), Ends, false), // Self-cal started in GEN lifts the hold
        ((false, true, false), Begins, true),
        ((false, false, false), Ends, false),
        ((false, false, false), Same, false),
    ];
    for ((dmm, gen, cal), step, held) in passes {
        assert_eq!(
            (h.step(dmm || gen, cal), h.held()),
            (step, held),
            "dmm {dmm} gen {gen} selfcal {cal}"
        );
    }
}

#[test]
fn loop_pause_adds_nothing_to_the_run_gaps() {
    use crate::take_loop::RunGaps;
    const LONG_MS: u32 = 60;
    // runs end every 50 ms, then a 20 s stay on the DMM screen (no runs), then runs every 50 ms
    // again
    let ends_before = [1_000, 1_050, 1_100];
    let ends_after = [21_150, 21_200, 21_250];
    let mut paused = RunGaps::new();
    for t in ends_before {
        paused.run_ended(t, LONG_MS);
    }
    assert_eq!((paused.max_ms, paused.long), (50, 0));
    paused.restart(); // the hold ended
    for t in ends_after {
        paused.run_ended(t, LONG_MS);
    }
    assert_eq!((paused.max_ms, paused.long), (50, 0), "the stay is no gap");
    // without the restart the stay would be counted (the test is not vacuous)
    let mut unpaused = RunGaps::new();
    for t in ends_before.into_iter().chain(ends_after) {
        unpaused.run_ended(t, LONG_MS);
    }
    assert_eq!((unpaused.max_ms, unpaused.long), (20_050, 1));
}

/// The scan entry gate, every row of 3 entries x 16 busy combinations (index bits: screen_wait 8,
/// csv 4, shot 2, held 1). Reason order: read-out, screenshot, held. RELOAD has no held row (the
/// reload discards the record anyway); Self-cal Done skips under read-out / screenshot and goes
/// over a held record.
#[test]
fn scan_gate_truth_table() {
    const READOUT: Option<Busy> = Some(Busy::Readout);
    const SHOT: Option<Busy> = Some(Busy::Screenshot);
    const HELD: Option<Busy> = Some(Busy::Held);
    let phase_scan = [
        None, HELD, SHOT, SHOT, // idle, held, shot, shot+held
        READOUT, READOUT, READOUT, READOUT, // csv x {held, shot}
        READOUT, READOUT, READOUT, READOUT, // screen_wait
        READOUT, READOUT, READOUT, READOUT, // screen_wait + csv
    ];
    let reload = [
        None, None, SHOT, SHOT, READOUT, READOUT, READOUT, READOUT, READOUT, READOUT, READOUT,
        READOUT, READOUT, READOUT, READOUT, READOUT,
    ];
    // screenshot, then read-out rows
    let selfcal_done = reload;
    for (entry, table) in [
        (ScanEntry::PhaseScan, phase_scan),
        (ScanEntry::Reload, reload),
        (ScanEntry::SelfCalDone, selfcal_done),
    ] {
        for (i, want) in table.into_iter().enumerate() {
            let busy = ScanBusy {
                screen_wait: i & 8 != 0,
                csv: i & 4 != 0,
                shot: i & 2 != 0,
                held: i & 1 != 0,
            };
            assert_eq!(scan_gate(entry, busy), want, "{entry:?} row {i:#06b} {busy:?}");
        }
    }
}

// The decode predicate reads the real LoopHold, not a test-chosen bool (want() had the hold
// inverted and its own tests encoded the inversion): scope screen (no hold) -> a key; DMM / GEN
// screen (hold) -> Idle::LoopHold.
#[test]
fn decode_want_follows_the_real_loop_hold() {
    use crate::loophold::LoopHold;
    use scope_core::acq::Depth;
    use scope_core::decode::job::{Idle, want};
    use scope_core::decode::menu::{DEFAULT, DecodeItem};
    use scope_core::record_view::RecordView;
    use scope_core::setup::Setup;
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let mut s = Setup { tb: Tb::Ms1, depth: Depth::K8, ..Setup::default() };
    s.ch[0].on = true;
    let mut hold = LoopHold::new();
    hold.step(false, false); // scope screen
    assert!(
        want(on, hold.held(), Some(&s), &RecordView::STOPPED, |_| true).is_ok(),
        "scope screen: decode runs"
    );
    hold.step(true, false); // DMM screen
    assert_eq!(
        want(on, hold.held(), Some(&s), &RecordView::STOPPED, |_| true),
        Err(Idle::LoopHold)
    );
    // GEN screen: the same bool as the DMM screen (fw pass/acq.rs merges the modes)
    hold.step(true, false);
    assert_eq!(
        want(on, hold.held(), Some(&s), &RecordView::STOPPED, |_| true),
        Err(Idle::LoopHold)
    );
}
