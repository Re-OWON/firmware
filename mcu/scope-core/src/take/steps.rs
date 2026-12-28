//! What a plan hands out and how the arena is shared: the arena owner, the purposes, the steps, the
//! plan errors and the PASS windows of a take.

use super::{ComputeStep, Lane, Window};
use crate::window::Mode;

/// Who holds the 16 KB arena (`arena_owner`): the fw's one ownership rule for its users (FFT pops +
/// compute, the kept read-0 codes, the RAW record, the borrowed REF words).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Nobody: a REF borrow may take it (between runs).
    Free,
    /// The active take run (its FFT pops or its kept read-0 codes).
    Run,
    /// A pending deferred FFT compute (its pops, then its compute steps between later runs).
    DeferredFft,
    /// The record of a RAW FFT run, read by raw_page until the next start.
    RawFft,
}

impl Owner {
    /// A REF borrow of the arena (fw TakeRunner::ref_arena): only while it is free; Err names the
    /// owner.
    pub const fn ref_borrow(self) -> Result<(), &'static str> {
        match self {
            Owner::Free => Ok(()),
            Owner::Run => Err("shadow run"),
            Owner::DeferredFft => Err("deferred FFT"),
            Owner::RawFft => Err("RAW FFT"),
        }
    }
}

/// The arena's owner. `run_active` = a take run is active; `deferred_pending` = a deferred FFT is
/// pending (loaded or still being popped); `raw_result` = the FFT state is a RAW run. A pending
/// deferred FFT wins over the run that carries or follows it (its data stays in the arena across
/// runs); a RAW state owns the arena only between runs (its own run fills it as Run, the next start
/// drops it).
pub const fn arena_owner(run_active: bool, deferred_pending: bool, raw_result: bool) -> Owner {
    if deferred_pending {
        Owner::DeferredFft
    } else if run_active {
        Owner::Run
    } else if raw_result {
        Owner::RawFft
    } else {
        Owner::Free
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Display,
    Measure,
    Fft,
    /// The decode read (`Config::decode`).
    Decode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Write `window` first; then CMD_TAKE, or CMD_REWINDOW when `rewindow` (every read after the
    /// run's first: the record is claimed already). The FPGA copies the window rows at these two
    /// commands only, so each read brings its own window and nothing is written back after the run.
    Take {
        purpose: Purpose,
        window: Window,
        read: u8,
        rewindow: bool,
    },
    /// Poll READY; the firmware calls `done` when it reads 1 (deadline + `abort` are the
    /// firmware's).
    WaitReady,
    /// Pop the points `first..first + count` of the window for every lane of `lanes` in one pass
    /// (at least one; two are CH1 and CH2): a FIFO word holds one point of each channel, in a
    /// SINGLE record two points of the one channel. `first` is even, so a step begins with a whole
    /// word.
    Pop {
        purpose: Purpose,
        lanes: [Option<Lane>; 2],
        first: u32,
        count: u16,
        read: u8,
    },
    /// One-read measure: feed Timing of `lane` with its read-0 codes `first..first + count` from
    /// the arena (no FIFO): the kept codes of a lane (`Plan::keeps_codes`) or the FFT input codes
    /// (`Plan::replays_fft_codes`).
    Replay {
        lane: Lane,
        first: u16,
        count: u16,
    },
    /// One FFT compute step of read `read`.
    Compute {
        read: u8,
        step: ComputeStep,
    },
    Release,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The FFT record must hold N samples from its start.
    DepthBelowFft,
    /// FFT source channel off.
    FftSourceOff,
}

/// Whole-record PASS window: first element = last - DEPTH + 0 = the record start; not the CSV full
/// mode, which starts 4 elements earlier.
/// A plain take of this window in hold reads the held record: its CRC equals that of the record
/// read in pages of `part_window`.
/// `len` above the 16-bit win_len row is written as 0xFFFF: the pops come from the plan, the stream
/// is unbounded (the fetch does not stop at the end of the window).
pub const fn record_window(len: u32) -> Window {
    part_window(0, len)
}

/// PASS window of `len` samples from sample `start` of the record (`record_window` = from 0): the
/// valid part of a roll record (`Plan::set_partial`) or the newest N samples of an FFT.
pub const fn part_window(start: u32, len: u32) -> Window {
    Window::new(Mode::Pass, start as i32, if len > 0xFFFF { 0xFFFF } else { len as u16 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner table over all 8 inputs (run, deferred, raw FFT); a REF borrow only while the
    /// arena is free.
    #[test]
    fn arena_owner_table() {
        use Owner::*;
        let rows = [
            (false, false, false, Free),
            (true, false, false, Run),
            (false, true, false, DeferredFft),
            (true, true, false, DeferredFft),
            (false, false, true, RawFft),
            (true, false, true, Run),
            (false, true, true, DeferredFft),
            (true, true, true, DeferredFft),
        ];
        for (run, deferred, raw, want) in rows {
            let owner = arena_owner(run, deferred, raw);
            assert_eq!(owner, want, "{run} {deferred} {raw}");
            assert_eq!(owner.ref_borrow().is_ok(), owner == Free, "{owner:?}");
        }
    }
}
