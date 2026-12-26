use super::*;
use crate::fft::{Fft, Mode, Peak};
use crate::fft_mcu::{FLOOR_CODE, dc_bins};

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
    let mut t = Trace::new();
    t.update(&cols, Mode::Normal, 0, Peak { bin, code });
    t
}

/// Codes of a level `db` below 0 dBFS (1 code = 3.0103 / 64 dB).
fn code(db: f64) -> i32 {
    (db / 3.0103 * 64.0).round() as i32
}

#[test]
fn five_peaks_strongest_first_with_column_centre_frequency() {
    let f = fft();
    // columns of 8192 / 300 bins = 2730.67 Hz; strongest at column 100, then 60, 200, 20, 250;
    // a sixth (column 150) clears the noise floor (code 213) and the 60 dB window, but the table
    // has five rows
    let t = trace(
        &[(100, -600), (60, -900), (200, -1200), (20, -1500), (250, -1550), (150, -1570)],
        -3000,
    );
    let p = build(&t, &f, RATE);
    assert_eq!(usize::from(p.len()), ROWS);
    let cols = [100u64, 60, 200, 20, 250];
    let (start, stop) = fft::range_milli_hz(&f, RATE);
    for (n, c) in cols.iter().enumerate() {
        let mhz = p.row(n, start, stop).expect("row").milli_hz;
        let centre = start + (2 * c + 1) * (stop - start) / 600;
        assert_eq!(mhz, centre, "row {n}");
    }
    assert_eq!(p.row(0, start, stop).unwrap().tenth_db, fft::code_db_tenths(-600));
    assert_eq!(p.row(4, start, stop).unwrap().tenth_db, fft::code_db_tenths(-1550));
    assert!(p.row(ROWS, start, stop).is_none() && ROWS == 5);
    // levels fall row by row
    assert!(
        (0..4).all(|n| p.row(n, start, stop).unwrap().tenth_db
            > p.row(n + 1, start, stop).unwrap().tenth_db)
    );
}

#[test]
fn exact_bin_of_the_run_peak_replaces_the_column_centre() {
    let f = fft();
    // column 100 = bins 2731..=2757 (first_bin = ceil(c 8192 / 300)); the run's peak bin 2740 =
    // 274.0 kHz
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let t = trace_with_peak(&[(100, -600)], -3000, (2740, -600));
    assert_eq!(build(&t, &f, RATE).row(0, a, b).unwrap().milli_hz, 274_000_000);
    // a peak bin outside that column: the centre
    let t = trace_with_peak(&[(100, -600)], -3000, (5000, -600));
    assert_ne!(build(&t, &f, RATE).row(0, a, b).unwrap().milli_hz, 500_000_000);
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
    let (a, b) = fft::range_milli_hz(&f, RATE);
    assert_eq!(p.row(0, a, b).unwrap().tenth_db, fft::code_db_tenths(-50));
    assert!(p.row(1, a, b).is_none(), "{p:?}");
    // no run: empty
    assert_eq!(build(&Trace::new(), &f, RATE), PeakTable::default());
}

#[test]
fn second_peak_needs_min_sep_columns_and_the_60_db_window() {
    let f = fft();
    let (a, b) = fft::range_milli_hz(&f, RATE);
    // MIN_SEP - 1 columns from the strongest: no row; MIN_SEP columns: a row
    let near = build(&trace(&[(100, -600), (100 + MIN_SEP - 1, -700)], -4000), &f, RATE);
    assert!(near.row(1, a, b).is_none(), "{near:?}");
    let far = build(&trace(&[(100, -600), (100 + MIN_SEP, -700)], -4000), &f, RATE);
    assert!(far.row(1, a, b).is_some(), "{far:?}");
    // 59 dB below the strongest: inside the window; 61 dB: outside. The strongest is near 0 dBFS
    // (code 1742) and the floor at code 2: the noise threshold is 215, the window's 466, so the
    // window, not the 10 dB over the minimum, is the binding threshold (61 dB down = code 445)
    let inside = build(&trace(&[(100, -50), (150, -50 - code(59.0))], -1790), &f, RATE);
    assert!(inside.row(1, a, b).is_some(), "{inside:?}");
    let outside = build(&trace(&[(100, -50), (150, -50 - code(61.0))], -1790), &f, RATE);
    assert!(outside.row(1, a, b).is_none(), "{outside:?}");
}

