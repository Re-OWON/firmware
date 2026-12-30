//! Records captured on the unit, replayed as host vectors (every take-run record + result kept as a
//! Rust host vector). Each `vectors/fft_*.txt` holds the RAW record of an FFT view run on the unit,
//! its view rows and, per row, the device's own CH2 spans + marker (`OWN`) and the FPGA composite
//! (`FPGA`, stored reference, not asserted). Test: the host MCU path (`rows::mcu_spectrum` cols +
//! `rows::spans_of` = the take run) == OWN exact per row for `EXPECT same`; `EXPECT diff` = a run
//! recorded with an older FFT core (other pass 1 exponents, radix-4 stages and Q31 products),
//! checked within a tolerance (marker equal, spans within OLD_CORE_MAX_STEP, at most OLD_CORE_FAR
//! columns more than one step off).
use scope_core::fft::{Fft, Window};
use scope_core::fft_mcu::COLUMNS;

use std::collections::HashMap;

#[path = "../../scope-core/examples/fft_ref/rows.rs"]
mod rows;

/// The recorded runs drew a Rect column 128 codes (6 dB) above the other windows; the view draws
/// one level at one row in every window (`fft::ZERO_DBFS_CODE`).
const RECT_OLD_OFFSET: i16 = 128;
/// The recorded runs clamped a flat-top column at -77.0 dBFS, 155 codes above the floor of -84.3
/// dBFS.
const FLATTOP_OLD_FLOOR: i16 = 155;

#[recorded::recorded("fpgamap/tests/vectors/fft_*.txt")]
#[test]
fn fft_unit_vectors() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("fft_"))
        .collect();
    files.sort();
    assert!(files.len() >= 4, "fft vectors: {}", files.len());
    let mut n_same = 0;
    for path in files {
        n_same += usize::from(check_fft_vector(
            &format!("{path:?}"),
            &std::fs::read_to_string(&path).unwrap(),
        ));
    }
    // at least one record of the current core must match exactly (only the last fftview vector so
    // far, 8K). A 16K device vector = `fft_*.txt` with 16384 CODES and `OWNC` rows (a unit script,
    // mode fftview16, then its fftref mode with --vec FILE); none recorded yet (TODO: add one when
    // such a vector is recorded).
    assert!(n_same >= 1, "no EXPECT same fft vector");
}

/// One `fft_*.txt` vector: every row's host result == the unit's (EXPECT same) or close (EXPECT
/// diff). Returns EXPECT same.
fn check_fft_vector(path: &str, text: &str) -> bool {
    let (mut expect, mut codes, mut rows, mut own) = (None, Vec::new(), Vec::new(), HashMap::new());
    let mut own_cols = HashMap::new();
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        match t.first() {
            Some(&"EXPECT") => expect = Some(t[1] == "same"),
            Some(&"CODES") => codes = rows::parse_codes(t[1]),
            Some(&"ROW") => rows.push((t[1].to_string(), rows::parse_row(&t))),
            Some(&"OWN") => {
                own.insert(t[1].to_string(), (t[2].to_string(), t[3].to_string()));
            }
            // 16K rows (no FFT view at 16K): the unit's peak bin, peak code and 300 columns of the
            // row's window (SHADOWF? summary + pages)
            Some(&"OWNC") => {
                own_cols.insert(
                    t[1].to_string(),
                    (t[2].to_string(), t[3].to_string(), t[4].to_string()),
                );
            }
            _ => {}
        }
    }
    let same = expect.expect("EXPECT line");
    assert!(
        !rows.is_empty() && rows.len() == own.len() + own_cols.len(),
        "{path}: rows {} own {} {}",
        rows.len(),
        own.len(),
        own_cols.len()
    );
    let mut diff_rows = Vec::new();
    for (name, (win, f)) in &rows {
        if let Some((peak_bin, peak_code, cols)) = own_cols.get(name) {
            // size = the record length (16384 codes = 16K); exact, no old-core tolerance
            let s = rows::mcu_spectrum(&codes, *win, f);
            let host_cols = s.cols.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",");
            if (&host_cols, s.peak_bin.to_string(), s.peak_code.to_string())
                != (cols, peak_bin.clone(), peak_code.clone())
            {
                diff_rows.push(name.clone());
            }
            continue;
        }
        let mut cols = rows::mcu_spectrum(&codes, *win, f).cols;
        match win {
            Window::Rect => cols.iter_mut().for_each(|c| *c = (*c + RECT_OLD_OFFSET).min(4095)),
            Window::FlatTop => cols.iter_mut().for_each(|c| *c = (*c).max(FLATTOP_OLD_FLOOR)),
            Window::Hann => {}
        }
        let (own_spans, own_mark) = &own[name];
        // a recorded marker on the mean of the record is no peak of the core: the row has none
        let on_mean = own_mark.parse().is_ok_and(|c: usize| c < mean_spans(f));
        let host = rows::spans_of(&cols, &Fft { marker: f.marker && !on_mean, ..*f });
        let (host_judged, own_judged) = (off_the_mean(&host.0, f), off_the_mean(own_spans, f));
        let own_mark = if on_mean { &host.1 } else { own_mark };
        let (h, o) = ((&*host_judged, &*host.1), (&*own_judged, &**own_mark));
        // flat top: the recorded level offset is fractional, the core's is whole: one step of
        // rounding
        let equal =
            if matches!(win, Window::FlatTop) { spans_close(h, o, 0, 1).is_ok() } else { h == o };
        if !equal {
            diff_rows.push(name.clone());
        }
        if !same {
            // an older core stays close (measured: 6 old-core files x 10 rows: max step 2, far
            // columns <= 2 with the marker tick removed; one marker move where the old core had two
            // peaks one step apart and the first won the tie): see `spans_close`.
            if let Err(e) = spans_close(h, o, OLD_CORE_FAR, OLD_CORE_MAX_STEP) {
                panic!("{path} {name}: old core too far: {e}");
            }
        }
    }
    if same {
        assert!(diff_rows.is_empty(), "{path}: host != unit own in rows {diff_rows:?}");
    }
    same
}

