//! Host tests of the app data log (logger::Logger): row text, empty field, "Log full", the stop
//! before a power-off.
extern crate std;
use super::{file, ram};
use crate::FileResult;
use crate::logger::{FLUSH_MS, INTERVALS, LogSource, Logger, Row, dmm_row, header, scope_row};
use dmm::{Func, Input, Reading, Unit};
use scope_core::measure::{Kind, LevelUnit, Source, Value};
use scope_core::user::{Probe, SINGLE_KINDS};
use std::{string::String, vec::Vec};

const VOLT: LevelUnit = LevelUnit::Probe(Probe::X1);

const TYPES_FREQ_VPP: u32 = 1 | 1 << 5; // Freq, Pk-pk

/// Peak-to-peak header name of the active look (the spelling follows the look: workspace feature
/// unification).
const PKPK: &str = scope_core::measure::TYPE_NAMES[5];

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
        header(LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, unit: VOLT }, 1).as_str(),
        std::format!("Elapsed s (interval 10 s),Freq (Hz),{PKPK} (V)\r\n")
    );
    assert_eq!(
        header(LogSource::Scope { mask: 1 << 1 | 1 << 8, ch: Source::CH1, unit: VOLT }, 0).as_str(),
        "Elapsed s (interval 1 s),Period (s),Rise (s)\r\n"
    );
    assert_eq!(
        header(LogSource::Dmm, 2).as_str(),
        "Elapsed s (interval 60 s),Reading,Unit,Range\r\n"
    );
}

#[test]
fn scope_row_is_elapsed_seconds_then_numbers_in_the_header_units() {
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(1_000_000));
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(12_345, TYPES_FREQ_VPP, Some(&v), VOLT, VOLT).as_str(),
        "12.345,1000.000,2.000000\r\n"
    );
    // the probe factor as the readout: levels at the probe tip
    assert_eq!(
        scope_row(
            0,
            TYPES_FREQ_VPP,
            Some(&v),
            LevelUnit::Probe(Probe::X10),
            LevelUnit::Probe(Probe::X10)
        )
        .as_str(),
        "0.000,1000.000,20.000000\r\n"
    );
}

/// Every type once, small values kept: 2.5 us and 1 uV are numbers in s and V.
#[test]
fn scope_row_values_of_every_unit() {
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[1] = Some(Value::Ps(2_500_000));
    v[5] = Some(Value::Uv(1));
    v[12] = Some(Value::MilliDb(-6_020));
    v[13] = Some(Value::MilliDeg(45_000));
    v[14] = Some(Value::SignedPs(-3_000));
    v[15] = Some(Value::Permille(255));
    v[16] = Some(Value::NanoVa(2_000_000_000));
    v[17] = Some(Value::PowerFactor(-870));
    let mask = 1 << 1 | 1 << 5 | 1 << 12 | 1 << 13 | 1 << 14 | 1 << 15 | 3 << 16;
    let header = header(LogSource::Scope { mask: 3 << 16, ch: Source::Math, unit: VOLT }, 0);
    assert!(header.as_str().ends_with("),VA (VA),PF\r\n"), "{:?}", header.as_str());
    assert_eq!(
        scope_row(0, mask, Some(&v), VOLT, VOLT).as_str(),
        "0.000,0.000002500000,0.000001,-6.02,45.0,-0.000000003000,25.5,2.000000,-0.870\r\n"
    );
}

/// Math AxB: header and values in W; a level of another Math choice is an empty field; the widest
/// row fits.
#[test]
fn scope_row_of_a_product_is_in_its_unit() {
    let watt = LevelUnit::Watt;
    let mask = 1 << 0 | 1 << 6;
    let src = LogSource::Scope { mask, ch: Source::Math, unit: watt };
    assert_eq!(header(src, 0).as_str(), "Elapsed s (interval 1 s),Freq (Hz),Mean (W)\r\n");
    let row = |mean, start, now| {
        let mut v = [None; scope_core::measure::Kind::COUNT];
        v[0] = Some(Value::MilliHz(50_000));
        v[6] = Some(mean);
        String::from(scope_row(0, mask, Some(&v), start, now).as_str())
    };
    let mean = Value::Product(-2_000_000_500);
    assert_eq!(row(mean, watt, watt), "0.000,50.000,-2.000001\r\n");
    assert_eq!(row(mean, watt, LevelUnit::SquareVolt), "0.000,50.000,\r\n", "a probe changed");
    assert_eq!(row(mean, VOLT, VOLT), "0.000,50.000,\r\n", "the value is of the old choice");
    assert_eq!(
        row(Value::Uv(1), watt, watt),
        "0.000,50.000,\r\n",
        "the value is of the old choice"
    );
    let levels = (0..scope_core::measure::Kind::COUNT)
        .filter(|&k| scope_core::measure::Kind::ALL[k].is_level())
        .fold(0, |m, k| m | 1 << k);
    let src = LogSource::Scope { mask: levels, ch: Source::Math, unit: LevelUnit::SquareAmpere };
    assert!(header(src, 2).as_str().ends_with(" (A^2)\r\n"));
    let most = [Some(Value::Product(i64::MIN + 1)); scope_core::measure::Kind::COUNT];
    assert!(scope_row(u32::MAX, levels, Some(&most), watt, watt).as_str().ends_with("\r\n"));
}

