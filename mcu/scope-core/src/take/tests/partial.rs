//! Roll and cut records: the reads take the written part only.

use super::*;

/// Walk of a roll plan over a simulated record (`record[i]` = the code of sample i): `take_len`
/// is given at the first READY like the fw, the pops are read from the record at the window of
/// their take. Returns (measure read-0 levels of lane 0, measure pops, FFT take windows, FFT
/// pops).
fn roll_walk(
    acq: &Acq,
    take_len: u16,
    record: &[u8],
    fft: Option<FftTake>,
) -> (Option<crate::meas_stream::SignalLevels>, u32, Vec<Window>, u32) {
    let c = Config {
        display: Window::new(Mode::Pass, 0, 600),
        depth: acq.depth.samples(),
        ch_on: [true, false],
        measure: true,
        fft,
        measure_math: false,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    };
    let mut plan = Plan::new(c).unwrap();
    let (mut win, mut levels, mut m_pops, mut f_wins, mut f_pops) =
        (None, crate::meas_stream::LevelHistogram::default(), 0, Vec::new(), 0);
    walk_plan(&mut plan, |plan, _| match plan.current() {
        Step::Take { purpose, window, .. } => {
            win = Some(window);
            if purpose == Purpose::Fft {
                f_wins.push(window);
            }
        }
        Step::WaitReady => plan.set_partial(acq, crate::setup::Partial::Roll { take_len }),
        Step::Pop {
            purpose: Purpose::Measure,
            lanes: [Some(Ch1), None],
            first,
            count,
            read: 0,
        } => {
            let at = win.unwrap().first() as usize + first as usize;
            let pops: Vec<u16> =
                record[at..at + count as usize].iter().map(|&c| u16::from(c)).collect();
            levels.add(&pops);
            m_pops += u32::from(count);
        }
        Step::Pop { purpose: Purpose::Fft, count, .. } => f_pops += u32::from(count),
        _ => {}
    });
    (levels.finish(), m_pops, f_wins, f_pops)
}

/// Measure: a roll record is measured over its written part only (the last domain x take_len
/// samples); the stale part (here code 100: pk-pk would be ~100) is never read; nothing written
/// = no measure take at all.
#[test]
fn roll_measure_reads_the_written_part_only() {
    let a = Acq {
        tb: crate::acq::ROLL_FROM_TB,
        depth: crate::acq::Depth::K32,
        ch_on: [true, true],
        mode: AcqMode::Sample,
        split: 0,
        seg_choice: 0,
        lp: 0,
    };
    let depth = a.depth.samples() as usize;
    for take_len in [0u16, 1, 700, 9_000, 20_000, 32_768, 0xFFFF] {
        let filled = a.roll_filled(take_len) as usize;
        let record: Vec<u8> = (0..depth)
            .map(|i| if i < depth - filled { 100 } else { [255u8, 0, 1][i % 3] })
            .collect();
        let (levels, pops, _, _) = roll_walk(&a, take_len, &record, None);
        assert_eq!(pops as usize, measure_pops_of(filled as u32) as usize, "take_len {take_len}");
        match levels {
            None => assert_eq!(filled, 0, "take_len {take_len}"),
            Some(l) => {
                assert!(filled >= 1);
                assert!(l.max < 100, "stale sample measured: take_len {take_len} {l:?}");
                assert_eq!(
                    l.n as usize,
                    filled.min(measure_pops_of(depth as u32) as usize),
                    "take_len {take_len}"
                );
            }
        }
    }
    // a record that is not roll (TAKE_LEN never given): the whole record, window start 0
    let c = cfg(depth as u32, [true, false], true, None);
    let mut plan = Plan::new(c).unwrap();
    let mut starts = Vec::new();
    walk_plan(&mut plan, |plan, _| {
        if let Step::Take { purpose: Purpose::Measure, window: w, .. } = plan.current() {
            starts.push((w.first(), w.win_len));
        }
    });
    assert_eq!(starts[0], (0, depth as u16), "the whole record from sample 0");
}