/// The 16K vector path: a record of 16384 codes whose `OWNC` rows hold the host's own columns +
/// peak passes (EXPECT same); one changed column fails the vector (damage).
#[test]
fn fft_unit_vector_16k_rows() {
    let codes: Vec<i8> = (0..16384)
        .map(|i| {
            (60.0 * (2.0 * std::f64::consts::PI * 700.5 * f64::from(i) / 16384.0).sin()).round()
                as i8
        })
        .collect();
    assert_eq!(rows::size_of(&codes), scope_core::take::FftSize::K16);
    let hex: String = codes.iter().map(|&c| format!("{:02x}", c as u8)).collect();
    let mut text = format!("EXPECT same\nCODES {hex}\n");
    let mut owns = String::new();
    for (name, win) in [("V16_HANN", "Hann"), ("V16_FLAT", "FlatTop")] {
        let row = format!("ROW {name} {win} 0 0 0 0 0 0 3853 0");
        let (w, f) = rows::parse_row(&row.split_whitespace().collect::<Vec<_>>());
        let s = rows::mcu_spectrum(&codes, w, &f);
        let cols = s.cols.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",");
        text += &(row + "\n");
        owns += &format!("OWNC {name} {} {} {cols}\n", s.peak_bin, s.peak_code);
    }
    assert!(check_fft_vector("synthetic 16K", &(text.clone() + &owns)));
    // damage: the first column of the first row one code off
    let first_cols = owns.lines().next().unwrap().split_whitespace().nth(4).unwrap().to_string();
    let (c0, rest) = first_cols.split_once(',').unwrap();
    let bad = owns.replacen(&first_cols, &format!("{},{rest}", c0.parse::<i16>().unwrap() + 1), 1);
    let r = std::panic::catch_unwind(|| check_fft_vector("synthetic 16K damaged", &(text + &bad)));
    assert!(r.is_err(), "a changed column must fail the vector");
}

/// How many spans of the view `f` draw the lines 0 to 4: the recorded ones hold the mean of the
/// record there, the core takes it off.
fn mean_spans(f: &Fft) -> usize {
    let view = scope_core::fft::columns(f);
    let columns = (0..COLUMNS).filter(|&c| view.bins(c).start <= 4).count();
    // a span goes from the column before to its own: one more
    if columns == 0 { 0 } else { columns + 1 }
}

/// `spans` ("top/bottom,..") with 0/0 for the `mean_spans`, which have no judge.
fn off_the_mean(spans: &str, f: &Fft) -> String {
    let judged = |(c, span)| if c < mean_spans(f) { "0/0" } else { span };
    spans.split(',').enumerate().map(judged).collect::<Vec<_>>().join(",")
}

/// Tolerance of an older-core vector (EXPECT diff), in span steps / columns.
const OLD_CORE_MAX_STEP: i32 = 2;
const OLD_CORE_FAR: usize = 2;

