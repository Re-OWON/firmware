//! The texts of a reading as the DMM screen shows them; the data log writes them with an ASCII
//! micro.
use crate::stats::Stat;
use crate::{Func, Input, Reading, Unit, range_name};
use core::fmt::Write;
use scope_core::text::{Text24, fixed};

/// The text of a value beyond the range.
const OVERLOAD: &str = "OL";

/// Value text: sign, count with `exp` decimals; "OL" on overload.
pub fn value_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    if r.overload() {
        let _ = t.write_str(OVERLOAD);
        return t;
    }
    let _ = fixed(&mut t, r.negative, u64::from(r.count), u32::from(r.exp));
    t
}

/// Unit text of a reading ("" for no unit).
pub fn unit_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    if r.unit != Unit::None {
        let _ = t.write_str(r.unit.text());
    }
    t
}

/// Range text: "Auto 20V" / "Manual 20V", without a range name "Auto" / "Manual".
pub fn range_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(if r.auto { "Auto" } else { "Manual" });
    let range = r.func.map_or("", |func| range_name(func, r.range_index()));
    if !range.is_empty() {
        let _ = write!(t, " {range}");
    }
    t
}

/// Function name of the top bar.
pub fn func_name(func: Func, input: Option<Input>) -> &'static str {
    match (func, input) {
        (Func::Dcv, Some(Input::MilliV)) => "DC mV",
        (Func::Acv, Some(Input::MilliV)) => "AC mV",
        (Func::Dcv, _) => "DC V",
        (Func::Acv, _) => "AC V",
        (Func::Dca, Some(Input::MilliA)) => "DC mA",
        (Func::Aca, Some(Input::MilliA)) => "AC mA",
        (Func::Dca, Some(Input::MicroA)) => "DC μA",
        (Func::Aca, Some(Input::MicroA)) => "AC μA",
        (Func::Dca, _) => "DC A",
        (Func::Aca, _) => "AC A",
        (Func::Ohm, _) => "Resistance",
        (Func::Cont, _) => "Continuity",
        (Func::Diode, _) => "Diode",
        (Func::Cap, _) => "Capacitance",
    }
}

/// One statistics line: `label`, then the value with its decimals and its unit ("Max 1.000 MΩ"; a
/// value without a unit has none), "OL" beyond the range, or "----" without a value. At most 4 + 15
/// bytes.
pub fn stat_text(label: &str, v: &Stat) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(label);
    match v {
        Stat::Value(v) => {
            let _ = fixed(&mut t, v.negative, u64::from(v.count), u32::from(v.exp));
            if v.unit != Unit::None {
                let _ = t.write_char(' ');
                let _ = t.write_str(v.unit.text());
            }
        }
        Stat::Overload => {
            let _ = t.write_str(OVERLOAD);
        }
        Stat::Empty => {
            let _ = t.write_str("----");
        }
    }
    t
}