#[test]
fn zoomed_view_places_rows_in_the_shown_span() {
    // zoom x4 from bin 1024: the span is 2048 bins, column 100 sits at its own centre
    let f = Fft { zoom: 2, start_bin: 1024, ..fft() };
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let p = build(&trace(&[(100, -600)], -3000), &f, RATE);
    assert_eq!(p.row(0, a, b).unwrap().milli_hz, centre(100, a, b));
    let whole = fft::range_milli_hz(&fft(), RATE);
    assert!(a > whole.0 && b < whole.1, "the zoomed span lies inside the whole one");
}

#[test]
fn thd_of_second_and_third_harmonic() {
    let f = fft();
    // fundamental column 20; 2nd at 40 (-40 dB = 1 %), 3rd at 60 (-60 dB = 0.1 %): THD =
    // sqrt(1e-4 + 1e-6) = 1.005 %
    let (c1, h2, h3) = (-500, -500 - code(40.0), -500 - code(60.0));
    // exact bin so the harmonics land at the multiples of f0 (bin 563 = column 20.6 -> column 20)
    let t = trace_with_peak(&[(20, c1), (40, h2), (60, h3)], -5000, (560, c1 as i16));
    let (start, stop) = fft::range_milli_hz(&f, RATE);
    let f0 = fft::bin_milli_hz(560, RATE, f.points());
    let col = |m: u64| ((m - start) * 300 / (stop - start)) as usize;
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
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let columns = |levels: [i32; 4]| {
        let shape: Vec<(usize, i32)> =
            levels.iter().enumerate().map(|(n, l)| (100 + n, l - 1000)).collect();
        let table = build(&trace(&[&shape[..], &[(200, -500)]].concat(), -3000), &f, RATE);
        (0..ROWS).filter_map(|n| table.row(n, a, b)).map(|r| r.milli_hz).collect::<Vec<_>>()
    };
    let at = |c| centre(c, a, b);
    assert_eq!(columns([5, 7, 7, 9]), [at(200), at(103)], "rising");
    assert_eq!(columns([9, 7, 7, 5]), [at(200), at(100)], "falling");
    assert_eq!(columns([5, 7, 7, 5]), [at(200), at(101)], "top");
    // a shoulder MIN_SEP columns away from the peak the slope leads to
    let slope = [(100, -905), (101, -903), (102, -903), (103, -901), (104, -840), (105, -820)];
    let table = build(&trace(&slope, -3000), &f, RATE);
    assert_eq!((table.len(), table.row(0, a, b).unwrap().milli_hz), (1, at(105)));
}

/// Without the exact bin the fundamental may lie anywhere in its column, so harmonic h may lie
/// h / 2 columns from h times the column centre.
#[test]
fn thd_without_an_exact_bin_finds_every_harmonic() {
    let f = fft();
    let (start, stop) = fft::range_milli_hz(&f, RATE);
    let col = |bin: u32| {
        let m = fft::bin_milli_hz(bin as u16, RATE, f.points());
        ((m - start) * 300 / (stop - start)) as usize
    };
    // column 40 = bins 1093..=1119
    for bin in [1093, 1106, 1119] {
        assert_eq!(col(bin), 40);
        let mut lines = vec![(40, -500)];
        lines.extend((2..=6).map(|h| (col(h * bin), -500 - code(40.0))));
        // five harmonics of 1 % each: sqrt(5) %
        let thd = build(&trace(&lines, -5000), &f, RATE).thd_centi().unwrap();
        assert!(thd.abs_diff(224) <= 1, "bin {bin}: THD {thd} (0.01 %)");
    }
    // the search ranges of neighbouring harmonics would overlap: no value
    let t = trace(&[(5, -500), (11, -500 - code(40.0))], -5000);
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
}

