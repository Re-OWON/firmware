//! How long a pass waits after a new Setup before its measures are those of that Setup.

use crate::setup::Setup;

/// Records a pass waits for after applying its Setup (the first may still hold the old setup, the
/// second runs with the thresholds of the old range; the third is clean).
pub const SETTLE_RECORDS: u64 = 3;
/// Measure update period of the app (ms) the settle time adds once.
pub const SETTLE_UPDATE_MS: u64 = 100;

/// FPGA Auto sweep: a forced record only after 2^26 clocks at 125 MHz (0.537 s) without a trigger
/// edge, + one auto tick (2^20 clocks, 8.4 ms). A flat input has no edges, so until then the
/// measure block holds the previous acquisition's results (Self-cal judged the user's trace).
pub const AUTO_TIMEOUT_MS: u64 = 550;
const _: () = assert!(
    AUTO_TIMEOUT_MS * (crate::measure::CLOCK_HZ as u64 / 1000) > (1 << 26) + (1 << 20),
    "a forced record comes within AUTO_TIMEOUT_MS"
);

/// Time (ms) from a start until the first measure update of an edge-less input (Self-cal's first
/// step at a point and its gain run wait it).
pub const FIRST_UPDATE_MS: u32 = (AUTO_TIMEOUT_MS + SETTLE_UPDATE_MS) as u32;

/// Time (ms) a pass waits after applying `s` before it reads the measure results.
pub fn settle_ms(s: &Setup) -> u32 {
    let record_ms = s.acq().record_ms();
    (SETTLE_RECORDS * record_ms.max(SETTLE_UPDATE_MS) + SETTLE_UPDATE_MS).min(u64::from(u32::MAX))
        as u32
}

/// Time (ms) after applying `s` until the measure results come from a record of `s` even on an
/// edge-less input: the first record comes only after the FPGA auto timeout, then the settle
/// records (an autoset pass on a flat input read the previous setup's results after `settle_ms`
/// alone, 400 ms < AUTO_TIMEOUT_MS).
pub fn fresh_ms(s: &Setup) -> u32 {
    settle_ms(s).saturating_add(AUTO_TIMEOUT_MS as u32)
}
