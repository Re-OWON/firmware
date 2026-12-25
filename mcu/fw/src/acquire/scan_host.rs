//! The phase scan's device side (phase::ScanHost of `fpgamap::phase::Choice`): the DWT time base of the scan waits and
//! the debugger-read scan log ring, read back by the console's PHASE LOG? (`Acquire::phase_log`).
//! The ring is built with debug-cmds only.
use super::Acquire;
use fpgamap::phase;

/// Scan log ring length: the last 42 records of a scan (the oldest drop; `PLOG` reports `from <first>`).
#[cfg(feature = "debug-cmds")]
pub const PHASE_LOG_LEN: usize = 42;
/// Per-lane scan log ring of the last scan (`Acquire::phase_log`): two statics, debugger-read, 252 B in total (the 256-record rings of 1536 B cost the stack margin). Entry: phase::log_entry; `PHASE_LOG_MS` = ms
/// since the scan start, u16 saturating (longest recorded scan 10363 ms). Main loop only (the scan).
#[cfg(feature = "debug-cmds")]
const _: () = assert!(size_of::<[u32; PHASE_LOG_LEN]>() + size_of::<[u16; PHASE_LOG_LEN]>() <= 256);
// static: debugger-read (42 x u32 = 168 B)
#[cfg(feature = "debug-cmds")]
static mut PHASE_LOG: [u32; PHASE_LOG_LEN] = [0; PHASE_LOG_LEN];
// static: debugger-read (42 x u16 = 84 B, saturating ms)
#[cfg(feature = "debug-cmds")]
static mut PHASE_LOG_MS: [u16; PHASE_LOG_LEN] = [0; PHASE_LOG_LEN];

/// The phase scan's time base and log ring on the device (phase::ScanHost): a poll = 10 us by the DWT
/// (asm::delay(1_200) from slow flash took ~30 us: 10_000 polls = 302 ms), ms = `CYCLES_PER_MS` cycles.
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
        // SAFETY: main loop only (the scan); PHASE_LOG, PHASE_LOG_MS are read by phase_log in the same loop.
        unsafe {
            (*core::ptr::addr_of_mut!(PHASE_LOG))[i] = entry;
            (*core::ptr::addr_of_mut!(PHASE_LOG_MS))[i] = u16::try_from(ms).unwrap_or(u16::MAX);
        }
    }
    #[cfg(not(feature = "debug-cmds"))]
    fn log(&self, _n: u32, _entry: u32, _ms: u32) {}
}

#[cfg(feature = "debug-cmds")]
impl Acquire {
    /// Record `n` of the last scan (0 = first): (phase, glitches > 0, negative lane a, lane b, ms); None if not kept.
    pub fn phase_log(&self, n: u32) -> Option<(u8, bool, u16, u16, u32)> {
        let count = self.engine.phase().log_count();
        if n >= count || count - n > PHASE_LOG_LEN as u32 {
            return None;
        }
        let i = n as usize % PHASE_LOG_LEN;
        // SAFETY: main loop only (PHASE_LOG, PHASE_LOG_MS are written by the scan in the same loop).
        let (e, ms) = unsafe {
            (
                (*core::ptr::addr_of!(PHASE_LOG))[i],
                u32::from((*core::ptr::addr_of!(PHASE_LOG_MS))[i]),
            )
        };
        let (p, g, a, b) = phase::log_fields(e);
        Some((p, g, a, b, ms))
    }
}
