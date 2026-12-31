//! Host tests of the app data log (logger::Logger): row text, empty field, "Log full", the stop
//! before a power-off.
extern crate std;
use super::{file, ram};
use crate::FileResult;
use crate::logger::{FLUSH_MS, INTERVALS, LogSource, Logger, Row, dmm_row, header, scope_row};
use dmm::{Func, Input, Reading, Unit};
use scope_core::decode::job::{Key, LiveList};
use scope_core::decode::list::{Entry, Fault, LIVE_ENTRIES};
use scope_core::decode::menu::{Format, PackedOptions};
use scope_core::measure::{Kind, LevelUnit, Source, Value};
use scope_core::user::{Probe, SINGLE_KINDS};
use scope_core::window::{Mode, Window};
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
        "Elapsed s (interval 60 s),Reading,Unit,Range,Function\r\n"
    );
}

#[test]
fn scope_row_is_elapsed_seconds_then_numbers_in_the_header_units() {
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[0] = Some(Value::MilliHz(1_000_000));
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(12_345, TYPES_FREQ_VPP, Some(&v), VOLT, VOLT, 0).as_str(),
        "12.345,1000.000,2.000000\r\n"
    );
    // the probe factor as the readout: levels at the probe tip
    assert_eq!(
        scope_row(
            0,
            TYPES_FREQ_VPP,
            Some(&v),
            LevelUnit::Probe(Probe::X10),
            LevelUnit::Probe(Probe::X10),
            0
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
        scope_row(0, mask, Some(&v), VOLT, VOLT, 0).as_str(),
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
        String::from(scope_row(0, mask, Some(&v), start, now, 0).as_str())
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
    assert!(scope_row(u32::MAX, levels, Some(&most), watt, watt, 0).as_str().ends_with("\r\n"));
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
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, amps, 0).as_str(),
        "0.000,1.000,0.250000\r\n"
    );
    assert_eq!(
        scope_row(0, TYPES_FREQ_VPP, Some(&v), amps, LevelUnit::Probe(Probe::X10), 0).as_str(),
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
                let row = scope_row(u32::MAX, mask, Some(v), unit, unit, 0);
                // the first two sets can be measured
                assert!(n > 1 || !row.as_str().contains(",,"), "{:?}", row.as_str());
                whole(&scope_row(u32::MAX, mask, Some(v), unit, unit, 0), mask);
            }
        }
    }
}

#[test]
fn scope_row_with_no_value_has_an_empty_field() {
    let mut v = [None; scope_core::measure::Kind::COUNT];
    v[5] = Some(Value::Uv(2_000_000));
    assert_eq!(
        scope_row(1_000, TYPES_FREQ_VPP, Some(&v), VOLT, VOLT, 0).as_str(),
        "1.000,,2.000000\r\n"
    );
    assert_eq!(scope_row(2_000, TYPES_FREQ_VPP, None, VOLT, VOLT, 0).as_str(), "2.000,,\r\n");
}

/// A Rise below the limit of its record would read in the file as a measured time, where the screen
/// shows "<" and the limit.
#[test]
fn scope_row_writes_the_limit_for_an_edge_too_short_for_the_record() {
    let mut v = [None; Kind::COUNT];
    v[Kind::Rise as usize] = Some(Value::Ps(900));
    v[Kind::Fall as usize] = Some(Value::Ps(24_000));
    let mask = 1 << Kind::Rise as u32 | 1 << Kind::Fall as u32;
    assert_eq!(
        scope_row(0, mask, Some(&v), VOLT, VOLT, 16_000).as_str(),
        "0.000,0.000000016000,0.000000024000\r\n"
    );
}

