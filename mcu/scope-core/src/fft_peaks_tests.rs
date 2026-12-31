use super::*;
use crate::fft::{Fft, Mode, Peak};
use crate::fft_mcu::{FLOOR_CODE, dc_bins};
use crate::fft_view::PeakLine;
use crate::num::isqrt;

const RATE: u64 = 1_638_400_000; // 1.6384 MS/s: bin spacing 100 Hz at N = 16384
const OFF: i16 = fft::ZERO_DBFS_CODE as i16;

fn fft() -> Fft {
    Fft { on: true, ..Fft::default() }
}

/// Keeps `lines`, one per column counted from its first, as those of the last run.
fn keep(t: &mut Trace, lines: &[u8; COLUMNS], f: &Fft) {
    let line = |c| (fft::columns(f).first_bin(c) + usize::from(lines[c])) as u16;
    t.keep_lines(f, &|_, c| PeakLine { line: line(c), ..PeakLine::NONE });
}

/// A trace with the dBFS codes `lines` (column, code) over a flat floor, column codes as the run
/// gives them.
fn trace(lines: &[(usize, i32)], floor: i32) -> Trace {
    trace_with_peak(lines, floor, (0, FLOOR_CODE))
}

/// The same with the run's peak (bin, dBFS code).
fn trace_with_peak(lines: &[(usize, i32)], floor: i32, (bin, code): (u16, i16)) -> Trace {
    let mut cols = [(floor + i32::from(OFF)) as i16; COLUMNS];
    for &(c, l) in lines {
        cols[c] = (l + i32::from(OFF)) as i16;
    }
    // the peak's line in the whole 16K span; every other level is of its column's first line
    let mut line = [0; COLUMNS];
    let view = fft::columns(&fft());
    let col = view.column(bin).unwrap();
    line[col] = (usize::from(bin) - view.first_bin(col)) as u8;
    let mut t = Trace::new();
    t.update(&cols, Mode::Normal, 0, Peak { bin, code, fine: 0 });
    keep(&mut t, &line, &fft());
    t
}

/// Frequency of the first line of column `c` in the whole 16K spectrum: 32.768 lines per column.
fn first_line(c: usize) -> u64 {
    fft::bin_milli_hz((c * 8192).div_ceil(250) as u16, RATE, 16384)
}

/// Codes of a level `db` below 0 dBFS (1 code = 3.0103 / 64 dB).
fn code(db: f64) -> i32 {
    (db / 3.0103 * 64.0).round() as i32
}

#[test]
fn five_peaks_strongest_first_with_the_frequency_of_their_line() {
    let f = fft();
    // columns of 8192 / 250 bins = 3276.8 Hz; strongest at column 100, then 60, 200, 20, 250;
    // a sixth (column 150) clears the noise floor (code 213) and the 60 dB window, but the table
    // has five rows
    let t = trace(
        &[(100, -600), (60, -900), (200, -1200), (20, -1500), (240, -1550), (150, -1570)],
        -3000,
    );
    let p = build(&t, &f, RATE);
    assert_eq!(usize::from(p.len()), ROWS);
    let cols = [100u64, 60, 200, 20, 240];
    for (n, c) in cols.iter().enumerate() {
        let mhz = p.row(n).expect("row").milli_hz;
        assert_eq!(mhz, first_line(*c as usize), "row {n}");
    }
    assert_eq!(p.row(0).unwrap().tenth_db, fft::code_db_tenths(-600));
    assert_eq!(p.row(4).unwrap().tenth_db, fft::code_db_tenths(-1550));
    assert!(p.row(ROWS).is_none() && ROWS == 5);
    // levels fall row by row
    assert!((0..4).all(|n| p.row(n).unwrap().tenth_db > p.row(n + 1).unwrap().tenth_db));
}

#[test]
fn threshold_touching_column_and_dc_lobe() {
    let f = fft();
    // neighbour of the strongest in the next column: not a second row; 70 dB down:
    // below the window (the floor is at code 2: the column is above the noise threshold 215 and
    // under the window's 466);
    // column 0 holds the DC lobe: excluded even though it is the largest
    let t = trace(&[(0, -20), (100, -50), (101, -150), (150, -50 - code(70.0))], -1790);
    let p = build(&t, &f, RATE);
    assert_eq!(p.row(0).unwrap().tenth_db, fft::code_db_tenths(-50));
    assert!(p.row(1).is_none(), "{p:?}");
    // no run: empty
    assert_eq!(build(&Trace::new(), &f, RATE), PeakTable::default());
}

#[test]
fn second_peak_needs_a_column_between_and_the_60_db_window() {
    let f = fft();
    // in the column beside the strongest: no row; with a lower one between them: a row
    let near = build(&trace(&[(100, -600), (101, -700)], -4000), &f, RATE);
    assert!(near.row(1).is_none(), "{near:?}");
    let far = build(&trace(&[(100, -600), (102, -700)], -4000), &f, RATE);
    assert!(far.row(1).is_some(), "{far:?}");
    // 59 dB below the strongest: inside the window; 61 dB: outside. The strongest is near 0 dBFS
    // (code 1742) and the floor at code 2: the noise threshold is 215, the window's 466, so the
    // window, not the 10 dB over the minimum, is the binding threshold (61 dB down = code 445)
    let inside = build(&trace(&[(100, -50), (150, -50 - code(59.0))], -1790), &f, RATE);
    assert!(inside.row(1).is_some(), "{inside:?}");
    let outside = build(&trace(&[(100, -50), (150, -50 - code(61.0))], -1790), &f, RATE);
    assert!(outside.row(1).is_none(), "{outside:?}");
}

#[test]
fn zoomed_view_places_rows_in_the_shown_span() {
    // zoom x5 from bin 1024: the left edge is division 6 = bin 983.04, column 100 = division 10
    let f = Fft { zoom: 2, start_bin: 1024, ..fft() };
    let mut t = trace(&[(100, -600)], -3000);
    keep(&mut t, &[0; COLUMNS], &f);
    let p = build(&t, &f, RATE);
    assert_eq!(p.row(0).unwrap().milli_hz, fft::bin_milli_hz(1639, RATE, f.points()));
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let whole = fft::range_milli_hz(&fft(), RATE);
    assert!(a > whole.0 && b < whole.1, "the zoomed span lies inside the whole one");
}

