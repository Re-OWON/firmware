//! The one read-out arbiter of the firmware (fpgamap::readout): a static, so the readers (screen wait, CSV save, shadow,
//! shot, REF save, console read-outs) claim without a reference threaded through the state.

use fpgamap::readout::{Holder, ReadOut};

struct Shared(ReadOut);
// SAFETY: used from the single-threaded main loop only (no interrupt handler claims or reads it).
unsafe impl Sync for Shared {}

// static: buffer >= 1 KB: the window codes of the screen read-out and the CSV save (stack rule: the main frame stays <= 2048 B, toolchain/flash/stack_frames.sh)
static READOUT: Shared = Shared(ReadOut::new());

/// The arbiter.
pub fn get() -> &'static ReadOut {
    &READOUT.0
}

/// A CSV save holds.
pub fn csv_held() -> bool {
    get().is_held(Holder::Csv)
}

/// A flash screenshot save holds.
pub fn shot_held() -> bool {
    get().is_held(Holder::Shot)
}