/// FFT: on a roll record the FFT takes the N written samples nearest to the display window
/// (its middle is sample 300), and only when N are written; a shorter written part skips the FFT
/// (fft_skipped_n).
#[test]
fn roll_fft_takes_the_n_written_samples_nearest_to_the_window() {
    let a = Acq {
        tb: crate::acq::ROLL_FROM_TB,
        depth: crate::acq::Depth::K32,
        ch_on: [true, true],
        mode: AcqMode::Sample,
        split: 0,
        seg_choice: 0,
        lp: 0,
    };
    let depth = a.depth.samples();
    let fft = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
    let record = vec![1u8; depth as usize];
    for (take_len, start) in [
        (0u16, None),
        (8_191, None),
        (8_192, Some(24_576)),
        (20_000, Some(12_768)),
        (0xFFFF, Some(0)),
    ] {
        let (_, _, wins, pops) = roll_walk(&a, take_len, &record, fft);
        if let Some(start) = start {
            assert_eq!((wins.len(), pops), (1, 8192), "take_len {take_len}");
            assert_eq!((wins[0].first(), wins[0].win_len), (start, 8192), "take_len {take_len}");
        } else {
            assert_eq!((wins.len(), pops), (0, 0), "take_len {take_len}");
        }
        let mut plan = Plan::new(cfg_roll(&a, fft)).unwrap();
        plan.set_partial(&a, crate::setup::Partial::Roll { take_len });
        assert_eq!(plan.fft_skipped_n().is_some(), start.is_none(), "take_len {take_len}");
    }
    let mut plan = Plan::new(cfg(depth, [true, false], false, fft)).unwrap();
    let mut starts = Vec::new();
    walk_plan(&mut plan, |plan, _| {
        if let Step::Take { purpose: Purpose::Fft, window: w, .. } = plan.current() {
            starts.push(w.first());
        }
    });
    assert_eq!(starts, [604], "not roll: the N samples around the window");
}

fn cfg_roll(a: &Acq, fft: Option<FftTake>) -> Config {
    Config {
        display: display(600),
        depth: a.depth.samples(),
        ch_on: [true, false],
        measure: true,
        measure_math: false,
        fft,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    }
}

fn acq_of(tb: Tb, depth: crate::acq::Depth, ch_on: [bool; 2], mode: AcqMode) -> Acq {
    Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 }
}

/// The deep records that a stop can cut, in the order of `CUT_ROWS`: K32 DUAL, K32 PEAK, K64
/// SINGLE.
fn deep_acqs() -> [Acq; 3] {
    use crate::acq::Depth;
    [
        acq_of(Tb::Us10, Depth::K32, [true, true], AcqMode::Sample),
        acq_of(Tb::Ms1, Depth::K32, [true, true], AcqMode::Peak),
        acq_of(Tb::Us10, Depth::K64, [true, false], AcqMode::Sample),
    ]
}

/// The written samples [lo, hi) of a cut record, as the rows (deep record, take_short,
/// take_len, lo, hi): hi = depth - sample_dom x take_short, lo = hi - sample_dom x take_len; a
/// saturated take_short puts the whole range below 0 (nothing written).
const CUT_ROWS: [(usize, u16, u16, i32, i32); 45] = [
    (0, 0, 32768, 0, 32768),
    (0, 0, 16384, 16384, 32768),
    (0, 0, 9000, 23768, 32768),
    (0, 0, 1000, 31768, 32768),
    (0, 0, 0, 32768, 32768),
    (0, 8192, 32768, -8192, 24576),
    (0, 8192, 16384, 8192, 24576),
    (0, 8192, 9000, 15576, 24576),
    (0, 8192, 1000, 23576, 24576),
    (0, 8192, 0, 24576, 24576),
    (0, 65535, 32768, -65535, -32767),
    (0, 65535, 16384, -49151, -32767),
    (0, 65535, 9000, -41767, -32767),
    (0, 65535, 1000, -33767, -32767),
    (0, 65535, 0, -32767, -32767),
    (1, 0, 16384, 0, 32768),
    (1, 0, 8192, 16384, 32768),
    (1, 0, 9000, 14768, 32768),
    (1, 0, 1000, 30768, 32768),
    (1, 0, 0, 32768, 32768),
    (1, 4096, 16384, -8192, 24576),
    (1, 4096, 8192, 8192, 24576),
    (1, 4096, 9000, 6576, 24576),
    (1, 4096, 1000, 22576, 24576),
    (1, 4096, 0, 24576, 24576),
    (1, 65535, 16384, -131070, -98302),
    (1, 65535, 8192, -114686, -98302),
    (1, 65535, 9000, -116302, -98302),
    (1, 65535, 1000, -100302, -98302),
    (1, 65535, 0, -98302, -98302),
    (2, 0, 32768, 0, 65536),
    (2, 0, 16384, 32768, 65536),
    (2, 0, 9000, 47536, 65536),
    (2, 0, 1000, 63536, 65536),
    (2, 0, 0, 65536, 65536),
    (2, 8192, 32768, -16384, 49152),
    (2, 8192, 16384, 16384, 49152),
    (2, 8192, 9000, 31152, 49152),
    (2, 8192, 1000, 47152, 49152),
    (2, 8192, 0, 49152, 49152),
    (2, 65535, 32768, -131070, -65534),
    (2, 65535, 16384, -98302, -65534),
    (2, 65535, 9000, -83534, -65534),
    (2, 65535, 1000, -67534, -65534),
    (2, 65535, 0, -65534, -65534),
];

