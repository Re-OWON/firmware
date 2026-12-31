//! The DMM session: chip link state, the last frame, local hold, the SCPI range goal and the
//! sequencing that drives them (`enter` / `leave` / `chip_silent` / `frame` / `goal_step`), and
//! the chip plan slot (`queue` / `next_plan`: one queued plan, held back while the leave plan runs;
//! panel keys join theirs, the sets of `:DMM` theirs, `queue_set`). The firmware owns the chip link
//! (USART, switch lines, plan timing) and runs the plans these calls return; `ui::dmm_screen` draws
//! a `Session` and maps keys to plans; the SCPI model (`:DMM:...`) steers the same `Session`.

use crate::{Plan, Reading, State, Stats, Step, Target};
use scope_core::file_result::FileResult;
use scope_core::model::CapTop;

/// Chip link after the DMM mode entry (`crate::mode_plan`). The entry has no answer handshake (0xBB
/// / 0xEE answer only the 0xCC start), so the first frame is the only sign of life; what the meter
/// shows is `Meter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not in DMM mode.
    Off,
    /// Entry plan running / no frame yet.
    Starting,
    /// No frame in time: after the entry plan, or since the last one (`Session::chip_silent`). A
    /// later frame recovers.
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
    /// No frame in time (`Link::Failed`) and no held reading.
    Failed,
    /// Frames arrive but the latest one measures nothing (`Reading::measuring`, e.g. the start
    /// state 30 00 00 00 00 20 00): shown as text, never as a value.
    Streaming,
    /// The measuring reading on show (the latest one, or the held one: `Session::shown`).
    Measuring(Reading),
}

/// The one-line note of the DMM page (refused key, link error, log start / end). The texts are the
/// ui's (`ui::dmm_screen::note_text`); the session only says which note it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// The chip sends no frames (`Session::chip_silent`).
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
    /// A decode log start refused: Decode is off.
    DecodeOff,
    /// A decode log start refused: the decode cannot read the record (the bus row says why).
    NoDecode,
    /// A decode log start refused: the record is stopped.
    Stopped,
    /// A decode log start refused: the picture rolls.
    Rolls,
    /// A log start refused, or a log ended: how (the file result's word).
    File(FileResult),
}

/// DMM session state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    link: Link,
    /// The highest capacitance range of this scope's model (`set_cap_top`).
    cap_top: CapTop,
    /// Last decoded frame (drives the plans: the chip's own function / input).
    last: Option<Reading>,
    /// Local display hold: the shown reading stays `shown` while set.
    hold: bool,
    shown: Option<Reading>,
    /// The latest frame that measured (the page without a value names its function,
    /// `Session::last_function`). Reset by `enter` only (`restart_after_reload` keeps it); `leave`
    /// keeps it. Not read by `state()`, the plans or the soft keys.
    last_measuring: Option<Reading>,
    /// One-line note (refused key, link error); cleared by the next key.
    note: Option<Note>,
    /// Frames received since the start (link activity on the screen).
    frames: u32,
    /// `:DMM:RANGe <name>`: the manual range asked for, reached frame by frame (`goal_step`).
    range_goal: Option<RangeGoal>,
    /// The chip plan waiting for the link (a DMM key, an SCPI set, the automatic RANGE press):
    /// `queue`, `next_plan`.
    plan: Option<Plan>,
    /// The leave plan runs on the link (`leave_running`); the link closes when it is done
    /// (`close_due`).
    leaving: bool,
    /// Min / Max / Average of the measuring frames (`Stats`; off until the Return key).
    stats: Stats,
    /// The function and range the user had set before the chip lost its power
    /// (`restart_after_reload`): applied by the first measuring frame of the new start.
    resume: Option<Resume>,
    /// Range-0 frames to skip after an automatic RANGE press was handed out (`frame`): the frames
    /// that arrive while the press runs show the old range and must not queue a second press.
    kick_wait: u8,
    /// What the keys of the `:DMM` sets lead to; None = the frames alone tell (a panel key, a
    /// start).
    asked: Option<Asked>,
}

