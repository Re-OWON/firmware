//! The two rows that move the capture clock against the ADC, looked up in the generated table: only
//! the image of a board with a phase stepper has them.
use crate::{ROW_KIND, Setting, Strobe, W_SLICES};

/// The target phase and the strobe that walks there. None = the board of this build has no phase
/// stepper.
pub const PHASE_STEPPER: Option<(Setting, Strobe)> =
    match (address("cap_phase"), address("cmd_cap_phase")) {
        (Some(target), Some(walk)) => {
            Some((Setting { addr: target, width: width(target), signed: false }, Strobe(walk)))
        }
        _ => None,
    };

const fn address(name: &str) -> Option<u8> {
    let mut row = 0;
    while row < ROW_KIND.len() {
        match ROW_KIND[row] {
            // the table has 256 rows
            Some((it, _)) if same(it.as_bytes(), name.as_bytes()) => return Some(row as u8),
            _ => row += 1,
        }
    }
    None
}

const fn same(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    while i < a.len() && i < b.len() && a[i] == b[i] {
        i += 1;
    }
    i == a.len() && i == b.len()
}

const fn width(addr: u8) -> u8 {
    let mut i = 0;
    while W_SLICES[i].0 != addr {
        i += 1; // a settings row without a slice does not compile
    }
    W_SLICES[i].2
}
