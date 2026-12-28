//! The measure lanes that an FFT run renews.

use super::*;

/// The K16 measure thinning rule (`renew_slot`): only slots measured and >= MEAS_RENEW_MS old,
/// the oldest first, a tie to the lower slot.
#[test]
fn the_lane_with_the_oldest_value_is_renewed_when_due() {
    let m = u32::MAX;
    assert_eq!(renew_slot([true, true, false], [499, 499, m]), None);
    assert_eq!(renew_slot([true, true, false], [500, 499, m]), Some(0));
    assert_eq!(renew_slot([true, true, false], [499, 500, m]), Some(1));
    assert_eq!(renew_slot([true, true, false], [600, 700, m]), Some(1));
    assert_eq!(renew_slot([true, true, false], [m, m, m]), Some(0));
    assert_eq!(renew_slot([true, true, false], [0, m, m]), Some(1));
    assert_eq!(renew_slot([false, true, false], [m, 0, m]), None);
    assert_eq!(renew_slot([true, false, false], [m, m, m]), Some(0));
    assert_eq!(renew_slot([false, true, false], [m, 500, m]), Some(1));
    assert_eq!(renew_slot([false, false, false], [m, m, m]), None);
}

/// The take list of an FFT run with `due` the one lane measured (`Plan::takes`).
fn due_lane_takes(k8: bool, due: Option<Lane>, fft_lane: Lane) -> &'static [(ReadFor, Read)] {
    use ReadFor::{Display, Fft, MeasureChannels as Measure};
    match (k8, due) {
        (false, None) => &[(Display, Read::First), (Fft, Read::First), (Fft, Read::Second)],
        (false, Some(l)) if l == fft_lane => &[
            (Display, Read::First),
            (Fft, Read::First),
            (Measure, Read::Second),
            (Fft, Read::Second),
        ],
        (false, Some(_)) => &[
            (Display, Read::First),
            (Measure, Read::First),
            (Measure, Read::Second),
            (Fft, Read::First),
            (Fft, Read::Second),
        ],
        (true, None) => &[(Display, Read::First), (Fft, Read::First)],
        (true, Some(l)) if l == fft_lane => &[
            (Display, Read::First),
            (Fft, Read::First),
            (Measure, Read::Replay),
            (Fft, Read::LateCompute),
        ],
        (true, Some(_)) => &[
            (Display, Read::First),
            (Measure, Read::First),
            (Measure, Read::Second),
            (Fft, Read::First),
        ],
    }
}