/// What a plan of a cut deep record reads: the pops per measure read and lane, the FFT takes
/// and pops, and the measure levels of the codes read in measure read 0 (stale samples are code
/// 100).
struct CutRead {
    plan: Plan,
    m_pops: [[u32; 2]; 2],
    f_wins: Vec<Window>,
    f_pops: u32,
    levels: [Option<crate::meas_stream::SignalLevels>; 2],
}

/// Walks the plan of `a` like the fw (set_partial at the display take's READY) over a simulated
/// record whose samples outside [lo, hi) are code 100; every pop must lie inside [lo, hi).
fn read_cut_record(a: &Acq, row: (u16, u16, i32, i32), fft: Option<FftTake>) -> CutRead {
    let (short, len, lo, hi) = row;
    let depth = a.depth.samples();
    let hi = hi.clamp(0, depth as i32) as u32;
    let lo = lo.clamp(0, hi as i32) as u32;
    let record: Vec<u8> = (0..depth)
        .map(|i| if i < lo || i >= hi { 100 } else { [255u8, 0, 1][i as usize % 3] })
        .collect();
    let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {fft:?}");
    let mut plan = Plan::new(cfg(depth, a.ch_on, true, fft)).unwrap();
    let mut win = None;
    let mut levels = [
        crate::meas_stream::LevelHistogram::default(),
        crate::meas_stream::LevelHistogram::default(),
    ];
    let (mut m_pops, mut f_wins, mut f_pops) = ([[0u32; 2]; 2], Vec::new(), 0u32);
    walk_plan(&mut plan, |plan, step| match step {
        Step::Take { purpose, window, .. } => {
            win = if purpose == Purpose::Display { None } else { Some(window) };
            if purpose == Purpose::Fft {
                f_wins.push(window);
            }
        }
        Step::WaitReady => plan.set_partial(a, cut_rows_part(row, a.depth.samples())),
        Step::Pop { purpose: Purpose::Display, .. } => {}
        Step::Pop { purpose, lanes, first, count, read } => {
            let at = win.unwrap().first() as u32 + first;
            assert!(
                at >= lo && at + u32::from(count) <= hi,
                "{ctx}: {purpose:?} pops [{at}, +{count}) stale"
            );
            if purpose != Purpose::Measure {
                f_pops += u32::from(count);
                return;
            }
            for lane in lanes.into_iter().flatten().map(Lane::slot) {
                m_pops[read.min(1) as usize][lane] += u32::from(count);
                if read == 0 {
                    let pops: Vec<u16> = record[at as usize..][..count as usize]
                        .iter()
                        .map(|&c| u16::from(c))
                        .collect();
                    levels[lane].add(&pops);
                }
            }
        }
        _ => {}
    });
    let levels = [levels[0].finish(), levels[1].finish()];
    CutRead { plan, m_pops, f_wins, f_pops, levels }
}

fn cut_rows_part(row: (u16, u16, i32, i32), depth: u32) -> crate::setup::Partial {
    let samples = Samples::within(row.2, row.3, depth);
    crate::setup::Partial::Cut { samples, triggered: true }
}