#[test]
fn dmm_row_is_reading_unit_range_text_of_the_screen_and_ol_on_overload() {
    let ok = reading(1234, 3, Unit::V, Func::Dcv, 1, true);
    let row = dmm_row(5_000, Some(&ok));
    assert_eq!(
        row.as_str(),
        std::format!(
            "5.000,{},{},{},DC V\r\n",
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
    assert_eq!(dmm_row(1_500, None).as_str(), "1.500,,,,\r\n");
}

#[test]
fn a_dmm_row_writes_the_micro_and_the_ohm_sign_in_ascii() {
    let row = |unit, func, range| {
        String::from(dmm_row(0, Some(&reading(1234, 3, unit, func, range, true))).as_str())
    };
    assert_eq!(row(Unit::MicroF, Func::Cap, 3), "0.000,1.234,uF,Auto 2uF,Capacitance\r\n");
    assert_eq!(row(Unit::MicroF, Func::Cap, 4), "0.000,1.234,uF,Auto 20uF,Capacitance\r\n");
    assert_eq!(row(Unit::MicroF, Func::Cap, 5), "0.000,1.234,uF,Auto 200uF,Capacitance\r\n");
    let micro = Reading {
        input: Some(Input::MicroA),
        ..reading(1234, 3, Unit::MicroA, Func::Dca, 0, true)
    };
    assert_eq!(dmm_row(0, Some(&micro)).as_str(), "0.000,1.234,uA,Auto 200mA,DC uA\r\n");
    assert_eq!(row(Unit::MicroV, Func::Diode, 0), "0.000,1.234,uV,Auto,Diode\r\n");
    assert_eq!(row(Unit::KOhm, Func::Ohm, 1), "0.000,1.234,kOhm,Auto 2kOhm,Resistance\r\n");
}

/// F1 or Trigger while the log runs: unit and range text can stay the same, so only the function
/// tells the rows before the key from those after it.
#[test]
fn a_dmm_row_tells_dc_from_ac_and_a_rel_reading() {
    let row = |func, rel| {
        let r = Reading { rel, ..reading(1234, 3, Unit::V, func, 1, true) };
        String::from(dmm_row(0, Some(&r)).as_str())
    };
    assert_eq!(row(Func::Dcv, false), "0.000,1.234,V,Auto 2V,DC V\r\n");
    assert_eq!(row(Func::Acv, false), "0.000,1.234,V,Auto 2V,AC V\r\n");
    assert_eq!(row(Func::Dcv, true), "0.000,1.234,V,Auto 2V,DC V REL\r\n");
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
            l.push_row(&scope_row(l.elapsed_ms(ms), TYPES_FREQ_VPP, Some(&v), VOLT, VOLT, 0), ms);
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
            l.push_row(&scope_row(l.elapsed_ms(ms), mask, Some(&v), VOLT, VOLT, 0), ms);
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

/// Every power-off and restart calls `Logger::finish` (fw pass/state.rs `flush_now`): the rows
/// waiting are flushed and the file cut, with the log started a moment ago (rows only in RAM) and
/// with a refused lend (no hang).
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
        assert_eq!(t, "Elapsed s (interval 1 s),Reading,Unit,Range,Function\r\n1.000,,,,\r\n");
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
    assert_eq!(t, "Elapsed s (interval 1 s),Reading,Unit,Range,Function\r\n0.000,,,,\r\n");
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
        let row = scope_row(5000, mask, Some(&values), VOLT, VOLT, 0);
        assert_eq!(row.as_str(), std::format!("5.000,{number}\r\n"), "{kind:?}");
    }
}

/// A live list of frames at record samples `starts` (1 MS/s, a record of 8192 samples).
fn live(count: u32, entries: &[Entry], ready_ms: u32) -> LiveList<'_> {
    let options = PackedOptions::DEFAULT.get();
    let key = Key::new(1, options, Window::new(Mode::Pass, 0, 600), 1_000_000).with_live(true);
    LiveList { count, entries, unsure: 0, ready_ms, key: Some(key) }
}

fn frames(n: usize) -> Vec<Entry> {
    (0..n as u32).map(|k| Entry::uart(192 + 100 * k, 280 + 100 * k, k as u8, Fault::None)).collect()
}

/// A decode log on a RAM drive from `lists`: each is on hand for `passes` passes of 5 ms. The file
/// is opened at 995 ms, the log starts at 1000 ms.
fn decode_log(lists: &[LiveList], passes: u32) -> Vec<String> {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG1.CSV", 0, LogSource::Decode, 995).unwrap();
    let mut ms = 995;
    for (list, passes) in
        [(&live(7, &[], 900), 2)].into_iter().chain(lists.iter().map(|l| (l, passes)))
    {
        ms = ms.max(list.ready_ms);
        for _ in 0..passes {
            l.push_decoded(list, Format::Hex, 8192, ms);
            assert_eq!(l.poll(&mut d, ms), None);
            ms += 5;
        }
    }
    assert!(matches!(l.finish(&mut d, ms), Some((FileResult::Saved, _))));
    let t = text(file(&mut d, "LOG1.CSV").unwrap());
    t.split_terminator("\r\n").map(String::from).collect()
}

/// The list on hand at the start is of a record before the log; one that stays on hand, or is
/// decoded to equal frames from the next record, gives each frame of each record once.
#[test]
fn a_decode_log_has_each_frame_of_each_record_once() {
    let f = frames(3);
    let rows = decode_log(&[live(7, &f, 900), live(8, &f, 2_000), live(9, &f, 3_000)], 40);
    assert_eq!(rows[0], "Elapsed s,Bus,Type,Data,Error");
    // the record ended at the finish: sample 192 of 8192 is 8 ms before it
    assert!(rows[1].starts_with("0.992000,UART,") && rows[1].ends_with(",00,"), "{}", rows[1]);
    assert!(rows[2].starts_with("0.992100,UART,"), "{}", rows[2]);
    assert!(rows[4].starts_with("1.992000,UART,"), "{}", rows[4]);
    assert_eq!(rows.len(), 1 + 6, "{rows:?}");
}