/// Host (current core) vs unit (older core) spans + marker of one row: with differing markers each
/// tick removed (top - MARK_ROWS), no column more than `step_max` steps off and at most `far_max`
/// columns more than one step off; the markers equal, or a near-tie: on both sides the two marker
/// columns' tops within one step (first-wins tie break flips on a one-step difference,
/// fft_view::marker).
fn spans_close(
    host: (&str, &str),
    own: (&str, &str),
    far_max: usize,
    step_max: i32,
) -> Result<(), String> {
    let parse = |(spans, mark): (&str, &str)| -> (Vec<(i32, i32)>, Option<usize>) {
        let v = spans
            .split(',')
            .map(|c| {
                let (t, b) = c.split_once('/').unwrap();
                (t.parse().unwrap(), b.parse().unwrap())
            })
            .collect();
        (v, mark.parse::<usize>().ok())
    };
    let ((mut h, mh), (mut o, mo)) = (parse(host), parse(own));
    if mh != mo {
        // ticks only removed when the markers differ (equal markers: same tick on both sides, also
        // at the clamp 99)
        for (s, m) in [(&mut h, mh), (&mut o, mo)] {
            if let Some(c) = m {
                if s[c].0 >= 99 {
                    return Err(format!("marker {mh:?} vs {mo:?}, tick clamped at 99"));
                }
                s[c].0 -= scope_core::fft_view::MARK_ROWS;
            }
        }
    }
    assert_eq!(h.len(), o.len(), "span counts");
    let (far, max_step) = h
        .iter()
        .zip(&o)
        .map(|(x, y)| (x.0 - y.0).abs().max((x.1 - y.1).abs()))
        .fold((0, 0), |(n, m), d| (n + usize::from(d > 1), m.max(d)));
    let marker_ok = match (mh, mo) {
        (Some(a), Some(b)) => a == b || [&h, &o].iter().all(|s| (s[a].0 - s[b].0).abs() <= 1),
        (a, b) => a == b,
    };
    if far <= far_max && max_step <= step_max && marker_ok {
        Ok(())
    } else {
        Err(format!("marker {mh:?} vs {mo:?} (tie {marker_ok}), far {far}, max step {max_step}"))
    }
}

/// Hex codes (2 digits each) -> FIFO pops as the fw reads them (code = low byte,
/// meas_stream::code).
fn pops_of(hex: &str) -> Vec<u16> {
    hex.as_bytes()
        .chunks(2)
        .map(|c| u16::from(u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()))
        .collect()
}

/// The fw's own measure of a record (take_run.rs Purpose::Measure: Levels pass, then Timing on
/// Thresholds::of) in the SHADOWM? own-field format (fw console_cmd/take_run.rs, without
/// `fpga ..`).
fn own_measure(pops: &[u16]) -> String {
    use scope_core::meas_stream::{LevelHistogram, Thresholds, Timing};
    let mut lv = LevelHistogram::default();
    pops.chunks(64).for_each(|c| lv.add(c));
    let levels = lv.finish();
    let timing = levels.as_ref().and_then(Thresholds::of).map(|l2| {
        let mut t = Timing::new(l2);
        pops.chunks(64).for_each(|c| t.add(&c.iter().map(|&p| p as u8).collect::<Vec<_>>()));
        t.finish()
    });
    let mut out = match &levels {
        Some(l) => format!(
            "n {} min {} max {} top {} base {} sum {} sq {}",
            l.n, l.min, l.max, l.top, l.base, l.sum, l.sq
        ),
        None => "levels -".to_string(),
    };
    match timing {
        Some(t) => {
            out += &format!(" edges {} {} {}", t.rising, t.first_rise, t.last_rise);
            for (name, v) in [("high", t.high), ("low", t.low), ("rt", t.rise), ("ft", t.fall)] {
                out += &format!(" {} {} {}", name, v.sum, v.count);
            }
        }
        None => out += " timing -",
    }
    out
}

/// The fw's own display spans of one lane (take_run.rs Purpose::Display: ColumnSpans over the
/// display pops).
fn own_spans(pops: &[u16], lane: usize, mode: scope_core::window::Mode) -> String {
    use scope_core::spans::{ColumnSpans, EMPTY, SPAN_COLS, Style};
    use scope_core::window::{COLS, Render};
    let mut out = [EMPTY; SPAN_COLS];
    let r = Render::default();
    let mut cs = ColumnSpans::new(&mut out, r.y[lane], Style::of(mode), pops.len() as u16, (0, 0));
    pops.iter().for_each(|&p| cs.push(p as u8 as i8));
    // SHADOWS? prints the COLS plot columns (SPAN_COLS = buffer width)
    spans_text(&out[..COLS as usize])
}

/// The spans of an `OWNS` line. The device drew the ZIP columns of these records from their own
/// points alone; `ColumnSpans` joins them (`zip_joined`).
fn recorded_spans(line: &str, mode: scope_core::window::Mode) -> String {
    use scope_core::spans::{Span, zip_joined};
    if !matches!(mode, scope_core::window::Mode::Zip(_)) {
        return line.to_string();
    }
    let own: Vec<Span> = line
        .split(',')
        .map(|c| {
            let (top, bottom) = c.split_once('/').unwrap();
            Span { top: top.parse().unwrap(), bottom: bottom.parse().unwrap() }
        })
        .collect();
    spans_text(&zip_joined(&own.try_into().unwrap()))
}

fn spans_text(spans: &[scope_core::spans::Span]) -> String {
    spans.iter().map(|s| format!("{}/{}", s.top, s.bottom)).collect::<Vec<_>>().join(",")
}