/// A current probe: header and values in A; a probe changed between V and A during the log leaves
/// the levels empty.
#[test]
fn scope_row_of_a_current_probe_is_in_amperes() {
    let amps = LevelUnit::Probe(Probe::of_option(3));
    assert_eq!(
        header(LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, unit: amps }, 0).as_str(),
        std::format!("Elapsed s (interval 1 s),Freq (Hz),{PKPK} (A)\r\n")
    );
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(1_000));
    v[5] = Some(Value::Uv(2_500));
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, amps).as_str(),
        "0.000,1.000,0.250000\r\n"
    );
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, LevelUnit::Probe(Probe::X10)).as_str(),
        "0.000,1.000,\r\n"
    );
}

/// Every set of at most 12 types (Show = All lists 12), each probe and interval, values up to the
/// ends of their types.
#[test]
fn every_header_and_row_has_all_its_columns_and_a_line_end() {
    let whole = |row: &Row, mask: u32| {
        let t = row.as_str();
        let columns = t.matches(',').count() as u32;
        assert!(t.ends_with("\r\n") && columns == mask.count_ones(), "{mask:#06x}: {t:?}");
    };
    let times = [1_000_000_000, 262_144_000_000_000_000, i64::MAX as u64, u64::MAX];
    let values =
        [(times[0], -1), (times[1], -400_000_000_000), (times[2], i64::MAX), (times[3], i64::MIN)]
            .map(|(ps, signed)| {
                Kind::ALL.map(|k| {
                    Some(match k {
                        Kind::Freq => Value::MilliHz(ps),
                        Kind::Period
                        | Kind::Rise
                        | Kind::Fall
                        | Kind::PosWidth
                        | Kind::NegWidth => Value::Ps(ps),
                        Kind::Delay => Value::SignedPs(signed),
                        Kind::Gain => Value::MilliDb(signed),
                        Kind::Phase => Value::MilliDeg(signed),
                        Kind::Duty => Value::Permille(signed),
                        Kind::Apparent => Value::NanoVa(signed),
                        Kind::PowerFactor => Value::PowerFactor(signed),
                        _ => Value::Uv(signed),
                    })
                })
            });
    let units = [0, 1, 2, 3, 4, 5, 6, 7].map(|o| LevelUnit::Probe(Probe::of_option(o)));
    let single = (1u32 << SINGLE_KINDS) - 1;
    for mask in (0..1u32 << Kind::COUNT).filter(|m| m.count_ones() <= single.count_ones()) {
        // every set for the header and one unit, the longest and the shown ones for all
        let units = if mask == single { &units[..] } else { &units[1..2] };
        for &unit in units {
            for interval in 0..INTERVALS.len() {
                whole(&header(LogSource::Scope { mask, ch: Source::CH1, unit }, interval), mask);
            }
            for (n, v) in values.iter().enumerate() {
                let row = scope_row(u32::MAX, mask, Some(v), unit, unit);
                // the first two sets can be measured
                assert!(n > 1 || !row.as_str().contains(",,"), "{:?}", row.as_str());
                whole(&scope_row(u32::MAX, mask, Some(v), unit, unit), mask);
            }
        }
    }
}

#[test]
fn scope_row_with_no_value_has_an_empty_field() {
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(1_000, TYPES_FREQ_VPP, Some(&v), VOLT, VOLT).as_str(),
        "1.000,,2.000000\r\n"
    );
    assert_eq!(scope_row(2_000, TYPES_FREQ_VPP, None, VOLT, VOLT).as_str(), "2.000,,\r\n");
}