/// An FFT run (8K and 16K) carries the measure takes of at most one lane, the due one; none due
/// = no measure take (Plan::takes: Display + the FFT reads); the FFT lane not measured = no
/// shared levels pops. 16K: the FFT lane's levels ride on FFT read 0, Timing is read 1 after
/// it. 8K: the FFT lane due = levels on FFT read 0, Timing replayed from the FFT input codes
/// (`fft_codes_lane`), the compute behind it (LateCompute); the other lane due = its own two
/// reads. Without `meas_age` and with a skipped FFT (cut record) the list is the unthinned one.
#[test]
#[expect(
    clippy::unnecessary_literal_unwrap,
    reason = "the test unwraps the value it built one line above on purpose, to keep the assertion in the form of the production call"
)]
fn fft_run_measures_one_due_lane() {
    use ReadFor::{Fft, MeasureChannels as Measure};
    let m = u32::MAX;
    for (size, depth, short) in [(FftSize::K8, 8192, 4000), (FftSize::K16, 16384, 8000)] {
        let k8 = size == FftSize::K8;
        for src in [FftSource::Ch1, FftSource::Ch2] {
            let fft = Some(FftTake { size, source: src });
            let fft_lane = fft.unwrap().lane();
            let c = |age: Option<[u32; 3]>| Config {
                meas_age: age,
                ..cfg(depth, [true, true], true, fft)
            };
            // no thinning (meas_age None): both lanes; 8K: the FFT lane replays the FFT input
            // codes
            let full = Plan::new(c(None)).unwrap();
            assert!(full.measured(Ch1) && full.measured(Ch2));
            let (_, full_n) = full.takes();
            if k8 {
                assert_eq!(full.fft_codes_lane(), Some(fft_lane));
            }
            for (age, due) in [
                ([m, m, m], Some(Ch1)),
                ([0, m, m], Some(Ch2)),
                ([600, 700, m], Some(Ch2)),
                ([700, 600, m], Some(Ch1)),
                ([499, 0, m], None),
                ([0, 0, m], None),
            ] {
                let p = Plan::new(c(Some(age))).unwrap();
                let (list, n) = p.takes();
                let list = &list[..n];
                let measure_lanes: Vec<Lane> = list
                    .iter()
                    .filter(|t| t.0 == Measure)
                    .flat_map(|&(_, r)| p.lanes(Measure, r).into_iter().flatten())
                    .collect();
                assert!(
                    measure_lanes.iter().all(|&l| Some(l) == due),
                    "{size:?} {src:?} {age:?} {measure_lanes:?}"
                );
                for (slot, lane) in [(0, Ch1), (1, Ch2)] {
                    assert_eq!(p.measured(lane), due == Some(lane), "{src:?} {age:?}");
                    assert_eq!(
                        (p.measure_renews(slot), p.measure_kept(slot)),
                        (due == Some(lane), due != Some(lane))
                    );
                }
                // the FFT lane due: levels from the FFT pops (8K: and the Timing replay of the
                // FFT input codes)
                let fft_due = due.filter(|&l| l == fft_lane);
                assert_eq!(p.levels_lane(), fft_due, "{size:?} {src:?} {age:?}");
                if k8 {
                    assert_eq!(p.fft_codes_lane(), fft_due, "{src:?} {age:?}");
                    assert_eq!(p.replays_fft_codes(fft_lane), due == Some(fft_lane));
                    assert!(!p.replays_fft_codes(Lane::channel(!src.ch2())));
                }
                // the FFT reads: 16K read 0 shared or own, then 1; 8K read 0, behind the codes
                // replay its compute steps are the LateCompute entry
                let ffts: Vec<Read> = list.iter().filter(|t| t.0 == Fft).map(|t| t.1).collect();
                let want_ffts = match (k8, fft_due.is_some()) {
                    (false, _) => vec![Read::First, Read::Second],
                    (true, true) => vec![Read::First, Read::LateCompute],
                    (true, false) => vec![Read::First],
                };
                assert_eq!(ffts, want_ffts, "{size:?} {src:?} {age:?}");
                // the due lane's takes
                let want = due_lane_takes(k8, due, fft_lane);
                assert_eq!(list, want, "{size:?} {src:?} {age:?}");
                // measure pops: 16K the FFT lane due = one read, 8K none of its own (FFT pops +
                // replay); the other lane = two reads, none due = 0
                let (pops, _, _) = run(&mut Plan::new(c(Some(age))).unwrap());
                let own = due.map_or(0, |l| match (l == fft_lane, k8) {
                    (true, false) => 1,
                    (true, true) => 0,
                    (false, _) => 2,
                });
                assert_eq!(
                    pops[Purpose::Measure as usize],
                    own * depth,
                    "{size:?} {src:?} {age:?}"
                );
                if k8 {
                    assert_eq!(pops[Purpose::Fft as usize], 8192, "{src:?} {age:?}");
                }
            }
            // the unthinned 8K plan measures both: its list holds the other lane's reads too
            if k8 {
                assert!(full_n > 4);
            }
            // a skipped FFT take (cut record, fewer than N valid samples): both lanes
            let mut cut = Plan::new(Config {
                meas_age: Some([0, 0, m]),
                ..cfg(32768, [true, true], true, fft)
            })
            .unwrap();
            cut.set_valid(Samples::whole(short));
            assert!(cut.fft_skipped_n().is_some() && cut.measured(Ch1) && cut.measured(Ch2));
        }
    }
}

fn math_source(depth: u32, fft: Option<FftTake>, age: [u32; 3]) -> Plan {
    Plan::new(Config {
        measure_math: true,
        meas_age: Some(age),
        ..cfg(depth, [true, true], true, fft)
    })
    .unwrap()
}

/// With a Math source an FFT run measures the one of the three lanes that is due (on a tie CH1,
/// CH2, Math).
#[test]
fn fft_run_of_a_math_source_measures_one_due_lane() {
    let m = u32::MAX;
    for size in [FftSize::K8, FftSize::K16] {
        let fft = Some(FftTake { size, source: FftSource::Ch1 });
        for (age, due) in [
            ([m, m, m], Some(Ch1)),
            ([m, m, 0], Some(Ch1)),
            ([0, m, 0], Some(Ch2)),
            ([500, 600, 550], Some(Ch2)),
            ([500, 500, 500], Some(Ch1)),
            ([0, 500, 500], Some(Ch2)),
            ([0, 0, 500], Some(Lane::Math)),
            ([499, 499, 499], None),
        ] {
            let p = math_source(u32::from(size.n()), fft, age);
            for lane in Lane::MEASURED {
                let slot = lane.slot() as u8;
                assert_eq!(p.measured(lane), due == Some(lane), "{size:?} {age:?} {lane:?}");
                assert_eq!(
                    (p.measure_renews(slot), p.measure_kept(slot)),
                    (due == Some(lane), due != Some(lane))
                );
            }
        }
    }
}