/// One gen vector (`vectors/gen_*.txt` text) judged: per take (a `ROW` line to the next), host
/// measure of R == OWNM (sums of the rise and fall times included) and host spans of D == OWNS
/// (`recorded_spans`), exact.
/// -> (takes judged, the differences).
fn judge_gen_vector(text: &str) -> (usize, Vec<String>) {
    use scope_core::window::Mode;
    let mut takes: Vec<Vec<&str>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("ROW ") {
            takes.push(Vec::new());
        }
        if let Some(take) = takes.last_mut() {
            take.push(line);
        }
    }
    let (mut n, mut diffs) = (0, Vec::new());
    for take in takes {
        let (mut row, mut r, mut d, mut ownm) =
            (Vec::<String>::new(), Vec::new(), Vec::new(), String::new());
        let judged_before = n;
        for line in take {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "ROW" => row = rest.split_whitespace().map(str::to_string).collect(),
                "R" => r = pops_of(rest),
                "D" => d = pops_of(rest),
                "OWNM" => ownm = rest.to_string(),
                "OWNS" => {
                    let k: u16 = row[3].parse().unwrap();
                    let mode = match row[2].as_str() {
                        "pass" => Mode::Pass,
                        "zip" => Mode::Zip(k),
                        "interp" => Mode::Interp(k),
                        other => panic!("{}: unknown mode {other:?}", row[0]),
                    };
                    let lane = row[1].parse::<usize>().unwrap() - 1;
                    let host = own_measure(&r);
                    if host != ownm {
                        diffs.push(format!("{} lane {} measure", row[0], lane + 1));
                    }
                    if own_spans(&d, lane, mode) != recorded_spans(rest, mode) {
                        diffs.push(format!("{} lane {} spans", row[0], lane + 1));
                    }
                    n += 1;
                }
                _ => {}
            }
        }
        if n == judged_before {
            diffs.push(format!("{} has no OWNS line: not judged", row[0]));
        }
    }
    (n, diffs)
}

/// `vectors/gen_*.txt` (a generator-loop run on the device with record dumps on; conservation
/// checked when written): `judge_gen_vector` on each file.
#[recorded::recorded("fpgamap/tests/vectors/gen_*.txt")]
#[test]
fn gen_unit_vectors() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("gen_"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no gen vectors");
    for path in files {
        let (n, diffs) = judge_gen_vector(&std::fs::read_to_string(&path).unwrap());
        assert!(n > 0 && diffs.is_empty(), "{path:?}: {n} takes, host != unit own: {diffs:?}");
    }
}

/// A small hand-made vector (a 25 high / 25 low square wave with 2-code edges, 200 codes): a take
/// is compared in full, the sums of the rise and fall times included. The OWNM / OWNS of the take
/// come from the host functions; the test is about the rule that reads them, so its damage (a wrong
/// rise time sum, a wrong span) is what must be found.
#[test]
fn gen_vector_compared_in_full() {
    use scope_core::window::Mode;
    let codes: Vec<u16> = (0..200)
        .map(|i| match i % 50 {
            0 | 1 | 25 | 26 => 0x70,
            2..=24 => 0xD0,
            _ => 0x30,
        })
        .collect();
    let hex: String = codes.iter().map(|c| format!("{c:02x}")).collect();
    let ownm = own_measure(&codes);
    assert!(ownm.contains(" rt "), "the hand-made record has no timing: {ownm}");
    let rt_sum = ownm.split(' ').skip_while(|w| *w != "rt").nth(1).unwrap().to_string();
    let damaged = ownm.replacen(&format!(" rt {rt_sum} "), " rt 99999 ", 1);
    assert_ne!(damaged, ownm, "the rise time sum {rt_sum} was not replaced");
    let owns = own_spans(&codes, 0, Mode::Pass);
    let vector = |own: &str| {
        format!("# hand-made\nROW SQ 1 pass 1 0 200\nR {hex}\nD {hex}\nOWNM {own}\nOWNS {owns}\n")
    };
    assert_eq!(judge_gen_vector(&vector(&ownm)), (1, vec![]), "clean take");
    assert_eq!(
        judge_gen_vector(&vector(&damaged)),
        (1, vec!["SQ lane 1 measure".to_string()]),
        "rise time sum damage"
    );
    let other_span = vector(&ownm).replace(&owns, &format!("{owns},0/0"));
    assert_eq!(
        judge_gen_vector(&other_span),
        (1, vec!["SQ lane 1 spans".to_string()]),
        "span damage"
    );
    let no_owns = vector(&ownm).replace(&format!("OWNS {owns}\n"), "");
    assert_eq!(
        judge_gen_vector(&no_owns),
        (0, vec!["SQ has no OWNS line: not judged".to_string()]),
        "a take that lost its OWNS line"
    );
}

