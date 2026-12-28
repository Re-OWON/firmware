//! The decode read and the cached take list.

use super::*;
use super::walk::Walked;

fn decode_take(first: u32, len: u32, lane: Lane, live: bool) -> DecodeTake {
    DecodeTake { first, len, lane, live }
}

/// `decode: None` plans carry no Decode step; with `Some` every plan gains exactly 1 Take
/// (re-window, right after the display pops) + 1 WaitReady + ceil(len / TIMING_CHUNK_POPS) Pops
/// of <= 512 samples each, the other steps keep their order, and the plan still ends Release
/// (once), Done.
#[test]
fn decode_read_adds_one_take() {
    let mut n = 0;
    for c in every_plan() {
        let plain = steps(c, None);
        assert!(
            !plain.iter().any(|s| matches!(
                s,
                Step::Take { purpose: Purpose::Decode, .. }
                    | Step::Pop { purpose: Purpose::Decode, .. }
            )),
            "{c:?}"
        );
        for (lane, len, live) in [
            (Ch1, 1200u32, true),
            (Ch2, 3000, false),
            (DecodePairs, 700, true),
            (Ch1, 20000, true),
            (Ch2, 20000, false),
        ] {
            let d = decode_take(100, len, lane, live);
            if !lane.on(c.ch_on) {
                assert_eq!(
                    steps(Config { decode: Some(d), ..c }, None),
                    plain,
                    "lane off: {c:?}"
                );
                continue;
            }
            let want =
                len.min(c.depth - 100).min(if live { LIVE_DECODE_MAX } else { u32::MAX });
            let with = steps(Config { decode: Some(d), ..c }, None);
            let pos = with
                .iter()
                .position(|s| matches!(s, Step::Take { purpose: Purpose::Decode, .. }))
                .expect("decode take");
            assert_eq!(
                with[pos],
                Step::Take {
                    purpose: Purpose::Decode,
                    window: part_window(100, want),
                    read: 0,
                    rewindow: true
                }
            );
            assert_eq!(with[pos + 1], Step::WaitReady);
            assert!(
                matches!(with[pos - 1], Step::Pop { purpose: Purpose::Display, .. }),
                "{c:?}"
            );
            let pops: Vec<(u32, u16)> = with
                .iter()
                .filter_map(|s| match *s {
                    Step::Pop { purpose: Purpose::Decode, lanes, first, count, .. } => {
                        assert_eq!(lanes, [Some(lane), None]);
                        Some((first, count))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(pops.len() as u32, want.div_ceil(u32::from(TIMING_CHUNK_POPS)), "{c:?}");
            assert!(pops.iter().all(|&(_, k)| k > 0 && k <= TIMING_CHUNK_POPS));
            assert_eq!(pops.iter().map(|&(_, k)| u32::from(k)).sum::<u32>(), want);
            assert!(
                pops.iter()
                    .enumerate()
                    .all(|(i, &(f, _))| f == i as u32 * u32::from(TIMING_CHUNK_POPS))
            );
            assert_eq!(with.len(), plain.len() + 2 + pops.len(), "{c:?}");
            // the other steps, in order
            let others: Vec<Step> = with
                .iter()
                .enumerate()
                .filter(|&(i, s)| {
                    i != pos
                        && i != pos + 1
                        && !matches!(s, Step::Pop { purpose: Purpose::Decode, .. })
                })
                .map(|(_, s)| *s)
                .collect();
            assert_eq!(others, plain, "{c:?}");
            assert_eq!(with.iter().filter(|s| **s == Step::Release).count(), 1);
            n += 1;
        }
    }
    assert!(n > 300, "{n}");
}

/// The cached take list and the current step of `p` equal those of a fresh `takes()`.
fn same_as_fresh(p: &Walked) {
    let (fresh, n) = p.takes();
    assert_eq!(p.take_list(), &fresh[..n], "{:?}", p.cfg);
    if !p.aborted {
        assert_eq!(p.current(), p.step_in(&fresh[..n], p.pos), "{:?} pos {}", p.cfg, p.pos);
    }
}

/// The valid part number `set` of a run: three roll take lengths, two cut parts.
fn valid_part(a: &Acq, set: u8) -> crate::setup::Partial {
    match set {
        0 => crate::setup::Partial::Roll { take_len: 0 },
        1 => crate::setup::Partial::Roll { take_len: 3000 },
        2 => cut_part(a, 100, 7),
        3 => cut_part(a, 0xFFFF, 0),
        _ => crate::setup::Partial::Roll { take_len: 0xFFFF },
    }
}

/// Both channels at 100 ms/div with a record of `depth` samples.
fn slow_acq(depth: crate::acq::Depth) -> Acq {
    Acq {
        tb: Tb::Ms100,
        depth,
        ch_on: [true, true],
        mode: AcqMode::Sample,
        split: 0,
        seg_choice: 0,
        lp: 0,
    }
}

/// The cached take list equals a fresh `takes()` and every step equals the step of the fresh
/// list after each mutator (`new`, `set_display_read`, `done`, `set_partial`, `abort`) over the
/// plan matrix (measure / Math, FFT, decode, the display take with and without a paired PASS
/// read, roll and cut valid parts set before, at and after the display take's READY).
#[test]
fn cached_take_list_is_never_stale() {
    let mut n = 0u32;
    let mut changed = 0u32;
    let mut read_taken = 0u32;
    for c in every_plan() {
        for measure_math in [false, true] {
            // without both channels on there is no Math lane: the plan is the one without
            if measure_math && c.ch_on != [true, true] {
                continue;
            }
            let mut ffts = vec![c.fft];
            if measure_math {
                ffts.extend(c.fft.map(|f| Some(FftTake { source: FftSource::Math, ..f })));
            }
            for (fft, decode) in ffts.into_iter().flat_map(|f| {
                [
                    None,
                    Some(decode_take(0, 65536, Ch1, false)),
                    Some(decode_take(10, 9000, DecodePairs, true)),
                ]
                .map(|d| (f, d))
            }) {
                let c = Config { measure_math, fft, decode, ..c };
                let Ok(fresh) = Plan::new(c) else { continue };
                let Some(a) = crate::acq::Depth::ALL
                    .into_iter()
                    .find(|d| d.samples() == c.depth)
                    .map(slow_acq)
                else {
                    continue;
                };
                // (set at pos, the setter): roll take lens and cut parts at pos 0, 1 (the
                // display READY) and 3 (ignored)
                for set_at in [0u32, 1, 3] {
                    for set in 0..5u8 {
                        for (abort_at, paired) in [None, Some(2u32), Some(5)]
                            .into_iter()
                            .flat_map(|at| [(at, false), (at, true)])
                        {
                            let mut p = Walked::new(fresh);
                            same_as_fresh(&p);
                            if paired {
                                let own = p.display_take();
                                let read = Window::new(Mode::Pass, own.first() - 256, 3256);
                                p.set_display_read(read);
                                read_taken += u32::from(p.display_take() != own);
                                same_as_fresh(&p);
                            }
                            let mut pos = 0;
                            loop {
                                if pos == set_at {
                                    let before = p.take_list().to_vec();
                                    p.set_partial(&a, valid_part(&a, set));
                                    changed += u32::from(p.take_list() != &before[..]);
                                    same_as_fresh(&p);
                                }
                                if abort_at == Some(pos) {
                                    p.abort();
                                    same_as_fresh(&p);
                                }
                                if p.current() == Step::Done {
                                    break;
                                }
                                assert!(pos <= 4000, "{:?}: no Done", p.cfg);
                                p.done();
                                pos += 1;
                                same_as_fresh(&p);
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        n > 10_000 && changed > 0 && read_taken > 0,
        "n {n} changed {changed} read_taken {read_taken}"
    );
}

/// The take list holds every combination (capacity 8): measure (channels or Math), FFT 8K /
/// 16K, deferred / busy arena and a decode read.
#[test]
fn take_list_fits_with_decode() {
    let mut most = 0;
    for c in every_plan() {
        for measure_math in [false, true] {
            // without both channels on there is no Math lane: the plan is the one without
            if measure_math && c.ch_on != [true, true] {
                continue;
            }
            let mut ffts = vec![c.fft];
            if measure_math {
                ffts.extend(c.fft.map(|f| Some(FftTake { source: FftSource::Math, ..f })));
            }
            for (fft, decode) in ffts.into_iter().flat_map(|f| {
                [
                    None,
                    Some(decode_take(0, 65536, Ch1, false)),
                    Some(decode_take(10, 9000, DecodePairs, true)),
                ]
                .map(|d| (f, d))
            }) {
                let c = Config { measure_math, fft, decode, ..c };
                let Ok(p) = Plan::new(c) else { continue };
                let (_, n) = p.takes();
                assert!(n <= 8, "{c:?}");
                most = most.max(n);
            }
        }
    }
    assert_eq!(most, 7, "worst case 6 + the decode read");
}

/// The decode read follows the valid part of a roll / cut record (start shifted: `decode_skip`)
/// and RUN's LIVE_DECODE_MAX; held reads the whole window; a pair read needs both channels.
#[test]
fn decode_read_clipped() {
    let c = |decode| Config { decode: Some(decode), ..cfg(65536, [true, true], false, None) };
    let take = |c: Config, set: Option<fn(&mut Plan)>| {
        steps(c, set).into_iter().find_map(|s| match s {
            Step::Take { purpose: Purpose::Decode, window, .. } => Some(window),
            _ => None,
        })
    };
    assert_eq!(
        take(c(decode_take(1000, 30000, Ch1, true)), None),
        Some(part_window(1000, LIVE_DECODE_MAX))
    );
    assert_eq!(
        take(c(decode_take(1000, 30000, Ch1, false)), None),
        Some(part_window(1000, 30000))
    );
    assert_eq!(
        take(c(decode_take(65000, 30000, Ch2, false)), None),
        Some(part_window(65000, 536))
    );
    // a written part [40000, 50000): the window from 30000 starts at 40000 (10000 skipped),
    // ends at 50000
    let part: fn(&mut Plan) = |p| p.set_valid(Samples { lo: 40000, hi: 50000 });
    assert_eq!(
        take(c(decode_take(30000, 30000, Ch1, false)), Some(part)),
        Some(part_window(40000, 10000))
    );
    let mut p = Plan::new(c(decode_take(30000, 30000, Ch1, true))).unwrap();
    p.done();
    part(&mut p);
    assert_eq!((p.decode_skip(), p.decode_len(), p.decodes()), (10000, LIVE_DECODE_MAX, true));
    // a window outside the written part: no decode read
    assert_eq!(take(c(decode_take(100, 1000, Ch1, false)), Some(part)), None);
    // but one Pop of no points behind the display, which ends the decode
    let mut p = Plan::new(c(decode_take(100, 1000, Ch1, false))).unwrap();
    p.done();
    part(&mut p);
    let mut decode = Vec::new();
    walk_plan(&mut p, |_, step| {
        if matches!(step, Step::Pop { purpose: Purpose::Decode, .. }) {
            decode.push(step);
        }
    });
    let (lanes, purpose) = ([Some(Ch1), None], Purpose::Decode);
    assert_eq!(decode, [Step::Pop { purpose, lanes, first: 0, count: 0, read: 0 }]);
    // pairs need both channels; one lane needs its own
    let one = |lane, ch_on| {
        Plan::new(Config {
            decode: Some(decode_take(0, 1000, lane, true)),
            ..cfg(4000, ch_on, true, None)
        })
        .unwrap()
        .decodes()
    };
    assert_eq!(
        [
            one(DecodePairs, [true, false]),
            one(DecodePairs, [true, true]),
            one(Ch2, [true, false]),
            one(Ch2, [false, true])
        ],
        [false, true, false, true]
    );
}
