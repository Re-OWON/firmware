//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use fpgamap::regs::{board, image_kind::BOARD_CODE};
use scope_core::model::{self, Profile};

use super::*;

/// The serial number of this scope: the `*IDN?` field, the USB serial string and the About line.
pub fn serial() -> &'static str {
    serial_in(crate::acquire::generator::calibration())
}

/// The display of this scope.
#[inline(never)]
pub fn display() -> scope_core::display_id::DisplayId {
    scope_core::display_id::DisplayId::of(crate::acquire::generator::calibration())
}

/// The models on the board of this build.
const MODELS: &[Profile] = match BOARD_CODE {
    board::HDS307S => model::HDS307S_BOARD,
    board::HDS2102_LS => model::HDS2102_LS_BOARD,
    board::HDS2202_LS => model::HDS2202_LS_BOARD,
    _ => panic!("a board without a model"),
};

/// The model of this scope.
#[inline(never)]
pub fn model() -> model::Model {
    model::Model::of(crate::acquire::generator::calibration(), MODELS)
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