/// The trace of the last run under a view the user has just turned (its next run waits for a
/// trigger): the row of a peak stays in its column.
#[test]
fn a_turned_view_gives_no_peak_the_line_of_another() {
    let view = |zoom, start_bin| Fft { zoom, start_bin, ..fft() };
    // from bin 0 column 0 is the DC lobe; from bin 1024 it is the strongest peak
    let mut t = trace(&[(0, -20), (100, -600), (200, -900)], -3000);
    let mut lines = [0; COLUMNS];
    (lines[100], lines[200]) = (3, 5);
    keep(&mut t, &lines, &view(2, 0));
    for turned in [view(2, 1024), view(3, 1024)] {
        let table = build(&t, &turned, RATE);
        assert_eq!([0, 1, 2].map(|n| table.column(n)), [Some(0), Some(100), Some(200)]);
    }
}

#[test]
fn thd_of_second_and_third_harmonic() {
    let f = fft();
    // fundamental column 20; 2nd at 40 (-40 dB = 1 %), 3rd at 60 (-60 dB = 0.1 %): THD = sqrt(1e-4
    // + 1e-6) = 1.005 %
    let (c1, h2, h3) = (-500, -500 - code(40.0), -500 - code(60.0));
    // bin 660 = column 20.1: the harmonics land at the multiples of f0
    let t = trace_with_peak(&[(20, c1), (40, h2), (60, h3)], -5000, (660, c1 as i16));
    let f0 = fft::bin_milli_hz(660, RATE, f.points());
    let col = |m: u64| (m * 250 / (RATE / 2)) as usize;
    assert!(col(2 * f0).abs_diff(40) <= 1);
    assert!(col(3 * f0).abs_diff(60) <= 1);
    let p = build(&t, &f, RATE);
    let thd = p.thd_centi().expect("thd");
    assert!((thd as i32 - 100).abs() <= 1, "THD {thd} (0.01 %)");
}

/// Two equal columns on a slope are a shoulder; on a top they are one peak, at the first of them.
#[test]
fn a_shoulder_on_a_slope_is_no_peak() {
    let f = fft();
    let columns = |levels: [i32; 4]| {
        let shape: Vec<(usize, i32)> =
            levels.iter().enumerate().map(|(n, l)| (100 + n, l - 1000)).collect();
        let table = build(&trace(&[&shape[..], &[(200, -500)]].concat(), -3000), &f, RATE);
        (0..ROWS).filter_map(|n| table.row(n)).map(|r| r.milli_hz).collect::<Vec<_>>()
    };
    let at = |c| first_line(c);
    assert_eq!(columns([5, 7, 7, 9]), [at(200), at(103)], "rising");
    assert_eq!(columns([9, 7, 7, 5]), [at(200), at(100)], "falling");
    assert_eq!(columns([5, 7, 7, 5]), [at(200), at(101)], "top");
    // a shoulder four columns away from the peak the slope leads to
    let slope = [(100, -905), (101, -903), (102, -903), (103, -901), (104, -840), (105, -820)];
    let table = build(&trace(&slope, -3000), &f, RATE);
    assert_eq!((table.len(), table.row(0).unwrap().milli_hz), (1, at(105)));
}

/// Wherever the fundamental lies in its column, its line finds every harmonic.
#[test]
fn thd_finds_every_harmonic_from_any_line_of_a_column() {
    let f = fft();
    let col = |bin: u32| {
        let m = fft::bin_milli_hz(bin as u16, RATE, f.points());
        (m * 250 / (RATE / 2)) as usize
    };
    // column 40 = bins 1311..=1343
    for bin in [1311, 1327, 1343] {
        assert_eq!(col(bin), 40);
        let mut lines = vec![(40, -500)];
        lines.extend((2..=6).map(|h| (col(h * bin), -500 - code(40.0))));
        // five harmonics of 1 % each: sqrt(5) %
        let thd = build(&trace_with_peak(&lines, -5000, (bin as u16, -500)), &f, RATE)
            .thd_centi()
            .unwrap();
        assert!(thd.abs_diff(224) <= 1, "bin {bin}: THD {thd} (0.01 %)");
    }
}

#[test]
fn thd_none_without_a_resolvable_or_visible_harmonic() {
    let f = fft();
    // fundamental at the highest columns: every harmonic lies beyond half the sample rate
    let t = trace(&[(240, -500)], -5000);
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
    // fundamental in a low column (column 1 = bins 28..=54, exact bin 28): its 2nd harmonic (bin
    // 56) lies in the next column, which cannot be resolved, although above the threshold
    let t = trace_with_peak(&[(1, -500), (2, -500 - code(30.0))], -5000, (28, -500));
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
    // a clean tone: harmonics below the threshold = no THD value
    let t = trace(&[(20, -500)], -5000);
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
}

#[test]
fn ratio_table_and_isqrt() {
    assert_eq!(cold::ratio_q32(0), 1 << 32);
    assert_eq!(cold::ratio_q32(64), 1 << 31);
    assert!((cold::ratio_q32(32) as i64 - 3_037_000_500).abs() < 4000, "{}", cold::ratio_q32(32));
    assert_eq!(cold::ratio_q32(64 * 40), 0);
    for n in [0u64, 1, 2, 3, 99, 100, 1 << 40, u64::MAX] {
        let r = isqrt(n);
        assert!(r * r <= n && (u128::from(r) + 1) * (u128::from(r) + 1) > u128::from(n), "{n}");
    }
}

#[test]
fn key_follows_the_table() {
    let f = fft();
    let a = build(&trace(&[(100, -600), (60, -900)], -3000), &f, RATE);
    assert_eq!(a, build(&trace(&[(100, -600), (60, -900)], -3000), &f, RATE));
    assert_ne!(a, build(&trace(&[(100, -600), (61, -900)], -3000), &f, RATE)); // one row's column
    assert_ne!(a, build(&trace(&[(100, -600), (60, -910)], -3000), &f, RATE)); // one row's level
    assert_ne!(a, PeakTable::default());
}

/// A clean sine near the upper edge of its column: the next column holds its window skirt (Hann -6
/// dB); the exact-bin search of the 2nd harmonic read it as a harmonic (THD 50 %).
#[test]
fn thd_of_a_clean_sine_at_the_column_edge_is_none() {
    let f = fft();
    let t = trace_with_peak(&[(1, -500), (2, -628)], -5000, (54, -500));
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
}

