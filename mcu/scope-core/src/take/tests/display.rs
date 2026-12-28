//! The display read, the pops of every read, the step order of a run and its abort.

use super::*;

/// The steps are short, so the loop stays responsive: every Timing step (measure read 1 pops,
/// Step::Replay) is <= TIMING_CHUNK_POPS and the steps of a lane cover its record contiguously
/// from 0; the other pops keep CHUNK_POPS steps (levels read 0 of a deep record).
#[test]
fn timing_steps_are_bounded_and_cover_the_record() {
    let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
    let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    let cases = [
        (cfg(4000, [true, true], true, None), true),
        (cfg(8192, [true, true], true, k8), true),
        (cfg(32768, [true, true], true, None), false),
        (cfg(32768, [true, false], true, k16), false),
        (cfg(65536, [true, true], true, None), false),
    ];
    for (c, replay) in cases {
        let mut p = Plan::new(c).unwrap();
        let total = p.measure_pops();
        // next expected `first` of the Timing steps per lane, levels pops > TIMING_CHUNK_POPS
        // seen
        let (mut next, mut replays, mut wide_levels) = ([0u32; 3], 0, false);
        walk_plan(&mut p, |p, _| match p.current() {
            step @ (Step::Replay { .. }
            | Step::Pop { purpose: Purpose::Measure, read: 1, .. }) => {
                let (lanes, first, count) = match step {
                    Step::Replay { lane, first, count } => {
                        ([Some(lane), None], u32::from(first), count)
                    }
                    Step::Pop { lanes, first, count, .. } => (lanes, first, count),
                    _ => unreachable!(),
                };
                let samples = lanes.iter().flatten().count() as u32 * u32::from(count);
                assert!(
                    samples > 0 && samples <= u32::from(TIMING_CHUNK_POPS),
                    "{c:?}: {:?}",
                    p.current()
                );
                for lane in lanes.into_iter().flatten() {
                    assert_eq!(first, next[lane.half()], "{c:?}: {:?}", p.current());
                    next[lane.half()] += u32::from(count);
                }
                replays += u32::from(matches!(p.current(), Step::Replay { .. }));
            }
            Step::Pop { purpose: Purpose::Measure, count, read: 0, .. } => {
                assert!(count <= CHUNK_POPS);
                wide_levels |= count > TIMING_CHUNK_POPS;
            }
            _ => {}
        });
        for (ch, on) in c.ch_on.iter().enumerate() {
            assert_eq!(next[ch], if *on { total } else { 0 }, "{c:?} lane {ch}");
        }
        assert_eq!(replays > 0, replay, "{c:?}");
        // levels of the FFT-shared plans come from the FFT pops (no measure read 0)
        assert!(wide_levels || c.fft.is_some(), "{c:?}");
    }
}

/// A FIFO word holds a point of both channels, so a read with two lanes is one pass: every step
/// names both lanes and the steps of a read follow each other without a gap. The points of a
/// step together stay within the chunk of one lane.
#[test]
fn two_lanes_are_read_in_one_pass() {
    let mut p = Plan::new(cfg(32768, [true, true], true, None)).unwrap();
    // points read so far: display, levels (read 0), timing (read 1)
    let mut next = [0u32; 3];
    walk_plan(&mut p, |p, _| {
        if let Step::Pop { purpose, lanes, first, count, read } = p.current() {
            assert_eq!(lanes, [Some(Ch1), Some(Ch2)]);
            let (k, most) = match (purpose, read) {
                (Purpose::Display, _) => (0, 600),
                (_, 0) => (1, 1024),
                _ => (2, 256),
            };
            assert_eq!(first, next[k]);
            assert!(count <= most, "{purpose:?} read {read}: {count}");
            next[k] += u32::from(count);
        }
    });
    assert_eq!(next, [600, 32768, 32768]);
}