const FFTS: [Option<FftSize>; 3] = [None, Some(FftSize::K8), Some(FftSize::K16)];

fn fft_take(size: Option<FftSize>) -> Option<FftTake> {
    size.map(|size| FftTake { size, source: FftSource::Ch1 })
}

/// Measure of a held non-roll deep record cut by a stop request reads only its written samples
/// [lo, hi) (`CUT_ROWS`: K32 DUAL, K32 PEAK, K64 SINGLE x take_short 0 / half the post part /
/// saturated x take_len full / half / 9000 / 1000 / 0, FFT off / 8K / 16K): every pop lies in
/// [lo, hi), the levels never see a stale sample, and each measured lane reads the written part
/// (K64: at most 65535 pops) in measure read 0 and again in read 1, except a lane kept in RAM.
#[test]
fn cut_deep_measure_reads_the_written_part_only() {
    let acqs = deep_acqs();
    for (n, short, len, lo, hi) in CUT_ROWS {
        let a = acqs[n];
        assert!(a.derive().deep() && !a.roll(crate::acq::Sweep::Normal, false), "{a:?}");
        // the register columns map to the written range as the rows say (sample_dom,
        // saturation)
        assert_eq!(crate::window::written_until(&a, len, short), (lo, hi), "{a:?} {len} {short}");
        let valid = (hi.clamp(0, a.depth.samples() as i32) - lo.clamp(0, hi.max(0))) as u32;
        let complete = (lo, hi) == (0, a.depth.samples() as i32);
        for size in FFTS {
            let r = read_cut_record(&a, (short, len, lo, hi), fft_take(size));
            let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {size:?}");
            for l in r.levels.into_iter().flatten() {
                assert!(l.max < 100 || complete, "{ctx}: stale sample measured {l:?}");
            }
            let pops = measure_pops_of(valid);
            let kept_in_ram = size.is_none() && valid <= u32::from(MEASURE_MAX_POPS);
            let mut expected = [[0u32; 2]; 2];
            for lane in (0..2).filter(|&l| a.ch_on[l] && valid > 0) {
                expected[0][lane] = pops;
                expected[1][lane] = if kept_in_ram { 0 } else { pops };
            }
            assert_eq!(r.m_pops, expected, "{ctx}: measure pops");
        }
    }
}

/// The FFT of a cut deep record takes the N written samples nearest to the display window (its
/// middle is sample 4700) when N are written, else it is skipped and nothing is popped for it.
#[test]
fn cut_deep_fft_takes_the_written_samples_nearest_to_the_window() {
    let acqs = deep_acqs();
    let mut cut_ffts = 0;
    for (n, short, len, lo, hi) in CUT_ROWS {
        let a = acqs[n];
        let hi_w = hi.clamp(0, a.depth.samples() as i32) as u32;
        let valid = hi_w - lo.clamp(0, hi_w as i32) as u32;
        let complete = (lo, hi) == (0, a.depth.samples() as i32);
        for size in FFTS {
            let r = read_cut_record(&a, (short, len, lo, hi), fft_take(size));
            let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {size:?}");
            match size {
                Some(s) if valid >= u32::from(s.n()) => {
                    let around = if s == FftSize::K8 { 604 } else { 0 };
                    let start = around.min(hi - i32::from(s.n())).max(lo);
                    assert!(
                        r.f_wins.iter().all(|w| (w.first(), w.win_len) == (start, s.n())),
                        "{ctx}: {:?}",
                        r.f_wins
                    );
                    assert_eq!(r.f_pops, u32::from(s.n()) * u32::from(s.reads()), "{ctx}");
                    cut_ffts += u32::from(!complete);
                }
                Some(_) => {
                    assert_eq!((r.f_wins.len(), r.f_pops), (0, 0), "{ctx}: FFT of fewer than N");
                    assert!(r.plan.fft_skipped_n().is_some(), "{ctx}");
                }
                None => assert!(r.f_wins.is_empty(), "{ctx}"),
            }
        }
    }
    assert!(cut_ffts > 0, "no FFT of a cut record: the FFT rows check nothing");
}