/// Live measure: the measurements the scope shows (scope_core::measure::Update::of + value, the fw
/// main.rs path) from the device records of the generator loop (`gen_*.txt` R = the measure input
/// of each held record, 4K, both lanes), judged against the generator truth with the rules of the
/// generator loop script (F / D): period within 1 sample of fs / f (>= 3 rising edges and fs / f >=
/// 4 samples), frequency within the same step, duty (the generator runs 50 % on every shape) within
/// 10 permille (fs / f >= 50 samples and both widths seen). fs = AcqDerived::rate_milli_sps of the
/// row's timebase with both channels on (the same setup). Rows OFF / SMALL are not F / D rows there
/// either.
#[recorded::recorded("fpgamap/tests/vectors/gen_*.txt")]
#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn gen_measure_vs_truth() {
    use scope_core::meas_stream::{LevelHistogram, Thresholds, Timing};
    use scope_core::measure::{self, Kind, StatsRaw, Update, Value};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("gen_"))
        .collect();
    files.sort();
    let (mut judged_f, mut judged_d, mut fails) = (0, 0, Vec::new());
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let mut row = Vec::<String>::new();
        for line in text.lines() {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            if key == "ROW" {
                row = rest.split_whitespace().map(str::to_string).collect();
                continue;
            }
            if key != "R" {
                continue;
            }
            let parts: Vec<&str> = row[0].split('_').collect();
            let (shape, f_hz, tb) = (parts[0], parts[1].parse::<u64>().unwrap(), parts[2]);
            // the generator loop judge takes F / D on the full-amplitude rows only (GND row OFF, <
            // 8 codes row SMALL: spans + levels)
            if f_hz == 0 || shape == "OFF" || shape == "SMALL" {
                continue;
            }
            let label = if tb == "2us" { "2.0us" } else { tb };
            let mut setup = scope_core::setup::Setup::default();
            setup.tb =
                scope_core::timebase::Tb::ALL.into_iter().find(|t| t.label() == label).unwrap();
            let rate = setup.acq().derive().rate_milli_sps();
            let pops = pops_of(rest);
            let mut lv = LevelHistogram::default();
            pops.chunks(64).for_each(|c| lv.add(c));
            let levels = lv.finish();
            let timing = levels.as_ref().and_then(Thresholds::of).map(|l2| {
                let mut t = Timing::new(l2);
                pops.chunks(64)
                    .for_each(|c| t.add(&c.iter().map(|&p| p as u8).collect::<Vec<_>>()));
                t.finish()
            });
            let u =
                Update::of(levels, timing, None, StatsRaw::default()).expect("levels of a record");
            let samples_per_period = rate as f64 / 1000.0 / f_hz as f64;
            let step_ps = 1e15 / rate as f64;
            let name = format!("{} L{}", row[0], row[1]);
            let rising = u.timing.map_or(0, |t| t.rising);
            if rising >= 3 && samples_per_period >= 4.0 {
                judged_f += 1;
                let true_ps = 1e12 / f_hz as f64;
                match measure::value(&u, &setup, scope_core::channel::ChannelId::Ch1, Kind::Period)
                {
                    Some(Value::Ps(p)) if (p as f64 - true_ps).abs() <= step_ps => {}
                    v => fails.push(format!("{name} T {v:?} truth {true_ps} ps step {step_ps}")),
                }
                // f within the frequency change of a 1-step period error
                let tol_mhz = 1000.0 * (f_hz as f64 - 1e12 / (true_ps + step_ps));
                match measure::value(&u, &setup, scope_core::channel::ChannelId::Ch1, Kind::Freq) {
                    Some(Value::MilliHz(m))
                        if (m as f64 - 1000.0 * f_hz as f64).abs() <= tol_mhz => {}
                    v => fails.push(format!("{name} f {v:?} truth {f_hz} Hz")),
                }
            }
            let widths = u.timing.is_some_and(|t| t.high.count > 0 && t.low.count > 0);
            if samples_per_period >= 50.0 && widths {
                judged_d += 1;
                match u.duty_permille() {
                    Some(d) if d.abs_diff(500) <= 10 => {}
                    d => fails.push(format!("{name} duty {d:?}")),
                }
            }
        }
    }
    assert!(
        judged_f >= 20 && judged_d >= 10,
        "too few judged rows: f/T {judged_f} duty {judged_d}"
    );
    assert!(fails.is_empty(), "{} fails: {fails:#?}", fails.len());
}

