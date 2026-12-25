//! Golden strings of every number formatter in ui: recorded from the code as it stands, byte for
//! byte, so a later shared digit engine cannot change a screen label unseen. Formatters: `text::eng`,
//! `quantity::chrome3/look_eng4`, `fft_label::freq/milli/tenths` (tests there), `readouts::seg_time` (tests there),
//! `dmm_screen::value_text`, `menu` `TRIG_TIME_TEXT` / `time_txt` (menu_tests), `cursor::write_dec`.
extern crate std;
use crate::quantity::{chrome3, look_eng4};
use crate::text::eng;
use crate::text::{Text24, write_dec};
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
    // the u32 / u64 split of the digit loop
    assert_eq!(d(4_294_967_295, 0), "4294967295");
    assert_eq!(d(4_294_967_296, 0), "4294967296");
    assert_eq!(d(42_949_672_950, 13), "0042949672950");
}

#[test]
fn cursor_eng_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| eng(t, v, b, u));
    // the look's micro sign: "μ"
    let mu = "μ";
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
fn chrome3_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| chrome3(t, v, b, u));
    assert_eq!(e(0, -6, "V"), "0.00V");
    assert_eq!(e(0, -3, "Sa/s"), "0.00Sa/s");
    assert_eq!(e(1_000_000, -6, "V"), "1.00V");
    assert_eq!(e(10_000_000, -6, "V"), "10.0V");
    assert_eq!(e(100_000_000, -6, "V"), "100V");
    assert_eq!(e(100_000, -6, "V"), "100mV");
    assert_eq!(e(1, -6, "V"), "1.00μV");
    assert_eq!(e(999, -6, "V"), "999μV");
    assert_eq!(e(-125, -6, "V"), "-125μV");
    assert_eq!(e(12_345_678, -6, "V"), "12.3V");
    assert_eq!(e(250_000_000, -3, "Sa/s"), "250kSa/s");
    assert_eq!(e(1_250_000_000, -3, "Sa/s"), "1.25MSa/s");
    assert_eq!(e(1_000_000, -12, "s"), "1.00μs");
    assert_eq!(e(20_000, -12, "s"), "20.0ns");
    assert_eq!(e(1_000_000_000_000, -12, "s"), "1.00s");
    assert_eq!(e(50_000_000_000_000, -12, "s"), "50.0s");
    assert_eq!(e(1_000_000_000_000_000, -12, "s"), "1000s");
}

#[test]
fn look_eng4_golden() {
    let e = |v: i64, b: i32, u: &str| txt(|t| look_eng4(t, v, b, u));
    assert_eq!(e(0, -12, "s"), "0.000s");
    assert_eq!(e(1_234_567, -12, "s"), "1.234μs");
    assert_eq!(e(-999_999, -12, "s"), "-999.9ns");
    assert_eq!(e(1_000_000_000_000, -12, "s"), "1.000s");
    assert_eq!(e(2_500_000_000_000, -12, "s"), "2.500s");
    assert_eq!(e(-2_500_000_000_000, -12, "s"), "-2.500s");
    assert_eq!(e(1_972_000_000_000_000, -12, "s"), "1972s");
    assert_eq!(e(999_900_000_000_000, -12, "s"), "999.9s");
    assert_eq!(e(500_000_000, -12, "s"), "500.0μs");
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
