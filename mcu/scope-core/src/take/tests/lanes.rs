//! Which lanes a run reads twice, keeps in the arena or replays from the FFT input codes.

use super::*;

/// Shared FFT pops + one-read measure (replays listed as (Measure, Replay, lanes)): (takes in
/// order as (purpose, read, lanes), levels lane). The levels lane has no measure read 0 take
/// (none at all when it is the only lane on), FFT read 0 runs before measure read 1; without
/// measure or FFT the order is unchanged (FFT source off = refused by Plan::new).
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn take_list(c: Config) -> (Vec<(Purpose, Read, Vec<Lane>)>, Option<Lane>) {
    let mut p = Plan::new(c).unwrap();
    let mut v: Vec<(Purpose, Read, Vec<Lane>)> = Vec::new();
    walk_plan(&mut p, |p, _| match p.current() {
        Step::Take { purpose, read, .. } => {
            v.push((purpose, [Read::First, Read::Second][read as usize], Vec::new()));
        }
        Step::Pop { lanes, first: 0, .. } => {
            v.last_mut().unwrap().2.extend(lanes.into_iter().flatten());
        }
        Step::Replay { lane, first: 0, .. } => {
            if v.last().is_none_or(|t| t.1 != Read::Replay) {
                v.push((Purpose::Measure, Read::Replay, Vec::new()));
            }
            v.last_mut().unwrap().2.push(lane);
        }
        _ => {}
    });
    (v, p.levels_lane())
}

#[test]
fn the_levels_lane_takes_its_levels_from_the_fft_pops() {
    use Purpose::{Display as D, Fft as F, Measure as M};
    let k8b = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
    let k16a = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    use Read::{First, Replay, Second};
    // The levels lane's timing = a replay of the FFT input codes right behind the FFT read
    // (before the other lane's measure read 1: the codes are free for the compute from the
    // replay's end)
    assert_eq!(
        take_list(cfg(8192, [true, true], true, k8b)),
        (
            vec![
                (D, First, vec![Ch1, Ch2]),
                (M, First, vec![Ch1]),
                (F, First, vec![Ch2]),
                (M, Replay, vec![Ch2]),
                (M, Second, vec![Ch1])
            ],
            Some(Ch2)
        )
    );
    assert_eq!(
        take_list(cfg(8192, [false, true], true, k8b)),
        (vec![(D, First, vec![Ch2]), (F, First, vec![Ch2]), (M, Replay, vec![Ch2])], Some(Ch2))
    );
    assert_eq!(
        take_list(cfg(16384, [true, false], true, k16a)),
        (
            vec![
                (D, First, vec![Ch1]),
                (F, First, vec![Ch1]),
                (M, Second, vec![Ch1]),
                (F, Second, vec![Ch1])
            ],
            Some(Ch1)
        ),
        "16384 > MEASURE_MAX_POPS: whole record, read 1 from the FIFO (no replay)"
    );
    let k8a = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
    assert_eq!(
        take_list(cfg(8192, [true, true], true, k8a)),
        (
            vec![
                (D, First, vec![Ch1, Ch2]),
                (M, First, vec![Ch2]),
                (F, First, vec![Ch1]),
                (M, Replay, vec![Ch1]),
                (M, Second, vec![Ch2])
            ],
            Some(Ch1)
        )
    );
    // arena busy: no FFT input codes of this run to replay, read 1 from the FIFO
    assert_eq!(
        take_list(Config { arena_busy: true, ..cfg(8192, [true, true], true, k8a) }),
        (
            vec![
                (D, First, vec![Ch1, Ch2]),
                (M, First, vec![Ch2]),
                (F, First, vec![Ch1]),
                (M, Second, vec![Ch1, Ch2])
            ],
            Some(Ch1)
        )
    );
    // no FFT: read 0 of both lanes, both replayed from the arena
    assert_eq!(
        take_list(cfg(8192, [true, true], true, None)),
        (
            vec![
                (D, First, vec![Ch1, Ch2]),
                (M, First, vec![Ch1, Ch2]),
                (M, Replay, vec![Ch1, Ch2])
            ],
            None
        )
    );
    assert!(Plan::new(cfg(8192, [true, true], true, None)).unwrap().codes_in_arena());
    assert_eq!(
        ram_lanes(&Plan::new(cfg(8192, [true, true], true, k8a)).unwrap()),
        [false, false]
    );
    assert_eq!(
        take_list(cfg(8192, [true, true], false, k8b)),
        (vec![(D, First, vec![Ch1, Ch2]), (F, First, vec![Ch2])], None)
    );
}