// -------------------------------------------------------------------------------------------------
// Front-end unit vectors: `vectors/fe_*.txt` written by a unit script. One block per take and on
// channel: `ROW <row> <take> ch<n> group <a..e>`, SETUP / SET (settings read back), GEN, SHADOWM (n
// min max sum sq), R (first 1024 raw codes of the channel, signed bytes), FE (the words of the last
// front_end() write, console `FE?`); the header carries the self-calibration correction
// (`# SCALn LO|HI` = 16 DAC codes). Test: (1) every block's FE words ==
// `front_end(selfcal::corrected(master, header correction), the block's settings)` (the master =
// the calibration master file of mcu/testdata, not published); (2) every row's bound re-judged from
// the stored raw numbers (the same bounds as the unit script's row judge).
use scope_core::fe::{
    Cal, Channel, Coupling, MASTER_LEN, POS_SPAN, PX_PER_DIV, RANGE_MIN, VDIV_UV, front_end,
};
use scope_core::selfcal::{Correction, ZERO, corrected};

/// One block of a take: the settings and raw numbers of one on channel.
struct FeBlock {
    row: String,
    take: String,
    ch: usize,
    group: char,
    chans: [Channel; 2],
    gen_mvpp: f64,
    n: f64,
    min: i64,
    max: i64,
    sum: f64,
    sq: f64,
    codes: Vec<i64>,
    fe: String,
}

fn tok_after<'a>(t: &[&'a str], key: &str) -> &'a str {
    let i = t.iter().position(|w| *w == key).unwrap_or_else(|| panic!("no {key} in {t:?}"));
    t[i + 1]
}

/// `SETUP .. ch1 on r9 p0 ch2 off r9 p0` + `SET ch1 .. COUPling=AC .. | ch2 ..` -> the two
/// Channels.
fn channels(setup: &str, set: &str) -> [Channel; 2] {
    let t: Vec<&str> = setup.split_whitespace().collect();
    core::array::from_fn(|c| {
        let name = format!("ch{}", c + 1);
        let i = t.iter().position(|w| *w == name).unwrap();
        let cpl = set
            .split('|')
            .nth(c)
            .unwrap()
            .split_whitespace()
            .find_map(|w| w.strip_prefix("COUPling="))
            .unwrap();
        Channel {
            on: t[i + 1] == "on",
            coupling: match cpl {
                "DC" => Coupling::Dc,
                "AC" => Coupling::Ac,
                "GND" => Coupling::Gnd,
                _ => panic!("coupling {cpl}"),
            },
            range: t[i + 2][1..].parse().unwrap(),
            pos: t[i + 3][1..].parse().unwrap(),
            invert: false,
        }
    })
}

/// The `FE` line of a block (the "FE " record tag + the console reply "FE cpl=.." == the words of
/// `front_end` (the console formats: lib.rs FE? line).
fn fe_line(fe: &scope_core::fe::Fe) -> String {
    let p = |a: [u8; 2]| format!("{},{}", a[0], a[1]);
    let q = |a: [u16; 2]| format!("{},{}", a[0], a[1]);
    format!(
        "FE FE cpl={} atten={} gcode={} ofs={} gain={} adc_ofs={} clamp_hi={} clamp_lo={} gnd={}",
        p(fe.coupling_code),
        p(fe.atten),
        p(fe.gain_code),
        q(fe.offset),
        q(fe.gain),
        q(fe.adc_ofs),
        q(fe.clamp_hi),
        q(fe.clamp_lo),
        q(fe.gnd_pos)
    )
}

fn parse_fe_vector(text: &str) -> (Correction, Vec<FeBlock>) {
    let mut corr = ZERO;
    let mut blocks = Vec::new();
    let mut cur: Option<FeBlock> = None;
    let (mut setup, mut set) = (String::new(), String::new());
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        match t.first().copied() {
            Some("#") if t.get(1).is_some_and(|w| w.starts_with("SCAL")) => {
                let w = t[1].as_bytes();
                let end = match &t[1][5..] {
                    "LO" => 0,
                    "HI" => 1,
                    other => panic!("{line}: {other:?} is neither LO nor HI"),
                };
                let ch = (w[4] - b'1') as usize;
                assert_eq!(t.len(), 18, "{line}");
                // 16 words in the file, one per range number; the table starts at RANGE_MIN
                for (r, ends) in
                    corr[scope_core::channel::ChannelId::BOTH[ch]].iter_mut().enumerate()
                {
                    ends[end] = t[2 + RANGE_MIN as usize + r].parse().unwrap();
                }
            }
            Some("ROW") => {
                if let Some(b) = cur.take() {
                    blocks.push(b);
                }
                setup.clear();
                set.clear();
                cur = Some(FeBlock {
                    row: t[1].into(),
                    take: t[2].into(),
                    ch: t[3][2..].parse().unwrap(),
                    group: t[5].chars().next().unwrap(),
                    chans: [Channel {
                        on: false,
                        coupling: Coupling::Ac,
                        range: 4,
                        pos: 0,
                        invert: false,
                    }; 2],
                    gen_mvpp: 0.0,
                    n: 0.0,
                    min: 0,
                    max: 0,
                    sum: 0.0,
                    sq: 0.0,
                    codes: Vec::new(),
                    fe: String::new(),
                });
            }
            Some("SETUP") => setup = line.into(),
            Some("SET") => {
                set = line.into();
                cur.as_mut().unwrap().chans = channels(&setup, &set);
            }
            Some("GEN") => cur.as_mut().unwrap().gen_mvpp = t[4].parse().unwrap(),
            Some("SHADOWM") => {
                let b = cur.as_mut().unwrap();
                let kv = |k: &str| -> f64 { tok_after(&t, k).parse().unwrap() };
                (b.n, b.min, b.max, b.sum, b.sq) =
                    (kv("n"), kv("min") as i64, kv("max") as i64, kv("sum"), kv("sq"));
            }
            Some("R") => {
                cur.as_mut().unwrap().codes = t[1]
                    .as_bytes()
                    .chunks(2)
                    .map(|h| {
                        i64::from(
                            u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap() as i8
                        )
                    })
                    .collect();
            }
            Some("FE") => cur.as_mut().unwrap().fe = line.into(),
            _ => {}
        }
    }
    blocks.extend(cur);
    (corr, blocks)
}