#[test]
fn thd_none_without_a_resolvable_or_visible_harmonic() {
    let f = fft();
    // fundamental at the highest columns: every harmonic lies beyond the span
    let t = trace(&[(290, -500)], -5000);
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
    assert_eq!(ratio_q32(0), 1 << 32);
    assert_eq!(ratio_q32(64), 1 << 31);
    assert!((ratio_q32(32) as i64 - 3_037_000_500).abs() < 4000, "{}", ratio_q32(32));
    assert_eq!(ratio_q32(64 * 40), 0);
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

#[test]
fn first_peak_column_is_the_first_column_clear_of_the_dc_lobe() {
    for (start, span) in [(0u32, 8192u32), (0, 300), (0, 17), (5, 1000), (4000, 4192), (1, 1)] {
        for dc in 0..40u32 {
            let by_scan = (0..COLUMNS)
                .find(|&c| {
                    u64::from(start) + (c as u64 * u64::from(span)).div_ceil(COLUMNS as u64)
                        >= u64::from(dc)
                })
                .unwrap_or(COLUMNS);
            assert_eq!(
                first_peak_column(start, span, dc).min(COLUMNS),
                by_scan,
                "{start} {span} {dc}"
            );
        }
    }
}

/// A clean sine near the upper edge of its column: the next column holds its window skirt (Hann
/// -6 dB); the exact-bin search of the 2nd harmonic read it as a harmonic (THD 50 %).
#[test]
fn thd_of_a_clean_sine_at_the_column_edge_is_none() {
    let f = fft();
    let t = trace_with_peak(&[(1, -500), (2, -628)], -5000, (54, -500));
    assert_eq!(build(&t, &f, RATE).thd_centi(), None);
}

/// Every exact bin of a clean sine, widest column (27 bins) to narrowest (1 bin), Hann and
/// flat-top: the columns that hold a bin of the main lobe (`dc_bins` bins to each side of the
/// peak bin) are never read as a harmonic.
#[test]
fn thd_of_a_clean_sine_never_reads_its_main_lobe_columns() {
    use crate::fft::{Size, Window};
    for window in [Window::Hann, Window::FlatTop] {
        for size in [Size::K16, Size::K8, Size::K4, Size::K2, Size::K1] {
            for zoom in [0, 3] {
                let f = Fft { window, size, zoom, ..fft() };
                let (start, span) = (fft::shown_start_bin(&f), fft::span_bins(&f));
                let rate = RATE * u64::from(f.points()) / 16384;
                let col = |bin: u32| ((bin - start) * COLUMNS as u32 / span) as usize;
                let radius = dc_bins(window, size.shift()) as u32;
                let first = first_peak_column(start, span, radius);
                for bin in radius..(start + span).min(220) {
                    let c0 = col(bin);
                    if c0 < first {
                        continue;
                    }
                    let skirt = -500 - code(6.0);
                    let mut lines = Vec::new();
                    for lobe in bin.saturating_sub(radius)..(bin + radius + 1).min(start + span) {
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

/// A real 2nd harmonic outside the main lobe columns is still measured (bin 80 = column 2, harmonic
/// at bin 160 = column 5, the skirt in column 3).
#[test]
fn thd_measures_a_harmonic_beyond_the_main_lobe_columns() {
    let f = fft();
    let h2 = -500 - code(40.0);
    let t = trace_with_peak(&[(2, -500), (3, -500 - code(6.0)), (5, h2)], -5000, (80, -500));
    let thd = build(&t, &f, RATE).thd_centi().expect("thd");
    assert!((thd as i32 - 100).abs() <= 1, "THD {thd} (0.01 %)");
}

/// DC columns take no part in the comparison: a tone in the first column after the DC lobe is a
/// peak when the DC level is higher, and the first row is the marker's peak.
#[test]
fn tone_in_the_first_column_after_the_dc_lobe_is_row_zero() {
    let f = fft();
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let p = build(&trace(&[(0, -100), (1, -600)], -4000), &f, RATE);
    assert_eq!(p.row(0, a, b).map(|r| r.milli_hz), Some(centre(1, a, b)), "{p:?}");
    // with the run's peak bin (column 1 = bins 28..=54) the row is that bin: table and marker agree
    let t = trace_with_peak(&[(0, -100), (1, -600)], -4000, (30, -600));
    let p = build(&t, &f, RATE);
    assert_eq!(p.row(0, a, b).map(|r| r.milli_hz), Some(fft::bin_milli_hz(30, RATE, f.points())));
}

/// Without a tone the skirt of DC in the first column after the DC lobe is the strongest bin
/// outside the lobe, which is the marker's rule (`Run::peak_dbfs` leaves the lobe bins out only):
/// it is row 0, as the marker stands on it.
#[test]
fn dc_skirt_in_the_first_column_is_row_zero_like_the_marker() {
    let f = fft();
    let (a, b) = fft::range_milli_hz(&f, RATE);
    let p = build(&trace(&[(0, -100), (1, -300), (2, -400)], -4000), &f, RATE);
    assert_eq!(p.row(0, a, b).map(|r| r.milli_hz), Some(centre(1, a, b)), "{p:?}");
}
