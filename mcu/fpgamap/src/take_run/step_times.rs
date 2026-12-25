//! Where the time of a run's steps goes, for `LOOP READY?` and `LOOP SUMS?`: counted with the
//! feature `debug-cmds` and in tests only, empty in every other build.

/// The free-running cycle counter of the counts; reads as 0 where nothing counts.
#[derive(Clone, Copy)]
pub(crate) struct StepClock {
    #[cfg(any(test, feature = "debug-cmds"))]
    now: fn() -> u32,
}

#[cfg_attr(
    not(any(test, feature = "debug-cmds")),
    expect(clippy::unused_self, reason = "same calls as in the build that counts")
)]
impl StepClock {
    pub(crate) const fn new(now: fn() -> u32) -> StepClock {
        #[cfg(not(any(test, feature = "debug-cmds")))]
        let _ = now;
        StepClock {
            #[cfg(any(test, feature = "debug-cmds"))]
            now,
        }
    }

    #[inline(always)] // per burst of the hot path
    pub(super) fn now(self) -> u32 {
        #[cfg(any(test, feature = "debug-cmds"))]
        return (self.now)();
        #[cfg(not(any(test, feature = "debug-cmds")))]
        0
    }
}

#[cfg(any(test, feature = "debug-cmds"))]
/// The READY waits of one take kind (CMD_TAKE / CMD_REWINDOW written to READY seen), in cycles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ReadyKind {
    pub sum_cyc: u64,
    pub n: u32,
    pub max_cyc: u32,
}

/// The counts since `LOOP CLEAR`. The run's first take (CMD_TAKE) is counted apart from its
/// re-windows (CMD_REWINDOW, the later takes of the same run); a wait that timed out or was aborted
/// is not counted. No bus access of its own.
#[cfg(any(test, feature = "debug-cmds"))]
#[derive(Clone, Copy)]
pub(super) struct StepTimes {
    /// Cycles of the Measure pops: waits for the FIFO burst, and the rest (the consumers).
    measure: (u64, u64),
    first: ReadyKind,
    rewin: ReadyKind,
    /// The counter at the last take write and its kind (true = re-window).
    start: u32,
    pub(super) start_rewin: bool,
}

#[cfg(any(test, feature = "debug-cmds"))]
impl StepTimes {
    pub(super) const fn new() -> Self {
        let k = ReadyKind { sum_cyc: 0, n: 0, max_cyc: 0 };
        StepTimes { measure: (0, 0), first: k, rewin: k, start: 0, start_rewin: false }
    }

    /// A take was written; READY is waited for from here.
    pub(super) fn take_written(&mut self, clock: StepClock, rewin: bool) {
        (self.start, self.start_rewin) = (clock.now(), rewin);
    }

    /// READY seen: counted to the kind of the take written last.
    pub(super) fn ready_seen(&mut self, clock: StepClock) {
        let cyc = clock.now().wrapping_sub(self.start);
        let k = if self.start_rewin { &mut self.rewin } else { &mut self.first };
        (k.sum_cyc, k.n, k.max_cyc) =
            (k.sum_cyc + u64::from(cyc), k.n.wrapping_add(1), k.max_cyc.max(cyc));
    }

    /// A Measure pop that began at `t0` and waited `wait` cycles for its bursts.
    pub(super) fn measure_popped(&mut self, clock: StepClock, t0: u32, wait: u32) {
        self.measure.0 += u64::from(wait);
        self.measure.1 += u64::from(clock.now().wrapping_sub(t0).wrapping_sub(wait));
    }

    /// The counts start again; the take whose READY is still waited for is counted.
    fn clear(&mut self) {
        let StepTimes { start, start_rewin, .. } = *self;
        *self = StepTimes { start, start_rewin, ..StepTimes::new() };
    }
}

#[cfg(any(test, feature = "debug-cmds"))]
impl super::TakeRunner<'_> {
    /// `LOOP SUMS?`: (burst wait, consumer) cycles of the Measure pops.
    pub fn meas_split_cycles(&self) -> (u64, u64) {
        self.res.times.measure
    }

    /// `LOOP READY?`: the READY waits (first take, re-windows).
    pub fn ready_cycles(&self) -> [ReadyKind; 2] {
        [self.res.times.first, self.res.times.rewin]
    }
}

#[cfg(not(any(test, feature = "debug-cmds")))]
#[derive(Clone, Copy)]
pub(super) struct StepTimes;

#[cfg(not(any(test, feature = "debug-cmds")))]
#[expect(clippy::unused_self, reason = "same calls as in the build that counts")]
impl StepTimes {
    pub(super) const fn new() -> Self {
        StepTimes
    }

    #[inline(always)]
    pub(super) fn take_written(&mut self, _: StepClock, _: bool) {}

    #[inline(always)]
    pub(super) fn ready_seen(&mut self, _: StepClock) {}

    #[inline(always)]
    pub(super) fn measure_popped(&mut self, _: StepClock, _: u32, _: u32) {}

    #[inline(always)]
    fn clear(&mut self) {}
}

impl super::TakeRunner<'_> {
    /// `LOOP CLEAR`.
    pub fn clear_step_times(&mut self) {
        self.res.times.clear();
    }
}
