//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The serial number of this scope: the `*IDN?` field, the USB serial string and the About line.
// Use: boot (pass/boot.rs) and About page open.
pub fn serial() -> &'static str {
    serial_in(crate::acquire::generator::calibration())
}

/// The serial number in the identity area `area`, `SERIAL_UNKNOWN` if the field holds none. Digits
/// and letters only: a comma would split the `*IDN?` reply.
pub(super) fn serial_in(area: &[u8; settings::calib::LEN]) -> &str {
    core::ffi::CStr::from_bytes_until_nul(&area[SERIAL_FIELD])
        .ok()
        .and_then(|text| text.to_str().ok())
        .filter(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or(SERIAL_UNKNOWN)
}
