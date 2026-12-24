//! Host tests of the app data log (logger::Logger): row text, empty field, "Log full", the stop before a power-off.
extern crate std;
use super::{file, ram};
use crate::FileResult;
use crate::logger::{FLUSH_MS, LogSource, Logger, dmm_row, header, scope_row};
use dmm::{Func, Input, Reading, Unit, Variant};
use fpgamap::measure::Source;
use fpgamap::measure::Value;
use fpgamap::user::Probe;
use std::{string::String, vec::Vec};

const TYPES_FREQ_VPP: u16 = 1 | 1 << 5; // Freq, Pk-pk

/// Peak-to-peak header name of the active look (the spelling follows the look: workspace feature unification).
const PKPK: &str = fpgamap::measure::TYPE_NAMES[5];

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

fn reading(count: u16, exp: u8, unit: Unit, func: Func, range: u8, auto: bool) -> Reading {
    Reading {
        code: 0,
        range,
        func: Some(func),
        input: Some(Input::V),
        unit,
        count,
        exp,
        negative: false,
        auto,
        rel: false,
    }
}

#[test]
fn header_names_the_interval_and_the_shown_types_with_units() {
    assert_eq!(
        header(LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, probe: Probe::X1 }, 1)
            .as_str(),
        std::format!("Elapsed s (interval 10 s),Freq (Hz),{PKPK} (V)\r\n")
    );
    assert_eq!(
        header(LogSource::Scope { mask: 1 << 1 | 1 << 8, ch: Source::CH1, probe: Probe::X1 }, 0)
            .as_str(),
        "Elapsed s (interval 1 s),Period (s),Rise (s)\r\n"
    );
    assert_eq!(
        header(LogSource::Dmm, 2).as_str(),
        "Elapsed s (interval 60 s),Reading,Unit,Range\r\n"
    );
}

#[test]
fn scope_row_is_elapsed_seconds_then_numbers_in_the_header_units() {
    let mut v = [None; fpgamap::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(1_000_000));
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(12_345, TYPES_FREQ_VPP, Some(&v), Probe::X1, Probe::X1).as_str(),
        "12.345,1000.000,2.000000\r\n"
    );
    // the probe factor as the readout: levels at the probe tip
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), Probe::X10, Probe::X10).as_str(),
        "0.000,1000.000,20.000000\r\n"
    );
}

/// Every type once, small values kept: 2.5 us and 1 uV are numbers in s and V.
#[test]
fn scope_row_values_of_every_unit() {
    let mut v = [None; fpgamap::measure::Kind::COUNT];
    v[1] = Some(Value::Ps(2_500_000));
    v[5] = Some(Value::Uv(1));
    v[12] = Some(Value::MilliDb(-6_020));
    v[13] = Some(Value::MilliDeg(45_000));
    v[14] = Some(Value::SignedPs(-3_000));
    v[15] = Some(Value::Permille(255));
    let mask = 1 << 1 | 1 << 5 | 1 << 12 | 1 << 13 | 1 << 14 | 1 << 15;
    assert_eq!(
        scope_row(0, mask, Some(&v), Probe::X1, Probe::X1).as_str(),
        "0.000,0.000002500000,0.000001,-6.02,45.0,-0.000000003000,25.5\r\n"
    );
}

/// A current probe: header and values in A; a probe changed between V and A during the log leaves the levels empty.
#[test]
fn scope_row_of_a_current_probe_is_in_amperes() {
    let amps = Probe::of_option(3);
    assert_eq!(
        header(LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, probe: amps }, 0).as_str(),
        std::format!("Elapsed s (interval 1 s),Freq (Hz),{PKPK} (A)\r\n")
    );
    let mut v = [None; fpgamap::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(1_000));
    v[5] = Some(Value::Uv(2_500));
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, amps).as_str(),
        "0.000,1.000,0.250000\r\n"
    );
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, Probe::X10).as_str(),
        "0.000,1.000,\r\n"
    );
}

