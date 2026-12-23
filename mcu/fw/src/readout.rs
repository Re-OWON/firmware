//! The one read-out arbiter of the firmware (fpgamap::readout): a static, so the readers (screen wait, CSV save, shadow,
//! shot, REF save, console read-outs) claim without a reference threaded through the state.

use fpgamap::readout::{Holder, ReadOut};

#[cfg(not(test))]
struct Shared(ReadOut);
// SAFETY: used from the single-threaded main loop only (no interrupt handler claims or reads it).
#[cfg(not(test))]
unsafe impl Sync for Shared {}

// static: buffer >= 1 KB: the window codes of the screen read-out and the CSV save (stack rule: the main frame stays <= 2048 B, toolchain/flash/stack_frames.sh)
#[cfg(not(test))]
static READOUT: Shared = Shared(ReadOut::new());

/// The arbiter.
#[cfg(not(test))]
pub fn get() -> &'static ReadOut {
    &READOUT.0
}

/// FWHOST host double: one arbiter per test thread (the harness tests run in parallel, each with its own firmware; a shared one
/// lets a read-out of one test refuse the boot scan of another).
#[cfg(test)]
pub fn get() -> &'static ReadOut {
    std::thread_local!(static READOUT: &'static ReadOut = Box::leak(Box::new(ReadOut::new())));
    READOUT.with(|r| *r)
}

/// A CSV save holds.
pub fn csv_held() -> bool {
    get().is_held(Holder::Csv)
}

/// A flash screenshot save holds.
pub fn shot_held() -> bool {
    get().is_held(Holder::Shot)
}
