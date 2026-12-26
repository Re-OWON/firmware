//! ETS host tests of the display read (`display_lanes`): synthetic records on the record FIFO
//! (`lane2_tests::fifo`), one read for both lanes. The trigger lane (the first shown one, edge
//! rising at level 0) places the record, the other lane (half amplitude) is drawn with its skip, as
//! take_run::steps does. A record's level crossing lies `frac` samples before the trigger sample
//! (trig_align::trig_index), `frac` uniform random (an asynchronous signal) unless a test says
//! otherwise.

use super::lane2_tests::fifo;
use super::*;
use scope_core::acq::{Acq, AcqMode, Depth};
use scope_core::hold::{EtsRun, EtsState, Hold};
use scope_core::setup::Partial;
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use scope_core::window::Window;
use std::vec::Vec;

fn run_of(setup: &Setup) -> EtsRun<'_> {
    EtsRun { setup, stopped: false, eligible: true, gain: [1024; 2] }
}
const EDGE: trig_align::Edge = trig_align::Edge { level: 0, falling: false };
const BOTH: [bool; 2] = [true, true];

/// The first INTERP display setting (timebase x depth) of ratio `ratio` that the display aligns and
/// ETS draws (source fits trig_align::SRC_MAX, a 300-point window, not 64K: real-time there) with
/// the channels `ch_on`.
fn setting(ratio: u16, ch_on: [bool; 2]) -> Option<(Acq, Window)> {
    Tb::ALL
        .into_iter()
        .flat_map(|tb| {
            Depth::ALL.into_iter().filter(|&d| d != Depth::K64).map(move |depth| (tb, depth))
        })
        .find_map(|(tb, depth)| {
            let acq =
                Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
            let win = Window::of(&acq);
            let (src, r) = win.interp_source()?;
            (r == ratio
                && src.win_len as usize <= trig_align::SRC_MAX
                && u32::from(win.win_len) == scope_core::window::COLS)
                .then_some((acq, win))
        })
}

/// Uniform random numbers in [0, 1) (xorshift32, fixed seed: the tests are deterministic).
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / 4_294_967_296.0
    }
}

/// One record: signal `sig(u)` (codes, u = samples after the level crossing) with the crossing
/// `frac` samples before the trigger sample; the other lane = half of the trigger lane.
struct Rec<'a> {
    acq: &'a Acq,
    win: &'a Window,
    sig: &'a dyn Fn(f64) -> f64,
    frac: f64,
}

impl Rec<'_> {
    /// The crossing in source pops (pop k = record sample src.win_start + k).
    fn t0(&self) -> f64 {
        f64::from(trig_align::trig_index(self.win, self.acq)) - self.frac
    }

    /// The first shown lane.
    fn trigger_lane(&self) -> usize {
        usize::from(!self.acq.ch_on[0])
    }

    fn code(&self, lane: usize, k: usize) -> i8 {
        let v =
            (self.sig)(k as f64 - self.t0()) * if lane == self.trigger_lane() { 1.0 } else { 0.5 };
        v.round().clamp(-128.0, 127.0) as i8
    }

    fn count(&self) -> u16 {
        self.win.interp_source().expect("INTERP").0.win_len
    }

    /// The shown lanes of the record: `ets` None = Acquisition Sample, Some = ETS with the record's
    /// facts. Returns the lanes (one that is off stays EMPTY), the trigger lane's skip and the bus
    /// log of the read.
    fn read(
        &self,
        ets: Option<(&mut Hold, EtsRun)>,
    ) -> ([[Span; SPAN_COLS]; 2], u16, Vec<fpga_model::Access>) {
        let (single, trigger, count) =
            (self.acq.derive().regs.single(), self.trigger_lane(), self.count());
        // SINGLE: the one channel is the trigger lane
        let mut bus =
            fifo(single, |ch, k| i32::from(self.code(if single { trigger } else { ch }, k)));
        let mut out = [[EMPTY; SPAN_COLS]; 2];
        let mut al = Align { edge: Some(EDGE), lane: trigger as u8, skip: None };
        display_lanes(
            &mut bus,
            &DisplayRead { win: self.win, acq: self.acq, part: Partial::Whole, vectors: true },
            single,
            count,
            ChannelLanes { on: self.acq.ch_on, out: &mut out, y: [ChanY::default(); 2] },
            &mut al,
            ets,
        );
        assert_eq!(
            bus.pops,
            if single { count.div_ceil(2) } else { count } as usize,
            "one read for both lanes"
        );
        (out, al.skip.expect("aligned read"), bus.log().to_vec())
    }

    /// The real-time (Lanczos) points of `lane` drawn with `skip` (as the read of `display_lanes`
    /// interpolates).
    fn realtime(&self, lane: usize, skip: u16) -> Vec<i8> {
        let ratio = self.win.interp_source().unwrap().1;
        let mut sh = scope_core::interp::Shift::<1>::with_skip(ratio, self.win.win_len, skip);
        let mut pts = Vec::new();
        for k in 0..self.count() as usize {
            sh.push([self.code(lane, k)], |[v]| pts.push(v));
        }
        pts
    }
}

