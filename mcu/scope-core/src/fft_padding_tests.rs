//! Accuracy of the zero-padded 8K take: the bins of `Run` over a record of 4000 / 8000 samples
//! against a direct f64 DFT, with the full 8192 samples as the measure. The whole table:
//! `cargo test -p scope-core --lib padded_record_table -- --nocapture` (host target).
//!
//! Two references: `ideal` = the DFT of the record's samples alone under the window stretched to
//! their number; `exact` = the DFT of what the take transforms (padding, window of 4096 / 8192), so
//! that the integer arithmetic shows alone. Bins are fs / 8192 everywhere.
use super::*;
use crate::take::ComputeStep;
use std::f64::consts::TAU;
use std::fmt::Write as _;

const BINS: usize = M;
const POINTS: usize = 2 * M;
/// Bins beside the main lobe that count as near it.
const NEAR: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pad {
    Zero,
    /// The record's rounded mean.
    Mean,
    /// The record's sample next to the padding.
    Edge,
    /// Zeros, and the record less its mean as the window weighs it (`less_mean`).
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Centred,
    Front,
}

const VARIANTS: [(Place, Pad); 7] = [
    (Place::Centred, Pad::Zero),
    (Place::Centred, Pad::Mean),
    (Place::Centred, Pad::Edge),
    (Place::Front, Pad::Zero),
    (Place::Front, Pad::Mean),
    (Place::Front, Pad::Edge),
    (Place::Front, Pad::Removed),
];

/// What `Run` does with a record; a full one has no padding, but its mean comes off too.
const PRODUCT: (Place, Pad) = (Place::Front, Pad::Removed);

struct Case {
    name: &'static str,
    /// (bin, amplitude in codes), the strongest first
    tones: &'static [(f64, f64)],
    offset: f64,
}

const SMALL_ON_DC: &str = "small on DC";
const CASES: [Case; 11] = [
    Case { name: "on bin", tones: &[(1000.0, 127.0)], offset: 0.0 },
    Case { name: "half bin", tones: &[(1000.5, 127.0)], offset: 0.0 },
    Case { name: "near DC", tones: &[(24.3, 127.0)], offset: 0.0 },
    Case { name: "near Nyq", tones: &[(4075.7, 127.0)], offset: 0.0 },
    Case { name: "on bin 1%", tones: &[(1000.0, 1.27)], offset: 0.0 },
    Case { name: "half bin 1%", tones: &[(1000.5, 1.27)], offset: 0.0 },
    Case { name: "near DC 1%", tones: &[(24.3, 1.27)], offset: 0.0 },
    Case { name: "near Nyq 1%", tones: &[(4075.7, 1.27)], offset: 0.0 },
    Case { name: "two tones", tones: &[(1000.3, 120.0), (1060.3, 1.2)], offset: 0.0 },
    Case { name: "DC offset", tones: &[(1000.3, 60.0)], offset: 60.0 },
    Case { name: SMALL_ON_DC, tones: &[(1000.3, 6.0)], offset: 110.0 },
];

fn record(case: &Case, samples: usize) -> Vec<i16> {
    (0..samples)
        .map(|n| {
            let tone =
                |&(bin, amp): &(f64, f64)| amp * (TAU * bin * n as f64 / POINTS as f64 + 0.7).sin();
            let v = case.offset + case.tones.iter().map(tone).sum::<f64>();
            v.round().clamp(-128.0, 127.0) as i16
        })
        .collect()
}

/// The weight of element `n` of a window of `len` (periodic form, as the product's tables).
fn weight(win: Window, n: usize, len: usize) -> f64 {
    let c = |k: f64| (TAU * k * n as f64 / len as f64).cos();
    match win {
        Window::Rect => 1.0,
        Window::Hann => 0.5 - 0.5 * c(1.0),
        Window::FlatTop => {
            0.21557895 - 0.41663158 * c(1.0) + 0.277263158 * c(2.0) - 0.083578947 * c(3.0)
                + 0.006947368 * c(4.0)
        }
    }
}

/// Amplitude per bin (1 = full scale) of the weighted samples `x` whose weights sum to `sum`.
fn dft(x: &[f64], sum: f64) -> Vec<f64> {
    let tw: Vec<(f64, f64)> =
        (0..POINTS).map(|i| (TAU * i as f64 / POINTS as f64).sin_cos()).collect();
    (0..BINS)
        .map(|k| {
            let (mut re, mut im, mut a) = (0.0, 0.0, 0usize);
            for &v in x {
                let (s, c) = tw[a];
                re += v * c;
                im += v * s;
                a = (a + k) & (POINTS - 1);
            }
            re.hypot(im) * 2.0 / sum / 128.0
        })
        .collect()
}