/// MCU interpolation: an INTERP display takes its PASS source (start - 3 - SPARE, ceil(n / i) +
/// 7 + 2 SPARE per lane: trig_align); the display window itself is never written.
#[test]
fn interp_display_takes_pass_source() {
    let win = Window::new(Mode::Interp(10), 2000 - 8 - 1, 300);
    let sp = crate::trig_align::SPARE;
    let src = Window::new(Mode::Pass, 2000 - 8 - 1 - 3 - i32::from(sp), 37 + 2 * sp);
    assert_eq!(win.interp_source(), Some((src, 10)));
    let mut p =
        Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
    let mut seen = Vec::new();
    walk_plan(&mut p, |p, _| {
        seen.push(p.current());
    });
    assert!(
        seen.contains(&Step::Take {
            purpose: Purpose::Display,
            window: src,
            read: 0,
            rewindow: false
        }),
        "{seen:?}"
    );
    assert!(
        seen.contains(&Step::Pop {
            purpose: Purpose::Display,
            lanes: [Some(Ch1), Some(Ch2)],
            first: 0,
            count: 37 + 2 * sp,
            read: 0
        }),
        "{seen:?}"
    );
    assert_eq!(*seen.last().unwrap(), Step::Release);
    // PASS / ZIP displays: no source window, the take brings the display window
    assert_eq!(display(600).interp_source(), None);
    let p = Plan::new(cfg(4000, [true, false], false, None)).unwrap();
    assert_eq!(
        p.current(),
        Step::Take {
            purpose: Purpose::Display,
            window: display(600),
            read: 0,
            rewindow: false
        }
    );
}

/// A read that starts after the display's take, or too far before it, or is no PASS window
/// leaves the display's own take.
#[test]
fn a_display_read_of_another_window_is_not_taken() {
    let win = Window::new(Mode::Zip(10), 70_000, 600);
    let plan =
        || Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
    let own = plan().display_take();
    for read in [
        Window::new(Mode::Pass, 70_001, 3000),
        Window::new(Mode::Pass, 70_000 - 65_536, 3000),
        Window::new(Mode::Zip(10), 69_000, 700),
    ] {
        let mut p = plan();
        p.set_display_read(read);
        assert_eq!(p.display_take(), own, "{read:?}");
    }
}

/// `set_display_read` (the Math LPF's read of a ZIP display: PASS, its span + lead) is the
/// display take's window and pop count.
#[test]
fn display_read_is_taken() {
    let win = Window::new(Mode::Zip(10), 475, 600);
    let read = Window::new(Mode::Pass, 475 - 256, 3000 + 256);
    let mut p =
        Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
    p.set_display_read(read);
    let mut seen = Vec::new();
    walk_plan(&mut p, |p, _| {
        seen.push(p.current());
    });
    assert!(
        seen.contains(&Step::Take {
            purpose: Purpose::Display,
            window: read,
            read: 0,
            rewindow: false
        }),
        "{seen:?}"
    );
    // A paired read = both lanes, in DISPLAY_CHUNK_POPS steps from index 0 on
    let mut next = 0;
    for s in &seen {
        if let Step::Pop { purpose: Purpose::Display, lanes, first, count, .. } = *s {
            assert!(
                lanes == [Some(Ch1), Some(Ch2)]
                    && first == next
                    && count > 0
                    && count <= DISPLAY_CHUNK_POPS,
                "{s:?}"
            );
            next += u32::from(count);
        }
    }
    assert_eq!(next, 3256);
    assert_eq!(*seen.last().unwrap(), Step::Release);
}