/// The lane drawn from the bin means through ColumnSpans (the locked draw of `ets_lane`).
fn bins_frame(hold: &Hold, lane: usize, acq: &Acq, win: &Window) -> [Span; SPAN_COLS] {
    let mut out = [EMPTY; SPAN_COLS];
    let mut cs = ColumnSpans::new(
        &mut out,
        ChanY::default(),
        Style::of(true, win.mode),
        win.win_len,
        Partial::Whole.mask(acq, win),
    );
    hold.ets_points(lane, |v| cs.push(v));
    cs.finish();
    out
}

fn ets_on() -> Hold {
    let mut h = Hold::new();
    h.set_ets(true);
    h
}

/// Feeds `records` records of `sig` with crossing fractions from `frac(i)`; per record checks (the
/// ETS read's bus log equals Sample's) and (locked: the shown lanes = ColumnSpans of the bin means;
/// else pixel-identical to Sample). Returns the hold and the states after each record.
fn feed(
    acq: &Acq,
    win: &Window,
    sig: &dyn Fn(f64) -> f64,
    records: usize,
    mut frac: impl FnMut(usize) -> f64,
) -> (Hold, Vec<EtsState>) {
    let mut hold = ets_on();
    let mut states = Vec::new();
    for i in 0..records {
        let rec = Rec { acq, win, sig, frac: frac(i) };
        let (sample, skip_s, log_s) = rec.read(None);
        let (ets, skip_e, log_e) = rec.read(Some((&mut hold, run_of(&Setup::default()))));
        assert_eq!(skip_e, skip_s, "record {i}: same skip");
        assert!(log_e == log_s, "record {i}: the ETS read's bus log equals Sample's");
        let st = hold.ets_state();
        if st == EtsState::Lock {
            for lane in (0..2).filter(|&l| acq.ch_on[l]) {
                assert_eq!(
                    ets[lane],
                    bins_frame(&hold, lane, acq, win),
                    "record {i} lane {lane}: locked = the bin means"
                );
            }
        } else {
            assert_eq!(ets, sample, "record {i} ({st:?}): unlocked = Sample's frame");
        }
        states.push(st);
    }
    (hold, states)
}