fn ideal(x: &[i16], win: Window) -> Vec<f64> {
    let w: Vec<f64> = (0..x.len()).map(|n| weight(win, n, x.len())).collect();
    let y: Vec<f64> = x.iter().zip(&w).map(|(&v, w)| f64::from(v) * w).collect();
    dft(&y, w.iter().sum())
}

/// The window's elements in 1/128 code: the record at its place, the padding beside it.
fn placed(x: &[i16], win: Window, (place, pad): (Place, Pad)) -> Vec<i16> {
    let window = x.len().next_power_of_two();
    let first = if place == Place::Centred { (window - x.len()) / 2 } else { 0 };
    let mean = (x.iter().map(|&v| f64::from(v)).sum::<f64>() / x.len() as f64).round() as i16;
    let fill = |edge: i16| match pad {
        Pad::Zero | Pad::Removed => 0,
        Pad::Mean => mean,
        Pad::Edge => edge,
    };
    let mut e = vec![fill(x[x.len() - 1]); window];
    e[..first].fill(fill(x[0]));
    e[first..][..x.len()].copy_from_slice(x);
    if pad == Pad::Removed {
        less_mean(&mut e[..x.len()], window, win);
        let seen = || x.iter().enumerate().map(|(n, &v)| (f64::from(v), weight(win, n, window)));
        let (sum, sum_w) = seen().fold((0.0, 0.0), |(s, sw), (v, w)| (s + v * w, sw + w));
        let taken = f64::from(x[0]) - f64::from(e[0]) / 128.0;
        assert!((taken - sum / sum_w).abs() < 0.6 / 128.0, "{win:?}: mean {taken}");
    } else {
        e.iter_mut().for_each(|e| *e <<= 7);
    }
    e
}

fn exact(e: &[i16], samples: usize, win: Window) -> Vec<f64> {
    let w: Vec<f64> = (0..e.len()).map(|n| weight(win, n, e.len())).collect();
    let y: Vec<f64> = e.iter().zip(&w).map(|(&v, w)| f64::from(v) / 128.0 * w).collect();
    dft(&y, if win == Window::Rect { samples as f64 } else { w.iter().sum() })
}

fn new_run(win: Window, samples: usize) -> Run {
    Run::view_shifted(FftSize::K8, win, Fold::default(), Size::K8, samples as u16)
}

fn finish(run: &mut Run, arena: &mut [[i16; 2]; M]) -> Lines {
    let mut lines = [0; COLUMNS];
    for step in ComputeStep::ALL.into_iter().filter(|&s| s != ComputeStep::Pre) {
        run.compute(0, step, arena, &mut lines);
    }
    lines
}

/// The run over the window's elements `e`: `Run::pre` with any place and padding.
fn run_of(e: &[i16], samples: usize, win: Window) -> (Run, Box<[[i16; 2]; M]>) {
    let mut arena = Box::new([[0i16; 2]; M]);
    let x = &mut arena.as_flattened_mut()[..e.len()];
    x.copy_from_slice(e);
    let mut run = new_run(win, samples);
    run.exp = 0;
    run.sum_w = match win {
        Window::Rect => 32768 * samples as i64,
        Window::Hann => apply_window_hann(x),
        Window::FlatTop => apply_window_flattop(x),
    };
    finish(&mut run, &mut arena);
    (run, arena)
}

/// Amplitude per bin of a finished run, levels as in `Run::fold_bins`.
fn bins_of(run: &Run, arena: &[[i16; 2]; M]) -> Vec<f64> {
    let base =
        ((2 * run.exp + level_offset(LOAD_SHIFT_8K)) << 16) - 2 * log2_q16(run.sum_w.max(1) as u64);
    (0..BINS)
        .map(|k| {
            let slot = (k as u16).reverse_bits() as usize >> (16 - LOG2_M);
            let p = pf_dec(slot_get(&arena[slot]));
            if p == 0 {
                return 0.0;
            }
            (f64::from(log2_q16(p) + base) / 131_072.0).exp2()
        })
        .collect()
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-9).log10()
}

/// What the table shows of one spectrum.
#[derive(Clone, Copy)]
struct Seen {
    /// Peak bin minus the tone's.
    bin_err: f64,
    /// Peak level minus the tone's, dB.
    level_err: f64,
    /// Strongest line near the main lobes and far from them, dB below the peak.
    near: f64,
    far: f64,
    /// Level error of the second tone, dB.
    second_err: Option<f64>,
}