/// The chip keys of the `:DMM` sets on their way: queued, on the link, or sent with frames that may
/// still show the state before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asked {
    /// The function and input they lead to; None = no set switched them.
    state: Option<SetAsk<State>>,
    /// The link runs a plan.
    sending: bool,
    /// The waiting plan is that of a panel key, not of the sets.
    key_waits: bool,
    /// REL and auto range as the sets asked for them; None = no set did.
    rel: Option<FlagAsk>,
    auto: Option<FlagAsk>,
}

/// A chip state a `:DMM` set asked for (a function and input, a chip flag): it counts until a frame
/// behind its own keys shows it. A press the chip refused is never shown: `SET_END_FRAMES` frames
/// end it, then the frames tell again. REL is a toggle: a set sent again before a frame shows the
/// first must not press twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SetAsk<T> {
    to: T,
    keys: SetKeys,
    /// Frames behind the keys that may show `to` from before them (`SET_LAG_FRAMES`, else 0).
    lag: u8,
    /// Frames behind the keys until the ask ends without being shown; 0 = settled.
    left: u8,
}

type FlagAsk = SetAsk<bool>;

/// How far the keys of one `SetAsk` are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetKeys {
    Queued,
    OnLink,
    Sent,
}

impl<T: Copy + PartialEq> SetAsk<T> {
    fn queued(to: T) -> SetAsk<T> {
        SetAsk { to, keys: SetKeys::Queued, lag: 0, left: SET_END_FRAMES }
    }

    /// An ask behind `before`. Where the chip shows `to` already and `before` leads away from it,
    /// the frames show `to`, the state between and `to` again: the first ones do not settle it.
    fn behind(to: T, before: Option<SetAsk<T>>, shown: Option<T>) -> SetAsk<T> {
        let returns =
            before.is_some_and(|b| b.counts() && (b.lag > 0 || (b.to != to && shown == Some(to))));
        SetAsk { lag: if returns { SET_LAG_FRAMES } else { 0 }, ..SetAsk::queued(to) }
    }

    fn counts(&self) -> bool {
        self.left > 0
    }

    /// The idle link takes the waiting plan (`starts`) or finds none.
    fn link_idle(&mut self, starts: bool) {
        self.keys = match self.keys {
            SetKeys::Queued if starts => SetKeys::OnLink,
            SetKeys::OnLink => SetKeys::Sent,
            keys => keys,
        };
    }

    /// A frame arrived; `shown` = it shows `to`.
    fn frame_in(&mut self, shown: bool) {
        if self.keys == SetKeys::Sent {
            self.left = if shown && self.lag == 0 { 0 } else { self.left.saturating_sub(1) };
            self.lag = self.lag.saturating_sub(1);
        }
    }

    /// A panel key replaces the waiting plan: keys the link never took ask for nothing. Those it
    /// took (`sending`: it runs a plan of the sets) still count, but the key may lead elsewhere:
    /// only for the time the chip needs to show them.
    fn behind_a_key(self, sending: bool) -> Option<SetAsk<T>> {
        let keys = match self.keys {
            SetKeys::Queued if sending => SetKeys::OnLink,
            SetKeys::Queued => return None,
            keys => keys,
        };
        Some(SetAsk { keys, left: self.left.min(SET_LAG_FRAMES), ..self })
    }
}

/// `p` behind the steps that wait; an input switch replaces them: it resets all they set. None = no
/// room for both.
fn joined(waiting: Option<Plan>, p: Plan) -> Option<Plan> {
    let restarts = matches!(p.steps().first(), Some(Step::Pattern(_)));
    match waiting.filter(|_| !restarts) {
        Some(waiting) => waiting.then(&p),
        None => Some(p),
    }
}

/// The function has manual ranges on its input: not mV / mA, continuity and diode.
fn has_ranges(s: State) -> bool {
    !s.input.is_low() && !matches!(s.func, crate::Func::Cont | crate::Func::Diode)
}

