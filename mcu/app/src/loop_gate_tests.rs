//! Host tests of the main-loop diagnostics and gates moved from console/src/tests.rs, assertions unchanged.
use crate::scangate::{ScanBusy, ScanEntry, ScanGate, scan_gate};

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
    use crate::loophold::RunGaps;
    const LONG_MS: u32 = 60;
    // runs end every 50 ms, then a 20 s stay on the DMM screen (no runs), then runs every 50 ms again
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
/// csv 4, shot 2, held 1). Reason order: read-out, screenshot, held. RELOAD has no held row (the reload discards the
/// record anyway); Self-cal Done skips under read-out / screenshot and goes over a held record.
#[test]
fn scan_gate_truth_table() {
    use ScanGate::{Go, Refuse, Skip};
    const PS_RO: &str = "ERR PHASE SCAN read-out busy";
    const PS_SHOT: &str = "ERR PHASE SCAN busy";
    const PS_HELD: &str = "ERR PHASE SCAN held";
    const RL_RO: &str = "ERR RELOAD read-out busy";
    const RL_SHOT: &str = "ERR RELOAD busy";
    let phase_scan = [
        Go,
        Refuse(PS_HELD),
        Refuse(PS_SHOT),
        Refuse(PS_SHOT), // idle, held, shot, shot+held
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO), // csv x {held, shot}
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO), // screen_wait
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO),
        Refuse(PS_RO), // screen_wait + csv
    ];
    let reload = [
        Go,
        Go,
        Refuse(RL_SHOT),
        Refuse(RL_SHOT),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
        Refuse(RL_RO),
    ];
    let selfcal_done = [
        Go, Go, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip, Skip,
    ];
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

// The decode predicate reads the real LoopHold, not a test-chosen bool (want() had the hold inverted
// and its own tests encoded the inversion): scope screen (no hold) -> a key; DMM / GEN screen (hold) -> Idle::LoopHold.
#[test]
fn decode_want_follows_the_real_loop_hold() {
    use crate::loophold::LoopHold;
    use fpgamap::acq::Depth;
    use fpgamap::acquire::RecordView;
    use fpgamap::decode_job::{Idle, want};
    use fpgamap::decode_menu::{DEFAULT, DecodeItem};
    use fpgamap::start::Setup;
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let mut s = Setup { tb: 16, depth: Depth::K8, ..Setup::default() };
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
    hold.step(true, false); // GEN screen
    assert_eq!(
        want(on, hold.held(), Some(&s), &RecordView::STOPPED, |_| true),
        Err(Idle::LoopHold)
    );
}