/// Per lane of a walked plan: (measure read 0 pops, measure read 1 pops, FFT read 0 pops,
/// replayed codes).
fn lane_reads(c: Config) -> [[u32; 4]; 2] {
    lane_reads_with(c, |_| {}).1
}

/// `lane_reads` of a plan walked like the fw: `at_ready` runs at every WaitReady (set_partial;
/// the plan ignores calls past the display take's READY). Returns the plan at its end (valid
/// part set) and the reads.
fn lane_reads_with(c: Config, mut at_ready: impl FnMut(&mut Plan)) -> (Plan, [[u32; 4]; 2]) {
    let mut p = Plan::new(c).unwrap();
    let mut n = [[0u32; 4]; 2];
    walk_plan(&mut p, |p, _| {
        if p.current() == Step::WaitReady {
            at_ready(p);
        }
        match p.current() {
            Step::Pop { purpose: Purpose::Measure, lanes, count, read, .. } => {
                lanes
                    .iter()
                    .flatten()
                    .for_each(|&lane| n[lane.half()][read as usize] += u32::from(count));
            }
            Step::Pop {
                purpose: Purpose::Fft,
                lanes: [Some(lane), None],
                count,
                read: 0,
                ..
            } => n[lane.half()][2] += u32::from(count),
            Step::Replay { lane, count, .. } => n[lane.half()][3] += u32::from(count),
            _ => {}
        }
    });
    (p, n)
}

/// Every plan with an FFT that a roll / cut record skips (fewer than N valid samples; a
/// deferred carrier's arena is then owned by the pending FFT): no RAM lane, no replay, and each
/// measured lane reads measure read 0 and read 1 from the FIFO, measure_pops() each.
#[test]
fn skipped_fft_plans_measure_twice() {
    let mut plans = 0;
    for Row { c, name, set, skipped, .. } in
        lane_table().into_iter().filter(|r| r.c.fft.is_some())
    {
        let (p, reads) = lane_reads_with(c, set);
        if !skipped {
            continue;
        }
        assert_eq!(ram_lanes(&p), [false; 2], "{name} {c:?}");
        for (lane, [m0, m1, _, replay]) in reads.into_iter().enumerate() {
            assert_eq!(replay, 0, "{name} {c:?} lane {lane}");
            if c.measure && c.ch_on[lane] {
                assert_eq!(
                    (m0, m1),
                    (p.measure_pops(), p.measure_pops()),
                    "{name} {c:?} lane {lane}"
                );
            }
        }
        plans += 1;
    }
    assert!(plans > 50, "{plans}");
}

/// One row of the lane table: a plan config walked under one `ready_setters` entry, with what
/// the plan must do, written from the config alone (the plan's `fft_skipped_n`, `levels_lane`,
/// `fft_codes_lane` are not asked).
struct Row {
    c: Config,
    name: &'static str,
    set: fn(&mut Plan),
    /// The FFT is dropped: the roll and cut setters leave 1000 valid samples, fewer than any N
    /// (8192, 16384).
    skipped: bool,
    /// The lane (slot) whose levels come from the shared FFT read-0 pops: measure on, an
    /// unskipped FFT of the lane's channel with N >= depth, the lane on, window start 0 (a
    /// whole record).
    levels: Option<usize>,
    /// The lane (slot) that replays the FFT input codes: the levels lane of an 8K FFT (its
    /// arena holds codes; 16K holds first-stage sums) with the arena not busy.
    codes: Option<usize>,
}

/// Every plan of `every_plan` under every ready setter with its expected lanes.
fn lane_table() -> Vec<Row> {
    let mut rows = Vec::new();
    for c in every_plan() {
        for (name, set) in ready_setters() {
            let whole = name == "whole";
            let skipped = c.fft.is_some() && !whole;
            let levels = c
                .fft
                .filter(|f| {
                    let n = if f.size == FftSize::K8 { 8192 } else { 16384 };
                    whole && c.measure && n >= c.depth
                })
                .map(|f| usize::from(matches!(f.source, FftSource::Ch2)))
                .filter(|&lane| c.ch_on[lane]);
            let codes = levels
                .filter(|_| c.fft.is_some_and(|f| f.size == FftSize::K8) && !c.arena_busy);
            rows.push(Row { c, name, set, skipped, levels, codes });
        }
    }
    rows
}