/// Without an FFT a Math source is measured in every run, and in the same run the channels that
/// are on when one of them is due. Math is through with the arena before the channels are read.
#[test]
fn math_source_measures_the_due_channels_too() {
    use ReadFor::{Display, MeasureChannels, MeasureMath};
    let m = u32::MAX;
    for (depth, timing) in [(4096, Read::Replay), (8192, Read::Replay), (32768, Read::Second)] {
        let math = [(Display, Read::First), (MeasureMath, Read::First), (MeasureMath, timing)];
        let channels = [(MeasureChannels, Read::First), (MeasureChannels, timing)];
        for (age, due) in [
            ([m, m, m], true),
            ([500, 0, 0], true),
            ([0, 500, 0], true),
            ([499, 499, m], false),
            ([0, 0, 0], false),
        ] {
            let p = math_source(depth, None, age);
            let want = if due { [&math[..], &channels].concat() } else { math.to_vec() };
            let (list, n) = p.takes();
            assert_eq!(list[..n], want, "{depth} {age:?}");
            assert_eq!(
                [0, 1, 2].map(|s| (p.measure_renews(s), p.measure_kept(s))),
                [(due, !due), (due, !due), (true, false)]
            );
        }
    }
    let one = Plan::new(Config {
        measure_math: true,
        meas_age: Some([m; 3]),
        ..cfg(8192, [false, true], true, None)
    })
    .unwrap();
    assert_eq!(Lane::MEASURED.map(|l| one.measured(l)), [false, true, false]);
    assert!(!one.measure_kept(0) && !one.measure_kept(2));
}

/// The FIFO points a run pops for its measure: a Math source costs one lane, the due channels
/// beside it the same as a channel source.
#[test]
fn points_of_a_math_source_with_and_without_the_channels() {
    let measure = |mut p: Plan| run(&mut p).0[Purpose::Measure as usize];
    for (depth, reads) in [(8192, 1), (32768, 2)] {
        let channels = Plan::new(cfg(depth, [true, true], true, None)).unwrap();
        assert_eq!(measure(channels), 2 * reads * depth);
        assert_eq!(measure(math_source(depth, None, [0; 3])), reads * depth);
        assert_eq!(measure(math_source(depth, None, [500; 3])), 3 * reads * depth);
    }
}

/// No-FFT runs of a channel source keep their take list and steps whatever `meas_age` holds (an
/// FFT run, K8 too, is thinned; a skipped FFT take is not).
#[test]
fn meas_age_leaves_no_fft_unchanged() {
    let m = u32::MAX;
    for depth in [4000, 8192, 16384, 32768, 65536] {
        for ch_on in [[true, true], [true, false], [false, true]] {
            for arena_busy in [false, true] {
                let c = Config { arena_busy, ..cfg(depth, ch_on, true, None) };
                let plain = steps(c, None);
                for age in [[0, 0], [m, m], [499, 0], [0, m], [600, 700]] {
                    let age = [age[0], age[1], m];
                    assert_eq!(
                        steps(Config { meas_age: Some(age), ..c }, None),
                        plain,
                        "{c:?} {age:?}"
                    );
                }
            }
        }
    }
}

/// Over a K16 loop the lanes take turns (one per run at most) and each lane's value is renewed
/// inside 1 s, at a run time of 79.6 ms without a measure plus the time of its takes.
#[test]
fn k16_lanes_take_turns() {
    let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
    let mut renewed: [Option<u32>; 2] = [None; 2];
    let (mut ms, mut last_slot, mut renews) = (0u32, None, [0u32; 2]);
    let mut gaps = [0u32; 2];
    for _ in 0..200 {
        let age = renewed.map(|t| t.map_or(u32::MAX, |t| ms - t));
        let p = Plan::new(Config {
            meas_age: Some([age[0], age[1], u32::MAX]),
            ..cfg(16384, [true, true], true, k16)
        })
        .unwrap();
        let due: Vec<u8> = (0..2).filter(|&s| p.measure_renews(s)).collect();
        assert!(due.len() <= 1);
        ms += 80 + 20 * due.len() as u32;
        if let Some(&s) = due.first() {
            // turns: never the same slot twice in a row while the other is measured
            assert_ne!(last_slot, Some(s), "{ms}");
            if let Some(t) = renewed[s as usize] {
                gaps[s as usize] = gaps[s as usize].max(ms - t);
            }
            renewed[s as usize] = Some(ms);
            last_slot = Some(s);
            renews[s as usize] += 1;
        }
    }
    assert!(renews[0] >= 25 && renews[1] >= 25, "{renews:?}");
    assert!(gaps.iter().all(|&g| (500..1000).contains(&g)), "{gaps:?}");
}
