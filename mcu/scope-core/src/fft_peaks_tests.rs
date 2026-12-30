use super::*;
use crate::fft::{Fft, Mode, Peak};
use crate::fft_mcu::{FLOOR_CODE, dc_bins};
use crate::num::isqrt;

const RATE: u64 = 1_638_400_000; // 1.6384 MS/s: bin spacing 100 Hz at N = 16384
const OFF: i16 = fft::ZERO_DBFS_CODE as i16;

fn fft() -> Fft {
    Fft { on: true, ..Fft::default() }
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
    t.keep_lines(&line, &fft());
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
fn threshold_min_separation_and_dc_lobe() {
    let f = fft();
    // neighbour of the strongest 2 columns away (within MIN_SEP): not a second row; 70 dB down:
    // below the window (the floor is at code 2: the column is above the noise threshold 215 and
    // under the window's 466);
    // column 0 holds the DC lobe: excluded even though it is the largest
    let t = trace(&[(0, -20), (100, -50), (102, -150), (150, -50 - code(70.0))], -1790);
    let p = build(&t, &f, RATE);
    assert_eq!(p.row(0).unwrap().tenth_db, fft::code_db_tenths(-50));
    assert!(p.row(1).is_none(), "{p:?}");
    // no run: empty
    assert_eq!(build(&Trace::new(), &f, RATE), PeakTable::default());
}

#[test]
fn second_peak_needs_min_sep_columns_and_the_60_db_window() {
    let f = fft();
    // MIN_SEP - 1 columns from the strongest: no row; MIN_SEP columns: a row
    let near = build(&trace(&[(100, -600), (100 + MIN_SEP - 1, -700)], -4000), &f, RATE);
    assert!(near.row(1).is_none(), "{near:?}");
    let far = build(&trace(&[(100, -600), (100 + MIN_SEP, -700)], -4000), &f, RATE);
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
    t.keep_lines(&[0; COLUMNS], &f);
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
    t.keep_lines(&lines, &view(2, 0));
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
    // a shoulder MIN_SEP columns away from the peak the slope leads to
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
    use std::f64::consts::TAU;
    let mut state = 1u64;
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
            floors.push(find(&t, &f).floor);
            let table = build(&t, &f, RATE);
            let lines: Vec<f64> =
                (0..ROWS).map_while(|n| table.row(n)).map(|p| p.milli_hz as f64 / 1e5).collect();
            let tones = lines.iter().zip(sines).all(|(line, tone)| (line - tone.0).abs() < 1.0);
            assert!(lines.len() == sines.len() && tones, "zoom {zoom}: {lines:.1?}");
        }
        assert!(floors.iter().all(|&floor| floor == floors[0]), "{floors:?}");
    }
}