/// Records that fit one slot (S16K DUAL / SINGLE / PEAK) are not deep: set_partial leaves the
/// plan whole (the same steps as without it) and no FFT is skipped.
#[test]
fn slot_records_are_never_cut() {
    use crate::acq::Depth;
    let single = Tb::ALL
        .into_iter()
        .map(|tb| acq_of(tb, Depth::S16K, [true, false], AcqMode::Sample))
        .find(|a| a.derive().regs.interleave);
    // the HDS2202 has no SINGLE record
    assert_eq!(single.is_some(), !crate::is_hds2202());
    let s16p = acq_of(Tb::Ms1, Depth::S16K, [true, true], AcqMode::Peak);
    assert!(s16p.derive().peak_active(), "{s16p:?}");
    let dual = acq_of(Tb::Us10, Depth::S16K, [true, true], AcqMode::Sample);
    let mut slot_cases = 0;
    for a in [dual, s16p].into_iter().chain(single) {
        assert!(!a.derive().deep() && !a.may_be_cut(), "{a:?}");
        let depth = a.depth.samples();
        let dom = a.derive().sample_dom();
        let cap = (depth / dom) as u16;
        let post = (i64::from(depth) - i64::from(a.derive().trig_sample)) as u32 / dom;
        for short in [0u16, (post / 2) as u16, 0xFFFF] {
            for len in [cap, cap / 2, 9000, 1000, 0] {
                for size in FFTS {
                    let walk = |cut: bool| {
                        let mut plan =
                            Plan::new(cfg(depth, a.ch_on, true, fft_take(size))).unwrap();
                        let mut steps = Vec::new();
                        walk_plan(&mut plan, |plan, step| {
                            if cut && step == Step::WaitReady {
                                let taken = crate::window::TakenRecord {
                                    len,
                                    start: 0,
                                    reference: short & 0x7FFF,
                                    triggered: true,
                                };
                                plan.set_partial(
                                    &a,
                                    crate::setup::Partial::of(&a, false, || taken),
                                );
                            }
                            steps.push(plan.current());
                        });
                        (steps, plan.valid, plan.fft_skipped_n().is_some())
                    };
                    let (whole, cut) = (walk(false), walk(true));
                    let ctx = std::format!("{a:?} len {len} short {short} fft {size:?}");
                    assert_eq!(cut, whole, "{ctx}: set_partial changed the plan");
                    assert_eq!((cut.1, cut.2), (None, false), "{ctx}: cut or FFT skipped");
                    slot_cases += 1;
                }
            }
        }
    }
    let records = if crate::is_hds2202() { 2 } else { 3 }; // S16K DUAL, PEAK, SINGLE
    assert_eq!(slot_cases, records * 3 * 5 * 3);
}

/// A record that is not deep: its part changes nothing.
#[test]
fn whole_part_of_a_4k_record_changes_nothing() {
    use crate::acq::Depth;
    let k4 = acq_of(Tb::Us10, Depth::K4, [true, true], AcqMode::Sample);
    let samples = k4.depth.samples();
    let mut plan = Plan::new(cfg(samples, [true, true], true, None)).unwrap();
    plan.done();
    let whole = crate::setup::Partial::of(&k4, false, || unreachable!());
    plan.set_partial(&k4, whole);
    assert_eq!((plan.valid, plan.measure_pops()), (None, samples));
}