/// The plan after its walk agrees with the table row: skipped FFT, levels lane, codes lane.
#[test]
fn lane_table_matches_the_plan() {
    for Row { c, name, set, skipped, levels, codes } in lane_table() {
        let (p, _) = lane_reads_with(c, set);
        let lane = |l: Option<usize>| l.map(|l| [Ch1, Ch2][l]);
        assert_eq!(p.fft_skipped_n().is_some(), skipped, "{name} {c:?}");
        assert_eq!(p.levels_lane(), lane(levels), "{name} {c:?}");
        assert_eq!(p.fft_codes_lane(), lane(codes), "{name} {c:?}");
    }
}

/// Every plan, cut / roll / whole: a lane replays only when the arena holds its codes: the kept
/// read-0 codes (codes_in_arena: no FFT configured, arena not busy) or, for the levels lane of
/// an unskipped 8K FFT, the FFT input codes (then exactly measure_pops() of them).
#[test]
fn replay_only_from_codes_in_arena() {
    let (mut kept, mut fft_codes) = (0, 0);
    for Row { c, name, set, codes, .. } in lane_table() {
        let (p, reads) = lane_reads_with(c, set);
        for (lane, l) in reads.iter().enumerate() {
            let replay = l[3];
            let from_fft = codes == Some(lane);
            assert!(replay == 0 || p.codes_in_arena() || from_fft, "{name} {c:?} lane {lane}");
            if from_fft {
                assert_eq!(replay, p.measure_pops(), "{name} {c:?} lane {lane}");
            }
            kept += u32::from(replay > 0 && p.codes_in_arena());
            fft_codes += u32::from(replay > 0 && from_fft);
        }
    }
    assert!(kept > 0 && fft_codes > 0, "{kept} {fft_codes}");
}

/// Every plan with measure on and a levels lane: that lane times from the FFT input codes when
/// the arena holds them (8K, not busy): no measure read 0 or 1 from the FIFO, its levels from
/// the shared FFT read-0 pops, measure_pops() codes replayed; the other measured lane reads 0
/// and 1 from the FIFO. A 16K FFT or a busy arena keeps the levels lane's FIFO read 1.
#[test]
fn levels_lane_times_from_fft_codes() {
    let (mut replayed, mut fifo) = (0, 0);
    for Row { c, levels, codes, .. } in
        lane_table().into_iter().filter(|r| r.c.measure && r.name == "whole")
    {
        let p = Plan::new(c).unwrap();
        let Some(levels) = levels else { continue };
        let total = p.measure_pops();
        for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
            if !c.ch_on[lane] {
                continue;
            }
            if lane != levels {
                assert_eq!((m0, m1, replay), (total, total, 0), "{c:?} other lane {lane}");
            } else if codes == Some(lane) {
                assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                assert_eq!((m0, m1, replay), (0, 0, total), "{c:?} levels lane {lane}");
                replayed += 1;
            } else {
                assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                assert_eq!(
                    (m0, m1, replay),
                    (0, total, 0),
                    "{c:?} levels lane {lane} (16K / busy)"
                );
                fifo += 1;
            }
        }
    }
    assert!(replayed > 0 && fifo > 0, "{replayed} {fifo}");
}

