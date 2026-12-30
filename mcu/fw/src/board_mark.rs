//! The mark that names the board of an app image: `PREFIX` and one byte, the board code. The release
//! tools find it in the raw bytes (`check_app_board`, toolchain/package/package.py) and refuse an
//! app without it, with two of them or with the code of another board. No code reads it, so
//! memory.x keeps it by the name of this module.
use fpgamap::regs::image_kind::BOARD_CODE;

/// The release tools read it from this line; it stands nowhere else in the image.
const PREFIX: &str = "BRD=";

#[used]
// static: release mark: read out of the image by the release tools
static MARK: [u8; PREFIX.len() + 1] = {
    assert!(BOARD_CODE <= 0xFF, "the board code has one byte in the mark");
    let mut out = [BOARD_CODE as u8; PREFIX.len() + 1];
    let mut i = 0;
    while i < PREFIX.len() {
        out[i] = PREFIX.as_bytes()[i];
        i += 1;
    }
    out
};
