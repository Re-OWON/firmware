//! The DMM session: chip link state, the last frame, local hold, the SCPI range goal and the sequencing that drives
//! them (`enter` / `leave` / `start_timeout` / `frame` / `goal_step`), and the chip plan slot (`queue` / `next_plan`:
//! one queued plan, held back while the leave plan runs). The firmware owns the chip link (USART, switch lines, plan
//! timing) and runs the plans these calls return; `ui::dmm_screen` draws a `Session` and maps keys to
//! plans; the SCPI model (`:DMM:...`) reads and steers the same `Session`.

use crate::{Plan, Reading, State, Stats, Target, Variant};
use scope_core::file_result::FileResult;

/// Chip link after the DMM mode entry (`crate::mode_plan`). The entry has no answer handshake (0xBB
/// / 0xEE answer only the 0xCC start), so the first frame is the only sign of life; what the meter
/// shows is `Meter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not in DMM mode.
    Off,
    /// Entry plan running / no frame yet.
    Starting,
    /// No frame in time after the entry plan. A later frame recovers.
    Failed,
    /// Frames arrive.
    Running,
}

/// What the DMM screen and `:DMM:MEAS?` show: from the link and the frames since the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter {
    /// Not in DMM mode.
    Off,
    /// No frame since the entry yet.
    Starting,
    /// No frame in time since the entry.
    Failed,
    /// Frames arrive but the latest one measures nothing (`Reading::measuring`, e.g. the start state
    /// 30 00 00 00 00 20 00): shown as text, never as a value.
    Streaming,
    /// The measuring reading on show (the latest one, or the held one: `Session::shown`).
    Measuring(Reading),
}

/// The one-line note of the DMM page (refused key, link error, log start / end). The texts are the
/// ui's (`ui::dmm_screen::note_text`); the session only says which note it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// An entry without any frame in time (`Session::start_timeout`).
    StartFailed,
    /// A range goal that gave up (`Session::goal_step`).
    RangeNotReached,
    /// RANGE on an input without range steps.
    NoRangeSteps,
    /// REL on a function it does not serve, or while held.
    RelRefused,
    /// Down while the statistics are off.
    StatsOff,
    /// Run/Stop with nothing to hold.
    NoReadingToHold,
    /// A log started (Save > File F4 Start).
    Logging,
    /// A running log was told to stop.
    Stopping,
    /// A log stop or start with nothing to log.
    NoLogHere,
    /// A log start refused, or a log ended: how (the file result's word).
    File(FileResult),
}

/// DMM session state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    link: Link,
    /// Last decoded frame (drives the plans: the chip's own function / input).
    last: Option<Reading>,
    /// Local display hold: the shown reading stays `shown` while set.
    hold: bool,
    shown: Option<Reading>,
    /// The latest frame that measured (the page without a value names its function,
    /// `Session::last_function`). Reset by `enter` only (`restart_after_reload` keeps it); `leave`
    /// keeps it. Not read by `state()`, the plans or the soft keys.
    last_measuring: Option<Reading>,
    variant: Variant,
    /// One-line note (refused key, link error); cleared by the next key.
    note: Option<Note>,
    /// Frames received since the start (link activity on the screen).
    frames: u32,
    /// `:DMM:RANGe <name>`: the manual range asked for, reached frame by frame (`goal_step`).
    range_goal: Option<RangeGoal>,
    /// The chip plan waiting for the link (a DMM key, an SCPI set, the automatic RANGE press): `queue`, `next_plan`.
    plan: Option<Plan>,
    /// The leave plan runs on the link (`leave_running`); the link closes when it is done (`close_due`).
    leaving: bool,
    /// Min / Max / Average of the measuring frames (`Stats`; off until the Return key).
    stats: Stats,
    /// The function and range the user had set before the chip lost its power (`restart_after_reload`): applied by the
    /// first measuring frame of the new start.
    resume: Option<Resume>,
    /// Range-0 frames to skip after an automatic RANGE press was handed out (`frame`): the frames
    /// that arrive while the press runs show the old range and must not queue a second press.
    kick_wait: u8,
}

