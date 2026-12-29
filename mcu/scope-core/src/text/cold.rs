//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// `v` in units of 10^-`scale` with `dec` decimals (rounded half away from zero, no sign at 0, no
/// point at 0 decimals). Every caller keeps `dec` <= `scale` <= 19: beyond it the divisor is wrong.
/// The writer is `dyn`: one copy for all cold writers (CSV files, SCPI);
/// it lies in the slow flash.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn rounded(w: &mut dyn Write, v: i64, scale: u32, dec: u32) -> core::fmt::Result {
    let div = crate::num::pow10(scale - dec);
    let q = (v.unsigned_abs() + div / 2) / div;
    let neg = v < 0 && q != 0;
    let mut t = Text24::new(); // a sign, the 20 digits of a u64 and a point
    if dec > 0 {
        fixed(&mut t, neg, q, dec)?;
    } else {
        if neg {
            t.write_char('-')?;
        }
        write_dec(&mut t, q, 0)?;
    }
    w.write_str(t.as_str())
}
