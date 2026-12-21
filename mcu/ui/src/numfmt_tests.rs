//! Golden strings of every number formatter in ui: recorded from the code as it stands, byte for
//! byte, so a later shared digit engine cannot change a screen label unseen. Formatters: `cursor::eng`,
//! `main_screen::eng3/eng4`, `fft_label::freq/milli/tenths` (tests there), `measure_view::seg_time` (tests there),
//! `dmm_screen::value_text`, `menu` `TRIG_TIME_TEXT` / `time_txt` (menu_tests), `cursor::write_dec`.
extern crate std;
use crate::cursor::eng;
use crate::text::{write_dec, Text24};
use crate::main_screen::{eng3, eng4};
use std::string::String;

fn txt(f: impl FnOnce(&mut Text24) -> core::fmt::Result) -> String {
    let mut t = Text24::new();
    f(&mut t).unwrap();
    String::from(t.as_str())
}

#[test]
fn write_dec_golden() {
    let d = |v: u64, w: usize| txt(|t| write_dec(t, v, w));
    assert_eq!(d(0, 0), "0");
    assert_eq!(d(0, 3), "000");
    assert_eq!(d(7, 3), "007");
    assert_eq!(d(1234, 2), "1234");
    assert_eq!(d(u64::MAX, 0), "18446744073709551615");
}

#[test]
fn cursor_eng_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| eng(t, v, b, u));
    // the look's micro: stock "u", fresh "μ"
    let mu = if cfg!(feature = "ui-stock") { "u" } else { "μ" };
    assert_eq!(e(0, -12, "s"), "0s");
    assert_eq!(e(0, -6, "V"), "0V");
    assert_eq!(e(1, -12, "s"), "1.000ps");
    assert_eq!(e(999, -12, "s"), "999.0ps");
    assert_eq!(e(1_000, -12, "s"), "1.000ns");
    assert_eq!(e(12_345, -12, "s"), "12.34ns");
    assert_eq!(e(123_456, -12, "s"), "123.4ns");
    assert_eq!(e(1_500_000, -12, "s"), std::format!("1.500{mu}s"));
    assert_eq!(e(-1_500_000, -12, "s"), std::format!("-1.500{mu}s"));
    assert_eq!(e(999_999_999, -12, "s"), std::format!("999.9{mu}s"));
    assert_eq!(e(1_000_000_000_000, -12, "s"), "1.000s");
    assert_eq!(e(2_500_000, -6, "V"), "2.500V");
    assert_eq!(e(-100_000, -6, "V"), "-100.0mV");
    assert_eq!(e(1, -6, "V"), std::format!("1.000{mu}V"));
    assert_eq!(e(1_000_000_000, -3, "Hz"), "1.000MHz");
    assert_eq!(e(12_500, -3, "Hz"), "12.50Hz");
    assert_eq!(e(500, -3, "Hz"), "500.0mHz");
    assert_eq!(e(5_000_000_000_000, -3, "Hz"), "5.000GHz");
}

#[test]
fn main_screen_eng3_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| eng3(t, v, b, u));
    assert_eq!(e(0, -6, "V"), "0.00pV");
    assert_eq!(e(0, -3, "Sa/s"), "0.00pSa/s");
    assert_eq!(e(1_000_000, -6, "V"), "1.00 V");
    assert_eq!(e(10_000_000, -6, "V"), "10.0 V");
    assert_eq!(e(100_000_000, -6, "V"), "100 V");
    assert_eq!(e(100_000, -6, "V"), "100mV");
    assert_eq!(e(1, -6, "V"), "1.00uV");
    assert_eq!(e(999, -6, "V"), "999uV");
    assert_eq!(e(-125, -6, "V"), "-125uV");
    assert_eq!(e(12_345_678, -6, "V"), "12.3 V");
    assert_eq!(e(250_000_000, -3, "Sa/s"), "250KSa/s");
    assert_eq!(e(1_250_000_000, -3, "Sa/s"), "1.25MSa/s");
    assert_eq!(e(1_000_000, -12, "s"), "1.00us");
    assert_eq!(e(20_000, -12, "s"), "20.0ns");
    assert_eq!(e(1_000_000_000_000, -12, "s"), "1.00 s");
    assert_eq!(e(50_000_000_000_000, -12, "s"), "50.0 s");
    assert_eq!(e(1_000_000_000_000_000, -12, "s"), "1000 s");
}

#[test]
fn main_screen_eng4_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| eng4(t, v, b, u));
    assert_eq!(e(0, -12, "s"), "0.000ps");
    assert_eq!(e(1_234_567, -12, "s"), "1.234us");
    assert_eq!(e(-999_999, -12, "s"), "-999.9ns");
    assert_eq!(e(1_000_000_000_000, -12, "s"), "1.000 s");
    assert_eq!(e(2_500_000_000_000, -12, "s"), "2.500 s");
    assert_eq!(e(-2_500_000_000_000, -12, "s"), "-2.500 s");
    assert_eq!(e(1_972_000_000_000_000, -12, "s"), "1972 s");
    assert_eq!(e(999_900_000_000_000, -12, "s"), "999.9 s");
    assert_eq!(e(500_000_000, -12, "s"), "500.0us");
    assert_eq!(e(1, -12, "s"), "1.000ps");
}

#[test]
fn dmm_value_text_golden() {
    use crate::dmm_screen::value_text;
    use dmm::{Func, Input, Reading, Unit, Variant};
    let r = |count: u16, exp: u8, negative: bool| Reading {
        code: 2,
        range: 2,
        func: Some(Func::Dcv),
        input: Some(Input::V),
        unit: Unit::None,
        count,
        exp,
        negative,
        auto: true,
        rel: false,
    };
    let v = Variant::default();
    assert_eq!(value_text(&r(0, 3, false), v).as_str(), "0.000");
    assert_eq!(value_text(&r(1234, 3, false), v).as_str(), "1.234");
    assert_eq!(value_text(&r(500, 1, true), v).as_str(), "-50.0");
    assert_eq!(value_text(&r(50, 3, false), v).as_str(), "0.050");
    assert_eq!(value_text(&r(9999, 0, false), v).as_str(), "9999.0");
    assert_eq!(value_text(&r(9999, 2, true), v).as_str(), "-99.99");
}