/// What `restart_after_reload` keeps across the new start: the target function / input and the manual range (None = auto).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resume {
    target: Target,
    range: Option<u8>,
}

/// A manual range reached by RANGE presses, closed loop on the frames (own design; the chip's press
/// counts per range are unknown): press while the frame shows auto range or another range index,
/// then wait `wait` frames for the chip to show the result; give up after `presses`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeGoal {
    /// Range name index (Reading::range_index).
    pub index: u8,
    pub presses: u8,
    pub wait: u8,
}

/// Frames skipped after a press / an input switch before the next look (the chip's frame after the key).
pub const GOAL_SETTLE_FRAMES: u8 = 2;
/// Frames before the first look of a range goal that follows an input or function switch (the
/// switch pattern resets the chip's range: twice the settle of a key press).
pub const SWITCH_SETTLE_FRAMES: u8 = 2 * GOAL_SETTLE_FRAMES;
/// Presses before giving up: auto -> manual, then up to the 7 Ohm ranges once around.
pub const GOAL_PRESSES: u8 = 10;

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// The session with its statistics cleared: what is left of it when the statistics are kept as a change key (the
    /// screen's `Drawn`).
    pub fn without_stats(&self) -> Session {
        Session { stats: Stats::new(), ..*self }
    }

    pub const fn new() -> Self {
        Session {
            link: Link::Off,
            last: None,
            hold: false,
            shown: None,
            last_measuring: None,
            variant: Variant { count2400: false, cap_20mf: false },
            note: None,
            frames: 0,
            range_goal: None,
            plan: None,
            leaving: false,
            stats: Stats::new(),
            resume: None,
            kick_wait: 0,
        }
    }

    /// REL shown / reported: the chip's frame flag (b7 bit 6) only. No app-kept
    /// REL state until the unit check(d) shows whether a REL press changes the reading on this chip.
    pub fn rel_active(&self) -> bool {
        self.last.is_some_and(|r| r.rel)
    }

    /// The chip takes keys: it sent a frame since the entry (keys, SCPI sets and queries).
    pub fn chip_up(&self) -> bool {
        self.link != Link::Off && self.frames > 0
    }

    /// What the screen / `:DMM:MEAS?` show.
    pub fn meter(&self) -> Meter {
        match (self.link, self.shown) {
            (Link::Off, _) => Meter::Off,
            (_, Some(r)) => Meter::Measuring(r),
            _ if self.frames > 0 => Meter::Streaming,
            (Link::Failed, _) => Meter::Failed,
            (Link::Starting | Link::Running, _) => Meter::Starting,
        }
    }

    pub fn link(&self) -> Link {
        self.link
    }

    /// The last decoded frame, measuring or not.
    pub fn last(&self) -> Option<Reading> {
        self.last
    }

    /// The local display hold is on.
    pub fn hold(&self) -> bool {
        self.hold
    }

    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// The link state set directly (a test of the screen, no frame needed).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_link(&mut self, link: Link) {
        self.link = link;
    }

    /// Frames received, set directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_frames(&mut self, frames: u32) {
        self.frames = frames;
    }

    /// The last frame set directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_last(&mut self, last: Option<Reading>) {
        self.last = last;
    }

    /// The model's variant, from the unit's identity (`enter` keeps it).
    pub fn set_variant(&mut self, variant: Variant) {
        self.variant = variant;
    }

    /// The note line of the page (None = none).
    pub fn note(&self) -> Option<Note> {
        self.note
    }

    /// Show `note` on the note line.
    pub fn set_note(&mut self, note: Note) {
        self.note = Some(note);
    }

    /// Frames received since the entry.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// The manual range an SCPI set asked for, while it is being reached.
    pub fn range_goal(&self) -> Option<RangeGoal> {
        self.range_goal
    }

    pub fn set_range_goal(&mut self, goal: Option<RangeGoal>) {
        self.range_goal = goal;
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Return key: Min / Max / Average on / off.
    pub fn stats_toggle(&mut self) {
        self.stats.toggle();
    }

    /// Down key: restart Min / Max / Average.
    pub fn stats_reset(&mut self) {
        self.stats.reset();
    }

    /// A DMM key or an SCPI set ends the note line and an SCPI range goal.
    pub fn key_pressed(&mut self) {
        self.note = None;
        self.range_goal = None;
    }

    /// Chip function + input of the last frame.
    pub fn state(&self) -> Option<State> {
        self.last.and_then(|r| r.state())
    }

    /// Entering DMM mode: the mode key plan (power on, 500 ms, 0xEE, pattern 0 = DCV); no 0xCC.
    /// Drops a queued plan and a running leave.
    pub fn enter(&mut self) -> Plan {
        *self = Session { variant: self.variant, link: Link::Starting, ..Session::new() };
        crate::mode_plan()
    }

    /// The chip lost its power (an FPGA reload resets the power bit): the start plan again, and the first measuring frame of
    /// the new start brings the chip back to the function, input and manual range the user had set (not to the plan's
    /// DCV). None = DMM mode is not entered (no link, no plan). Without a measuring frame before, the chip simply starts
    /// as an entry does.
    pub fn restart_after_reload(&mut self) -> Option<Plan> {
        if self.link == Link::Off {
            return None;
        }
        let range = self.range_goal.map(|g| g.index);
        let resume = self.last_measuring.and_then(|r| {
            let s = r.state()?;
            let range = range.or_else(|| (!r.auto).then(|| r.range_index(self.variant)));
            Some(Resume { target: Target { func: s.func, low: s.input.is_low() }, range })
        });
        // what the user set on this side stays (`enter` less): the hold with its reading, the
        // statistics, the last measuring frame (a second reload before the first frame of the new
        // start still finds the function and range)
        self.shown = self.shown.filter(|_| self.hold);
        self.link = Link::Starting;
        (self.last, self.note, self.frames) = (None, None, 0);
        (self.range_goal, self.plan, self.leaving) = (None, None, false);
        self.kick_wait = 0;
        self.resume = resume;
        let plan = crate::mode_plan();
        Some(plan)
    }

    /// The first measuring frame after `restart_after_reload`: the plan to the kept function, and the kept manual range as
    /// the goal (pressed after the function change settled).
    fn resume_step(&mut self, r: &Reading) -> Option<Plan> {
        let res = self.resume.take()?;
        let plan = crate::plan_to(r.state(), res.target);
        let moved = !plan.steps().is_empty();
        self.range_goal = res.range.map(|index| RangeGoal {
            index,
            presses: GOAL_PRESSES,
            wait: if moved { GOAL_SETTLE_FRAMES } else { 0 },
        });
        if moved { Some(plan) } else { self.goal_step(r) }
    }

    /// Leaving DMM mode: the same mode key plan; the chip stays powered. Drops a queued plan; the
    /// fw reports whether the link took the plan (`leave_running`).
    pub fn leave(&mut self) -> Plan {
        self.link = Link::Off;
        self.plan = None;
        crate::mode_plan()
    }

    /// The link took (true) or refused (false) the `leave` plan: while it runs, no queued plan starts.
    pub fn leave_running(&mut self, running: bool) {
        self.leaving = running;
    }

    /// The leave plan is done (the link is idle): true once = the fw closes the link (receive ring off).
    pub fn close_due(&mut self, link_busy: bool) -> bool {
        let due = self.leaving && !link_busy;
        if due {
            self.leaving = false;
        }
        due
    }

    /// A DMM key / an SCPI set asks for chip steps: the plan replaces a queued one.
    pub fn queue(&mut self, p: Plan) {
        self.plan = Some(p);
    }

    /// The queued plan (not taken); read by the host tests of dmm and app.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queued(&self) -> Option<Plan> {
        self.plan
    }

    /// Drop the queued plan (`*RST` in the SCPI copy, where a `:DMM` set of the message queued it).
    pub fn drop_plan(&mut self) {
        self.plan = None;
    }

    /// The plan the idle link runs now (taken from the slot); none while the link is busy or the leave plan runs.
    pub fn next_plan(&mut self, link_busy: bool) -> Option<Plan> {
        if self.leaving || link_busy {
            return None;
        }
        self.plan.take()
    }

    /// One frame from the link (`frame`): its automatic RANGE press is queued unless a plan already waits.
    pub fn frame_in(&mut self, payload: &[u8]) {
        if let Some(kick) = self.frame(payload) {
            if self.plan.is_none() {
                self.plan = Some(kick);
            }
        }
    }

    /// The session copy an SCPI message reads and steers (fw scpi_link): no plan queued in it yet.
    pub fn remote_copy(&self) -> Session {
        Session { plan: None, ..*self }
    }

    /// The SCPI copy back after a message that changed the DMM: its state, and its plan replaces a queued one (as a
    /// DMM key does); without a plan the queued one stays. The leave state stays the link's.
    pub fn remote_apply(&mut self, remote: Session) {
        *self = Session { plan: remote.plan.or(self.plan), leaving: self.leaving, ..remote };
    }

    /// No frame in time after the entry plan (fw `START_TIMEOUT_MS`).
    pub fn start_timeout(&mut self) {
        if self.link == Link::Starting {
            self.link = Link::Failed;
            self.note = Some(Note::StartFailed);
        }
    }

    /// One frame payload. Returns the automatic RANGE press (mV / mA input left at range 0) when one is due.
    /// A frame sets `Link::Running` (out of Starting / Failed); while the link is Off it does nothing.
    /// A frame that measures nothing (`Reading::measuring`) shows no value and triggers no press.
    pub fn frame(&mut self, payload: &[u8]) -> Option<Plan> {
        if self.link == Link::Off {
            return None; // no entry yet or left: no statistics, no press queued (APP-181)
        }
        let r = crate::decode(payload)?;
        self.frames = self.frames.wrapping_add(1);
        self.link = Link::Running;
        if matches!(self.note, Some(Note::StartFailed)) {
            self.note = None;
        }
        self.last = Some(r);
        if r.measuring() {
            self.last_measuring = Some(r);
        }
        if !self.hold {
            self.shown = r.measuring().then_some(r);
        }
        self.stats.add(&r, self.variant);
        if !r.measuring() {
            return None;
        }
        if self.resume.is_some() {
            return self.resume_step(&r);
        }
        if r.range_kick() {
            if self.kick_wait > 0 {
                self.kick_wait -= 1;
                return None;
            }
            self.kick_wait = SWITCH_SETTLE_FRAMES;
            return Some(crate::kick_plan());
        }
        self.kick_wait = 0;
        self.goal_step(&r)
    }

    /// The next RANGE press toward `range_goal` (None: waiting, reached, given up, or no goal).
    pub fn goal_step(&mut self, r: &Reading) -> Option<Plan> {
        let g = self.range_goal.as_mut()?;
        if g.wait > 0 {
            g.wait -= 1;
            return None;
        }
        if !r.auto && r.range_index(self.variant) == g.index {
            self.range_goal = None;
            return None;
        }
        let plan = crate::range_plan(r.state()).filter(|_| g.presses > 0);
        match plan {
            Some(_) => {
                g.presses -= 1;
                g.wait = GOAL_SETTLE_FRAMES;
            }
            None => {
                self.range_goal = None;
                self.note = Some(Note::RangeNotReached);
            }
        }
        plan
    }

    /// Display hold (C9, local): released = the latest reading shows again (none when it measures nothing).
    pub fn set_hold(&mut self, on: bool) {
        self.hold = on;
        if !on {
            self.shown = self.last.filter(Reading::measuring);
        }
    }

    /// The reading on the screen (frozen while held).
    pub fn shown(&self) -> Option<Reading> {
        self.shown
    }

    /// The function the page without a value names: the latest measuring frame, offered only while the latest frame
    /// (which measures nothing) is on the same input; another input (or a frame without one) offers nothing.
    pub fn last_function(&self) -> Option<Reading> {
        let m = self.last_measuring?;
        (self.last?.input == m.input).then_some(m)
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
