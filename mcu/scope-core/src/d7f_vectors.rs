//! Regression test (test builds only) of the streaming measure (meas_stream.rs) and the MCU FFT (fft_mcu.rs) against
//! the outputs of their earlier versions (before the main-loop speed-ups). Those versions were recorded once, on
//! these records (random walks, noisy squares with samples on the level thresholds, sines, flat input, noise,
//! impulses; the device's pop chunk 64 = fw STAGE plus random chunk sizes; random fold start / zoom), as vectors:
//! the recorded measure vectors (`tests/vectors/`, not published; per case the earlier Levels + Timing, Debug text; the current code must print the
//! same) and the spectra of the bit-exact FFT. fft_columns_match_f64 needs no file: it judges against f64.
//! The records are regenerated here from the same LCG seeds, so a change
//! of `Lcg` / `record` / `chunks` invalidates the vectors.
use crate::fft::Window;
use crate::take::FftSize;
use crate::{fft_mcu as new_fft, meas_stream as new_ms};

const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    fn code(&mut self, lo: i32, hi: i32) -> i8 {
        (lo + self.below((hi - lo + 1) as u32) as i32) as i8
    }
}

/// Record shapes: random walk, noisy square (two levels + rare samples on and next to the mid/threshold codes), sine,
/// flat, uniform noise, impulses.
fn record(r: &mut Lcg, n: usize) -> Vec<i8> {
    match r.below(6) {
        0 => {
            let mut v = r.code(-100, 100) as i32;
            (0..n).map(|_| { v = (v + r.below(7) as i32 - 3).clamp(-128, 127); v as i8 }).collect()
        }
        1 => {
            let lo = r.code(-128, 0) as i32;
            let hi = (lo + 2 + r.below(200) as i32).min(127);
            let p = 4 + r.below(600) as usize;
            let d = 1 + r.below(p as u32 - 1) as usize;
            (0..n).map(|i| {
                let base = if i % p < d { hi } else { lo };
                // rare samples on every code between the levels: each threshold (hi90/lo10/mid +-fit/hyst) gets hit,
                // also right before / after a plateau sample (the fast-path entry and exit compares)
                let v = match r.below(24) {
                    0 => (lo + hi) / 2 + r.below(5) as i32 - 2,
                    1 => base + r.below(3) as i32 - 1,
                    2 | 3 => lo + r.below((hi - lo + 1) as u32) as i32,
                    _ => base,
                };
                v.clamp(-128, 127) as i8
            }).collect()
        }
        2 => {
            let a = 1.0 + r.below(127) as f64;
            let p = 3.0 + r.below(3000) as f64 / 7.0;
            let o = r.below(21) as f64 - 10.0;
            (0..n).map(|i| (a * (2.0 * core::f64::consts::PI * i as f64 / p).sin() + o).round().clamp(-128.0, 127.0) as i8).collect()
        }
        3 => vec![r.code(-128, 127); n],
        4 => {
            let (lo, hi) = (r.code(-128, 0) as i32, r.code(0, 127) as i32);
            (0..n).map(|_| r.code(lo, hi)).collect()
        }
        _ => {
            let b = r.code(-50, 50);
            (0..n).map(|_| if r.below(400) == 0 { r.code(-128, 127) } else { b }).collect()
        }
    }
}

fn pops(x: &[i8]) -> Vec<u16> {
    x.iter().map(|&c| c as i16 as u16).collect()
}

fn chunks(r: &mut Lcg, p: &[u16]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    let fixed = r.below(2) == 0;
    while i < p.len() {
        let n = if fixed { 64 } else { 1 + r.below(300) as usize }.min(p.len() - i);
        out.push((i, n));
        i += n;
    }
    out
}

