//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// Timing of read 1 starts from the read-0 levels in `state` (a flat record: no timing, they stay
/// the result; no levels: Idle); a PEAK record
/// (`setup`'s AcqDerived::peak_active) is timed by its pair mids (Timing::with_pairs).
// Use: once per measure read.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(in crate::take_run) fn start_timing(state: &mut MeasState, setup: &Setup) {
    let MeasState::Done(LaneResult { levels, .. }) = *state else {
        *state = MeasState::Idle;
        return;
    };
    if let Some(l2) = Thresholds::of(&levels) {
        let timing = Timing::with_pairs(l2, setup.acq().derive().peak_active());
        *state = MeasState::Timing { levels, timing };
    }
}

/// The tone bin of a channel lane's measure read 0 of `total` pops (None: no tone, the Math lane,
/// a peak-detect record of min / max pairs, too few periods; tone::Cfg::of).
#[inline(never)] // never a part of a hot caller
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn tone_cfg(
    f_uhz: Option<NonZeroU64>,
    lane: Lane,
    setup: &Setup,
    total: u32,
) -> Option<scope_core::tone::Cfg> {
    let acq = setup.acq().derive();
    if lane == Lane::Math || acq.peak_active() {
        return None;
    }
    scope_core::tone::Cfg::of(f_uhz?.get(), acq.rate_milli_sps(), total)
}