/// The numbers one block's checks use (the unit script's take parser).
struct Nums {
    mean: f64,
    sine_pp: f64,
    mean_even: f64,
    mean_odd: f64,
    at_max: f64,
}

fn nums(b: &FeBlock) -> Nums {
    let avg = |v: Vec<i64>| v.iter().sum::<i64>() as f64 / v.len() as f64;
    let mean = b.sum / b.n;
    let var = (b.sq / b.n - mean * mean).max(0.0);
    Nums {
        mean,
        // 2 sqrt 2 sigma of the record = the pp of a sine
        sine_pp: 2.0 * (2.0 * var).sqrt(),
        mean_even: avg(b.codes.iter().step_by(2).copied().collect()),
        mean_odd: avg(b.codes.iter().skip(1).step_by(2).copied().collect()),
        at_max: b.codes.iter().filter(|c| **c == b.max).count() as f64 / b.codes.len() as f64,
    }
}

/// Re-judge one row (all its blocks) from the stored raw numbers; Err = the failed bound. Same
/// bounds as the unit script's row judge.
fn judge_row(blocks: &[&FeBlock]) -> Result<(), String> {
    let g = blocks[0].group;
    let row = &blocks[0].row;
    let code_v = |b: &FeBlock, c: usize| {
        f64::from(VDIV_UV[b.chans[c].range as usize]) / 1e6 / f64::from(PX_PER_DIV)
    };
    let ensure = |ok: bool, what: String| if ok { Ok(()) } else { Err(format!("{row}: {what}")) };
    match g {
        'a' => {
            for b in blocks {
                let (n, pos) = (nums(b), f64::from(b.chans[b.ch - 1].pos));
                ensure(
                    (n.mean - pos).abs() <= 3.0,
                    format!("ch{} mean {:.2} vs pos {pos} (<= 3)", b.ch, n.mean),
                )?;
                if b.chans.iter().filter(|c| c.on).count() == 1 {
                    let d = (n.mean_even - n.mean_odd).abs();
                    ensure(d <= 0.5, format!("ch{} even/odd {d:.2} (<= 0.5)", b.ch))?;
                }
            }
        }
        'b' => {
            // two takes (r, r + 1), the same gen Vpp, per channel
            let vp = blocks[0].gen_mvpp / 1000.0;
            let mut volts: HashMap<(String, usize), f64> = HashMap::new();
            for b in blocks {
                let cv = code_v(b, b.ch - 1);
                let v = nums(b).sine_pp * cv;
                ensure(
                    (v - vp).abs() <= 0.06 * vp + 2.0 * cv,
                    format!("{} ch{} {v:.4} V vs {vp:.4} V (6 % + 2 codes)", b.take, b.ch),
                )?;
                volts.insert((b.take.clone(), b.ch), v);
            }
            let takes: Vec<String> = blocks
                .iter()
                .map(|b| b.take.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            assert_eq!(takes.len(), 2, "{row}: takes {takes:?}");
            for ch in 1..=2 {
                let hi = blocks.iter().find(|b| b.take == takes[1] && b.ch == ch).unwrap();
                let (v0, v1) = (volts[&(takes[0].clone(), ch)], volts[&(takes[1].clone(), ch)]);
                let tol = 0.04 * v0.max(v1) + 2.0 * code_v(hi, ch - 1);
                ensure(
                    (v0 - v1).abs() <= tol,
                    format!("ch{ch} pair {v0:.4} V vs {v1:.4} V (tol {tol:.4})"),
                )?;
            }
        }
        'c' => {
            let by = |name: &str| {
                blocks
                    .iter()
                    .find(|b| b.take == name)
                    .unwrap_or_else(|| panic!("{row}: no take {name}"))
            };
            let (dc, ac, gnd) = (by("dc"), by("ac"), by("gnd"));
            let d = nums(dc).mean - nums(ac).mean;
            ensure((d - 25.0).abs() <= 3.0, format!("DC - AC = {d:.2} (25 +- 3)"))?;
            let pos = i64::from(gnd.chans[gnd.ch - 1].pos);
            ensure(
                gnd.min == pos && gnd.max == pos,
                format!("GND min {} max {} pos {pos}", gnd.min, gnd.max),
            )?;
        }
        'd' => {
            for b in blocks {
                // the overdriven front end clips at fixed ADC codes about 0 at every position (the
                // unit script's row judge)
                ensure(
                    (b.max + b.min).abs() <= 2,
                    format!("ch{} clip max {} min {} (|max + min| <= 2)", b.ch, b.max, b.min),
                )?;
                ensure(
                    nums(b).at_max >= 0.2,
                    format!(
                        "ch{} {:.1} % of the codes at max (>= 20)",
                        b.ch,
                        100.0 * nums(b).at_max
                    ),
                )?;
            }
        }
        'e' => {
            for b in blocks {
                let err = nums(b).mean - f64::from(b.chans[0].pos);
                ensure(err.abs() <= 3.0, format!("zero error {err:.2} (<= 3)"))?;
            }
        }
        _ => panic!("{row}: group {g}"),
    }
    Ok(())
}

/// The mutation check of (`FE_MUTATE=<row>` alters that row's stored `FE?` offset word) runs
/// through this: the test must fail.
fn check_fe_vector(path: &str, text: &str, master: &Cal) -> (usize, usize) {
    let (corr, blocks) = parse_fe_vector(text);
    // The header records the LO / HI ends only (bw_on stays zero): the 20 MHz limit state does not
    // change the cal.
    let cal = corrected(master, &corr, [false; 2]);
    let mutate = std::env::var("FE_MUTATE").ok();
    for b in &blocks {
        let mut fe = front_end(&cal, &b.chans);
        let want = fe_line(&fe);
        // The unit that recorded these words cut the offset DAC word off (toward zero); the model
        // rounds to the nearest code. The two differ at the half-way cases only: a recorded word is
        // accepted as the model's with the cut-off rule too, and the record is not rewritten.
        for c in 0..2 {
            let r = b.chans[c].range.clamp(scope_core::fe::RANGE_MIN, scope_core::fe::RANGE_MAX)
                as usize;
            let screen = b.chans[c].pos.clamp(-POS_SPAN, POS_SPAN);
            let pos = if b.chans[c].invert { -screen } else { screen };
            let cut = (pos + POS_SPAN)
                * cal.dac_span(scope_core::channel::ChannelId::BOTH[c], r) as i32
                / (2 * POS_SPAN)
                + i32::from(cal.dac_lo[c][r]);
            fe.offset[c] = cut as i16 as u16;
        }
        let want_cut_off = fe_line(&fe);
        let mut have = b.fe.clone();
        if mutate.as_deref() == Some(b.row.as_str()) {
            have = have.replacen("ofs=", "ofs=1", 1);
        }
        let have = if have == want_cut_off { want.clone() } else { have };
        assert_eq!(
            have, want,
            "{path}: row {} take {} ch{}: FE? words != front_end(corrected master, settings)",
            b.row, b.take, b.ch
        );
        assert!(b.chans.iter().all(|c| c.pos.abs() <= POS_SPAN), "{path}: {}", b.row);
    }
    let mut rows: Vec<&str> = Vec::new();
    for b in &blocks {
        if !rows.contains(&b.row.as_str()) {
            rows.push(&b.row);
        }
    }
    for row in &rows {
        let rb: Vec<&FeBlock> = blocks.iter().filter(|b| b.row == *row).collect();
        if let Err(e) = judge_row(&rb) {
            panic!("{path}: {e}");
        }
    }
    (rows.len(), blocks.len())
}

#[recorded::recorded("fpgamap/tests/vectors/fe_*.txt", "../../work/testdata/calib_master.bin")]
#[test]
fn fe_unit_vectors() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("fe_"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no fe_*.txt front-end vector");
    // calib_master.bin = dump of the calibration page (status record, master record at +0x800)
    let flash = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../work/testdata/calib_master.bin"
    ))
    .unwrap();
    let master = Cal::parse_master(&flash[0x800..0x800 + MASTER_LEN]).unwrap();
    let (mut rows, mut blocks) = (0, 0);
    for path in files {
        let (r, b) = check_fe_vector(
            &format!("{path:?}"),
            &std::fs::read_to_string(&path).unwrap(),
            &master,
        );
        rows += r;
        blocks += b;
    }
    assert!(rows >= 100, "fe vectors: {rows} rows (>= 100 wanted)");
    println!("fe_unit_vectors: {rows} rows, {blocks} blocks");
}
