//! The FFT pacer of the shadow loop: the age of the last FFT result and when it is overdue.

/// FFT pacing of the shadow loop (the FFT rate follows the display refresh rate): every loop run of
/// an FFT config carries the FFT take, so each shown frame has its own spectrum and the FFT rate =
/// the run rate; the FFT's cost lowers both together. (Earlier, a debt of run time over a 50 ms
/// trace period held the trace at 20/s and gave the FFT the rest: 1 take per 3 runs at 8K, one per
/// MAX_AGE_MS at 16K or a slow timebase.) A run skips the take only for another read that cannot
/// share it (the decode read: app::shadow_loop::may_keep). The pacer keeps the age of the last
/// result for the deferred compute's mode 2 burst (`overdue`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FftPacer {
    /// Run time since the last finished FFT run (saturating).
    since_fft_ms: u32,
}

impl FftPacer {
    /// The FFT result is overdue past this age (a failed or skipped take; deferred compute mode 2
    /// then bursts).
    pub const MAX_AGE_MS: u32 = 500;

    pub const fn new() -> Self {
        FftPacer { since_fft_ms: 0 }
    }

    /// Once per loop pass: whether the loop had an FFT take at the last pass (`was_on`) and has one
    /// now (`on`: its mode's or the FFT view's, fft::view_take). An off -> on edge (`FFT 1`,
    /// `SHADOW LOOP FFT ..`) restarts the pacing (NB fft): the age of an earlier FFT config is not
    /// this one's. The caller keeps `was_on` (fw: a static, not a pacer field: main grew 3.5 KB
    /// with one more pacer field, fast-flash margin negative).
    pub fn take_switched(&mut self, was_on: bool, on: bool) {
        if on && !was_on {
            *self = FftPacer::new();
        }
    }

    /// The next run carries the FFT take: every run (see the type).
    pub fn want_fft(&self) -> bool {
        true
    }

    /// The FFT result is older than MAX_AGE_MS (deferred compute, mode 2: a deferred compute runs
    /// back to back inside an active run only then).
    pub fn overdue(&self) -> bool {
        self.since_fft_ms >= Self::MAX_AGE_MS
    }

    /// A run ended (ok or failed) after `run_ms`; `fft_done` = it carried the FFT take AND finished
    /// (a failed FFT run leaves no result to keep).
    pub fn ran(&mut self, run_ms: u32, fft_done: bool) {
        self.since_fft_ms = if fft_done { 0 } else { self.since_fft_ms.saturating_add(run_ms) };
    }
}