/// Half the main lobe of a record of `samples`, in bins, rounded up, plus the bin the tone may lie
/// off its peak bin.
fn lobe(win: Window, samples: usize) -> usize {
    let half = match win {
        Window::Rect => 1,
        Window::Hann => 2,
        Window::FlatTop => 5,
    };
    (half * POINTS).div_ceil(samples) + 1
}

fn seen(amps: &[f64], case: &Case, win: Window, samples: usize) -> Seen {
    let lobe = lobe(win, samples);
    let (bin, amp) = case.tones[0];
    let (mut peak, mut top) = (lobe, 0.0);
    for (k, &a) in amps.iter().enumerate().skip(lobe) {
        if a > top {
            (peak, top) = (k, a);
        }
    }
    let off = |k: usize| {
        let tones = case.tones.iter().map(|t| (k as f64 - t.0).abs());
        // the DC lobe is no line and the distance to it counts as one to a lobe
        tones.fold(k as f64, f64::min)
    };
    let strongest = |from: f64, to: f64| {
        let part = (0..BINS).filter(|&k| off(k) > from && off(k) <= to).map(|k| amps[k]);
        db(part.fold(0.0, f64::max) / top)
    };
    let (edge, rim) = (lobe as f64, (lobe + NEAR) as f64);
    let second_err = case.tones.get(1).map(|&(b, a)| {
        let around = &amps[b as usize - 2..b as usize + 4];
        db(around.iter().copied().fold(0.0, f64::max) / (a / 128.0))
    });
    Seen {
        bin_err: peak as f64 - bin,
        level_err: db(top / (amp / 128.0)),
        near: strongest(edge, rim),
        far: strongest(rim, f64::INFINITY),
        second_err,
    }
}

/// The largest amplitude difference of two spectra, dB of full scale.
fn apart(a: &[f64], b: &[f64]) -> f64 {
    db(a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max))
}

struct Row {
    samples: usize,
    win: Window,
    variant: (Place, Pad),
    case: &'static Case,
    got: Seen,
    ideal: Seen,
    /// The integer path against `exact`, dB of full scale.
    arithmetic: f64,
}

fn rows_of(samples: usize, win: Window) -> Vec<Row> {
    let mut rows = Vec::new();
    for case in &CASES {
        let x = record(case, samples);
        let want = seen(&ideal(&x, win), case, win, samples);
        let variants = if samples == POINTS { &[PRODUCT][..] } else { &VARIANTS[..] };
        for &variant in variants {
            let e = placed(&x, win, variant);
            let (run, arena) = run_of(&e, samples, win);
            let bins = bins_of(&run, &arena);
            if variant == PRODUCT {
                product_path_is_this_run(&x, win, &run);
            }
            rows.push(Row {
                samples,
                win,
                variant,
                case,
                got: seen(&bins, case, win, samples),
                ideal: want,
                arithmetic: apart(&bins, &exact(&e, samples, win)),
            });
        }
    }
    rows
}

/// `load` + `compute` of the product give the columns and the peak of `run`.
fn product_path_is_this_run(x: &[i16], win: Window, run: &Run) {
    let mut arena = Box::new([[0x55i16; 2]; M]);
    let mut product = new_run(win, x.len());
    let pops: Vec<u16> = x.iter().map(|&v| u16::from(v as i8 as u8)).collect();
    assert_eq!(i16::from(code(pops[0])), x[0], "the pop format");
    product.load(0, 0, &pops, &mut arena);
    product.compute(0, ComputeStep::Pre, &mut arena, &mut [0; COLUMNS]);
    finish(&mut product, &mut arena);
    assert_eq!(product.spectrum(), run.spectrum());
}

fn table() -> Vec<Row> {
    std::thread::scope(|s| {
        let jobs: Vec<_> = [POINTS, 8000, 4000]
            .into_iter()
            .flat_map(|n| [Window::Hann, Window::Rect, Window::FlatTop].map(|w| (n, w)))
            .map(|(n, w)| s.spawn(move || rows_of(n, w)))
            .collect();
        jobs.into_iter().flat_map(|j| j.join().expect("a table part")).collect()
    })
}

fn print(rows: &[Row]) {
    let mut out = String::from(
        "record win     variant       case        | bin err    ppm fs | level dB (ideal) \
         | near dBc (ideal) | far dBc (ideal) | second dB (ideal) | arithm. dBFS\n",
    );
    for r in rows {
        let (g, i) = (r.got, r.ideal);
        let second = g.second_err.zip(i.second_err);
        let second = second.map_or(String::new(), |(g, i)| format!("{g:6.2} ({i:6.2})"));
        let variant = format!("{:?}/{:?}", r.variant.0, r.variant.1);
        writeln!(
            out,
            "{:5}  {:7} {variant:13} {:11} | {:+6.2} {:+8.1} | {:+6.2} ({:+6.2}) \
             | {:6.1} ({:6.1})  | {:6.1} ({:6.1}) | {second:17} | {:6.1}",
            r.samples,
            format!("{:?}", r.win),
            r.case.name,
            g.bin_err,
            g.bin_err / POINTS as f64 * 1e6,
            g.level_err,
            i.level_err,
            g.near,
            i.near,
            g.far,
            i.far,
            r.arithmetic,
        )
        .expect("a String takes every write");
    }
    println!("{out}");
}

