//! The FFT pacer of the take loop: the age of the last FFT result and when it is overdue.

/// How the take loop computes the FFT of an 8K take (`SHADOW DEFER 0|1|2`). In both deferred
/// modes the next run starts over the pending compute and its FFT pops wait for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DeferMode {
    /// In the plan of the run.
    Off = 0,
    /// Deferred, a compute step in every pass.
    Wanted = 1,
    /// Deferred, a compute step in every pass only when the FFT is overdue.
    Overdue = 2,
}

impl DeferMode {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// The mode with this number.
    pub const fn of(n: u8) -> Option<DeferMode> {
        match n {
            0 => Some(DeferMode::Off),
            1 => Some(DeferMode::Wanted),
            2 => Some(DeferMode::Overdue),
            _ => None,
        }
    }
}

/// FFT pacing of the take loop (the FFT rate follows the display refresh rate): every loop run of
/// an FFT config carries the FFT take, so each shown frame has its own spectrum and the FFT rate =
/// the run rate; the FFT's cost lowers both together. A run skips the take only for another read
/// that cannot share it (the decode read: fpgamap::take_run::RunReads::may_keep). The pacer keeps
/// the age of the last result for the compute burst of `DeferMode::Overdue` (`overdue`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FftPacer {
    /// Run time since the last finished FFT run (saturating).
    since_fft_ms: u32,
}

impl FftPacer {
    /// The FFT result is overdue past this age (a failed or skipped take; `DeferMode::Overdue`
    /// then bursts).
    pub const MAX_AGE_MS: u32 = 500;

    pub const fn new() -> Self {
        FftPacer { since_fft_ms: 0 }
    }

    /// Once per loop pass: whether the loop had an FFT take at the last pass (`was_on`) and has one
    /// now (`on`: its mode's or the FFT view's, fft::view_take). An off -> on edge (`FFT 1`,
    /// `SHADOW LOOP FFT ..`) restarts the pacing: the age of an earlier FFT config is not this
    /// one's. The caller keeps `was_on` (fw: a static, not a pacer field: a pacer field would sit
    /// in the fast-flash main loop).
    pub fn take_switched(&mut self, was_on: bool, on: bool) {
        if on && !was_on {
            *self = FftPacer::new();
        }
    }

    /// The FFT result is older than MAX_AGE_MS (`DeferMode::Overdue`: a deferred compute runs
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

#[cfg(test)]
mod tests {
    use super::*;

    /// overdue (deferred compute, mode 2 burst): the age of the last finished FFT run only; runs
    /// without a finished FFT (failed, or skipped for a decode read) add their time.
    #[test]
    fn fft_pacer_overdue_is_the_result_age() {
        let mut p = FftPacer::new();
        assert!(!p.overdue());
        for _ in 0..14 {
            p.ran(35, false);
        }
        assert!(!p.overdue());
        p.ran(35, false);
        assert!(p.overdue());
        p.ran(80, true);
        assert!(!p.overdue());
        p.ran(u32::MAX, false);
        p.ran(u32::MAX, false);
        p.ran(2, false); // wrapping_add would be back at 0 here
        assert!(p.overdue(), "saturating");
    }

    /// The FFT view goes off and on again (`FFT 0`, `FFT 1`): the on edge restarts the pacing (the
    /// age of the last FFT result is dropped); staying on or going off leaves the pacer as it is.
    #[test]
    fn fft_pacer_take_on_edge_restarts_the_age() {
        let mut p = FftPacer::new();
        p.take_switched(false, true);
        p.ran(600, false);
        p.take_switched(true, true);
        assert!(p.overdue(), "staying on keeps the age");
        p.take_switched(true, false);
        assert!(p.overdue(), "off: the pacer is left as it is (no loop run is paced)");
        p.take_switched(false, true);
        assert!(!p.overdue(), "not overdue after the on edge");
    }
}
