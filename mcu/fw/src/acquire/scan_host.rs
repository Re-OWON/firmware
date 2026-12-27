//! The phase scan's device side (phase::ScanHost of `fpgamap::phase::Choice`): the DWT time base of
//! the scan waits and the debugger-read scan log ring, read back by the console's PHASE LOG?
//! (`Acquire::phase_log`). The ring is built with debug-cmds only.
use super::Acquire;
use fpgamap::phase;

/// Scan log ring length: the last 42 records of a scan (the oldest drop; `PLOG` reports
/// `from <first>`).
#[cfg(feature = "debug-cmds")]
pub const PHASE_LOG_LEN: usize = 42;
/// Per-lane scan log ring of the last scan (`Acquire::phase_log`), 252 B: a field of the staging
/// static (`pass::state::scan_log`), so the RAM loader's image may overwrite it; `RAMLOAD` drops
/// the log first (`Acquire::forget_phase_log`). Main loop only (the scan).
#[cfg(feature = "debug-cmds")]
pub(crate) struct ScanLog {
    /// `phase::log_entry` of each record.
    entries: [u32; PHASE_LOG_LEN],
    /// ms since the scan start, saturating (longest recorded scan 10363 ms).
    ms: [u16; PHASE_LOG_LEN],
}
#[cfg(feature = "debug-cmds")]
impl ScanLog {
    pub(crate) const EMPTY: Self = ScanLog { entries: [0; PHASE_LOG_LEN], ms: [0; PHASE_LOG_LEN] };
}
#[cfg(feature = "debug-cmds")]
const _: () = assert!(size_of::<ScanLog>() <= 256);

/// The phase scan's time base and log ring on the device (phase::ScanHost): a poll = 10 us by the
/// DWT (asm::delay(1_200) from slow flash took ~30 us: 10_000 polls = 302 ms), ms = `CYCLES_PER_MS`
/// cycles.
pub(super) struct ClockScanHost(pub(super) crate::clock::Clock);
impl phase::ScanHost for ClockScanHost {
    fn poll(&self) {
        self.0.wait_us(10);
    }
    fn kick(&self) {
        self.0.kick();
    }
    fn stamp(&self) -> u32 {
        self.0.now_cycles()
    }
    fn ms_since(&self, t0: u32) -> u32 {
        self.0.us_since(t0) / 1000
    }
    #[cfg(feature = "debug-cmds")]
    fn log(&self, n: u32, entry: u32, ms: u32) {
        let i = n as usize % PHASE_LOG_LEN;
        let log = crate::pass::state::scan_log();
        // SAFETY: main loop only (the scan); `phase_log` reads in the same loop, and no scan runs
        // while the RAM loader stages (`pass_take_run`).
        unsafe {
            (*log).entries[i] = entry;
            (*log).ms[i] = u16::try_from(ms).unwrap_or(u16::MAX);
        }
    }
    #[cfg(not(feature = "debug-cmds"))]
    fn log(&self, _n: u32, _entry: u32, _ms: u32) {}
}

#[cfg(feature = "debug-cmds")]
impl Acquire {
    /// Record `n` of the last scan (0 = first) and its ms since the scan start; None if not kept.
    pub fn phase_log(&self, n: u32) -> Option<(phase::LogRecord, u32)> {
        let count = self.engine.phase().log_count();
        if n >= count || count - n > PHASE_LOG_LEN as u32 {
            return None;
        }
        let i = n as usize % PHASE_LOG_LEN;
        let log = crate::pass::state::scan_log();
        // SAFETY: main loop only (the scan writes in the same loop).
        let (e, ms) = unsafe { ((*log).entries[i], u32::from((*log).ms[i])) };
        Some((phase::log_fields(e), ms))
    }

    /// The RAM loader takes the log's memory: no record of the last scan is reported any more.
    pub fn forget_phase_log(&mut self) {
        self.engine.phase_mut().forget_log();
    }
}