/// Pops per purpose = window x lanes, measure = depth (<= 8191) x lanes x 2 reads, FFT = N x
/// reads; takes = 1 per read.
#[test]
fn pops_are_window_and_depth_times_lanes_and_reads() {
    // one-read measure: no FFT = read 0 only, timing replays the kept codes
    let mut p = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
    assert_eq!(run(&mut p), ([1200, 16000, 0], 0, 2));
    let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
    let mut p = Plan::new(cfg(8192, [true, true], true, k8)).unwrap();
    // shared FFT pops: lane 1 (FFT source) = levels from the FFT pops, timing replayed from the
    // FFT input codes in the arena (no FIFO pops); lane 0 = both measure reads
    assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], u32::from(FFT_COMPUTE_STEPS), 4));
    let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    let mut p = Plan::new(cfg(16384, [true, false], false, k16)).unwrap();
    assert_eq!(run(&mut p), ([600, 0, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 3));
    // deep-depth K32 dual = the whole record, two FIFO reads per lane, no replay (32768 >
    // MEASURE_MAX_POPS)
    let mut p = Plan::new(cfg(32768, [true, true], true, None)).unwrap();
    assert_eq!(ram_lanes(&p), [false; 2]);
    assert_eq!(run(&mut p), ([1200, 2 * 2 * 32768, 0], 0, 3));
    // K32 + FFT 16K: the FFT pops cover only the first 16384, so no shared levels lane
    let mut p = Plan::new(cfg(32768, [true, false], true, k16)).unwrap();
    assert_eq!(p.levels_lane(), None);
    assert_eq!(run(&mut p), ([600, 2 * 32768, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 5));
    assert_eq!(record_window(65536).win_len, 0xFFFF);
    // deep-depth K64 (one channel = one lane; a SINGLE word holds two samples of it) = 2 reads
    // x 65535 pops (LevelHistogram::MAX_N), CH2 too; with FFT 16K no shared levels lane
    for ch_on in [[true, false], [false, true]] {
        let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
        assert_eq!((p.measure_pops(), ram_lanes(&p)), (65535, [false; 2]));
        assert_eq!(run(&mut p), ([600, 2 * 65535, 0], 0, 3), "{ch_on:?}");
        let mut lanes = Vec::new();
        let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
        walk_plan(&mut p, |p, _| {
            if let Step::Pop { lanes: step, .. } = p.current() {
                lanes.extend(step.into_iter().flatten());
            }
        });
        lanes.dedup();
        assert_eq!(lanes, [Lane::channel(ch_on[1])], "one lane only");
    }
    let mut p = Plan::new(cfg(65536, [true, false], true, k16)).unwrap();
    assert_eq!(p.levels_lane(), None);
    assert_eq!(run(&mut p), ([600, 2 * 65535, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 5));
}

/// A deferred 16K FFT take computes read 0 in the plan (8 Compute steps right behind its pops;
/// read 1 reuses the arena) and defers read 1's: Release directly after read 1's last Pop, no
/// Compute step after it; the pops and takes are those of the inline plan.
#[test]
fn a_deferred_16k_fft_computes_only_read_0_in_the_plan() {
    for (ch_on, measure, src) in [
        ([true, false], false, FftSource::Ch1),
        ([true, false], true, FftSource::Ch1),
        ([true, true], true, FftSource::Ch2),
        ([true, true], false, FftSource::Ch1),
    ] {
        for depth in [16384, 32768, 65536] {
            let k16 = Some(FftTake { size: FftSize::K16, source: src });
            let c = cfg(depth, ch_on, measure, k16);
            let inline = run(&mut Plan::new(c).unwrap());
            let mut p = Plan::new(Config { defer_compute: true, ..c }).unwrap();
            assert_eq!(p.deferred_read(), Some(1));
            assert_eq!(Plan::new(c).unwrap().deferred_read(), None);
            let mut steps = Vec::new();
            walk_plan(&mut p, |p, _| {
                steps.push(p.current());
            });
            let computes: Vec<_> = steps
                .iter()
                .filter_map(|s| match s {
                    Step::Compute { read, step } => Some((*read, *step)),
                    _ => None,
                })
                .collect();
            assert_eq!(computes, ComputeStep::ALL.map(|k| (0, k)).to_vec(), "{c:?}");
            let pops = |r: u8| {
                steps.iter().rposition(|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read, .. } if *read == r)).unwrap()
            };
            let first_compute =
                steps.iter().position(|s| matches!(s, Step::Compute { .. })).unwrap();
            assert_eq!(
                first_compute,
                pops(0) + 1,
                "{c:?}: read 0 computes right behind its pops"
            );
            assert_eq!(
                steps[pops(1) + 1],
                Step::Release,
                "{c:?}: Release right after read 1's last pop"
            );
            assert!(steps[pops(1) + 1..].iter().all(|s| matches!(s, Step::Release)), "{c:?}");
            let (pops_d, compute_d, takes_d) =
                run(&mut Plan::new(Config { defer_compute: true, ..c }).unwrap());
            assert_eq!(
                (pops_d, compute_d + u32::from(FFT_COMPUTE_STEPS), takes_d),
                inline,
                "{c:?}"
            );
        }
    }
}