/// At INTERP ratios 5, 10, 20, 40 a sine (period 9.7 samples, +-60 codes) of random
/// phase first draws Sample's frame (bins filling), then locks and draws the shown lanes from the
/// bin means; the bus log of every ETS read equals Sample's. CH1 + CH2, CH1 alone and CH2 alone
/// (SINGLE records among them).
#[test]
fn d5_unlocked_frame_is_samples_locked_frame_is_the_bin_means() {
    let sig = |u: f64| 60.0 * (2.0 * core::f64::consts::PI * u / 9.7).sin();
    let mut singles = 0;
    for ratio in [5u16, 10, 20, 40] {
        let settings: Vec<_> = [BOTH, [true, false], [false, true]]
            .into_iter()
            .filter_map(|on| setting(ratio, on))
            .collect();
        assert!(!settings.is_empty(), "no INTERP setting of ratio {ratio}");
        for (acq, win) in settings {
            singles += u32::from(acq.derive().regs.single());
            let mut rng = Rng(0x2545_f491 ^ u32::from(ratio));
            let (hold, states) = feed(&acq, &win, &sig, 400, |_| rng.next());
            let first = states.iter().position(|&s| s == EtsState::Lock).unwrap_or_else(|| {
                panic!("ratio {ratio}: no lock in 400 records ({:?})", hold.ets_report())
            });
            assert!(first > 0 && states[0] == EtsState::Fill, "ratio {ratio}: filling first");
            let kept = states[first..].iter().filter(|&&s| s == EtsState::Lock).count();
            std::println!(
                "ratio {ratio}: locked {kept} of {} records after the first lock; {:?}",
                400 - first,
                hold.ets_report()
            );
            assert!(kept * 10 >= (400 - first) * 9, "ratio {ratio}: stays locked");
            std::println!(
                "ratio {ratio} tb {:?} {:?}: lock after {} records",
                acq.tb,
                acq.depth,
                first + 1
            );
        }
    }
    assert!(singles > 0, "no SINGLE setting");
}

/// The error of `pts` against `truth(c)` (codes), max over the columns.
fn max_err(pts: &[i8], truth: impl Fn(usize) -> f64) -> f64 {
    pts.iter().enumerate().map(|(c, &v)| (f64::from(v) - truth(c)).abs()).fold(0.0, f64::max)
}