impl Asked {
    fn link_idle(&mut self, starts: bool) {
        (self.sending, self.key_waits) = (starts, false);
        if let Some(s) = &mut self.state {
            s.link_idle(starts);
        }
        for flag in [&mut self.rel, &mut self.auto].into_iter().flatten() {
            flag.link_idle(starts);
        }
    }

    /// A frame arrived. Until it shows the function asked for, its flags are those of the old one.
    fn frame_in(&mut self, r: &Reading) {
        if let Some(s) = &mut self.state {
            s.frame_in(r.state() == Some(s.to));
        }
        let tells = r.measuring() && !self.state.is_some_and(|s| s.counts());
        if let Some(rel) = &mut self.rel {
            rel.frame_in(tells && r.rel == rel.to);
        }
        if let Some(auto) = &mut self.auto {
            // a function or input with one range need not show auto range
            auto.frame_in(tells && (r.auto == auto.to || !r.state().is_some_and(has_ranges)));
        }
    }

    /// What still counts once a panel key replaced the waiting plan.
    fn behind_a_key(self) -> Option<Asked> {
        let state = self.state.and_then(|s| s.behind_a_key(self.sending));
        let [rel, auto] =
            [self.rel, self.auto].map(|f| f.and_then(|f| f.behind_a_key(self.sending)));
        let any = state.is_some() || rel.is_some() || auto.is_some();
        any.then_some(Asked { state, sending: self.sending, key_waits: true, rel, auto })
    }
}

/// What `restart_after_reload` keeps across the new start: the target function / input and the
/// manual range (None = auto).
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