/// A SINGLE record as large as its ring holds one sample less for certain. Its FFT is that of a
/// whole record: N points around the display window, also when N is the record's length; measure
/// and its replay leave the last sample out. Table: the 16K and 8K records in segments, the 64K
/// record.
#[test]
fn full_ring_record_keeps_its_fft() {
    use crate::acq::Depth;
    if crate::is_hds2202() {
        return; // no SINGLE record, so none as large as its ring
    }
    for (depth, seg_choice, size, start) in [
        (Depth::S16K, 2, FftSize::K16, 0),
        (Depth::S16K, 2, FftSize::K8, 604),
        (Depth::S8K, 3, FftSize::K8, 0),
        (Depth::K64, 0, FftSize::K16, 0),
    ] {
        let a = Tb::ALL
            .into_iter()
            .map(|tb| Acq {
                tb,
                depth,
                ch_on: [true, false],
                mode: AcqMode::Sample,
                split: 0,
                seg_choice,
                lp: 0,
            })
            .find(|a| {
                a.derive().regs.single() && 2 * a.derive().regs.ring_elems() == depth.samples()
            })
            .expect("a record as large as its ring");
        let ring = a.derive().regs.ring_elems();
        // the trigger in the middle: post = ring / 2 - 1 elements after it, a full ring from
        // the next element on
        let part = crate::setup::Partial::of(&a, false, || crate::window::TakenRecord {
            len: ring as u16,
            start: 0,
            reference: (ring / 2) as u16,
            triggered: true,
        });
        assert_eq!(part.samples(&a), Samples::whole(depth.samples() - 1));
        let fft = Some(FftTake { size, source: FftSource::Ch1 });
        let seen = steps_cut(cfg(depth.samples(), a.ch_on, true, fft), &a, part);
        let starts: Vec<_> = seen
            .iter()
            .filter_map(|s| match s {
                Step::Take { purpose: Purpose::Fft, window, .. } => Some(window.first()),
                _ => None,
            })
            .collect();
        assert_eq!(starts, vec![start; size.reads() as usize], "{a:?} {size:?}");
        // every row measures, by pops or (the FFT lane is the measured one) by the replay of
        // its FFT input codes; neither reaches the record's last sample
        let mut measured = 0;
        for s in seen {
            let end = match s {
                Step::Pop { purpose: Purpose::Measure, first, count, .. } => {
                    first + u32::from(count)
                }
                Step::Replay { first, count, .. } => u32::from(first) + u32::from(count),
                _ => continue,
            };
            measured += 1;
            assert!(end < depth.samples(), "{a:?} {s:?}");
        }
        assert!(measured > 0, "{a:?} {size:?}: no measure step");
    }
}

/// A full ring gives the sample before the first one as the last point (`Plan::fft`). Rect: the
/// spectrum is that of N samples in a row, one sample earlier. Hann, FlatTop: that of the
/// record with its true last sample.
#[test]
fn the_last_point_of_a_full_ring_does_not_change_the_spectrum() {
    use crate::fft::Window;
    use crate::fft_mcu::{Fold, M, Run};
    let cols = |size: FftSize, win, codes: &[f64]| {
        let pops: Vec<u16> = codes.iter().map(|&c| c.round() as i16 as u16).collect();
        let mut arena = std::boxed::Box::new([[0i16; 2]; M]);
        let mut r = Run::view(size, win, Fold::default());
        for read in 0..size.reads() {
            r.load(read, 0, &pops, &mut arena);
            for step in ComputeStep::ALL {
                r.compute(read, step, &mut arena, &mut { crate::fft_mcu::Lines::EMPTY });
            }
        }
        *r.cols()
    };
    for size in [FftSize::K8, FftSize::K16] {
        let n = size.n() as usize;
        for win in [Window::Rect, Window::Hann, Window::FlatTop] {
            // no whole number of periods; line[0] is the sample before the record
            let line: Vec<f64> = (0..=n).map(|i| 100.0 * (i as f64 * 0.0371).sin()).collect();
            let mut ring = line[1..].to_vec();
            ring[n - 1] = line[0];
            let want = if win == Window::Rect { &line[..n] } else { &line[1..] };
            let want = cols(size, win, want);
            let off = |codes: &[f64]| {
                let got = cols(size, win, codes);
                got.iter().zip(&want).map(|(a, b)| (a - b).abs()).max().unwrap()
            };
            // 8 / 64 octave of power = 0.4 dB: rounding in the lowest columns
            assert!(off(&ring) <= 8, "{size:?} {win:?}");
            if win == Window::Rect {
                ring[n - 1] = ring[n - 2];
                let copied = off(&ring);
                assert!(copied > 64, "{size:?}: a copied neighbour is worse, {copied}");
            }
        }
    }
}

/// The steps of a plan that learns the written part at the display take's READY.
fn steps_cut(c: Config, a: &Acq, part: crate::setup::Partial) -> Vec<Step> {
    let (mut p, mut v) = (Plan::new(c).unwrap(), Vec::new());
    walk_plan(&mut p, |p, _| {
        if p.current() == Step::WaitReady {
            p.set_partial(a, part);
        }
        v.push(p.current());
    });
    v
}
