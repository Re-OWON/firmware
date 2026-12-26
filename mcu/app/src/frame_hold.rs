//! FRAME? hold (row): the end line of FRAME? carries `lanes` = TakeRunner::shown_all_valid, which
//! is false while a Math run's lane-2 upload is owed (one lane-2 buffer; claim_lane2 clears it at
//! the run's first write, the upload of the run sets it). A dump served mid-run therefore reported
//! lanes 0. The request is held until the shown frame is complete, served at the first pass that
//! sees it valid (the fw calls `step` at the top of each console pass, before the take-run pass,
//! i.e. right after the pass that did the upload), and answered as before (lanes 0) after
//! `FRAME_HOLD_TIMEOUT_MS`. Other console commands are served meanwhile: the fw only counts the
//! waiting requests here. Pure logic (host tests in frame_hold_tests.rs); no reply-format change.

/// How long a FRAME? waits for a complete shown frame before it is answered with whatever is shown.
pub const FRAME_HOLD_TIMEOUT_MS: u32 = 200;

/// The most FRAME? requests held at once (a further one is served at once, out of order).
const MAX_WAITING: u8 = 8;

/// What the fw does with a FRAME? request / a waiting one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameHoldStep {
    /// Nothing is due (nothing waiting, or still waiting for the frame).
    Idle,
    /// Serve one FRAME? dump now.
    Serve,
}

/// The held FRAME? requests: how many, and since when (uptime ms of the oldest one's wait).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameHold {
    waiting: u8,
    since_ms: u32,
}

impl FrameHold {
    pub const fn new() -> Self {
        FrameHold { waiting: 0, since_ms: 0 }
    }

    /// A FRAME? line arrived at `now_ms`: `Serve` at once when the shown frame is complete and none
    /// waits before it (replies stay in request order), else the request is held.
    pub fn request(&mut self, now_ms: u32, shown_all_valid: bool) -> FrameHoldStep {
        if self.waiting == 0 && shown_all_valid {
            return FrameHoldStep::Serve;
        }
        if self.waiting >= MAX_WAITING {
            return FrameHoldStep::Serve; // no room to hold it: answered now, never lost
        }
        if self.waiting == 0 {
            self.since_ms = now_ms;
        }
        self.waiting += 1;
        FrameHoldStep::Idle
    }

    /// One console pass at `now_ms`: `Serve` for the oldest held request when the frame is complete
    /// or its wait ran out; the next held one then waits from `now_ms`.
    pub fn step(&mut self, now_ms: u32, shown_all_valid: bool) -> FrameHoldStep {
        if self.waiting == 0 {
            return FrameHoldStep::Idle;
        }
        if shown_all_valid || now_ms.wrapping_sub(self.since_ms) >= FRAME_HOLD_TIMEOUT_MS {
            self.waiting -= 1;
            self.since_ms = now_ms;
            return FrameHoldStep::Serve;
        }
        FrameHoldStep::Idle
    }

    /// True while a request waits.
    pub const fn waiting(&self) -> bool {
        self.waiting != 0
    }
}