#[test]
fn dmm_row_is_reading_unit_range_text_of_the_screen_and_ol_on_overload() {
    let ok = reading(1234, 3, Unit::V, Func::Dcv, 1, true);
    let row = dmm_row(5_000, Some(&ok));
    assert_eq!(
        row.as_str(),
        std::format!(
            "5.000,{},{},{}\r\n",
            dmm::text::value_text(&ok).as_str(),
            dmm::text::unit_text(&ok).as_str(),
            dmm::text::range_text(&ok).as_str()
        )
    );
    assert!(row.as_str().starts_with("5.000,1.234,V,Auto "), "{}", row.as_str());
    let ol = reading(9999, 1, Unit::V, Func::Dcv, 1, false); // 999.9 V is no overload; 1000.1 V is
    assert!(!dmm_row(0, Some(&ol)).as_str().contains("OL"));
    let over = reading(10_001, 1, Unit::V, Func::Dcv, 1, false);
    assert!(over.overload());
    assert!(
        dmm_row(0, Some(&over)).as_str().starts_with("0.000,OL,V,Manual "),
        "{}",
        dmm_row(0, Some(&over)).as_str()
    );
    assert_eq!(dmm_row(1_500, None).as_str(), "1.500,,,\r\n");
}

#[test]
fn the_micro_sign_of_a_dmm_row_is_an_ascii_u() {
    let row = |unit, func, range| {
        String::from(dmm_row(0, Some(&reading(1234, 3, unit, func, range, true))).as_str())
    };
    assert_eq!(row(Unit::MicroF, Func::Cap, 3), "0.000,1.234,uF,Auto 2uF\r\n");
    assert_eq!(row(Unit::MicroF, Func::Cap, 4), "0.000,1.234,uF,Auto 20uF\r\n");
    assert_eq!(row(Unit::MicroF, Func::Cap, 5), "0.000,1.234,uF,Auto 200uF\r\n");
    assert_eq!(row(Unit::MicroA, Func::Dca, 0), "0.000,1.234,uA,Auto 200mA\r\n");
    assert_eq!(row(Unit::MicroV, Func::Diode, 0), "0.000,1.234,uV,Auto \r\n");
    // the ohm sign stays
    assert_eq!(row(Unit::KOhm, Func::Ohm, 1), "0.000,1.234,kΩ,Auto 2kΩ\r\n");
}