/// Lists that come faster than the rows go out, a setting that empties the list, and frames out of
/// step at the record's start: the file says how many frames are missing.
#[test]
fn a_decode_log_tells_the_frames_it_lost() {
    let f = frames(9);
    let gone = LiveList { entries: &[], ..live(9, &f, 1_020) };
    let unsure = LiveList { unsure: 2, ..live(10, &f, 1_030) };
    // 3 passes: 6 of 9 rows are queued before the next list
    let rows = decode_log(&[live(8, &f, 1_010), live(9, &f, 1_020), gone, unsure], 3);
    let lost: Vec<u32> = rows
        .iter()
        .filter_map(|r| r.split_once(",,Lost,")?.1.trim_end_matches(',').parse().ok())
        .collect();
    let written = rows.iter().filter(|r| r.contains(",UART,")).count();
    assert_eq!(lost, [3, 4, 2], "{rows:?}");
    assert_eq!(written, 6 + 5 + 5, "{rows:?}");
}

/// The rows that tell lost frames and a full list stand in the time order of the frames.
#[test]
fn the_time_column_of_a_decode_log_never_steps_back() {
    let f = frames(9);
    let unsure = LiveList { unsure: 2, ..live(10, &f, 1_040) };
    // 3 passes of 5 ms: 6 of 9 rows are queued before the next list
    let lost = decode_log(&[live(8, &f, 1_010), live(9, &f, 1_025), unsure], 3);
    // 17 passes queue the 33 rows of a full list, the last one at 1090 ms: the first frame of the
    // next record is of 1087 ms
    let all = frames(LIVE_ENTRIES);
    let unsure = LiveList { unsure: LIVE_ENTRIES, ..live(10, &all, 1_180) };
    let full = decode_log(&[live(8, &all, 1_010), live(9, &all, 1_095), unsure], 17);
    for (rows, what, count) in [(lost, ",,Lost,", 2), (full, ",,List full,", 3)] {
        assert_eq!(rows.iter().filter(|r| r.contains(what)).count(), count, "{rows:?}");
        let time = |r: &String| r.split(',').next().unwrap().parse::<f64>().unwrap();
        assert!(rows[1..].iter().map(time).is_sorted(), "{rows:?}");
    }
}

/// More frames in a record than the live list holds.
#[test]
fn a_decode_log_tells_a_full_list() {
    let rows = decode_log(&[live(8, &frames(LIVE_ENTRIES), 1_010)], 40);
    assert_eq!(rows.len(), 1 + LIVE_ENTRIES + 1);
    assert!(rows.last().unwrap().ends_with(",,List full,32,"), "{rows:?}");
    // 16 passes queue the 32 frames, the next list comes before the row `List full`: none is lost
    let one = frames(1);
    let rows = decode_log(&[live(8, &frames(LIVE_ENTRIES), 1_010), live(9, &one, 1_095)], 16);
    assert!(!rows.iter().any(|r| r.contains(",,Lost,")), "{rows:?}");
}

/// A power cut leaves a decode log at its full length: the next start cuts it to its rows.
#[test]
fn a_decode_log_at_its_full_length_is_cut_to_its_rows_at_the_next_start() {
    let f = frames(3);
    let list = live(8, &f, 2_000);
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG1.CSV", 0, LogSource::Decode, 995).unwrap();
    for ms in (995..31_000).step_by(5) {
        let on_hand = if ms < list.ready_ms { live(7, &[], 900) } else { list };
        l.push_decoded(&on_hand, Format::Hex, 8192, ms);
        assert_eq!(l.poll(&mut d, ms), None);
    }
    assert_eq!(file(&mut d, "LOG1.CSV").unwrap().len(), 256 * 4096, "the reserved length");
    crate::logger::recover(&mut d, &mut [0; fat::SECTOR]);
    let left = text(file(&mut d, "LOG1.CSV").unwrap());
    let rows: Vec<_> = left.split_terminator("\r\n").collect();
    assert!(left.ends_with("\r\n"));
    assert_eq!(rows, decode_log(&[list], 40));
    assert_eq!(rows.len(), 1 + f.len());
}

/// A power cut leaves a multimeter log at its full length: the next start cuts it to its rows.
#[test]
fn a_dmm_log_at_its_full_length_is_cut_to_its_rows_at_the_next_start() {
    let mut d = ram();
    let mut l = Logger::new();
    l.start("LOG1.CSV", 0, LogSource::Dmm, 0).unwrap();
    let row = dmm_row(0, Some(&reading(1234, 3, Unit::V, Func::Dcv, 1, true)));
    l.push_row(&row, 0);
    for ms in [0, FLUSH_MS] {
        assert_eq!(l.poll(&mut d, ms), None);
    }
    assert_eq!(file(&mut d, "LOG1.CSV").unwrap().len(), 256 * 4096, "the reserved length");
    crate::logger::recover(&mut d, &mut [0; fat::SECTOR]);
    let left = text(file(&mut d, "LOG1.CSV").unwrap());
    assert_eq!(left, String::from(header(LogSource::Dmm, 0).as_str()) + row.as_str());
}