#[recorded::recorded("scope-core/tests/vectors/d7f_measure.txt")]
#[test]
fn measure_matches_pre_edit_vectors() {
    let vec = std::fs::read_to_string(format!("{VECTORS}/d7f_measure.txt")).unwrap();
    let mut lines = vec.lines();
    let mut r = Lcg(1601);
    let (mut timed, mut pulses) = (0, 0);
    for case in 0..600 {
        let n = [8191usize, 4000, 1000, 2, 1][(case % 5) as usize];
        let x = record(&mut r, n);
        let p = pops(&x);
        let cs = chunks(&mut r, &p);
        let mut ln = new_ms::Levels::default();
        for &(i, k) in &cs {
            ln.add(&p[i..i + k]);
        }
        let rn = ln.finish();
        let tn = rn.as_ref().and_then(new_ms::Levels2::of).map(|lv| {
            let mut t = new_ms::Timing::new(lv);
            cs.iter().for_each(|&(i, k)| t.add(&p[i..i + k]));
            t.finish()
        });
        timed += tn.map_or(0, |t| (t.rising >= 2) as usize);
        let want = lines.next().unwrap_or_else(|| panic!("vector ends before case {case}"));
        let got = format!("{case} {n} LEVELS {rn:?} TIMING {tn:?}");
        // The vectors time no record whose samples nearly all sit on one level. Sparse impulses on a level are narrow
        // pulses now (LEVEL_SPAN_CODES): only their top / base and the timing may differ from the vector.
        let one_level = |l: new_ms::LevelResult| {
            (l.min..=l.max).any(|c| format!("{case} {n} LEVELS {:?} TIMING None", Some(new_ms::LevelResult { top: c, base: c, ..l })) == want)
        };
        match rn.filter(|l| l.pkpk() as usize >= new_ms::LEVEL_SPAN_CODES) {
            Some(l) if one_level(l) => {
                assert!(l.top > l.base && tn.is_some(), "case {case}: pulses without levels: {got}");
                pulses += 1;
            }
            _ => assert_eq!(got, want, "case {case}"),
        }
    }
    assert!(pulses > 0, "no impulse record");
    assert!(lines.next().is_none(), "vector has more cases than the test");
    assert!(timed >= 150, "only {timed} cases with >= 2 rising edges: the fast path is not exercised");
}

/// Reference columns below this level (dBFS) are the rounding floor of noiseless synthetic records; the ADC floor of
/// real records is -82..-90 dBFS.
const FFT_VISIBLE_DB: f64 = -100.0;
/// Largest amplitude error of a spectrum column vs the f64 reference (dBFS), 8K and 16K. Measured over the 48 cases:
/// -102.0 and -94.0 dBFS.
const FFT_ERR_DBFS: [f64; 2] = [-100.0, -93.0];

fn fft_new(size: FftSize, win: Window, p: &[u16], cs: &[(usize, usize)], start: u16, zoom: u8) -> new_fft::Spectrum {
    let mut rn = new_fft::Run::view(size, win, new_fft::Fold { start, zoom }, false);
    let mut an = Box::new([[0i16; 2]; new_fft::M]);
    for read in 0..size.reads() {
        for &(i, k) in cs {
            rn.load(read, i, &p[i..i + k], &mut an);
        }
        for step in 0..crate::take::FFT_COMPUTE_STEPS {
            rn.compute(read, step, &mut an);
        }
    }
    rn.spectrum()
}

/// Every column of 48 spectra (random records, pop chunks, folds) against the f64 reference: the amplitude error,
/// beyond the half code a column is rounded by, stays below FFT_ERR_DBFS. An amplitude limit judges strong, weak and
/// empty columns alike: a wrong strong column and a line that is not in the record both fail.
#[test]
fn fft_columns_match_f64() {
    use crate::fft_ref::{bin_db, fold, DB_PER_CODE};
    let amp = |db: f64| 10f64.powf(db / 20.0);
    let mut r = Lcg(16011);
    let mut worst = [f64::MIN; 2];
    for case in 0..48 {
        let size = if case % 3 == 2 { FftSize::K16 } else { FftSize::K8 };
        let win = [Window::Rect, Window::Hann, Window::FlatTop][(case / 3 % 3) as usize];
        let x = record(&mut r, size.n() as usize);
        let p = pops(&x);
        let cs = chunks(&mut r, &p);
        let (start, zoom) = (r.below(4096) as u16, r.below(4) as u8);
        let sn = fft_new(size, win, &p, &cs, start, zoom);
        let want = fold(&bin_db(&x, win), start as usize, zoom as u32);
        assert_eq!(sn.cols.len(), want.len());
        let k = (size == FftSize::K16) as usize;
        for (c, (&g, &w)) in sn.cols.iter().zip(&want).enumerate() {
            let got = g as f64 * DB_PER_CODE;
            let (lo, hi) = (amp(w - DB_PER_CODE / 2.0), amp(w + DB_PER_CODE / 2.0));
            let err = 20.0 * (amp(got) - hi).max(lo - amp(got)).max(1e-12).log10();
            worst[k] = worst[k].max(err);
            assert!(err <= FFT_ERR_DBFS[k], "case {case} {size:?} {win:?} column {c}: {got:.1} vs {w:.1} dBFS, error {err:.1} dBFS");
        }
    }
    eprintln!("fft_columns_match_f64: worst amplitude error 8K {:.1}, 16K {:.1} dBFS", worst[0], worst[1]);
}