/// The longest header and row of 6 types keep their line end.
#[test]
fn six_types_fit_in_a_row() {
    let slow = [Some(Value::SignedPs(-1_000_000_000_000_000)); fpgamap::measure::Kind::COUNT];
    for skip in 0..11 {
        let mask = 0x3F << skip;
        assert!(
            header(LogSource::Scope { mask, ch: Source::CH1, probe: Probe::X1 }, 2)
                .as_str()
                .ends_with(")\r\n")
        );
        assert!(
            scope_row(u32::MAX, mask, Some(&slow), Probe::X1, Probe::X1)
                .as_str()
                .ends_with("0\r\n")
        );
    }
}

#[test]
fn scope_row_with_no_value_has_an_empty_field() {
    let mut v = [None; fpgamap::measure::Kind::COUNT];
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(1_000, TYPES_FREQ_VPP, Some(&v), Probe::X1, Probe::X1).as_str(),
        "1.000,,2.000000\r\n"
    );
    assert_eq!(
        scope_row(2_000, TYPES_FREQ_VPP, None, Probe::X1, Probe::X1).as_str(),
        "2.000,,\r\n"
    );
}

#[test]
fn dmm_row_is_reading_unit_range_text_of_the_screen_and_ol_on_overload() {
    let v = Variant::default();
    let ok = reading(1234, 3, Unit::V, Func::Dcv, 1, true);
    let row = dmm_row(5_000, Some(&ok), v);
    assert_eq!(
        row.as_str(),
        std::format!(
            "5.000,{},{},{}\r\n",
            dmm::text::value_text(&ok, v).as_str(),
            dmm::text::unit_text(&ok).as_str(),
            dmm::text::range_text(&ok, v).as_str()
        )
    );
    assert!(row.as_str().starts_with("5.000,1.234,V,Auto "), "{}", row.as_str());
    let ol = reading(9999, 1, Unit::V, Func::Dcv, 1, false); // 999.9 V is no overload; 1000.1 V is
    assert!(!dmm_row(0, Some(&ol), v).as_str().contains("OL"));
    let over = reading(10_001, 1, Unit::V, Func::Dcv, 1, false);
    assert!(over.overload(v));
    assert!(
        dmm_row(0, Some(&over), v).as_str().starts_with("0.000,OL,V,Manual "),
        "{}",
        dmm_row(0, Some(&over), v).as_str()
    );
    assert_eq!(dmm_row(1_500, None, v).as_str(), "1.500,,,\r\n");
}

/// Run `n` interval ticks of a scope log (one pass per ms step) and stop it; the file text.
#[test]
fn log_writes_header_and_one_row_per_interval_then_stops_saved() {
    let mut d = ram();
    let mut l = Logger::new();
    let src = LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, probe: Probe::X1 };
    l.start("LOG1.CSV", 0, src, 100).unwrap();
    let mut v = [None; fpgamap::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(50_000));
    let mut ms = 100;
    let mut rows = 0;
    while ms < 100 + 3_500 {
        if l.due(ms) {
            l.push_row(
                &scope_row(l.elapsed_ms(ms), TYPES_FREQ_VPP, Some(&v), Probe::X1, Probe::X1),
                ms,
            );
            rows += 1;
        }
        assert!(l.poll(&mut d, ms).is_none());
        ms += 50;
    }
    assert_eq!(rows, 4, "ticks at 0, 1, 2, 3 s");
    let end = l.finish(&mut d, ms);
    let t = text(file(&mut d, "LOG1.CSV").unwrap());
    assert_eq!(end, Some((FileResult::Saved, t.len() as u32)));
    assert_eq!(
        t,
        std::format!(
            "Elapsed s (interval 1 s),Freq (Hz),{PKPK} (V)\r\n0.000,50.000,\r\n1.000,50.000,\r\n2.000,50.000,\r\n3.000,50.000,\r\n"
        )
    );
    assert!(!l.active());
}

#[test]
fn flush_happens_once_per_flush_period_not_every_pass() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG2.CSV", 0, LogSource::Dmm, 0).unwrap();
    assert!(l.poll(&mut d, 0).is_none()); // creates the file
    let after_create = d.changed;
    let mut flushes = 0;
    for step in 1..=300u32 {
        let ms = step * 100;
        if l.due(ms) {
            l.push_row(&dmm_row(l.elapsed_ms(ms), None, Variant::default()), ms);
        }
        let before = l.written();
        l.poll(&mut d, ms);
        flushes += u32::from(l.written() != before);
    }
    assert!(flushes <= 3, "30 s of 1 s rows: {flushes} flushes");
    assert!(flushes >= 2);
    let _ = (after_create, FLUSH_MS);
}