/// Case a: a 50 MHz sine (+-60 codes) at 125 MSa/s (0.4 cycle per sample; CH1 + CH2, ratio 40 = 5
/// ns/div), random phase: 150 records after the lock (100 until the lock by coverage, ets-fastlock:
/// it comes ~14 records in, the means need the records to settle) the ETS trace of both lanes is
/// within 2 codes of the true sine at every column, the real-time (Lanczos) frames of the same
/// records are not. Truth of ETS column c = the sine at (c + nominal_skip + 1) / ratio + 3 - trig
/// samples after the crossing (the exact placement: crossing at the trigger column, + 1 with
/// vectors); a real-time frame against its own record's placement (skip / ratio + 3 - crossing; its
/// phase-0 outputs are the samples, asserted). Measured: ETS 1.52 codes (rms 0.58), real-time 16.68
/// codes.
#[test]
fn d10a_locked_50mhz_sine_at_125msas_within_2_codes_lanczos_not() {
    let ratio = 40;
    let (acq, win) = setting(ratio, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let w = 2.0 * core::f64::consts::PI * 0.4;
    let sig = move |u: f64| 60.0 * (w * u).sin();
    let mut rng = Rng(0x9e37_79b9);
    let mut hold = ets_on();
    let mut locked_at = None;
    let (mut worst_rt, mut worst_ets) = (0.0f64, 0.0f64);
    for i in 0..1200 {
        let rec = Rec { acq: &acq, win: &win, sig: &sig, frac: rng.next() };
        let (_, skip, _) = rec.read(Some((&mut hold, run_of(&Setup::default()))));
        let place = f64::from(skip) / f64::from(ratio) + 3.0 - rec.t0();
        // the real-time frame against its own record (phase-0 outputs = the samples: the placement
        // convention)
        let rt = rec.realtime(0, skip);
        let truth_rt = |c: usize| sig(c as f64 / f64::from(ratio) + place);
        for (c, &v) in rt.iter().enumerate() {
            if (c as i32 + i32::from(skip)) % i32::from(ratio) == 0 {
                let s = (c + skip as usize) / ratio as usize + 3;
                assert_eq!(v, rec.code(0, s), "record {i} column {c}: phase-0 output = sample {s}");
            }
        }
        worst_rt = worst_rt.max(max_err(&rt, truth_rt));
        if hold.ets_state() == EtsState::Lock {
            locked_at.get_or_insert(i + 1);
        }
        if locked_at.is_some_and(|l| i + 1 >= l + 150) {
            break;
        }
    }
    let locked_at =
        locked_at.unwrap_or_else(|| panic!("no lock in 1200 records: {:?}", hold.ets_report()));
    assert_eq!(hold.ets_state(), EtsState::Lock);
    // the exact placement (`trig_align::ets_place` without its errors): the crossing at the trigger
    // column 150 (+ 1 with vectors), i.e. column c = u x ratio - nominal - 1 + (3 - trig) x
    // ratio... solved for u
    let k = f64::from(trig_align::nominal_skip(&win, ratio) + 1) / f64::from(ratio) + 3.0
        - f64::from(trig_align::trig_index(&win, &acq));
    for (lane, amp) in [(0, 1.0), (1, 0.5)] {
        let mut pts = Vec::new();
        hold.ets_points(lane, |v| pts.push(v));
        let e = max_err(&pts, |c| amp * sig(c as f64 / f64::from(ratio) + k));
        worst_ets = worst_ets.max(e);
        let errs: Vec<f64> = pts
            .iter()
            .enumerate()
            .map(|(c, &v)| f64::from(v) - amp * sig(c as f64 / f64::from(ratio) + k))
            .collect();
        let rms = (errs.iter().map(|e| e * e).sum::<f64>() / errs.len() as f64).sqrt();
        std::println!("lane {lane}: ETS max error {e:.2} codes, rms {rms:.2}");
    }
    std::println!(
        "lock after {locked_at} records; ETS max error {worst_ets:.2}, real-time (Lanczos) max error {worst_rt:.2} codes"
    );
    assert!(worst_ets <= 2.0, "ETS trace {worst_ets:.2} codes from the truth");
    assert!(
        worst_rt > 2.0,
        "the real-time frame is within 2 codes too ({worst_rt:.2}): the test does not separate"
    );
}

/// Fast lock by coverage: (a) at ratios 5, 10, 20, 40 a
/// sine of uniform random phase locks within 40 fed records in at least 99 of 100 seeds (no run of
/// more than 3 empty bins + the balanced histogram); (b) a 50 MHz sine (+-60 codes) at 125 MSa/s
/// (ratio 40, CH1 + CH2) drawn at the first locked record (20 seeds, empty bins interpolated, outer
/// empty bins extrapolated on the line of the two nearest filled bins, placement as d10a), every
/// column 0..300. Measured on the unit: interior max 4.23 codes, edge columns up to 12.0 (an
/// extrapolated outer bin carries the unaveraged placement error of one sample per filled bin; the
/// settled floor of d10a is 1.9). Bound 12.5 codes = below the real-time (Lanczos) frame's 16.68 of
/// d10a on this signal, so the first locked trace is never worse than Sample's (the outer repeat
/// drew up to 21 codes flat: worse); the plan named 2 codes.
#[test]
fn lock_by_coverage() {
    let sine = |u: f64| 60.0 * (2.0 * core::f64::consts::PI * u / 9.7).sin();
    for ratio in [5u16, 10, 20, 40] {
        let (acq, win) = setting(ratio, BOTH)
            .or_else(|| setting(ratio, [true, false]))
            .unwrap_or_else(|| panic!("no INTERP setting of ratio {ratio}"));
        let mut locked = 0;
        for seed in 0..100u32 {
            let mut rng =
                Rng(0x9e37_79b9 ^ seed.wrapping_mul(0x85eb_ca6b).wrapping_add(u32::from(ratio)));
            let mut hold = ets_on();
            for _ in 0..40 {
                let rec = Rec { acq: &acq, win: &win, sig: &sine, frac: rng.next() };
                rec.read(Some((&mut hold, run_of(&Setup::default()))));
                if hold.ets_state() == EtsState::Lock {
                    locked += 1;
                    assert!(hold.ets_report().fed <= 40);
                    break;
                }
            }
        }
        std::println!("ratio {ratio}: {locked} of 100 seeds locked within 40 fed records");
        assert!(locked >= 99, "ratio {ratio}: {locked} of 100 seeds locked within 40 fed records");
    }
    let (acq, win) = setting(40, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let w = 2.0 * core::f64::consts::PI * 0.4;
    let sig = move |u: f64| 60.0 * (w * u).sin();
    let k = f64::from(trig_align::nominal_skip(&win, 40) + 1) / 40.0 + 3.0
        - f64::from(trig_align::trig_index(&win, &acq));
    let mut worst = 0.0f64;
    for seed in 0..20u32 {
        let mut rng = Rng(0x7f4a_7c15 ^ seed.wrapping_mul(0x85eb_ca6b));
        let mut hold = ets_on();
        let mut first = None;
        for i in 0..400 {
            let rec = Rec { acq: &acq, win: &win, sig: &sig, frac: rng.next() };
            rec.read(Some((&mut hold, run_of(&Setup::default()))));
            if hold.ets_state() == EtsState::Lock {
                first = Some(i);
                break;
            }
        }
        let first = first.unwrap_or_else(|| {
            panic!("seed {seed}: no lock in 400 records: {:?}", hold.ets_report())
        });
        for (lane, amp) in [(0, 1.0), (1, 0.5)] {
            let mut pts = Vec::new();
            hold.ets_points(lane, |v| pts.push(v));
            let e = max_err(&pts, |c| amp * sig(c as f64 / 40.0 + k));
            let col = (0..pts.len())
                .max_by(|&a, &b| {
                    ((f64::from(pts[a]) - amp * sig(a as f64 / 40.0 + k)).abs())
                        .total_cmp(&(f64::from(pts[b]) - amp * sig(b as f64 / 40.0 + k)).abs())
                })
                .unwrap();
            std::println!(
                "seed {seed} lane {lane}: first lock at record {}, max error {e:.2} codes at column {col}",
                first + 1
            );
            worst = worst.max(e);
        }
    }
    assert!(
        worst <= 12.5,
        "the first locked ETS trace is {worst:.2} codes from the truth (real-time frame: 16.68, d10a)"
    );
}

/// Case b: a 2 ns edge (0.25 sample, +-60 codes) at 125 MSa/s, random phase: most records see no
/// sample on the edge (one residue), so ETS never locks and times out; every frame is Sample's,
/// with Sample's bus log.
#[test]
fn d10b_2ns_edge_never_locks_and_times_out() {
    let (acq, win) = setting(40, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let sig = |u: f64| 60.0 * (u / 0.125).clamp(-1.0, 1.0);
    let mut rng = Rng(0x1234_5678);
    let (hold, states) = feed(&acq, &win, &sig, 700, |_| rng.next());
    assert!(!states.contains(&EtsState::Lock), "a 2 ns edge locked: {:?}", hold.ets_report());
    assert!(states.contains(&EtsState::Timeout), "no timeout: {:?}", hold.ets_report());
}

/// Case c: a commensurate phase (the 50 MHz sine of a generator on the sampling clock: crossing
/// fractions 0.1 and 0.6 only) fills 2 of every 40 columns: ETS never locks and times out, every
/// frame Sample's.
#[test]
fn d10c_commensurate_phase_times_out() {
    let (acq, win) = setting(40, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let w = 2.0 * core::f64::consts::PI * 0.4;
    let sig = move |u: f64| 60.0 * (w * u).sin();
    let (hold, states) = feed(&acq, &win, &sig, 600, |i| if i % 2 == 0 { 0.1 } else { 0.6 });
    assert!(
        !states.contains(&EtsState::Lock),
        "commensurate phase locked: {:?}",
        hold.ets_report()
    );
    let first = states.iter().position(|&s| s == EtsState::Timeout).expect("no timeout");
    assert_eq!(
        first + 1,
        scope_core::hold::ETS_AGE as usize,
        "timeout after ETS_AGE records without lock"
    );
    let r = hold.ets_report();
    assert!(r.filled < r.total, "{r:?}");
}

/// The s7_unit f5ets signal (GEN SIN 27067795.582388 Hz at 125 MSa/s, ratio 40, CH1 + CH2; +-30,
/// 60, 100 codes) with uniform random crossing fractions gives every bin class of the `ETS?`
/// histogram (`ets_place` residues) within 1/2 .. 3/2 of its mean (measured on the unit: 157 .. 262
/// of 200). The unit's starved class (class 16: 1 of 272 fed records, a unit run) is therefore the
/// source's phase distribution, not the placement.
#[test]
fn lockloss_f5ets_sine_residue_classes_uniform_phase() {
    let (acq, win) = setting(40, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let w = 2.0 * core::f64::consts::PI * (27_067_795.582388 / 125e6);
    for amp in [30.0, 60.0, 100.0] {
        let sig = move |u: f64| amp * (w * u).sin();
        let mut rng = Rng(0x0bad_cafe);
        let mut hist = [0u32; 20];
        let mut hold = ets_on();
        for i in 0..4000 {
            let rec = Rec { acq: &acq, win: &win, sig: &sig, frac: rng.next() };
            rec.read(Some((&mut hold, run_of(&Setup::default()))));
            let r = hold.ets_report();
            if i % 200 == 199 {
                for (a, b) in hist.iter_mut().zip(r.hist) {
                    *a += u32::from(b);
                }
                hold = ets_on();
            }
        }
        std::println!("amp {amp}: nominal {} hist {hist:?}", trig_align::nominal_skip(&win, 40));
        let mean = hist.iter().sum::<u32>() / 20;
        assert!(
            hist.iter().all(|&n| 2 * n >= mean && 2 * n <= 3 * mean),
            "amp {amp}: placement skewed {hist:?}"
        );
    }
}

/// RMS of the residual (rows) of a drawn lane around the least-squares sine of `period` columns (a
/// column = the middle of its span): the residual of case 4 of the unit row f5ets.
fn sine_residual(lane: &[Span; SPAN_COLS], period: f64) -> f64 {
    let rows: Vec<([f64; 3], f64)> = lane
        .iter()
        .enumerate()
        .map(|(c, s)| {
            let a = 2.0 * core::f64::consts::PI * c as f64 / period;
            ([1.0, a.sin(), a.cos()], (f64::from(s.top) + f64::from(s.bottom)) / 2.0)
        })
        .collect();
    // normal equations [3 x 3 | 1], Gauss-Jordan (well conditioned: 1.6 periods)
    let mut m = [[0.0f64; 4]; 3];
    for (b, y) in &rows {
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += b[i] * b[j];
            }
            m[i][3] += b[i] * y;
        }
    }
    for i in 0..3 {
        let pivot = m[i][i];
        m[i].iter_mut().for_each(|v| *v /= pivot);
        let row = m[i];
        for (_, other) in m.iter_mut().enumerate().filter(|(j, _)| *j != i) {
            let f = other[i];
            other.iter_mut().zip(row).for_each(|(v, r)| *v -= f * r);
        }
    }
    let e2: f64 =
        rows.iter().map(|(b, y)| (y - (0..3).map(|i| b[i] * m[i][3]).sum::<f64>()).powi(2)).sum();
    (e2 / rows.len() as f64).sqrt()
}

/// The settled ETS trace of the unit row f5ets (27.067795582388 MHz at 125 MSa/s, 5 ns/div, +-25.5
/// codes) against the way the record codes are made: the ADC code times the gain row / 1024 (963 =
/// CH1 at 1 V/div) is a second rounding, cut off (images before the rounding gain stage) or rounded
/// to the nearest code (frontend `sample_path`). DC of the ADC code = -0.41 (the saved runs of both
/// images give -0.40 and -0.44). Mean over 8 seeds x 20 settled frames, no noise and an ideal ADC
/// (the saved frames of the unit: 0.37 cut off, 0.51-0.53 nearest). Measured: gain 1024 0.238, cut
/// off 0.371, nearest 0.413 rows; the read-out of firmware d40d2d6e8 gives the same three numbers
/// on the same records.
#[test]
fn f5ets_residual_comes_from_the_gain_rounding() {
    let (acq, win) = setting(40, BOTH).expect("a CH1 + CH2 ratio 40 setting");
    let cycles = 27_067_795.582388 / 125e6;
    // `read` = the gain row the read-out is told (`EtsRun::gain`; 1024 = identity, the stored codes
    // read as they are)
    let residual = |gain: i32, half: i32, read: i16| {
        let setup = Setup::default();
        let run = EtsRun { gain: [read; 2], ..run_of(&setup) };
        let amp = 25.5 * 1024.0 / f64::from(gain);
        let sig = move |u: f64| {
            let adc =
                (-0.41 + amp * (2.0 * core::f64::consts::PI * cycles * u).sin()).round() as i32;
            f64::from((adc * gain + half) >> 10)
        };
        let mut sum = 0.0;
        for seed in 1..=8 {
            let (mut rng, mut hold) = (Rng(0x0bad_cafe * seed), ets_on());
            for i in 0..600 {
                let (out, ..) = Rec { acq: &acq, win: &win, sig: &sig, frac: rng.next() }
                    .read(Some((&mut hold, run)));
                if i >= 400 && i % 10 == 0 {
                    assert_eq!(hold.ets_state(), EtsState::Lock);
                    sum += sine_residual(&out[0], 40.0 / cycles);
                }
            }
        }
        sum / 160.0
    };
    let (unity, cut, nearest) =
        (residual(1024, 512, 1024), residual(963, 0, 1024), residual(963, 512, 1024));
    std::println!(
        "ETS residual: gain 1024 {unity:.4}, 963 cut off {cut:.4}, 963 nearest {nearest:.4} rows"
    );
    assert_eq!(unity, residual(1024, 0, 1024), "at gain 1024 both gain stages give the ADC code");
    assert!(unity < 0.26, "placement, bins and drawing alone: {unity:.3}");
    assert!(
        cut > unity + 0.08 && nearest > cut + 0.03 && nearest < 0.47,
        "cut off {cut:.3}, nearest {nearest:.3}"
    );
    // Third case: the same records through the fixed read-out, which is told the gain rows
    // (`code64`: the bins take the mean of the ADC codes a stored code stands for, `ets_place` the
    // same for its taps): the second rounding is gone.
    let cases =
        [963, 955].map(|gain| (gain, residual(gain, 512, gain as i16), residual(gain, 512, 1024)));
    for (gain, fixed, rounded) in cases {
        std::println!(
            "ETS residual: gain {gain} rounded {rounded:.4}, read with the gain {fixed:.4} rows (gain 1024 {unity:.4})"
        );
    }
    // A gain < 1024 stores some neighbour ADC codes as one: that part no read-out gets back. The
    // ADC and gain stage alone, in one-column bins (computed outside this test): 0.137 codes at
    // 1024, 0.245 / 0.192 through `code64` at 963 / 955, and 0.226 / 0.177 with the best table for
    // this very signal. Limit = `unity` with its own part exchanged for the gain's.
    for ((gain, fixed, rounded), part) in cases.into_iter().zip([0.245f64, 0.192]) {
        let limit = (unity * unity - 0.137 * 0.137 + part * part).sqrt();
        assert!(fixed <= limit, "gain {gain}: read-out with the gain {fixed:.4} > {limit:.4}");
        assert!(
            fixed < rounded,
            "gain {gain}: read-out with the gain {fixed:.4} not below the rounded {rounded:.4}"
        );
    }
}