/// Precision rule S2 (FFT peak bin equal, power within 10 codes; the FFT need not be
/// bit-exact, only correct) on the records, pop chunks and folds of `fft_columns_match_f64`:
/// the recorded spectra vector (`tests/vectors/`, not published) holds the spectra of the bit-exact arithmetic (fft_mcu
/// tests GOLDEN hash 0x85e4c449709514cb) on these cases; the vector is never regenerated from a later arithmetic.
#[recorded::recorded("scope-core/tests/vectors/d7f_fft_spectra.txt")]
#[test]
fn fft_s2_vs_bit_exact_spectra() {
    use crate::fft_mcu::tests::assert_s2;
    // columns judged as in fft_columns_match_f64: the reference at or above FFT_VISIBLE_DB (below = the
    // rounding floor of noiseless synthetic records, assert_s2 `visible`)
    let visible = (FFT_VISIBLE_DB / crate::fft_ref::DB_PER_CODE).floor() as i16;
    let vec = std::fs::read_to_string(format!("{VECTORS}/d7f_fft_spectra.txt")).unwrap();
    let mut lines = vec.lines();
    let mut r = Lcg(16011);
    let mut worst = (0, 0);
    for case in 0..48 {
        let size = if case % 3 == 2 { FftSize::K16 } else { FftSize::K8 };
        let win = [Window::Rect, Window::Hann, Window::FlatTop][(case / 3 % 3) as usize];
        let x = record(&mut r, size.n() as usize);
        let p = pops(&x);
        let cs = chunks(&mut r, &p);
        let (start, zoom) = (r.below(4096) as u16, r.below(4) as u8);
        let sn = fft_new(size, win, &p, &cs, start, zoom);
        let key = format!("{case} {size:?} {win:?} {start} {zoom}");
        let want = lines.next().unwrap_or_else(|| panic!("vector ends before case {case}"));
        // 16K (other arithmetic than the vector's): S2 against the f64 reference instead
        if size == FftSize::K16 {
            let f64_cols = crate::fft_ref::fold(&crate::fft_ref::bin_db(&x, win), start as usize, zoom as u32);
            let (dp, dc) = crate::fft_mcu::tests::assert_s2_f64(&key, &sn, 0, want, &f64_cols, FFT_VISIBLE_DB);
            eprintln!("fft_s2_vs_bit_exact_spectra: {key}: peak bin equal, peak code {dp} off, columns max {dc} codes off f64");
            worst = (worst.0.max(dp), worst.1);
            continue;
        }
        let (dp, dc, db) = assert_s2(&key, &sn, want, visible);
        eprintln!("fft_s2_vs_bit_exact_spectra: {key}: peak bin equal, peak code {dp} off, columns max {dc} codes off (below {FFT_VISIBLE_DB} dBFS: {db})");
        worst = (worst.0.max(dp), worst.1.max(dc));
    }
    assert!(lines.next().is_none(), "vector has more cases than the test");
    eprintln!("fft_s2_vs_bit_exact_spectra: worst peak code {} / column {} codes off the bit-exact reference", worst.0, worst.1);
}

/// One-read measure (fw shadow.rs Step::Replay): Timing fed from the kept codes (`pop as u8`, replayed zero-extended in
/// 64-pop stages) == Timing fed from the FIFO's sign-extended pops in random chunks, on the same levels.
#[test]
fn replay_codes_match_fifo_pops() {
    let mut r = Lcg(1607);
    let mut timed = 0;
    for case in 0..300 {
        let n = [8191usize, 4000, 1000, 2][(case % 4) as usize];
        let x = record(&mut r, n);
        let p = pops(&x);
        let mut l = new_ms::Levels::default();
        l.add(&p);
        let Some(lv) = l.finish().as_ref().and_then(new_ms::Levels2::of) else { continue };
        let mut fifo = new_ms::Timing::new(lv);
        for (i, k) in chunks(&mut r, &p) {
            fifo.add(&p[i..i + k]);
        }
        let kept: Vec<u8> = p.iter().map(|&q| q as u8).collect();
        let mut replay = new_ms::Timing::new(lv);
        for c in kept.chunks(64) {
            let stage: Vec<u16> = c.iter().map(|&b| b as u16).collect();
            replay.add(&stage);
        }
        assert_eq!(format!("{:?}", fifo.finish()), format!("{:?}", replay.finish()), "case {case}");
        timed += 1;
    }
    assert!(timed > 100, "timed {timed}");
}