#[test]
fn file_full_ends_the_log_with_note_log_full() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG3.CSV", 0, LogSource::Dmm, 0).unwrap();
    let mut ms = 0u32;
    let mut end = None;
    for _ in 0..400_000 {
        if l.due(ms) {
            l.push_row(&dmm_row(l.elapsed_ms(ms), None, Variant::default()), ms);
        }
        if let Some(e) = l.poll(&mut d, ms) {
            end = Some(e);
            break;
        }
        ms += 1_000;
    }
    let (note, written) = end.expect("the file fills up");
    assert_eq!(note, FileResult::LogFull);
    assert!(written > 100_000, "written {written}");
    let bytes = file(&mut d, "LOG3.CSV").unwrap();
    assert_eq!(bytes.len() as u32, written, "the entry length = rows written");
    assert!(bytes.ends_with(b"\r\n"));
}

/// Every power-off and restart calls `Logger::finish` (fw pass/state.rs `flush_now`): the
/// rows waiting are flushed and the file cut, with the log started a moment ago (rows only in RAM) and with a refused
/// lend (no hang).
#[test]
fn finish_before_power_off_flushes_and_cuts_the_file() {
    for _path in ["power key", "auto power-off", "low battery"] {
        let mut d = ram();
        let mut l = Logger::new();
        l.start("LOG4.CSV", 0, LogSource::Dmm, 0).unwrap();
        l.poll(&mut d, 0);
        l.push_row(&dmm_row(1_000, None, Variant::default()), 1_000);
        let end = l.finish(&mut d, 2_000);
        let t = text(file(&mut d, "LOG4.CSV").unwrap());
        assert_eq!(t, "Elapsed s (interval 1 s),Reading,Unit,Range\r\n1.000,,,\r\n");
        assert_eq!(end, Some((FileResult::Saved, t.len() as u32)));
    }
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG5.CSV", 0, LogSource::Dmm, 0).unwrap();
    l.poll(&mut d, 0);
    d.refuse = true;
    assert_eq!(l.finish(&mut d, 500), None, "refused: back at once, no wait");
    d.refuse = false;
    assert!(matches!(l.finish(&mut d, 600), Some((FileResult::Saved, _))));
    assert!(!l.active());
    assert_eq!(l.finish(&mut d, 0), None, "no log: nothing to do");
}

/// A stop before the file is created (Starting): nothing ran, no file, no row due; a new start logs again, and a
/// stopping log takes no rows.
#[test]
fn stop_before_the_file_is_created_ends_with_no_file_and_a_new_start_logs() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG6.CSV", 0, LogSource::Dmm, 0).unwrap();
    assert!(l.logging() && l.due(0), "Starting takes rows");
    assert!(!l.stop(), "no file yet: nothing ran");
    assert!(!l.active() && !l.logging() && !l.due(0));
    assert_eq!(l.poll(&mut d, 0), None);
    assert!(file(&mut d, "LOG6.CSV").is_none());
    l.start("LOG6.CSV", 0, LogSource::Dmm, 1_000).unwrap();
    assert!(l.logging() && l.due(1_000));
    l.push_row(&dmm_row(0, None, Variant::default()), 1_000);
    assert_eq!(l.poll(&mut d, 1_000), None); // creates the file
    assert!(l.logging() && !l.due(1_000));
    assert!(l.stop());
    assert!(l.active() && !l.logging() && !l.due(9_000), "stopping: no rows");
    let end = l.finish(&mut d, 2_000);
    let t = text(file(&mut d, "LOG6.CSV").unwrap());
    assert_eq!(t, "Elapsed s (interval 1 s),Reading,Unit,Range\r\n0.000,,,\r\n");
    assert_eq!(end, Some((FileResult::Saved, t.len() as u32)));
}