/// Frames skipped after a press / an input switch before the next look (the chip's frame after the
/// key).
pub const GOAL_SETTLE_FRAMES: u8 = 2;
/// Frames before the first look of a range goal that follows an input or function switch (the
/// switch pattern resets the chip's range: twice the settle of a key press).
pub const SWITCH_SETTLE_FRAMES: u8 = 2 * GOAL_SETTLE_FRAMES;
/// Frames behind the keys of a `:DMM` set that end an ask the chip never shows (a refused key):
/// 0.66 s at a frame every 33 ms.
pub const SET_END_FRAMES: u8 = 20;
/// Frames behind its keys in which the chip may still show the state from before them: 0.26 s at a
/// frame every 33 ms.
const SET_LAG_FRAMES: u8 = 8;
/// Presses before giving up: auto -> manual, then up to the 7 Ohm ranges once around.
pub const GOAL_PRESSES: u8 = 10;

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// The session with its statistics cleared: what is left of it when the statistics are kept as
    /// a change key (the screen's `Drawn`).
    pub fn without_stats(&self) -> Session {
        Session { stats: Stats::new(), ..*self }
    }

    pub const fn new() -> Self {
        Session {
            link: Link::Off,
            cap_top: CapTop::Mf20,
            last: None,
            hold: false,
            shown: None,
            last_measuring: None,
            note: None,
            frames: 0,
            range_goal: None,
            plan: None,
            leaving: false,
            stats: Stats::new(),
            resume: None,
            kick_wait: 0,
            asked: None,
        }
    }

    /// The model of this scope measures capacitance up to `top`; a new session takes the range of
    /// the top model.
    pub fn set_cap_top(&mut self, top: CapTop) {
        self.cap_top = top;
    }

    /// REL shown / reported: the chip's frame flag (b7 bit 6) only. The app keeps no REL state of
    /// its own: it is not known whether a REL press changes the reading on this chip.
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
            (Link::Failed, _) => Meter::Failed,
            _ if self.frames > 0 => Meter::Streaming,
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

    /// The link state set directly (a test of the screen, no frame needed).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_link(&mut self, link: Link) {
        self.link = link;
    }

    /// Frames received, set directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_frames(&mut self, frames: u32) {
        for _ in 0..frames.wrapping_sub(self.frames).min(u32::from(u8::MAX)) {
            self.asks_see_last();
        }
        self.frames = frames;
    }

    /// The last frame set directly (`set_frames` behind it shows it to the asks of the sets).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_last(&mut self, last: Option<Reading>) {
        self.last = last;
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

    /// A manual range: it is looked for once the keys of the sets before it are settled (`frame`).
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

    /// Keys of the `:DMM` sets are queued or on the link: no frame shows them yet.
    fn set_keys_waiting(&self) -> bool {
        self.asked.is_some_and(|a| a.sending) || self.plan_of_sets().is_some()
    }

    /// The waiting plan when it is that of the `:DMM` sets, not of a panel key.
    fn plan_of_sets(&self) -> Option<Plan> {
        self.plan.filter(|_| self.asked.is_some_and(|a| !a.key_waits))
    }

    /// The waiting plan when it is not that of the `:DMM` sets.
    fn plan_of_keys(&self) -> Option<Plan> {
        self.plan.filter(|_| self.plan_of_sets().is_none())
    }

    /// The last frame against what the sets asked for.
    fn asks_see_last(&mut self) {
        if let (Some(a), Some(r)) = (&mut self.asked, &self.last) {
            a.frame_in(r);
        }
    }

    /// The function and input a `:DMM` set asked for, until a frame behind its own keys shows them
    /// (`SetAsk`).
    pub fn switching_to(&self) -> Option<State> {
        self.asked_state().map(|s| s.to)
    }

    fn asked_state(&self) -> Option<SetAsk<State>> {
        self.asked?.state.filter(|s| s.counts())
    }

    /// The frames may still show the state from before the keys of the sets: a function switch, a
    /// REL key or an auto range key waits or is not shown yet.
    pub fn sets_settling(&self) -> bool {
        self.asked.is_some_and(|a| {
            a.state.is_some_and(|s| s.counts())
                || [a.rel, a.auto].into_iter().flatten().any(|f| f.counts())
        })
    }

    /// The shown reading may still be another quantity than the sets asked for: a function or input
    /// switch or a REL key waits or is not shown yet. A new range keeps the quantity; a held
    /// reading is the one the user froze.
    pub fn reading_outdated(&self) -> bool {
        let rel = self.asked.and_then(|a| a.rel).is_some_and(|a| a.counts());
        !self.hold && (self.asked_state().is_some() || rel)
    }

    /// The chip's function and input once the keys on their way took effect: a `:DMM` set starts
    /// from it.
    pub fn state_after_sets(&self) -> Option<State> {
        self.switching_to().or_else(|| self.state())
    }

    /// REL as the chip will show it once the keys of the sets took effect.
    pub fn rel_after_sets(&self) -> bool {
        self.flag_after_sets(self.asked.and_then(|a| a.rel), self.rel_active())
    }

    /// Auto range, as `rel_after_sets`; off while a manual range is being reached.
    pub fn auto_after_sets(&self) -> bool {
        let shown = self.last.is_some_and(|r| r.auto);
        self.range_goal.is_none() && self.flag_after_sets(self.asked.and_then(|a| a.auto), shown)
    }

    fn flag_after_sets(&self, ask: Option<FlagAsk>, shown: bool) -> bool {
        ask.filter(|a| a.counts()).map_or(shown, |a| a.to)
    }

    /// The keys queued last (`queue_set`) switch REL to `on`.
    pub fn ask_rel(&mut self, on: bool) {
        let shown = self.last.map(|r| r.rel);
        if let Some(a) = &mut self.asked {
            a.rel = Some(FlagAsk::behind(on, a.rel, shown));
        }
    }

    /// The keys queued last (`queue_set`) switch auto range to `on`.
    pub fn ask_auto(&mut self, on: bool) {
        let shown = self.last.map(|r| r.auto);
        if let Some(a) = &mut self.asked {
            a.auto = Some(FlagAsk::behind(on, a.auto, shown));
        }
    }

    /// Entering DMM mode: the mode key plan (power on, 500 ms, 0xEE, pattern 0 = DCV); no 0xCC.
    /// Drops a queued plan and a running leave.
    pub fn enter(&mut self) -> Plan {
        *self = Session { link: Link::Starting, cap_top: self.cap_top, ..Session::new() };
        crate::mode_plan()
    }

    /// The chip lost its power (an FPGA reload resets the power bit): the start plan again, and the
    /// first measuring frame of the new start brings the chip back to the function, input and
    /// manual range the user had set (not to the plan's DCV). None = DMM mode is not entered (no
    /// link, no plan). Without a measuring frame before, the chip simply starts as an entry does.
    pub fn restart_after_reload(&mut self) -> Option<Plan> {
        if self.link == Link::Off {
            return None;
        }
        let range = self.range_goal.map(|g| g.index);
        // the function a `:DMM` set asked for (with its range goal) is the one to come back to
        let asked = self.asked.and_then(|a| a.state).map(|s| s.to);
        let resume = self.last_measuring.and_then(|r| {
            let s = asked.or_else(|| r.state())?;
            let moved = r.state() != Some(s);
            // the manual range of the old function says nothing about the asked one
            let range = range.or_else(|| (!r.auto && !moved).then(|| r.range_index()));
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
        self.asked = None;
        self.resume = resume;
        let plan = crate::mode_plan();
        Some(plan)
    }

    /// The first measuring frame after `restart_after_reload`: the plan to the kept function, and
    /// the kept manual range as the goal (pressed after the function change settled).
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

    /// Leaving DMM mode: the plan that ends with the chip off. Drops a queued plan; the fw reports
    /// whether the link took the plan (`leave_running`).
    pub fn leave(&mut self) -> Plan {
        self.link = Link::Off;
        (self.plan, self.asked) = (None, None);
        crate::leave_plan()
    }

    /// The link took (true) or refused (false) the `leave` plan: while it runs, no queued plan
    /// starts.
    pub fn leave_running(&mut self, running: bool) {
        self.leaving = running;
    }

    /// The leave plan is done (the link is idle, the chip off): true once = the fw closes the link
    /// (receive ring off, TX low).
    pub fn close_due(&mut self, link_busy: bool) -> bool {
        let due = self.leaving && !link_busy;
        if due {
            self.leaving = false;
        }
        due
    }

    /// A DMM key asks for chip steps: they go behind those of the keys before it that still wait (a
    /// press there is no room for is ignored) and replace those of the sets. Keys of the sets that
    /// are on the link or sent still count (`SetAsk::behind_a_key`).
    pub fn queue(&mut self, p: Plan) {
        let of_keys = self.plan_of_keys();
        self.asked = self.asked.and_then(Asked::behind_a_key);
        // the key is newer than the resume after a reload
        (self.plan, self.resume) = (joined(of_keys, p).or(of_keys), None);
    }

    /// The chip steps of a `:DMM` set, behind those of the sets before it that still wait
    /// (`joined`); `to` = the function and input they switch to (None: they switch none). A switch
    /// leaves the chip with REL off and auto range. False = no room: nothing changed.
    pub fn queue_set(&mut self, p: Plan, to: Option<State>) -> bool {
        let before = self.asked_state();
        let plan = joined(self.plan_of_sets(), p);
        if plan.is_some() {
            let sending = self.asked.is_some_and(|a| a.sending);
            let (rel, auto) = match to {
                Some(_) => (Some(FlagAsk::queued(false)), Some(FlagAsk::queued(true))),
                None => self.asked.map_or((None, None), |a| (a.rel, a.auto)),
            };
            let state = to.map(|to| SetAsk::behind(to, before, self.state())).or(before);
            self.asked = Some(Asked { state, sending, key_waits: false, rel, auto });
            self.plan = plan;
            self.kick_wait = 0; // the set's keys are newer than the press the wait counts from
            if to.is_some() {
                self.resume = None; // a new function is newer than the resume after a reload
            }
        }
        plan.is_some()
    }

    /// The last waiting step sequence is the AUTO press: a second one behind it changes nothing.
    pub fn auto_waits(&self) -> bool {
        self.plan_of_sets().is_some_and(|p| p.steps().ends_with(crate::auto_plan().steps()))
    }

    /// The queued plan (not taken); read by the host tests of dmm and app.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queued(&self) -> Option<Plan> {
        self.plan
    }

    /// Drop what the `:DMM` sets still ask for (`*RST` in the SCPI copy, which holds only the plan
    /// of the sets): the queued plan and the range goal. true = one of them waited.
    pub fn drop_sets(&mut self) -> bool {
        self.asked = None;
        let goal = self.range_goal.take();
        self.plan.take().is_some() || goal.is_some()
    }

    /// The plan the idle link runs now (taken from the slot); none while the link is busy (it runs
    /// a plan or keeps to the wait at its end) or the leave plan runs.
    pub fn next_plan(&mut self, link_busy: bool) -> Option<Plan> {
        if self.leaving || link_busy {
            return None;
        }
        let plan = self.plan.take();
        if let Some(a) = &mut self.asked {
            a.link_idle(plan.is_some());
        }
        plan
    }

    /// One frame from the link (`frame`): its automatic RANGE press is queued unless a plan already
    /// waits.
    pub fn frame_in(&mut self, payload: &[u8]) {
        if let Some(kick) = self.frame(payload) {
            if self.plan.is_none() {
                self.plan = Some(kick);
            }
        }
    }

    /// The session copy an SCPI message reads and steers (fw scpi_link): with the waiting plan of
    /// the sets before it, not with that of a key.
    pub fn remote_copy(&self) -> Session {
        Session { plan: self.plan_of_sets(), ..*self }
    }

    /// The SCPI copy back after a message that changed the DMM: its state, and its plan replaces a
    /// queued one; without a plan that of a key stays, that of the sets, which
    /// the copy held, was dropped. The leave state stays the link's.
    pub fn remote_apply(&mut self, remote: Session) {
        let of_keys = self.plan_of_keys();
        *self = Session { plan: remote.plan.or(of_keys), leaving: self.leaving, ..remote };
    }

    /// No frame in time after the entry plan, or since the last frame (the fw link judges the
    /// time). The reading on show goes, a held one stays; the function and input of the last frame
    /// stay what the keys start from.
    pub fn chip_silent(&mut self) {
        if matches!(self.link, Link::Starting | Link::Running) {
            self.link = Link::Failed;
            self.note = Some(Note::StartFailed);
            self.shown = self.shown.filter(|_| self.hold);
        }
    }

    /// One frame payload. Returns the automatic RANGE press (mV / mA input left at range 0) when
    /// one is due. A frame sets `Link::Running` (out of Starting / Failed); while the link is Off
    /// it does nothing. A frame that measures nothing (`Reading::measuring`) shows no value and
    /// triggers no press.
    pub fn frame(&mut self, payload: &[u8]) -> Option<Plan> {
        if self.link == Link::Off {
            return None; // no entry yet or left: no statistics, no press queued
        }
        let r = crate::decode(payload)?.within(self.cap_top);
        self.frames = self.frames.wrapping_add(1);
        self.link = Link::Running;
        if matches!(self.note, Some(Note::StartFailed)) {
            self.note = None;
        }
        self.last = Some(r);
        self.asks_see_last();
        if r.measuring() {
            self.last_measuring = Some(r);
        }
        if !self.hold {
            self.shown = r.measuring().then_some(r);
        }
        self.stats.add(&r);
        if !r.measuring() {
            return None;
        }
        if self.resume.is_some() {
            return self.resume_step(&r);
        }
        if self.set_keys_waiting() || self.sets_settling() {
            return None; // the frame is older than the keys the range goal and the kick follow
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
        if !r.auto && r.range_index() == g.index {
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

    /// Display hold (local, not sent to the chip): released = the latest reading shows again (none
    /// when it measures nothing or the chip fell silent after it).
    pub fn set_hold(&mut self, on: bool) {
        self.hold = on;
        if !on {
            self.shown = self.last.filter(|r| r.measuring() && self.link != Link::Failed);
        }
    }

    /// The reading on the screen (frozen while held).
    pub fn shown(&self) -> Option<Reading> {
        self.shown
    }

    /// The function the page without a value names: the latest measuring frame, offered only while
    /// the latest frame (which measures nothing) is on the same input; another input (or a frame
    /// without one) offers nothing.
    pub fn last_function(&self) -> Option<Reading> {
        let m = self.last_measuring?;
        (self.last?.input == m.input).then_some(m)
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