/// With zeros beside the record, at either place and under every window, the take shows what the
/// record's samples hold: a peak bin beside the tone, the ideal's level and no more false lines
/// (the slope beside the lobe moves with the window length, 4096 for 4000).
#[test]
fn padded_record_table() {
    let rows = table();
    print(&rows);
    for r in rows.iter().filter(|r| r.variant.1 == Pad::Zero || r.variant == PRODUCT) {
        let (g, i) = (r.got, r.ideal);
        let at = format!("{} {:?} {:?} {}", r.samples, r.win, r.variant, r.case.name);
        assert!(g.near < i.near + 2.0 && g.far < i.far + 1.0, "{at}");
        assert!(r.arithmetic < -85.0, "{at}");
        // the ideal of a small tone on a large offset is no measure: its side lobes of DC may be
        // the peak
        if r.case.name != SMALL_ON_DC {
            assert!((g.level_err - i.level_err).abs() < 0.2, "{at}");
        }
        if r.case.name != SMALL_ON_DC || r.variant == PRODUCT {
            // the flat top of the FlatTop lobe lets either neighbour be the higher one
            assert!(g.bin_err.abs() < 1.0, "{at}");
        }
    }
}

/// The rounding of the codes makes lines below this level.
const LIMIT_DBFS: f64 = -45.0;

/// The rows of the peak table that are not the tone's, as (bin of fs / 8192, dBFS), of a view of
/// `size` at `zoom` over a record with a DC offset.
fn stray_rows(size: Size, win: Window, samples: usize, zoom: u8, offset: f64) -> Vec<(f64, f64)> {
    const TONE: f64 = 300.0;
    const RATE_MILLI_SPS: u64 = 8_192_000_000; // a bin of fs / 8192 = 1 kHz
    let case = Case { name: "", tones: &[(TONE, 20.0)], offset };
    let x = record(&case, samples);
    let pops: Vec<u16> = x.iter().map(|&v| u16::from(v as i8 as u8)).collect();
    let mut arena = Box::new([[0i16; 2]; M]);
    let fold = Fold { start: 0, zoom };
    let mut run = Run::view_shifted(FftSize::K8, win, fold, size, samples as u16);
    run.load(0, 0, &pops, &mut arena);
    run.compute(0, ComputeStep::Pre, &mut arena, &mut [0; COLUMNS]);
    let lines = finish(&mut run, &mut arena);
    let mut trace = crate::fft_view::Trace::new();
    let f = crate::fft::Fft { on: true, window: win, size, zoom, ..crate::fft::Fft::default() };
    trace.update_from(&run, &lines, &f);
    let table = crate::fft_peaks::build(&trace, &f, RATE_MILLI_SPS);
    let (start, stop) = crate::fft::range_milli_hz(&f, RATE_MILLI_SPS);
    let column = (stop - start) as f64 / COLUMNS as f64 / 1e6;
    (0..usize::from(table.len()))
        .filter_map(|n| table.row(n, start, stop))
        .map(|r| (r.milli_hz as f64 / 1e6, f64::from(r.tenth_db) / 10.0))
        .filter(|r| (r.0 - TONE).abs() > lobe(win, samples) as f64 + column)
        .collect()
}

/// Neither the DC lobe of a short record nor its side lobes are rows of the peak table: what is
/// left there are the lines of the codes' rounding. Above bin 200 the tone has its own side lobes.
#[test]
fn dc_lobe_is_no_row_of_the_peak_table() {
    let short = [(8000, Size::K8), (8000, Size::K16), (4000, Size::K8), (4000, Size::K16)];
    for (samples, size) in [(POINTS, Size::K8)].into_iter().chain(short) {
        for win in [Window::Hann, Window::Rect, Window::FlatTop] {
            for zoom in 0..=3 {
                for offset in [0.0, 60.0, 60.5, -100.0] {
                    let rows = stray_rows(size, win, samples, zoom, offset);
                    let at =
                        format!("{samples} {size:?} {win:?} zoom {zoom} DC {offset}: {rows:.1?}");
                    assert!(rows.iter().all(|r| r.0 > 200.0 || r.1 < LIMIT_DBFS), "{at}");
                }
            }
        }
    }
}