/// Deferred FFT compute: a deferred 8K FFT take = the same pops and takes, no Compute step; the
/// FFT pops are followed by the replay of their codes (the FFT source lane's Timing), that by
/// the re-window of the other lane's measure read 1 (its READY wait = a compute step of this
/// take, early compute start), the run's one Release right after the last FIFO pop; arena_busy
/// (no FFT) = no RAM lane, every measured lane reads twice (16K:
/// `a_deferred_16k_fft_computes_only_read_0_in_the_plan`).
#[test]
fn a_deferred_8k_fft_keeps_its_pops_and_has_no_compute_step() {
    let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
    let mut p =
        Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
    let (mut fft_pops_then, mut replay_then, mut last_pop_then, mut prev) =
        (None, None, None, None);
    for _ in 0..10_000 {
        let s = p.current();
        if let (Some(Step::Pop { purpose: Purpose::Fft, .. }), false) =
            (prev, matches!(s, Step::Pop { purpose: Purpose::Fft, .. }))
        {
            fft_pops_then = Some(s);
        }
        if let (Some(Step::Replay { .. }), false) = (prev, matches!(s, Step::Replay { .. })) {
            replay_then = Some(s);
        }
        if let (Some(Step::Pop { .. }), false) = (prev, matches!(s, Step::Pop { .. })) {
            last_pop_then = Some(s);
        }
        assert!(!matches!(s, Step::Compute { .. }), "deferred: no compute step");
        if s == Step::Done {
            break;
        }
        prev = Some(s);
        p.done();
    }
    assert_eq!(
        fft_pops_then,
        Some(Step::Replay { lane: Ch2, first: 0, count: TIMING_CHUNK_POPS })
    );
    assert!(
        matches!(
            replay_then,
            Some(Step::Take { purpose: Purpose::Measure, read: 1, rewindow: true, .. })
        ),
        "{replay_then:?}"
    );
    assert_eq!(last_pop_then, Some(Step::Release));
    // lane 1 (FFT source) times from the FFT input codes: lane 0's two measure reads only
    let mut p =
        Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
    assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], 0, 4));
    // arena busy, no FFT: nothing kept, both lanes = both measure reads (display + 2 measure
    // takes)
    let busy =
        Plan::new(Config { arena_busy: true, ..cfg(8000, [true, true], true, None) }).unwrap();
    assert_eq!((ram_lanes(&busy), busy.codes_in_arena()), ([false, false], false));
    let mut b = busy;
    assert_eq!(run(&mut b), ([1200, 4 * 8000, 0], 0, 3));
    let one =
        Plan::new(Config { arena_busy: true, ..cfg(8000, [false, true], true, None) }).unwrap();
    assert_eq!(ram_lanes(&one), [false, false]);
    let mut o = one;
    assert_eq!(run(&mut o), ([600, 2 * 8000, 0], 0, 3));
    let free = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
    assert_eq!((ram_lanes(&free), free.codes_in_arena()), ([true, true], true));
}

