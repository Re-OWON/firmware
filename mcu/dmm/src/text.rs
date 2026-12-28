//! The texts of a reading as the DMM screen shows them; the data log writes them with an ASCII
//! micro.
use crate::stats::StatValue;
use crate::{Reading, Unit, range_name};
use core::fmt::Write;
use scope_core::text::{Text24, fixed};

/// Value text: sign, count with `exp` decimals; "OL" on overload.
pub fn value_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    if r.overload() {
        let _ = t.write_str("OL");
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

/// Range text: "Auto 20V" / "Manual 20V".
pub fn range_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(if r.auto { "Auto " } else { "Manual " });
    if let Some(func) = r.func {
        let _ = t.write_str(range_name(func, r.range_index()));
    }
    t
}

/// One statistics line: `label`, then the value with its decimals and its unit ("Max 1.000 MΩ"; a
/// value without a unit has none), or "----" before the first reading. At most 4 + 15 bytes.
pub fn stat_text(label: &str, v: Option<&StatValue>) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(label);
    match v {
        Some(v) => {
            let _ = fixed(&mut t, v.negative, u64::from(v.count), u32::from(v.exp));
            if v.unit != Unit::None {
                let _ = t.write_char(' ');
                let _ = t.write_str(v.unit.text());
            }
        }
        None => {
            let _ = t.write_str("----");
        }
    }
    t
}