/// Every plan cut / roll / whole whose levels lane replays the FFT input codes: the Replay
/// steps of that lane are one block right behind the last FFT read-0 pop (its levels finished,
/// the codes complete) and before the first Compute step (compute step 0 windows the arena in
/// place); a deferred carrier has no Compute step in its plan. Early compute start: a second
/// measured lane's read 1 (its Take + READY wait) comes after the block, so the codes are free
/// in that wait; no FFT pop follows the block (the arena is not rewritten).
#[test]
fn fft_codes_replay_between_fft_pops_and_compute() {
    let (mut plans, mut waits) = (0, 0);
    for Row { c, name, set, codes, .. } in lane_table().into_iter().filter(|r| r.c.measure) {
        let mut p = Plan::new(c).unwrap();
        let mut steps = Vec::new();
        walk_plan(&mut p, |p, _| {
            if p.current() == Step::WaitReady {
                set(p);
            }
            steps.push(p.current());
        });
        let Some(lane) = codes.map(|l| [Ch1, Ch2][l]) else {
            continue;
        };
        let pos = |f: &dyn Fn(&Step) -> bool| {
            steps.iter().enumerate().filter(|(_, s)| f(s)).map(|(i, _)| i).collect::<Vec<_>>()
        };
        let fft_pops = pos(&|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read: 0, .. }));
        let replays = pos(&|s| matches!(s, Step::Replay { lane: l, .. } if *l == lane));
        let computes = pos(&|s| matches!(s, Step::Compute { .. }));
        assert!(!fft_pops.is_empty() && !replays.is_empty(), "{name} {c:?}");
        assert!(
            fft_pops.last() < replays.first(),
            "{name} {c:?}: replay before the FFT pops end"
        );
        // behind the FFT pops: only the Release when the FFT read is the run's last FIFO read
        // (one lane on)
        let between = &steps[fft_pops.last().unwrap() + 1..replays[0]];
        assert!(
            between.is_empty() || (between == [Step::Release] && c.ch_on != [true, true]),
            "{name} {c:?}: {between:?}"
        );
        assert_eq!(
            replays,
            (replays[0]..=*replays.last().unwrap()).collect::<Vec<_>>(),
            "{name} {c:?}: one block"
        );
        let waits_after =
            steps[*replays.last().unwrap()..].iter().filter(|s| **s == Step::WaitReady).count();
        assert_eq!(
            waits_after,
            usize::from(c.ch_on == [true, true]),
            "{name} {c:?}: the other lane's measure read 1 wait"
        );
        waits += waits_after;
        assert_eq!(computes.is_empty(), c.defer_compute, "{name} {c:?}");
        if let Some(&first) = computes.first() {
            assert!(
                *replays.last().unwrap() < first,
                "{name} {c:?}: compute before the replay"
            );
            assert_eq!(computes.len(), FFT_COMPUTE_STEPS as usize, "{name} {c:?}");
        }
        plans += 1;
    }
    // depth 4000 / 8000 / 8192 (the 8K take reads the whole record) x (CH1+CH2 source A / B,
    // CH1 only, CH2 only) x defer off / on, whole records only (the roll / cut setters leave
    // fewer valid samples than the take reads: FFT skipped)
    assert_eq!((plans, waits), (3 * 8, 3 * 4));
}

/// Every plan with measure on and an FFT or arena_busy: no RAM lane, and each measured lane
/// gets both measure reads (read 0 = its own measure read, or for the levels lane the shared
/// FFT read 0 pops: the same record samples); read 1 from the FIFO, except the levels lane
/// whose arena holds the FFT input codes (the table's `codes` lane): there read 1 = the replay
/// of those codes.
#[test]
fn fft_or_busy_plans_measure_twice() {
    let mut plans = 0;
    for Row { c, levels, codes, .. } in lane_table()
        .into_iter()
        .filter(|r| r.name == "whole" && r.c.measure && (r.c.fft.is_some() || r.c.arena_busy))
    {
        let p = Plan::new(c).unwrap();
        assert_eq!(ram_lanes(&p), [false; 2], "{c:?}");
        let total = p.measure_pops();
        for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
            if !c.ch_on[lane] {
                continue;
            }
            let read0 =
                if levels == Some(lane) { (m0, f0 >= total) } else { (m0, m0 == total) };
            assert!(read0.1, "{c:?} lane {lane}: read 0 {read0:?} {f0}");
            let read1 = if codes == Some(lane) { (0, total) } else { (total, 0) };
            assert_eq!((m1, replay), read1, "{c:?} lane {lane}");
        }
        plans += 1;
    }
    assert!(plans > 50, "{plans}");
}

/// Every plan of `every_plan`: the fw sets arena_busy = (arena_owner at the start != Free; no
/// run is active then); codes_in_arena() is true exactly when that owner is Free and the plan
/// has no FFT, and the replay of kept codes (RAM lanes) only then (the FFT-input-codes replay
/// of the levels lane is not a RAM lane: `levels_lane_times_from_fft_codes`).
#[test]
fn codes_in_arena_iff_free_without_fft() {
    for Row { c, codes, .. } in lane_table().into_iter().filter(|r| r.name == "whole") {
        for i in 0..4u8 {
            let owner = arena_owner(false, i & 1 != 0, i & 2 != 0);
            if (owner != Owner::Free) != c.arena_busy {
                continue; // the fw maps this owner to the other arena_busy value
            }
            let p = Plan::new(c).unwrap();
            let free_no_fft = owner == Owner::Free && c.fft.is_none();
            assert_eq!(p.codes_in_arena(), free_no_fft, "{c:?} {owner:?}");
            assert!(free_no_fft || ram_lanes(&p) == [false; 2], "{c:?} {owner:?}");
            let replayed: u32 = lane_reads(c)
                .iter()
                .enumerate()
                .filter(|&(lane, _)| codes != Some(lane))
                .map(|(_, l)| l[3])
                .sum();
            assert!(free_no_fft || replayed == 0, "{c:?} {owner:?}");
        }
    }
}
