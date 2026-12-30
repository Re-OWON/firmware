//! What the host tests expect of the board they are built for. Told by the board code, never by the
//! constant the code under test reads.
use fpgamap::regs::{board::HDS2202_LS, image_kind::BOARD_CODE};
use scope_core::acq::Depth;

/// The HDS2202: each channel has its own converter at 125 MSa/s at most, so no lane ever changes
/// its channel and there is no 64K.
pub(crate) fn is_hds2202() -> bool {
    BOARD_CODE == HDS2202_LS
}

/// The longest record of one channel alone, with its SCPI word.
pub(crate) fn longest_record() -> (Depth, &'static str) {
    if is_hds2202() { (Depth::K32, "32K") } else { (Depth::K64, "64K") }
}