/// Every exact bin of a clean sine, widest column (27 bins) to narrowest (1 bin), Hann and
/// flat-top: the columns that hold a bin of the main lobe (`dc_bins` bins to each side of the peak
/// bin) are never read as a harmonic.
#[test]
fn thd_of_a_clean_sine_never_reads_its_main_lobe_columns() {
    use crate::fft::{Size, Window};
    for window in [Window::Hann, Window::FlatTop] {
        for size in [Size::K16, Size::K8, Size::K4, Size::K2, Size::K1] {
            for zoom in [0, 3] {
                let f = Fft { window, size, zoom, ..fft() };
                let view = fft::columns(&f);
                let end = view.first_bin(COLUMNS).min(f.points() as usize / 2) as u32;
                let rate = RATE * u64::from(f.points()) / 16384;
                let col = |bin: u32| view.column(bin as u16).unwrap();
                let radius = dc_bins(window, size.shift()) as u32;
                let first = col(radius - 1) + 1;
                for bin in radius..end.min(220) {
                    let c0 = col(bin);
                    if c0 < first {
                        continue;
                    }
                    let skirt = -500 - code(6.0);
                    let mut lines = Vec::new();
                    for lobe in bin.saturating_sub(radius)..(bin + radius + 1).min(end) {
                        lines.push((col(lobe), skirt));
                    }
                    lines.push((c0, -500));
                    let t = trace_with_peak(&lines, -5000, (bin as u16, -500));
                    let table = build(&t, &f, rate);
                    assert_eq!(
                        table.thd_centi(),
                        None,
                        "{window:?} {size:?} zoom {zoom} bin {bin}"
                    );
                }
            }
        }
    }
}

/// A real 2nd harmonic outside the main lobe columns is still measured (bin 90 = column 2, harmonic
/// at bin 180 = column 5, the skirt in column 3).
#[test]
fn thd_measures_a_harmonic_beyond_the_main_lobe_columns() {
    let f = fft();
    let h2 = -500 - code(40.0);
    let t = trace_with_peak(&[(2, -500), (3, -500 - code(6.0)), (5, h2)], -5000, (90, -500));
    let thd = build(&t, &f, RATE).thd_centi().expect("thd");
    assert!((thd as i32 - 100).abs() <= 1, "THD {thd} (0.01 %)");
}

/// DC columns take no part in the comparison: a tone in the first column after the DC lobe is a
/// peak when the DC level is higher, and the first row is the marker's peak.
#[test]
fn tone_in_the_first_column_after_the_dc_lobe_is_row_zero() {
    let f = fft();
    let p = build(&trace(&[(0, -100), (1, -600)], -4000), &f, RATE);
    assert_eq!(p.row(0).map(|r| r.milli_hz), Some(first_line(1)), "{p:?}");
    // with the run's peak bin (column 1 = bins 33..=65) the row is that bin: table and marker agree
    let t = trace_with_peak(&[(0, -100), (1, -600)], -4000, (40, -600));
    let p = build(&t, &f, RATE);
    assert_eq!(p.row(0).map(|r| r.milli_hz), Some(fft::bin_milli_hz(40, RATE, f.points())));
}

/// Without a tone the skirt of DC in the first column after the DC lobe is the strongest bin
/// outside the lobe, which is the marker's rule (`Run::peak_dbfs` leaves the lobe bins out only):
/// it is row 0, as the marker stands on it.
#[test]
fn dc_skirt_in_the_first_column_is_row_zero_like_the_marker() {
    let f = fft();
    let p = build(&trace(&[(0, -100), (1, -300), (2, -400)], -4000), &f, RATE);
    assert_eq!(p.row(0).map(|r| r.milli_hz), Some(first_line(1)), "{p:?}");
}

/// The columns beyond half the sample rate have no level: taken as the trace minimum they make the
/// noise of a spectrum a table of peaks.
#[test]
fn the_noise_floor_ends_at_half_the_sample_rate() {
    let mut cols = [i16::MIN; COLUMNS];
    let noise = |c: usize| if c % 7 == 0 { 700 } else { 600 };
    (0..250).for_each(|c| cols[c] = noise(c));
    let f = Fft { mode: Mode::MaxHold, ..fft() };
    let mut t = Trace::new();
    let peak = Peak { bin: 0, code: FLOOR_CODE, fine: 0 };
    t.update(&cols, f.mode, 0, peak);
    assert_eq!(build(&t, &f, RATE).len(), 0);
    cols[249] = 900;
    t.update(&cols, f.mode, 0, peak);
    assert_eq!(build(&t, &f, RATE).column(0), Some(249));
}

/// 0.4 codes rms of noise under sines of (cycles in the record, codes), as a 16K record.
fn noisy_record(sines: &[(f64, f64)]) -> Vec<u16> {
    record_with_noise(1, sines)
}

/// The same with the noise number `state`.
fn record_with_noise(mut state: u64, sines: &[(f64, f64)]) -> Vec<u16> {
    use std::f64::consts::TAU;
    let mut uniform = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..16384)
        .map(|i| {
            let noise = (-2.0 * uniform().max(1e-300).ln()).sqrt() * (TAU * uniform()).cos();
            let tones = sines.iter().map(|&(c, a)| a * (TAU * c * f64::from(i) / 16384.0).sin());
            u16::from((tones.sum::<f64>() + 0.4 * noise).round() as i8 as u8)
        })
        .collect()
}

/// Zoomed in, the table lists the tones of the record and no bump of its noise: a column of few
/// lines dips far deeper into the noise than one of many, the threshold does not follow it.
#[test]
fn every_zoom_lists_the_tones_and_none_of_the_noise() {
    use crate::fft_mcu::{Fold, tests::run_and_lines};
    use crate::take::FftSize;
    // lines 7454.72 and 7800.3 at 100 Hz
    const STRONG: (f64, f64) = (7454.72, 25.0);
    const WEAK: (f64, f64) = (7800.3, 0.5);
    for sines in [&[STRONG][..], &[STRONG, WEAK]] {
        let pops = noisy_record(sines);
        let mut floors = Vec::new();
        for zoom in 0..=3 {
            let f = Fft { zoom, start_bin: 8191, size: fft::Size::K16, ..fft() };
            let fold = Fold { start: f.start_bin, zoom };
            let (run, lines) = run_and_lines(FftSize::K16, f.window, fold, &pops);
            let mut t = Trace::new();
            t.update_from(&run, &lines, &f);
            floors.push(find(&t, &f, &|_| 0).floor);
            let table = build(&t, &f, RATE);
            let lines: Vec<f64> =
                (0..ROWS).map_while(|n| table.row(n)).map(|p| p.milli_hz as f64 / 1e5).collect();
            let tones = lines.iter().zip(sines).all(|(line, tone)| (line - tone.0).abs() < 1.0);
            assert!(lines.len() == sines.len() && tones, "zoom {zoom}: {lines:.1?}");
        }
        assert!(floors.iter().all(|&floor| floor == floors[0]), "{floors:?}");
    }
}

