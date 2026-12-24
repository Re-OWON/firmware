//! The texts of a reading: the DMM screen shows them and the data log writes them.
use crate::{Reading, Unit, Variant, range_name};
use core::fmt::Write;
use scope_core::text::{Text24, fixed};

/// Value text: sign, count with `exp` decimals; "OL" on overload.
pub fn value_text(r: &Reading, v: Variant) -> Text24 {
    let mut t = Text24::new();
    if r.overload(v) {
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
pub fn range_text(r: &Reading, v: Variant) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(if r.auto { "Auto " } else { "Manual " });
    if let Some(func) = r.func {
        let _ = t.write_str(range_name(func, r.range_index(v), v));
    }
    t
}
