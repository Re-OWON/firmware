use super::*;
use crate::fft::{Fft, Mode};

const RATE: u64 = 1_638_400_000; // 1.6384 MS/s: bin spacing 100 Hz at N = 16384
const OFF: i16 = 3500;

fn fft() -> Fft {
    Fft { on: true, ..Fft::default() }
}

/// A trace with the dBFS codes `lines` (column, code) over a flat floor, offset OFF as the fw's run gives it.
fn trace(lines: &[(usize, i32)], floor: i32) -> Trace {
    let mut cols = [(floor + i32::from(OFF)) as i16; COLUMNS];
    for &(c, l) in lines {
        cols[c] = (l + i32::from(OFF)) as i16;
    }
    let mut t = Trace::new();
    t.update(&cols, Mode::Normal, 0);
    t.set_offset(OFF);
    t
}

/// Codes of a level `db` below 0 dBFS (1 code = 3.0103 / 64 dB).
fn code(db: f64) -> i32 {
    (db / 3.0103 * 64.0).round() as i32
}

#[test]
fn five_peaks_strongest_first_with_column_centre_frequency() {
    let f = fft();
    // columns of 8192 / 300 bins = 2730.67 Hz; strongest at column 100, then 60, 200, 20, 250, and a sixth (column 150)
    let t = trace(
        &[(100, -600), (60, -900), (200, -1200), (20, -1500), (250, -1800), (150, -2100)],
        -3000,
    );
    let p = build(&t, &f, RATE);
    let cols = [100u64, 60, 200, 20, 250];
    let (start, stop) = fft::range_milli_hz(&f, RATE);
    for (n, c) in cols.iter().enumerate() {
        let (mhz, _) = p.row(n, start, stop).expect("row");
        let centre = start + (2 * c + 1) * (stop - start) / 600;
        assert_eq!(mhz, centre, "row {n}");
    }
    assert_eq!(p.row(0, start, stop).unwrap().1, fft::code_db_tenths(-600));
    assert_eq!(p.row(4, start, stop).unwrap().1, fft::code_db_tenths(-1800));
    // levels fall row by row
    assert!(
        (0..4).all(|n| p.row(n, start, stop).unwrap().1 > p.row(n + 1, start, stop).unwrap().1)
    );
}

#[test]
fn exact_bin_of_the_run_peak_replaces_the_column_centre() {
    let f = fft();
    let mut t = trace(&[(100, -600)], -3000);
    // column 100 = bins 2731..=2757 (first_bin = ceil(c 8192 / 300)); the run's peak bin 2740 = 274.0 kHz
    let (a, b) = fft::range_milli_hz(&f, RATE);
    t.set_peak((2740, -600));
    assert_eq!(build(&t, &f, RATE).row(0, a, b).unwrap().0, 274_000_000);
    // a peak bin outside that column: the centre
    t.set_peak((5000, -600));
    assert_ne!(build(&t, &f, RATE).row(0, a, b).unwrap().0, 500_000_000);
}

#[test]
fn threshold_min_separation_and_dc_lobe() {
    let f = fft();
    // neighbour of the strongest 2 columns away (within MIN_SEP): not a second row; 70 dB down: below the window;
    // column 0 holds the DC lobe: excluded even though it is the largest
    let t = trace(&[(0, -100), (100, -600), (102, -700), (150, -600 - code(70.0))], -4000);
    let p = build(&t, &f, RATE);
    let (a, b) = fft::range_milli_hz(&f, RATE);
    assert_eq!(p.row(0, a, b).unwrap().1, fft::code_db_tenths(-600));
    assert!(p.row(1, a, b).is_none(), "{p:?}");
    // no run: empty
    assert_eq!(build(&Trace::new(), &f, RATE), PeakTable::default());
}

#[test]
fn thd_of_second_and_third_harmonic() {
    let f = fft();
    // fundamental column 20; 2nd at 40 (-40 dB = 1 %), 3rd at 60 (-60 dB = 0.1 %): THD = sqrt(1e-4 + 1e-6) = 1.005 %
    let (c1, h2, h3) = (-500, -500 - code(40.0), -500 - code(60.0));
    let mut t = trace(&[(20, c1), (40, h2), (60, h3)], -5000);
    // exact bin so the harmonics land at the multiples of f0 (bin 563 = column 20.6 -> column 20)
    t.set_peak((560, c1 as i16));
    let (start, stop) = fft::range_milli_hz(&f, RATE);
    let f0 = fft::bin_milli_hz(560, RATE, f.points());
    let col = |m: u64| ((m - start) * 300 / (stop - start)) as usize;
    assert!(col(2 * f0).abs_diff(40) <= 1);
    assert!(col(3 * f0).abs_diff(60) <= 1);
    let p = build(&t, &f, RATE);
    let thd = p.thd_centi().expect("thd");
    assert!((thd as i32 - 100).abs() <= 2, "THD {thd} (0.01 %)");
}

#[test]
fn thd_none_without_a_resolvable_or_visible_harmonic() {
    let f = fft();
    // 2nd harmonic in the neighbour column of the fundamental (fundamental at the highest columns: no harmonic in span)
    let t = trace(&[(290, -500)], -5000);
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
    assert_eq!(a.key(), build(&trace(&[(100, -600), (60, -900)], -3000), &f, RATE).key());
    assert_ne!(a.key(), build(&trace(&[(100, -600), (61, -900)], -3000), &f, RATE).key()); // one row's column
    assert_ne!(a.key(), build(&trace(&[(100, -600), (60, -910)], -3000), &f, RATE).key()); // one row's level
    assert_ne!(a.key(), PeakTable::default().key());
}