/// Run `n` interval ticks of a scope log (one pass per ms step) and stop it; the file text.
#[test]
fn log_writes_header_and_one_row_per_interval_then_stops_saved() {
    let mut d = ram();
    let mut l = Logger::new();
    let src = LogSource::Scope { mask: TYPES_FREQ_VPP, ch: Source::CH1, unit: VOLT };
    l.start("LOG1.CSV", 0, src, 100).unwrap();
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(50_000));
    let mut ms = 100;
    let mut rows = 0;
    while ms < 100 + 3_500 {
        if l.due(ms) {
            l.push_row(&scope_row(l.elapsed_ms(ms), TYPES_FREQ_VPP, Some(&v), VOLT, VOLT), ms);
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

/// Show = All at 1 s: the header and the first row do not fit in the pending buffer together.
#[test]
fn a_log_of_all_single_types_has_every_row_whole() {
    let mask = (1u32 << SINGLE_KINDS) - 1;
    let v = Kind::ALL.map(|k| {
        Some(match k {
            Kind::Freq => Value::MilliHz(1_000_000),
            Kind::Period | Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth => {
                Value::Ps(1_000_000_000)
            }
            _ => Value::Uv(-1_000_000),
        })
    });
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG1.CSV", 0, LogSource::Scope { mask, ch: Source::CH1, unit: VOLT }, 0).unwrap();
    for ms in (0..20_000).step_by(20) {
        if l.due(ms) {
            l.push_row(&scope_row(l.elapsed_ms(ms), mask, Some(&v), VOLT, VOLT), ms);
        }
        assert_eq!(l.poll(&mut d, ms), None);
    }
    assert!(matches!(l.finish(&mut d, 20_000), Some((FileResult::Saved, _))));
    let t = text(file(&mut d, "LOG1.CSV").unwrap());
    let rows: Vec<&str> = t.split_terminator("\r\n").collect();
    assert!(t.ends_with("\r\n") && rows.len() == 1 + 20, "{} lines", rows.len());
    for (n, row) in rows.iter().enumerate() {
        assert_eq!(row.matches(',').count(), SINGLE_KINDS, "{row}");
        assert!(n < 2 || row.starts_with(&std::format!("{}.000,1000.000,0.001", n - 1)), "{row}");
    }
}

#[test]
fn flush_happens_once_per_flush_period_not_every_pass() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG2.CSV", 0, LogSource::Dmm, 0).unwrap();
    assert!(l.poll(&mut d, 0).is_none()); // creates the file
    let mut at = std::vec::Vec::new();
    for step in 1..=300u32 {
        let ms = step * 100;
        if l.due(ms) {
            l.push_row(&dmm_row(l.elapsed_ms(ms), None), ms);
        }
        let before = l.written();
        l.poll(&mut d, ms);
        if l.written() != before {
            at.push(ms);
        }
    }
    assert!((2..=3).contains(&at.len()), "30 s of 1 s rows: flushes at {at:?}");
    // the period is FLUSH_MS (10 s), not some other number of seconds
    for w in at.windows(2) {
        assert!((FLUSH_MS..FLUSH_MS + 1_100).contains(&(w[1] - w[0])), "flushes at {at:?}");
    }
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
            l.push_row(&dmm_row(l.elapsed_ms(ms), None), ms);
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
/// rows waiting are flushed and the file cut, with the log started a moment ago (rows only in RAM)
/// and with a refused lend (no hang).
#[test]
fn finish_before_power_off_flushes_and_cuts_the_file() {
    for _path in ["power key", "auto power-off", "low battery"] {
        let mut d = ram();
        let mut l = Logger::new();
        l.start("LOG4.CSV", 0, LogSource::Dmm, 0).unwrap();
        l.poll(&mut d, 0);
        l.push_row(&dmm_row(1_000, None), 1_000);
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

/// A stop before the file is created (Starting): the next poll tells the end, also while the drive
/// is refused; no file, no row due; a new start logs again, and a stopping log takes no rows.
#[test]
fn stop_before_the_file_is_created_ends_with_no_file_and_a_new_start_logs() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG6.CSV", 0, LogSource::Dmm, 0).unwrap();
    assert!(l.logging() && l.due(0), "Starting takes rows");
    d.refuse = true;
    assert_eq!(l.poll(&mut d, 0), None);
    assert!(l.stop());
    assert!(l.active() && !l.logging() && !l.due(0));
    assert_eq!(l.poll(&mut d, 0), Some((FileResult::LogStopped, 0)));
    assert!(l.idle() && !l.active());
    d.refuse = false;
    assert_eq!(l.poll(&mut d, 0), None);
    assert!(file(&mut d, "LOG6.CSV").is_none());
    l.start("LOG6.CSV", 0, LogSource::Dmm, 1_000).unwrap();
    assert!(l.logging() && l.due(1_000));
    l.push_row(&dmm_row(0, None), 1_000);
    assert_eq!(l.poll(&mut d, 1_000), None); // creates the file
    assert!(l.logging() && !l.due(1_000));
    assert!(l.stop());
    assert!(l.active() && !l.logging() && !l.due(9_000), "stopping: no rows");
    let end = l.finish(&mut d, 2_000);
    let t = text(file(&mut d, "LOG6.CSV").unwrap());
    assert_eq!(t, "Elapsed s (interval 1 s),Reading,Unit,Range\r\n0.000,,,\r\n");
    assert_eq!(end, Some((FileResult::Saved, t.len() as u32)));
}

/// One value of each type that a log row holds, as the number text of its header's unit.
#[test]
fn each_type_of_a_row_is_written_in_the_unit_of_its_header() {
    for k in 0..SINGLE_KINDS {
        let kind = Kind::ALL[k];
        let (value, unit, number) = match kind {
            Kind::Freq => (Value::MilliHz(1_234_000), "Hz", "1234.000"),
            Kind::Period | Kind::Rise | Kind::Fall | Kind::PosWidth | Kind::NegWidth => {
                (Value::Ps(1_234_000_000), "s", "0.001234000000")
            }
            _ => (Value::Uv(-1_234_000), "V", "-1.234000"),
        };
        let mut values = [None; Kind::COUNT];
        values[k] = Some(value);
        let mask = 1u32 << k;
        let head = header(LogSource::Scope { mask, ch: Source::CH1, unit: VOLT }, 0);
        assert!(
            head.as_str().ends_with(&std::format!(" ({unit})\r\n")),
            "{kind:?}: {:?}",
            head.as_str()
        );
        let row = scope_row(5000, mask, Some(&values), VOLT, VOLT);
        assert_eq!(row.as_str(), std::format!("5.000,{number}\r\n"), "{kind:?}");
    }
}