/// Order: the display take first (CMD_TAKE); every later read re-windows the claimed record (no
/// Release in between); one Release, the last step.
#[test]
fn display_is_first_later_reads_rewindow_and_release_is_last() {
    let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    let mut p = Plan::new(cfg(16384, [true, true], true, k16)).unwrap();
    assert_eq!(
        p.current(),
        Step::Take {
            purpose: Purpose::Display,
            window: display(600),
            read: 0,
            rewindow: false
        }
    );
    assert_eq!(p.first_take(), p.current());
    let (mut claimed, mut releases, mut last) = (false, 0, Step::Done);
    walk_plan(&mut p, |p, _| {
        let s = p.current();
        match s {
            Step::Take { purpose, window, rewindow, .. } => {
                assert_eq!(
                    claimed, rewindow,
                    "CMD_TAKE unclaimed only, CMD_REWINDOW claimed only"
                );
                assert_eq!(releases, 0);
                if purpose != Purpose::Display {
                    assert_eq!((window.mode, window.first()), (Mode::Pass, 0));
                }
                claimed = true;
            }
            Step::Pop { .. } | Step::WaitReady | Step::Compute { .. } => assert!(claimed),
            Step::Release => {
                claimed = false;
                releases += 1;
            }
            _ => {}
        }
        last = s;
    });
    assert_eq!((claimed, releases, last), (false, 1, Step::Release));
}

/// Every plan: exactly one CMD_TAKE (the first step, unclaimed), CMD_REWINDOW for every later
/// FIFO read (claimed), exactly one Release (after the last pop, before any Replay of the end).
#[test]
fn one_take_one_release_everywhere() {
    for c in every_plan() {
        let mut p = Plan::new(c).unwrap();
        let (mut takes, mut rewindows, mut waits, mut releases, mut claimed, mut pops_after) =
            (0, 0, 0, 0, false, 0);
        walk_plan(&mut p, |p, _| match p.current() {
            Step::Take { rewindow, .. } => {
                assert_eq!(rewindow, claimed, "{c:?}");
                if rewindow {
                    rewindows += 1;
                } else {
                    takes += 1;
                }
                claimed = true;
            }
            Step::Release => {
                releases += 1;
                claimed = false;
            }
            Step::Pop { .. } => pops_after += u32::from(releases > 0),
            Step::WaitReady => waits += 1,
            _ => {}
        });
        assert_eq!(
            (takes, rewindows, releases, pops_after, claimed),
            (1, waits - 1, 1, 0, false),
            "{c:?}"
        );
    }
}

/// Display only (no measure, no FFT): take, READY, one pop of the channel that is on, release.
#[test]
fn a_display_only_plan_pops_once_and_releases() {
    let mut p = Plan::new(cfg(4000, [false, true], false, None)).unwrap();
    let mut steps = 0;
    walk_plan(&mut p, |_, step| {
        if let Step::Pop { lanes, .. } = step {
            assert_eq!(lanes.iter().flatten().collect::<Vec<_>>(), [&Ch2]);
        }
        steps += 1;
    });
    assert_eq!(steps, 2 + 1 + 1);
}

/// Abort at every position: Release if claimed, then Done.
#[test]
fn abort_at_every_step_releases_a_claimed_record() {
    let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
    let c = cfg(8192, [true, true], true, k8);
    let total = {
        let mut p = Plan::new(c).unwrap();
        let mut n = 0;
        walk_plan(&mut p, |_, _| n += 1);
        n
    };
    for at in 0..total {
        let mut p = Plan::new(c).unwrap();
        let mut claimed = false;
        for _ in 0..at {
            match p.current() {
                Step::Take { .. } => claimed = true,
                Step::Release => claimed = false,
                _ => {}
            }
            p.done();
        }
        p.abort();
        if claimed {
            assert_eq!(p.current(), Step::Release, "abort at {at}");
            p.done();
        }
        assert_eq!(p.current(), Step::Done, "abort at {at}");
    }
}

#[test]
fn plan_new_refuses_invalid_configs() {
    let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    assert_eq!(
        Plan::new(cfg(8192, [true, true], false, k16)).err(),
        Some(Error::DepthBelowFft)
    );
    let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
    assert_eq!(Plan::new(cfg(8192, [true, false], false, k8)).err(), Some(Error::FftSourceOff));
}