/// The trace of one run of `f` over the 16K record `pops`: a view below 16K is of its first half.
fn trace_of(f: &Fft, pops: &[u16], mut t: Trace) -> Trace {
    use crate::fft_mcu::{Fold, Run, tests::finished};
    use crate::take::FftSize;
    let take = if f.size == fft::Size::K16 { FftSize::K16 } else { FftSize::K8 };
    let fold = Fold { start: f.start_bin, zoom: f.zoom };
    let run = Run::view_shifted(take, f.window, fold, f.size, FftSize::K8.n());
    let (run, lines) = finished(run, &pops[..usize::from(take.n())]);
    t.update_from(&run, &lines, f);
    t
}

/// The two rows of two tones, both moved in steps of a tenth of a line over two columns, read the
/// tones: the first one, with the offset of the run's peak, within a quarter of a line, the
/// other one within a line. The marker and the label stand on the first row. A tone half way
/// between the last line of a column and the first one of the next has two columns of one level.
fn rows_follow_two_tones(window: fft::Window) {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (size, zoom) in [Size::K16, Size::K4].into_iter().flat_map(|s| [0, 1, 2, 3].map(|z| (s, z)))
    {
        let f = Fft { window, size, zoom, ..fft() };
        let view = fft::columns(&f);
        let line = f64::from(16384 / f.points()); // in cycles of the 16K record
        let (from, to) = (view.first_bin(60), view.first_bin(62));
        for tenth in 10 * from..=10 * to {
            let strong = tenth as f64 / 10.0;
            let tones = [strong, strong + view.first_bin(90) as f64 + 0.37];
            let pops = noisy_record(&[(tones[0] * line, 40.0), (tones[1] * line, 8.0)]);
            let t = trace_of(&f, &pops, Trace::new());
            let table = build(&t, &f, RATE);
            let mut errors = [f64::MAX; 2];
            for (n, error) in errors.iter_mut().enumerate() {
                if let Some(row) = table.row(n) {
                    *error = (row.milli_hz as f64 / 1e5 / line - tones[n]).abs();
                }
            }
            let peak = t.peak().unwrap().milli_hz(RATE, f.points());
            let marker = t.peak_column(&f).map(|(_, column)| column);
            let one = (Some(peak), marker) == (table.row(0).map(|r| r.milli_hz), table.column(0));
            let limit = if size == Size::K16 { 0.25 } else { 1.0 };
            if errors[0] > limit || errors[1] > 1.0 || !one {
                wrong.push((size, zoom, strong, errors, one));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{window:?}: {} wrong, {:.2?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

/// The tone of the first row of a 16K record of `sines`, in lines.
fn first_row(f: &Fft, sines: &[(f64, f64)]) -> f64 {
    let t = trace_of(f, &noisy_record(sines), Trace::new());
    build(&t, f, RATE).row(0).unwrap().milli_hz as f64 / 1e5
}

/// A tone on an odd line of a 16K take reads its frequency with a second one 3 dB lower three lines
/// away, at either side and at every place in a column of 3 or 4 lines. The even line beyond the
/// one between the two tones is of the second tone: taken as a neighbour of the first, it moves the
/// reading by a quarter of a line.
#[test]
fn a_second_tone_three_lines_away_leaves_the_frequency_of_the_first() {
    let f = Fft { size: fft::Size::K16, zoom: 3, ..fft() };
    let first = fft::columns(&f).first_bin(60) | 1;
    let mut wrong = Vec::new();
    for tone in (first..first + 28).step_by(2).map(|line| line as f64) {
        for away in [3.0, -3.0] {
            let read = first_row(&f, &[(tone, 40.0), (tone + away, 28.3)]);
            if (read - tone).abs() > 0.1 {
                wrong.push((tone, away, read));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, {wrong:.2?}", wrong.len());
}

/// With Hann a tone up to 0.4 lines beside an odd line of a 16K take reads its level with a second
/// one 12 dB lower three lines away, in another column: the even line between the two tones alone
/// tells how far the odd line is below the first one. Two tones in one column are not told apart.
#[test]
fn a_second_tone_three_lines_away_leaves_the_level_of_the_first() {
    let f = Fft { size: fft::Size::K16, zoom: 3, ..fft() };
    let view = fft::columns(&f);
    let first = view.first_bin(60) as u16 | 1;
    let level = 20.0 * (40.0f64 / 128.0).log10();
    let mut wrong = Vec::new();
    for (line, second) in (first..first + 28).step_by(2).flat_map(|l| [(l, l + 3), (l, l - 3)]) {
        if view.column(line) == view.column(second) {
            continue;
        }
        for tenth in (-4..=4).map(|tenth| f64::from(tenth) / 10.0) {
            let tones = [line, second].map(|line| f64::from(line) + tenth);
            let pops = noisy_record(&[(tones[0], 40.0), (tones[1], 10.0)]);
            let row = build(&trace_of(&f, &pops, Trace::new()), &f, RATE).row(0).unwrap();
            let error = f64::from(row.tenth_db) / 10.0 - level;
            if error.abs() > 0.4 {
                wrong.push((tones, error));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, {:.2?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// A single tone moved in steps of a tenth over the two lines at the edge of a column reads its
/// place between them with every window: the level read 0 leaves of the far even line is fine
/// enough and of the side where the tone's line is.
#[test]
fn a_single_tone_reads_its_place_between_two_lines_at_the_edge_of_a_column() {
    let mut wrong = Vec::new();
    for (window, limit) in WINDOWS.into_iter().zip([0.02, 0.01, 0.04]) {
        let f = Fft { window, size: fft::Size::K16, zoom: 3, ..fft() };
        for column in 60..64 {
            let edge = fft::columns(&f).first_bin(column) as f64;
            for tone in (-10..=10).map(|tenth| edge + f64::from(tenth) / 10.0) {
                let read = first_row(&f, &[(tone, 40.0)]);
                if (read - tone).abs() > limit {
                    wrong.push((window, tone, read));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, {wrong:.3?}", wrong.len());
}

/// With average and max hold as well, where the two columns waver around one level: a tone that
/// moves by 0.03 line around the middle of the last line of a column and the first of the next.
#[test]
fn average_and_hold_read_a_tone_between_two_columns() {
    let mut wrong = Vec::new();
    for window in [fft::Window::Hann, fft::Window::Rect, fft::Window::FlatTop] {
        for (mode, column) in [Mode::Average, Mode::MaxHold].map(|m| [(m, 60), (m, 61)]).concat() {
            let f = Fft { window, mode, avg_k: 2, size: fft::Size::K16, ..fft() };
            let middle = fft::columns(&f).first_bin(column) as f64 - 0.5;
            let mut t = Trace::new();
            for run in 0..16 {
                let tone = middle + 0.03 * f64::from(run * 7).sin();
                t = trace_of(&f, &noisy_record(&[(tone, 40.0)]), t);
                let read = build(&t, &f, RATE).row(0).unwrap().milli_hz as f64 / 1e5;
                if (read - tone).abs() > 0.25 {
                    wrong.push((window, mode, tone, read));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, {:.2?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// The record `pops` moved up by `codes`: a DC offset.
fn raised(pops: &[u16], codes: i8) -> Vec<u16> {
    pops.iter().map(|&p| u16::from((p as u8 as i8 + codes) as u8)).collect()
}

const WINDOWS: [fft::Window; 3] = [fft::Window::Hann, fft::Window::Rect, fft::Window::FlatTop];

/// A tone near the left edge shares its column with DC. It is the first row, at its frequency and
/// level and where the marker stands, whatever the DC offset (75 codes = 3 divisions); neither DC
/// nor the tone's skirt is a row.
#[test]
fn a_tone_beside_dc_in_one_column_is_row_zero() {
    const RATE: u64 = 2_500_000_000; // 2.5 MSa/s
    const AMP: f64 = 25.0;
    let mut wrong = Vec::new();
    for window in WINDOWS {
        for (hz, offset) in [1e3, 2e3, 3e3, 5e3].map(|hz| [0, 5, 75, -75].map(|o| (hz, o))).concat()
        {
            let f = Fft { window, size: fft::Size::K16, ..fft() };
            let line_hz = RATE as f64 / 1e3 / 16384.0;
            let pops = raised(&noisy_record(&[(hz / line_hz, AMP)]), offset);
            let t = trace_of(&f, &pops, Trace::new());
            let table = build(&t, &f, RATE);
            let peak = t.peak().unwrap().milli_hz(RATE, f.points());
            let marker = t.peak_column(&f).map(|(_, column)| column);
            let row = table.row(0).unwrap_or(PeakLevel { milli_hz: 0, tenth_db: 0 });
            let off_hz = (row.milli_hz as f64 / 1e3 - hz).abs();
            let off_db = f64::from(row.tenth_db) / 10.0 - 20.0 * (AMP / 128.0).log10();
            let one = (peak, marker) == (row.milli_hz, table.column(0));
            let second = table.row(1).map(|r| r.tenth_db - row.tenth_db);
            let max_db = if window == fft::Window::Rect { 1.0 } else { 0.5 };
            if off_hz > line_hz / 4.0 || off_db.abs() > max_db || !one || second.is_some() {
                wrong.push((window, hz, offset, off_hz, off_db, one, second));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:.1?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// The weaker one of two tones beside a DC level above both: from the DC lobe on over the first two
/// columns it has the second row, in every zoom, in a view of merged lines, with average and max
/// hold.
#[test]
fn a_weak_tone_beside_dc_has_its_row() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (window, size) in WINDOWS.map(|w| [Size::K16, Size::K4].map(|s| (w, s))).concat() {
        for (zoom, mode) in [0, 1, 2, 3]
            .map(|z| (z, Mode::Normal))
            .into_iter()
            .chain([(0, Mode::Average), (0, Mode::MaxHold)])
        {
            let f = Fft { window, size, zoom, mode, avg_k: 2, ..fft() };
            let view = fft::columns(&f);
            let line = f64::from(16384 / f.points()); // in cycles of the 16K record
            let from = dc_bins(window, size.shift()) + 1;
            for step in 0..=4 * (view.first_bin(2).max(from + 4) - from) {
                let weak = from as f64 + step as f64 / 4.0;
                let strong = view.first_bin(90) as f64 + 0.37;
                let pops = noisy_record(&[(strong * line, 40.0), (weak * line, 8.0)]);
                let mut t = Trace::new();
                for offset in [60, 62] {
                    t = trace_of(&f, &raised(&pops, offset), t);
                }
                let rows = [0, 1].map(|n| build(&t, &f, RATE).row(n));
                let read = |n: usize| rows[n].map_or(0.0, |r| r.milli_hz as f64 / 1e5 / line);
                // the line of a tone between two lines is below the tone (`Run::rise`)
                let db = rows[1].map_or(0.0, |r| f64::from(r.tenth_db) / 10.0) + 24.1;
                if (read(0) - strong).abs() > 1.0
                    || (read(1) - weak).abs() > 1.0
                    || !(-4.5..0.5).contains(&db)
                {
                    wrong.push((window, size, zoom, mode, weak, read(1), db));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:.1?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// One tone alone is one row. The skirt of the rectangular window falls slowly, 50 dB in 100 lines
/// and 60 dB in 318, and carries the noise up to the levels of the table: the user reads tones that
/// the signal does not have. With every window the noise itself is a row that comes and goes if the
/// level of `noise_power` falls far too low in some records or `NOISE_CODES` is too small. A tone
/// every quarter of a line, each under a noise of its own.
#[test]
fn one_tone_is_one_row() {
    use crate::fft::Size;
    const TONES: u32 = 240;
    let mut wrong = Vec::new();
    for (size, zoom) in [Size::K16, Size::K4].map(|s| [0, 2].map(|z| (s, z))).concat() {
        for (window, codes) in WINDOWS.map(|w| [25.0, 100.0].map(|a| (w, a))).concat() {
            let f = Fft { window, size, zoom, ..fft() };
            let line = f64::from(16384 / f.points()); // in cycles of the 16K record
            let first = fft::columns(&f).first_bin(100) as f64;
            let second_row = |n: &u32| {
                let tone = first + f64::from(*n) / 4.0;
                let pops = record_with_noise(u64::from(*n), &[(tone * line, codes)]);
                build(&trace_of(&f, &pops, Trace::new()), &f, RATE).row(1).is_some()
            };
            let seen = (0..TONES).filter(second_row).count();
            println!("{size:?} zoom {zoom} {window:?} {codes} codes: {seen} of {TONES}");
            if 100 * seen > TONES as usize {
                wrong.push((size, zoom, window, codes, seen));
            }
        }
    }
    assert!(wrong.is_empty(), "tones of {TONES} with a second row: {wrong:?}");
}

/// A second tone that stands clear of the skirt of the first keeps its row with the rectangular
/// window: from 14 dB above the skirt on, at 318 lines 16 dB, on both sides. The skirt of a tone
/// half way between two lines, the highest, is 34, 40, 50 and 60 dB below it at 16, 32, 100 and
/// 318 lines.
#[test]
fn a_second_tone_clear_of_the_skirt_has_its_row() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (size, zoom) in [Size::K16, Size::K4].map(|s| [0, 2, 3].map(|z| (s, z))).concat() {
        let f = Fft { window: fft::Window::Rect, size, zoom, ..fft() };
        let view = fft::columns(&f);
        let line = f64::from(16384 / f.points()); // in cycles of the 16K record
        for (lines, below) in [(16.0, 20.0), (32.0, 26.0), (100.0, 36.0), (318.0, 44.0)] {
            for (codes, n) in
                [25.0, 100.0].map(|a| [0, 1, 2, 3, 4, 5, 6, 7].map(|n| (a, n))).concat()
            {
                let (from, side) = if n % 2 == 0 { (40, 1.0) } else { (200, -1.0) };
                let first = view.first_bin(from) as f64 + f64::from(n) + 0.5;
                let second = first + side * (lines + f64::from(n) / 8.0);
                let Some(column) = view.column(second as u16) else { continue };
                if column.abs_diff(from) <= 5 {
                    continue; // may be too close for a row at any level
                }
                let level = codes * 10f64.powf(-below / 20.0);
                let tones = [(first * line, codes), (second * line, level)];
                let pops = record_with_noise(n as u64, &tones);
                let table = build(&trace_of(&f, &pops, Trace::new()), &f, RATE);
                let read = |k| table.row(k).map_or(0.0, |r| r.milli_hz as f64 / 1e5 / line);
                if !(1..ROWS).any(|k| (read(k) - second).abs() <= 1.0) {
                    wrong.push((size, zoom, lines, codes, n, [0, 1, 2].map(read)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:.1?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// DC is no peak and leaves none beside it, at any level and in any view.
#[test]
fn dc_alone_has_no_row() {
    for (window, zoom) in WINDOWS.map(|w| [0, 1, 2, 3].map(|z| (w, z))).concat() {
        for size in [fft::Size::K16, fft::Size::K4] {
            for offset in [5, 75, 120] {
                let f = Fft { window, size, zoom, ..fft() };
                let t = trace_of(&f, &raised(&noisy_record(&[]), offset), Trace::new());
                let table = build(&t, &f, RATE);
                assert_eq!(table.len(), 0, "{window:?} {size:?} zoom {zoom} {offset}: {table:?}");
            }
        }
    }
}

#[test]
fn rows_follow_two_tones_hann() {
    rows_follow_two_tones(fft::Window::Hann);
}

#[test]
fn rows_follow_two_tones_rect() {
    rows_follow_two_tones(fft::Window::Rect);
}

#[test]
fn rows_follow_two_tones_flat_top() {
    rows_follow_two_tones(fft::Window::FlatTop);
}

/// How far row `n` is from the tone at `tone` lines of `codes`: in lines and dB.
fn off_tone(table: &PeakTable, n: usize, lines: f64, (tone, codes): (f64, f64)) -> [f64; 2] {
    let row = table.row(n).expect("a peak");
    let level = f64::from(row.tenth_db) / 10.0;
    [row.milli_hz as f64 / 1e5 / lines - tone, level - 20.0 * (codes / 128.0).log10()]
}

/// The largest offsets of a row from its tone: in lines and dB (0.05 of it the shown tenth).
fn limits(window: fft::Window) -> [f64; 2] {
    [if window == fft::Window::FlatTop { 0.05 } else { 0.02 }, 0.2]
}

/// The five rows are the five strongest tones, strongest first, each with its frequency and its
/// level, not those of the line next to it: at every zoom and in a view that does not begin at
/// 0 Hz, moved in steps of an eighth of a line under 0.4 codes of noise. A line alone is up to half
/// a line and 1.4 dB (Hann) or 3.9 dB (Rect) off. With Rect the skirts of tones 91 lines apart, as
/// the views of few lines need them, move each other by up to a tenth of a line.
#[test]
fn every_row_is_at_its_tone() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (size, window) in [Size::K16, Size::K8].map(|s| WINDOWS.map(|w| (s, w))).concat() {
        let lines = f64::from(16384 / size.points()); // in cycles of the 16K record
        let mut largest = [0.0f64; 2];
        for (zoom, start_bin) in [(0, 0), (1, 0), (2, 0), (3, 0), (3, 2000)] {
            let f = Fft { window, size, zoom, start_bin, ..fft() };
            let first = fft::columns(&f).first_bin(0) as f64;
            let mut limits = limits(window);
            if window == fft::Window::Rect && zoom >= 2 {
                limits[0] = 0.1;
            }
            for step in 0..8u32 {
                let at = f64::from(step) / 8.0;
                let tones = if zoom < 2 {
                    [1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0]
                        .map(|h| ((164.0 + at) * h, 60.0 / h))
                        .to_vec()
                } else {
                    // steps that give each tone an offset of its own
                    [(41.0, 30.0), (132.2, 27.0), (223.4, 24.0), (318.6, 21.0), (409.8, 18.0)]
                        .map(|(line, codes)| (first + at + line, codes))
                        .to_vec()
                };
                let cycles: Vec<_> = tones.iter().map(|&(c, a)| (c * lines, a)).collect();
                let pops = record_with_noise(u64::from(step), &cycles);
                let table = build(&trace_of(&f, &pops, Trace::new()), &f, RATE);
                for (n, &tone) in tones.iter().take(ROWS).enumerate() {
                    let off = off_tone(&table, n, lines, tone);
                    (0..2).for_each(|i| largest[i] = largest[i].max(off[i].abs()));
                    if (0..2).any(|i| off[i].abs() > limits[i]) {
                        wrong.push((size, window, zoom, start_bin, step, n, off));
                    }
                }
            }
        }
        println!("{size:?} {window:?}: {:.3} line, {:.2} dB", largest[0], largest[1]);
    }
    assert!(wrong.is_empty(), "{} wrong: {:.3?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// The same with 1K to 4K FFT points, whose lines are two to eight merged ones of the 8K take: a
/// line alone is up to a whole one of these off. In steps of a sixteenth of a line, so that the
/// tones are on, beside and between the merged lines and on both sides of the edge of two bins.
#[test]
fn every_row_of_a_short_fft_is_at_its_tone() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (size, window) in [Size::K4, Size::K2, Size::K1].map(|s| WINDOWS.map(|w| (s, w))).concat() {
        let lines = f64::from(16384 / size.points()); // in cycles of the 16K record
        let mut largest = [0.0f64; 2];
        for (zoom, start_bin) in [(0, 0), (1, 0), (1, 200)] {
            let f = Fft { window, size, zoom, start_bin, ..fft() };
            let view = fft::columns(&f);
            let mut limits = limits(window);
            if window == fft::Window::Rect {
                // a tenth of a line of the 8K take, as above: the skirts of the other tones can
                // hide on which side of its line a tone very near to it is
                limits[0] = 0.1 * f64::from(size.points()) / 8192.0;
            }
            for step in 0..16u32 {
                let at = f64::from(step) / 16.0;
                // columns and parts of a line that give each tone an offset of its own
                let tones = [(20, 0.0, 30.0), (68, 0.2, 27.0), (117, 0.4, 24.0), (166, 0.6, 21.0)]
                    .into_iter()
                    .chain([(215, 0.8, 18.0)])
                    .map(|(c, part, codes)| (view.first_bin(c) as f64 + at + part, codes))
                    .collect::<Vec<_>>();
                let cycles: Vec<_> = tones.iter().map(|&(c, a)| (c * lines, a)).collect();
                let pops = record_with_noise(u64::from(step), &cycles);
                let table = build(&trace_of(&f, &pops, Trace::new()), &f, RATE);
                for (n, &tone) in tones.iter().enumerate() {
                    let off = off_tone(&table, n, lines, tone);
                    (0..2).for_each(|i| largest[i] = largest[i].max(off[i].abs()));
                    if (0..2).any(|i| off[i].abs() > limits[i]) {
                        wrong.push((size, window, zoom, start_bin, step, n, off));
                    }
                }
            }
        }
        println!("{size:?} {window:?}: {:.3} line, {:.2} dB", largest[0], largest[1]);
    }
    assert!(wrong.is_empty(), "{} wrong: {:.3?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// A harmonic between two lines keeps its row before a weaker one on its line: with Rect the ninth
/// of this square, 0.36 of a line off, has a line 0.3 dB below that of the eleventh.
#[test]
fn a_square_lists_its_harmonics_in_order() {
    let f = Fft { window: fft::Window::Rect, size: fft::Size::K16, ..fft() };
    let square = [1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0].map(|h| (1813.0 / 11.0 * h, 60.0 / h));
    let table = build(&trace_of(&f, &noisy_record(&square), Trace::new()), &f, RATE);
    let rows = [0, 1, 2, 3, 4].map(|n| table.row(n).expect("a peak"));
    for (row, (tone, _)) in rows.iter().zip(square) {
        assert!((row.milli_hz as f64 / 1e5 - tone).abs() < 0.5, "{tone}: {rows:?}");
    }
    assert!(rows.is_sorted_by(|a, b| a.tenth_db > b.tenth_db), "{rows:?}");
}

/// With average and max hold a row does not jump between its tone and its line from run to run: a
/// tone half way between the last line of a column and the first one of the next has two columns
/// of one level, and the noise of the run says which is higher.
#[test]
fn a_held_row_stays_at_its_tone() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for (mode, window) in [Mode::Average, Mode::MaxHold].map(|m| WINDOWS.map(|w| (m, w))).concat() {
        for (size, zoom) in [(Size::K16, 0), (Size::K8, 3)] {
            let f = Fft { window, size, zoom, mode, avg_k: 3, ..fft() };
            let (view, lines) = (fft::columns(&f), f64::from(16384 / size.points()));
            for boundary in [101, 102, 151] {
                let strong = (view.first_bin(40) as f64 + 0.2, 60.0);
                let weak = (view.first_bin(boundary) as f64 - 0.5, 30.0);
                let mut t = Trace::new();
                for run in 0..16 {
                    let tones = [strong, weak].map(|(line, a)| (line * lines, a));
                    t = trace_of(&f, &record_with_noise(run, &tones), t);
                    let off = off_tone(&build(&t, &f, RATE), 1, lines, weak);
                    if (0..2).any(|i| off[i].abs() > limits(window)[i]) {
                        wrong.push((mode, window, size, boundary, run, off));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:.3?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// "Pk", the marker and the first row are one peak, and the marker lifts the number of that peak
/// alone. Fault: of two tones, one on its line and one 0.7 dB stronger half way between two lines
/// (its lines read 0.7 dB less than the line of the other), the marker and "Pk" name the first and
/// row 1 the second; with max hold the marker of the last run stands on row 2, and the number of
/// row 1 is drawn a marker above its peak.
#[test]
fn the_marker_and_the_first_row_are_one_peak() {
    use crate::fft_view::{MARK_ROWS, row};
    let setup = crate::setup::Setup::default();
    let tones = |on_line: f64, between: f64| [(1000.0, on_line), (2400.5, between)];
    for window in [fft::Window::Hann, fft::Window::Rect] {
        let f = Fft { window, size: fft::Size::K16, marker: true, ..fft() };
        // 0.7 dB = a factor 1.084
        let t = trace_of(&f, &noisy_record(&tones(40.0, 43.4)), Trace::new());
        let table = build(&t, &f, RATE);
        let (first, peak) = (table.row(0).expect("a row"), t.peak().expect("a peak"));
        assert!((first.milli_hz as f64 / 1e5 - 2400.5).abs() < 0.05, "{window:?} {first:?}");
        assert_eq!(t.peak_column(&f).map(|(_, c)| c), table.column(0), "{window:?} marker");
        let label = (peak.milli_hz(RATE, f.points()), fft::code_db_tenths(peak.code));
        assert_eq!(label, (first.milli_hz, first.tenth_db), "{window:?} Pk");

        // max hold: the tone on its line was stronger once, the last run has the other one
        let held = Fft { mode: Mode::MaxHold, ..f };
        let t = trace_of(&held, &noisy_record(&tones(60.0, 43.4)), Trace::new());
        let t = trace_of(&held, &record_with_noise(2, &tones(40.0, 43.4)), t);
        let marked = t.peak_column(&held).map(|(_, c)| c).expect("a marker");
        let traces = [t, Trace::new()];
        let shown = ShownPeaks::of(&traces, &held, &setup, [0; 2]);
        assert_eq!(shown.table.column(1), Some(marked), "{window:?} the marker is on row 2");
        for (n, (column, tip)) in shown.table.tips().take(2).enumerate() {
            let lift = if column == marked { MARK_ROWS } else { 0 };
            let y = i32::from(row(traces[0].code(column), &held));
            assert_eq!(tip.map(i32::from), Some(99 - (y + lift)), "{window:?} row {}", n + 1);
        }
    }
}

/// A square lists its harmonics without a gap where they are two columns or more apart, at every
/// size, zoom and window. Fault: a rule that asks for more columns between two peaks leaves out
/// 30, 70 and 110 kHz of a 10 kHz square at 8K, and the user reads 50 kHz as the next harmonic.
/// Fault: 5.04 and 15.1 kHz stand at column edges, Flat top fills the columns 0 to 3 with them, and
/// 15.1 kHz has no row.
#[test]
fn a_square_misses_no_harmonic_between_listed_ones() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    // of 2.5 MSa/s
    let mut squares = [Size::K16, Size::K8].map(|s| [6.1, 10.0, 13.3].map(|k| (s, k))).concat();
    squares.push((Size::K8, 5.0424));
    for (size, khz) in squares {
        let first = khz / 2500.0 * 16384.0;
        let square = [1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0].map(|h| (first * h, 63.7 / h));
        let pops = noisy_record(&square);
        for (window, zoom) in WINDOWS.map(|w| [0, 1, 2].map(|z| (w, z))).concat() {
            let f = Fft { window, size, zoom, ..fft() };
            let lines = f64::from(16384 / f.points());
            let table = build(&trace_of(&f, &pops, Trace::new()), &f, RATE);
            let rows = [0, 1, 2, 3, 4]
                .map(|n| table.row(n).map_or(0.0, |r| r.milli_hz as f64 / 1e5 / lines));
            let shown = square
                .iter()
                .take(ROWS)
                .filter(|t| fft::columns(&f).column((t.0 / lines) as u16).is_some());
            if shown.zip(rows).any(|(t, row)| (row - t.0 / lines).abs() > 1.0) {
                wrong.push((size, window, zoom, khz, rows.map(|r| r * lines / first)));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:.1?}", wrong.len(), &wrong[..wrong.len().min(6)]);
}

/// DC, noise and a hum of less than one cycle in the record, which is in the DC lobe alone: "Pk" is
/// the strongest line outside the lobe, not a weaker one beside it. Without the hum no line is a
/// row; with it the skirt beside the lobe may be one.
#[test]
fn dc_and_noise_have_the_strongest_line_as_peak_and_no_row() {
    use crate::fft::Size;
    let mut wrong = Vec::new();
    for size in [Size::K16, Size::K8, Size::K4, Size::K2, Size::K1] {
        for (window, zoom) in WINDOWS.map(|w| [0, 1, 2, 3].map(|z| (w, z))).concat() {
            for (noise, hum) in (0..8).map(|n| (n, [0.0, 0.1, 0.2, 0.3][n as usize % 4])) {
                let f = Fft { window, size, zoom, ..fft() };
                let line = f64::from(16384 / f.points()); // in cycles of the 16K record
                let pops = raised(&record_with_noise(noise, &[(0.3 * line, hum)]), 75);
                let t = trace_of(&f, &pops, Trace::new());
                let view = fft::columns(&f);
                let clear = (0..COLUMNS).filter(|&c| view.first_bin(c) >= t.dc_bins(&f));
                let top = clear.chain([BESIDE_DC]).map(|c| t.code(c)).max().unwrap();
                let at = view.column(t.peak().unwrap().bin).unwrap();
                let peak = t.code(if view.first_bin(at) < t.dc_bins(&f) { BESIDE_DC } else { at });
                let rows = build(&t, &f, RATE).len();
                if peak != top || (hum == 0.0 && rows != 0) {
                    wrong.push((size, window, zoom, hum, peak - top, rows));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}

/// The table of a record of the first `samples` of `pops`.
fn short_table(f: &Fft, pops: &[u16], samples: u16) -> PeakTable {
    use crate::fft_mcu::{Fold, Run, tests::finished};
    use crate::take::FftSize;
    let fold = Fold { start: f.start_bin, zoom: f.zoom };
    let run = Run::view_shifted(FftSize::K8, f.window, fold, f.size, samples);
    let (run, lines) = finished(run, &pops[..usize::from(samples)]);
    let mut t = Trace::new();
    t.update_from(&run, &lines, f);
    build(&t, f, RATE)
}

/// Views of a short record: samples, window, size, zoom.
fn short_views() -> impl Iterator<Item = (u16, Fft)> {
    use crate::fft::Size;
    [8000, 4000].into_iter().flat_map(|samples| {
        WINDOWS.into_iter().flat_map(move |window| {
            [Size::K16, Size::K8, Size::K4, Size::K1].into_iter().flat_map(move |size| {
                (0..4).map(move |zoom| (samples, Fft { window, size, zoom, ..fft() }))
            })
        })
    })
}

/// A record of 4000 or 8000 samples (record length 4K, 8K) has zeros after it: the skirt of its
/// tone has bumps between the zeros of the sinc, which stood in the table as tones.
#[test]
fn one_tone_of_a_short_record_is_one_row() {
    let mut wrong = Vec::new();
    for (samples, f) in short_views() {
        let line = f64::from(16384 / f.points()); // in cycles of the 16K record
        for codes in [25.0, 60.0, 100.0] {
            let more = |n: &u32| {
                let tone = fft::columns(&f).first_bin(100) as f64 + f64::from(*n) * 0.54;
                let pops = record_with_noise(u64::from(n + 100), &[(tone * line, codes)]);
                short_table(&f, &pops, samples).len() != 1
            };
            let seen = (0..32).filter(more).count();
            if seen > 0 {
                wrong.push((samples, f.window, f.size, f.zoom, codes, seen));
            }
        }
    }
    assert!(wrong.is_empty(), "of 32: {} {wrong:?}", wrong.len());
}

/// The rule against those bumps leaves a second tone its row: 10 dB below the first one 4 columns
/// from it, 20 dB at 10 columns, 30 dB at 60.
#[test]
fn a_second_tone_of_a_short_record_has_its_row() {
    let mut wrong = Vec::new();
    for (samples, f) in short_views() {
        let view = fft::columns(&f);
        let line = f64::from(16384 / f.points()); // in cycles of the 16K record
        for (columns, below) in [(4, 10.0), (10, 20.0), (60, 30.0)] {
            // the main lobe of flat top is 5 lines of the record wide on each side
            let apart =
                (view.first_bin(100 + columns) - view.first_bin(100)) * usize::from(samples);
            if f.window == fft::Window::FlatTop && apart < 5 * f.points() as usize {
                continue;
            }
            let lost = |n: &u32| {
                let first = view.first_bin(100) as f64 + f64::from(*n) * 0.54;
                let second = first + (view.first_bin(100 + columns) - view.first_bin(100)) as f64;
                let weak = 60.0 * 10f64.powf(-below / 20.0);
                let tones = [(first * line, 60.0), (second * line, weak)];
                let table =
                    short_table(&f, &record_with_noise(u64::from(n + 100), &tones), samples);
                let at = |n| table.row(n).map_or(0.0, |r| r.milli_hz as f64 / 1e5 / line);
                (at(1) - second).abs() > 1.0 + view.first_bin(1) as f64
            };
            let seen = (0..32).filter(lost).count();
            if seen > 0 {
                wrong.push((samples, f.window, f.size, f.zoom, columns, seen));
            }
        }
    }
    assert!(wrong.is_empty(), "of 32: {} {wrong:?}", wrong.len());
}
